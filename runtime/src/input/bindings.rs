//! Acoes de jogo, binds do `User.ini` e configuracao de mouse (Fase 07).
//!
//! O UE2 liga teclas a comandos (`exec function`) na secao `[Engine.Input]`
//! do `User.ini` (`W=MoveForward`, `LeftMouse=Fire`, ...). O runtime nao pode
//! chamar a funcao nativa `InputKey` do motor (ela nao existe no fork), entao
//! a Fase 07 faz o caminho equivalente em Rust puro:
//!
//! ```text
//! KeyboardEvent.code ──► InputKey ──► [Engine.Input] ──► GameAction
//!                                                          │
//!                      PlayerController.aForward/aStrafe ◄──┤
//!                      PlayerController.aMouseX/aMouseY  ◄──┤
//!                      bRun/bDuck/bPressedJump          ◄──┤
//!                      exec function (Jump/Fire/Use/...) ◄─┘
//! ```
//!
//! O padrao WASD exigido pela fase (W/A/S/D, `Space`, `Shift`, `Ctrl`, `E`,
//! `R`, mouse, roda e `Esc`) e garantido mesmo quando o `User.ini` nao define
//! a tecla (o INI tem prioridade quando define).

use std::collections::BTreeMap;

use crate::input::keys::{key_code_to_input_key, InputKey};

/// Comandos de jogo que o jogador pode disparar (subconjunto dos `exec
/// function` do `PlayerController`/`Pawn` realmente usados no SP).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GameAction {
    /// `MoveForward` (`aBaseY`/`aForward`).
    MoveForward,
    /// `MoveBackward`.
    MoveBackward,
    /// `StrafeLeft` (`aStrafe`).
    StrafeLeft,
    /// `StrafeRight`.
    StrafeRight,
    /// `Jump` (`bPressedJump`).
    Jump,
    /// `Duck` (`bDuck`): agachar/levantar.
    Duck,
    /// `Walking` (`bRun` invertido no UE2): andar devagar.
    Walking,
    /// `Run`: correr (padrao: `Shift` mantido).
    Run,
    /// `Fire` (botao esquerdo).
    Fire,
    /// `AltFire` (botao direito).
    AltFire,
    /// `Use` (`E`).
    Use,
    /// `Reload` (`R`).
    Reload,
    /// `NextWeapon` (roda para baixo).
    NextWeapon,
    /// `PrevWeapon` (roda para cima).
    PrevWeapon,
    /// `ShowMenu` (`Esc`).
    ShowMenu,
    /// `ConsoleToggle` (`Tilde`).
    ConsoleToggle,
    /// `QuickSave` (`F6`).
    QuickSave,
    /// `QuickLoad` (`F9`).
    QuickLoad,
    /// `ThrowWeapon` (`G`).
    ThrowWeapon,
    /// `MiddleFinger` (`G` no fork: provocacao).
    Taunt,
    /// `DoKick` (`Q`).
    Kick,
    /// `Crouch`/agachar alternado (`C`).
    ToggleDuck,
    /// Comando desconhecido do INI (executado via console).
    Exec(String),
}

impl GameAction {
    /// Comando textual usado no `[Engine.Input]` do `User.ini`.
    pub fn command(&self) -> &str {
        match self {
            Self::MoveForward => "MoveForward",
            Self::MoveBackward => "MoveBackward",
            Self::StrafeLeft => "StrafeLeft",
            Self::StrafeRight => "StrafeRight",
            Self::Jump => "Jump",
            Self::Duck => "Duck",
            Self::Walking => "Walking",
            Self::Run => "Run",
            Self::Fire => "Fire",
            Self::AltFire => "AltFire",
            Self::Use => "Use",
            Self::Reload => "Reload",
            Self::NextWeapon => "NextWeapon",
            Self::PrevWeapon => "PrevWeapon",
            Self::ShowMenu => "ShowMenu",
            Self::ConsoleToggle => "ConsoleToggle",
            Self::QuickSave => "QuickSave",
            Self::QuickLoad => "QuickLoad",
            Self::ThrowWeapon => "ThrowWeapon",
            Self::Taunt => "MiddleFinger",
            Self::Kick => "DoKick",
            Self::ToggleDuck => "ToggleDuck",
            Self::Exec(s) => s,
        }
    }

    /// `true` para acoes que precisam do `exec function` na VM (uma vez por
    /// borda de descida) em vez de escrever `aForward`/`aStrafe`.
    pub fn is_exec(&self) -> bool {
        matches!(
            self,
            Self::Jump
                | Self::Fire
                | Self::AltFire
                | Self::Use
                | Self::Reload
                | Self::NextWeapon
                | Self::PrevWeapon
                | Self::ShowMenu
                | Self::ConsoleToggle
                | Self::QuickSave
                | Self::QuickLoad
                | Self::ThrowWeapon
                | Self::Taunt
                | Self::Kick
                | Self::ToggleDuck
                | Self::Exec(_)
        )
    }

    /// Mapeia o comando do INI (case-insensitive) para a acao; `None` quando
    /// o runtime ainda nao implementa o comando (fica como `Exec`).
    pub fn from_command(cmd: &str) -> Self {
        let trimmed = cmd.trim();
        // Aliases comuns do UE2 de Postal 2.
        match trimmed.to_ascii_lowercase().as_str() {
            "moveforward" | "forward" => Self::MoveForward,
            "movebackward" | "backward" | "back" => Self::MoveBackward,
            "strafeleft" | "left" => Self::StrafeLeft,
            "straferight" | "right" => Self::StrafeRight,
            "jump" => Self::Jump,
            "duck" | "crouch" => Self::Duck,
            "walking" => Self::Walking,
            "run" => Self::Run,
            "fire" | "attack" => Self::Fire,
            "altfire" | "secondaryfire" => Self::AltFire,
            "use" => Self::Use,
            "reload" => Self::Reload,
            "nextweapon" => Self::NextWeapon,
            "prevweapon" => Self::PrevWeapon,
            "showmenu" | "menu" => Self::ShowMenu,
            "consoletoggle" | "console" | "type" => Self::ConsoleToggle,
            "quicksave" => Self::QuickSave,
            "quickload" => Self::QuickLoad,
            "throwweapon" => Self::ThrowWeapon,
            "middlefinger" | "taunt" => Self::Taunt,
            "dokick" | "kick" => Self::Kick,
            "toggleduck" => Self::ToggleDuck,
            _ => Self::Exec(trimmed.to_string()),
        }
    }
}

/// Binds teclas -> acoes, na ordem de prioridade (o `User.ini` vence o
/// padrao). Um mesmo `InputKey` pode ter varios comandos separados por `|`
/// como no INI original.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeyBindings {
    binds: BTreeMap<u8, Vec<GameAction>>,
}

impl KeyBindings {
    /// Binds padrao exigidos pela Phase 07 (WASD + mouse + `Esc`).
    pub fn default_game() -> Self {
        let mut kb = Self::default();
        let mut bind = |code: &str, action: GameAction| {
            if let Some(key) = key_code_to_input_key(code) {
                kb.set(key, action);
            }
        };
        bind("KeyW", GameAction::MoveForward);
        bind("ArrowUp", GameAction::MoveForward);
        bind("KeyS", GameAction::MoveBackward);
        bind("ArrowDown", GameAction::MoveBackward);
        bind("KeyA", GameAction::StrafeLeft);
        bind("ArrowLeft", GameAction::StrafeLeft);
        bind("KeyD", GameAction::StrafeRight);
        bind("ArrowRight", GameAction::StrafeRight);
        bind("Space", GameAction::Jump);
        bind("ShiftLeft", GameAction::Run);
        bind("ShiftRight", GameAction::Run);
        bind("ControlLeft", GameAction::Duck);
        bind("ControlRight", GameAction::Duck);
        bind("KeyC", GameAction::ToggleDuck);
        bind("KeyE", GameAction::Use);
        bind("KeyR", GameAction::Reload);
        bind("KeyQ", GameAction::Kick);
        bind("KeyG", GameAction::Taunt);
        bind("KeyF", GameAction::ThrowWeapon);
        bind("Mouse0", GameAction::Fire);
        bind("Mouse2", GameAction::AltFire);
        bind("Mouse1", GameAction::Use);
        bind("Escape", GameAction::ShowMenu);
        bind("Backquote", GameAction::ConsoleToggle);
        bind("F6", GameAction::QuickSave);
        bind("F9", GameAction::QuickLoad);
        kb.set(InputKey::MOUSE_WHEEL_UP, GameAction::PrevWeapon);
        kb.set(InputKey::MOUSE_WHEEL_DOWN, GameAction::NextWeapon);
        kb
    }

    /// Substitui os binds de uma tecla.
    pub fn set(&mut self, key: InputKey, action: GameAction) {
        self.binds.insert(key.0, vec![action]);
    }

    /// Adiciona um bind extra (mesma tecla, outro comando).
    pub fn add(&mut self, key: InputKey, action: GameAction) {
        let list = self.binds.entry(key.0).or_default();
        if !list.contains(&action) {
            list.push(action);
        }
    }

    /// Remove todos os binds de uma tecla.
    pub fn clear_key(&mut self, key: InputKey) {
        self.binds.remove(&key.0);
    }

    /// Acao principal de uma tecla (primeira da lista).
    pub fn action_for(&self, key: InputKey) -> Option<&GameAction> {
        self.binds.get(&key.0).and_then(|v| v.first())
    }

    /// Todas as acoes ligadas a uma tecla.
    pub fn actions_for(&self, key: InputKey) -> &[GameAction] {
        self.binds.get(&key.0).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// Teclas ligadas a uma acao (para o HUD de debug/rebind).
    pub fn keys_for(&self, action: &GameAction) -> Vec<InputKey> {
        self.binds
            .iter()
            .filter(|(_, list)| list.iter().any(|a| a == action))
            .map(|(&k, _)| InputKey(k))
            .collect()
    }

    /// Aplica a secao `[Engine.Input]` de um documento INI (sobrescreve o
    /// padrao). Valores com `|` viram binds multiplos; `None`/vazio ignora.
    pub fn apply_ini_section<'a, I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        for (key_name, value) in entries {
            let Some(key) = input_key_from_ue_name(key_name) else {
                continue;
            };
            let actions: Vec<GameAction> = value
                .split('|')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(GameAction::from_command)
                .collect();
            if actions.is_empty() {
                self.binds.remove(&key.0);
            } else {
                self.binds.insert(key.0, actions);
            }
        }
    }

    /// Converte de volta para linhas `Tecla=Comando|Comando` (formato INI).
    pub fn to_ini_lines(&self) -> Vec<(String, String)> {
        self.binds
            .iter()
            .map(|(&k, list)| {
                let name = InputKey(k).ue_name().to_string();
                let value = list
                    .iter()
                    .map(|a| a.command().to_string())
                    .collect::<Vec<_>>()
                    .join("|");
                (name, value)
            })
            .collect()
    }

    /// Numero de teclas com bind.
    pub fn len(&self) -> usize {
        self.binds.len()
    }

    pub fn is_empty(&self) -> bool {
        self.binds.is_empty()
    }
}

/// Resolve um nome de tecla do INI (`W`, `LeftMouse`, `Space`, `F9`...).
pub fn input_key_from_ue_name(name: &str) -> Option<InputKey> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    // Nomes canonicos.
    let canonical = match n.to_ascii_lowercase().as_str() {
        "leftmouse" => Some(InputKey::LEFTMouse),
        "rightmouse" => Some(InputKey::RIGHTMouse),
        "middlemouse" => Some(InputKey::MIDDLEMouse),
        "mouse4" => Some(InputKey::MOUSE4),
        "mouse5" => Some(InputKey::MOUSE5),
        "mousewheelup" => Some(InputKey::MOUSE_WHEEL_UP),
        "mousewheeldown" => Some(InputKey::MOUSE_WHEEL_DOWN),
        "backspace" => Some(InputKey::BACKSPACE),
        "tab" => Some(InputKey::TAB),
        "enter" => Some(InputKey::ENTER),
        "shift" => Some(InputKey::SHIFT),
        "ctrl" | "control" => Some(InputKey::CTRL),
        "alt" => Some(InputKey::ALT),
        "lshift" => Some(InputKey::LSHIFT),
        "rshift" => Some(InputKey::RSHIFT),
        "lcontrol" => Some(InputKey::LCONTROL),
        "rcontrol" => Some(InputKey::RCONTROL),
        "escape" => Some(InputKey::ESCAPE),
        "space" => Some(InputKey::SPACE),
        "pageup" => Some(InputKey::PAGE_UP),
        "pagedown" => Some(InputKey::PAGE_DOWN),
        "end" => Some(InputKey::END),
        "home" => Some(InputKey::HOME),
        "left" => Some(InputKey::LEFT),
        "up" => Some(InputKey::UP),
        "right" => Some(InputKey::RIGHT),
        "down" => Some(InputKey::DOWN),
        "insert" => Some(InputKey::INSERT),
        "delete" => Some(InputKey::DELETE),
        "tilde" => Some(InputKey::TILDE),
        "capslock" => Some(InputKey::CAPS_LOCK),
        "pause" => Some(InputKey::PAUSE),
        "semicolon" => Some(InputKey(186)),
        "equals" => Some(InputKey(187)),
        "comma" => Some(InputKey(188)),
        "minus" => Some(InputKey(189)),
        "period" => Some(InputKey(190)),
        "slash" => Some(InputKey(191)),
        "leftbracket" => Some(InputKey(219)),
        "backslash" => Some(InputKey(220)),
        "rightbracket" => Some(InputKey(221)),
        "singlequote" => Some(InputKey(222)),
        "numlock" => Some(InputKey(144)),
        "scrolllock" => Some(InputKey(145)),
        _ => None,
    };
    if canonical.is_some() {
        return canonical;
    }
    let upper = n.to_ascii_uppercase();
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_uppercase() {
            return Some(InputKey(b));
        }
        if b.is_ascii_digit() {
            return Some(InputKey(48 + (b - b'0')));
        }
    }
    if let Some(rest) = upper.strip_prefix('F') {
        if let Ok(v) = rest.parse::<u8>() {
            if (1..=12).contains(&v) {
                return Some(InputKey(111 + v));
            }
        }
    }
    if let Some(rest) = upper.strip_prefix("NUMPAD") {
        if let Ok(v) = rest.parse::<u8>() {
            if v <= 9 {
                return Some(InputKey(96 + v));
            }
        }
    }
    if let Some(rest) = upper.strip_prefix("JOY") {
        if let Ok(v) = rest.parse::<u8>() {
            if (1..=16).contains(&v) {
                return Some(InputKey(199 + v));
            }
        }
    }
    None
}

/// Categoria de um sinal de mouse (para mapear para `aMouseX`/`aMouseY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseSignal {
    /// `movementX` do `mousemove` com Pointer Lock.
    LookX,
    /// `movementY` do `mousemove` com Pointer Lock.
    LookY,
    /// Roda do mouse (`deltaY` do `wheel`).
    Wheel,
}

/// Configuracao de mouse (sensibilidade, inversao, suavizacao).
///
/// Equivalente a `[Engine.Input]`/`[Engine.PlayerInput]` do `User.ini` mais
/// os campos `globalconfig` do `PlayerInput` (`MouseSensitivity`,
/// `bInvertMouse`, `MouseDampingMode`, `MouseSmoothingStrength`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouseConfig {
    /// `MouseSensitivity` do UE2 (0.05 .. 20; 1.0 ~ 1 grau a cada 14 px).
    pub sensitivity: f32,
    /// `bInvertMouse`.
    pub invert_y: bool,
    /// `MouseDampingMode` (0 = off, 1 = light, 2 = heavy).
    pub damping_mode: u8,
    /// `MouseSmoothingStrength` (0..1).
    pub smoothing_strength: f32,
    /// `MouseScale` adicional (opcoes do menu da Fase 09).
    pub scale: f32,
    /// Sensibilidade separada para mira com zoom (ADS).
    pub ads_scale: f32,
}

impl Default for MouseConfig {
    fn default() -> Self {
        Self {
            sensitivity: 1.0,
            invert_y: false,
            damping_mode: 0,
            smoothing_strength: 0.0,
            scale: 1.0,
            ads_scale: 0.6,
        }
    }
}

impl MouseConfig {
    /// Sensibilidade validada (valores invalidos caem para 1.0).
    pub fn clamped(&self) -> Self {
        let mut out = *self;
        if !out.sensitivity.is_finite() || out.sensitivity <= 0.0 {
            // Valor invalido/negativo volta para o padrao (1.0); o clamp
            // abaixo cuida do minimo utilizavel (0.05).
            out.sensitivity = 1.0;
        }
        out.sensitivity = out.sensitivity.clamp(0.05, 20.0);
        if !out.smoothing_strength.is_finite() {
            out.smoothing_strength = 0.0;
        }
        out.smoothing_strength = out.smoothing_strength.clamp(0.0, 1.0);
        if !out.scale.is_finite() || out.scale <= 0.0 {
            out.scale = 1.0;
        }
        out.scale = out.scale.clamp(0.05, 10.0);
        if !out.ads_scale.is_finite() || out.ads_scale <= 0.0 {
            out.ads_scale = 1.0;
        }
        out.ads_scale = out.ads_scale.clamp(0.05, 2.0);
        out.damping_mode = out.damping_mode.min(2);
        out
    }

    /// Converte um delta de mouse (pixels) em `aMouseX`/`aMouseY` do UE2.
    ///
    /// O `PlayerInput` do fork escala por `MouseSensitivity * FOV/90` e
    /// soma em `aMouseX`/`aMouseY`; aqui devolvemos os deltas ja em "pixels
    /// de janela" para o `CameraController` (que aplica URU/px). O sinal de Y
    /// segue `bInvertMouse`.
    pub fn apply(&self, dx: f32, dy: f32, fov_deg: f32, ads: bool) -> (f32, f32) {
        let cfg = self.clamped();
        if !dx.is_finite() || !dy.is_finite() {
            return (0.0, 0.0);
        }
        let fov_scale = (fov_deg / 90.0).clamp(0.5, 2.0);
        let ads_scale = if ads { cfg.ads_scale } else { 1.0 };
        let k = cfg.sensitivity * cfg.scale * fov_scale * ads_scale;
        // Suavizacao do `MouseDampingMode` (exponencial simples, 0..1).
        let smooth = match cfg.damping_mode {
            1 => 1.0 - 0.65 * cfg.smoothing_strength,
            2 => 1.0 - 0.85 * cfg.smoothing_strength,
            _ => 1.0,
        };
        let sx = dx * k * smooth;
        let sy = dy * k * smooth * if cfg.invert_y { -1.0 } else { 1.0 };
        (sx, sy)
    }

    /// Aplica as chaves do `[Engine.PlayerInput]`/`[Engine.PlayerController]`
    /// do `User.ini` (case-insensitive; valores invalidos sao ignorados).
    ///
    /// Aceita `MouseSensitivity`, `bInvertMouse`, `MouseDampingMode`,
    /// `MouseSmoothingStrength` e as opcoes do menu (`MouseScale`,
    /// `AdSSensitivityScale`).
    pub fn apply_ini<'a, I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        for (key, value) in entries {
            let v = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "mousesensitivity" | "sensitivity" => {
                    if let Ok(f) = v.parse::<f32>() {
                        self.sensitivity = f;
                    }
                }
                "binvertmouse" | "inverty" => {
                    self.invert_y = parse_bool(v);
                }
                "mousedampingmode" => {
                    if let Ok(b) = v.parse::<u8>() {
                        self.damping_mode = b;
                    }
                }
                "mousesmoothingstrength" => {
                    if let Ok(f) = v.parse::<f32>() {
                        self.smoothing_strength = f;
                    }
                }
                "mousescale" => {
                    if let Ok(f) = v.parse::<f32>() {
                        self.scale = f;
                    }
                }
                "adssensitivityscale" | "adsscale" => {
                    if let Ok(f) = v.parse::<f32>() {
                        self.ads_scale = f;
                    }
                }
                _ => {}
            }
        }
        *self = self.clamped();
    }

    /// Sensibilidade efetiva (para exibir no menu/HUD).
    pub fn effective_sensitivity(&self) -> f32 {
        let cfg = self.clamped();
        cfg.sensitivity * cfg.scale
    }
}

/// `true` para os valores booleanos do INI (`True`/`1`/`Yes`).
fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_config_reads_user_ini() {
        let mut mouse = MouseConfig::default();
        mouse.apply_ini([
            ("MouseSensitivity", "2.5"),
            ("bInvertMouse", "True"),
            ("MouseDampingMode", "2"),
            ("MouseSmoothingStrength", "0.5"),
            ("AdSSensitivityScale", "0.4"),
            ("Lixo", "abc"),
        ]);
        assert!((mouse.sensitivity - 2.5).abs() < 1e-6);
        assert!(mouse.invert_y);
        assert_eq!(mouse.damping_mode, 2);
        assert!((mouse.smoothing_strength - 0.5).abs() < 1e-6);
        assert!((mouse.ads_scale - 0.4).abs() < 1e-6);
        // Valor invalido (negativo) volta ao padrao 1.0 — o clamp nao tenta
        // "adivinhar" a intencao de um INI corrompido.
        mouse.apply_ini([("MouseSensitivity", "-3")]);
        assert!((mouse.sensitivity - 1.0).abs() < 1e-6);
    }

    #[test]
    fn default_bindings_cover_the_phase_07_controls() {
        let kb = KeyBindings::default_game();
        assert_eq!(
            kb.action_for(InputKey(87)),
            Some(&GameAction::MoveForward),
            "W"
        );
        assert_eq!(
            kb.action_for(InputKey(65)),
            Some(&GameAction::StrafeLeft),
            "A"
        );
        assert_eq!(
            kb.action_for(InputKey(83)),
            Some(&GameAction::MoveBackward),
            "S"
        );
        assert_eq!(
            kb.action_for(InputKey(68)),
            Some(&GameAction::StrafeRight),
            "D"
        );
        assert_eq!(kb.action_for(InputKey::SPACE), Some(&GameAction::Jump));
        assert_eq!(kb.action_for(InputKey::LSHIFT), Some(&GameAction::Run));
        assert_eq!(kb.action_for(InputKey::LCONTROL), Some(&GameAction::Duck));
        assert_eq!(kb.action_for(InputKey(69)), Some(&GameAction::Use));
        assert_eq!(kb.action_for(InputKey(82)), Some(&GameAction::Reload));
        assert_eq!(kb.action_for(InputKey::LEFTMouse), Some(&GameAction::Fire));
        assert_eq!(kb.action_for(InputKey::RIGHTMouse), Some(&GameAction::AltFire));
        assert_eq!(
            kb.action_for(InputKey::MOUSE_WHEEL_DOWN),
            Some(&GameAction::NextWeapon)
        );
        assert_eq!(kb.action_for(InputKey::ESCAPE), Some(&GameAction::ShowMenu));
    }

    #[test]
    fn ini_section_overrides_and_supports_multiple_binds() {
        let mut kb = KeyBindings::default_game();
        kb.apply_ini_section([
            ("W", "MoveForward"),
            ("Space", "Jump|Taunt"),
            ("LeftMouse", "Fire"),
            ("R", ""),
        ]);
        assert_eq!(kb.action_for(InputKey(87)), Some(&GameAction::MoveForward));
        assert_eq!(
            kb.actions_for(InputKey::SPACE),
            &[GameAction::Jump, GameAction::Taunt]
        );
        assert!(kb.actions_for(InputKey(82)).is_empty(), "R removido");
    }

    #[test]
    fn ini_roundtrip_lines_keep_ue_names() {
        let kb = KeyBindings::default_game();
        let lines = kb.to_ini_lines();
        let w = lines
            .iter()
            .find(|(k, _)| k == "W")
            .expect("W nos binds");
        assert_eq!(w.1, "MoveForward");
        assert!(lines.iter().any(|(k, v)| k == "LeftMouse" && v == "Fire"));
        // Reaplicar as linhas num KeyBindings vazio reconstroi tudo.
        let mut rebuilt = KeyBindings::default();
        rebuilt.apply_ini_section(
            lines
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str())),
        );
        assert_eq!(rebuilt, kb);
    }

    #[test]
    fn ue_names_parse_to_the_same_keys() {
        assert_eq!(input_key_from_ue_name("W"), Some(InputKey(87)));
        assert_eq!(input_key_from_ue_name("Space"), Some(InputKey::SPACE));
        assert_eq!(input_key_from_ue_name("LeftMouse"), Some(InputKey::LEFTMouse));
        assert_eq!(input_key_from_ue_name("F6"), Some(InputKey(117)));
        assert_eq!(input_key_from_ue_name("Tilde"), Some(InputKey::TILDE));
        assert_eq!(input_key_from_ue_name("NumPad3"), Some(InputKey(99)));
        assert_eq!(input_key_from_ue_name("Escape"), Some(InputKey::ESCAPE));
        assert_eq!(input_key_from_ue_name(""), None);
        assert_eq!(input_key_from_ue_name("Nope"), None);
    }

    #[test]
    fn unknown_commands_survive_as_exec() {
        let action = GameAction::from_command("SetSmoothingMode 2");
        assert_eq!(action, GameAction::Exec("SetSmoothingMode 2".to_string()));
        assert!(action.is_exec());
        assert!(!GameAction::MoveForward.is_exec());
        assert!(GameAction::Fire.is_exec());
    }

    #[test]
    fn mouse_config_scales_and_inverts() {
        let cfg = MouseConfig::default();
        let (x, y) = cfg.apply(10.0, 10.0, 90.0, false);
        assert!((x - 10.0).abs() < 1e-4);
        assert!((y - 10.0).abs() < 1e-4);
        let inv = MouseConfig {
            invert_y: true,
            ..MouseConfig::default()
        };
        let (_, y_inv) = inv.apply(10.0, 10.0, 90.0, false);
        assert!((y_inv + 10.0).abs() < 1e-4);
        // Sensibilidade 2x.
        let sens = MouseConfig {
            sensitivity: 2.0,
            ..MouseConfig::default()
        };
        let (x2, _) = sens.apply(10.0, 0.0, 90.0, false);
        assert!((x2 - 20.0).abs() < 1e-4);
        // ADS reduz.
        let (x_ads, _) = cfg.apply(10.0, 0.0, 90.0, true);
        assert!(x_ads < x);
        // Valores invalidos sao ignorados.
        assert_eq!(cfg.apply(f32::NAN, 0.0, 90.0, false), (0.0, 0.0));
    }

    #[test]
    fn mouse_config_clamps_bad_values() {
        let bad = MouseConfig {
            sensitivity: -5.0,
            scale: 0.0,
            smoothing_strength: 99.0,
            damping_mode: 9,
            ..MouseConfig::default()
        };
        let fixed = bad.clamped();
        assert_eq!(fixed.sensitivity, 1.0);
        assert_eq!(fixed.scale, 1.0);
        assert_eq!(fixed.smoothing_strength, 1.0);
        assert_eq!(fixed.damping_mode, 2);
    }

    #[test]
    fn keys_for_action_lists_duplicates() {
        let kb = KeyBindings::default_game();
        let forward = kb.keys_for(&GameAction::MoveForward);
        assert!(forward.contains(&InputKey(87)));
        assert!(forward.contains(&InputKey::UP));
    }
}
