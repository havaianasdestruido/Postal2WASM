//! Shaders WGSL do renderer (Fase 06) — traducao do fixed-function do UE2.
//!
//! Ficam num modulo proprio (compilado tambem no host) para que os layouts
//! de uniform/varyings possam ser verificados por testes sem GPU: as regras
//! de alinhamento do WGSL (vec3 ocupa 16 bytes, mat4 64, array de struct
//! com stride alinhado a 16) divergem do layout "de Rust" e um struct maior
//! que o buffer correspondente e erro de validacao em tempo de execucao.
//!
//! * [`WORLD_SHADER`] — `vs_opaque`/`vs_skinned`/`vs_particle`/`vs_sky` e
//!   `fs_opaque` (difuso + lightmap + luzes dinamicas + especular + fog),
//!   `fs_particle`, `fs_sky` (gradiente + sol + fog de zona + cubemap).
//! * [`SCREEN_SHADER`] — `vs_fullscreen` + `fs_composite` (bloom, blur de
//!   dano, tela de morte, substancias, vinheta, saturacao, tonemap),
//!   `fs_bloom_bright`, `fs_blur_h`/`fs_blur_v`.
//! * [`CANVAS_SHADER`] — `vs_canvas`/`fs_canvas` (HUD `DrawTile`/`DrawText`).

/// Shader do mundo (opaco, esqueletal, particulas e ceu).
pub const WORLD_SHADER: &str = r#"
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
    // Reservado: 21..24 (84..96) e 24..32 (96..128). O bloco tem 128 bytes
    // exatos (ver `MATERIAL_UNIFORM_FLOATS`).
    _r1: vec3<f32>,
    _r2: vec4<f32>,
};

struct Light {
    position: vec3<f32>,
    light_type: f32,
    direction: vec3<f32>,
    radius: f32,
    color: vec3<f32>,
    brightness: f32,
    cone_cos: f32,
    // 52..64 = padding implicito: o struct ocupa 64 bytes (16 floats),
    // igual ao stride usado por `lights_uniforms`.
};

struct LightsUniforms {
    // header.x = quantidade de luzes ativas (4 floats = 16 bytes, o mesmo
    // cabecalho de `lights_uniforms`).
    header: vec4<f32>,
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
        if (f32(i) >= lights.header.x) { break; }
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
    if (material.mode > 2.5 && material.mode < 3.5 && lights.header.x > 0.5) {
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
pub const SCREEN_SHADER: &str = r#"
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
    // 68..96 reservado; 96..112 = padding final: bloco de 112 bytes dentro
    // do buffer de 128 (`POST_UNIFORM_FLOATS`).
    _r1: vec3<f32>,
    _r2: vec4<f32>,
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

/// Shader do canvas HUD (fonte bitmap).
pub const CANVAS_SHADER: &str = r#"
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
    let tex = textureSample(font_tex, font_sampler, clamp(input.uv, vec2<f32>(0.0), vec2<f32>(1.0)));
    let alpha = select(input.color.a * tex.a, input.color.a, input.uv.x < 0.0);
    return vec4<f32>(input.color.rgb, alpha);
}
"#;


#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::camera::CAMERA_UNIFORM_FLOATS;
    use crate::renderer::lightmap::{LIGHTS_UNIFORM_FLOATS, MAX_DYNAMIC_LIGHTS};
    use crate::renderer::material::MATERIAL_UNIFORM_FLOATS;
    use crate::renderer::post::POST_UNIFORM_FLOATS;
    use crate::renderer::sky::SKY_UNIFORM_FLOATS;

    /// Tamanho/alinhamento de um tipo WGSL em bytes.
    fn type_layout(ty: &str, src: &str) -> Option<(usize, usize)> {
        let ty = ty.trim();
        match ty {
            "f32" | "u32" | "i32" => Some((4, 4)),
            "vec2<f32>" => Some((8, 8)),
            "vec3<f32>" => Some((12, 16)),
            "vec4<f32>" => Some((16, 16)),
            "mat4x4<f32>" => Some((64, 16)),
            other => {
                if let Some(rest) = other.strip_prefix("array<") {
                    // array<T, N>
                    let inner = rest.trim_end_matches('>');
                    let (elem, count) = inner.rsplit_once(',')?;
                    let n: usize = count.trim().parse().ok()?;
                    let (size, align) = type_layout(elem, src)?;
                    let stride = round_up(size, align.max(16));
                    return Some((stride * n, align.max(16)));
                }
                // Struct declarada no mesmo shader.
                let (size, align) = struct_layout(src, other)?;
                Some((size, align))
            }
        }
    }

    fn round_up(value: usize, align: usize) -> usize {
        if align <= 1 {
            value
        } else {
            value.div_ceil(align) * align
        }
    }

    /// Divide os campos de um struct por virgulas de nivel zero (ignorando
    /// as virgulas dentro de `array<T, N>`), descartando comentarios.
    fn struct_fields(body: &str) -> Vec<String> {
        let mut cleaned = String::new();
        for line in body.lines() {
            let code = line.split("//").next().unwrap_or("");
            cleaned.push_str(code);
            cleaned.push('\n');
        }
        let mut fields = Vec::new();
        let mut depth = 0i32;
        let mut current = String::new();
        for ch in cleaned.chars() {
            match ch {
                '<' => {
                    depth += 1;
                    current.push(ch);
                }
                '>' => {
                    depth -= 1;
                    current.push(ch);
                }
                ',' if depth == 0 => {
                    fields.push(std::mem::take(&mut current));
                }
                _ => current.push(ch),
            }
        }
        fields.push(current);
        fields
            .into_iter()
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty())
            .collect()
    }

    /// Layout (tamanho, alinhamento) de `struct Nome { ... }` no shader.
    fn struct_layout(src: &str, name: &str) -> Option<(usize, usize)> {
        let needle = format!("struct {name} {{");
        let start = src.find(&needle)? + needle.len();
        let end = src[start..].find('}')? + start;
        let body = &src[start..end];
        let mut offset = 0usize;
        let mut max_align = 1usize;
        for field in struct_fields(body) {
            let (_, ty) = field.split_once(':')?;
            let ty = ty.trim();
            let (size, align) = type_layout(ty, src)?;
            max_align = max_align.max(align);
            offset = round_up(offset, align) + size;
        }
        Some((round_up(offset, max_align), max_align))
    }

    #[test]
    fn camera_uniform_fits_buffer() {
        let (size, align) = struct_layout(WORLD_SHADER, "CameraUniforms").expect("CameraUniforms");
        assert_eq!(align, 16);
        assert!(size <= CAMERA_UNIFORM_FLOATS * 4, "camera {size} B");
    }

    #[test]
    fn sky_uniform_matches_rust_layout() {
        let (size, _) = struct_layout(WORLD_SHADER, "SkyUniforms").expect("SkyUniforms");
        assert_eq!(size, SKY_UNIFORM_FLOATS * 4);
    }

    #[test]
    fn material_uniform_matches_rust_layout() {
        let (size, _) = struct_layout(WORLD_SHADER, "MaterialUniforms").expect("MaterialUniforms");
        assert_eq!(size, MATERIAL_UNIFORM_FLOATS * 4);
    }

    #[test]
    fn light_stride_matches_rust_layout() {
        let (size, _) = struct_layout(WORLD_SHADER, "Light").expect("Light");
        assert_eq!(size, 16 * 4);
        let (lights_size, _) = struct_layout(WORLD_SHADER, "LightsUniforms").expect("Lights");
        // 16 bytes de cabecalho + 8 luzes de 64 bytes.
        assert_eq!(lights_size, 16 + MAX_DYNAMIC_LIGHTS * size);
        assert!(lights_size <= LIGHTS_UNIFORM_FLOATS * 4);
    }

    #[test]
    fn bone_uniform_matches_buffer() {
        let (size, _) = struct_layout(WORLD_SHADER, "BoneUniforms").expect("BoneUniforms");
        assert_eq!(size, 64 * 64);
    }

    #[test]
    fn model_uniform_is_two_matrices() {
        let (size, _) = struct_layout(WORLD_SHADER, "ModelUniforms").expect("ModelUniforms");
        assert_eq!(size, 128);
    }

    #[test]
    fn post_uniform_fits_buffer() {
        let (size, _) = struct_layout(SCREEN_SHADER, "PostUniforms").expect("PostUniforms");
        assert!(size <= POST_UNIFORM_FLOATS * 4, "post {size} B");
    }

    #[test]
    fn world_shader_declares_expected_bindings() {
        for binding in [
            "@group(0) @binding(0) var<uniform> camera",
            "@group(0) @binding(1) var<uniform> sky",
            "@group(1) @binding(0) var<uniform> model",
            "@group(2) @binding(0) var<uniform> material",
            "@group(2) @binding(1) var albedo_tex",
            "@group(2) @binding(2) var albedo_sampler",
            "@group(2) @binding(3) var lightmap_tex",
            "@group(2) @binding(4) var<uniform> lights",
            "@group(2) @binding(5) var<uniform> bones",
        ] {
            assert!(WORLD_SHADER.contains(binding), "faltando: {binding}");
        }
    }

    #[test]
    fn screen_shader_declares_expected_bindings() {
        for binding in [
            "@group(0) @binding(0) var<uniform> post",
            "@group(1) @binding(0) var scene_tex",
            "@group(1) @binding(1) var bloom_tex",
            "@group(1) @binding(2) var screen_sampler",
        ] {
            assert!(SCREEN_SHADER.contains(binding), "faltando: {binding}");
        }
    }

    #[test]
    fn canvas_shader_declares_font_bindings() {
        assert!(CANVAS_SHADER.contains("@group(0) @binding(0) var font_tex"));
        assert!(CANVAS_SHADER.contains("@group(0) @binding(1) var font_sampler"));
    }

    #[test]
    fn entry_points_used_by_the_pipelines_exist() {
        for entry in ["vs_opaque", "vs_skinned", "vs_particle", "vs_sky", "fs_opaque", "fs_particle", "fs_sky"] {
            assert!(WORLD_SHADER.contains(&format!("fn {entry}(")), "mundo: {entry}");
        }
        for entry in ["vs_fullscreen", "fs_composite", "fs_bloom_bright", "fs_blur_h", "fs_blur_v"] {
            assert!(SCREEN_SHADER.contains(&format!("fn {entry}(")), "tela: {entry}");
        }
        for entry in ["vs_canvas", "fs_canvas"] {
            assert!(CANVAS_SHADER.contains(&format!("fn {entry}(")), "canvas: {entry}");
        }
    }

    #[test]
    fn vertex_locations_match_the_rust_vertex_layouts() {
        // Estatico: pos(0) normal(1) uv(2) lmuv(3) = 10 floats.
        assert!(WORLD_SHADER.contains("@location(3) lmuv: vec2<f32>"));
        // Esqueletal: pos(0) normal(1) uv(2) bones(3) weights(4) = 16 floats.
        assert!(WORLD_SHADER.contains("@location(3) bone_idx: vec4<f32>"));
        assert!(WORLD_SHADER.contains("@location(4) weights: vec4<f32>"));
        // Particulas: pos(0) uv(1) color(2) size(3) = 10 floats.
        assert!(WORLD_SHADER.contains("@location(3) size: f32"));
        // Canvas: pos(0) uv(1) color(2) = 8 floats.
        assert!(CANVAS_SHADER.contains("@location(2) color: vec4<f32>"));
    }

    #[test]
    fn eu2_material_modes_are_translated() {
        // Terreno (mode 8) faz blend das 4 camadas do atlas; especular (3)
        // usa o brilho; lightmap (2) e amostrado quando presente.
        assert!(WORLD_SHADER.contains("material.mode > 7.5"));
        assert!(WORLD_SHADER.contains("material.mode > 2.5"));
        assert!(WORLD_SHADER.contains("material.has_lightmap > 0.5"));
        assert!(WORLD_SHADER.contains("material.has_albedo > 0.5"));
    }
}
