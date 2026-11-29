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
use std::sync::atomic::{AtomicU8, Ordering};

use wasm_bindgen::JsCast;
use web_sys::HtmlCanvasElement;

use super::camera::{camera_uniforms, Camera};
use super::capture::{self, PixelStats};
use super::framegraph::FrameGraph;
use super::lightmap::lights_uniforms;
use super::material::material_uniforms;
use super::options::RenderOptions;
use super::post::post_uniforms;
use super::scene::{MeshKind, Scene};
use super::shaders::{CANVAS_SHADER, SCREEN_SHADER, WORLD_SHADER};
use super::sky::sky_uniforms;
use super::textures::{font_atlas, DecodedTexture};

/// Resultado do `map_async` do buffer de captura: 0 = aguardando, 1 = pronto,
/// 2 = erro. O callback nao pode capturar `self` (precisa ser `Send` na
/// assinatura do wgpu), entao ele so mexe neste estado global.
static CAPTURE_MAP: AtomicU8 = AtomicU8::new(0);
/// Resultado do `mapAsync` de diagnostico feito no `init`.
static MAP_PROBE: AtomicU8 = AtomicU8::new(MAP_IDLE);
/// Resultado do `mapAsync` do buffer de captura antes de qualquer copia.
static MAP_PROBE2: AtomicU8 = AtomicU8::new(MAP_IDLE);
/// Resultado do `mapAsync` de um buffer de 2 MB criado no `init` (mesmo
/// tamanho de uma captura).
static MAP_PROBE3: AtomicU8 = AtomicU8::new(MAP_IDLE);
/// Resultado do `mapAsync` de um buffer pequeno criado no meio do loop.
static MAP_PROBE4: AtomicU8 = AtomicU8::new(MAP_IDLE);
const MAP_IDLE: u8 = 0;
const MAP_OK: u8 = 1;
const MAP_ERR: u8 = 2;

/// Alinhamento/estrato dos uniforms por item (offset dinamico). O WebGPU
/// exige que o offset seja multiplo de `min_uniform_buffer_offset_alignment`
/// (256 e o valor garantido) e o bloco de material usa 128 bytes.
const UNIFORM_STRIDE: u64 = 256;
/// TEMPORARIO: modo de renderizacao para bisseccao no CI.
/// `globalThis.__POSTAL2_RENDER_MODE__`: `""`/0 = normal, 1 = sem present,
/// 2 = sem submit, 3 = sem desenhar nada.
fn debug_render_mode() -> u8 {
    let Ok(value) = js_sys::Reflect::get(&js_sys::global(), &"__POSTAL2_RENDER_MODE__".into())
    else {
        return 0;
    };
    value.as_f64().map(|v| v as u8).unwrap_or(0)
}

/// Frames que a leitura GPU->CPU pode levar antes de desistir (evita ficar
/// esperando para sempre se o `map_async` nunca resolver).
const MAX_CAPTURE_WAIT_FRAMES: u32 = 300;

/// Estado da leitura do frame composto (`?capture=1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureState {
    /// Captura desligada (padrao).
    Off,
    /// Ligada: a proxima composicao vai para a textura de captura.
    Requested,
    /// Diagnostico: mapeando o buffer recem-criado, antes de qualquer copia.
    ProbePending,
    /// Copia enviada; esperando o `map_async` resolver.
    Pending,
    /// Resumo publicado.
    Done,
    /// Desistiu (leitura falhou ou demorou demais).
    Failed,
}

impl CaptureState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Requested => "requested",
            Self::ProbePending => "probe",
            Self::Pending => "pending",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}
/// Slots por frame: 1 (ceu) + malhas visiveis. 32 * 256 B = 8 KB, dentro do
/// limite de `max_uniform_buffer_binding_size` do WebGPU (16 KB).
const MAX_DRAW_SLOTS: usize = 32;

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
    /// Referencia JS de `navigator.gpu`. Mantida viva de proposito: alguns
    /// navegadores amarram a "external instance reference" a ela, e sem isso
    /// `mapAsync` (leitura de pixels) falha com `AbortError`.
    js_gpu: wasm_bindgen::JsValue,
    /// Resultado do `mapAsync` de um buffer pequeno criado no `init`
    /// (diagnostico do smoke test).
    map_probe: Option<wgpu::Buffer>,
    /// Buffer de 2 MB mapeado no `init` (diagnostico).
    map_probe_big: Option<wgpu::Buffer>,
    /// Buffer pequeno mapeado no meio do loop (diagnostico).
    map_probe_late: Option<wgpu::Buffer>,
    /// Frames processados (agenda os diagnosticos).
    frames_seen: u32,
    /// O adapter tambem precisa viver: se for liberado, o Chromium derruba a
    /// referencia de instancia do Dawn e qualquer `mapAsync` posterior aborta
    /// com `AbortError` (mesmo efeito de descartar a instancia).
    adapter: wgpu::Adapter,
    /// A instancia PRECISA viver enquanto o renderer existir: no backend WebGPU
    /// da web, descartar a instancia invalida o "external instance reference" e
    /// qualquer `mapAsync` posterior (leitura de pixels) e abortado com
    /// `AbortError: A valid external Instance reference no longer exists`.
    instance: wgpu::Instance,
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
    // Leitura do frame composto (`?capture=1`, testes de fumaca).
    capture_texture: Option<wgpu::Texture>,
    capture_view: Option<wgpu::TextureView>,
    capture_buffer: Option<wgpu::Buffer>,
    capture_size: (u32, u32),
    capture_state: CaptureState,
    capture_wait_frames: u32,
    capture_stats: Option<PixelStats>,
}

impl WgpuRenderer {
    /// Inicializa o WebGPU e todos os pipelines. `Err(msg)` = WebGPU
    /// indisponivel (o chamador desenha a mensagem no canvas 2D).
    pub async fn init(canvas: HtmlCanvasElement, opts: &RenderOptions) -> Result<Self, String> {
        // Referencia JS de `navigator.gpu`, mantida no renderer (ver campo).
        let js_gpu = js_sys::Reflect::get(&js_sys::global(), &wasm_bindgen::JsValue::from_str("navigator"))
            .ok()
            .and_then(|nav| {
                js_sys::Reflect::get(&nav, &wasm_bindgen::JsValue::from_str("gpu")).ok()
            })
            .unwrap_or(wasm_bindgen::JsValue::UNDEFINED);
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
        // O WebGPU garante apenas 1 e 4 amostras; `clamped()` normaliza.
        let samples = opts.clamped().msaa_samples;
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

        // Diagnostico: um `mapAsync` trivial logo depois do `init` mostra se a
        // leitura de buffers funciona (e publica o resultado em
        // `globalThis.__POSTAL2_METRICS__.mapProbe`).
        let map_probe_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("map-probe"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        queue.write_buffer(&map_probe_buffer, 0, &[7u8; 256]);
        map_probe_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |result| {
                MAP_PROBE.store(
                    if result.is_ok() { MAP_OK } else { MAP_ERR },
                    Ordering::SeqCst,
                );
            });

        // Diagnostico 3: buffer grande (2 MB) mapeado ainda dentro do `init`.
        let big_probe = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("map-probe-big"),
            size: 2 * 1024 * 1024,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        big_probe.slice(..).map_async(wgpu::MapMode::Read, |result| {
            MAP_PROBE3.store(
                if result.is_ok() { MAP_OK } else { MAP_ERR },
                Ordering::SeqCst,
            );
        });

        web_sys::console::log_1(
            &format!("[Postal2WASM] init ok @{}", js_sys::Date::now()).into(),
        );

        Ok(Self {
            js_gpu,
            adapter,
            instance,
            map_probe: Some(map_probe_buffer),
            map_probe_big: Some(big_probe),
            map_probe_late: None,
            frames_seen: 0,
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
            capture_texture: None,
            capture_view: None,
            capture_buffer: None,
            capture_size: (0, 0),
            capture_state: if opts.capture_frame {
                CaptureState::Requested
            } else {
                CaptureState::Off
            },
            capture_wait_frames: 0,
            capture_stats: None,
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
            web_sys::console::log_1(
                &format!(
                    "[Postal2WASM] resize {width}x{height} @{}",
                    js_sys::Date::now()
                )
                .into(),
            );
        }
        self.ensure_targets(width, height);
    }

    /// Dimensao atual da superficie.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Renderiza um frame da cena.
    pub fn render(&mut self, scene: &Scene, camera: &Camera, time_s: f32) -> Result<(), String> {
        let mode = debug_render_mode();
        if mode == 3 {
            return Ok(());
        }

        // Diagnostico 4: um buffer pequeno mapeado no meio do loop confirma se
        // a leitura continua funcionando depois do `init`.
        self.frames_seen = self.frames_seen.saturating_add(1);
        if self.frames_seen == 1 {
            web_sys::console::log_1(
                &format!("[Postal2WASM] frame 1 @{}", js_sys::Date::now()).into(),
            );
        }
        if self.frames_seen == 60 && self.map_probe_late.is_none() {
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("map-probe-late"),
                size: 256,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&buffer, 0, &[7u8; 256]);
            buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
                MAP_PROBE4.store(
                    if result.is_ok() { MAP_OK } else { MAP_ERR },
                    Ordering::SeqCst,
                );
            });
            self.map_probe_late = Some(buffer);
        }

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
        if mode == 4 {
            // Bisseccao: apenas adquirir e apresentar a textura da superficie.
            self.queue.present(frame);
            return Ok(());
        }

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
        if mode == 5 {
            // Bisseccao: uniforms escritos, nenhum passe gravado.
            self.queue.present(frame);
            return Ok(());
        }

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

        // --- Pass E: composicao -> superficie (ou textura de captura) ---
        // Com `?capture=1` o resultado vai para uma textura propria, que e
        // copiada para a CPU para os testes de fumaca. A passada de HUD
        // continua indo para a superficie.
        let capture_target = if mode == 6 { None } else { self.prepare_capture() };
        {
            let bg = self.screen_bind_group(&scene_view, &bloom_a_view);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("composite-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: capture_target.as_ref().unwrap_or(&surface_view),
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

        // Copia GPU->CPU do frame capturado (apos o Pass F, que nao escreve
        // na textura de captura).
        if capture_target.is_some() {
            self.encode_capture_copy(&mut encoder);
        }

        if mode != 2 {
            self.queue.submit(Some(encoder.finish()));
        }
        if mode == 0 {
            self.queue.present(frame);
        }

        if mode != 2 && capture_target.is_some() {
            if let Some(buffer) = self.capture_buffer.as_ref() {
                CAPTURE_MAP.store(MAP_IDLE, Ordering::SeqCst);
                buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
                    match result {
                        Ok(()) => CAPTURE_MAP.store(MAP_OK, Ordering::SeqCst),
                        Err(e) => {
                            // Sem captura de `self`: o callback precisa ser
                            // `Send`, entao o erro e reportado aqui mesmo.
                            web_sys::console::log_1(
                                &format!("[Postal2WASM] captura: map_async: {e}").into(),
                            );
                            CAPTURE_MAP.store(MAP_ERR, Ordering::SeqCst);
                        }
                    }
                });
                self.capture_state = CaptureState::Pending;
                self.capture_wait_frames = 0;
            }
        }
        Ok(())
    }

    /// Cria (uma vez) a textura/buffer de captura no tamanho atual da
    /// superficie e devolve a view a usar como alvo da composicao.
    ///
    /// Devolve `None` quando a captura esta desligada, ja foi concluida ou
    /// esgotou as tentativas.
    fn prepare_capture(&mut self) -> Option<wgpu::TextureView> {
        // Single flight: so um frame em captura por vez (dois `map_async`
        // simultaneos no mesmo buffer seriam erro de validacao).
        if self.capture_state != CaptureState::Requested {
            return None;
        }
        let size = (self.config.width.max(1), self.config.height.max(1));
        if self.capture_view.is_none() || self.capture_size != size {
            let (width, height) = size;
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("capture-target"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // O mesmo formato da superficie: o pipeline de composicao foi
                // criado para ele.
                format: self.config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bytes_per_row = u64::from(capture::padded_bytes_per_row(width));
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("capture-buffer"),
                size: bytes_per_row * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            // Diagnostico: o buffer recem-criado (sem copia nenhuma) mapeia?
            MAP_PROBE2.store(MAP_IDLE, Ordering::SeqCst);
            buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
                MAP_PROBE2.store(
                    if result.is_ok() { MAP_OK } else { MAP_ERR },
                    Ordering::SeqCst,
                );
            });
            self.capture_texture = Some(texture);
            self.capture_view = Some(view);
            self.capture_buffer = Some(buffer);
            self.capture_size = size;
            self.capture_state = CaptureState::ProbePending;
            return None;
        }
        self.capture_view.clone()
    }

    /// Enfileira `copy_texture_to_buffer` do frame capturado.
    fn encode_capture_copy(&self, encoder: &mut wgpu::CommandEncoder) {
        let (Some(texture), Some(buffer)) =
            (self.capture_texture.as_ref(), self.capture_buffer.as_ref())
        else {
            return;
        };
        let (width, height) = self.capture_size;
        if width == 0 || height == 0 {
            return;
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(capture::padded_bytes_per_row(width)),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Resumo do frame capturado, quando a leitura GPU->CPU ja terminou.
    ///
    /// O chamador (loop do jogo) publica o resultado em
    /// `globalThis.__POSTAL2_CAPTURE__`.
    pub fn poll_capture(&mut self) -> Option<PixelStats> {
        if self.capture_state == CaptureState::Done {
            return self.capture_stats;
        }
        if self.capture_state == CaptureState::ProbePending {
            match MAP_PROBE2.load(Ordering::SeqCst) {
                MAP_OK => {
                    if let Some(buffer) = self.capture_buffer.as_ref() {
                        buffer.unmap();
                    }
                    // Probe ok: na proxima frame faz a copia de verdade.
                    self.capture_state = CaptureState::Requested;
                }
                MAP_ERR => self.capture_state = CaptureState::Failed,
                _ => {}
            }
            return None;
        }
        if self.capture_state != CaptureState::Pending {
            return None;
        }
        match CAPTURE_MAP.swap(MAP_IDLE, Ordering::SeqCst) {
            MAP_OK => {}
            MAP_ERR => {
                web_sys::console::log_1(
                    &"[Postal2WASM] captura: map_async do buffer falhou".into(),
                );
                self.capture_state = CaptureState::Failed;
                return None;
            }
            _ => {
                self.capture_wait_frames += 1;
                if self.capture_wait_frames > MAX_CAPTURE_WAIT_FRAMES {
                    web_sys::console::log_1(
                        &format!(
                            "[Postal2WASM] captura: map_async nao resolveu em {} frames",
                            self.capture_wait_frames
                        )
                        .into(),
                    );
                    self.capture_state = CaptureState::Failed;
                }
                return None;
            }
        }
        let (Some(buffer), (width, height)) = (self.capture_buffer.as_ref(), self.capture_size)
        else {
            return None;
        };
        let slice = buffer.slice(..);
        let Ok(data) = slice.get_mapped_range() else {
            web_sys::console::log_1(
                &"[Postal2WASM] captura: get_mapped_range falhou".into(),
            );
            self.capture_state = CaptureState::Failed;
            return None;
        };
        let swapped = matches!(
            self.config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let stats = capture::analyze(&data, width, height, swapped);
        drop(data);
        buffer.unmap();
        self.capture_stats = stats;
        self.capture_state = if stats.is_some() {
            CaptureState::Done
        } else {
            CaptureState::Failed
        };
        stats
    }

    /// Estado atual da leitura do frame composto (para o smoke test).
    pub fn capture_state(&self) -> CaptureState {
        self.capture_state
    }

    /// Resultado dos `mapAsync` de diagnostico, no formato
    /// `init:ok big:error late:pending cap:error`.
    pub fn map_probe(&self) -> String {
        fn name(v: u8) -> &'static str {
            match v {
                MAP_OK => "ok",
                MAP_ERR => "error",
                _ => "pending",
            }
        }
        format!(
            "init:{} big:{} late:{} cap:{}",
            name(MAP_PROBE.load(Ordering::SeqCst)),
            name(MAP_PROBE3.load(Ordering::SeqCst)),
            name(MAP_PROBE4.load(Ordering::SeqCst)),
            name(MAP_PROBE2.load(Ordering::SeqCst)),
        )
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
        // A cena e SEMPRE single-sample: ela e o `resolve_target` do MSAA e a
        // fonte amostrada pelo composite (um resolve target com 4 amostras e
        // erro de validacao).
        let (scene_texture, scene_view) = make_target(
            &self.device,
            internal_w,
            internal_h,
            wgpu::TextureFormat::Rgba16Float,
            1,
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

