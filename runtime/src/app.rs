//! Aplicacao WebASM (Fases 03-07): boot, gestos fullscreen / Pointer Lock / Keyboard Lock API,
//! Web Audio API + `AudioWorklet`, resize/DPR, pausa resiliente em background (`visibilitychange`),
//! input fisico (`KeyboardEvent.code`, raw `mousemove`, `mousedown`/`mouseup`, `wheel`),
//! loop fixo de simulacao (`30`/`60 Hz` + interpolacao `alpha`) e renderer WebGPU.
//!
//! Todo o estado vive em `Rc<RefCell<State>>` mantido vivo pelos proprios
//! closures de evento (ciclo intencional: o runtime dura enquanto a pagina).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, HtmlCanvasElement, Window};

use crate::audio::webaudio::WebAudioBackend;
use crate::game::PlayableWorld;
use crate::gameloop::TickRateHz;
use crate::input::{
    release_keyboard_lock, should_prevent_browser_default, try_acquire_keyboard_lock,
};
use crate::metrics::{FrameMetrics, FrameReport};
use crate::renderer::camera::Camera;
use crate::renderer::gpu::{self, WgpuRenderer};
use crate::renderer::options::RenderOptions;
use crate::sizing;

type StateRc = Rc<RefCell<State>>;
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

fn parse_query_param(search: &str, wanted_key: &str) -> Option<String> {
    let clean = search.trim_start_matches('?');
    for pair in clean.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k.eq_ignore_ascii_case(wanted_key) {
            return Some(v.to_string());
        }
    }
    None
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

    let search = window.location().search().unwrap_or_default();
    let opts = RenderOptions::from_query(&search);
    let tick_rate = parse_query_param(&search, "tick")
        .map(|v| TickRateHz::from_query_value(&v))
        .unwrap_or(TickRateHz::Hz60);

    if debug {
        web_sys::console::log_1(
            &format!(
                "[Postal2WASM] opcoes: res={} fov={} vsync={} quality={} msaa={} bloom={} capture={} tick={}Hz",
                opts.internal_resolution_scale,
                opts.fov_deg,
                opts.vsync,
                opts.quality.name(),
                opts.msaa_samples,
                opts.bloom_enabled,
                opts.capture_frame,
                tick_rate.hz(),
            )
            .into(),
        );
    }

    match WgpuRenderer::init(canvas.clone(), &opts).await {
        Ok(renderer) => {
            let state = Rc::new(RefCell::new(State::new(
                window, document, canvas, renderer, debug, opts, tick_rate, &search,
            )));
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
    paused: bool,
    frame_id: Option<i32>,

    pointer_lock_retries: u32,
    gamepad_was_pressed: bool,

    /// Mundo jogavel da Fase 07 (loop fixo 30/60 Hz + input UE2 + audio 3D + armas + BSP).
    world: PlayableWorld,
    /// Backend Web Audio API + `AudioWorklet`.
    web_audio: WebAudioBackend,
    /// Ultima camera interpolada renderizada.
    camera: Camera,
    last_steps: u32,
    last_alpha: f32,

    hud_fps: f32,
    hud_ms: f32,

    /// Closures de eventos — mantidos vivos aqui.
    listeners: Vec<Closure<dyn FnMut(Event)>>,
    #[allow(dead_code)]
    resize_observer: Option<(web_sys::ResizeObserver, Closure<dyn FnMut(js_sys::Array)>)>,
    #[allow(dead_code)]
    dpr_registrations: Vec<(web_sys::MediaQueryList, Closure<dyn FnMut(Event)>)>,
}

impl State {
    #[allow(clippy::too_many_arguments)]
    fn new(
        window: Window,
        document: Document,
        canvas: HtmlCanvasElement,
        renderer: WgpuRenderer,
        debug: bool,
        opts: RenderOptions,
        tick_rate: TickRateHz,
        search: &str,
    ) -> Self {
        let mut world = PlayableWorld::new(tick_rate, 44_100);
        // Permite override opcional via query (`?sens=4.5&invert=1`) alem de `User.ini`.
        let sens = parse_query_param(search, "sens")
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(world.input.mouse_sensitivity);
        let inv = parse_query_param(search, "invert")
            .map(|s| s == "1" || s.eq_ignore_ascii_case("true"))
            .unwrap_or(world.input.invert_mouse);
        world
            .input
            .set_mouse_options(&mut world.vm, &mut world.vfs, sens, inv);

        let web_audio = WebAudioBackend::new();
        let initial_cmds = world.audio.drain_backend_commands();
        web_audio.submit_commands(initial_cmds);

        let camera = world.update_interpolated_visuals(1.0, opts.fov_deg);

        Self {
            window,
            document,
            canvas,
            renderer,
            debug,
            opts,
            metrics: FrameMetrics::new(1.0),
            last_time_ms: None,
            paused: false,
            frame_id: None,
            pointer_lock_retries: 0,
            gamepad_was_pressed: false,
            world,
            web_audio,
            camera,
            last_steps: 0,
            last_alpha: 0.0,
            hud_fps: 0.0,
            hud_ms: 0.0,
            listeners: Vec::new(),
            resize_observer: None,
            dpr_registrations: Vec::new(),
        }
    }

    /// Gesto de usuario (clique / tecla / gamepad): destrava Web Audio (`AudioWorklet`),
    /// fecha o menu `Esc` se clicou para retomar, solicita Pointer Lock direto no canvas
    /// e, se ainda nao estiver em fullscreen, solicita fullscreen + `Keyboard Lock API`.
    fn on_user_gesture(&mut self, from_click: bool) {
        self.web_audio.unlock_on_user_gesture();

        if from_click && self.world.input.menu_open {
            self.world.input.menu_open = false;
        }

        // Em qualquer clique com o menu fechado, pede Pointer Lock imediatamente (exceto em
        // `?offscreen=1`, onde Chromium headless sem janela trava ou falha Pointer Lock).
        if from_click && !self.world.input.menu_open && !self.opts.offscreen {
            self.pointer_lock_retries = 0;
            self.request_pointer_lock();
        }

        // Em `?offscreen=1`, Chromium headless + SwiftShader derruba o device WebGPU se tocar a
        // swapchain/fullscreen do canvas; mantem em modo janela sem pedir `requestFullscreen()`.
        if !self.opts.offscreen && self.document.fullscreen_element().is_none() {
            if let Err(e) = self.canvas.request_fullscreen() {
                if self.debug {
                    web_sys::console::log_1(
                        &format!("[Postal2WASM] requestFullscreen recusado: {e:?}").into(),
                    );
                }
            }
        }
    }

    fn request_pointer_lock(&mut self) {
        if self.world.input.menu_open {
            return;
        }
        if self.document.pointer_lock_element().is_some() {
            self.pointer_lock_retries = 0;
            self.world.input.pointer_locked = true;
            return;
        }
        if self.pointer_lock_retries >= MAX_POINTER_LOCK_RETRIES {
            return;
        }
        self.pointer_lock_retries += 1;
        self.canvas.request_pointer_lock();
    }

    fn on_fullscreen_change(&mut self) {
        if self.document.fullscreen_element().is_some() {
            // Adquire `navigator.keyboard.lock(...)` em fullscreen p/ capturar Esc, Tab, F1..F9, etc.
            self.world.input.keyboard_locked = try_acquire_keyboard_lock(&self.window);
            if !self.world.input.menu_open {
                self.request_pointer_lock();
            }
        } else {
            release_keyboard_lock(&self.window);
            self.world.input.keyboard_locked = false;
        }
        self.resize_to_fit();
    }

    fn on_pointer_lock_change(&mut self) {
        let locked = self.document.pointer_lock_element().is_some();
        self.world.input.pointer_locked = locked;
        if locked {
            self.pointer_lock_retries = 0;
            return;
        }
        // Perdeu o lock: solta todas as teclas/botoes para o jogador nao andar nem atirar sozinho.
        self.world.input.release_all();
        if self.document.fullscreen_element().is_some()
            && !self.document.hidden()
            && !self.world.input.menu_open
        {
            self.request_pointer_lock();
        }
    }

    fn on_key(&mut self, code: &str, pressed: bool, repeat: bool) {
        if pressed && !repeat && self.world.handle_menu_shortcut(code) {
            return;
        }
        let was_menu = self.world.input.menu_open;
        let _ = self.world.input.on_dom_key(code, pressed, repeat);
        // Se o jogador abriu o menu com `Escape`, solta o Pointer Lock para exibir o cursor;
        // se fechou o menu com `Escape` em fullscreen, re-solicita o Pointer Lock.
        if !was_menu && self.world.input.menu_open {
            if self.document.pointer_lock_element().is_some() {
                self.document.exit_pointer_lock();
            }
        } else if was_menu && !self.world.input.menu_open && !self.document.hidden() {
            self.pointer_lock_retries = 0;
            self.request_pointer_lock();
        }
    }

    fn on_mouse_button(&mut self, button: i16, pressed: bool) {
        let _ = self.world.input.on_dom_mouse_button(button, pressed);
    }

    fn on_wheel(&mut self, delta_y: f64) {
        let _ = self.world.input.on_dom_wheel(delta_y);
    }

    fn on_mouse_move(&mut self, movement_x: f64, movement_y: f64) {
        self.world.input.pointer_locked = self.document.pointer_lock_element().is_some();
        self.world.input.on_raw_mouse_move(movement_x, movement_y);
    }

    fn on_window_blur(&mut self) {
        self.world.input.release_all();
    }

    /// Pausa o loop (aba oculta): cancela `requestAnimationFrame`, zera input e suspende Web Audio.
    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.world.input.release_all();
        self.world.clock.set_hidden(true);
        self.web_audio.set_suspended(true);
        if let Some(id) = self.frame_id.take() {
            let _ = self.window.cancel_animation_frame(id);
        }
    }

    /// Retoma o loop (aba visivel): recalibra o clock fixo sem salto de tempo e retoma Web Audio.
    fn resume(&mut self) -> bool {
        if !self.paused {
            return false;
        }
        self.paused = false;
        self.last_time_ms = None;
        self.world.clock.set_hidden(false);
        self.web_audio.set_suspended(false);
        self.metrics.reset();
        self.resize_to_fit();
        true
    }

    /// Sincroniza backing store (`css * dpr`), `vm.screen_width/height` e a surface do WebGPU.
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
        self.world.vm.screen_width = w as i32;
        self.world.vm.screen_height = h as i32;
        self.renderer.resize(w, h);
    }

    fn on_frame(&mut self, now_ms: f64) {
        let dt = match self.last_time_ms {
            Some(prev) if now_ms > prev => (now_ms - prev) * 0.001,
            _ => 0.0,
        };
        self.last_time_ms = Some(now_ms);

        if dt > 0.0 {
            if let Some(report) = self.metrics.push(dt) {
                self.hud_fps = report.fps;
                self.hud_ms = report.frame_ms;
                self.publish_metrics(&report);
                if self.debug {
                    web_sys::console::log_1(
                        &format!(
                            "[Postal2WASM] fps={:.1} frame_ms={:.2} max_ms={:.2} frames={} ticks={}",
                            report.fps,
                            report.frame_ms,
                            report.max_frame_ms,
                            report.frames,
                            self.world.clock.total_ticks
                        )
                        .into(),
                    );
                }
            }
        }

        self.poll_gamepad_gesture();

        // Sincroniza estado real de Pointer Lock e executa o passo fixo (30/60 Hz) + interpolacao `alpha`.
        self.world.input.pointer_locked = self.document.pointer_lock_element().is_some();
        let (cam, steps, alpha) = self.world.frame_update(now_ms, self.opts.fov_deg);
        self.camera = cam;
        self.last_steps = steps;
        self.last_alpha = alpha;

        // Encaminha comandos de audio (SFX 3D, listener, reverb de zona, musica `.ogg`) p/ Web Audio / AudioWorklet.
        let audio_cmds = self.world.audio.drain_backend_commands();
        self.web_audio.submit_commands(audio_cmds);

        // Monta o HUD 2D jogavel sobre o Canvas.
        self.world.build_hud(self.hud_fps, self.hud_ms, self.debug);

        let render_time_s = self.world.clock.total_sim_time_s as f32
            + alpha * self.world.clock.fixed_dt_f32();
        if let Err(e) = self
            .renderer
            .render(&self.world.scene, &self.camera, render_time_s)
        {
            web_sys::console::log_1(&format!("[Postal2WASM] render: {e}").into());
        }

        // `?capture=1` / `?offscreen=1`: publica o resumo dos pixels do frame composto.
        if let Some(stats) = self.renderer.poll_capture() {
            self.publish_capture(&stats);
        }
    }

    fn poll_gamepad_gesture(&mut self) {
        let pressed = gamepad_any_button_pressed(&self.window);
        if pressed && !self.gamepad_was_pressed {
            self.on_user_gesture(false);
        }
        self.gamepad_was_pressed = pressed;
    }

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
        set(
            "keyboardLock",
            &JsValue::from_bool(self.world.input.keyboard_locked),
        );
        set("paused", &JsValue::from_bool(self.paused));
        set(
            "meshCount",
            &JsValue::from(self.world.scene.meshes.len() as u32),
        );
        set(
            "tickHz",
            &JsValue::from(self.world.clock.tick_rate().hz()),
        );
        set(
            "totalTicks",
            &JsValue::from_f64(self.world.clock.total_ticks as f64),
        );
        set("interpAlpha", &JsValue::from_f64(self.last_alpha as f64));
        set(
            "audioInitialized",
            &JsValue::from_bool(self.web_audio.is_initialized()),
        );
        set(
            "audioWorklet",
            &JsValue::from_bool(self.web_audio.is_worklet_active()),
        );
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

    // Clique: destrava Web Audio, adquire Pointer Lock e entra em fullscreen.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_user_gesture(true);
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "click",
            cb,
            &mut st.listeners,
        );
    }

    // Desativa o menu de contexto do botao direito sobre o canvas para `AltFire` (`IK_RightMouse`) funcionar limpo.
    {
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            event.prevent_default();
        });
        on_event(
            canvas.unchecked_ref::<EventTarget>(),
            "contextmenu",
            cb,
            &mut st.listeners,
        );
    }

    // Botoes do mouse (`LeftMouse` = Fire, `RightMouse` = AltFire, `MiddleMouse` = Reload).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() {
                let button = mouse.button();
                let mut g = s.borrow_mut();
                g.web_audio.unlock_on_user_gesture();
                g.on_mouse_button(button, true);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "mousedown",
            cb,
            &mut st.listeners,
        );
    }
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() {
                s.borrow_mut().on_mouse_button(mouse.button(), false);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "mouseup",
            cb,
            &mut st.listeners,
        );
    }

    // Roda do mouse (`MouseWheelUp` / `MouseWheelDown` -> troca de arma).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(wheel) = event.dyn_ref::<web_sys::WheelEvent>() {
                let dy = wheel.delta_y();
                let mut g = s.borrow_mut();
                if g.world.input.pointer_locked {
                    event.prevent_default();
                }
                g.on_wheel(dy);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "wheel",
            cb,
            &mut st.listeners,
        );
    }

    // Teclado fisico (`KeyboardEvent.code`): WASD independente de idioma + captura de teclas.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() {
                let code = key.code();
                let repeat = key.repeat();
                let mut g = s.borrow_mut();
                if should_prevent_browser_default(
                    &code,
                    key.ctrl_key(),
                    key.alt_key(),
                    key.meta_key(),
                    g.world.input.pointer_locked,
                ) {
                    event.prevent_default();
                }
                if !repeat && code != "Escape" {
                    g.on_user_gesture(false);
                }
                g.on_key(&code, true, repeat);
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
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() {
                let code = key.code();
                let mut g = s.borrow_mut();
                if should_prevent_browser_default(
                    &code,
                    key.ctrl_key(),
                    key.alt_key(),
                    key.meta_key(),
                    g.world.input.pointer_locked,
                ) {
                    event.prevent_default();
                }
                g.on_key(&code, false, false);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "keyup",
            cb,
            &mut st.listeners,
        );
    }

    // Mouse look cru (`movementX` / `movementY`) sob Pointer Lock.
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

    // Perda de foco da janela -> solta teclas presas.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_window_blur();
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "blur",
            cb,
            &mut st.listeners,
        );
    }

    // `fullscreenchange` -> Keyboard Lock API + Pointer Lock + resize.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_fullscreen_change();
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "fullscreenchange",
            cb,
            &mut st.listeners,
        );
    }

    // `pointerlockchange` -> sincroniza estado e reentra se ainda em fullscreen.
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

    // Aba oculta -> pausa loop fixo + Web Audio; aba visivel -> retoma sem desync.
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

    drop(st);
    install_dpr_watch(state);
}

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
