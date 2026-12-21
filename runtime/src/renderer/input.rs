//! Entrada de camera (Fase 06) — logica pura.
//!
//! O navegador entrega eventos crus (`keydown`/`keyup`/`mousemove`); este
//! modulo traduz isso para comandos de jogo (`InputState`) e aplica o
//! movimento/olhar na [`Camera`] UE2, sem nenhuma dependencia de DOM — por
//! isso e testavel no host.
//!
//! Convencoes UE2: rotador `(pitch, yaw, roll)` em URU (`65536 = 2*PI`),
//! `yaw` crescente vira para a ESQUERDA e `pitch` crescente olha para CIMA.

use super::camera::Camera;
use super::math::{vec3_add, vec3_normalize, vec3_scale, Vec3};

/// URU por pixel de mouse com a sensibilidade padrao (1 grau a cada ~14 px).
pub const DEFAULT_MOUSE_SENSITIVITY: f32 = 32.0;
/// Limite de pitch (±90 graus) para nao capotar a camera.
pub const MAX_PITCH_URU: i32 = 16384;
/// Velocidade de caminhada padrao (unidades UE2 por segundo).
pub const DEFAULT_MOVE_SPEED: f32 = 420.0;

/// Acoes mapeadas a partir de codigos `KeyboardEvent.code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Forward,
    Back,
    Left,
    Right,
    Up,
    Down,
    Sprint,
}

/// UE2 `EInputAction` values shared by keyboard and mouse event translation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEventKind {
    Press,
    Release,
    Axis,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineInputEvent {
    /// Numeric value from `Engine.Interactions.EInputKey`.
    pub key: u16,
    pub kind: InputEventKind,
    pub delta: f32,
}

/// Translate browser physical codes into UE2 key codes and input edges.
/// The values follow `Engine/Classes/Interactions.uc` in the fork.
pub fn key_event(code: &str, pressed: bool) -> Option<EngineInputEvent> {
    let key = match code {
        "Space" => 32,
        "ArrowUp" => 38,
        "ArrowDown" => 40,
        "ArrowLeft" => 37,
        "ArrowRight" => 39,
        "ShiftLeft" => 160,
        "ShiftRight" => 161,
        "ControlLeft" => 162,
        "ControlRight" => 163,
        "Escape" => 27,
        "Enter" => 13,
        "Tab" => 9,
        "Backspace" => 8,
        "CapsLock" => 20,
        _ if code.len() == 4
            && code.starts_with("Key")
            && code.as_bytes()[3].is_ascii_uppercase() =>
        {
            65 + (code.as_bytes()[3] - b'A') as u16
        }
        _ if code.len() == 6
            && code.starts_with("Digit")
            && code.as_bytes()[5].is_ascii_digit() =>
        {
            48 + (code.as_bytes()[5] - b'0') as u16
        }
        _ if code.starts_with('F')
            && code[1..]
                .parse::<u16>()
                .is_ok_and(|n| (1..=24).contains(&n)) =>
        {
            111 + code[1..].parse::<u16>().unwrap()
        }
        _ if code.len() == 7
            && code.starts_with("Numpad")
            && code.as_bytes()[6].is_ascii_digit() =>
        {
            96 + (code.as_bytes()[6] - b'0') as u16
        }
        "NumpadMultiply" => 106,
        "NumpadAdd" => 107,
        "NumpadSubtract" => 109,
        "NumpadDecimal" => 110,
        "NumpadDivide" => 111,
        "NumpadEnter" => 13,
        "Semicolon" => 186,
        "Equal" => 187,
        "Comma" => 188,
        "Minus" => 189,
        "Period" => 190,
        "Slash" => 191,
        "Backquote" => 192,
        "BracketLeft" => 219,
        "Backslash" => 220,
        "BracketRight" => 221,
        "Quote" => 222,
        _ => return None,
    };
    Some(EngineInputEvent {
        key,
        kind: if pressed {
            InputEventKind::Press
        } else {
            InputEventKind::Release
        },
        delta: 0.0,
    })
}

/// UE2 mouse button values and wheel edge values from `EInputKey`.
pub fn mouse_event(button: i16, pressed: bool) -> Option<EngineInputEvent> {
    let key = match button {
        0 => 1,
        1 => 4,
        2 => 2,
        3 => 193,
        4 => 194,
        _ => return None,
    };
    Some(EngineInputEvent {
        key,
        kind: if pressed {
            InputEventKind::Press
        } else {
            InputEventKind::Release
        },
        delta: 0.0,
    })
}

pub fn wheel_event(delta_y: f64) -> Option<EngineInputEvent> {
    if !delta_y.is_finite() || delta_y == 0.0 {
        return None;
    }
    Some(EngineInputEvent {
        key: if delta_y < 0.0 { 236 } else { 237 },
        kind: InputEventKind::Press,
        delta: 1.0,
    })
}

pub fn mouse_axis(dx: f64, dy: f64) -> [EngineInputEvent; 2] {
    [
        EngineInputEvent {
            key: 228,
            kind: InputEventKind::Axis,
            delta: finite_delta(dx),
        },
        EngineInputEvent {
            key: 229,
            kind: InputEventKind::Axis,
            delta: finite_delta(dy),
        },
    ]
}

fn finite_delta(value: f64) -> f32 {
    if value.is_finite() {
        value.clamp(-32768.0, 32767.0) as f32
    } else {
        0.0
    }
}

/// Mapeia `KeyboardEvent.code` (layout-independente) para uma [`Action`].
pub fn key_action(code: &str) -> Option<Action> {
    match code {
        "KeyW" | "ArrowUp" => Some(Action::Forward),
        "KeyS" | "ArrowDown" => Some(Action::Back),
        "KeyA" => Some(Action::Left),
        "KeyD" => Some(Action::Right),
        "Space" | "KeyE" | "PageUp" => Some(Action::Up),
        "ControlLeft" | "ControlRight" | "KeyQ" | "PageDown" => Some(Action::Down),
        "ShiftLeft" | "ShiftRight" => Some(Action::Sprint),
        _ => None,
    }
}

/// Estado das teclas seguradas no frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputState {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub sprint: bool,
}

impl InputState {
    /// Aplica a borda de descida/levantada de uma tecla.
    pub fn set(&mut self, action: Action, pressed: bool) {
        let slot = match action {
            Action::Forward => &mut self.forward,
            Action::Back => &mut self.back,
            Action::Left => &mut self.left,
            Action::Right => &mut self.right,
            Action::Up => &mut self.up,
            Action::Down => &mut self.down,
            Action::Sprint => &mut self.sprint,
        };
        *slot = pressed;
    }

    /// Aplica um codigo de tecla; retorna `false` quando a tecla nao e
    /// uma acao de movimento (o chamador pode usar o evento para outra
    /// coisa, ex.: gesto de fullscreen).
    pub fn apply_key(&mut self, code: &str, pressed: bool) -> bool {
        match key_action(code) {
            Some(action) => {
                self.set(action, pressed);
                true
            }
            None => false,
        }
    }

    /// Zera todas as teclas (usado ao perder o foco/pointer lock).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Eixos crus `(frente, direita, cima)` no intervalo `-1..=1`.
    pub fn axes(&self) -> (f32, f32, f32) {
        let f = (self.forward as i32 - self.back as i32) as f32;
        let r = (self.right as i32 - self.left as i32) as f32;
        let u = (self.up as i32 - self.down as i32) as f32;
        (f, r, u)
    }

    /// `true` quando alguma direcao esta pressionada.
    pub fn is_moving(&self) -> bool {
        let (f, r, u) = self.axes();
        f != 0.0 || r != 0.0 || u != 0.0
    }
}

/// Controlador de camera (mouse look + WASD/voo livre).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraController {
    pub mouse_sensitivity: f32,
    pub move_speed: f32,
    pub sprint_multiplier: f32,
    pub invert_y: bool,
    pub pitch_limit: i32,
}

impl Default for CameraController {
    fn default() -> Self {
        Self {
            mouse_sensitivity: DEFAULT_MOUSE_SENSITIVITY,
            move_speed: DEFAULT_MOVE_SPEED,
            sprint_multiplier: 2.5,
            invert_y: false,
            pitch_limit: MAX_PITCH_URU,
        }
    }
}

impl CameraController {
    /// Configure camera input from URL options. Invalid values keep defaults.
    pub fn from_query(query: &str) -> Self {
        let mut controller = Self::default();
        for pair in query.trim_start_matches('?').split('&') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            match key {
                "sensitivity" => {
                    if let Ok(value) = value.parse::<f32>() {
                        if value.is_finite() && (0.1..=10.0).contains(&value) {
                            controller.mouse_sensitivity = DEFAULT_MOUSE_SENSITIVITY * value;
                        }
                    }
                }
                "invertY" => controller.invert_y = value == "1" || value == "true",
                _ => {}
            }
        }
        controller
    }
}

/// Normaliza um angulo URU para `[0, 65536)`.
pub fn wrap_uru(v: i32) -> i32 {
    v.rem_euclid(65536)
}

/// Aplica um delta de mouse (pixels) no rotador da camera.
///
/// `dx > 0` (mouse para a direita) diminui o yaw (vira a direita);
/// `dy > 0` (mouse para baixo) diminui o pitch (olha para baixo), a menos
/// que `invert_y` esteja ligado.
pub fn apply_mouse_look(controller: &CameraController, camera: &mut Camera, dx: f32, dy: f32) {
    if !dx.is_finite() || !dy.is_finite() {
        return;
    }
    let sens = if controller.mouse_sensitivity.is_finite() && controller.mouse_sensitivity > 0.0 {
        controller.mouse_sensitivity
    } else {
        DEFAULT_MOUSE_SENSITIVITY
    };
    let (pitch, yaw, roll) = camera.rotation;
    let d_yaw = (-dx * sens).round() as i32;
    let sign = if controller.invert_y { -1.0 } else { 1.0 };
    let d_pitch = (-dy * sens * sign).round() as i32;
    let limit = controller.pitch_limit.max(1).min(MAX_PITCH_URU);
    camera.rotation = (
        clamp_pitch(pitch + d_pitch, limit),
        wrap_uru(yaw + d_yaw),
        roll,
    );
}

fn clamp_pitch(pitch: i32, limit: i32) -> i32 {
    let p = wrap_uru(pitch);
    // Converte para o intervalo -32768..32768 antes de limitar.
    let signed = if p > 32768 { p - 65536 } else { p };
    signed.clamp(-limit, limit)
}

impl CameraController {
    /// Aplica o mouse look (ver [`apply_mouse_look`]).
    pub fn mouse_look(&self, camera: &mut Camera, dx: f32, dy: f32) {
        apply_mouse_look(self, camera, dx, dy);
    }

    /// Integra o movimento no frame: translada a camera e mantem o pitch
    /// dentro do limite.
    pub fn update(&self, camera: &mut Camera, input: &InputState, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let (f, r, u) = input.axes();
        if f == 0.0 && r == 0.0 && u == 0.0 {
            return;
        }
        let forward = camera.forward();
        let right = camera.right();
        let world_up: Vec3 = [0.0, 0.0, 1.0];
        let dir = vec3_add(
            vec3_add(vec3_scale(forward, f), vec3_scale(right, r)),
            vec3_scale(world_up, u),
        );
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if len < 1e-6 {
            return;
        }
        let norm = vec3_scale(dir, 1.0 / len);
        let base = if self.move_speed.is_finite() && self.move_speed > 0.0 {
            self.move_speed
        } else {
            DEFAULT_MOVE_SPEED
        };
        let speed = if input.sprint {
            base * self.sprint_multiplier.max(1.0)
        } else {
            base
        };
        let step = speed * dt;
        camera.position = vec3_add(camera.position, vec3_scale(norm, step));
        // Mantem o pitch limitado (o mouse ja limita, mas o chamador pode
        // escrever `rotation` diretamente).
        let limit = self.pitch_limit.max(1).min(MAX_PITCH_URU);
        let (pitch, yaw, roll) = camera.rotation;
        camera.rotation = (clamp_pitch(pitch, limit), yaw, roll);
    }

    /// Direcao de olhar normalizada (util para billboards/particulas).
    pub fn view_direction(camera: &Camera) -> Vec3 {
        vec3_normalize(camera.forward())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::value::rad_to_uru;

    #[test]
    fn query_options_validate_sensitivity() {
        let controller = CameraController::from_query("?sensitivity=2&invertY=1");
        assert_eq!(
            controller.mouse_sensitivity,
            DEFAULT_MOUSE_SENSITIVITY * 2.0
        );
        assert!(controller.invert_y);
        for value in ["NaN", "inf", "0", "-1", "11", "invalid"] {
            assert_eq!(
                CameraController::from_query(&format!("?sensitivity={value}")).mouse_sensitivity,
                DEFAULT_MOUSE_SENSITIVITY
            );
        }
    }

    #[test]
    fn key_mapping_covers_wasd_and_arrows() {
        assert_eq!(key_action("KeyW"), Some(Action::Forward));
        assert_eq!(key_action("ArrowUp"), Some(Action::Forward));
        assert_eq!(key_action("KeyS"), Some(Action::Back));
        assert_eq!(key_action("KeyA"), Some(Action::Left));
        assert_eq!(key_action("KeyD"), Some(Action::Right));
        assert_eq!(key_action("Space"), Some(Action::Up));
        assert_eq!(key_action("ShiftLeft"), Some(Action::Sprint));
        assert_eq!(key_action("KeyZ"), None);
    }

    #[test]
    fn browser_keys_translate_to_fork_einputkey_codes() {
        assert_eq!(
            key_event("KeyW", true),
            Some(EngineInputEvent {
                key: 87,
                kind: InputEventKind::Press,
                delta: 0.0
            })
        );
        assert_eq!(key_event("Space", false).unwrap().key, 32);
        assert_eq!(key_event("ShiftLeft", true).unwrap().key, 160);
        assert_eq!(key_event("F5", true).unwrap().key, 116);
        assert_eq!(key_event("Numpad7", false).unwrap().key, 103);
        assert_eq!(key_event("Backquote", true).unwrap().key, 192);
        assert_eq!(mouse_event(0, true).unwrap().key, 1);
        assert_eq!(mouse_event(2, false).unwrap().key, 2);
        assert_eq!(wheel_event(-1.0).unwrap().key, 236);
        assert_eq!(wheel_event(f64::NAN), None);
        assert_eq!(mouse_axis(f64::INFINITY, -12.0)[0].delta, 0.0);
        assert_eq!(mouse_axis(12.0, -12.0)[1].delta, -12.0);
    }

    #[test]
    fn input_state_tracks_opposite_keys() {
        let mut input = InputState::default();
        assert!(!input.is_moving());
        assert!(input.apply_key("KeyW", true));
        assert!(input.apply_key("KeyD", true));
        assert_eq!(input.axes(), (1.0, 1.0, 0.0));
        assert!(input.is_moving());
        // Soltar W.
        assert!(input.apply_key("KeyW", false));
        assert_eq!(input.axes(), (0.0, 1.0, 0.0));
        // Tecla desconhecida nao altera nada.
        assert!(!input.apply_key("KeyZ", true));
        input.clear();
        assert!(!input.is_moving());
    }

    #[test]
    fn opposite_keys_cancel_out() {
        let mut input = InputState::default();
        input.set(Action::Forward, true);
        input.set(Action::Back, true);
        assert_eq!(input.axes(), (0.0, 0.0, 0.0));
        assert!(!input.is_moving());
    }

    #[test]
    fn mouse_right_turns_right_and_down_looks_down() {
        let controller = CameraController::default();
        let mut cam = Camera::default();
        controller.mouse_look(&mut cam, 100.0, 0.0);
        // Yaw diminui (vira a direita): 65536 - 100*32.
        assert_eq!(
            cam.rotation.1,
            wrap_uru(-(100.0f32 * DEFAULT_MOUSE_SENSITIVITY) as i32)
        );
        let mut cam2 = Camera::default();
        controller.mouse_look(&mut cam2, 0.0, 100.0);
        assert!(cam2.rotation.0 < 0, "pitch negativo olha para baixo");
        // Invertido.
        let inv = CameraController {
            invert_y: true,
            ..CameraController::default()
        };
        let mut cam3 = Camera::default();
        inv.mouse_look(&mut cam3, 0.0, 100.0);
        assert!(cam3.rotation.0 > 0);
    }

    #[test]
    fn pitch_is_clamped_to_the_limit() {
        let controller = CameraController::default();
        let mut cam = Camera::default();
        for _ in 0..200 {
            controller.mouse_look(&mut cam, 0.0, 100.0);
        }
        assert_eq!(cam.rotation.0, -MAX_PITCH_URU);
        for _ in 0..400 {
            controller.mouse_look(&mut cam, 0.0, -100.0);
        }
        assert_eq!(cam.rotation.0, MAX_PITCH_URU);
    }

    #[test]
    fn yaw_wraps_around_full_turn() {
        let controller = CameraController::default();
        let mut cam = Camera::default();
        controller.mouse_look(&mut cam, 5000.0, 0.0);
        assert!((0..65536).contains(&cam.rotation.1));
    }

    #[test]
    fn forward_input_moves_along_positive_x() {
        let controller = CameraController::default();
        let mut cam = Camera::default();
        let mut input = InputState::default();
        input.set(Action::Forward, true);
        controller.update(&mut cam, &input, 0.5);
        assert!((cam.position[0] - DEFAULT_MOVE_SPEED * 0.5).abs() < 0.01);
        assert!(cam.position[1].abs() < 1e-3);
        assert!(cam.position[2].abs() < 1e-3);
    }

    #[test]
    fn strafe_uses_right_axis_and_up_uses_world_z() {
        let controller = CameraController::default();
        let mut cam = Camera::default();
        let mut input = InputState::default();
        input.set(Action::Right, true);
        // Direita no UE2 = -Y.
        controller.update(&mut cam, &input, 1.0);
        assert!(cam.position[1] < 0.0);
        let mut cam2 = Camera::default();
        let mut input2 = InputState::default();
        input2.set(Action::Up, true);
        controller.update(&mut cam2, &input2, 1.0);
        assert!((cam2.position[2] - DEFAULT_MOVE_SPEED).abs() < 0.01);
    }

    #[test]
    fn sprint_multiplies_speed() {
        let controller = CameraController::default();
        let mut slow = Camera::default();
        let mut fast = Camera::default();
        let mut input = InputState::default();
        input.set(Action::Forward, true);
        controller.update(&mut slow, &input, 1.0);
        input.set(Action::Sprint, true);
        controller.update(&mut fast, &input, 1.0);
        assert!(fast.position[0] > slow.position[0]);
    }

    #[test]
    fn zero_dt_or_no_input_keeps_camera_still() {
        let controller = CameraController::default();
        let mut cam = Camera::default();
        let input = InputState {
            forward: true,
            ..InputState::default()
        };
        controller.update(&mut cam, &input, 0.0);
        assert_eq!(cam.position, [0.0, 0.0, 0.0]);
        controller.update(&mut cam, &InputState::default(), 1.0);
        assert_eq!(cam.position, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn looking_up_moves_forward_upward() {
        let controller = CameraController::default();
        let mut cam = Camera::default();
        cam.rotation.0 = rad_to_uru(std::f32::consts::FRAC_PI_4);
        let mut input = InputState::default();
        input.set(Action::Forward, true);
        controller.update(&mut cam, &input, 1.0);
        assert!(cam.position[2] > 0.0);
    }
}
