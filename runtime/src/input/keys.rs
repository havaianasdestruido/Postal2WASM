//! Teclas fisicas do navegador (`KeyboardEvent.code`) para `EInputKey` do UE2.
//!
//! A Fase 07 exige um layout **independente de idioma**: o navegador entrega
//! `KeyboardEvent.code` (posicao fisica da tecla no padrao USB HID), entao
//! `W/A/S/D` funcionam em AZERTY, QWERTZ e ABNT2 sem nenhum mapa por idioma.
//! A traducao para `EInputKey` usa os mesmos valores numericos do enum
//! `Engine.Interactions.EInputKey` do fork (0..255 na faixa Win32 VK), porque
//! e esse inteiro que o `PlayerInput`/binding `[Engine.Input]` do `User.ini`
//! compara (`W=MoveForward`, `LeftMouse=Fire`, ...).
//!
//! O caminho inverso existe para o console (`KEYNAME`, `BINDING2KEYSTR`) e
//! para o HUD de debug mostrar o nome UE2 da tecla.

/// Tecla no espaco UE2 (`EInputKey`). Guardado como `u8` porque o enum do
/// fork cabe em 8 bits para todas as teclas usaveis (Mouse4/5, Tilde etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputKey(pub u8);

// Os nomes seguem o enum `EInputKey` do UE2 (`LEFTMouse`), por isso o
// `allow` — renomear para `LEFTMOUSE` quebraria a correspondencia 1:1 com
// os `.uc` do fork e com os binds do `User.ini`.
#[allow(non_upper_case_globals)]
impl InputKey {
    pub const NONE: Self = Self(0);
    pub const LEFTMouse: Self = Self(1);
    pub const RIGHTMouse: Self = Self(2);
    pub const CANCEL: Self = Self(3);
    pub const MIDDLEMouse: Self = Self(4);
    pub const BACKSPACE: Self = Self(8);
    pub const TAB: Self = Self(9);
    pub const ENTER: Self = Self(13);
    pub const SHIFT: Self = Self(16);
    pub const CTRL: Self = Self(17);
    pub const ALT: Self = Self(18);
    pub const PAUSE: Self = Self(19);
    pub const CAPS_LOCK: Self = Self(20);
    pub const ESCAPE: Self = Self(27);
    pub const SPACE: Self = Self(32);
    pub const PAGE_UP: Self = Self(33);
    pub const PAGE_DOWN: Self = Self(34);
    pub const END: Self = Self(35);
    pub const HOME: Self = Self(36);
    pub const LEFT: Self = Self(37);
    pub const UP: Self = Self(38);
    pub const RIGHT: Self = Self(39);
    pub const DOWN: Self = Self(40);
    pub const INSERT: Self = Self(45);
    pub const DELETE: Self = Self(46);
    pub const LSHIFT: Self = Self(160);
    pub const RSHIFT: Self = Self(161);
    pub const LCONTROL: Self = Self(162);
    pub const RCONTROL: Self = Self(163);
    pub const TILDE: Self = Self(192);
    pub const MOUSE4: Self = Self(193);
    pub const MOUSE5: Self = Self(194);
    /// Roda do mouse (UE2 usa os codigos 236/237, fora da faixa Win32 VK).
    pub const MOUSE_WHEEL_UP: Self = Self(236);
    pub const MOUSE_WHEEL_DOWN: Self = Self(237);

    /// Primeira tecla de gamepad (`IK_Joy1`).
    pub const JOY1: Self = Self(200);
    pub const JOY_LAST: Self = Self(215);

    #[inline]
    pub fn value(self) -> u8 {
        self.0
    }

    #[inline]
    pub fn is_none(self) -> bool {
        self.0 == 0
    }

    /// Nome UE2 usado nas secoes `[Engine.Input]` de `User.ini` e no HUD.
    pub fn ue_name(self) -> &'static str {
        match self.0 {
            0 => "None",
            1 => "LeftMouse",
            2 => "RightMouse",
            3 => "Cancel",
            4 => "MiddleMouse",
            8 => "Backspace",
            9 => "Tab",
            13 => "Enter",
            16 => "Shift",
            17 => "Ctrl",
            18 => "Alt",
            19 => "Pause",
            20 => "CapsLock",
            27 => "Escape",
            32 => "Space",
            33 => "PageUp",
            34 => "PageDown",
            35 => "End",
            36 => "Home",
            37 => "Left",
            38 => "Up",
            39 => "Right",
            40 => "Down",
            45 => "Insert",
            46 => "Delete",
            48 => "0",
            49 => "1",
            50 => "2",
            51 => "3",
            52 => "4",
            53 => "5",
            54 => "6",
            55 => "7",
            56 => "8",
            57 => "9",
            65 => "A",
            66 => "B",
            67 => "C",
            68 => "D",
            69 => "E",
            70 => "F",
            71 => "G",
            72 => "H",
            73 => "I",
            74 => "J",
            75 => "K",
            76 => "L",
            77 => "M",
            78 => "N",
            79 => "O",
            80 => "P",
            81 => "Q",
            82 => "R",
            83 => "S",
            84 => "T",
            85 => "U",
            86 => "V",
            87 => "W",
            88 => "X",
            89 => "Y",
            90 => "Z",
            186 => "Semicolon",
            187 => "Equals",
            188 => "Comma",
            189 => "Minus",
            190 => "Period",
            191 => "Slash",
            192 => "Tilde",
            193 => "Mouse4",
            194 => "Mouse5",
            219 => "LeftBracket",
            220 => "Backslash",
            221 => "RightBracket",
            222 => "SingleQuote",
            236 => "MouseWheelUp",
            237 => "MouseWheelDown",
            160 => "LShift",
            161 => "RShift",
            162 => "LControl",
            163 => "RControl",
            144 => "NumLock",
            145 => "ScrollLock",
            112 => "F1",
            113 => "F2",
            114 => "F3",
            115 => "F4",
            116 => "F5",
            117 => "F6",
            118 => "F7",
            119 => "F8",
            120 => "F9",
            121 => "F10",
            122 => "F11",
            123 => "F12",
            200..=215 => match self.0 - 200 {
                0 => "Joy1",
                1 => "Joy2",
                2 => "Joy3",
                3 => "Joy4",
                4 => "Joy5",
                5 => "Joy6",
                6 => "Joy7",
                7 => "Joy8",
                8 => "Joy9",
                9 => "Joy10",
                10 => "Joy11",
                11 => "Joy12",
                12 => "Joy13",
                13 => "Joy14",
                14 => "Joy15",
                _ => "Joy16",
            },
            96..=105 => match self.0 - 96 {
                0 => "NumPad0",
                1 => "NumPad1",
                2 => "NumPad2",
                3 => "NumPad3",
                4 => "NumPad4",
                5 => "NumPad5",
                6 => "NumPad6",
                7 => "NumPad7",
                8 => "NumPad8",
                _ => "NumPad9",
            },
            _ => "Unknown",
        }
    }
}

/// Converte `KeyboardEvent.code` (posicao fisica, HID) para `EInputKey`.
///
/// Retorna `None` para teclas que o UE2 nao mapeia (ex.: teclas de midia,
/// `PrintScreen`, `Meta`), que ficam so para o navegador/atalhos do jogo.
pub fn key_code_to_input_key(code: &str) -> Option<InputKey> {
    let key = match code {
        // Mouse (o navegador entrega estes como `MouseEvent.button`).
        "Mouse0" => InputKey::LEFTMouse,
        "Mouse1" => InputKey::MIDDLEMouse,
        "Mouse2" => InputKey::RIGHTMouse,
        "Mouse3" => InputKey::MOUSE4,
        "Mouse4" => InputKey::MOUSE5,
        // Controle.
        "Enter" | "NumpadEnter" => InputKey::ENTER,
        "Escape" => InputKey::ESCAPE,
        "Backspace" => InputKey::BACKSPACE,
        "Tab" => InputKey::TAB,
        "Space" => InputKey::SPACE,
        "CapsLock" => InputKey::CAPS_LOCK,
        "Pause" => InputKey::PAUSE,
        "Insert" => InputKey::INSERT,
        "Delete" => InputKey::DELETE,
        "Home" => InputKey::HOME,
        "End" => InputKey::END,
        "PageUp" => InputKey::PAGE_UP,
        "PageDown" => InputKey::PAGE_DOWN,
        "ArrowLeft" => InputKey::LEFT,
        "ArrowUp" => InputKey::UP,
        "ArrowRight" => InputKey::RIGHT,
        "ArrowDown" => InputKey::DOWN,
        // Modificadores (o UE2 tambem tem os genericos Shift/Ctrl/Alt).
        "ShiftLeft" => InputKey::LSHIFT,
        "ShiftRight" => InputKey::RSHIFT,
        "ControlLeft" => InputKey::LCONTROL,
        "ControlRight" => InputKey::RCONTROL,
        "AltLeft" => InputKey::ALT,
        "AltRight" => InputKey::ALT,
        // Pontuacao (posicao fisica: `Backquote` = tecla antes do 1).
        "Backquote" => InputKey::TILDE,
        "Minus" => InputKey(189),
        "Equal" => InputKey(187),
        "BracketLeft" => InputKey(219),
        "BracketRight" => InputKey(221),
        "Backslash" => InputKey(220),
        "Semicolon" => InputKey(186),
        "Quote" => InputKey(222),
        "Comma" => InputKey(188),
        "Period" => InputKey(190),
        "Slash" => InputKey(191),
        // Letras: `KeyA`..`KeyZ` -> VK 65..90 (posicao fisica, nao layout).
        _ => {
            if let Some(letter) = code.strip_prefix("Key") {
                let bytes = letter.as_bytes();
                if bytes.len() == 1 && bytes[0].is_ascii_uppercase() {
                    return Some(InputKey(bytes[0]));
                }
                return None;
            }
            if let Some(digit) = code.strip_prefix("Digit") {
                let bytes = digit.as_bytes();
                if bytes.len() == 1 && bytes[0].is_ascii_digit() {
                    return Some(InputKey(48 + (bytes[0] - b'0')));
                }
                return None;
            }
            if let Some(num) = code.strip_prefix("Numpad") {
                if let Ok(v) = num.parse::<u8>() {
                    if v <= 9 {
                        return Some(InputKey(96 + v));
                    }
                }
                return match num {
                    "Add" => Some(InputKey(107)),
                    "Subtract" => Some(InputKey(109)),
                    "Multiply" => Some(InputKey(106)),
                    "Divide" => Some(InputKey(111)),
                    "Decimal" => Some(InputKey(110)),
                    _ => None,
                };
            }
            if let Some(fnum) = code.strip_prefix('F') {
                if let Ok(v) = fnum.parse::<u8>() {
                    if (1..=12).contains(&v) {
                        return Some(InputKey(111 + v));
                    }
                }
            }
            return None;
        }
    };
    Some(key)
}

/// Nome `KeyboardEvent.code` canonico para uma `InputKey` UE2 (para HUD/rebind).
pub fn input_key_to_key_code(key: InputKey) -> Option<&'static str> {
    Some(match key.0 {
        1 => "Mouse0",
        2 => "Mouse2",
        4 => "Mouse1",
        8 => "Backspace",
        9 => "Tab",
        13 => "Enter",
        16 | 160 => "ShiftLeft",
        17 | 162 => "ControlLeft",
        18 => "AltLeft",
        19 => "Pause",
        20 => "CapsLock",
        27 => "Escape",
        32 => "Space",
        33 => "PageUp",
        34 => "PageDown",
        35 => "End",
        36 => "Home",
        37 => "ArrowLeft",
        38 => "ArrowUp",
        39 => "ArrowRight",
        40 => "ArrowDown",
        45 => "Insert",
        46 => "Delete",
        48..=57 => match key.0 - 48 {
            0 => "Digit0",
            1 => "Digit1",
            2 => "Digit2",
            3 => "Digit3",
            4 => "Digit4",
            5 => "Digit5",
            6 => "Digit6",
            7 => "Digit7",
            8 => "Digit8",
            _ => "Digit9",
        },
        65 => "KeyA",
        66 => "KeyB",
        67 => "KeyC",
        68 => "KeyD",
        69 => "KeyE",
        70 => "KeyF",
        71 => "KeyG",
        72 => "KeyH",
        73 => "KeyI",
        74 => "KeyJ",
        75 => "KeyK",
        76 => "KeyL",
        77 => "KeyM",
        78 => "KeyN",
        79 => "KeyO",
        80 => "KeyP",
        81 => "KeyQ",
        82 => "KeyR",
        83 => "KeyS",
        84 => "KeyT",
        85 => "KeyU",
        86 => "KeyV",
        87 => "KeyW",
        88 => "KeyX",
        89 => "KeyY",
        90 => "KeyZ",
        112..=123 => match key.0 - 112 {
            0 => "F1",
            1 => "F2",
            2 => "F3",
            3 => "F4",
            4 => "F5",
            5 => "F6",
            6 => "F7",
            7 => "F8",
            8 => "F9",
            9 => "F10",
            10 => "F11",
            _ => "F12",
        },
        144 => "NumLock",
        145 => "ScrollLock",
        161 => "ShiftRight",
        163 => "ControlRight",
        186 => "Semicolon",
        187 => "Equal",
        188 => "Comma",
        189 => "Minus",
        190 => "Period",
        191 => "Slash",
        192 => "Backquote",
        193 => "Mouse3",
        194 => "Mouse4",
        219 => "BracketLeft",
        220 => "Backslash",
        221 => "BracketRight",
        222 => "Quote",
        _ => return None,
    })
}

/// Teclas que o navegador **nao** deixa bloquear (`preventDefault` e ignorado
/// ou o proprio navegador age antes): documentadas na Phase 07.
///
/// * `F5`/`Ctrl+R` — recarregar; `F11` — fullscreen do navegador;
/// * `Ctrl+W`/`Ctrl+T`/`Ctrl+N`/`Ctrl+Shift+*` — abas/janelas (nunca
///   interceptaveis);
/// * `Alt+F4`/`Alt+Tab`/`Meta+*` — sistema operacional;
/// * `Escape` no Firefox sai do fullscreen (comportamento do navegador).
pub fn is_reserved_browser_key(code: &str, ctrl: bool, alt: bool, meta: bool) -> bool {
    if meta {
        return true;
    }
    if ctrl {
        return matches!(
            code,
            "KeyW" | "KeyT" | "KeyN" | "KeyR" | "KeyL" | "KeyP" | "KeyS" | "KeyF" | "KeyO" | "KeyV"
        );
    }
    if alt {
        return code.starts_with("F4") || code == "Tab" || code == "KeyD";
    }
    matches!(code, "F5" | "F11" | "F12")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasd_maps_by_physical_position() {
        assert_eq!(key_code_to_input_key("KeyW"), Some(InputKey(87)));
        assert_eq!(key_code_to_input_key("KeyA"), Some(InputKey(65)));
        assert_eq!(key_code_to_input_key("KeyS"), Some(InputKey(83)));
        assert_eq!(key_code_to_input_key("KeyD"), Some(InputKey(68)));
        // Mesmo codigo em qualquer layout: AZERTY/ABNT2 entregam `KeyW` para a
        // tecla fisica que o jogador chama de "Z" (`event.key == "z"`), e o
        // jogo continua andando para frente.
        for code in ["KeyW", "KeyA", "KeyS", "KeyD", "KeyQ", "KeyE"] {
            assert!(key_code_to_input_key(code).is_some(), "{code}");
        }
    }

    #[test]
    fn game_actions_have_expected_ue_keys() {
        assert_eq!(key_code_to_input_key("Space"), Some(InputKey::SPACE));
        assert_eq!(key_code_to_input_key("ShiftLeft"), Some(InputKey::LSHIFT));
        assert_eq!(key_code_to_input_key("ControlLeft"), Some(InputKey::LCONTROL));
        assert_eq!(key_code_to_input_key("KeyE"), Some(InputKey(69)));
        assert_eq!(key_code_to_input_key("KeyR"), Some(InputKey(82)));
        assert_eq!(key_code_to_input_key("Escape"), Some(InputKey::ESCAPE));
        assert_eq!(key_code_to_input_key("Backquote"), Some(InputKey::TILDE));
        assert_eq!(key_code_to_input_key("F9"), Some(InputKey(120)));
        assert_eq!(key_code_to_input_key("Numpad7"), Some(InputKey(103)));
        assert_eq!(key_code_to_input_key("Mouse0"), Some(InputKey::LEFTMouse));
    }

    #[test]
    fn unmapped_codes_are_ignored() {
        for code in [
            "PrintScreen",
            "ScrollLock",
            "MetaLeft",
            "IntlBackslash",
            "MediaPlayPause",
            "Key",
            "Digit",
            "F13",
        ] {
            assert_eq!(key_code_to_input_key(code), None, "{code}");
        }
    }

    #[test]
    fn ue_names_match_the_ini_bindings() {
        // `User.ini` usa estes nomes: `W=MoveForward`, `LeftMouse=Fire`, ...
        assert_eq!(InputKey(87).ue_name(), "W");
        assert_eq!(InputKey::LEFTMouse.ue_name(), "LeftMouse");
        assert_eq!(InputKey::RIGHTMouse.ue_name(), "RightMouse");
        assert_eq!(InputKey::MIDDLEMouse.ue_name(), "MiddleMouse");
        assert_eq!(InputKey::ESCAPE.ue_name(), "Escape");
        assert_eq!(InputKey::SPACE.ue_name(), "Space");
        assert_eq!(InputKey::TILDE.ue_name(), "Tilde");
        assert_eq!(InputKey::MOUSE_WHEEL_UP.ue_name(), "MouseWheelUp");
        assert_eq!(InputKey(120).ue_name(), "F9");
    }

    #[test]
    fn round_trip_code_and_ue_key() {
        for code in [
            // `Tilde` e o nome UE2 (nao um `KeyboardEvent.code`).
            "KeyW", "KeyE", "KeyR", "Escape", "Space", "ShiftLeft", "ControlLeft", "F9",
            "Backquote", "Digit1", "ArrowUp", "PageDown",
        ] {
            let key = key_code_to_input_key(code).expect(code);
            let back = input_key_to_key_code(key).expect(key.ue_name());
            let again = key_code_to_input_key(back).expect(back);
            assert_eq!(key, again, "{code} -> {back}");
        }
    }

    #[test]
    fn browser_reserved_keys_are_documented() {
        assert!(is_reserved_browser_key("F5", false, false, false));
        assert!(is_reserved_browser_key("KeyW", true, false, false));
        assert!(is_reserved_browser_key("Tab", false, true, false));
        assert!(is_reserved_browser_key("KeyA", false, false, true));
        assert!(!is_reserved_browser_key("KeyW", false, false, false));
        assert!(!is_reserved_browser_key("Escape", false, false, false));
    }
}
