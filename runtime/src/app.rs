//! Aplicacao da Fase 03: boot, gestos fullscreen/Pointer Lock, resize,
//! pausa por visibilidade, gamepad, metricas e o loop de frames.
//!
//! Todo o estado vive em `Rc<RefCell<State>>` mantido vivo pelos proprios
//! closures de evento (ciclo intencional: o runtime dura enquanto a pagina).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, HtmlCanvasElement, Window};

use crate::gpu::{self, GpuContext};
use crate::hud;
use crate::metrics::{FrameMetrics, FrameReport};
use crate::shapes;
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

async fn boot(window: Window, document: Document, canvas: HtmlCanvasElement, debug: bool) {
    // Tamanho inicial do buffer ANTES de qualquer getContext(...).
    let (bw, bh) = sizing::compute_backing_size(
        canvas.client_width(),
        canvas.client_height(),
        window.device_pixel_ratio(),
    );
    canvas.set_width(bw);
    canvas.set_height(bh);

    match GpuContext::init(canvas.clone()).await {
        Ok(context) => {
            let state = Rc::new(RefCell::new(State::new(
                window, document, canvas, context, debug,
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
    gpu: GpuContext,
    debug: bool,

    metrics: FrameMetrics,
    last_time_ms: Option<f64>,
    angle: f32,
    paused: bool,
    frame_id: Option<i32>,

    pointer_lock_retries: u32,
    gamepad_was_pressed: bool,

    hud_data: Vec<f32>,
    hud_dirty: bool,
    hud_screen: (f32, f32),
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
        gpu: GpuContext,
        debug: bool,
    ) -> Self {
        Self {
            window,
            document,
            canvas,
            gpu,
            debug,
            metrics: FrameMetrics::new(1.0),
            last_time_ms: None,
            angle: 0.0,
            paused: false,
            frame_id: None,
            pointer_lock_retries: 0,
            gamepad_was_pressed: false,
            hud_data: Vec::new(),
            hud_dirty: true,
            hud_screen: (0.0, 0.0),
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
        if self.document.fullscreen_element().is_some() && !self.document.hidden() {
            self.request_pointer_lock();
        }
    }

    /// Pausa o loop (aba oculta): cancela o proximo `requestAnimationFrame`.
    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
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
        self.gpu.resize(w, h);
        self.hud_dirty = true;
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
                self.hud_dirty = true;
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

        self.angle += (dt * 0.9) as f32;
        let triangle = shapes::rotated_triangle(&shapes::BASE_TRIANGLE, self.angle);

        // HUD so com ?debug; sem isso nenhum vertice de overlay e gerado.
        let hud = if self.debug {
            let (w, h) = self.gpu.size();
            let (w, h) = (w as f32, h as f32);
            if self.hud_dirty || self.hud_screen != (w, h) {
                self.hud_screen = (w, h);
                hud::build_hud_vertices(self.hud_fps, self.hud_ms, w, h, &mut self.hud_data);
                self.hud_dirty = false;
            }
            let count = (self.hud_data.len() / 6) as u32;
            if count > 0 {
                Some((self.hud_data.as_slice(), count))
            } else {
                None
            }
        } else {
            None
        };

        let t = now_ms * 0.001;
        let clear = wgpu::Color {
            r: 0.04 + 0.015 * (t * 0.7).sin(),
            g: 0.05 + 0.010 * (t * 0.9).sin(),
            b: 0.085 + 0.020 * (t * 0.5).cos(),
            a: 1.0,
        };

        if let Err(e) = self.gpu.render(&triangle, hud, clear) {
            web_sys::console::log_1(&format!("[Postal2WASM] render: {e}").into());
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
        let (w, h) = self.gpu.size();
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

    // Gesto de fullscreen: qualquer tecla.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_gesture();
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "keydown",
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

    // Qualquer mudança de caixa do canvas (inclui fullscreen).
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
