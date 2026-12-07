//! Input de jogo da Phase 07 — logica pura, testavel no host.
//!
//! Camadas:
//!
//! 1. [`EInputKey`] — enum espelhando o `EInputKey` do UE2 (usado pelo
//!    `PlayerInput` e pelos binds do jogo).
//! 2. [`GameAction`] + [`default_bindings`] — tabela de teclas padrao da
//!    Phase 07 (WASD, Espaco pula, Shift corre, Ctrl agacha, E usa,
//!    R recarrega, mouse mira/atira, roda troca de arma, Esc menu),
//!    mapeada por `KeyboardEvent.code` (posicao fisica — funciona em
//!    AZERTY/ABNT2, ja que `KeyW` e a tecla fisica do W regardless do layout).
//! 3. [`PlayerInputFrame`] — o que e injetado no `PlayerInput` a cada tick:
//!    teclas pressionadas/soltas/seguradas, deltas de mouse, roda e os
//!    eixos estilo UE2 (`aForward`, `aStrafe`, `aTurn`, `aLookUp`, `bFire`...).
//!
//! Convencao de codigos: `KeyboardEvent.code` para teclado, `"Mouse0"`,
//! `"Mouse1"`, `"Mouse2"` para botoes e `"WheelUp"`/`"WheelDown"` para a roda.

/// Tecla do enum `EInputKey` do UE2 (subconjunto usado pelo jogo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EInputKey {
    None,
    LeftMouse,
    RightMouse,
    MiddleMouse,
    X1Mouse,
    X2Mouse,
    Backspace,
    Tab,
    Enter,
    Shift,
    Ctrl,
    Alt,
    Pause,
    CapsLock,
    Escape,
    Space,
    PageUp,
    PageDown,
    End,
    Home,
    Left,
    Up,
    Right,
    Down,
    Insert,
    Delete,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    MouseWheelUp,
    MouseWheelDown,
}

impl EInputKey {
    /// Nome no estilo UE2 (`IK_Space`, `IK_W`, `IK_LeftMouse`...).
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "IK_None",
            Self::LeftMouse => "IK_LeftMouse",
            Self::RightMouse => "IK_RightMouse",
            Self::MiddleMouse => "IK_MiddleMouse",
            Self::X1Mouse => "IK_X1Mouse",
            Self::X2Mouse => "IK_X2Mouse",
            Self::Backspace => "IK_Backspace",
            Self::Tab => "IK_Tab",
            Self::Enter => "IK_Enter",
            Self::Shift => "IK_Shift",
            Self::Ctrl => "IK_Ctrl",
            Self::Alt => "IK_Alt",
            Self::Pause => "IK_Pause",
            Self::CapsLock => "IK_CapsLock",
            Self::Escape => "IK_Escape",
            Self::Space => "IK_Space",
            Self::PageUp => "IK_PageUp",
            Self::PageDown => "IK_PageDown",
            Self::End => "IK_End",
            Self::Home => "IK_Home",
            Self::Left => "IK_Left",
            Self::Up => "IK_Up",
            Self::Right => "IK_Right",
            Self::Down => "IK_Down",
            Self::Insert => "IK_Insert",
            Self::Delete => "IK_Delete",
            Self::Digit0 => "IK_0",
            Self::Digit1 => "IK_1",
            Self::Digit2 => "IK_2",
            Self::Digit3 => "IK_3",
            Self::Digit4 => "IK_4",
            Self::Digit5 => "IK_5",
            Self::Digit6 => "IK_6",
            Self::Digit7 => "IK_7",
            Self::Digit8 => "IK_8",
            Self::Digit9 => "IK_9",
            Self::A => "IK_A",
            Self::B => "IK_B",
            Self::C => "IK_C",
            Self::D => "IK_D",
            Self::E => "IK_E",
            Self::F => "IK_F",
            Self::G => "IK_G",
            Self::H => "IK_H",
            Self::I => "IK_I",
            Self::J => "IK_J",
            Self::K => "IK_K",
            Self::L => "IK_L",
            Self::M => "IK_M",
            Self::N => "IK_N",
            Self::O => "IK_O",
            Self::P => "IK_P",
            Self::Q => "IK_Q",
            Self::R => "IK_R",
            Self::S => "IK_S",
            Self::T => "IK_T",
            Self::U => "IK_U",
            Self::V => "IK_V",
            Self::W => "IK_W",
            Self::X => "IK_X",
            Self::Y => "IK_Y",
            Self::Z => "IK_Z",
            Self::F1 => "IK_F1",
            Self::F2 => "IK_F2",
            Self::F3 => "IK_F3",
            Self::F4 => "IK_F4",
            Self::F5 => "IK_F5",
            Self::F6 => "IK_F6",
            Self::F7 => "IK_F7",
            Self::F8 => "IK_F8",
            Self::F9 => "IK_F9",
            Self::F10 => "IK_F10",
            Self::F11 => "IK_F11",
            Self::F12 => "IK_F12",
            Self::MouseWheelUp => "IK_MouseWheelUp",
            Self::MouseWheelDown => "IK_MouseWheelDown",
        }
    }

    /// Resolve um nome UE2 (`IK_W`) de volta para a tecla.
    pub fn from_name(name: &str) -> Option<Self> {
        let n = name.trim();
        Some(match n {
            "IK_None" | "None" => Self::None,
            "IK_LeftMouse" => Self::LeftMouse,
            "IK_RightMouse" => Self::RightMouse,
            "IK_MiddleMouse" => Self::MiddleMouse,
            "IK_X1Mouse" => Self::X1Mouse,
            "IK_X2Mouse" => Self::X2Mouse,
            "IK_Backspace" => Self::Backspace,
            "IK_Tab" => Self::Tab,
            "IK_Enter" => Self::Enter,
            "IK_Shift" => Self::Shift,
            "IK_Ctrl" => Self::Ctrl,
            "IK_Alt" => Self::Alt,
            "IK_Pause" => Self::Pause,
            "IK_CapsLock" => Self::CapsLock,
            "IK_Escape" | "Escape" => Self::Escape,
            "IK_Space" | "Space" => Self::Space,
            "IK_PageUp" => Self::PageUp,
            "IK_PageDown" => Self::PageDown,
            "IK_End" => Self::End,
            "IK_Home" => Self::Home,
            "IK_Left" => Self::Left,
            "IK_Up" => Self::Up,
            "IK_Right" => Self::Right,
            "IK_Down" => Self::Down,
            "IK_Insert" => Self::Insert,
            "IK_Delete" => Self::Delete,
            "IK_0" => Self::Digit0,
            "IK_1" => Self::Digit1,
            "IK_2" => Self::Digit2,
            "IK_3" => Self::Digit3,
            "IK_4" => Self::Digit4,
            "IK_5" => Self::Digit5,
            "IK_6" => Self::Digit6,
            "IK_7" => Self::Digit7,
            "IK_8" => Self::Digit8,
            "IK_9" => Self::Digit9,
            "IK_A" | "A" => Self::A,
            "IK_B" | "B" => Self::B,
            "IK_C" | "C" => Self::C,
            "IK_D" | "D" => Self::D,
            "IK_E" | "E" => Self::E,
            "IK_F" | "F" => Self::F,
            "IK_G" | "G" => Self::G,
            "IK_H" | "H" => Self::H,
            "IK_I" | "I" => Self::I,
            "IK_J" | "J" => Self::J,
            "IK_K" | "K" => Self::K,
            "IK_L" | "L" => Self::L,
            "IK_M" | "M" => Self::M,
            "IK_N" | "N" => Self::N,
            "IK_O" | "O" => Self::O,
            "IK_P" | "P" => Self::P,
            "IK_Q" | "Q" => Self::Q,
            "IK_R" | "R" => Self::R,
            "IK_S" | "S" => Self::S,
            "IK_T" | "T" => Self::T,
            "IK_U" | "U" => Self::U,
            "IK_V" | "V" => Self::V,
            "IK_W" | "W" => Self::W,
            "IK_X" | "X" => Self::X,
            "IK_Y" | "Y" => Self::Y,
            "IK_Z" | "Z" => Self::Z,
            "IK_F1" => Self::F1,
            "IK_F2" => Self::F2,
            "IK_F3" => Self::F3,
            "IK_F4" => Self::F4,
            "IK_F5" => Self::F5,
            "IK_F6" => Self::F6,
            "IK_F7" => Self::F7,
            "IK_F8" => Self::F8,
            "IK_F9" => Self::F9,
            "IK_F10" => Self::F10,
            "IK_F11" => Self::F11,
            "IK_F12" => Self::F12,
            "IK_MouseWheelUp" => Self::MouseWheelUp,
            "IK_MouseWheelDown" => Self::MouseWheelDown,
            _ => return None,
        })
    }
}

/// Acao de jogo à qual uma tecla/botao e ligada (rebindavel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameAction {
    MoveForward,
    MoveBackward,
    StrafeLeft,
    StrafeRight,
    Jump,
    Crouch,
    Sprint,
    Use,
    Reload,
    Fire,
    AltFire,
    NextWeapon,
    PreviousWeapon,
    Menu,
}

impl GameAction {
    /// Tecla `EInputKey` padrao da acao (para injecao no `PlayerInput`).
    pub fn default_input_key(self) -> EInputKey {
        match self {
            Self::MoveForward => EInputKey::W,
            Self::MoveBackward => EInputKey::S,
            Self::StrafeLeft => EInputKey::A,
            Self::StrafeRight => EInputKey::D,
            Self::Jump => EInputKey::Space,
            Self::Crouch => EInputKey::Ctrl,
            Self::Sprint => EInputKey::Shift,
            Self::Use => EInputKey::E,
            Self::Reload => EInputKey::R,
            Self::Fire => EInputKey::LeftMouse,
            Self::AltFire => EInputKey::RightMouse,
            Self::NextWeapon => EInputKey::MouseWheelUp,
            Self::PreviousWeapon => EInputKey::MouseWheelDown,
            Self::Menu => EInputKey::Escape,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::MoveForward => "MoveForward",
            Self::MoveBackward => "MoveBackward",
            Self::StrafeLeft => "StrafeLeft",
            Self::StrafeRight => "StrafeRight",
            Self::Jump => "Jump",
            Self::Crouch => "Crouch",
            Self::Sprint => "Sprint",
            Self::Use => "Use",
            Self::Reload => "Reload",
            Self::Fire => "Fire",
            Self::AltFire => "AltFire",
            Self::NextWeapon => "NextWeapon",
            Self::PreviousWeapon => "PreviousWeapon",
            Self::Menu => "Menu",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim() {
            "MoveForward" => Self::MoveForward,
            "MoveBackward" => Self::MoveBackward,
            "StrafeLeft" => Self::StrafeLeft,
            "StrafeRight" => Self::StrafeRight,
            "Jump" => Self::Jump,
            "Crouch" => Self::Crouch,
            "Sprint" => Self::Sprint,
            "Use" => Self::Use,
            "Reload" => Self::Reload,
            "Fire" => Self::Fire,
            "AltFire" => Self::AltFire,
            "NextWeapon" => Self::NextWeapon,
            "PreviousWeapon" => Self::PreviousWeapon,
            "Menu" => Self::Menu,
            _ => return None,
        })
    }
}

/// Tabela de binds: codigo fisico (`KeyboardEvent.code` / `"Mouse0"` /
/// `"WheelUp"`) -> acao de jogo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBindings {
    pub map: Vec<(String, GameAction)>,
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self::standard()
    }
}

impl KeyBindings {
    /// Binds padrao da Phase 07 (WASD + mouse + roda + Esc).
    ///
    /// Usa posicao fisica (`code`), entao funciona em AZERTY (onde a tecla
    /// fisica do W e `KeyW`) e em ABNT2.
    pub fn standard() -> Self {
        let map: Vec<(&str, GameAction)> = vec![
            ("KeyW", GameAction::MoveForward),
            ("ArrowUp", GameAction::MoveForward),
            ("KeyS", GameAction::MoveBackward),
            ("ArrowDown", GameAction::MoveBackward),
            ("KeyA", GameAction::StrafeLeft),
            ("KeyD", GameAction::StrafeRight),
            ("Space", GameAction::Jump),
            ("ControlLeft", GameAction::Crouch),
            ("ControlRight", GameAction::Crouch),
            ("ShiftLeft", GameAction::Sprint),
            ("ShiftRight", GameAction::Sprint),
            ("KeyE", GameAction::Use),
            ("KeyR", GameAction::Reload),
            ("Mouse0", GameAction::Fire),
            ("Mouse2", GameAction::AltFire),
            ("WheelUp", GameAction::NextWeapon),
            ("WheelDown", GameAction::PreviousWeapon),
            ("Escape", GameAction::Menu),
        ];
        Self {
            map: map.into_iter().map(|(c, a)| (c.to_string(), a)).collect(),
        }
    }

    /// Acao ligada a um codigo (primeiro bind vence).
    pub fn action_for(&self, code: &str) -> Option<GameAction> {
        self.map
            .iter()
            .find(|(c, _)| c.eq_ignore_ascii_case(code))
            .map(|(_, a)| *a)
    }

    /// Rebind: liga `code` a `action`, substituindo qualquer bind anterior
    /// da mesma acao (sem conflitos).
    pub fn rebind(&mut self, code: &str, action: GameAction) {
        self.map.retain(|(_, a)| *a != action);
        self.map.push((code.to_string(), action));
    }
}

/// Traduz `KeyboardEvent.code` (teclado, posicao fisica) para [`EInputKey`].
pub fn code_to_input_key(code: &str) -> Option<EInputKey> {
    Some(match code {
        "Backspace" => EInputKey::Backspace,
        "Tab" => EInputKey::Tab,
        "Enter" => EInputKey::Enter,
        "ShiftLeft" | "ShiftRight" => EInputKey::Shift,
        "ControlLeft" | "ControlRight" => EInputKey::Ctrl,
        "AltLeft" | "AltRight" => EInputKey::Alt,
        "Pause" => EInputKey::Pause,
        "CapsLock" => EInputKey::CapsLock,
        "Escape" => EInputKey::Escape,
        "Space" => EInputKey::Space,
        "PageUp" => EInputKey::PageUp,
        "PageDown" => EInputKey::PageDown,
        "End" => EInputKey::End,
        "Home" => EInputKey::Home,
        "ArrowLeft" => EInputKey::Left,
        "ArrowUp" => EInputKey::Up,
        "ArrowRight" => EInputKey::Right,
        "ArrowDown" => EInputKey::Down,
        "Insert" => EInputKey::Insert,
        "Delete" => EInputKey::Delete,
        "Digit0" => EInputKey::Digit0,
        "Digit1" => EInputKey::Digit1,
        "Digit2" => EInputKey::Digit2,
        "Digit3" => EInputKey::Digit3,
        "Digit4" => EInputKey::Digit4,
        "Digit5" => EInputKey::Digit5,
        "Digit6" => EInputKey::Digit6,
        "Digit7" => EInputKey::Digit7,
        "Digit8" => EInputKey::Digit8,
        "Digit9" => EInputKey::Digit9,
        "KeyA" => EInputKey::A,
        "KeyB" => EInputKey::B,
        "KeyC" => EInputKey::C,
        "KeyD" => EInputKey::D,
        "KeyE" => EInputKey::E,
        "KeyF" => EInputKey::F,
        "KeyG" => EInputKey::G,
        "KeyH" => EInputKey::H,
        "KeyI" => EInputKey::I,
        "KeyJ" => EInputKey::J,
        "KeyK" => EInputKey::K,
        "KeyL" => EInputKey::L,
        "KeyM" => EInputKey::M,
        "KeyN" => EInputKey::N,
        "KeyO" => EInputKey::O,
        "KeyP" => EInputKey::P,
        "KeyQ" => EInputKey::Q,
        "KeyR" => EInputKey::R,
        "KeyS" => EInputKey::S,
        "KeyT" => EInputKey::T,
        "KeyU" => EInputKey::U,
        "KeyV" => EInputKey::V,
        "KeyW" => EInputKey::W,
        "KeyX" => EInputKey::X,
        "KeyY" => EInputKey::Y,
        "KeyZ" => EInputKey::Z,
        "F1" => EInputKey::F1,
        "F2" => EInputKey::F2,
        "F3" => EInputKey::F3,
        "F4" => EInputKey::F4,
        "F5" => EInputKey::F5,
        "F6" => EInputKey::F6,
        "F7" => EInputKey::F7,
        "F8" => EInputKey::F8,
        "F9" => EInputKey::F9,
        "F10" => EInputKey::F10,
        "F11" => EInputKey::F11,
        "F12" => EInputKey::F12,
        _ => return None,
    })
}

/// Traduz o botao do mouse (`MouseEvent.button`: 0/1/2/3/4) para [`EInputKey`].
pub fn mouse_button_to_input_key(button: u16) -> Option<EInputKey> {
    Some(match button {
        0 => EInputKey::LeftMouse,
        1 => EInputKey::MiddleMouse,
        2 => EInputKey::RightMouse,
        3 => EInputKey::X1Mouse,
        4 => EInputKey::X2Mouse,
        _ => return None,
    })
}

/// Eixos de entrada no estilo UE2 (`PlayerInput.aForward` etc.).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InputAxes {
    pub a_forward: f32,
    pub a_strafe: f32,
    pub a_up: f32,
    /// Yaw do mouse acumulado no tick (URU por segundo, estilo `aTurn`).
    pub a_turn: f32,
    /// Pitch do mouse acumulado no tick (URU por segundo, estilo `aLookUp`).
    pub a_look_up: f32,
    pub b_jump: bool,
    pub b_crouch: bool,
    pub b_sprint: bool,
    pub b_fire: bool,
    pub b_alt_fire: bool,
    pub b_use: bool,
    pub b_reload: bool,
}

/// Frame de entrada acumulado entre dois ticks — e o que o `PlayerInput`
/// consome (ver [`crate::vm::VirtualMachine::inject_player_input`]).
#[derive(Debug, Clone, Default)]
pub struct PlayerInputFrame {
    /// Teclas pressionadas neste frame (borda de subida).
    pub pressed: Vec<EInputKey>,
    /// Teclas soltas neste frame (borda de descida).
    pub released: Vec<EInputKey>,
    /// Teclas seguradas (estado atual).
    pub held: Vec<EInputKey>,
    /// Delta de mouse acumulado no frame (pixels, bruto do Pointer Lock).
    pub mouse_dx: f32,
    pub mouse_dy: f32,
    /// Passos da roda acumulados (+1 para cima, -1 para baixo).
    pub wheel: i32,
    /// Acoes seguradas derived dos binds.
    pub actions_held: Vec<GameAction>,
}

impl PlayerInputFrame {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra borda de subida de uma tecla.
    pub fn press(&mut self, key: EInputKey) {
        if key == EInputKey::None {
            return;
        }
        if !self.held.contains(&key) {
            self.held.push(key);
        }
        if !self.pressed.contains(&key) {
            self.pressed.push(key);
        }
    }

    /// Registra borda de descida de uma tecla.
    pub fn release(&mut self, key: EInputKey) {
        self.held.retain(|&k| k != key);
        if !self.released.contains(&key) {
            self.released.push(key);
        }
    }

    /// Solta tudo (perda de foco/pointer lock).
    pub fn clear(&mut self) {
        for &k in &self.held {
            if !self.released.contains(&k) {
                self.released.push(k);
            }
        }
        self.held.clear();
    }

    pub fn add_mouse_delta(&mut self, dx: f32, dy: f32) {
        if dx.is_finite() {
            self.mouse_dx += dx;
        }
        if dy.is_finite() {
            self.mouse_dy += dy;
        }
    }

    pub fn add_wheel(&mut self, steps: i32) {
        self.wheel += steps;
    }

    /// `true` se a tecla esta segurada.
    pub fn is_held(&self, key: EInputKey) -> bool {
        self.held.contains(&key)
    }

    /// Atualiza as acoes seguradas a partir dos binds e das teclas held.
    pub fn refresh_actions(&mut self, bindings: &KeyBindings) {
        self.actions_held.clear();
        for key in &self.held {
            // Seta tambem cobre as setas (binds secundarios de movimento).
            let arrow_action = match key {
                EInputKey::Up => Some(GameAction::MoveForward),
                EInputKey::Down => Some(GameAction::MoveBackward),
                _ => None,
            };
            if let Some(action) = arrow_action {
                if !self.actions_held.contains(&action) {
                    self.actions_held.push(action);
                }
                continue;
            }
            // Encontra o codigo que gerou essa tecla: percorre os binds e
            // casa pelo EInputKey padrao da acao.
            for (_, action) in &bindings.map {
                if action.default_input_key() == *key && !self.actions_held.contains(action) {
                    self.actions_held.push(*action);
                }
            }
        }
    }

    /// Eixos estilo UE2 derivados do frame + sensibilidade do mouse.
    ///
    /// `sensitivity_uru_per_pixel` converte pixels em URU (ver
    /// `renderer::input::DEFAULT_MOUSE_SENSITIVITY`); `invert_y` inverte o
    /// pitch.
    pub fn axes(&self, sensitivity_uru_per_pixel: f32, invert_y: bool) -> InputAxes {
        let mut axes = InputAxes {
            a_forward: 0.0,
            a_strafe: 0.0,
            a_up: 0.0,
            a_turn: 0.0,
            a_look_up: 0.0,
            b_jump: self.actions_held.contains(&GameAction::Jump),
            b_crouch: self.actions_held.contains(&GameAction::Crouch),
            b_sprint: self.actions_held.contains(&GameAction::Sprint),
            b_fire: self.actions_held.contains(&GameAction::Fire),
            b_alt_fire: self.actions_held.contains(&GameAction::AltFire),
            b_use: self.actions_held.contains(&GameAction::Use),
            b_reload: self.actions_held.contains(&GameAction::Reload),
        };
        if self.actions_held.contains(&GameAction::MoveForward) {
            axes.a_forward += 1.0;
        }
        if self.actions_held.contains(&GameAction::MoveBackward) {
            axes.a_forward -= 1.0;
        }
        if self.actions_held.contains(&GameAction::StrafeRight) {
            axes.a_strafe += 1.0;
        }
        if self.actions_held.contains(&GameAction::StrafeLeft) {
            axes.a_strafe -= 1.0;
        }
        let sens = if sensitivity_uru_per_pixel.is_finite() && sensitivity_uru_per_pixel > 0.0 {
            sensitivity_uru_per_pixel
        } else {
            32.0
        };
        // UE2: mouse para a direita (dx>0) vira para a direita (yaw negativo
        // em URU "vira a esquerda positiva"); mouse para baixo (dy>0) olha
        // para baixo (pitch negativo).
        axes.a_turn = -self.mouse_dx * sens;
        let sign = if invert_y { -1.0 } else { 1.0 };
        axes.a_look_up = -self.mouse_dy * sens * sign;
        axes
    }

    /// Consome o frame no fim do tick: limpa bordas e deltas, mantem `held`.
    pub fn finish_tick(&mut self) {
        self.pressed.clear();
        self.released.clear();
        self.mouse_dx = 0.0;
        self.mouse_dy = 0.0;
        self.wheel = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_bindings_cover_phase07_keys() {
        let b = KeyBindings::standard();
        assert_eq!(b.action_for("KeyW"), Some(GameAction::MoveForward));
        assert_eq!(b.action_for("KeyA"), Some(GameAction::StrafeLeft));
        assert_eq!(b.action_for("KeyS"), Some(GameAction::MoveBackward));
        assert_eq!(b.action_for("KeyD"), Some(GameAction::StrafeRight));
        assert_eq!(b.action_for("Space"), Some(GameAction::Jump));
        assert_eq!(b.action_for("ControlLeft"), Some(GameAction::Crouch));
        assert_eq!(b.action_for("ShiftLeft"), Some(GameAction::Sprint));
        assert_eq!(b.action_for("KeyE"), Some(GameAction::Use));
        assert_eq!(b.action_for("KeyR"), Some(GameAction::Reload));
        assert_eq!(b.action_for("Mouse0"), Some(GameAction::Fire));
        assert_eq!(b.action_for("Mouse2"), Some(GameAction::AltFire));
        assert_eq!(b.action_for("WheelUp"), Some(GameAction::NextWeapon));
        assert_eq!(b.action_for("WheelDown"), Some(GameAction::PreviousWeapon));
        assert_eq!(b.action_for("Escape"), Some(GameAction::Menu));
        assert_eq!(b.action_for("KeyZ"), None);
    }

    #[test]
    fn layout_independent_codes_map_to_physical_keys() {
        // Em AZERTY o "W" do teclado e `KeyW` (posicao fisica); em ABNT2
        // tambem. O codigo nao muda com o layout.
        assert_eq!(code_to_input_key("KeyW"), Some(EInputKey::W));
        assert_eq!(code_to_input_key("KeyZ"), Some(EInputKey::Z));
        assert_eq!(code_to_input_key("Space"), Some(EInputKey::Space));
        assert_eq!(code_to_input_key("Escape"), Some(EInputKey::Escape));
        assert_eq!(code_to_input_key("ControlLeft"), Some(EInputKey::Ctrl));
        assert_eq!(code_to_input_key("F5"), Some(EInputKey::F5));
        assert_eq!(code_to_input_key("Numpad5"), None);
    }

    #[test]
    fn mouse_buttons_map() {
        assert_eq!(mouse_button_to_input_key(0), Some(EInputKey::LeftMouse));
        assert_eq!(mouse_button_to_input_key(2), Some(EInputKey::RightMouse));
        assert_eq!(mouse_button_to_input_key(1), Some(EInputKey::MiddleMouse));
        assert_eq!(mouse_button_to_input_key(9), None);
    }

    #[test]
    fn input_key_names_roundtrip() {
        for key in [
            EInputKey::W,
            EInputKey::Space,
            EInputKey::LeftMouse,
            EInputKey::Escape,
            EInputKey::MouseWheelUp,
            EInputKey::F12,
            EInputKey::Digit9,
        ] {
            assert_eq!(EInputKey::from_name(key.name()), Some(key));
        }
        assert_eq!(EInputKey::from_name("IK_Space"), Some(EInputKey::Space));
        assert_eq!(EInputKey::from_name("W"), Some(EInputKey::W));
        assert_eq!(EInputKey::from_name("IK_Nope"), None);
    }

    #[test]
    fn rebind_replaces_previous_binding_without_conflicts() {
        let mut b = KeyBindings::standard();
        b.rebind("KeyP", GameAction::Jump);
        assert_eq!(b.action_for("KeyP"), Some(GameAction::Jump));
        // O bind antigo do pulo foi substituido (sem duas teclas para Jump).
        assert_eq!(b.action_for("Space"), None);
        let jumps = b
            .map
            .iter()
            .filter(|(_, a)| *a == GameAction::Jump)
            .count();
        assert_eq!(jumps, 1);
    }

    #[test]
    fn frame_tracks_press_release_hold() {
        let mut f = PlayerInputFrame::new();
        f.press(EInputKey::W);
        f.press(EInputKey::W); // repetido nao duplica
        assert_eq!(f.pressed, vec![EInputKey::W]);
        assert!(f.is_held(EInputKey::W));
        f.press(EInputKey::Space);
        f.release(EInputKey::W);
        assert!(!f.is_held(EInputKey::W));
        assert!(f.is_held(EInputKey::Space));
        assert_eq!(f.released, vec![EInputKey::W]);
        f.finish_tick();
        assert!(f.pressed.is_empty() && f.released.is_empty());
        assert!(f.is_held(EInputKey::Space), "held sobrevive ao tick");
        f.clear();
        assert!(!f.is_held(EInputKey::Space));
        assert_eq!(f.released, vec![EInputKey::Space]);
    }

    #[test]
    fn frame_axes_follow_ue2_conventions() {
        let b = KeyBindings::standard();
        let mut f = PlayerInputFrame::new();
        f.press(EInputKey::W);
        f.press(EInputKey::D);
        f.press(EInputKey::Space);
        f.press(EInputKey::LeftMouse);
        f.refresh_actions(&b);
        f.add_mouse_delta(100.0, 50.0);
        let axes = f.axes(32.0, false);
        assert_eq!(axes.a_forward, 1.0);
        assert_eq!(axes.a_strafe, 1.0);
        assert!(axes.b_jump);
        assert!(axes.b_fire);
        // dx>0 -> aTurn negativo (vira direita); dy>0 -> aLookUp negativo.
        assert!((axes.a_turn - (-100.0 * 32.0)).abs() < 1e-3);
        assert!((axes.a_look_up - (-50.0 * 32.0)).abs() < 1e-3);
        // invert_y inverte o pitch.
        let inv = f.axes(32.0, true);
        assert!((inv.a_look_up - (50.0 * 32.0)).abs() < 1e-3);
        assert!((inv.a_turn - axes.a_turn).abs() < 1e-3);
    }

    #[test]
    fn wheel_accumulates_and_resets_per_tick() {
        let mut f = PlayerInputFrame::new();
        f.add_wheel(1);
        f.add_wheel(1);
        f.add_wheel(-1);
        assert_eq!(f.wheel, 1);
        f.finish_tick();
        assert_eq!(f.wheel, 0);
    }

    #[test]
    fn mouse_deltas_ignore_non_finite() {
        let mut f = PlayerInputFrame::new();
        f.add_mouse_delta(f32::NAN, f32::INFINITY);
        f.add_mouse_delta(10.0, -5.0);
        assert_eq!(f.mouse_dx, 10.0);
        assert_eq!(f.mouse_dy, -5.0);
    }
}
