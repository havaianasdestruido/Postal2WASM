//! Mapeamento de entrada UE2 (Fase 07) — logica pura, testavel no host.
//!
//! O navegador entrega `KeyboardEvent.code` (posicao fisica da tecla) e
//! `mousemove`/`wheel`; este modulo traduz isso para o que o UnrealScript do
//! fork espera:
//!
//! 1. [`keys`] converte `code` -> `EInputKey` (`IK_W`, `IK_Space`, ...);
//! 2. a tabela de bindings do `User.ini` (`[Engine.Input]`, `W=MoveForward|StrafeRight`)
//!    resolve cada `EInputKey` em uma lista de comandos de binding;
//! 3. os comandos de binding viram as propriedades de eixo do `PlayerInput`
//!    (`aBaseX`/`aBaseY`/`aStrafe`/`aForward`/`aUp`/`aLookUp`/`aTurn`/
//!    `aMouseX`/`aMouseY`), exatamente como o C++ do UE2 injetava os eventos
//!    crus em `PlayerInput.PlayerInput(DeltaTime)`.
//!
//! O layout padrao exigido pela Phase 07 (WASD/mouse) e aplicado por
//! [`UserBindings::apply_phase07_defaults`] e escrito no `User.ini` virtual
//! que o `Vfs` entrega ao runtime, de modo que o `PlayerInput` do fork
//! encontra os bindings esperados sem nenhum arquivo externo.

pub mod keys;

use std::collections::BTreeMap;

pub use keys::{code_to_einput, einput_code, einput_name, einput_to_code, EINPUT_KEYS};

/// Propriedade de eixo do `PlayerInput` que um comando de binding alimenta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// `aBaseX` — rotacao horizontal por tecla (vira).
    BaseX,
    /// `aBaseY` — frente/tras por tecla.
    BaseY,
    /// `aStrafe` — deslocamento lateral.
    Strafe,
    /// `aForward` — frente/tras (mouse).
    Forward,
    /// `aTurn` — rotacao por tecla.
    Turn,
    /// `aLookUp` — pitch por tecla/mouse.
    LookUp,
    /// `aUp` — subir/descer (voo/nado).
    Up,
    /// `aMouseX` — mouse horizontal.
    MouseX,
    /// `aMouseY` — mouse vertical.
    MouseY,
}

/// Comando `exec` disparado por uma tecla solta/pressionada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// `Jump` (espaco).
    Jump,
    /// `Fire` (botao esquerdo).
    Fire,
    /// `AltFire` (botao direito).
    AltFire,
    /// `Use` (E).
    Use,
    /// `Reload` (R).
    Reload,
    /// `Crouch` (Ctrl).
    Crouch,
    /// `UnCrouch` (soltar Ctrl).
    UnCrouch,
    /// `NextWeapon` (roda para cima).
    NextWeapon,
    /// `PrevWeapon` (roda para baixo).
    PrevWeapon,
    /// `Pause`/`ShowMenu` (Esc).
    ShowMenu,
    /// Qualquer outro `exec` do `User.ini` (repassado cru ao console).
    Other(&'static str),
}

/// Uma acao de movimento continua (tecla segurada).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MoveAction {
    Forward,
    Back,
    Left,
    Right,
    Up,
    Down,
    Crouch,
    Sprint,
    LookUp,
    LookDown,
    TurnLeft,
    TurnRight,
}

impl MoveAction {
    /// Nome do comando de binding UE2 correspondente.
    pub fn binding_name(self) -> &'static str {
        match self {
            Self::Forward => "MoveForward",
            Self::Back => "MoveBackward",
            Self::Left => "StrafeLeft",
            Self::Right => "StrafeRight",
            Self::Up => "MoveUp",
            Self::Down => "MoveDown",
            Self::Crouch => "Duck",
            Self::Sprint => "Walking",
            Self::LookUp => "LookUp",
            Self::LookDown => "LookDown",
            Self::TurnLeft => "TurnLeft",
            Self::TurnRight => "TurnRight",
        }
    }

    /// Propriedade de eixo e sinal que o `PlayerInput` aplica.
    pub fn axis(self) -> (Axis, f32) {
        match self {
            Self::Forward => (Axis::BaseY, 1.0),
            Self::Back => (Axis::BaseY, -1.0),
            Self::Left => (Axis::Strafe, -1.0),
            Self::Right => (Axis::Strafe, 1.0),
            Self::Up => (Axis::Up, 1.0),
            Self::Down => (Axis::Up, -1.0),
            // `bLook`/`LookUp` alimentam aLookUp; o sinal segue o UE2
            // (pitch positivo olha para cima).
            Self::LookUp => (Axis::LookUp, 1.0),
            Self::LookDown => (Axis::LookUp, -1.0),
            Self::TurnLeft => (Axis::Turn, 1.0),
            Self::TurnRight => (Axis::Turn, -1.0),
            // Crouch/Sprint sao flags de estado, nao eixos.
            Self::Crouch | Self::Sprint => (Axis::BaseY, 0.0),
        }
    }

    /// Resolve o nome de um comando de binding do `User.ini`.
    pub fn from_binding_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "moveforward" => Some(Self::Forward),
            "movebackward" => Some(Self::Back),
            "strafeleft" => Some(Self::Left),
            "straferight" => Some(Self::Right),
            "moveup" | "jump" => None,
            "movedown" => Some(Self::Down),
            "duck" | "ducksprint" => Some(Self::Crouch),
            "walking" | "walk" | "sprint" => Some(Self::Sprint),
            "lookup" => Some(Self::LookUp),
            "lookdown" => Some(Self::LookDown),
            "turnleft" => Some(Self::TurnLeft),
            "turnright" => Some(Self::TurnRight),
            _ => None,
        }
    }
}

/// Estado cru de entrada do frame: `EInputKey` pressionadas + deltas de mouse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawInput {
    /// `EInputKey` seguradas neste frame.
    pub held: BTreeMap<u8, bool>,
    /// Teclas cuja borda de descida aconteceu desde o ultimo frame.
    pub pressed: Vec<u8>,
    /// Teclas cuja borda de subida aconteceu desde o ultimo frame.
    pub released: Vec<u8>,
    /// `movementX` acumulado (pixels crus, sem escala).
    pub mouse_dx: f32,
    /// `movementY` acumulado (pixels crus, sem escala).
    pub mouse_dy: f32,
    /// Deltas de roda (+1 por entalhe para cima).
    pub wheel: i32,
}

impl RawInput {
    /// Marca a borda de uma tecla (`code` do navegador).
    pub fn push_key(&mut self, key_code: &str, pressed: bool) {
        let Some(ik) = code_to_einput(key_code) else {
            return;
        };
        if pressed {
            if !self.held.get(&ik).copied().unwrap_or(false) {
                self.pressed.push(ik);
            }
            self.held.insert(ik, true);
        } else {
            self.held.insert(ik, false);
            self.released.push(ik);
        }
    }

    /// Acumula um movimento de mouse cru (`movementX/Y`).
    pub fn push_mouse(&mut self, dx: f64, dy: f64) {
        if dx.is_finite() {
            self.mouse_dx += dx as f32;
        }
        if dy.is_finite() {
            self.mouse_dy += dy as f32;
        }
    }

    /// Acumula um delta de roda (`+1` para cima, `-1` para baixo).
    pub fn push_wheel(&mut self, notches: i32) {
        if notches == 0 {
            return;
        }
        self.wheel += notches;
        // A roda tambem gera as bordas dos pseudo-codes `IK_MouseWheelUp/Down`
        // para que os bindings do `User.ini` (`MouseWheelUp=NextWeapon`)
        // disparem exatamente como no UE2.
        let code = if notches > 0 { "WheelUp" } else { "WheelDown" };
        self.push_key(code, true);
        self.push_key(code, false);
    }

    /// `true` quando a tecla esta segurada.
    pub fn is_down(&self, name: &str) -> bool {
        einput_code(name)
            .and_then(|c| self.held.get(&c).copied())
            .unwrap_or(false)
    }

    /// `true` quando a tecla desceu neste frame.
    pub fn was_pressed(&self, name: &str) -> bool {
        einput_code(name)
            .map(|c| self.pressed.contains(&c))
            .unwrap_or(false)
    }

    /// `true` quando a tecla subiu neste frame.
    pub fn was_released(&self, name: &str) -> bool {
        einput_code(name)
            .map(|c| self.released.contains(&c))
            .unwrap_or(false)
    }

    /// Zera tudo (perda de foco/pointer lock): nenhuma tecla fica presa.
    pub fn clear(&mut self) {
        for v in self.held.values_mut() {
            *v = false;
        }
        self.pressed.clear();
        self.released.clear();
        self.mouse_dx = 0.0;
        self.mouse_dy = 0.0;
        self.wheel = 0;
    }

    /// Limpa os deltas acumulados depois que o passo de simulacao os consumiu
    /// (as teclas seguradas continuam marcadas).
    pub fn end_frame(&mut self) {
        self.pressed.clear();
        self.released.clear();
        self.mouse_dx = 0.0;
        self.mouse_dy = 0.0;
        self.wheel = 0;
    }
}

/// Bindings do `User.ini` carregados em memoria.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserBindings {
    /// `EInputKey` -> lista de comandos (`W=MoveForward|StrafeRight`).
    pub by_key: BTreeMap<u8, Vec<String>>,
}

impl UserBindings {
    /// Tabela vazia.
    pub fn new() -> Self {
        Self::default()
    }

    /// Le a secao `[Engine.Input]` de um `User.ini` no formato do VFS.
    pub fn from_ini_text(text: &str) -> Self {
        let mut out = Self::new();
        let mut in_section = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let name = &line[1..line.len() - 1];
                in_section = name.eq_ignore_ascii_case("Engine.Input");
                continue;
            }
            if !in_section {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            out.bind_key_name(key.trim(), value.trim());
        }
        out
    }

    /// Registra um binding por nome de tecla (`"W"`, `"Space"`, `"LeftMouse"`).
    pub fn bind_key_name(&mut self, key: &str, value: &str) {
        let Some(ik) = key_name_to_einput(key) else {
            return;
        };
        self.bind_einput(ik, value);
    }

    /// Registra um binding por codigo `EInputKey`.
    pub fn bind_einput(&mut self, ik: u8, value: &str) {
        let cmds: Vec<String> = value
            .split('|')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if cmds.is_empty() {
            self.by_key.remove(&ik);
        } else {
            self.by_key.insert(ik, cmds);
        }
    }

    /// Comandos ligados a uma tecla.
    pub fn commands_for(&self, ik: u8) -> &[String] {
        self.by_key.get(&ik).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Comandos ligados a uma tecla pelo nome (`"IK_Space"` ou `"Space"`).
    pub fn commands_for_name(&self, key: &str) -> Vec<String> {
        let ik = einput_code(key).or_else(|| key_name_to_einput(key));
        ik.map(|k| self.commands_for(k).to_vec()).unwrap_or_default()
    }

    /// `true` quando algum binding contem o comando (case-insensitive).
    pub fn binds_command(&self, command: &str) -> bool {
        self.by_key.values().flatten().any(|c| {
            c.split_whitespace()
                .next()
                .is_some_and(|head| head.eq_ignore_ascii_case(command))
        })
    }

    /// Serializa de volta para o texto de `[Engine.Input]` (ordem estavel).
    pub fn to_ini_section(&self) -> String {
        let mut out = String::from("[Engine.Input]\n");
        for (&ik, cmds) in &self.by_key {
            let Some(name) = einput_non_ik_name(ik) else {
                continue;
            };
            out.push_str(&format!("{name}={}\n", cmds.join("|")));
        }
        out
    }

    /// Aplica o layout padrao da Phase 07 (WASD + mouse) por cima do que ja
    /// existe, preservando bindings que o jogador tenha mudado.
    ///
    /// Layout (traduzido de `EInputKey` para `User.ini`):
    ///
    /// | tecla física | `EInputKey` | ação |
    /// |---|---|---|
    /// | `KeyW` | `IK_W` | `MoveForward` |
    /// | `KeyS` | `IK_S` | `MoveBackward` |
    /// | `KeyA` | `IK_A` | `StrafeLeft` |
    /// | `KeyD` | `IK_D` | `StrafeRight` |
    /// | `Space` | `IK_Space` | `Jump` |
    /// | `ShiftLeft` | `IK_LShift` | `Walking` (correr/andar) |
    /// | `ControlLeft` | `IK_LControl` | `Duck` |
    /// | `KeyE` | `IK_E` | `Use` |
    /// | `KeyR` | `IK_R` | `Reload` |
    /// | `MouseLeft` | `IK_LeftMouse` | `Fire` (mirar/atirar) |
    /// | `MouseRight` | `IK_RightMouse` | `AltFire` |
    /// | `MouseWheelUp` | `IK_MouseWheelUp` | `NextWeapon` |
    /// | `MouseWheelDown` | `IK_MouseWheelDown` | `PrevWeapon` |
    /// | `Escape` | `IK_Escape` | `ShowMenu` |
    pub fn apply_phase07_defaults(&mut self) {
        let defaults: [(&str, &str); 14] = [
            ("IK_W", "MoveForward"),
            ("IK_S", "MoveBackward"),
            ("IK_A", "StrafeLeft"),
            ("IK_D", "StrafeRight"),
            ("IK_Space", "Jump"),
            ("IK_LShift", "Walking"),
            ("IK_LControl", "Duck"),
            ("IK_E", "Use"),
            ("IK_R", "Reload"),
            ("IK_LeftMouse", "Fire"),
            ("IK_RightMouse", "AltFire"),
            ("IK_MouseWheelUp", "NextWeapon"),
            ("IK_MouseWheelDown", "PrevWeapon"),
            ("IK_Escape", "ShowMenu"),
        ];
        for (key, cmd) in defaults {
            let Some(ik) = einput_code(key) else {
                continue;
            };
            // Nao sobrescreve nada: se a tecla ja tem bind (do `User.ini` do
            // jogador, inclusive um bind personalizado como `W=MoveBackward`)
            // ela fica como esta. So completamos as teclas livres.
            let taken = self
                .by_key
                .get(&ik)
                .is_some_and(|cmds| !cmds.is_empty());
            if !taken {
                self.bind_einput(ik, cmd);
            }
        }
    }

    /// Serializa a secao completa para colar em um `User.ini` virtual novo.
    pub fn to_user_ini(&self, header: &str) -> String {
        let mut out = String::from(header);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&self.to_ini_section());
        out
    }
}

/// `true` quando o binding do `User.ini` dispara um `exec` na borda.
fn command_from_binding(cmd: &str) -> Option<Command> {
    let head = cmd.split_whitespace().next().unwrap_or(cmd);
    Some(match head.to_ascii_lowercase().as_str() {
        "jump" => Command::Jump,
        "fire" => Command::Fire,
        "altfire" => Command::AltFire,
        "use" => Command::Use,
        "reload" => Command::Reload,
        "duck" => Command::Crouch,
        "uncrouch" | "standup" => Command::UnCrouch,
        "nextweapon" => Command::NextWeapon,
        "prevweapon" => Command::PrevWeapon,
        "showmenu" | "menu" | "pause" => Command::ShowMenu,
        _ => return None,
    })
}

/// Traducao de um frame de entrada cru para os eixos do `PlayerInput` UE2 e
/// as acoes discretas (exec na borda de descida).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayerInputFrame {
    pub base_x: f32,
    pub base_y: f32,
    pub strafe: f32,
    pub forward: f32,
    pub look_up: f32,
    pub turn: f32,
    pub up: f32,
    pub mouse_x: f32,
    pub mouse_y: f32,
    /// Acao discreta disparada neste frame (borda de descida).
    pub actions: Vec<Command>,
    /// Comandos de console crus (execs nao reconhecidos do `User.ini`).
    pub console_commands: Vec<String>,
    /// Flag de agachar (`Duck` segurado).
    pub crouch: bool,
    /// Flag de andar devagar (`Walking` segurado).
    pub walk: bool,
}

impl PlayerInputFrame {
    /// Eixos `(base_x, base_y, strafe, forward, look_up, turn, up, mouse_x, mouse_y)`
    /// na ordem serializada em `PlayerInput`. Serve para inspecao/testes.
    pub fn axes_tuple(&self) -> (f32, f32, f32, f32, f32, f32, f32, f32, f32) {
        (
            self.base_x,
            self.base_y,
            self.strafe,
            self.forward,
            self.look_up,
            self.turn,
            self.up,
            self.mouse_x,
            self.mouse_y,
        )
    }

    /// `true` quando ha movimento continuo (para nao marcar o `PlayerInput`
    /// como ocioso).
    pub fn is_moving(&self) -> bool {
        self.base_y != 0.0
            || self.strafe != 0.0
            || self.turn != 0.0
            || self.look_up != 0.0
            || self.up != 0.0
            || self.forward != 0.0
            || self.mouse_x != 0.0
            || self.mouse_y != 0.0
    }
}

/// Configuracao de mouse da Phase 07 (sensibilidade + inverter Y).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouseConfig {
    /// Pixels de mouse por unidade de `aMouseX` (o `PlayerInput` do fork
    /// multiplica por `MouseSensitivity * FOVScale`).
    pub sensitivity: f32,
    /// Inverte o eixo vertical (o `User.ini` tambem tem `MouseSmoothing`).
    pub invert_y: bool,
    /// Escala aplicada ao delta antes de entregar em `aMouseX/aMouseY`.
    pub scale: f32,
}

impl Default for MouseConfig {
    fn default() -> Self {
        // Mesmos defaults do `User.ini` do fork.
        Self {
            sensitivity: 1.0,
            invert_y: false,
            scale: 1.0,
        }
    }
}

impl MouseConfig {
    /// Le `bInvertMouse`/`MouseSensitivity` do `PlayerInput` (INI `config(User)`).
    pub fn from_bindings_text(text: &str) -> Self {
        let mut cfg = Self::default();
        let mut in_section = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.starts_with('[') && line.ends_with(']') {
                in_section = line[1..line.len() - 1]
                    .eq_ignore_ascii_case("Engine.PlayerInput");
                continue;
            }
            if !in_section {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "mousesensitivity" => {
                        if let Ok(f) = v.trim().parse::<f32>() {
                            if f.is_finite() && f > 0.0 {
                                cfg.sensitivity = f;
                            }
                        }
                    }
                    "binvertmouse" => {
                        cfg.invert_y = v.trim().eq_ignore_ascii_case("true")
                            || v.trim() == "1";
                    }
                    _ => {}
                }
            }
        }
        cfg
    }

    /// Converte um delta cru de mouse em `(aMouseX, aMouseY)` com
    /// sensibilidade e inversao aplicadas.
    pub fn mouse_delta(&self, dx: f32, dy: f32) -> (f32, f32) {
        let sens = if self.sensitivity.is_finite() && self.sensitivity > 0.0 {
            self.sensitivity
        } else {
            1.0
        };
        let scale = if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            1.0
        };
        let x = dx * scale;
        let y = dy * scale * if self.invert_y { -1.0 } else { 1.0 };
        (x * sens, y * sens)
    }
}

/// Traduz um frame de [`RawInput`] em [`PlayerInputFrame`].
///
/// Reproduz o que o C++ do UE2 fazia antes de chamar
/// `PlayerInput.PlayerInput(DeltaTime)`: cada `EInputKey` pressionada soma
/// `+1`/`-1` no eixo do seu comando de binding; as bordas de descida viram
/// `exec` (`Jump`, `Fire`, `Use`, ...).
pub fn translate_frame(raw: &RawInput, bindings: &UserBindings, mouse: &MouseConfig) -> PlayerInputFrame {
    let mut frame = PlayerInputFrame::default();

    let mut add = |axis: Axis, amount: f32| match axis {
        Axis::BaseX => frame.base_x += amount,
        Axis::BaseY => frame.base_y += amount,
        Axis::Strafe => frame.strafe += amount,
        Axis::Forward => frame.forward += amount,
        Axis::Turn => frame.turn += amount,
        Axis::LookUp => frame.look_up += amount,
        Axis::Up => frame.up += amount,
        Axis::MouseX => frame.mouse_x += amount,
        Axis::MouseY => frame.mouse_y += amount,
    };

    // Teclas seguradas -> eixos continuos.
    for (&ik, cmds) in &bindings.by_key {
        if !raw.held.get(&ik).copied().unwrap_or(false) {
            continue;
        }
        for cmd in cmds {
            let head = cmd.split_whitespace().next().unwrap_or(cmd);
            if let Some(action) = MoveAction::from_binding_name(head) {
                match action {
                    MoveAction::Crouch => frame.crouch = true,
                    MoveAction::Sprint => frame.walk = true,
                    other => {
                        let (axis, sign) = other.axis();
                        add(axis, sign);
                    }
                }
            }
        }
    }

    // Bordas de descida -> execs.
    for &ik in &raw.pressed {
        for cmd in bindings.commands_for(ik) {
            if let Some(c) = command_from_binding(cmd) {
                frame.actions.push(c);
            } else {
                let head = cmd.split_whitespace().next().unwrap_or(cmd);
                if MoveAction::from_binding_name(head).is_none() {
                    frame.console_commands.push(cmd.clone());
                }
            }
        }
    }

    // Roda do mouse vira troca de arma (ja mapeada via bindings acima), mas
    // se nao houver binding explicito usamos o comportamento do UE2.
    if raw.wheel != 0
        && !bindings.binds_command("NextWeapon")
        && !bindings.binds_command("PrevWeapon")
    {
        if raw.wheel > 0 {
            frame.actions.push(Command::NextWeapon);
        } else {
            frame.actions.push(Command::PrevWeapon);
        }
    }

    // Mouse cru -> aMouseX/aMouseY.
    let (mx, my) = mouse.mouse_delta(raw.mouse_dx, raw.mouse_dy);
    frame.mouse_x += mx;
    frame.mouse_y += my;

    frame
}

/// Nome do `User.ini` para um `EInputKey` (sem o prefixo `IK_`).
pub fn einput_non_ik_name(ik: u8) -> Option<String> {
    let full = einput_name(ik)?;
    Some(full.strip_prefix("IK_").unwrap_or(full).to_string())
}

/// `EInputKey` a partir do nome usado no `User.ini` (`"Space"`, `"LeftMouse"`).
pub fn key_name_to_einput(key: &str) -> Option<u8> {
    let k = key.trim();
    if k.is_empty() {
        return None;
    }
    if let Some(code) = einput_code(k) {
        return Some(code);
    }
    einput_code(&format!("IK_{k}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase07_bindings() -> UserBindings {
        let mut b = UserBindings::new();
        b.apply_phase07_defaults();
        b
    }

    #[test]
    fn einput_table_matches_the_fork_enum() {
        assert_eq!(EINPUT_KEYS.len(), 254);
        assert_eq!(EINPUT_KEYS[0], "IK_None");
        assert_eq!(einput_code("IK_LeftMouse"), Some(1));
        assert_eq!(einput_code("IK_W"), Some(87));
        assert_eq!(einput_code("IK_Escape"), Some(27));
        assert_eq!(einput_code("IK_Space"), Some(32));
        assert_eq!(einput_code("IK_LControl"), Some(162));
        assert_eq!(einput_code("IK_MouseWheelUp"), Some(236));
        assert_eq!(einput_code("IK_OEMClear"), Some(253));
        // `IK_Keyboard` nao existe.
        assert_eq!(einput_code("IK_Nope"), None);
    }

    #[test]
    fn physical_codes_are_layout_independent() {
        // O mesmo `KeyboardEvent.code` chega em teclados AZERTY/ABNT2/Dvorak.
        assert_eq!(code_to_einput("KeyW"), Some(87));
        assert_eq!(code_to_einput("KeyA"), Some(65));
        assert_eq!(code_to_einput("KeyQ"), Some(81));
        assert_eq!(code_to_einput("Semicolon"), Some(186));
        assert_eq!(code_to_einput("IntlBackslash"), Some(220));
        assert_eq!(code_to_einput("F13"), None);
        // Round-trip das teclas de jogo.
        for code in [
            "KeyW", "KeyA", "KeyS", "KeyD", "Space", "ShiftLeft", "ControlLeft", "KeyE",
            "KeyR", "Escape", "ArrowUp", "F5",
        ] {
            let ik = code_to_einput(code).expect(code);
            let back = einput_to_code(einput_name(ik).unwrap()).expect(code);
            assert_eq!(back, code);
        }
    }

    #[test]
    fn raw_input_tracks_edges_and_does_not_stick() {
        let mut raw = RawInput::default();
        raw.push_key("KeyW", true);
        assert!(raw.is_down("IK_W"));
        assert!(raw.was_pressed("IK_W"));
        raw.end_frame();
        // Segurada: continua down, mas nao ha mais borda.
        assert!(raw.is_down("IK_W"));
        assert!(!raw.was_pressed("IK_W"));
        raw.push_key("KeyW", false);
        assert!(!raw.is_down("IK_W"));
        assert!(raw.was_released("IK_W"));
        // Tecla desconhecida nao faz nada.
        raw.push_key("F13", true);
        assert!(raw.pressed.is_empty());
        raw.clear();
        assert!(!raw.is_down("IK_W"));
    }

    #[test]
    fn defaults_bind_all_phase07_actions() {
        let b = phase07_bindings();
        for cmd in [
            "MoveForward",
            "MoveBackward",
            "StrafeLeft",
            "StrafeRight",
            "Jump",
            "Walking",
            "Duck",
            "Use",
            "Reload",
            "Fire",
            "AltFire",
            "NextWeapon",
            "PrevWeapon",
            "ShowMenu",
        ] {
            assert!(b.binds_command(cmd), "faltou binding para {cmd}");
        }
        assert_eq!(b.commands_for_name("IK_W"), vec!["MoveForward".to_string()]);
        assert_eq!(
            b.commands_for_name("IK_MouseWheelUp"),
            vec!["NextWeapon".to_string()]
        );
    }

    #[test]
    fn defaults_do_not_override_existing_bindings() {
        let mut b = UserBindings::new();
        b.bind_key_name("W", "MoveForward|StrafeLeft|Fire");
        b.apply_phase07_defaults();
        assert_eq!(
            b.commands_for_name("IK_W"),
            vec![
                "MoveForward".to_string(),
                "StrafeLeft".to_string(),
                "Fire".to_string()
            ]
        );
        // Nada foi duplicado no S.
        assert_eq!(b.commands_for_name("IK_S"), vec!["MoveBackward".to_string()]);
    }

    #[test]
    fn ini_roundtrip_preserves_multiple_commands_per_key() {
        let text = "[Engine.Input]\nW=MoveForward|StrafeRight\nSpace=Jump\nE=Use|Fire\n";
        let b = UserBindings::from_ini_text(text);
        assert_eq!(
            b.commands_for_name("W"),
            vec!["MoveForward".to_string(), "StrafeRight".to_string()]
        );
        assert_eq!(b.commands_for_name("IK_E"), vec!["Use", "Fire"]);
        let out = b.to_ini_section();
        let b2 = UserBindings::from_ini_text(&out);
        assert_eq!(b, b2);
        // Secao errada e ignorada.
        let other = UserBindings::from_ini_text("[Outra]\nW=Jump\n");
        assert!(other.by_key.is_empty());
    }

    #[test]
    fn held_keys_feed_player_input_axes() {
        let bindings = phase07_bindings();
        let mouse = MouseConfig::default();
        let mut raw = RawInput::default();
        raw.push_key("KeyW", true);
        raw.push_key("KeyD", true);
        let frame = translate_frame(&raw, &bindings, &mouse);
        assert_eq!(frame.base_y, 1.0);
        assert_eq!(frame.strafe, 1.0);
        assert_eq!(frame.turn, 0.0);
        assert!(frame.is_moving());
        // Opostos se cancelam.
        raw.push_key("KeyS", true);
        let frame = translate_frame(&raw, &bindings, &mouse);
        assert_eq!(frame.base_y, 0.0);
        assert_eq!(frame.strafe, 1.0);
    }

    #[test]
    fn discrete_actions_fire_on_the_edge_only() {
        let bindings = phase07_bindings();
        let mouse = MouseConfig::default();
        let mut raw = RawInput::default();
        raw.push_key("Space", true);
        let frame = translate_frame(&raw, &bindings, &mouse);
        assert_eq!(frame.actions, vec![Command::Jump]);
        raw.end_frame();
        // Segurando espaco nao re-dispara o Jump.
        let frame = translate_frame(&raw, &bindings, &mouse);
        assert!(frame.actions.is_empty());
    }

    #[test]
    fn shift_and_ctrl_map_to_walk_and_crouch_flags() {
        let bindings = phase07_bindings();
        let mouse = MouseConfig::default();
        let mut raw = RawInput::default();
        raw.push_key("ShiftLeft", true);
        raw.push_key("ControlLeft", true);
        let frame = translate_frame(&raw, &bindings, &mouse);
        assert!(frame.walk);
        assert!(frame.crouch);
    }

    #[test]
    fn mouse_delta_applies_sensitivity_and_inversion() {
        let mouse = MouseConfig {
            sensitivity: 2.0,
            invert_y: false,
            scale: 1.0,
        };
        assert_eq!(mouse.mouse_delta(10.0, 5.0), (20.0, 10.0));
        let inv = MouseConfig {
            invert_y: true,
            ..mouse
        };
        assert_eq!(inv.mouse_delta(10.0, 5.0), (20.0, -10.0));
        // Sensibilidade invalida volta para 1.
        let bad = MouseConfig {
            sensitivity: -3.0,
            ..MouseConfig::default()
        };
        assert_eq!(bad.mouse_delta(4.0, 4.0), (4.0, 4.0));
    }

    #[test]
    fn mouse_config_reads_ini() {
        let text = "[Engine.PlayerInput]\nMouseSensitivity=2.500000\nbInvertMouse=True\n";
        let cfg = MouseConfig::from_bindings_text(text);
        assert_eq!(cfg.sensitivity, 2.5);
        assert!(cfg.invert_y);
    }

    #[test]
    fn wheel_switches_weapons_even_without_bindings() {
        let bindings = UserBindings::new();
        let mouse = MouseConfig::default();
        let mut raw = RawInput::default();
        raw.push_wheel(1);
        let frame = translate_frame(&raw, &bindings, &mouse);
        assert_eq!(frame.actions, vec![Command::NextWeapon]);
        raw.push_wheel(-3);
        let frame = translate_frame(&raw, &bindings, &mouse);
        assert!(frame.actions.contains(&Command::PrevWeapon));
    }

    #[test]
    fn unknown_execs_are_forwarded_to_the_console() {
        let mut bindings = UserBindings::new();
        bindings.bind_key_name("G", "MiddleFinger");
        let mut raw = RawInput::default();
        raw.push_key("KeyG", true);
        let frame = translate_frame(&raw, &bindings, &MouseConfig::default());
        assert_eq!(frame.console_commands, vec!["MiddleFinger".to_string()]);
    }

    #[test]
    fn generated_user_ini_can_be_reparsed() {
        let mut b = UserBindings::new();
        b.apply_phase07_defaults();
        let ini = b.to_user_ini("[DefaultPlayer]\nName=Dude\n");
        assert!(ini.contains("[Engine.Input]"));
        let reparsed = UserBindings::from_ini_text(&ini);
        assert_eq!(reparsed, b);
    }

    #[test]
    fn key_name_without_ik_prefix_resolves() {
        assert_eq!(key_name_to_einput("Space"), Some(32));
        assert_eq!(key_name_to_einput("IK_Space"), Some(32));
        assert_eq!(key_name_to_einput("LeftMouse"), Some(1));
        assert_eq!(key_name_to_einput(""), None);
        assert_eq!(einput_non_ik_name(32).as_deref(), Some("Space"));
    }
}
