//! Subsistema de Input da Fase 07 (`EInputKey` / `EInputAction` UE2, mapeamento fisico
//! independente de idioma `KeyboardEvent.code`, Pointer Lock + `movementX/Y` cru, sensibilidade
//! e `bInvertMouse`, bindings WASD padrao em `User.ini`, aliases `Button`/`Axis`/`OnRelease`
//! injetados em `PlayerInput`/`PlayerController`, e captura de teclas do navegador + `Keyboard Lock API`).

use std::collections::BTreeMap;

use crate::vfs::Vfs;
use crate::vm::value::{ObjectId, UValue};
use crate::vm::VirtualMachine;

/// `EInputAction` de `Engine/Classes/Interactions.uc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EInputAction {
    None = 0,
    Press = 1,
    Hold = 2,
    Release = 3,
    Axis = 4,
}

/// Codigos canonicos `EInputKey` (`0..=254`) de `Engine/Classes/Interactions.uc`.
#[allow(non_upper_case_globals)]
pub mod ik {
    pub const IK_None: u8 = 0x00;
    pub const IK_LeftMouse: u8 = 0x01;
    pub const IK_RightMouse: u8 = 0x02;
    pub const IK_Cancel: u8 = 0x03;
    pub const IK_MiddleMouse: u8 = 0x04;
    pub const IK_Backspace: u8 = 0x08;
    pub const IK_Tab: u8 = 0x09;
    pub const IK_Enter: u8 = 0x0D;
    pub const IK_Shift: u8 = 0x10;
    pub const IK_Ctrl: u8 = 0x11;
    pub const IK_Alt: u8 = 0x12;
    pub const IK_Pause: u8 = 0x13;
    pub const IK_CapsLock: u8 = 0x14;
    pub const IK_Escape: u8 = 0x1B;
    pub const IK_Space: u8 = 0x20;
    pub const IK_PageUp: u8 = 0x21;
    pub const IK_PageDown: u8 = 0x22;
    pub const IK_End: u8 = 0x23;
    pub const IK_Home: u8 = 0x24;
    pub const IK_Left: u8 = 0x25;
    pub const IK_Up: u8 = 0x26;
    pub const IK_Right: u8 = 0x27;
    pub const IK_Down: u8 = 0x28;
    pub const IK_PrintScrn: u8 = 0x2C;
    pub const IK_Insert: u8 = 0x2D;
    pub const IK_Delete: u8 = 0x2E;
    pub const IK_0: u8 = 0x30;
    pub const IK_1: u8 = 0x31;
    pub const IK_2: u8 = 0x32;
    pub const IK_3: u8 = 0x33;
    pub const IK_4: u8 = 0x34;
    pub const IK_5: u8 = 0x35;
    pub const IK_6: u8 = 0x36;
    pub const IK_7: u8 = 0x37;
    pub const IK_8: u8 = 0x38;
    pub const IK_9: u8 = 0x39;
    pub const IK_A: u8 = 0x41;
    pub const IK_B: u8 = 0x42;
    pub const IK_C: u8 = 0x43;
    pub const IK_D: u8 = 0x44;
    pub const IK_E: u8 = 0x45;
    pub const IK_F: u8 = 0x46;
    pub const IK_G: u8 = 0x47;
    pub const IK_H: u8 = 0x48;
    pub const IK_I: u8 = 0x49;
    pub const IK_J: u8 = 0x4A;
    pub const IK_K: u8 = 0x4B;
    pub const IK_L: u8 = 0x4C;
    pub const IK_M: u8 = 0x4D;
    pub const IK_N: u8 = 0x4E;
    pub const IK_O: u8 = 0x4F;
    pub const IK_P: u8 = 0x50;
    pub const IK_Q: u8 = 0x51;
    pub const IK_R: u8 = 0x52;
    pub const IK_S: u8 = 0x53;
    pub const IK_T: u8 = 0x54;
    pub const IK_U: u8 = 0x55;
    pub const IK_V: u8 = 0x56;
    pub const IK_W: u8 = 0x57;
    pub const IK_X: u8 = 0x58;
    pub const IK_Y: u8 = 0x59;
    pub const IK_Z: u8 = 0x5A;
    pub const IK_NumPad0: u8 = 0x60;
    pub const IK_NumPad1: u8 = 0x61;
    pub const IK_NumPad2: u8 = 0x62;
    pub const IK_NumPad3: u8 = 0x63;
    pub const IK_NumPad4: u8 = 0x64;
    pub const IK_NumPad5: u8 = 0x65;
    pub const IK_NumPad6: u8 = 0x66;
    pub const IK_NumPad7: u8 = 0x67;
    pub const IK_NumPad8: u8 = 0x68;
    pub const IK_NumPad9: u8 = 0x69;
    pub const IK_GreyStar: u8 = 0x6A;
    pub const IK_GreyPlus: u8 = 0x6B;
    pub const IK_Separator: u8 = 0x6C;
    pub const IK_GreyMinus: u8 = 0x6D;
    pub const IK_NumPadPeriod: u8 = 0x6E;
    pub const IK_GreySlash: u8 = 0x6F;
    pub const IK_F1: u8 = 0x70;
    pub const IK_F2: u8 = 0x71;
    pub const IK_F3: u8 = 0x72;
    pub const IK_F4: u8 = 0x73;
    pub const IK_F5: u8 = 0x74;
    pub const IK_F6: u8 = 0x75;
    pub const IK_F7: u8 = 0x76;
    pub const IK_F8: u8 = 0x77;
    pub const IK_F9: u8 = 0x78;
    pub const IK_F10: u8 = 0x79;
    pub const IK_F11: u8 = 0x7A;
    pub const IK_F12: u8 = 0x7B;
    pub const IK_NumLock: u8 = 0x90;
    pub const IK_ScrollLock: u8 = 0x91;
    pub const IK_LShift: u8 = 0xA0;
    pub const IK_RShift: u8 = 0xA1;
    pub const IK_LControl: u8 = 0xA2;
    pub const IK_RControl: u8 = 0xA3;
    pub const IK_Semicolon: u8 = 0xBA;
    pub const IK_Equals: u8 = 0xBB;
    pub const IK_Comma: u8 = 0xBC;
    pub const IK_Minus: u8 = 0xBD;
    pub const IK_Period: u8 = 0xBE;
    pub const IK_Slash: u8 = 0xBF;
    pub const IK_Tilde: u8 = 0xC0;
    pub const IK_Mouse4: u8 = 0xC1;
    pub const IK_Mouse5: u8 = 0xC2;
    pub const IK_LeftBracket: u8 = 0xDB;
    pub const IK_Backslash: u8 = 0xDC;
    pub const IK_RightBracket: u8 = 0xDD;
    pub const IK_SingleQuote: u8 = 0xDE;
    pub const IK_MouseX: u8 = 0xE4;
    pub const IK_MouseY: u8 = 0xE5;
    pub const IK_MouseZ: u8 = 0xE6;
    pub const IK_MouseW: u8 = 0xE7;
    pub const IK_MouseWheelUp: u8 = 0xEC;
    pub const IK_MouseWheelDown: u8 = 0xED;
}

/// Traduz o nome curto da tecla em `[Engine.Input]` (sem prefixo `IK_`) a partir do codigo `EInputKey`.
#[allow(non_upper_case_globals)]
pub fn einput_key_name(code: u8) -> &'static str {
    use ik::*;
    match code {
        IK_LeftMouse => "LeftMouse",
        IK_RightMouse => "RightMouse",
        IK_Cancel => "Cancel",
        IK_MiddleMouse => "MiddleMouse",
        IK_Backspace => "Backspace",
        IK_Tab => "Tab",
        IK_Enter => "Enter",
        IK_Shift => "Shift",
        IK_Ctrl => "Ctrl",
        IK_Alt => "Alt",
        IK_Pause => "Pause",
        IK_CapsLock => "CapsLock",
        IK_Escape => "Escape",
        IK_Space => "Space",
        IK_PageUp => "PageUp",
        IK_PageDown => "PageDown",
        IK_End => "End",
        IK_Home => "Home",
        IK_Left => "Left",
        IK_Up => "Up",
        IK_Right => "Right",
        IK_Down => "Down",
        IK_PrintScrn => "PrintScrn",
        IK_Insert => "Insert",
        IK_Delete => "Delete",
        IK_0 => "0",
        IK_1 => "1",
        IK_2 => "2",
        IK_3 => "3",
        IK_4 => "4",
        IK_5 => "5",
        IK_6 => "6",
        IK_7 => "7",
        IK_8 => "8",
        IK_9 => "9",
        IK_A => "A",
        IK_B => "B",
        IK_C => "C",
        IK_D => "D",
        IK_E => "E",
        IK_F => "F",
        IK_G => "G",
        IK_H => "H",
        IK_I => "I",
        IK_J => "J",
        IK_K => "K",
        IK_L => "L",
        IK_M => "M",
        IK_N => "N",
        IK_O => "O",
        IK_P => "P",
        IK_Q => "Q",
        IK_R => "R",
        IK_S => "S",
        IK_T => "T",
        IK_U => "U",
        IK_V => "V",
        IK_W => "W",
        IK_X => "X",
        IK_Y => "Y",
        IK_Z => "Z",
        IK_NumPad0 => "NumPad0",
        IK_NumPad1 => "NumPad1",
        IK_NumPad2 => "NumPad2",
        IK_NumPad3 => "NumPad3",
        IK_NumPad4 => "NumPad4",
        IK_NumPad5 => "NumPad5",
        IK_NumPad6 => "NumPad6",
        IK_NumPad7 => "NumPad7",
        IK_NumPad8 => "NumPad8",
        IK_NumPad9 => "NumPad9",
        IK_GreyStar => "GreyStar",
        IK_GreyPlus => "GreyPlus",
        IK_Separator => "Separator",
        IK_GreyMinus => "GreyMinus",
        IK_NumPadPeriod => "NumPadPeriod",
        IK_GreySlash => "GreySlash",
        IK_F1 => "F1",
        IK_F2 => "F2",
        IK_F3 => "F3",
        IK_F4 => "F4",
        IK_F5 => "F5",
        IK_F6 => "F6",
        IK_F7 => "F7",
        IK_F8 => "F8",
        IK_F9 => "F9",
        IK_F10 => "F10",
        IK_F11 => "F11",
        IK_F12 => "F12",
        IK_NumLock => "NumLock",
        IK_ScrollLock => "ScrollLock",
        IK_LShift => "LShift",
        IK_RShift => "RShift",
        IK_LControl => "LControl",
        IK_RControl => "RControl",
        IK_Semicolon => "Semicolon",
        IK_Equals => "Equals",
        IK_Comma => "Comma",
        IK_Minus => "Minus",
        IK_Period => "Period",
        IK_Slash => "Slash",
        IK_Tilde => "Tilde",
        IK_Mouse4 => "Mouse4",
        IK_Mouse5 => "Mouse5",
        IK_LeftBracket => "LeftBracket",
        IK_Backslash => "Backslash",
        IK_RightBracket => "RightBracket",
        IK_SingleQuote => "SingleQuote",
        IK_MouseX => "MouseX",
        IK_MouseY => "MouseY",
        IK_MouseZ => "MouseZ",
        IK_MouseW => "MouseW",
        IK_MouseWheelUp => "MouseWheelUp",
        IK_MouseWheelDown => "MouseWheelDown",
        _ => "",
    }
}

/// Converte um nome de tecla de `[Engine.Input]` (ex.: `"W"`, `"Space"`, `"MouseWheelUp"`, `"IK_Escape"`)
/// para o seu codigo numerico `EInputKey` (`0` se desconhecido).
pub fn name_to_einput_key(raw: &str) -> u8 {
    let clean = raw
        .trim()
        .strip_prefix("IK_")
        .or_else(|| raw.trim().strip_prefix("ik_"))
        .unwrap_or(raw.trim());
    if clean.is_empty() {
        return ik::IK_None;
    }
    for code in 1u8..=254 {
        let kn = einput_key_name(code);
        if !kn.is_empty() && kn.eq_ignore_ascii_case(clean) {
            return code;
        }
    }
    ik::IK_None
}

/// Traduz `KeyboardEvent.code` (posicao fisica W3C, independente de layout QWERTY/AZERTY/QWERTZ/ABNT2)
/// para `EInputKey` do UE2.
///
/// Nota: em `[Engine.Input]` do Postal 2 os bindings padrao usam `Shift` (`0x10`), `Ctrl` (`0x11`) e
/// `Alt` (`0x12`), entao `ShiftLeft`/`ShiftRight` mapeiam para `IK_Shift` e `ControlLeft`/`ControlRight`
/// mapeiam para `IK_Ctrl`.
#[allow(non_upper_case_globals)]
pub fn dom_code_to_einput_key(code: &str) -> u8 {
    use ik::*;
    match code {
        "KeyA" => IK_A,
        "KeyB" => IK_B,
        "KeyC" => IK_C,
        "KeyD" => IK_D,
        "KeyE" => IK_E,
        "KeyF" => IK_F,
        "KeyG" => IK_G,
        "KeyH" => IK_H,
        "KeyI" => IK_I,
        "KeyJ" => IK_J,
        "KeyK" => IK_K,
        "KeyL" => IK_L,
        "KeyM" => IK_M,
        "KeyN" => IK_N,
        "KeyO" => IK_O,
        "KeyP" => IK_P,
        "KeyQ" => IK_Q,
        "KeyR" => IK_R,
        "KeyS" => IK_S,
        "KeyT" => IK_T,
        "KeyU" => IK_U,
        "KeyV" => IK_V,
        "KeyW" => IK_W,
        "KeyX" => IK_X,
        "KeyY" => IK_Y,
        "KeyZ" => IK_Z,
        "Digit0" => IK_0,
        "Digit1" => IK_1,
        "Digit2" => IK_2,
        "Digit3" => IK_3,
        "Digit4" => IK_4,
        "Digit5" => IK_5,
        "Digit6" => IK_6,
        "Digit7" => IK_7,
        "Digit8" => IK_8,
        "Digit9" => IK_9,
        "Space" => IK_Space,
        "Enter" | "NumpadEnter" => IK_Enter,
        "Escape" => IK_Escape,
        "Tab" => IK_Tab,
        "Backspace" => IK_Backspace,
        "ShiftLeft" | "ShiftRight" => IK_Shift,
        "ControlLeft" | "ControlRight" => IK_Ctrl,
        "AltLeft" | "AltRight" => IK_Alt,
        "Pause" => IK_Pause,
        "CapsLock" => IK_CapsLock,
        "PageUp" => IK_PageUp,
        "PageDown" => IK_PageDown,
        "End" => IK_End,
        "Home" => IK_Home,
        "ArrowLeft" => IK_Left,
        "ArrowUp" => IK_Up,
        "ArrowRight" => IK_Right,
        "ArrowDown" => IK_Down,
        "Insert" => IK_Insert,
        "Delete" => IK_Delete,
        "F1" => IK_F1,
        "F2" => IK_F2,
        "F3" => IK_F3,
        "F4" => IK_F4,
        "F5" => IK_F5,
        "F6" => IK_F6,
        "F7" => IK_F7,
        "F8" => IK_F8,
        "F9" => IK_F9,
        "F10" => IK_F10,
        "F11" => IK_F11,
        "F12" => IK_F12,
        "Numpad0" => IK_NumPad0,
        "Numpad1" => IK_NumPad1,
        "Numpad2" => IK_NumPad2,
        "Numpad3" => IK_NumPad3,
        "Numpad4" => IK_NumPad4,
        "Numpad5" => IK_NumPad5,
        "Numpad6" => IK_NumPad6,
        "Numpad7" => IK_NumPad7,
        "Numpad8" => IK_NumPad8,
        "Numpad9" => IK_NumPad9,
        "NumpadMultiply" => IK_GreyStar,
        "NumpadAdd" => IK_GreyPlus,
        "NumpadSubtract" => IK_GreyMinus,
        "NumpadDecimal" => IK_NumPadPeriod,
        "NumpadDivide" => IK_GreySlash,
        "NumLock" => IK_NumLock,
        "ScrollLock" => IK_ScrollLock,
        "Semicolon" => IK_Semicolon,
        "Equal" => IK_Equals,
        "Comma" => IK_Comma,
        "Minus" => IK_Minus,
        "Period" => IK_Period,
        "Slash" => IK_Slash,
        "Backquote" => IK_Tilde,
        "BracketLeft" => IK_LeftBracket,
        "Backslash" | "IntlBackslash" => IK_Backslash,
        "BracketRight" => IK_RightBracket,
        "Quote" => IK_SingleQuote,
        _ => IK_None,
    }
}

/// Traduz `MouseEvent.button` DOM (`0`=esquerdo, `1`=meio, `2`=direito, `3`/`4`=laterais) para `EInputKey`.
pub fn dom_mouse_button_to_einput_key(button: i16) -> u8 {
    match button {
        0 => ik::IK_LeftMouse,
        1 => ik::IK_MiddleMouse,
        2 => ik::IK_RightMouse,
        3 => ik::IK_Mouse4,
        4 => ik::IK_Mouse5,
        _ => ik::IK_None,
    }
}

/// Lista de codigos fisicos solicitados a `navigator.keyboard.lock(...)` em fullscreen
/// para impedir que `Escape`, `Tab`, `F1`..`F10` e atalhos roubem o foco durante o jogo.
pub const KEYBOARD_LOCK_CODES: &[&str] = &[
    "Escape",
    "Tab",
    "KeyW",
    "KeyA",
    "KeyS",
    "KeyD",
    "KeyE",
    "KeyR",
    "KeyQ",
    "KeyF",
    "KeyG",
    "KeyC",
    "Space",
    "ShiftLeft",
    "ControlLeft",
    "AltLeft",
    "Backquote",
    "F1",
    "F5",
    "F6",
    "F8",
    "F9",
];

/// Retorna `true` se `preventDefault()` deve ser chamado no evento de teclado para evitar
/// rolagem da pagina (`Space`, setas), foco de barra de abas (`Tab`), busca (`Slash`), etc.
/// Preserva `F12` e `Ctrl+Shift+I` sem bloqueio quando fora de Pointer Lock para nao atrapalhar DevTools.
pub fn should_prevent_browser_default(
    code: &str,
    ctrl: bool,
    alt: bool,
    meta: bool,
    pointer_locked: bool,
) -> bool {
    if !pointer_locked {
        // Sem Pointer Lock, so bloqueia teclas de navegacao da pagina como Space/Setas/Tab.
        return matches!(
            code,
            "Space" | "Tab" | "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight"
        ) && !ctrl
            && !alt
            && !meta;
    }
    // Com Pointer Lock ativo, captura todas as teclas mapeadas pelo jogo (exceto F12 p/ DevTools).
    if code == "F12" {
        return false;
    }
    dom_code_to_einput_key(code) != ik::IK_None
}

/// Aliases padrao de `[Engine.Input]` do UE2 / Postal 2 (`Aliases[0..N]`).
pub fn default_ue2_aliases() -> BTreeMap<String, String> {
    let pairs = [
        ("Fire", "Button bFire | Fire"),
        ("AltFire", "Button bAltFire | AltFire"),
        ("MoveForward", "Axis aBaseY Speed=+300.0"),
        ("MoveBackward", "Axis aBaseY Speed=-300.0"),
        ("StrafeLeft", "Axis aStrafe Speed=-300.0"),
        ("StrafeRight", "Axis aStrafe Speed=+300.0"),
        ("TurnLeft", "Axis aBaseX Speed=-200.0"),
        ("TurnRight", "Axis aBaseX Speed=+200.0"),
        ("LookUp", "Axis aLookUp Speed=+100.0"),
        ("LookDown", "Axis aLookUp Speed=-100.0"),
        ("Jump", "Jump | Axis aUp Speed=+300.0"),
        ("Duck", "Button bDuck | Axis aUp Speed=-300.0"),
        ("Walking", "Button bRun"),
        ("Strafe", "Button bStrafe"),
        ("Look", "Button bLook"),
        ("FreeLook", "Button bFreeLook"),
        ("CenterView", "Button bSnapLevel"),
        ("Use", "Use"),
        ("InventoryActivate", "Use"),
        ("Reload", "Reload"),
    ];
    let mut map = BTreeMap::new();
    for (k, v) in pairs {
        map.insert(k.to_ascii_lowercase(), v.to_string());
    }
    map
}

/// Eventos discretos de alto nivel produzidos pelo `UeInputSubsystem` ao longo de um tick,
/// consumidos tanto pela VM UnrealScript quanto pelo controlador first-person nativo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HighLevelInputAction {
    Jump,
    Fire,
    AltFire,
    Use,
    Reload,
    NextWeapon,
    PrevWeapon,
    SwitchWeapon(u8),
    ToggleMenu,
    ToggleConsole,
    QuickSave,
    QuickLoad,
}

/// Snapshot consolidado de input para um passo fixo de simulacao (`tick_dt`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SampledInputTick {
    /// Eixo frente/tras normalizado (`-1.0 ..= 1.0`, positivo = `W` / frente).
    pub move_forward: f32,
    /// Eixo direita/esquerda normalizado (`-1.0 ..= 1.0`, positivo = `D` / direita).
    pub move_right: f32,
    /// `Shift` (`Walking` / `Button bRun`): `true` quando segurado.
    pub walk_modifier: bool,
    /// `Ctrl` / `C` (`Duck` / `Button bDuck`): `true` quando segurado.
    pub crouch_held: bool,
    pub fire_held: bool,
    pub alt_fire_held: bool,
    /// Delta bruto de mouse acumulado desde o ultimo tick (`movementX`, `movementY`).
    pub mouse_dx: f32,
    pub mouse_dy: f32,
    /// Sensibilidade UE2 (`Engine.PlayerInput.MouseSensitivity`, padrao `3.0`).
    pub mouse_sensitivity: f32,
    /// Inversao vertical (`Engine.PlayerInput.bInvertMouse`, padrao `false`).
    pub invert_mouse: bool,
    /// Acoes discretas disparadas neste tick (`Jump`, `Fire`, `Reload`, `PrevWeapon`, `ShowMenu`, etc.).
    pub actions: Vec<HighLevelInputAction>,
}

/// Subsistema completo de entrada UE2 (`UInput` + ponte p/ `PlayerInput` / `PlayerController`).
pub struct UeInputSubsystem {
    /// Estado de cada `EInputKey` (`0..=255`).
    key_down: [bool; 256],
    /// Bindings carregados de `[Engine.Input]` (`EInputKey -> comando`).
    bindings: [String; 256],
    /// Tabela de aliases (`MoveForward -> Axis aBaseY Speed=+300.0`, etc.).
    aliases: BTreeMap<String, String>,
    /// Botoes `Button <prop>` ativos (`bRun`, `bDuck`, `bFire`, `bAltFire`, `bStrafe`, `bLook`...).
    buttons: BTreeMap<String, u8>,
    /// Eixos acumulados por teclas mantidas pressionadas (`aBaseY`, `aStrafe`, `aBaseX`, `aLookUp`, `aUp`).
    held_axes: BTreeMap<String, f32>,
    /// Deltas crus de mouse acumulados por `mousemove` (`movementX`, `movementY`).
    accum_mouse_dx: f32,
    accum_mouse_dy: f32,
    /// Comandos de console / exec enfileirados em bordas de subida/descida (`Press` / `OnRelease` / `Wheel`).
    queued_commands: Vec<String>,
    /// Acoes discretas de alto nivel para o loop jogavel.
    queued_actions: Vec<HighLevelInputAction>,
    pub pointer_locked: bool,
    pub keyboard_locked: bool,
    pub menu_open: bool,
    pub mouse_sensitivity: f32,
    pub invert_mouse: bool,
}

impl Default for UeInputSubsystem {
    fn default() -> Self {
        Self::new()
    }
}

impl UeInputSubsystem {
    pub fn new() -> Self {
        let mut sub = Self {
            key_down: [false; 256],
            bindings: std::array::from_fn(|_| String::new()),
            aliases: default_ue2_aliases(),
            buttons: BTreeMap::new(),
            held_axes: BTreeMap::new(),
            accum_mouse_dx: 0.0,
            accum_mouse_dy: 0.0,
            queued_commands: Vec::new(),
            queued_actions: Vec::new(),
            pointer_locked: false,
            keyboard_locked: false,
            menu_open: false,
            mouse_sensitivity: 3.0,
            invert_mouse: false,
        };
        sub.install_builtin_wasd_defaults();
        sub
    }

    /// Garante os bindings padrao WASD exigidos na Fase 07 mesmo antes de sincronizar com `User.ini`.
    pub fn install_builtin_wasd_defaults(&mut self) {
        use ik::*;
        let defaults: &[(u8, &str)] = &[
            (IK_W, "MoveForward"),
            (IK_S, "MoveBackward"),
            (IK_A, "StrafeLeft"),
            (IK_D, "StrafeRight"),
            (IK_Up, "MoveForward"),
            (IK_Down, "MoveBackward"),
            (IK_Left, "TurnLeft"),
            (IK_Right, "TurnRight"),
            (IK_Space, "Jump"),
            (IK_Shift, "Walking"),
            (IK_LShift, "Walking"),
            (IK_RShift, "Walking"),
            (IK_Ctrl, "Duck"),
            (IK_LControl, "Duck"),
            (IK_RControl, "Duck"),
            (IK_C, "Duck"),
            (IK_E, "Use"),
            (IK_R, "Reload"),
            (IK_LeftMouse, "Fire"),
            (IK_RightMouse, "AltFire"),
            (IK_MiddleMouse, "Reload"),
            (IK_MouseX, "Count bXAxis | Axis aMouseX Speed=2.0"),
            (IK_MouseY, "Count bYAxis | Axis aMouseY Speed=2.0"),
            (IK_MouseWheelUp, "NextWeapon"),
            (IK_MouseWheelDown, "PrevWeapon"),
            (IK_1, "SwitchWeapon 1"),
            (IK_2, "SwitchWeapon 2"),
            (IK_3, "SwitchWeapon 3"),
            (IK_Escape, "ShowMenu"),
            (IK_Tilde, "ConsoleToggle"),
            (IK_F6, "QuickSave"),
            (IK_F9, "QuickLoad"),
        ];
        for &(k, cmd) in defaults {
            self.bindings[k as usize] = cmd.to_string();
        }
    }

    /// Sincroniza `[Engine.Input]` e `[Engine.PlayerInput]` a partir do `IniConfigStore` da `VirtualMachine`.
    pub fn sync_from_vm(&mut self, vm: &VirtualMachine) {
        if let Some(doc) = vm.ini.doc("User") {
            if let Some(sec) = doc.section("Engine.Input") {
                for (_, (orig_key, vals)) in &sec.entries {
                    if orig_key.to_ascii_lowercase().starts_with("aliases") {
                        for (_, v) in vals {
                            if let Some((cmd, alias)) = parse_ini_alias_struct(v) {
                                self.aliases.insert(alias.to_ascii_lowercase(), cmd);
                            }
                        }
                        continue;
                    }
                    let code = name_to_einput_key(orig_key);
                    if code != ik::IK_None {
                        if let Some((_, last_v)) = vals.last() {
                            self.bindings[code as usize] = last_v.clone();
                        }
                    }
                }
            }
        }

        if let Some(sens_str) = vm
            .ini
            .get_value("User", "Engine.PlayerInput", "MouseSensitivity")
        {
            if let Ok(s) = sens_str.trim().parse::<f32>() {
                if s.is_finite() && s > 0.0 {
                    self.mouse_sensitivity = s.clamp(0.1, 30.0);
                }
            }
        } else if let Some(UValue::Float(s)) = vm.get_class_default("PlayerInput", "MouseSensitivity") {
            if s.is_finite() && s > 0.0 {
                self.mouse_sensitivity = s.clamp(0.1, 30.0);
            }
        }

        if let Some(inv_str) = vm
            .ini
            .get_value("User", "Engine.PlayerInput", "bInvertMouse")
        {
            self.invert_mouse = inv_str.trim().eq_ignore_ascii_case("true") || inv_str.trim() == "1";
        } else if let Some(UValue::Bool(b)) = vm.get_class_default("PlayerInput", "bInvertMouse") {
            self.invert_mouse = b;
        }
    }

    /// Atualiza sensibilidade e `bInvertMouse` e grava de volta na `VirtualMachine` / `User.ini`.
    pub fn set_mouse_options(
        &mut self,
        vm: &mut VirtualMachine,
        vfs: &mut Vfs,
        sensitivity: f32,
        invert_mouse: bool,
    ) {
        let clamped = if sensitivity.is_finite() && sensitivity > 0.0 {
            sensitivity.clamp(0.1, 30.0)
        } else {
            3.0
        };
        self.mouse_sensitivity = clamped;
        self.invert_mouse = invert_mouse;

        vm.set_class_default_and_live("PlayerInput", "MouseSensitivity", UValue::Float(clamped));
        vm.set_class_default_and_live("PlayerInput", "bInvertMouse", UValue::Bool(invert_mouse));
        vm.ini.set_and_flush(
            vfs,
            "User",
            "Engine.PlayerInput",
            "MouseSensitivity",
            &format!("{clamped:.6}"),
        );
        vm.ini.set_and_flush(
            vfs,
            "User",
            "Engine.PlayerInput",
            "bInvertMouse",
            if invert_mouse { "True" } else { "False" },
        );
    }

    pub fn is_key_down(&self, key: u8) -> bool {
        self.key_down[key as usize]
    }

    pub fn binding_for_key(&self, key: u8) -> &str {
        &self.bindings[key as usize]
    }

    pub fn set_binding(&mut self, key: u8, binding: &str) {
        if key != ik::IK_None {
            self.bindings[key as usize] = binding.to_string();
        }
    }

    /// Alimenta um evento fisico de teclado (`KeyboardEvent.code` -> `EInputKey`).
    /// Retorna o codigo `EInputKey` traduzido (`0` se nao mapeado).
    pub fn on_dom_key(&mut self, code: &str, pressed: bool, repeat: bool) -> u8 {
        let key = dom_code_to_einput_key(code);
        if key == ik::IK_None {
            return ik::IK_None;
        }
        if pressed && repeat {
            return key;
        }
        let action = if pressed {
            EInputAction::Press
        } else {
            EInputAction::Release
        };
        self.inject_key_event(key, action, 1.0);
        key
    }

    /// Alimenta um botao de mouse (`MouseEvent.button`).
    pub fn on_dom_mouse_button(&mut self, button: i16, pressed: bool) -> u8 {
        let key = dom_mouse_button_to_einput_key(button);
        if key == ik::IK_None {
            return ik::IK_None;
        }
        // Quando o menu `Esc` esta aberto ou sem Pointer Lock, cliques nao disparam a arma acidentalmente.
        if pressed && (!self.pointer_locked || self.menu_open) {
            return key;
        }
        let action = if pressed {
            EInputAction::Press
        } else {
            EInputAction::Release
        };
        self.inject_key_event(key, action, 1.0);
        key
    }

    /// Alimenta `WheelEvent.deltaY` (scroll para cima -> `IK_MouseWheelUp`, baixo -> `IK_MouseWheelDown`).
    pub fn on_dom_wheel(&mut self, delta_y: f64) -> u8 {
        if !delta_y.is_finite() || delta_y.abs() < 1e-4 {
            return ik::IK_None;
        }
        if self.menu_open {
            return ik::IK_None;
        }
        let key = if delta_y < 0.0 {
            ik::IK_MouseWheelUp
        } else {
            ik::IK_MouseWheelDown
        };
        self.inject_key_event(key, EInputAction::Press, 1.0);
        self.inject_key_event(key, EInputAction::Release, 0.0);
        key
    }

    /// Alimenta `MouseEvent.movementX` / `movementY` crus sob Pointer Lock.
    pub fn on_raw_mouse_move(&mut self, movement_x: f64, movement_y: f64) {
        if !self.pointer_locked || self.menu_open {
            return;
        }
        if !movement_x.is_finite() || !movement_y.is_finite() {
            return;
        }
        // Filtra saltos espurios (> 800 px num unico evento) conhecidos em alguns browsers ao adquirir lock.
        let dx = (movement_x as f32).clamp(-800.0, 800.0);
        let dy = (movement_y as f32).clamp(-800.0, 800.0);
        self.accum_mouse_dx += dx;
        self.accum_mouse_dy += dy;
    }

    /// Solta todas as teclas, botoes e deltas acumulados (chamado em `blur`, `visibilitychange` ou perda de Pointer Lock).
    pub fn release_all(&mut self) {
        for k in 0usize..256 {
            self.key_down[k] = false;
        }
        self.buttons.clear();
        self.held_axes.clear();
        self.accum_mouse_dx = 0.0;
        self.accum_mouse_dy = 0.0;
    }

    /// Injeta diretamente um `EInputKey` + `EInputAction` (usado pelos eventos DOM e por testes unitarios).
    pub fn inject_key_event(&mut self, key: u8, action: EInputAction, delta: f32) {
        if key == ik::IK_None {
            return;
        }
        match action {
            EInputAction::Press => {
                if self.key_down[key as usize] {
                    return;
                }
                self.key_down[key as usize] = true;
                let cmd = self.bindings[key as usize].clone();
                if !cmd.is_empty() {
                    self.execute_binding_line(&cmd, true, 0);
                }
            }
            EInputAction::Release => {
                if !self.key_down[key as usize] {
                    return;
                }
                self.key_down[key as usize] = false;
                let cmd = self.bindings[key as usize].clone();
                if !cmd.is_empty() {
                    self.execute_binding_line(&cmd, false, 0);
                }
            }
            EInputAction::Axis => {
                if key == ik::IK_MouseX {
                    self.accum_mouse_dx += delta;
                } else if key == ik::IK_MouseY {
                    self.accum_mouse_dy += delta;
                }
            }
            EInputAction::Hold | EInputAction::None => {}
        }
    }

    fn execute_binding_line(&mut self, line: &str, pressed: bool, depth: usize) {
        if depth > 8 {
            return;
        }
        for raw_part in line.split('|') {
            let part = raw_part.trim();
            if part.is_empty() {
                continue;
            }
            // Tratamento de `OnRelease <cmd>` do UE2.
            if let Some(rel_cmd) = strip_prefix_ci(part, "OnRelease ") {
                if !pressed {
                    self.execute_binding_line(rel_cmd.trim(), true, depth + 1);
                }
                continue;
            }

            // Expande alias apenas na primeira passagem (`depth == 0`): no UE2, aliases como
            // `Jump` -> `"Jump | Axis aUp Speed=+300.0"` ou `Fire` -> `"Button bFire | Fire"`
            // contem o proprio nome do comando como um de seus sub-tokens!
            if depth == 0 {
                let lower = part.to_ascii_lowercase();
                if let Some(expanded) = self.aliases.get(&lower).cloned() {
                    if !expanded.eq_ignore_ascii_case(part) {
                        self.execute_binding_line(&expanded, pressed, depth + 1);
                        continue;
                    }
                }
            }

            // `Button <bVar>`
            if let Some(btn_var) = strip_prefix_ci(part, "Button ") {
                let vname = btn_var.trim().to_ascii_lowercase();
                if !vname.is_empty() {
                    self.buttons.insert(vname, if pressed { 1 } else { 0 });
                }
                continue;
            }

            // `Axis <aVar> Speed=<val>` (acumulado por `recompute_held_axes` enquanto a tecla estiver segura).
            if strip_prefix_ci(part, "Axis ").is_some() || strip_prefix_ci(part, "Count ").is_some() {
                continue;
            }

            // Demais tokens sao `exec function` / comandos discretos disparados apenas na borda de subida (`Press`).
            if pressed {
                self.record_discrete_command(part);
            }
        }
    }

    fn record_discrete_command(&mut self, cmd_line: &str) {
        let trimmed = cmd_line.trim();
        if trimmed.is_empty() {
            return;
        }
        let (head, tail) = match trimmed.find(char::is_whitespace) {
            Some(i) => (&trimmed[..i], trimmed[i..].trim()),
            None => (trimmed, ""),
        };

        if head.eq_ignore_ascii_case("ShowMenu") {
            self.menu_open = !self.menu_open;
            self.queued_actions.push(HighLevelInputAction::ToggleMenu);
        } else if head.eq_ignore_ascii_case("ConsoleToggle") {
            self.queued_actions.push(HighLevelInputAction::ToggleConsole);
        } else if !self.menu_open {
            if head.eq_ignore_ascii_case("Jump") {
                self.queued_actions.push(HighLevelInputAction::Jump);
            } else if head.eq_ignore_ascii_case("Fire") {
                self.queued_actions.push(HighLevelInputAction::Fire);
            } else if head.eq_ignore_ascii_case("AltFire") {
                self.queued_actions.push(HighLevelInputAction::AltFire);
            } else if head.eq_ignore_ascii_case("Use")
                || head.eq_ignore_ascii_case("InventoryActivate")
            {
                self.queued_actions.push(HighLevelInputAction::Use);
            } else if head.eq_ignore_ascii_case("Reload")
                || head.eq_ignore_ascii_case("ForceReload")
            {
                self.queued_actions.push(HighLevelInputAction::Reload);
            } else if head.eq_ignore_ascii_case("NextWeapon") {
                self.queued_actions.push(HighLevelInputAction::NextWeapon);
            } else if head.eq_ignore_ascii_case("PrevWeapon") {
                self.queued_actions.push(HighLevelInputAction::PrevWeapon);
            } else if head.eq_ignore_ascii_case("SwitchWeapon") {
                if let Ok(slot) = tail.parse::<u8>() {
                    self.queued_actions
                        .push(HighLevelInputAction::SwitchWeapon(slot));
                }
            } else if head.eq_ignore_ascii_case("QuickSave") {
                self.queued_actions.push(HighLevelInputAction::QuickSave);
            } else if head.eq_ignore_ascii_case("QuickLoad") {
                self.queued_actions.push(HighLevelInputAction::QuickLoad);
            }
        }

        self.queued_commands.push(trimmed.to_string());
    }

    fn recompute_held_axes(&mut self) {
        self.held_axes.clear();
        if self.menu_open {
            return;
        }
        for key in 1usize..256 {
            if !self.key_down[key] {
                continue;
            }
            let bind = self.bindings[key].clone();
            if bind.is_empty() {
                continue;
            }
            self.accumulate_axis_terms(&bind, 0);
        }
    }

    fn accumulate_axis_terms(&mut self, line: &str, depth: usize) {
        if depth > 8 {
            return;
        }
        for raw_part in line.split('|') {
            let part = raw_part.trim();
            if part.is_empty() || strip_prefix_ci(part, "OnRelease ").is_some() {
                continue;
            }
            if depth == 0 {
                let lower = part.to_ascii_lowercase();
                if let Some(expanded) = self.aliases.get(&lower).cloned() {
                    if !expanded.eq_ignore_ascii_case(part) {
                        self.accumulate_axis_terms(&expanded, depth + 1);
                        continue;
                    }
                }
            }
            if let Some(rest) = strip_prefix_ci(part, "Axis ") {
                let mut words = rest.split_whitespace();
                let Some(axis_name) = words.next() else {
                    continue;
                };
                let mut speed = 1.0f32;
                for tok in words {
                    if let Some(sval) = strip_prefix_ci(tok, "Speed=") {
                        if let Ok(parsed) = sval.trim_start_matches('+').parse::<f32>() {
                            speed = parsed;
                        }
                    }
                }
                let entry = self
                    .held_axes
                    .entry(axis_name.to_ascii_lowercase())
                    .or_insert(0.0);
                *entry += speed;
            }
        }
    }

    /// Consome os deltas acumulados desde o ultimo passo, injeta todos os eixos/botoes/`exec`
    /// no `PlayerController` + `PlayerInput` da `VirtualMachine` (quando presente) e devolve o
    /// `SampledInputTick` pronto para o loop fixo de simulacao.
    pub fn sample_and_inject_vm(
        &mut self,
        vm_opt: Option<(&mut VirtualMachine, &mut Vfs)>,
    ) -> SampledInputTick {
        self.recompute_held_axes();

        let dx = std::mem::take(&mut self.accum_mouse_dx);
        let dy = std::mem::take(&mut self.accum_mouse_dy);
        let commands = std::mem::take(&mut self.queued_commands);
        let actions = std::mem::take(&mut self.queued_actions);

        let a_base_y = self.held_axes.get("abasey").copied().unwrap_or(0.0);
        // Em `PlayerInput.uc` / `User.ini` do UE2: `StrafeLeft` tem `Speed=-300` e `StrafeRight` `Speed=+300`.
        let a_strafe = self.held_axes.get("astrafe").copied().unwrap_or(0.0);
        let a_base_x = self.held_axes.get("abasex").copied().unwrap_or(0.0);
        let a_look_up = self.held_axes.get("alookup").copied().unwrap_or(0.0);
        let a_up = self.held_axes.get("aup").copied().unwrap_or(0.0);

        let b_run = if self.menu_open {
            0
        } else {
            self.buttons.get("brun").copied().unwrap_or(0)
        };
        let b_duck = if self.menu_open {
            0
        } else {
            self.buttons.get("bduck").copied().unwrap_or(0)
        };
        let b_fire = if self.menu_open {
            0
        } else {
            self.buttons.get("bfire").copied().unwrap_or(0)
        };
        let b_alt_fire = if self.menu_open {
            0
        } else {
            self.buttons.get("baltfire").copied().unwrap_or(0)
        };
        let b_strafe = self.buttons.get("bstrafe").copied().unwrap_or(0);
        let b_look = self.buttons.get("blook").copied().unwrap_or(0);

        if let Some((vm, vfs)) = vm_opt {
            self.inject_into_vm(
                vm, vfs, a_base_y, a_strafe, a_base_x, a_look_up, a_up, dx, dy, b_run, b_duck,
                b_fire, b_alt_fire, b_strafe, b_look, &commands,
            );
        }

        SampledInputTick {
            move_forward: (a_base_y / 300.0).clamp(-1.0, 1.0),
            move_right: (a_strafe / 300.0).clamp(-1.0, 1.0),
            walk_modifier: b_run != 0,
            crouch_held: b_duck != 0,
            fire_held: b_fire != 0,
            alt_fire_held: b_alt_fire != 0,
            mouse_dx: dx,
            mouse_dy: dy,
            mouse_sensitivity: self.mouse_sensitivity,
            invert_mouse: self.invert_mouse,
            actions,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn inject_into_vm(
        &self,
        vm: &mut VirtualMachine,
        vfs: &mut Vfs,
        a_base_y: f32,
        a_strafe: f32,
        a_base_x: f32,
        a_look_up: f32,
        a_up: f32,
        dx: f32,
        dy: f32,
        b_run: u8,
        b_duck: u8,
        b_fire: u8,
        b_alt_fire: u8,
        b_strafe: u8,
        b_look: u8,
        commands: &[String],
    ) {
        let pc = vm.local_player_controller;
        if pc.is_none() {
            return;
        }

        // Garante que `PlayerController.PlayerInput` (`within PlayerController`) exista.
        let mut pinput = vm
            .get_object_property(pc, "PlayerInput")
            .as_ref()
            .map(UValue::as_object)
            .unwrap_or(ObjectId::NONE);
        if pinput.is_none() && vm.classes.contains_key("playerinput") {
            let _ = vm.invoke_optional_event(vfs, pc, "InitInputSystem", &[]);
            pinput = vm
                .get_object_property(pc, "PlayerInput")
                .as_ref()
                .map(UValue::as_object)
                .unwrap_or(ObjectId::NONE);
        }

        if pinput.is_some() {
            vm.set_object_property(
                pinput,
                "MouseSensitivity",
                UValue::Float(self.mouse_sensitivity),
            );
            vm.set_object_property(
                pinput,
                "bInvertMouse",
                UValue::Bool(self.invert_mouse),
            );
        }

        // Em UE2 `PlayerController`:
        // - `ViewRotation.Yaw += 32.0 * DeltaTime * aTurn` (e em `Rotator`, `yaw` positivo vira p/ ESQUERDA,
        //   logo `dx > 0` para a direita produz `aMouseX` negativo);
        // - `ViewRotation.Pitch += 32.0 * DeltaTime * aLookUp` (com `bAlwaysMouseLook=true`,
        //   `dy < 0` para cima produz `aMouseY` positivo).
        vm.set_object_property(pc, "bAlwaysMouseLook", UValue::Bool(true));
        vm.set_object_property(pc, "aBaseY", UValue::Float(a_base_y));
        vm.set_object_property(pc, "aStrafe", UValue::Float(a_strafe));
        vm.set_object_property(pc, "aBaseX", UValue::Float(a_base_x));
        vm.set_object_property(pc, "aLookUp", UValue::Float(a_look_up));
        vm.set_object_property(pc, "aUp", UValue::Float(a_up));
        vm.set_object_property(pc, "aForward", UValue::Float(0.0));
        vm.set_object_property(pc, "aTurn", UValue::Float(0.0));
        vm.set_object_property(pc, "aMouseX", UValue::Float(-dx * 2.0));
        vm.set_object_property(pc, "aMouseY", UValue::Float(-dy * 2.0));
        vm.set_object_property(pc, "bXAxis", UValue::Byte(u8::from(dx != 0.0)));
        vm.set_object_property(pc, "bYAxis", UValue::Byte(u8::from(dy != 0.0)));
        vm.set_object_property(pc, "bRun", UValue::Byte(b_run));
        vm.set_object_property(pc, "bDuck", UValue::Byte(b_duck));
        vm.set_object_property(pc, "bFire", UValue::Byte(b_fire));
        vm.set_object_property(pc, "bAltFire", UValue::Byte(b_alt_fire));
        vm.set_object_property(pc, "bStrafe", UValue::Byte(b_strafe));
        vm.set_object_property(pc, "bLook", UValue::Byte(b_look));

        for cmd in commands {
            // Se `Reload` nao existir na arma base (ex.: arma engine sem xPatch), faz fallback p/ `ForceReload`.
            if cmd.eq_ignore_ascii_case("Reload") {
                let out = vm.console_command(vfs, "Reload");
                if out.is_empty() {
                    let _ = vm.console_command(vfs, "ForceReload");
                }
            } else {
                let _ = vm.console_command(vfs, cmd);
            }
        }
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn parse_ini_alias_struct(raw: &str) -> Option<(String, String)> {
    // Ex.: `(Command="Button bFire | Fire",Alias="Fire")`
    let inner = raw.trim().strip_prefix('(')?.strip_suffix(')')?;
    let mut cmd = None;
    let mut alias = None;
    for part in inner.split(',') {
        let (k, v) = part.split_once('=')?;
        let val = v.trim().trim_matches('"').to_string();
        if k.trim().eq_ignore_ascii_case("Command") {
            cmd = Some(val);
        } else if k.trim().eq_ignore_ascii_case("Alias") {
            alias = Some(val);
        }
    }
    match (cmd, alias) {
        (Some(c), Some(a)) if !a.is_empty() && !a.eq_ignore_ascii_case("none") => Some((c, a)),
        _ => None,
    }
}

// ============================================================================
// Integracao Web (`wasm32`): Keyboard Lock API (`navigator.keyboard.lock/unlock`)
// ============================================================================

#[cfg(target_arch = "wasm32")]
pub fn try_acquire_keyboard_lock(window: &web_sys::Window) -> bool {
    use wasm_bindgen::{JsCast, JsValue};
    let nav: JsValue = window.navigator().into();
    let Ok(kb) = js_sys::Reflect::get(&nav, &JsValue::from_str("keyboard")) else {
        return false;
    };
    if kb.is_undefined() || kb.is_null() {
        return false;
    }
    let Ok(lock_val) = js_sys::Reflect::get(&kb, &JsValue::from_str("lock")) else {
        return false;
    };
    let Ok(lock_fn) = lock_val.dyn_into::<js_sys::Function>() else {
        return false;
    };
    let codes = js_sys::Array::new();
    for &c in KEYBOARD_LOCK_CODES {
        codes.push(&JsValue::from_str(c));
    }
    if let Ok(promise_val) = lock_fn.call1(&kb, &codes) {
        if let Ok(promise) = promise_val.dyn_into::<js_sys::Promise>() {
            // Silencia possiveis rejections quando fora de top-level fullscreen (ex.: iframe).
            let noop = wasm_bindgen::closure::Closure::<dyn FnMut(JsValue)>::new(|_: JsValue| {});
            let _ = promise.catch(&noop);
            noop.forget();
        }
        return true;
    }
    false
}

#[cfg(target_arch = "wasm32")]
pub fn release_keyboard_lock(window: &web_sys::Window) {
    use wasm_bindgen::{JsCast, JsValue};
    let nav: JsValue = window.navigator().into();
    let Ok(kb) = js_sys::Reflect::get(&nav, &JsValue::from_str("keyboard")) else {
        return;
    };
    if kb.is_undefined() || kb.is_null() {
        return;
    }
    let Ok(unlock_val) = js_sys::Reflect::get(&kb, &JsValue::from_str("unlock")) else {
        return;
    };
    if let Ok(unlock_fn) = unlock_val.dyn_into::<js_sys::Function>() {
        let _ = unlock_fn.call0(&kb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_dom_code_is_layout_independent_and_roundtrips_einput_key() {
        // Mesmo em AZERTY frances (onde a tecla fisica `KeyW` imprime `'z'` e `KeyA` imprime `'q'`),
        // `KeyboardEvent.code` permanece `"KeyW"` e `"KeyA"`.
        assert_eq!(dom_code_to_einput_key("KeyW"), ik::IK_W);
        assert_eq!(dom_code_to_einput_key("KeyA"), ik::IK_A);
        assert_eq!(dom_code_to_einput_key("KeyS"), ik::IK_S);
        assert_eq!(dom_code_to_einput_key("KeyD"), ik::IK_D);
        assert_eq!(dom_code_to_einput_key("Space"), ik::IK_Space);
        assert_eq!(dom_code_to_einput_key("ShiftLeft"), ik::IK_Shift);
        assert_eq!(dom_code_to_einput_key("ControlLeft"), ik::IK_Ctrl);
        assert_eq!(dom_code_to_einput_key("KeyE"), ik::IK_E);
        assert_eq!(dom_code_to_einput_key("KeyR"), ik::IK_R);
        assert_eq!(dom_code_to_einput_key("Escape"), ik::IK_Escape);

        assert_eq!(name_to_einput_key("MouseWheelUp"), ik::IK_MouseWheelUp);
        assert_eq!(name_to_einput_key("IK_MouseWheelDown"), ik::IK_MouseWheelDown);
        assert_eq!(einput_key_name(ik::IK_LeftMouse), "LeftMouse");
        assert_eq!(dom_mouse_button_to_einput_key(0), ik::IK_LeftMouse);
        assert_eq!(dom_mouse_button_to_einput_key(2), ik::IK_RightMouse);
    }

    #[test]
    fn default_wasd_bindings_produce_expected_axes_buttons_and_actions() {
        let mut inp = UeInputSubsystem::new();
        inp.pointer_locked = true;

        inp.on_dom_key("KeyW", true, false);
        inp.on_dom_key("KeyD", true, false);
        inp.on_dom_key("ShiftLeft", true, false);
        inp.on_dom_key("ControlLeft", true, false);
        inp.on_dom_key("Space", true, false);
        inp.on_dom_key("KeyE", true, false);
        inp.on_dom_key("KeyR", true, false);
        inp.on_dom_mouse_button(0, true);
        inp.on_dom_wheel(-120.0);
        inp.on_raw_mouse_move(18.0, -9.0);

        let snap = inp.sample_and_inject_vm(None);
        assert!((snap.move_forward - 1.0).abs() < 1e-5);
        assert!((snap.move_right - 1.0).abs() < 1e-5);
        assert!(snap.walk_modifier);
        assert!(snap.crouch_held);
        assert!(snap.fire_held);
        assert_eq!(snap.mouse_dx, 18.0);
        assert_eq!(snap.mouse_dy, -9.0);
        assert!(snap.actions.contains(&HighLevelInputAction::Jump));
        assert!(snap.actions.contains(&HighLevelInputAction::Use));
        assert!(snap.actions.contains(&HighLevelInputAction::Reload));
        assert!(snap.actions.contains(&HighLevelInputAction::Fire));
        assert!(snap.actions.contains(&HighLevelInputAction::NextWeapon));

        // Escape alterna `menu_open` e bloqueia disparo acidental enquanto o menu estiver aberto.
        inp.on_dom_key("Escape", true, false);
        let snap2 = inp.sample_and_inject_vm(None);
        assert!(inp.menu_open);
        assert!(snap2.actions.contains(&HighLevelInputAction::ToggleMenu));
        assert_eq!(snap2.move_forward, 0.0);
    }

    #[test]
    fn injects_axes_and_mouse_sensitivity_into_vm_player_input() {
        let mut vfs = Vfs::new();
        let mut vm = VirtualMachine::new();
        vm.compile_and_register_uc(
            "Core",
            "class Object native; var name Name; var Object Outer;",
        )
        .unwrap();
        vm.compile_and_register_uc(
            "Engine",
            "class Actor extends Object native; var vector Location; var rotator Rotation;",
        )
        .unwrap();
        vm.compile_and_register_uc(
            "Engine",
            r#"
            class PlayerController extends Actor config(User);
            var PlayerInput PlayerInput;
            var class<PlayerInput> InputClass;
            var float DesiredFOV, aBaseX, aBaseY, aStrafe, aTurn, aForward, aLookUp, aUp, aMouseX, aMouseY;
            var byte bRun, bDuck, bFire, bAltFire, bStrafe, bLook, bXAxis, bYAxis;
            var bool bAlwaysMouseLook;
            event InitInputSystem() { PlayerInput = new(self) class'PlayerInput'; }
            event PlayerTick(float dt) {
                if (PlayerInput != None) PlayerInput.PlayerInput(dt);
                Rotation.Yaw += int(32.0 * dt * aTurn);
                Rotation.Pitch += int(32.0 * dt * aLookUp);
            }
            defaultproperties { DesiredFOV=90.0 }
            "#,
        )
        .unwrap();
        vm.compile_and_register_uc(
            "Engine",
            r#"
            class PlayerInput extends Object within PlayerController config(User);
            var globalconfig float MouseSensitivity;
            var globalconfig bool bInvertMouse;
            event PlayerInput(float dt) {
                local float scale;
                scale = MouseSensitivity * (DesiredFOV * 0.0111111);
                aTurn += aMouseX * scale;
                if (bInvertMouse) aLookUp -= aMouseY * scale;
                else aLookUp += aMouseY * scale;
                aForward += aBaseY;
                aBaseY = 0;
            }
            defaultproperties { MouseSensitivity=3.0 }
            "#,
        )
        .unwrap();
        vm.post_initialize(&mut vfs).unwrap();
        let pc = vm
            .spawn_actor(&mut vfs, "PlayerController", ObjectId::NONE, None, (0.0, 0.0, 64.0), (0, 0, 0))
            .unwrap();
        vm.local_player_controller = pc;

        let mut input = UeInputSubsystem::new();
        input.sync_from_vm(&vm);
        input.pointer_locked = true;
        input.set_mouse_options(&mut vm, &mut vfs, 4.5, true);

        input.on_dom_key("KeyW", true, false);
        input.on_raw_mouse_move(20.0, 10.0);
        let _ = input.sample_and_inject_vm(Some((&mut vm, &mut vfs)));
        vm.tick(&mut vfs, 1.0 / 60.0).unwrap();

        let rot = vm.get_object_property(pc, "Rotation").unwrap().as_rotator();
        let fwd = vm.get_object_property(pc, "aForward").unwrap().as_float();
        assert_eq!(fwd, 300.0);
        // `dx = +20` -> `aMouseX = -40` -> `Yaw` negativo (virou para a direita).
        assert!(rot.1 < 0, "mover mouse p/ direita deve reduzir Yaw: {rot:?}");
        // Com `bInvertMouse = true` e `dy = +10` (`aMouseY = -20`), `aLookUp -= aMouseY` fica positivo!
        assert!(rot.0 > 0, "com invert_mouse=true mover mouse p/ baixo olha p/ cima: {rot:?}");
    }
}
