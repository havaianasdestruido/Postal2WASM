//! Aplicacao (Fases 03-06): boot, gestos fullscreen/Pointer Lock, resize,
//! pausa por visibilidade, entrada (mouse look + WASD), metricas e o loop
//! de frames que alimenta o renderer WebGPU da Fase 06.
//!
//! Todo o estado vive em `Rc<RefCell<State>>` mantido vivo pelos proprios
//! closures de evento (ciclo intencional: o runtime dura enquanto a pagina).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, HtmlCanvasElement, Window};

use crate::metrics::{FrameMetrics, FrameReport};
use crate::fixed_step::{interpolate_camera, FixedClock};
use crate::renderer::camera::Camera;
use crate::renderer::canvas2d::{Canvas, TextAlign};
use crate::renderer::gpu::{self, WgpuRenderer};
use crate::renderer::input::{CameraController, InputState};
use crate::renderer::options::RenderOptions;
use crate::renderer::scene::Scene;
use crate::sizing;

type StateRc = Rc<RefCell<State>>;

/// Convert UE coordinates (forward X, left Y, up Z) to Web Audio coordinates.
fn audio_vector(v: [f32; 3], scale: f32) -> js_sys::Array {
    js_sys::Array::of3(
        &JsValue::from_f64(f64::from(-v[1] * scale)),
        &JsValue::from_f64(f64::from(v[2] * scale)),
        &JsValue::from_f64(f64::from(-v[0] * scale)),
    )
}

fn update_audio_listener(camera: &Camera) {
    let global = js_sys::global();
    let Ok(host) = js_sys::Reflect::get(&global, &JsValue::from_str("__POSTAL2_AUDIO__")) else {
        return;
    };
    let Ok(method) = js_sys::Reflect::get(&host, &JsValue::from_str("updateListener")) else {
        return;
    };
    let Ok(method) = method.dyn_into::<js_sys::Function>() else {
        return;
    };
    // Use 100 UE units per audio distance unit.
    let _ = method.call3(
        &host,
        &audio_vector(camera.position, 0.01),
        &audio_vector(camera.forward(), 1.0),
        &audio_vector(camera.up(), 1.0),
    );
}
/// O closure de `requestAnimationFrame` mora FORA do `State` para o proprio
/// closure poder emprestar o estado sem auto-referencia.
type FrameCbRc = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

/// Tentativas de reentrada do Pointer Lock apos perda (evita loop infinito
/// quando o navegador recusa a requisicao).
const MAX_POINTER_LOCK_RETRIES: u32 = 3;

thread_local! {
    static STARTED: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

/// Ponto de entrada chamado por `postal2_start` (glue wasm-bindgen).
pub fn start(debug: bool) {
    if STARTED.with(|started| started.replace(true)) {
        web_sys::console::log_1(
            &"[Postal2WASM] postal2_start ja foi chamado; ignorando.".into(),
        );
        return;
    }

    let Some(window) = web_sys::window() else {
        web_sys::console::log_1(&"[Postal2WASM] window indisponivel.".into());
        return;
    };
    let Some(document) = window.document() else {
        web_sys::console::log_1(&"[Postal2WASM] document indisponivel.".into());
        return;
    };
    let Some(canvas_element) = document.get_element_by_id("canvas") else {
        web_sys::console::log_1(
            &"[Postal2WASM] elemento #canvas nao encontrado.".into(),
        );
        return;
    };
    let Ok(canvas) = canvas_element.dyn_into::<HtmlCanvasElement>() else {
        web_sys::console::log_1(&"[Postal2WASM] #canvas nao e um <canvas>.".into());
        return;
    };

    wasm_bindgen_futures::spawn_local(boot(window, document, canvas, debug));
}

async fn boot(window: Window, document: Document, canvas: HtmlCanvasElement, debug: bool) {
    // Tamanho inicial do buffer ANTES de qualquer getContext(...).
    let (bw, bh) = sizing::compute_backing_size(
        canvas.client_width(),
        canvas.client_height(),
        window.device_pixel_ratio(),
    );
    canvas.set_width(bw);
    canvas.set_height(bh);

    // Opcoes vem da query string (`?quality=low&fov=100&debug`); a
    // persistencia em INI/localStorage entra na Phase 09.
    let search = window
        .location()
        .search()
        .unwrap_or_default();
    let opts = RenderOptions::from_query(&search);
    if debug {
        web_sys::console::log_1(
            &format!(
                "[Postal2WASM] opcoes: res={} fov={} vsync={} quality={} msaa={} bloom={} capture={}",
                opts.internal_resolution_scale,
                opts.fov_deg,
                opts.vsync,
                opts.quality.name(),
                opts.msaa_samples,
                opts.bloom_enabled,
                opts.capture_frame
            )
            .into(),
        );
    }

    match WgpuRenderer::init(canvas.clone(), &opts).await {
        Ok(renderer) => {
            let state = Rc::new(RefCell::new(State::new(
                window, document, canvas, renderer, debug, opts,
            )));
            state.borrow_mut().controller = CameraController::from_query(&search);
            // A surface nasce 1x1 no init; ajusta para o tamanho real ja.
            state.borrow_mut().resize_to_fit();

            let frame_cb: FrameCbRc = Rc::new(RefCell::new(None));
            install_listeners(&state, &frame_cb);
            start_frame_loop(&state, &frame_cb);
        }
        Err(message) => {
            web_sys::console::log_1(
                &format!("[Postal2WASM] WebGPU indisponivel: {message}").into(),
            );
            gpu::draw_error_screen(&canvas, &window, &message);
        }
    }
}

struct State {
    window: Window,
    document: Document,
    canvas: HtmlCanvasElement,
    renderer: WgpuRenderer,
    debug: bool,
    opts: RenderOptions,

    metrics: FrameMetrics,
    last_time_ms: Option<f64>,
    clock: FixedClock,
    previous_camera: Camera,
    paused: bool,
    frame_id: Option<i32>,

    pointer_lock_retries: u32,
    gamepad_was_pressed: bool,

    /// Camera UE2 (posicao + rotador) e controlador de entrada.
    camera: Camera,
    controller: CameraController,
    input: InputState,
    /// Cena de demonstracao da Fase 06 (BSP + malhas + particulas + HUD).
    scene: Scene,
    /// HUD base (sem as linhas de debug), clonado por frame.
    hud_base: Canvas,
    /// Estado do RNG deterministico das particulas.
    rng: u32,
    /// Tempo acumulado para animacao.
    elapsed: f32,

    hud_fps: f32,
    hud_ms: f32,

    /// Closures de eventos — mantidos vivos aqui.
    listeners: Vec<Closure<dyn FnMut(Event)>>,
    /// Nunca lido: o valor existe so para manter vivo o `ResizeObserver` e o
    /// closure dele (derrubar o Closure invalidaria a chamada do navegador).
    #[allow(dead_code)]
    resize_observer: Option<(web_sys::ResizeObserver, Closure<dyn FnMut(js_sys::Array)>)>,
    /// Registracoes `matchMedia("(resolution: ...dppx)")`, uma por dpr visto;
    /// nunca sao removidas para o closure nao morrer com a lista viva
    /// (tambem e keep-alive: o navegador segura a referencia JS).
    #[allow(dead_code)]
    dpr_registrations: Vec<(web_sys::MediaQueryList, Closure<dyn FnMut(Event)>)>,
}

impl State {
    fn new(
        window: Window,
        document: Document,
        canvas: HtmlCanvasElement,
        renderer: WgpuRenderer,
        debug: bool,
        opts: RenderOptions,
    ) -> Self {
        let scene = Scene::demo();
        let hud_base = scene.canvas.clone();
        // Camera no ponto de vista da demo, olhando para o centro da sala.
        let spawn = crate::renderer::scene::demo_camera_position(0.0);
        let dir = [-spawn[0], -spawn[1], -spawn[2] + 100.0];
        let rotation = crate::vm::value::vector_to_rotator(dir[0], dir[1], dir[2]);
        let mut camera = Camera::new(spawn, rotation);
        camera.fov_deg = opts.fov_deg;

        Self {
            window,
            document,
            canvas,
            renderer,
            debug,
            opts,
            metrics: FrameMetrics::new(1.0),
            last_time_ms: None,
            clock: FixedClock::new(60, 6),
            previous_camera: camera,
            paused: false,
            frame_id: None,
            pointer_lock_retries: 0,
            gamepad_was_pressed: false,
            camera,
            controller: CameraController::default(),
            input: InputState::default(),
            scene,
            hud_base,
            rng: 0x1234_5678,
            elapsed: 0.0,
            hud_fps: 0.0,
            hud_ms: 0.0,
            listeners: Vec::new(),
            resize_observer: None,
            dpr_registrations: Vec::new(),
        }
    }

    /// Primeiro gesto (clique/tecla/botao de gamepad): entra em fullscreen.
    /// O Pointer Lock e pedido no `fullscreenchange` em seguida.
    fn on_gesture(&mut self) {
        if self.document.fullscreen_element().is_some() {
            return;
        }
        if let Err(e) = self.canvas.request_fullscreen() {
            if self.debug {
                web_sys::console::log_1(
                    &format!("[Postal2WASM] requestFullscreen recusado: {e:?}").into(),
                );
            }
        }
    }

    fn request_pointer_lock(&mut self) {
        if self.document.pointer_lock_element().is_some() {
            self.pointer_lock_retries = 0;
            return;
        }
        if self.pointer_lock_retries >= MAX_POINTER_LOCK_RETRIES {
            return;
        }
        self.pointer_lock_retries += 1;
        self.canvas.request_pointer_lock();
    }

    /// `fullscreenchange`/`pointerlockchange`: (re)entra no Pointer Lock
    /// enquanto estiver em fullscreen e a aba visivel.
    fn on_pointer_lock_change(&mut self) {
        if self.document.pointer_lock_element().is_some() {
            self.pointer_lock_retries = 0;
            return;
        }
        // Perdeu o lock: solta as teclas para o jogador nao "andar sozinho".
        self.input.clear();
        if self.document.fullscreen_element().is_some() && !self.document.hidden() {
            self.request_pointer_lock();
        }
    }

    /// Tecla pressionada/solta (movimento da camera).
    fn on_key(&mut self, code: &str, pressed: bool) {
        if self.input.apply_key(code, pressed) {
            return;
        }
        if pressed && code == "KeyR" {
            // Recarrega a cena de demonstracao (util para depurar).
            self.scene = Scene::demo();
            self.hud_base = self.scene.canvas.clone();
        }
    }

    /// Mouse look com o Pointer Lock ativo.
    fn on_mouse_move(&mut self, movement_x: f64, movement_y: f64) {
        if self.document.pointer_lock_element().is_none() {
            return;
        }
        if !movement_x.is_finite() || !movement_y.is_finite() {
            return;
        }
        self.controller
            .mouse_look(&mut self.camera, movement_x as f32, movement_y as f32);
    }

    /// Pausa o loop (aba oculta): cancela o proximo `requestAnimationFrame`.
    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.clock.reset();
        self.previous_camera = self.camera;
        self.input.clear();
        if let Some(id) = self.frame_id.take() {
            let _ = self.window.cancel_animation_frame(id);
        }
    }

    /// Retoma o loop (aba visivel): recalibra o tempo e o tamanho.
    /// Retorna `true` quando quem chamou precisa agendar um novo frame.
    fn resume(&mut self) -> bool {
        if !self.paused {
            return false;
        }
        self.paused = false;
        self.last_time_ms = None;
        self.clock.reset();
        self.previous_camera = self.camera;
        self.metrics.reset();
        self.resize_to_fit();
        true
    }

    /// Sincroniza backing store (css * dpr) e a surface do WebGPU.
    fn resize_to_fit(&mut self) {
        let (w, h) = sizing::compute_backing_size(
            self.canvas.client_width(),
            self.canvas.client_height(),
            self.window.device_pixel_ratio(),
        );
        if self.canvas.width() != w {
            self.canvas.set_width(w);
        }
        if self.canvas.height() != h {
            self.canvas.set_height(h);
        }
        self.renderer.resize(w, h);
    }

    /// Atualiza o HUD do Canvas: linhas de debug (so com `?debug`) sobre o
    /// HUD base da cena.
    fn refresh_canvas(&mut self) {
        self.scene.canvas = self.hud_base.clone();
        if !self.debug {
            return;
        }
        let pos = self.camera.position;
        self.scene.canvas.draw_text(
            12.0,
            100.0,
            &format!("FPS {:.0}", self.hud_fps),
            1.0,
            [0.4, 1.0, 0.4, 1.0],
            TextAlign::Left,
        );
        self.scene.canvas.draw_text(
            12.0,
            120.0,
            &format!("MS {:.2}", self.hud_ms),
            1.0,
            [0.4, 1.0, 0.4, 1.0],
            TextAlign::Left,
        );
        self.scene.canvas.draw_text(
            12.0,
            140.0,
            &format!("POS {:.0} {:.0} {:.0}", pos[0], pos[1], pos[2]),
            1.0,
            [0.7, 0.9, 1.0, 1.0],
            TextAlign::Left,
        );
    }

    fn on_frame(&mut self, now_ms: f64) {
        let dt = match self.last_time_ms {
            Some(prev) if now_ms > prev => (now_ms - prev) * 0.001,
            _ => 0.0,
        };
        self.last_time_ms = Some(now_ms);
        let plan = self.clock.advance(now_ms);

        if dt > 0.0 {
            if let Some(report) = self.metrics.push(dt) {
                self.hud_fps = report.fps;
                self.hud_ms = report.frame_ms;
                self.publish_metrics(&report);
                if self.debug {
                    web_sys::console::log_1(
                        &format!(
                            "[Postal2WASM] fps={:.1} frame_ms={:.2} max_ms={:.2} frames={}",
                            report.fps, report.frame_ms, report.max_frame_ms, report.frames
                        )
                        .into(),
                    );
                }
            }
        }

        self.poll_gamepad_gesture();

        self.camera.fov_deg = self.opts.fov_deg;
        for _ in 0..plan.steps {
            self.previous_camera = self.camera;
            self.elapsed += plan.step_seconds;
            self.controller.update(&mut self.camera, &self.input, plan.step_seconds);

            // Advance particles on the same fixed clock as movement.
            let right = self.camera.right();
            let up = self.camera.up();
            let mut rng_state = self.rng;
            let mut rng = || {
                rng_state = rng_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (rng_state >> 8) as f32 / 16_777_216.0
            };
            self.scene.update_particles(plan.step_seconds, &mut rng, right, up);
            self.rng = rng_state;
        }
        let render_camera = interpolate_camera(self.previous_camera, self.camera, plan.alpha);
        update_audio_listener(&render_camera);

        self.refresh_canvas();

        if let Err(e) = self
            .renderer
            .render(&self.scene, &render_camera, self.elapsed)
        {
            web_sys::console::log_1(&format!("[Postal2WASM] render: {e}").into());
        }

        // `?capture=1`: publica o resumo dos pixels do frame composto.
        if let Some(stats) = self.renderer.poll_capture() {
            self.publish_capture(&stats);
        }
    }

    /// Borda de descida do botao de gamepad conta como gesto de fullscreen.
    fn poll_gamepad_gesture(&mut self) {
        let pressed = gamepad_any_button_pressed(&self.window);
        if pressed && !self.gamepad_was_pressed {
            self.on_gesture();
        }
        self.gamepad_was_pressed = pressed;
    }

    /// Publica `globalThis.__POSTAL2_CAPTURE__` com o resumo do frame lido da
    /// GPU (`?capture=1`). Os testes de fumaca usam isso para provar que o
    /// renderer desenhou de verdade, e nao apenas que o loop roda.
    fn publish_capture(&self, stats: &crate::renderer::capture::PixelStats) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), value);
        };
        set("width", &JsValue::from(stats.width));
        set("height", &JsValue::from(stats.height));
        set("meanLuma", &JsValue::from(stats.mean_luma));
        set("distinctColors", &JsValue::from(stats.distinct_colors));
        set("litPercent", &JsValue::from(stats.lit_percent));
        set("samples", &JsValue::from(stats.samples));
        set(
            "rendered",
            &JsValue::from_bool(crate::renderer::capture::looks_rendered(stats)),
        );
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_CAPTURE__"),
            &obj,
        );
        if self.debug {
            web_sys::console::log_1(
                &format!(
                    "[Postal2WASM] captura: {}x{} luma={} cores={} acesos={}% renderizou={}",
                    stats.width,
                    stats.height,
                    stats.mean_luma,
                    stats.distinct_colors,
                    stats.lit_percent,
                    crate::renderer::capture::looks_rendered(stats),
                )
                .into(),
            );
        }
    }

    /// Publica `globalThis.__POSTAL2_METRICS__` (invisivel; util para debug
    /// e testes). O log no console so acontece com `?debug`.
    fn publish_metrics(&self, report: &FrameReport) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), value);
        };
        set("fps", &JsValue::from_f64(report.fps as f64));
        set("frameMs", &JsValue::from_f64(report.frame_ms as f64));
        set("maxFrameMs", &JsValue::from_f64(report.max_frame_ms as f64));
        set("frames", &JsValue::from(report.frames));
        let (w, h) = self.renderer.size();
        set("width", &JsValue::from(w));
        set("height", &JsValue::from(h));
        set("dpr", &JsValue::from_f64(self.window.device_pixel_ratio()));
        set(
            "fullscreen",
            &JsValue::from_bool(self.document.fullscreen_element().is_some()),
        );
        set(
            "pointerLock",
            &JsValue::from_bool(self.document.pointer_lock_element().is_some()),
        );
        set("paused", &JsValue::from_bool(self.paused));
        set("meshCount", &JsValue::from(self.scene.meshes.len() as u32));
        // Estado da leitura de pixels (`?capture=1`): off/requested/pending/
        // done/failed. O smoke test do CI usa isso para diagnosticar.
        set(
            "capture",
            &JsValue::from_str(self.renderer.capture_state().name()),
        );
        set(
            "camera",
            &js_sys::Array::of3(
                &JsValue::from_f64(self.camera.position[0] as f64),
                &JsValue::from_f64(self.camera.position[1] as f64),
                &JsValue::from_f64(self.camera.position[2] as f64),
            ),
        );
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_METRICS__"),
            &obj,
        );
    }
}

fn gamepad_any_button_pressed(window: &Window) -> bool {
    let Ok(pads) = window.navigator().get_gamepads() else {
        return false;
    };
    for pad in pads.iter() {
        let Ok(pad) = pad.dyn_into::<web_sys::Gamepad>() else {
            continue;
        };
        for button in pad.buttons().iter() {
            let Ok(button) = button.dyn_into::<web_sys::GamepadButton>() else {
                continue;
            };
            if button.pressed() {
                return true;
            }
        }
    }
    false
}

fn on_event(
    target: &EventTarget,
    name: &str,
    cb: Closure<dyn FnMut(Event)>,
    store: &mut Vec<Closure<dyn FnMut(Event)>>,
) {
    match target.add_event_listener_with_callback(name, cb.as_ref().unchecked_ref()) {
        Ok(()) => store.push(cb),
        Err(e) => web_sys::console::log_1(
            &format!("[Postal2WASM] falha ao registrar '{name}': {e:?}").into(),
        ),
    }
}

fn install_listeners(state: &StateRc, frame_cb: &FrameCbRc) {
    let mut st = state.borrow_mut();
    let window = st.window.clone();
    let document = st.document.clone();
    let canvas = st.canvas.clone();

    // Gesto de fullscreen: clique.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_gesture();
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "click",
            cb,
            &mut st.listeners,
        );
    }

    // Teclado: movimento da camera + gesto de fullscreen na primeira tecla.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() else { return };
            if key.ctrl_key() && key.code() != "ControlLeft" && key.code() != "ControlRight"
                || key.meta_key() || key.alt_key() {
                return;
            }
            let code = key.code();
            let mut g = s.borrow_mut();
            if !key.repeat() {
                g.on_gesture();
            }
            if g.document.pointer_lock_element().is_some() {
                if crate::renderer::input::key_action(&code).is_some() {
                    event.prevent_default();
                }
                g.on_key(&code, true);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "keydown",
            cb,
            &mut st.listeners,
        );
    }
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().input.clear();
        });
        on_event(window.unchecked_ref::<EventTarget>(), "blur", cb, &mut st.listeners);
    }
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() {
                let code = key.code();
                s.borrow_mut().on_key(&code, false);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "keyup",
            cb,
            &mut st.listeners,
        );
    }

    // Mouse look (so com Pointer Lock ativo).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() {
                let (dx, dy) = (mouse.movement_x() as f64, mouse.movement_y() as f64);
                s.borrow_mut().on_mouse_move(dx, dy);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "mousemove",
            cb,
            &mut st.listeners,
        );
    }

    // Entrou em fullscreen -> Pointer Lock em seguida; transicao tambem
    // dispara reavaliacao de tamanho.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let mut g = s.borrow_mut();
            if g.document.fullscreen_element().is_some() {
                g.request_pointer_lock();
            }
            g.resize_to_fit();
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "fullscreenchange",
            cb,
            &mut st.listeners,
        );
    }

    // Perdeu o Pointer Lock com fullscreen ativo -> reentra (com limite).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_pointer_lock_change();
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "pointerlockchange",
            cb,
            &mut st.listeners,
        );
    }

    // Aba oculta -> pausa; aba visivel -> retoma (e reagendar o loop).
    {
        let s = state.clone();
        let s_resume = state.clone();
        let cb_holder = frame_cb.clone();
        let w = window.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let need_schedule = {
                let mut g = s.borrow_mut();
                if g.document.hidden() {
                    g.pause();
                    false
                } else {
                    g.resume()
                }
            };
            if need_schedule {
                schedule_frame(&w, &s_resume, &cb_holder);
            }
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "visibilitychange",
            cb,
            &mut st.listeners,
        );
    }

    // Janela redimensionada.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().resize_to_fit();
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "resize",
            cb,
            &mut st.listeners,
        );
    }

    // Qualquer mudanca de caixa do canvas (inclui fullscreen).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(js_sys::Array)>::new(move |_: js_sys::Array| {
            s.borrow_mut().resize_to_fit();
        });
        match web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
            Ok(observer) => {
                observer.observe(&canvas);
                st.resize_observer = Some((observer, cb));
            }
            Err(e) => web_sys::console::log_1(
                &format!("[Postal2WASM] ResizeObserver indisponivel: {e:?}").into(),
            ),
        }
    }

    // devicePixelRatio (zoom/monitor diferente) — fora do borrow antes de
    // registrar, porque ele tambem faz borrow do state.
    drop(st);
    install_dpr_watch(state);
}

/// Observa mudanca de `devicePixelRatio` via `matchMedia`; ao disparar,
/// reaplica o resize e re-armena para o novo dpr.
fn install_dpr_watch(state: &StateRc) {
    let mql = {
        let st = state.borrow();
        let dpr = st.window.device_pixel_ratio();
        let query = format!("(resolution: {dpr}dppx)");
        match st.window.match_media(&query) {
            Ok(Some(mql)) => mql,
            _ => return,
        }
    };

    let s = state.clone();
    let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
        s.borrow_mut().resize_to_fit();
        install_dpr_watch(&s);
    });
    match mql.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref()) {
        Ok(()) => state.borrow_mut().dpr_registrations.push((mql, cb)),
        Err(e) => web_sys::console::log_1(
            &format!("[Postal2WASM] falha ao observar devicePixelRatio: {e:?}").into(),
        ),
    }
}

fn schedule_frame(window: &Window, state: &StateRc, frame_cb: &FrameCbRc) {
    let result = {
        let cb = frame_cb.borrow();
        match cb.as_ref() {
            Some(callback) => window.request_animation_frame(callback.as_ref().unchecked_ref()),
            None => return,
        }
    };
    match result {
        Ok(id) => {
            if let Ok(mut st) = state.try_borrow_mut() {
                st.frame_id = Some(id);
            }
        }
        Err(e) => web_sys::console::log_1(
            &format!("[Postal2WASM] requestAnimationFrame falhou: {e:?}").into(),
        ),
    }
}

fn start_frame_loop(state: &StateRc, frame_cb: &FrameCbRc) {
    let window = state.borrow().window.clone();
    let window_in_loop = window.clone();
    let s = state.clone();
    let cb_holder = frame_cb.clone();

    let closure = Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
        let keep_going = {
            let mut st = match s.try_borrow_mut() {
                Ok(st) => st,
                Err(_) => return,
            };
            if st.paused {
                false
            } else {
                st.on_frame(now_ms);
                !st.paused
            }
        };
        if !keep_going {
            return;
        }
        let scheduled = {
            let cb = cb_holder.borrow();
            match cb.as_ref() {
                Some(callback) => {
                    window_in_loop
                        .request_animation_frame(callback.as_ref().unchecked_ref())
                        .ok()
                }
                None => None,
            }
        };
        if let Some(id) = scheduled {
            if let Ok(mut st) = s.try_borrow_mut() {
                st.frame_id = Some(id);
            }
        }
    });

    *frame_cb.borrow_mut() = Some(closure);
    schedule_frame(&window, state, frame_cb);
}
