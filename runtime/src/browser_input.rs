//! Controlador de entrada do navegador (Fase 07, `wasm32`).
//!
//! Camada fina sobre `web-sys`: instala os listeners de teclado/mouse/roda,
//! pede **Pointer Lock** com `requestPointerLock({unadjustedMovement: true})`
//! (eventos de mouse crus, sem aceleracao do sistema) e, em fullscreen,
//! **Keyboard Lock** (`navigator.keyboard.lock`) para capturar `Tab`, `Esc` e
//! (quando o navegador permite) `Ctrl+W`.
//!
//! Tudo o que da errado e reportado em [`BrowserInput::diagnostics`] para o
//! HUD de debug e para o teste de fumaca; o jogo nunca para por causa disso.

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, KeyboardEvent, MouseEvent, WheelEvent, Window};

use crate::input::{code_to_einput, MouseConfig, RawInput, UserBindings};

/// Teclas que o navegador **nao** entrega ao `preventDefault` e que por isso
/// sao documentadas como "nao bloqueaveis" (ver PHASES.md Phase 07):
///
/// * `Ctrl+W` / `Ctrl+Shift+W` / `Ctrl+T` / `Ctrl+N` / `Ctrl+Tab` — fecham ou
///   abrem abas antes de chegar ao `keydown`;
/// * `F5` / `Ctrl+R` — recarregam a pagina (o runtime trata `F5` como
///   "recarregar cena" apenas quando o navegador entrega o evento);
/// * `F11`, `Alt+Tab`, `Meta` — do sistema operacional;
/// * `Esc` sai do fullscreen (mas o `keydown` chega: usamos para o menu).
pub const NON_CAPTURABLE_KEYS: [&str; 9] = [
    "Ctrl+W",
    "Ctrl+T",
    "Ctrl+N",
    "Ctrl+Tab",
    "Alt+Tab",
    "Meta+Tab",
    "F11",
    "F5 (recarrega a pagina sem preventDefault)",
    "Esc (sai do fullscreen; o keydown chega)",
];

/// Diagnostico do estado da entrada no navegador.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputDiagnostics {
    pub pointer_locked: bool,
    /// `true` quando o lock foi pedido com `unadjustedMovement` (mouse cru).
    pub raw_mouse: bool,
    /// `true` quando o pedido sem `unadjustedMovement` falhou e caímos para o
    /// modo padrao.
    pub raw_mouse_denied: bool,
    /// `true` quando `navigator.keyboard.lock()` funcionou.
    pub keyboard_lock: bool,
    /// `true` quando a Keyboard Lock API nao existe.
    pub keyboard_lock_unavailable: bool,
    /// Teclas efetivamente recebidas (para o HUD de debug).
    pub last_key: String,
    /// Motivo da ultima falha de pointer lock.
    pub last_error: String,
}

/// Estado compartilhado entre os listeners e o loop do jogo.
#[derive(Debug, Default)]
pub struct InputShared {
    pub raw: RawInput,
    pub diagnostics: InputDiagnostics,
    /// `true` enquanto o botao esquerdo estiver pressionado (fora do lock,
    /// para o gesto de entrada).
    pub any_gesture: bool,
}

/// Dono dos closures registrados (mantem os listeners vivos).
pub struct BrowserInput {
    shared: Rc<RefCell<InputShared>>,
    listeners: Vec<Closure<dyn FnMut(Event)>>,
    window: Window,
    document: Document,
    mouse: MouseConfig,
}

impl BrowserInput {
    /// Instala os listeners na `window`/`document`.
    pub fn install(window: &Window, document: &Document, mouse: MouseConfig) -> Self {
        let shared = Rc::new(RefCell::new(InputShared::default()));
        let mut input = Self {
            shared,
            listeners: Vec::new(),
            window: window.clone(),
            document: document.clone(),
            mouse,
        };
        input.install_keyboard();
        input.install_mouse();
        input.install_pointer_lock_events();
        input
    }

    /// Estado compartilhado (para o loop consumir).
    pub fn shared(&self) -> Rc<RefCell<InputShared>> {
        self.shared.clone()
    }

    /// Atualiza a configuracao de mouse (sensibilidade/inverter Y).
    pub fn set_mouse_config(&mut self, mouse: MouseConfig) {
        self.mouse = mouse;
    }

    pub fn mouse_config(&self) -> MouseConfig {
        self.mouse
    }

    /// Diagnostico corrente.
    pub fn diagnostics(&self) -> InputDiagnostics {
        self.shared.borrow().diagnostics.clone()
    }

    /// Pede Pointer Lock com movimento cru.
    ///
    /// Em navegadores sem `unadjustedMovement` no dicionario, a chamada com
    /// objeto rejeita; nesse caso repetimos a chamada classica.
    pub fn request_pointer_lock(&mut self, canvas: &web_sys::HtmlCanvasElement) {
        // `Element::requestPointerLock(options)` nao tem wrapper no
        // `web-sys` 0.3.107, entao chamamos via `Reflect` para pedir
        // `unadjustedMovement` (movimento cru, sem aceleracao do sistema).
        let call = |with_options: bool| -> Result<JsValue, JsValue> {
            let f = js_sys::Reflect::get(
                canvas.as_ref(),
                &JsValue::from_str("requestPointerLock"),
            )?
            .dyn_into::<js_sys::Function>()
            .map_err(|_| JsValue::from_str("requestPointerLock ausente"))?;
            if with_options {
                let opts = js_sys::Object::new();
                let _ = js_sys::Reflect::set(
                    &opts,
                    &JsValue::from_str("unadjustedMovement"),
                    &JsValue::TRUE,
                );
                f.call1(canvas.as_ref(), &opts)
            } else {
                f.call0(canvas.as_ref())
            }
        };

        let shared = self.shared.clone();
        let shared_err = self.shared.clone();
        let canvas_clone = canvas.clone();
        let on_ok = Closure::<dyn FnMut(JsValue)>::new(move |_: JsValue| {
            let mut s = shared.borrow_mut();
            s.diagnostics.pointer_locked = true;
            s.diagnostics.raw_mouse = true;
            s.diagnostics.last_error.clear();
        });
        let on_err = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
            {
                let mut s = shared_err.borrow_mut();
                s.diagnostics.raw_mouse_denied = true;
                s.diagnostics.pointer_locked = false;
                s.diagnostics.last_error = format!("{e:?}");
            }
            // Fallback: pedido classico (sem `unadjustedMovement`).
            canvas_clone.request_pointer_lock();
        });

        match call(true) {
            Ok(promise) => {
                if let Ok(promise) = promise.dyn_into::<js_sys::Promise>() {
                    let _ = promise.then2(&on_ok, &on_err);
                }
            }
            Err(e) => {
                self.shared.borrow_mut().diagnostics.last_error = format!("{e:?}");
                canvas.request_pointer_lock();
            }
        }
        on_ok.forget();
        on_err.forget();
    }

    /// Libera o Pointer Lock (menu/`Esc`). `Exit` sai sem pedir de novo.
    pub fn exit_pointer_lock(&self) {
        self.document.exit_pointer_lock();
    }

    /// Pede a Keyboard Lock API (so funciona em fullscreen/instalado).
    pub fn request_keyboard_lock(&mut self) {
        let navigator = self.window.navigator();
        let keyboard = js_sys::Reflect::get(&navigator, &JsValue::from_str("keyboard"))
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null());
        let Some(keyboard) = keyboard else {
            let mut s = self.shared.borrow_mut();
            s.diagnostics.keyboard_lock_unavailable = true;
            return;
        };
        let lock_fn = js_sys::Reflect::get(&keyboard, &JsValue::from_str("lock"))
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
        let Some(lock_fn) = lock_fn else {
            self.shared.borrow_mut().diagnostics.keyboard_lock_unavailable = true;
            return;
        };
        // Sem lista de teclas = capturar todas as que o navegador permitir.
        let shared = self.shared.clone();
        let on_ok = Closure::<dyn FnMut(JsValue)>::new(move |_: JsValue| {
            shared.borrow_mut().diagnostics.keyboard_lock = true;
        });
        let shared_err = self.shared.clone();
        let on_err = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
            let mut s = shared_err.borrow_mut();
            s.diagnostics.keyboard_lock = false;
            s.diagnostics.last_error = format!("keyboard.lock: {e:?}");
        });
        let result = lock_fn.call0(&keyboard);
        if let Ok(promise) = result {
            if let Ok(promise) = promise.dyn_into::<js_sys::Promise>() {
                let _ = promise.then2(&on_ok, &on_err);
            }
        }
        on_ok.forget();
        on_err.forget();
    }

    fn install_keyboard(&mut self) {
        // keydown: atualiza o `RawInput` (posicao fisica) e faz preventDefault
        // das teclas que o jogo usa (Tab, Space, setas, F5...).
        let shared = self.shared.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let Some(key) = event.dyn_ref::<KeyboardEvent>() else {
                return;
            };
            let code = key.code();
            let pressed = !key.repeat();
            {
                let mut s = shared.borrow_mut();
                s.diagnostics.last_key = code.clone();
                if pressed && code_to_einput(&code).is_some() {
                    s.any_gesture = true;
                }
                s.raw.push_key(&code, true);
            }
            if should_prevent_default(&code, key.ctrl_key(), key.meta_key()) {
                event.prevent_default();
            }
        });
        let w: &EventTarget = self.window.unchecked_ref();
        if w.add_event_listener_with_callback("keydown", cb.as_ref().unchecked_ref())
            .is_ok()
        {
            self.listeners.push(cb);
        }

        let shared = self.shared.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let Some(key) = event.dyn_ref::<KeyboardEvent>() else {
                return;
            };
            let code = key.code();
            shared.borrow_mut().raw.push_key(&code, false);
            if should_prevent_default(&code, key.ctrl_key(), key.meta_key()) {
                event.prevent_default();
            }
        });
        let w: &EventTarget = self.window.unchecked_ref();
        if w.add_event_listener_with_callback("keyup", cb.as_ref().unchecked_ref())
            .is_ok()
        {
            self.listeners.push(cb);
        }

        // Perdeu o foco (Alt+Tab, troca de janela): solta tudo.
        let shared = self.shared.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            shared.borrow_mut().raw.clear();
        });
        let w: &EventTarget = self.window.unchecked_ref();
        if w.add_event_listener_with_callback("blur", cb.as_ref().unchecked_ref())
            .is_ok()
        {
            self.listeners.push(cb);
        }
    }

    fn install_mouse(&mut self) {
        // mousemove: so conta quando o Pointer Lock esta ativo (movementX/Y).
        let shared = self.shared.clone();
        let document = self.document.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if document.pointer_lock_element().is_none() {
                return;
            }
            if let Some(mouse) = event.dyn_ref::<MouseEvent>() {
                let mut s = shared.borrow_mut();
                s.raw.push_mouse(mouse.movement_x() as f64, mouse.movement_y() as f64);
            }
        });
        let d: &EventTarget = self.document.unchecked_ref();
        if d.add_event_listener_with_callback("mousemove", cb.as_ref().unchecked_ref())
            .is_ok()
        {
            self.listeners.push(cb);
        }

        // Botoes do mouse -> `EInputKey` sintetico (IK_LeftMouse, ...).
        for (name, pressed) in [("mousedown", true), ("mouseup", false)] {
            let shared = self.shared.clone();
            let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                let Some(mouse) = event.dyn_ref::<MouseEvent>() else {
                    return;
                };
                let code = match mouse.button() {
                    0 => "MouseLeft",
                    1 => "MouseMiddle",
                    2 => "MouseRight",
                    3 => "Mouse4",
                    4 => "Mouse5",
                    _ => return,
                };
                let mut s = shared.borrow_mut();
                if pressed {
                    s.any_gesture = true;
                }
                s.raw.push_key(code, pressed);
            });
            let target: &EventTarget = self.document.unchecked_ref();
            if target
                .add_event_listener_with_callback(name, cb.as_ref().unchecked_ref())
                .is_ok()
            {
                self.listeners.push(cb);
            }
        }

        // Roda -> troca de arma (IK_MouseWheelUp/Down).
        let shared = self.shared.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let Some(wheel) = event.dyn_ref::<WheelEvent>() else {
                return;
            };
            let dy = wheel.delta_y();
            if dy == 0.0 {
                return;
            }
            let mut s = shared.borrow_mut();
            let up = dy < 0.0;
            s.raw
                .push_key(if up { "WheelUp" } else { "WheelDown" }, true);
            s.raw
                .push_key(if up { "WheelUp" } else { "WheelDown" }, false);
            s.raw.push_wheel(if up { 1 } else { -1 });
            event.prevent_default();
        });
        let w: &EventTarget = self.window.unchecked_ref();
        if w.add_event_listener_with_callback("wheel", cb.as_ref().unchecked_ref())
            .is_ok()
        {
            self.listeners.push(cb);
        }
    }

    fn install_pointer_lock_events(&mut self) {
        let shared = self.shared.clone();
        let document = self.document.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let locked = document.pointer_lock_element().is_some();
            let mut s = shared.borrow_mut();
            s.diagnostics.pointer_locked = locked;
            if !locked {
                // Solta tudo para o jogador nao "andar sozinho".
                s.raw.clear();
                s.diagnostics.raw_mouse = false;
            }
        });
        let d: &EventTarget = self.document.unchecked_ref();
        if d.add_event_listener_with_callback("pointerlockchange", cb.as_ref().unchecked_ref())
            .is_ok()
        {
            self.listeners.push(cb);
        }

        let shared = self.shared.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let msg = event
                .dyn_ref::<JsValue>()
                .and_then(|_| js_sys::Reflect::get(&event, &JsValue::from_str("message")).ok())
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            shared.borrow_mut().diagnostics.last_error = msg;
        });
        let d: &EventTarget = self.document.unchecked_ref();
        if d.add_event_listener_with_callback("pointerlockerror", cb.as_ref().unchecked_ref())
            .is_ok()
        {
            self.listeners.push(cb);
        }
    }

    /// Consome os deltas acumulados e devolve um frame de entrada pronto para
    /// o [`crate::player::PlayerMotion`].
    pub fn take_frame(&mut self, bindings: &UserBindings) -> crate::input::PlayerInputFrame {
        let mut s = self.shared.borrow_mut();
        let frame = crate::input::translate_frame(&s.raw, bindings, &self.mouse);
        s.raw.end_frame();
        frame
    }
}

/// Teclas que merecem `preventDefault` (as que o jogo consome e que nao
/// quebram o navegador).
pub fn should_prevent_default(code: &str, ctrl: bool, meta: bool) -> bool {
    if ctrl || meta {
        // Deixa atalhos de navegador passarem (Ctrl+W fecha a aba, etc.).
        return false;
    }
    matches!(
        code,
        "Space"
            | "Tab"
            | "ArrowUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
            | "Backspace"
            | "Slash"
            | "Quote"
            | "Backquote"
            | "F1"
            | "F3"
            | "F4"
            | "F6"
            | "F7"
            | "F8"
            | "F9"
            | "F10"
    ) || code.starts_with("Key")
        || code.starts_with("Digit")
        || code.starts_with("Numpad")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prevent_default_covers_gameplay_keys_but_not_browser_shortcuts() {
        assert!(should_prevent_default("Space", false, false));
        assert!(should_prevent_default("Tab", false, false));
        assert!(should_prevent_default("KeyW", false, false));
        assert!(should_prevent_default("ArrowUp", false, false));
        // Atalhos de navegador passam.
        assert!(!should_prevent_default("KeyW", true, false));
        assert!(!should_prevent_default("Tab", true, false));
        assert!(!should_prevent_default("KeyN", false, true));
        // F11/Escape nao sao bloqueados pelo preventDefault.
        assert!(!should_prevent_default("F11", false, false));
        assert!(!should_prevent_default("Escape", false, false));
    }

    #[test]
    fn non_capturable_keys_are_documented() {
        assert!(NON_CAPTURABLE_KEYS.iter().any(|k| k.starts_with("Ctrl+W")));
        assert!(NON_CAPTURABLE_KEYS.iter().any(|k| k.starts_with("F5")));
        assert!(NON_CAPTURABLE_KEYS.iter().any(|k| k.starts_with("Esc")));
    }
}
