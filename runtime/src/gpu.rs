//! Contexto WebGPU do esqueleto (Fase 03): surface, pipeline e frame.
//!
//! Ordem de inicializacao proposital para que TODA falha antes de tocar o
//! canvas caia num caminho que ainda permite desenhar a mensagem de erro em
//! 2D dentro do canvas (requisito da Fase 03 / ADR-006):
//!
//! 1. `Instance` (nunca falha);
//! 2. `request_adapter` — sem `navigator.gpu`/adapter aqui o canvas ainda
//!    nao foi tocado;
//! 3. `request_device` — idem;
//! 4. `create_surface` — a chamada `getContext("webgpu")` so acontece aqui
//!    e, quando retorna `null` (WebGPU ausente), o canvas NAO e inicializado,
//!    entao o fallback 2D continua disponivel;
//! 5. configuracao + pipelines.
//!
//! Depois que o contexto webgpu existe, uma falha rara (ex.: nenhum formato
//! suportado) so consegue logar no console — ver `draw_error_screen`.

use std::borrow::Cow;

use wasm_bindgen::JsCast;
use web_sys::HtmlCanvasElement;

/// Shader unico: `vs_main`/`fs_main` para o triangulo e para o HUD.
const SHADER: &str = r#"
struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
) -> VsOut {
    var out: VsOut;
    out.position = vec4<f32>(pos, 0.0, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    return input.color;
}
"#;

/// 6 floats (pos + cor) por vertice — mesmo layout do HUD.
const FLOATS_PER_VERTEX: usize = 6;
const TRIANGLE_BYTES: u64 = 3 * FLOATS_PER_VERTEX as u64 * 4;
/// Buffer do HUD (vertex + copy dst) — folga para dezenas de digitos.
const HUD_BUFFER_BYTES: u64 = 64 * 1024;

pub struct GpuContext {
    instance: wgpu::Instance,
    canvas: HtmlCanvasElement,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    triangle_buffer: wgpu::Buffer,
    hud_buffer: wgpu::Buffer,
}

impl GpuContext {
    /// Inicializa o WebGPU. `Err(msg)` significa WebGPU indisponivel — o
    /// chamador desenha `msg` dentro do canvas (2D) nesta ordem de falha.
    pub async fn init(canvas: HtmlCanvasElement) -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());

        // 1) Adapter antes de tocar o canvas: sem WebGPU o erro acontece aqui.
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                force_fallback_adapter: false,
                // Compatibilidade com a surface e checada depois; no navegador
                // ha um unico adapter WebGPU, entao None e seguro (e mantem o
                // canvas intacto ate o device existir).
                compatible_surface: None,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("adapter WebGPU indisponivel: {e}"))?;

        // 2) Device antes de tocar o canvas.
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("postal2-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            })
            .await
            .map_err(|e| format!("device WebGPU indisponivel: {e}"))?;

        // 3) Surface = primeiro toque no canvas (getContext("webgpu")).
        //    Se voltar null (navegador sem WebGPU), o canvas continua limpo
        //    e o fallback 2D la embaixo continua valendo.
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| format!("surface do canvas indisponivel: {e}"))?;

        let config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or_else(|| "surface sem formatos suportados para o adapter".to_string())?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("postal2-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SHADER)),
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("postal2-pipeline-layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });

        let vertex_attrs = wgpu::vertex_attr_array![
            0 => Float32x2,
            1 => Float32x4,
        ];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: FLOATS_PER_VERTEX as wgpu::BufferAddress * 4,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &vertex_attrs,
        };

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("postal2-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(vertex_layout)],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(config.format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let triangle_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("postal2-triangle"),
            size: TRIANGLE_BYTES,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let hud_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("postal2-hud"),
            size: HUD_BUFFER_BYTES,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            instance,
            canvas,
            device,
            queue,
            surface,
            config,
            pipeline,
            triangle_buffer,
            hud_buffer,
        })
    }

    /// Reconfigura a surface para o novo tamanho (em pixels de dispositivo).
    /// Dimensoes 0 (minimizado/oculta) sao ignoradas; minimo 1x1.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.config.width == width && self.config.height == height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Dimensao atual do swapchain (pixels de dispositivo).
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Renderiza um frame: fundo animado, triangulo e (opcional) o HUD.
    ///
    /// `hud_verts` = Some((dados NDC, contagem de vertices)).
    pub fn render(
        &mut self,
        triangle: &[f32],
        hud_verts: Option<(&[f32], u32)>,
        clear: wgpu::Color,
    ) -> Result<(), String> {
        if triangle.len() >= FLOATS_PER_VERTEX * 3 {
            self.queue.write_buffer(
                &self.triangle_buffer,
                0,
                bytemuck::cast_slice(&triangle[..FLOATS_PER_VERTEX * 3]),
            );
        }
        if let Some((data, _)) = hud_verts {
            let bytes = data.len() * 4;
            if bytes > 0 && (bytes as u64) <= self.hud_buffer.size() {
                self.queue
                    .write_buffer(&self.hud_buffer, 0, bytemuck::cast_slice(data));
            }
        }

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
                self.surface = self
                    .instance
                    .create_surface(wgpu::SurfaceTarget::Canvas(self.canvas.clone()))
                    .map_err(|e| format!("recriar surface: {e}"))?;
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err("WebGPU reportou erro de validacao ao adquirir textura".to_string());
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("postal2-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("postal2-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            pass.set_pipeline(&self.pipeline);
            pass.set_vertex_buffer(0, self.triangle_buffer.slice(..));
            pass.draw(0..3, 0..1);

            if let Some((_, vertex_count)) = hud_verts {
                if vertex_count > 0 {
                    pass.set_vertex_buffer(0, self.hud_buffer.slice(..));
                    pass.draw(0..vertex_count, 0..1);
                }
            }
        }

        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }
}

/// Desenha a mensagem de erro DENTRO do canvas usando o contexto 2D.
///
/// So funciona enquanto o canvas ainda nao foi inicializado com
/// `getContext("webgpu")` — por isso o `GpuContext::init` faz adapter/device
/// antes da surface. Se o contexto 2D nao estiver disponivel, cai no console.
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
