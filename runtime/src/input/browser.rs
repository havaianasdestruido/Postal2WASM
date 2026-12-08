//! Entrada do navegador na Fase 07 (Pointer Lock, teclado, mouse, roda).
//!
//! Duas camadas:
//!
//! * **Puro (host-testavel):** [`MouseLook`] acumula `movementX/Y` entre
//!   frames, [`InputEvent`]/[`InputQueue`] transportam bordas de tecla e
//!   cliques para o loop fixo, [`KeyboardCapture`] decide o `preventDefault`
//!   e quando tentar a `Keyboard Lock API`, e [`GamepadButtons`] traduz o
//!   indice do `Gamepad API` para `EInputKey`.
//! * **Navegador (`wasm32`):** [`browser`] instala os listeners de
//!   `keydown`/`keyup`/`mousemove`/`mousedown`/`mouseup`/`wheel`/`blur` e
//!   alimenta o runtime.
//!
//! Regras de captura (documentadas na Phase 07): `Tab`, `F5`, `F11`,
//! `Ctrl+W`/`Ctrl+T`/`Ctrl+N`/`Ctrl+R` e `Alt+*` nao sao bloqueaveis pelo
//! site (o navegador age antes). A `Keyboard Lock API`
//! (`navigator.keyboard.lock()`), quando disponivel em fullscreen, captura
//! `Esc`/`Tab`/teclas de sistema — ela e pedida no gesto de fullscreen e o
//! fallback e o comportamento padrao do navegador.

use crate::input::keys::{is_reserved_browser_key, key_code_to_input_key, InputKey};

/// Botao de mouse (codigo `MouseEvent.button` + roda).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl MouseButton {
    /// Converte `MouseEvent.button` (0=esquerdo, 1=meio, 2=direito, 3=volta,
    /// 4=avanca) para o enum.
    pub fn from_dom(button: u16) -> Option<Self> {
        match button {
            0 => Some(Self::Left),
            1 => Some(Self::Middle),
            2 => Some(Self::Right),
            3 => Some(Self::Back),
            4 => Some(Self::Forward),
            _ => None,
        }
    }

    /// `EInputKey` correspondente.
    pub fn input_key(self) -> InputKey {
        match self {
            Self::Left => InputKey::LEFTMouse,
            Self::Middle => InputKey::MIDDLEMouse,
            Self::Right => InputKey::RIGHTMouse,
            Self::Back => InputKey::MOUSE4,
            Self::Forward => InputKey::MOUSE5,
        }
    }
}

/// Evento cru de entrada, consumido pelo loop fixo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputEvent {
    /// Tecla fisica pressionada/solta (ja em espaco UE2).
    Key {
        key: InputKey,
        pressed: bool,
        /// Repeticao automatica do navegador (`KeyboardEvent.repeat`).
        repeat: bool,
    },
    /// Botao do mouse.
    Mouse {
        button: MouseButton,
        pressed: bool,
    },
    /// Roda do mouse (`deltaY` positivo = para baixo).
    Wheel {
        delta: f32,
    },
    /// Perda de foco/janela: solta tudo (evita "andar sozinho").
    FocusLost,
}

/// Fila de eventos entre os listeners do DOM e o tick fixo.
#[derive(Debug, Clone, Default)]
pub struct InputQueue {
    events: Vec<InputEvent>,
    /// Teto para nao crescer sem limite se o loop parar (aba em segundo
    /// plano); o excedente e descartado (o `FocusLost` ja solta tudo).
    max_events: usize,
}

impl InputQueue {
    pub fn new() -> Self {
        Self {
            events: Vec::new(),
            max_events: 512,
        }
    }

    pub fn push(&mut self, event: InputEvent) {
        if self.events.len() < self.max_events {
            self.events.push(event);
        }
    }

    pub fn drain(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }
}

/// Tamanho de um notch de roda em unidades de `deltaY` acumuladas.
///
/// O `wheel` do navegador chega em pixels (deltaMode 0), linhas (1) ou
/// paginas (2); o runtime normaliza os tres para "1 notch = 1 passo" e usa
/// este valor como divisor. `100.0` vinha de assumir pixels crus num
/// trackpad, o que descartava quase todo notch de mouse.
pub const WHEEL_NOTCH: f32 = 1.0;

/// Meio notch: o acumulador so fecha um passo quando passa disto.
const WHEEL_HALF_STEP: f32 = 0.5;

/// Acumulador de mouse look entre frames.
///
/// O `mousemove` chega muitas vezes por frame; somar os `movementX/Y` crus
/// (Pointer Lock) preserva o movimento total sem depender da taxa de eventos.
/// Sensibilidade/inversao sao aplicadas depois ([`crate::input::bindings::MouseConfig`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MouseLook {
    dx: f32,
    dy: f32,
    /// Passos de roda acumulados (positivo = para baixo).
    wheel: f32,
    /// Eventos de mouse recebidos (diagnostico/HUD).
    samples: u32,
}

impl MouseLook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Soma um `mousemove` cru (so com Pointer Lock ativo).
    pub fn add(&mut self, movement_x: f64, movement_y: f64) {
        if !movement_x.is_finite() || !movement_y.is_finite() {
            return;
        }
        self.dx += movement_x as f32;
        self.dy += movement_y as f32;
        self.samples = self.samples.saturating_add(1);
    }

    /// Soma um passo de roda.
    pub fn add_wheel(&mut self, delta: f32) {
        if delta.is_finite() {
            self.wheel += delta;
        }
    }

    /// Consome o acumulado (chamado uma vez por tick do jogo).
    pub fn take(&mut self) -> (f32, f32) {
        let out = (self.dx, self.dy);
        self.dx = 0.0;
        self.dy = 0.0;
        out
    }

    /// Consome a roda acumulada em passos inteiros (positivo = para baixo).
    ///
    /// Trabalha em **unidades de passo**, nao em pixels: 1 notch de roda vale
    /// 1 passo, e um `deltaMode` de linha (`deltaY = ±3`) ainda tem chance de
    /// fechar um passo com o resto guardado entre frames.
    pub fn take_wheel(&mut self) -> i32 {
        // Passo a passo: um notch inteiro sempre conta, mesmo que chegue
        // acompanhado de uma fracao que arredondaria para o mesmo passo
        // (ex.: 1.0 + 0.4 = 1.4 nao pode "perder" o notch).
        if !self.wheel.is_finite() {
            self.wheel = 0.0;
            return 0;
        }
        if self.wheel >= WHEEL_HALF_STEP {
            self.wheel -= WHEEL_NOTCH;
            return 1;
        }
        if self.wheel <= -WHEEL_HALF_STEP {
            self.wheel += WHEEL_NOTCH;
            return -1;
        }
        0
    }

    /// Roda pendente sem consumir (em notches; para HUD/testes).
    pub fn pending_wheel(&self) -> f32 {
        self.wheel
    }

    /// Delta pendente sem consumir (para HUD).
    pub fn pending(&self) -> (f32, f32) {
        (self.dx, self.dy)
    }

    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// Limpa tudo (ao perder Pointer Lock).
    pub fn clear(&mut self) {
        self.dx = 0.0;
        self.dy = 0.0;
        self.wheel = 0.0;
    }
}

/// Decisao de captura de teclado para um `keydown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardCapture {
    /// Tentar `preventDefault` (o navegador pode ignorar; ver doc do modulo).
    pub prevent_default: bool,
    /// Teclas que ainda vao para o jogo (traduziveis para `EInputKey`).
    pub send_to_game: bool,
}

impl Default for KeyboardCapture {
    fn default() -> Self {
        Self {
            prevent_default: false,
            send_to_game: true,
        }
    }
}

/// Decide o que fazer com um `keydown`.
///
/// * `pointer_locked`: sem Pointer Lock o navegador precisa das teclas para
///   os atalhos normais; nao interferimos (exceto `Esc`, que mostra o menu).
/// * `editing_text`: quando o console esta aberto, todas as teclas sao texto.
pub fn decide_key_capture(
    code: &str,
    ctrl: bool,
    alt: bool,
    meta: bool,
    pointer_locked: bool,
    editing_text: bool,
) -> KeyboardCapture {
    if editing_text {
        return KeyboardCapture {
            prevent_default: false,
            send_to_game: false,
        };
    }
    if is_reserved_browser_key(code, ctrl, alt, meta) {
        // Nao bloqueavel: nunca chamamos preventDefault para nao pagar
        // console spam; o jogo ve a tecla se o navegador deixar.
        return KeyboardCapture {
            prevent_default: false,
            send_to_game: false,
        };
    }
    let mappable = key_code_to_input_key(code).is_some();
    KeyboardCapture {
        prevent_default: pointer_locked && mappable,
        send_to_game: mappable,
    }
}

/// `true` quando o jogo deve pedir a `Keyboard Lock API` neste gesto.
///
/// A API so existe em fullscreen e em navegadores Chromium; pedir fora disso
/// gera rejeicao de promise (ignorada, mas evitamos o ruido).
pub fn should_lock_keyboard(fullscreen: bool, already_locked: bool) -> bool {
    fullscreen && !already_locked
}

/// Teclas que a `Keyboard Lock API` deve capturar quando disponivel.
pub const KEYBOARD_LOCK_KEYS: &[&str] = &[
    "Escape",
    "Tab",
    "KeyW",
    "KeyA",
    "KeyS",
    "KeyD",
    "Space",
    "ControlLeft",
    "ShiftLeft",
    "KeyE",
    "KeyR",
    "Backquote",
    "F6",
    "F9",
];

/// Mapeamento do `Gamepad API` (indice do botao) para `EInputKey`.
///
/// Usa o layout "standard" (Xbox): 0=A, 1=B, 2=X, 3=Y, 4/5=LB/RB,
/// 6/7=LT/RT, 8=Back, 9=Start, 10/11=LS/RS, 12..15=D-Pad.
pub fn gamepad_button_to_input_key(index: usize) -> Option<InputKey> {
    Some(match index {
        0 => InputKey(200), // Joy1 = A/✕ (pular)
        1 => InputKey(201), // Joy2 = B/○ (agachar)
        2 => InputKey(202), // Joy3 = X/□ (usar/recarregar)
        3 => InputKey(203), // Joy4 = Y/△ (trocar arma)
        4 => InputKey(204), // LB/L1
        5 => InputKey(205), // RB/R1
        6 => InputKey(206), // LT/L2 (analogico, tratado como botao)
        7 => InputKey(207), // RT/R2
        8 => InputKey(208), // Back/Share
        9 => InputKey(209), // Start/Options
        10 => InputKey(210), // LS
        11 => InputKey(211), // RS
        12 => InputKey::UP,    // D-Pad cima
        13 => InputKey::DOWN,  // D-Pad baixo
        14 => InputKey::LEFT,  // D-Pad esquerda
        15 => InputKey::RIGHT, // D-Pad direita
        _ => return None,
    })
}

/// Estado dos botoes/dos eixos de gamepad traduzido para o jogo.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GamepadButtons {
    /// Bitmask dos botoes pressionados (indice do `Gamepad API`).
    pub bits: u32,
    /// `axes[0]` (stick esquerdo X) e `axes[1]` (Y).
    pub left_stick: (f32, f32),
    /// `axes[2]` (stick direito X) e `axes[3]` (Y).
    pub right_stick: (f32, f32),
    /// Gatilhos analogicos (`axes[4]`/`axes[5]` ou `buttons[6/7].value`).
    pub triggers: (f32, f32),
    /// Deadzone aplicada aos sticks (0.15 padrao).
    pub deadzone: f32,
}

impl GamepadButtons {
    /// Atualiza a partir de um snapshot do `Gamepad` (pressed + axes).
    pub fn update(&mut self, buttons: &[(bool, f32)], axes: &[f32]) {
        self.bits = 0;
        for (idx, (pressed, value)) in buttons.iter().enumerate().take(32) {
            if *pressed || *value > 0.5 {
                self.bits |= 1 << idx;
            }
        }
        let axis = |i: usize| axes.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0);
        self.left_stick = (axis(0), axis(1));
        self.right_stick = (axis(2), axis(3));
        self.triggers = (axis(4), axis(5));
        if self.triggers == (0.0, 0.0) {
            // Layouts que expoem LT/RT como botoes 6/7.
            let v6 = buttons.get(6).map(|b| b.1).unwrap_or(0.0);
            let v7 = buttons.get(7).map(|b| b.1).unwrap_or(0.0);
            self.triggers = (v6.max(0.0), v7.max(0.0));
        }
        // Normaliza para -1..1 (alguns navegadores entregam 0..1 nos gatilhos).
        if self.triggers.0 > 1.0 || self.triggers.1 > 1.0 {
            self.triggers = (
                (self.triggers.0 / 255.0).clamp(0.0, 1.0),
                (self.triggers.1 / 255.0).clamp(0.0, 1.0),
            );
        }
    }

    pub fn pressed(&self, index: usize) -> bool {
        index < 32 && (self.bits & (1 << index)) != 0
    }

    /// Stick com deadzone aplicada e reescala para 0..1 (curva linear).
    pub fn stick_value(&self, raw: f32) -> f32 {
        let dz = self.deadzone.clamp(0.0, 0.9);
        let magnitude = raw.abs();
        if magnitude <= dz {
            return 0.0;
        }
        let scaled = (magnitude - dz) / (1.0 - dz);
        scaled.copysign(raw).clamp(-1.0, 1.0)
    }

    /// Eixos de olhar (URU/segundo) a partir do stick direito.
    pub fn look_axes(&self) -> (f32, f32) {
        (
            self.stick_value(self.right_stick.0),
            self.stick_value(self.right_stick.1),
        )
    }

    /// `true` quando algum botao de face esta pressionado (gesto de fullscreen).
    pub fn any_face_pressed(&self) -> bool {
        (0..16).any(|i| self.pressed(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_look_accumulates_and_resets() {
        let mut look = MouseLook::new();
        look.add(3.0, -2.0);
        look.add(1.5, 0.5);
        assert_eq!(look.pending(), (4.5, -1.5));
        assert_eq!(look.take(), (4.5, -1.5));
        assert_eq!(look.take(), (0.0, 0.0));
        assert_eq!(look.samples(), 2);
        // Nao-finitos sao ignorados.
        look.add(f64::NAN, 1.0);
        assert_eq!(look.pending(), (0.0, 0.0));
    }

    #[test]
    fn wheel_builds_integer_steps_and_keeps_remainder() {
        let mut look = MouseLook::new();
        // Um notch = um passo (o `on_wheel` ja divide pela altura da linha).
        look.add_wheel(1.0);
        look.add_wheel(1.0);
        assert_eq!(look.take_wheel(), 2);
        look.add_wheel(0.4);
        assert_eq!(look.take_wheel(), 0, "meio passo ainda nao conta");
        look.add_wheel(0.7);
        assert_eq!(look.take_wheel(), 1, "1.1 notches = 1 passo");
        look.add_wheel(-2.5);
        assert_eq!(look.take_wheel(), -2);
    }

    #[test]
    fn mouse_buttons_map_to_ue_keys() {
        assert_eq!(MouseButton::from_dom(0), Some(MouseButton::Left));
        assert_eq!(MouseButton::from_dom(2), Some(MouseButton::Right));
        assert_eq!(MouseButton::from_dom(1), Some(MouseButton::Middle));
        assert_eq!(MouseButton::from_dom(9), None);
        assert_eq!(MouseButton::Left.input_key(), InputKey::LEFTMouse);
        assert_eq!(MouseButton::Forward.input_key(), InputKey::MOUSE5);
    }

    #[test]
    fn key_capture_respects_pointer_lock_and_reserved_keys() {
        let locked = decide_key_capture("KeyW", false, false, false, true, false);
        assert!(locked.prevent_default);
        assert!(locked.send_to_game);
        let unlocked = decide_key_capture("KeyW", false, false, false, false, false);
        assert!(!unlocked.prevent_default);
        assert!(unlocked.send_to_game);
        let reserved = decide_key_capture("KeyW", true, false, false, true, false);
        assert!(!reserved.prevent_default);
        assert!(!reserved.send_to_game);
        let refresh = decide_key_capture("F5", false, false, false, true, false);
        assert!(!refresh.prevent_default);
        assert!(!refresh.send_to_game);
        // Console aberto: teclas sao texto.
        let editing = decide_key_capture("KeyW", false, false, false, true, true);
        assert!(!editing.send_to_game && !editing.prevent_default);
        // Esc continua indo para o jogo mesmo sem lock.
        let esc = decide_key_capture("Escape", false, false, false, false, false);
        assert!(esc.send_to_game);
    }

    #[test]
    fn keyboard_lock_only_in_fullscreen() {
        assert!(should_lock_keyboard(true, false));
        assert!(!should_lock_keyboard(false, false));
        assert!(!should_lock_keyboard(true, true));
        assert!(KEYBOARD_LOCK_KEYS.contains(&"Escape"));
        assert!(KEYBOARD_LOCK_KEYS.contains(&"KeyW"));
    }

    #[test]
    fn gamepad_standard_layout_maps_face_buttons() {
        assert_eq!(gamepad_button_to_input_key(0), Some(InputKey(200)));
        assert_eq!(gamepad_button_to_input_key(3), Some(InputKey(203)));
        assert_eq!(gamepad_button_to_input_key(12), Some(InputKey::UP));
        assert_eq!(gamepad_button_to_input_key(99), None);
        let mut pad = GamepadButtons {
            deadzone: 0.15,
            ..GamepadButtons::default()
        };
        let buttons: Vec<(bool, f32)> = (0..16)
            .map(|i| (i == 0 || i == 7, if i == 7 { 0.9 } else { 0.0 }))
            .collect();
        pad.update(&buttons, &[0.5, -0.5, 0.0, 0.0]);
        assert!(pad.pressed(0));
        assert!(pad.pressed(7));
        assert!(!pad.pressed(1));
        assert_eq!(pad.triggers, (0.0, 0.9));
        assert!((pad.stick_value(0.5) - (0.5 - 0.15) / 0.85).abs() < 1e-4);
        assert_eq!(pad.stick_value(0.1), 0.0);
        assert!(pad.any_face_pressed());
    }

    #[test]
    fn input_queue_drains_events_in_order() {
        let mut q = InputQueue::new();
        q.push(InputEvent::Key {
            key: InputKey(87),
            pressed: true,
            repeat: false,
        });
        q.push(InputEvent::Mouse {
            button: MouseButton::Left,
            pressed: true,
        });
        q.push(InputEvent::Wheel { delta: 100.0 });
        assert_eq!(q.len(), 3);
        let drained = q.drain();
        assert_eq!(drained.len(), 3);
        assert!(q.is_empty());
        assert!(matches!(drained[0], InputEvent::Key { key, pressed: true, .. } if key == InputKey(87)));
    }

    #[test]
    fn input_queue_is_bounded() {
        let mut q = InputQueue::new();
        for _ in 0..2000 {
            q.push(InputEvent::FocusLost);
        }
        assert!(q.len() <= 512);
    }
}
