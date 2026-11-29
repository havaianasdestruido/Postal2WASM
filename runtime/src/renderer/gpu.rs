//! Renderer WebGPU (Fase 06, `wasm32`) — pipelines, frame graph e desenho.
//!
//! Camada fina sobre a logica pura de `renderer/`: este modulo so faz
//! upload de buffers/texturas e submete os passes do frame graph
//! (`renderer/framegraph.rs`). Toda a matematica (camera, materiais,
//! BSP, skinning, particulas, canvas) e calculada em Rust puro e
//! testada no host.
//!
//! Shaders WGSL (traduzindo o fixed-function UE2):
//!
//! * `WORLD_SHADER`: `vs_opaque`/`vs_skinned`/`vs_particle`/`vs_sky` +
//!   `fs_opaque` (difuso + lightmap + luzes dinamicas + especular + fog),
//!   `fs_particle`, `fs_sky` (gradiente + sol + cubemap planar).
//! * `SCREEN_SHADER`: `vs_fullscreen` + `fs_composite` (bloom + dano +
//!   morte + substancia + vinheta + tonemap), `fs_bloom_bright`,
//!   `fs_blur_h`/`fs_blur_v`.
//! * `CANVAS_SHADER`: `vs_canvas` + `fs_canvas` (HUD `DrawTile`/`DrawText`).

use std::borrow::Cow;
use std::collections::HashMap;

use wasm_bindgen::JsCast;
use web_sys::HtmlCanvasElement;

use super::camera::{camera_uniforms, Camera};
use super::framegraph::FrameGraph;
use super::lightmap::lights_uniforms;
use super::material::material_uniforms;
use super::options::RenderOptions;
use super::post::post_uniforms;
use super::scene::{MeshKind, Scene};
use super::sky::sky_uniforms;
use super::textures::{font_atlas, DecodedTexture};

/// Alinhamento/estrato dos uniforms por item (offset dinamico). O WebGPU
/// exige que o offset seja multiplo de `min_uniform_buffer_offset_alignment`
/// (256 e o valor garantido) e o bloco de material usa 128 bytes.
const UNIFORM_STRIDE: u64 = 256;
/// Slots por frame: 1 (ceu) + malhas visiveis. 32 * 256 B = 8 KB, dentro do
/// limite de `max_uniform_buffer_binding_size` do WebGPU (16 KB).
const MAX_DRAW_SLOTS: usize = 32;

/// Shader do mundo (opaco/esqueletal/particulas/ceu).
const WORLD_SHADER: &str = r#"
struct CameraUniforms {
    vp: mat4x4<f32>,
    view: mat4x4<f32>,
    cam_pos: vec3<f32>,
    time: f32,
    forward: vec3<f32>,
    _r0: f32,
    right: vec3<f32>,
    res_x: f32,
    up: vec3<f32>,
    res_y: f32,
    fog_color: vec3<f32>,
    fog_density: f32,
    _r1: vec3<f32>,
    fog_height: f32,
    _r2: vec4<f32>,
};

struct SkyUniforms {
    horizon: vec3<f32>,
    _r0: f32,
    zenith: vec3<f32>,
    _r1: f32,
    sun: vec3<f32>,
    _r2: f32,
    sun_color: vec3<f32>,
    _r3: f32,
    fog: vec3<f32>,
    density: f32,
    height: f32,
    cubemap: f32,
    _r4: vec2<f32>,
};

struct ModelUniforms {
    model: mat4x4<f32>,
    normal: mat4x4<f32>,
};

struct MaterialUniforms {
    color: vec4<f32>,
    mode: f32,
    blend: f32,
    opacity: f32,
    specular_power: f32,
    uv_offset: vec2<f32>,
    uv_scale: vec2<f32>,
    uv_rotation: f32,
    two_sided: f32,
    has_albedo: f32,
    has_lightmap: f32,
    uv_pivot: vec2<f32>,
    _r0: vec2<f32>,
    combiner_op: f32,
    _r1: vec3<f32>,
    _r2: vec4<f32>,
    _r3: vec4<f32>,
};

struct Light {
    position: vec3<f32>,
    light_type: f32,
    direction: vec3<f32>,
    radius: f32,
    color: vec3<f32>,
    brightness: f32,
    cone_cos: f32,
    _pad: vec3<f32>,
};

struct LightsUniforms {
    count: f32,
    _pad: vec3<f32>,
    lights: array<Light, 8>,
};

struct BoneUniforms {
    bones: array<mat4x4<f32>, 64>,
};

@group(0) @binding(0) var<uniform> camera: CameraUniforms;
@group(0) @binding(1) var<uniform> sky: SkyUniforms;
@group(1) @binding(0) var<uniform> model: ModelUniforms;
@group(2) @binding(0) var<uniform> material: MaterialUniforms;
@group(2) @binding(1) var albedo_tex: texture_2d<f32>;
@group(2) @binding(2) var albedo_sampler: sampler;
@group(2) @binding(3) var lightmap_tex: texture_2d<f32>;
@group(2) @binding(4) var<uniform> lights: LightsUniforms;
@group(2) @binding(5) var<uniform> bones: BoneUniforms;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) lmuv: vec2<f32>,
    @location(4) view_dir: vec3<f32>,
};

@vertex
fn vs_opaque(
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) lmuv: vec2<f32>,
) -> VsOut {
    var out: VsOut;
    let world = model.model * vec4<f32>(pos, 1.0);
    out.world_pos = world.xyz;
    out.normal = normalize((model.normal * vec4<f32>(normal, 0.0)).xyz);
    out.uv = uv;
    out.lmuv = lmuv;
    out.clip = camera.vp * world;
    out.view_dir = camera.cam_pos - world.xyz;
    return out;
}

@vertex
fn vs_skinned(
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) bone_idx: vec4<f32>,
    @location(4) weights: vec4<f32>,
) -> VsOut {
    var out: VsOut;
    var skinned_pos = vec4<f32>(0.0);
    var skinned_nrm = vec4<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let bi = u32(bone_idx[i]);
        let w = weights[i];
        skinned_pos += bones.bones[bi] * vec4<f32>(pos, 1.0) * w;
        skinned_nrm += bones.bones[bi] * vec4<f32>(normal, 0.0) * w;
    }
    let world = model.model * skinned_pos;
    out.world_pos = world.xyz;
    out.normal = normalize((model.normal * skinned_nrm).xyz);
    out.uv = uv;
    out.lmuv = vec2<f32>(0.0);
    out.clip = camera.vp * world;
    out.view_dir = camera.cam_pos - world.xyz;
    return out;
}

struct ParticleOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_particle(
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) size: f32,
) -> ParticleOut {
    var out: ParticleOut;
    out.clip = camera.vp * vec4<f32>(pos, 1.0);
    out.uv = uv;
    out.color = color;
    return out;
}

@vertex
fn vs_sky(@builtin(vertex_index) idx: u32) -> VsOut {
    var out: VsOut;
    let x = f32((idx << 1) & 2) * 2.0 - 1.0;
    let y = f32((idx & 2)) * 2.0 - 1.0;
    out.clip = vec4<f32>(x, y, 0.9999, 1.0);
    let aspect = camera.res_x / max(camera.res_y, 1.0);
    let dir = normalize(camera.forward + camera.right * (x / aspect) + camera.up * y);
    out.world_pos = dir;
    out.normal = vec3<f32>(0.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, y * 0.5 + 0.5);
    out.lmuv = vec2<f32>(0.0);
    out.view_dir = dir;
    return out;
}

@fragment
fn fs_opaque(input: VsOut) -> @location(0) vec4<f32> {
    var uv = input.uv;
    let centered = (uv - material.uv_pivot) * material.uv_scale;
    let s = sin(material.uv_rotation);
    let c = cos(material.uv_rotation);
    uv = vec2<f32>(centered.x * c - centered.y * s, centered.x * s + centered.y * c)
        + material.uv_pivot + material.uv_offset;
    var albedo = material.color;
    if (material.has_albedo > 0.5) {
        albedo *= textureSample(albedo_tex, albedo_sampler, uv);
    }
    if (material.mode > 7.5) {
        let h = clamp(input.world_pos.z / 100.0, 0.0, 1.0);
        let slope = 1.0 - clamp(input.normal.z, 0.0, 1.0);
        let l0 = textureSample(albedo_tex, albedo_sampler, uv * vec2<f32>(0.5, 0.5)).rgb;
        let l1 = textureSample(albedo_tex, albedo_sampler, vec2<f32>(uv.x * 0.5 + 0.5, uv.y * 0.5)).rgb;
        let l2 = textureSample(albedo_tex, albedo_sampler, vec2<f32>(uv.x * 0.5, uv.y * 0.5 + 0.5)).rgb;
        let l3 = textureSample(albedo_tex, albedo_sampler, vec2<f32>(uv.x * 0.5 + 0.5, uv.y * 0.5 + 0.5)).rgb;
        var tcol = l0 * (1.0 - h) + l1 * h;
        tcol = mix(tcol, l2, slope);
        tcol = mix(tcol, l3, slope * h);
        albedo = vec4<f32>(tcol, 1.0) * material.color;
    }
    var light = vec3<f32>(0.0);
    if (material.has_lightmap > 0.5) {
        light += textureSample(lightmap_tex, albedo_sampler, input.lmuv).rgb;
    }
    let n = normalize(input.normal);
    let v = normalize(input.view_dir);
    for (var i = 0; i < 8; i++) {
        if (f32(i) >= lights.count) { break; }
        let l = lights.lights[i];
        var contrib = vec3<f32>(0.0);
        if (l.light_type < 0.5) {
            let to_light = l.position - input.world_pos;
            let dist = length(to_light);
            if (dist > 1e-6 && dist < l.radius) {
                let atten = (1.0 - dist / l.radius);
                let diff = max(dot(n, to_light / dist), 0.0);
                contrib = l.color * l.brightness * diff * atten * atten;
            }
        } else if (l.light_type < 1.5) {
            let to_light = l.position - input.world_pos;
            let dist = length(to_light);
            if (dist > 1e-6 && dist < l.radius) {
                let ld = to_light / dist;
                let cone = dot(-ld, normalize(l.direction));
                if (cone > l.cone_cos) {
                    let atten = (1.0 - dist / l.radius);
                    let diff = max(dot(n, ld), 0.0);
                    contrib = l.color * l.brightness * diff * atten * atten;
                }
            }
        } else if (l.light_type < 2.5) {
            let diff = max(dot(n, normalize(-l.direction)), 0.0);
            contrib = l.color * l.brightness * diff;
        } else {
            contrib = l.color * l.brightness;
        }
        light += contrib;
    }
    var spec = vec3<f32>(0.0);
    if (material.mode > 2.5 && material.mode < 3.5 && lights.count > 0.5) {
        let h = normalize(v + normalize(-lights.lights[0].direction));
        spec = vec3<f32>(pow(max(dot(n, h), 0.0), material.specular_power)) * 0.5;
    }
    var lit = albedo.rgb * (light + vec3<f32>(0.15)) + spec;
    let dist = length(input.view_dir);
    let fog_f = 1.0 - exp(-pow(dist * camera.fog_density, 2.0));
    lit = mix(lit, camera.fog_color, clamp(fog_f, 0.0, 1.0));
    return vec4<f32>(lit, albedo.a * material.opacity);
}

@fragment
fn fs_particle(input: ParticleOut) -> @location(0) vec4<f32> {
    var tex = vec4<f32>(1.0);
    if (material.has_albedo > 0.5) {
        tex = textureSample(albedo_tex, albedo_sampler, input.uv);
    }
    return input.color * tex * material.color;
}

@fragment
fn fs_sky(input: VsOut) -> @location(0) vec4<f32> {
    let dir = normalize(input.view_dir);
    let h = clamp(dir.z * 0.5 + 0.5, 0.0, 1.0);
    var col = mix(sky.horizon, sky.zenith, h);
    let sun_dot = max(dot(dir, normalize(sky.sun)), 0.0);
    col += sky.sun_color * (pow(sun_dot, 350.0) + pow(sun_dot, 8.0) * 0.35);
    // Fog de zona aplicado ao fundo (profundidade infinita).
    let fog_f = 1.0 - exp(-pow(camera.fog_density * 4000.0, 2.0));
    col = mix(col, camera.fog_color, clamp(fog_f, 0.0, 1.0));
    if (material.has_albedo > 0.5) {
        let cuv = dir.xy / max(abs(dir.z), 0.2) * 0.5 + 0.5;
        col = textureSample(albedo_tex, albedo_sampler, cuv).rgb;
    }
    return vec4<f32>(col, 1.0);
}
"#;

/// Shader de tela cheia (pos-processamento).
const SCREEN_SHADER: &str = r#"
struct PostUniforms {
    resolution: vec2<f32>,
    time: f32,
    _r0: f32,
    bloom_threshold: f32,
    bloom_intensity: f32,
    bloom_radius: f32,
    bloom_enabled: f32,
    damage_blur: f32,
    death_screen: f32,
    substance_tint: vec2<f32>,
    substance_b: f32,
    substance_amount: f32,
    vignette: f32,
    saturation: f32,
    exposure: f32,
    _r1: vec3<f32>,
    _r2: vec4<f32>,
    _r3: vec4<f32>,
    _r4: vec4<f32>,
};

@group(0) @binding(0) var<uniform> post: PostUniforms;
@group(1) @binding(0) var scene_tex: texture_2d<f32>;
@group(1) @binding(1) var bloom_tex: texture_2d<f32>;
@group(1) @binding(2) var screen_sampler: sampler;

struct FullOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> FullOut {
    var out: FullOut;
    let x = f32((idx << 1) & 2) * 2.0 - 1.0;
    let y = f32((idx & 2)) * 2.0 - 1.0;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
    return out;
}

@fragment
fn fs_composite(input: FullOut) -> @location(0) vec4<f32> {
    var col = textureSample(scene_tex, screen_sampler, input.uv).rgb;
    if (post.bloom_enabled > 0.5) {
        col += textureSample(bloom_tex, screen_sampler, input.uv).rgb * post.bloom_intensity;
    }
    if (post.damage_blur > 0.01) {
        let center = textureSample(scene_tex, screen_sampler, vec2<f32>(0.5)).rgb;
        col = mix(col, center, post.damage_blur * 0.5);
    }
    if (post.substance_amount > 0.01) {
        let wobble = sin(post.time * 2.0 + input.uv.x * 20.0) * 0.5 + 0.5;
        let tint = vec3<f32>(post.substance_tint.x, post.substance_tint.y, post.substance_b);
        col = mix(col, col * tint * (0.8 + 0.4 * wobble), post.substance_amount);
    }
    if (post.death_screen > 0.01) {
        let lum = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
        col = mix(col, vec3<f32>(lum), post.death_screen);
        let d = distance(input.uv, vec2<f32>(0.5));
        col = mix(col, vec3<f32>(0.4, 0.05, 0.05), post.death_screen * smoothstep(0.3, 0.7, d));
    }
    let lum_post = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
    col = mix(vec3<f32>(lum_post), col, post.saturation);
    let vd = distance(input.uv, vec2<f32>(0.5));
    col *= 1.0 - post.vignette * smoothstep(0.4, 0.9, vd);
    col *= post.exposure;
    col = col / (col + 1.0);
    col = pow(col, vec3<f32>(1.0 / 2.2));
    return vec4<f32>(col, 1.0);
}

@fragment
fn fs_bloom_bright(input: FullOut) -> @location(0) vec4<f32> {
    let col = textureSample(scene_tex, screen_sampler, input.uv).rgb;
    let lum = dot(col, vec3<f32>(0.2126, 0.7152, 0.0722));
    if (lum <= post.bloom_threshold) {
        return vec4<f32>(0.0);
    }
    let scale = (lum - post.bloom_threshold) / max(lum, 1e-6);
    return vec4<f32>(col * scale, 1.0);
}

fn blur9(uv: vec2<f32>, dir: vec2<f32>) -> vec3<f32> {
    let texel = 1.0 / post.resolution * post.bloom_radius;
    var col = textureSample(bloom_tex, screen_sampler, uv).rgb * 0.227027;
    col += textureSample(bloom_tex, screen_sampler, uv + dir * texel * 1.384615).rgb * 0.316216;
    col += textureSample(bloom_tex, screen_sampler, uv - dir * texel * 1.384615).rgb * 0.316216;
    col += textureSample(bloom_tex, screen_sampler, uv + dir * texel * 3.230769).rgb * 0.070270;
    col += textureSample(bloom_tex, screen_sampler, uv - dir * texel * 3.230769).rgb * 0.070270;
    return col;
}

@fragment
fn fs_blur_h(input: FullOut) -> @location(0) vec4<f32> {
    return vec4<f32>(blur9(input.uv, vec2<f32>(1.0, 0.0)), 1.0);
}

@fragment
fn fs_blur_v(input: FullOut) -> @location(0) vec4<f32> {
    return vec4<f32>(blur9(input.uv, vec2<f32>(0.0, 1.0)), 1.0);
}
"#;

/// Shader do canvas HUD.
const CANVAS_SHADER: &str = r#"
@group(0) @binding(0) var font_tex: texture_2d<f32>;
@group(0) @binding(1) var font_sampler: sampler;

struct CanvasOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_canvas(
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> CanvasOut {
    var out: CanvasOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    return out;
}

@fragment
fn fs_canvas(input: CanvasOut) -> @location(0) vec4<f32> {
    let tex = textureSample(font_tex, font_sampler, input.uv);
    return vec4<f32>(input.color.rgb, input.color.a * tex.a);
}
"#;

/// Textura GPU (view + sampler compartilhado).
struct GpuTexture {
    #[allow(dead_code)]
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// Buffers de malha em cache (por indice da cena).
struct GpuMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    vertex_capacity: u64,
    index_capacity: u64,
    version: u64,
}

/// Renderer WebGPU da Fase 06.
#[allow(dead_code)]
pub struct WgpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    opts: RenderOptions,
    /// Amostras MSAA efetivas (1 = desligado; limitado ao suportado).
    msaa_samples: u32,
    // Pipelines.
    opaque_pipeline: wgpu::RenderPipeline,
    skinned_pipeline: wgpu::RenderPipeline,
    particle_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    bloom_bright_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    canvas_pipeline: wgpu::RenderPipeline,
    // Layouts (guardados para recriar bind groups).
    material_layout: wgpu::BindGroupLayout,
    textures_layout: wgpu::BindGroupLayout,
    // Bind groups compartilhados.
    camera_bind_group: wgpu::BindGroup,
    model_bind_group: wgpu::BindGroup,
    post_bind_group: wgpu::BindGroup,
    canvas_bind_group: wgpu::BindGroup,
    sky_bind_group: wgpu::BindGroup,
    // Buffers globais.
    camera_buffer: wgpu::Buffer,
    sky_buffer: wgpu::Buffer,
    model_buffer: wgpu::Buffer,
    material_buffer: wgpu::Buffer,
    lights_buffer: wgpu::Buffer,
    bones_buffer: wgpu::Buffer,
    post_buffer: wgpu::Buffer,
    canvas_buffer: wgpu::Buffer,
    // Render targets.
    scene_texture: Option<wgpu::Texture>,
    scene_view: Option<wgpu::TextureView>,
    msaa_texture: Option<wgpu::Texture>,
    msaa_view: Option<wgpu::TextureView>,
    depth_texture: Option<wgpu::Texture>,
    depth_view: Option<wgpu::TextureView>,
    bloom_a_texture: Option<wgpu::Texture>,
    bloom_a_view: Option<wgpu::TextureView>,
    bloom_b_texture: Option<wgpu::Texture>,
    bloom_b_view: Option<wgpu::TextureView>,
    target_size: (u32, u32),
    // Texturas.
    sampler: wgpu::Sampler,
    textures: HashMap<i32, GpuTexture>,
    material_bind_groups: HashMap<(i32, i32), wgpu::BindGroup>,
    fallback_texture: wgpu::Texture,
    fallback_view: wgpu::TextureView,
    lightmap_texture: wgpu::Texture,
    lightmap_view: wgpu::TextureView,
    font_texture: wgpu::Texture,
    font_view: wgpu::TextureView,
    // Cache de malhas.
    mesh_buffers: Vec<GpuMesh>,
}

impl WgpuRenderer {
    /// Inicializa o WebGPU e todos os pipelines. `Err(msg)` = WebGPU
    /// indisponivel (o chamador desenha a mensagem no canvas 2D).
    pub async fn init(canvas: HtmlCanvasElement, opts: &RenderOptions) -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                force_fallback_adapter: false,
                compatible_surface: None,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("adapter WebGPU indisponivel: {e}"))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("postal2-renderer-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .map_err(|e| format!("device WebGPU indisponivel: {e}"))?;
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| format!("surface do canvas indisponivel: {e}"))?;
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or_else(|| "surface sem formatos suportados para o adapter".to_string())?;
        config.present_mode = if opts.vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        surface.configure(&device, &config);

        // --- Layouts de bind group ---
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT),
                uniform_entry(1, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let model_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("model-layout"),
            entries: &[dynamic_uniform_entry(0, wgpu::ShaderStages::VERTEX)],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material-layout"),
            entries: &[
                dynamic_uniform_entry(0, wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT),
                texture_entry(1),
                sampler_entry(2),
                texture_entry(3),
                uniform_entry(4, wgpu::ShaderStages::FRAGMENT),
                uniform_entry(5, wgpu::ShaderStages::VERTEX),
            ],
        });
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-layout"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::FRAGMENT)],
        });
        let textures_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("textures-layout"),
            entries: &[texture_entry(0), texture_entry(1), sampler_entry(2)],
        });
        let canvas_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas-layout"),
            entries: &[texture_entry(0), sampler_entry(1)],
        });

        // --- Shader modules ---
        let world_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(WORLD_SHADER)),
        });
        let screen_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("screen-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SCREEN_SHADER)),
        });
        let canvas_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("canvas-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(CANVAS_SHADER)),
        });

        // --- Pipelines do mundo ---
        let world_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("world-pipeline-layout"),
            bind_group_layouts: &[Some(&camera_layout), Some(&model_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let scene_format = wgpu::TextureFormat::Rgba16Float;
        let samples = opts.clamped().msaa_samples.clamp(1, 4);
        let opaque_pipeline = make_pipeline(
            &device,
            &world_layout,
            &world_shader,
            "vs_opaque",
            "fs_opaque",
            scene_format,
            true,
            wgpu::BlendState::REPLACE,
            Some(static_vertex_layout()),
            samples,
        );
        let skinned_pipeline = make_pipeline(
            &device,
            &world_layout,
            &world_shader,
            "vs_skinned",
            "fs_opaque",
            scene_format,
            true,
            wgpu::BlendState::REPLACE,
            Some(skinned_vertex_layout()),
            samples,
        );
        let particle_pipeline = make_pipeline(
            &device,
            &world_layout,
            &world_shader,
            "vs_particle",
            "fs_particle",
            scene_format,
            true,
            alpha_blend(),
            Some(particle_vertex_layout()),
            samples,
        );
        let sky_pipeline = make_pipeline(
            &device,
            &world_layout,
            &world_shader,
            "vs_sky",
            "fs_sky",
            scene_format,
            false,
            wgpu::BlendState::REPLACE,
            None,
            samples,
        );

        // --- Pipelines de tela ---
        let screen_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("screen-pipeline-layout"),
            bind_group_layouts: &[Some(&post_layout), Some(&textures_layout)],
            immediate_size: 0,
        });
        let surface_format = config.format;
        let composite_pipeline = make_screen_pipeline(
            &device,
            &screen_layout,
            &screen_shader,
            "fs_composite",
            surface_format,
        );
        let bloom_bright_pipeline = make_screen_pipeline(
            &device,
            &screen_layout,
            &screen_shader,
            "fs_bloom_bright",
            scene_format,
        );
        let blur_pipeline = make_screen_pipeline(
            &device,
            &screen_layout,
            &screen_shader,
            "fs_blur_h",
            scene_format,
        );
        let canvas_layout_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("canvas-pipeline-layout"),
            bind_group_layouts: &[Some(&canvas_layout)],
            immediate_size: 0,
        });
        let canvas_pipeline = make_pipeline(
            &device,
            &canvas_layout_pipeline,
            &canvas_shader,
            "vs_canvas",
            "fs_canvas",
            surface_format,
            false,
            alpha_blend(),
            Some(canvas_vertex_layout()),
            1,
        );

        // --- Buffers globais ---
        let camera_buffer = make_uniform_buffer(&device, "camera-buffer", 256);
        let sky_buffer = make_uniform_buffer(&device, "sky-buffer", 96);
        let model_buffer =
            make_uniform_buffer(&device, "model-buffer", UNIFORM_STRIDE * MAX_DRAW_SLOTS as u64);
        let material_buffer = make_uniform_buffer(
            &device,
            "material-buffer",
            UNIFORM_STRIDE * MAX_DRAW_SLOTS as u64,
        );
        let lights_buffer = make_uniform_buffer(&device, "lights-buffer", 576);
        let bones_buffer = make_uniform_buffer(&device, "bones-buffer", 4096);
        let post_buffer = make_uniform_buffer(&device, "post-buffer", 128);
        let canvas_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas-buffer"),
            size: 256 * 1024,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- Sampler + texturas base ---
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let fallback = DecodedTexture::fallback(64, 64);
        let (fallback_texture, fallback_view) =
            upload_texture(&device, &queue, &fallback, "fallback-texture");
        let white = DecodedTexture {
            width: 4,
            height: 4,
            rgba: [255u8, 255, 255, 255].repeat(16),
        };
        let (lightmap_texture, lightmap_view) =
            upload_texture(&device, &queue, &white, "lightmap-texture");
        let (font, font_cols, font_rows) = font_atlas(16, 6);
        let _ = (font_cols, font_rows);
        let (font_texture, font_view) = upload_texture(&device, &queue, &font, "font-atlas");

        // --- Bind groups globais ---
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera-bind-group"),
            layout: &camera_layout,
            entries: &[
                buffer_entry(0, &camera_buffer),
                buffer_entry(1, &sky_buffer),
            ],
        });
        let model_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("model-bind-group"),
            layout: &model_layout,
            entries: &[buffer_entry(0, &model_buffer)],
        });
        let canvas_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas-bind-group"),
            layout: &canvas_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&font_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        // Bind group de pos (grupo 0 = uniforms; o grupo 1 de texturas e
        // criado por frame a partir das views atuais).
        let post_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post-bind-group"),
            layout: &post_layout,
            entries: &[buffer_entry(0, &post_buffer)],
        });
        // Bind group do ceu (gradiente; sem cubemap por padrao).
        let sky_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sky-bind-group"),
            layout: &material_layout,
            entries: &[
                buffer_entry(0, &material_buffer),
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&fallback_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&lightmap_view),
                },
                buffer_entry(4, &lights_buffer),
                buffer_entry(5, &bones_buffer),
            ],
        });

        Ok(Self {
            device,
            queue,
            surface,
            config,
            opts: opts.clamped(),
            msaa_samples: samples,
            opaque_pipeline,
            skinned_pipeline,
            particle_pipeline,
            sky_pipeline,
            composite_pipeline,
            bloom_bright_pipeline,
            blur_pipeline,
            canvas_pipeline,
            material_layout,
            textures_layout,
            camera_bind_group,
            model_bind_group,
            post_bind_group,
            canvas_bind_group,
            sky_bind_group,
            camera_buffer,
            sky_buffer,
            model_buffer,
            material_buffer,
            lights_buffer,
            bones_buffer,
            post_buffer,
            canvas_buffer,
            scene_texture: None,
            scene_view: None,
            msaa_texture: None,
            msaa_view: None,
            depth_texture: None,
            depth_view: None,
            bloom_a_texture: None,
            bloom_a_view: None,
            bloom_b_texture: None,
            bloom_b_view: None,
            target_size: (0, 0),
            sampler,
            textures: HashMap::new(),
            material_bind_groups: HashMap::new(),
            fallback_texture,
            fallback_view,
            lightmap_texture,
            lightmap_view,
            font_texture,
            font_view,
            mesh_buffers: Vec::new(),
        })
    }

    /// Reconfigura a surface e os render targets (pixels de dispositivo).
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
        self.ensure_targets(width, height);
    }

    /// Dimensao atual da superficie.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Renderiza um frame da cena.
    pub fn render(&mut self, scene: &Scene, camera: &Camera, time_s: f32) -> Result<(), String> {
        let (screen_w, screen_h) = self.size();
        self.ensure_targets(screen_w, screen_h);
        let (internal_w, internal_h) = self.opts.internal_size(screen_w, screen_h);
        let aspect = internal_w as f32 / internal_h.max(1) as f32;

        // --- Uniforms globais ---
        let cam_uniforms = camera_uniforms(
            camera,
            aspect,
            time_s,
            [internal_w as f32, internal_h as f32],
            scene.sky.fog_color,
            scene.sky.fog_density,
            scene.sky.fog_height,
        );
        self.queue.write_buffer(
            &self.camera_buffer,
            0,
            bytemuck::cast_slice(&cam_uniforms),
        );
        let sky_u = sky_uniforms(&scene.sky);
        self.queue
            .write_buffer(&self.sky_buffer, 0, bytemuck::cast_slice(&sky_u));
        let lights_u = lights_uniforms(&scene.lights);
        self.queue
            .write_buffer(&self.lights_buffer, 0, bytemuck::cast_slice(&lights_u));
        if !scene.bone_matrices.is_empty() {
            let mut bones = vec![0.0f32; 1024];
            let n = scene.bone_matrices.len().min(1024);
            bones[..n].copy_from_slice(&scene.bone_matrices[..n]);
            self.queue
                .write_buffer(&self.bones_buffer, 0, bytemuck::cast_slice(&bones));
        }
        let post_u = post_uniforms(
            &scene.post,
            time_s,
            [screen_w as f32, screen_h as f32],
        );
        self.queue
            .write_buffer(&self.post_buffer, 0, bytemuck::cast_slice(&post_u));

        // --- Frame graph (planejamento) ---
        let graph = FrameGraph::build(screen_w, screen_h, &self.opts);
        graph.validate()?;

        // --- Adquire a superficie ---
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                drop(frame);
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                return Err("surface WebGPU perdida".to_string());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err("WebGPU reportou erro de validacao".to_string());
            }
        };
        let surface_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        // Clones das views (TextureView e um handle barato): libera o
        // emprestimo de `self` para `draw_mesh(&mut self, ..)`.
        let scene_view = self.scene_view.clone().ok_or("cena nao criada")?;
        let msaa_view = self.msaa_view.clone();
        let depth_view = self.depth_view.clone().ok_or("profundidade nao criada")?;
        let bloom_a_view = self.bloom_a_view.clone().ok_or("bloom A nao criado")?;
        let bloom_b_view = self.bloom_b_view.clone().ok_or("bloom B nao criado")?;
        let use_msaa = self.msaa_samples > 1 && msaa_view.is_some();

        let frustum = camera.frustum(aspect);
        let visible = scene.cull(&frustum);
        let opaque = scene.sorted_opaque(&visible, camera.position);
        let transparent = scene.sorted_transparent(&visible, camera.position);

        // --- Uniforms por item (slots com offset dinamico) ---
        // Sem isso todos os draws leriam o ultimo valor escrito no buffer,
        // porque `write_buffer` so e aplicado no submit.
        let slots = self.write_draw_uniforms(scene, &opaque, &transparent);

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("postal2-frame-encoder"),
            });

        // --- Pass A: mundo (ceu + opaco + transparente) ---
        {
            let color_view: &wgpu::TextureView = match msaa_view.as_ref() {
                Some(v) if use_msaa => v,
                _ => &scene_view,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("world-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target: if use_msaa { Some(&scene_view) } else { None },
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // Ceu primeiro (sem profundidade): slot 0 (material do ceu com
            // has_albedo = 0 -> gradiente; cubemap vem na Phase 08).
            pass.set_pipeline(&self.sky_pipeline);
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            pass.set_bind_group(1, &self.model_bind_group, &[0]);
            pass.set_bind_group(2, &self.sky_bind_group, &[0]);
            pass.draw(0..3, 0..1);
            // Opaco.
            for &idx in &opaque {
                self.draw_mesh(&mut pass, scene, idx, slots[idx].unwrap_or(0));
            }
            // Transparente.
            for &idx in &transparent {
                self.draw_mesh(&mut pass, scene, idx, slots[idx].unwrap_or(0));
            }
        }

        // --- Passes de bloom ---
        if self.opts.bloom_enabled {
            // Bright: cena -> bloom A.
            {
                let bg = self.screen_bind_group(&scene_view, &bloom_a_view);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom-bright-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &bloom_a_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.bloom_bright_pipeline);
                pass.set_bind_group(0, &self.post_bind_group, &[]);
                pass.set_bind_group(1, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
            // Blur H: bloom A -> bloom B.
            {
                let bg = self.screen_bind_group(&bloom_a_view, &bloom_b_view);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom-blur-h-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &bloom_b_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.blur_pipeline);
                pass.set_bind_group(0, &self.post_bind_group, &[]);
                pass.set_bind_group(1, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
            // Blur V: bloom B -> bloom A.
            {
                let bg = self.screen_bind_group(&bloom_b_view, &bloom_a_view);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom-blur-v-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &bloom_a_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.blur_pipeline);
                pass.set_bind_group(0, &self.post_bind_group, &[]);
                pass.set_bind_group(1, &bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }

        // --- Pass E: composicao -> superficie ---
        {
            let bg = self.screen_bind_group(&scene_view, &bloom_a_view);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("composite-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.composite_pipeline);
            pass.set_bind_group(0, &self.post_bind_group, &[]);
            pass.set_bind_group(1, &bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // --- Pass F: canvas HUD -> superficie ---
        {
            let verts = scene
                .canvas
                .to_vertices(screen_w as f32, screen_h as f32, 16, 6);
            if !verts.is_empty() {
                let bytes = bytemuck::cast_slice(&verts);
                if (bytes.len() as u64) <= self.canvas_buffer.size() {
                    self.queue.write_buffer(&self.canvas_buffer, 0, bytes);
                    let count = (verts.len() / 8) as u32;
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("canvas-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &surface_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&self.canvas_pipeline);
                    pass.set_bind_group(0, &self.canvas_bind_group, &[]);
                    pass.set_vertex_buffer(0, self.canvas_buffer.slice(..));
                    pass.draw(0..count, 0..1);
                }
            }
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }

    /// Grava os uniforms de todos os itens do frame em slots de 256 bytes.
    ///
    /// Slot 0 = ceu; slots seguintes = malhas (opacas primeiro, depois as
    /// transparentes). O offset de cada slot e usado como offset dinamico no
    /// `set_bind_group`, entao cada draw le seu proprio bloco mesmo que os
    /// dados so cheguem a GPU no submit.
    fn write_draw_uniforms(
        &self,
        scene: &Scene,
        opaque: &[usize],
        transparent: &[usize],
    ) -> Vec<Option<u32>> {
        let mut slots: Vec<Option<u32>> = vec![None; scene.meshes.len()];

        // Slot 0: ceu (gradiente; albedo == -1 -> has_albedo = 0).
        let sky_mat = super::material::CompiledMaterial {
            mode: super::material::MaterialMode::Cubemap,
            albedo_ref: -1,
            ..Default::default()
        };
        let sky_mat_u = material_uniforms(&sky_mat, sky_mat.uv_base);
        self.queue
            .write_buffer(&self.material_buffer, 0, bytemuck::cast_slice(&sky_mat_u));
        let mut identity_model = [0.0f32; 32];
        identity_model[0..16].copy_from_slice(&super::math::Mat4::identity().to_array());
        identity_model[16..32].copy_from_slice(&super::math::Mat4::identity().to_array());
        self.queue
            .write_buffer(&self.model_buffer, 0, bytemuck::cast_slice(&identity_model));

        let mut used = 1usize;
        for &idx in opaque.iter().chain(transparent.iter()) {
            if used >= MAX_DRAW_SLOTS {
                break;
            }
            let Some(mesh) = scene.meshes.get(idx) else {
                continue;
            };
            let offset = used as u64 * UNIFORM_STRIDE;
            used += 1;

            let mut model_u = [0.0f32; 32];
            model_u[0..16].copy_from_slice(&mesh.model.to_array());
            model_u[16..32].copy_from_slice(&mesh.model.normal_matrix().to_array());
            let mat_u = material_uniforms(&mesh.material, mesh.material.uv_base);
            self.queue
                .write_buffer(&self.model_buffer, offset, bytemuck::cast_slice(&model_u));
            self.queue.write_buffer(
                &self.material_buffer,
                offset,
                bytemuck::cast_slice(&mat_u),
            );
            slots[idx] = Some(offset as u32);
        }
        slots
    }

    /// Desenha uma malha da cena (com cache de buffers).
    ///
    /// `slot` e o offset dinamico dos uniforms do item (ver
    /// [`Self::write_draw_uniforms`]).
    fn draw_mesh(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &Scene,
        idx: usize,
        slot: u32,
    ) {
        let (kind, index_count) = {
            let Some(mesh) = scene.meshes.get(idx) else {
                return;
            };
            if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                return;
            }
            (mesh.kind, mesh.indices.len() as u32)
        };
        self.ensure_mesh_buffers(idx, &scene.meshes[idx]);
        // Bind group por material (cache; pode criar texturas).
        let bg = self.material_bind_group_for(scene, idx);
        let pipeline = match kind {
            MeshKind::Static => &self.opaque_pipeline,
            MeshKind::Skinned => &self.skinned_pipeline,
            MeshKind::Particle => &self.particle_pipeline,
        };
        let gpu_mesh = &self.mesh_buffers[idx];
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.camera_bind_group, &[]);
        pass.set_bind_group(1, &self.model_bind_group, &[slot]);
        pass.set_bind_group(2, &bg, &[slot]);
        pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
        pass.set_index_buffer(
            gpu_mesh.index_buffer.slice(..),
            wgpu::IndexFormat::Uint32,
        );
        pass.draw_indexed(0..index_count, 0, 0..1);
    }

    /// Garante os buffers GPU de uma malha (recria se a capacidade nao
    /// couber, reenvia se a versao mudou).
    fn ensure_mesh_buffers(&mut self, idx: usize, mesh: &super::scene::DrawMesh) {
        let vbytes = (mesh.vertices.len() * 4).max(4) as u64;
        let ibytes = (mesh.indices.len() * 4).max(4) as u64;
        let need_recreate = match self.mesh_buffers.get(idx) {
            None => true,
            Some(g) => g.vertex_capacity < vbytes || g.index_capacity < ibytes,
        };
        if need_recreate {
            let vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh-vertex-buffer"),
                size: vbytes,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let index_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh-index-buffer"),
                size: ibytes,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let gpu_mesh = GpuMesh {
                vertex_buffer,
                index_buffer,
                vertex_capacity: vbytes,
                index_capacity: ibytes,
                // Forca o upload logo abaixo.
                version: u64::MAX,
            };
            if idx >= self.mesh_buffers.len() {
                let vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("mesh-vertex-buffer-placeholder"),
                    size: 4,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let index_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("mesh-index-buffer-placeholder"),
                    size: 4,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                while self.mesh_buffers.len() <= idx {
                    self.mesh_buffers.push(GpuMesh {
                        vertex_buffer: vertex_buffer.clone(),
                        index_buffer: index_buffer.clone(),
                        vertex_capacity: 4,
                        index_capacity: 4,
                        version: u64::MAX,
                    });
                }
            }
            self.mesh_buffers[idx] = gpu_mesh;
        }
        if self.mesh_buffers[idx].version != mesh.version {
            let vertex_buffer = self.mesh_buffers[idx].vertex_buffer.clone();
            let index_buffer = self.mesh_buffers[idx].index_buffer.clone();
            self.queue
                .write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&mesh.vertices));
            self.queue
                .write_buffer(&index_buffer, 0, bytemuck::cast_slice(&mesh.indices));
            self.mesh_buffers[idx].version = mesh.version;
        }
    }

    /// Bind group de material para o item `idx` (cache por texturas).
    fn material_bind_group_for(&mut self, scene: &Scene, idx: usize) -> wgpu::BindGroup {
        let (albedo_ref, lightmap_ref) = if idx < scene.meshes.len() {
            let m = &scene.meshes[idx].material;
            (m.albedo_ref, m.lightmap_ref)
        } else {
            (-1, -1)
        };
        let key = (albedo_ref, lightmap_ref);
        if let Some(bg) = self.material_bind_groups.get(&key) {
            return bg.clone();
        }
        let albedo_view = self.texture_view_for(albedo_ref);
        let lightmap_view = if lightmap_ref >= 0 {
            self.texture_view_for(lightmap_ref)
        } else {
            self.lightmap_view.clone()
        };
        // Precisa de referencias estaticas para o bind group; clona as views
        // para variaveis locais e cria o grupo.
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material-bind-group"),
            layout: &self.material_layout,
            entries: &[
                buffer_entry(0, &self.material_buffer),
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&albedo_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&lightmap_view),
                },
                buffer_entry(4, &self.lights_buffer),
                buffer_entry(5, &self.bones_buffer),
            ],
        });
        self.material_bind_groups.insert(key, bg.clone());
        bg
    }


    /// View da textura para uma referencia (gera procedural se ausente).
    fn texture_view_for(&mut self, texture_ref: i32) -> wgpu::TextureView {
        if texture_ref < 0 {
            return self.fallback_view.clone();
        }
        if let Some(tex) = self.textures.get(&texture_ref) {
            return tex.view.clone();
        }
        // Procedural deterministico por referencia (demo). Na Phase 08 as
        // texturas reais dos pacotes sao populadas a partir do VFS.
        let seed = (texture_ref.unsigned_abs() % 8) as u8;
        let palette: [[u8; 4]; 8] = [
            [180, 60, 50, 255],
            [60, 140, 60, 255],
            [60, 80, 180, 255],
            [180, 160, 60, 255],
            [120, 120, 120, 255],
            [160, 80, 160, 255],
            [80, 160, 160, 255],
            [200, 200, 200, 255],
        ];
        let color = palette[seed as usize];
        let decoded = DecodedTexture {
            width: 64,
            height: 64,
            rgba: color.to_vec().repeat(64 * 64),
        };
        let (texture, view) =
            upload_texture(&self.device, &self.queue, &decoded, "albedo-texture");
        self.textures.insert(
            texture_ref,
            GpuTexture { texture, view: view.clone() },
        );
        view
    }

    /// Bind group de tela (cena + bloom).
    fn screen_bind_group(
        &self,
        scene_view: &wgpu::TextureView,
        bloom_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("screen-bind-group"),
            layout: &self.textures_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scene_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(bloom_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// (Re)cria os render targets se o tamanho mudou.
    fn ensure_targets(&mut self, screen_w: u32, screen_h: u32) {
        let (internal_w, internal_h) = self.opts.internal_size(screen_w, screen_h);
        if self.target_size == (internal_w, internal_h) && self.scene_texture.is_some() {
            return;
        }
        self.target_size = (internal_w, internal_h);
        let samples = self.msaa_samples.max(1);
        let (scene_texture, scene_view) = make_target(
            &self.device,
            internal_w,
            internal_h,
            wgpu::TextureFormat::Rgba16Float,
            samples,
            "scene-target",
        );
        self.scene_texture = Some(scene_texture);
        self.scene_view = Some(scene_view);
        if samples > 1 {
            let (msaa_texture, msaa_view) = make_target(
                &self.device,
                internal_w,
                internal_h,
                wgpu::TextureFormat::Rgba16Float,
                samples,
                "msaa-target",
            );
            self.msaa_texture = Some(msaa_texture);
            self.msaa_view = Some(msaa_view);
        } else {
            self.msaa_texture = None;
            self.msaa_view = None;
        }
        let (depth_texture, depth_view) = make_target(
            &self.device,
            internal_w,
            internal_h,
            wgpu::TextureFormat::Depth32Float,
            samples,
            "depth-target",
        );
        self.depth_texture = Some(depth_texture);
        self.depth_view = Some(depth_view);
        let bloom_w = (internal_w / 2).max(1);
        let bloom_h = (internal_h / 2).max(1);
        let (bloom_a_texture, bloom_a_view) = make_target(
            &self.device,
            bloom_w,
            bloom_h,
            wgpu::TextureFormat::Rgba16Float,
            1,
            "bloom-a-target",
        );
        self.bloom_a_texture = Some(bloom_a_texture);
        self.bloom_a_view = Some(bloom_a_view);
        let (bloom_b_texture, bloom_b_view) = make_target(
            &self.device,
            bloom_w,
            bloom_h,
            wgpu::TextureFormat::Rgba16Float,
            1,
            "bloom-b-target",
        );
        self.bloom_b_texture = Some(bloom_b_texture);
        self.bloom_b_view = Some(bloom_b_view);
    }
}

// ---------------------------------------------------------------------------
// Helpers de criacao (layouts, pipelines, buffers, texturas).
// ---------------------------------------------------------------------------

/// Entrada de uniform **com offset dinamico** (um bloco por item de desenho).
fn dynamic_uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(128),
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn buffer_entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer,
            offset: 0,
            size: None,
        }),
    }
}

fn make_uniform_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn static_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    static ATTRS: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x2,
    ];
    wgpu::VertexBufferLayout {
        array_stride: 10 * 4,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: ATTRS,
    }
}

fn skinned_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    static ATTRS: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
        4 => Float32x4,
    ];
    wgpu::VertexBufferLayout {
        array_stride: 16 * 4,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: ATTRS,
    }
}

fn particle_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    static ATTRS: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x2,
        2 => Float32x4,
        3 => Float32,
    ];
    wgpu::VertexBufferLayout {
        array_stride: 10 * 4,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: ATTRS,
    }
}

fn canvas_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    static ATTRS: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32x4,
    ];
    wgpu::VertexBufferLayout {
        array_stride: 8 * 4,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: ATTRS,
    }
}

fn alpha_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn make_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    vs_entry: &str,
    fs_entry: &str,
    format: wgpu::TextureFormat,
    depth: bool,
    blend: wgpu::BlendState,
    vertex_layout: Option<wgpu::VertexBufferLayout<'_>>,
    samples: u32,
) -> wgpu::RenderPipeline {
    // O layout e copiado para dentro do pipeline pelo wgpu; o holder vive
    // ate o fim da chamada.
    let has_layout = vertex_layout.is_some();
    let single = [vertex_layout];
    let vertex_buffers: &[Option<wgpu::VertexBufferLayout<'_>>] = if has_layout {
        &single
    } else {
        &[]
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("postal2-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vs_entry),
            buffers: vertex_buffers,
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: if depth {
            Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            })
        } else {
            None
        },
        multisample: wgpu::MultisampleState {
            count: samples.max(1),
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

fn make_screen_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fs_entry: &str,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("postal2-screen-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_fullscreen"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: 1,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    decoded: &DecodedTexture,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let size = wgpu::Extent3d {
        width: decoded.width.max(1),
        height: decoded.height.max(1),
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &decoded.rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(decoded.width.max(1) * 4),
            rows_per_image: Some(decoded.height.max(1)),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn make_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    samples: u32,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// Desenha a mensagem de erro DENTRO do canvas usando o contexto 2D.
///
/// Movido de `gpu.rs` (Fase 03): so funciona enquanto o canvas ainda nao
/// foi inicializado com `getContext("webgpu")`.
pub fn draw_error_screen(canvas: &HtmlCanvasElement, window: &web_sys::Window, detail: &str) {
    let (bw, bh) = crate::sizing::compute_backing_size(
        canvas.client_width(),
        canvas.client_height(),
        window.device_pixel_ratio(),
    );
    canvas.set_width(bw);
    canvas.set_height(bh);

    let ctx = match canvas.get_context("2d") {
        Ok(Some(obj)) => obj.unchecked_into::<web_sys::CanvasRenderingContext2d>(),
        Ok(None) => {
            web_sys::console::log_1(
                &"[Postal2WASM] contexto 2D indisponivel; mensagem apenas no console".into(),
            );
            return;
        }
        Err(e) => {
            web_sys::console::log_1(
                &format!("[Postal2WASM] getContext(2d) falhou: {e:?}").into(),
            );
            return;
        }
    };

    let w = canvas.width() as f64;
    let h = canvas.height() as f64;
    ctx.set_fill_style_str("#101014");
    ctx.fill_rect(0.0, 0.0, w, h);

    let font_px = (h * 0.045).clamp(14.0, 40.0);
    ctx.set_font(&format!("bold {font_px}px monospace"));
    ctx.set_fill_style_str("#ffdddd");
    let lines = [
        "WebGPU indisponivel neste navegador.",
        "Atualize o navegador ou habilite a GPU (WebGPU).",
        detail,
    ];
    let mut y = h * 0.38;
    for line in lines {
        let _ = ctx.fill_text(line, w * 0.08, y);
        y += font_px * 1.6;
    }
}

