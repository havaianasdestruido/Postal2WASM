//! Injecao de entrada no `PlayerInput`/`PlayerController` da VM (Fase 07).
//!
//! O motor UE2 original tem a funcao nativa `PlayerInput.PlayerInput(float)`
//! (em C++), que converte `aBaseX/aBaseY`, `aMouseX/aMouseY` e `bRun/bDuck`
//! em `aForward/aStrafe/aTurn/aLookUp` e chama `HandleWalking()`. No runtime
//! WASM essa funcao nao existe, entao o equivalente em Rust puro esta aqui e
//! e injetado **antes** de cada `PlayerTick`:
//!
//! ```text
//! InputKey (down/up)  ──► [Engine.Input] ──► GameAction
//!                                               │
//!   teclas de movimento ──► aBaseY/aBaseX/Bitmask │
//!   mouse (movementX/Y) ──► aMouseX/aMouseY       ├──► vm.set_object_property(...)
//!   Shift/Ctrl/Espaco   ──► bRun/bDuck/bPressedJump
//!   Fire/Use/Reload/... ──► exec function (call_function_with_vfs)
//! ```
//!
//! A traducao dos eixos segue o `PlayerInput.PlayerInput(DeltaTime)` do fork
//! (ver `/tmp/p2script/Engine/Classes/PlayerInput.uc`):
//!
//! ```text
//! FOVScale   = DesiredFOV * 0.01111
//! MouseScale = MouseSensitivity * FOVScale
//! aMouseX    = SmoothMouse(aMouseX * MouseScale, dt, bXAxis)
//! aStrafe   += aBaseX + aMouseX     (se bStrafe != 0)
//! aTurn     += aBaseX*FOVScale + aMouseX
//! aLookUp   += aMouseY * (bInvertMouse ? -1 : 1)
//! aForward  += aBaseY
//! ```
//!
//! Nada aqui toca no DOM: [`InputSource`] e abastecido pelo `app.rs` no
//! navegador e pelos testes no host.

use std::collections::BTreeSet;

use crate::input::bindings::{GameAction, KeyBindings, MouseConfig};
use crate::input::browser::{InputEvent, MouseLook};
use crate::input::keys::{InputKey, key_code_to_input_key};
use crate::vm::value::UValue;
use crate::vm::VirtualMachine;

/// Bits do `bRun`/`bDuck`/`bPressedJump` no protocolo `ServerMove` do UE2
/// (`OldAccel & 64` = `bRun`, `& 32` = `bDuck`, `& 16` = salto pendente).
pub const ACCEL_BIT_RUN: u8 = 64;
pub const ACCEL_BIT_DUCK: u8 = 32;
pub const ACCEL_BIT_JUMP: u8 = 16;

/// Limite de `aBaseX/aBaseY` do UE2 (`MaxAxes`): o engine satura em ±1.0 via
/// `bStrafe`/`bSnapLevel`, mas `aBase*` e float livre — mantemos ±1.
pub const MAX_AXIS: f32 = 1.0;

/// Teto dos eixos derivados do mouse (`aTurn`/`aLookUp`/strafe). Ver
/// [`clamp_look_axis`]: o valor e uma taxa em pixels por tick.
pub const MAX_LOOK_AXIS: f32 = 4096.0;

/// Acumuladores do objeto `PlayerInput` (mais os flags `bRun/bDuck`).
///
/// Eles espelham exatamente as propriedades do `PlayerInput` do fork; a
/// **Fase 07** escreve nelas e a VM consome no `PlayerTick`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlayerInputState {
    /// `aBaseX` (mouse/eixo lateral ja multiplicado no `PlayerInput`).
    pub a_base_x: f32,
    /// `aBaseY` (frente/tras).
    pub a_base_y: f32,
    /// `aBaseZ` (subir/descer).
    pub a_base_z: f32,
    /// `aMouseX` cru do frame (pixels de `movementX`).
    pub a_mouse_x: f32,
    /// `aMouseY` cru do frame (pixels de `movementY`).
    pub a_mouse_y: f32,
    /// `aForward` (ja processado pelo `PlayerInput`; o `PlayerMove` usa).
    pub a_forward: f32,
    /// `aStrafe`.
    pub a_strafe: f32,
    /// `aTurn` (yaw por teclado/mouse).
    pub a_turn: f32,
    /// `aLookUp` (pitch).
    pub a_look_up: f32,
    /// `aUp` (escada/agua).
    pub a_up: f32,
    /// `bRun` do `Controller` (no UE2 significa **andar**, nao correr).
    pub b_run: bool,
    /// `bDuck`.
    pub b_duck: bool,
    /// `bPressedJump` (borda).
    pub b_pressed_jump: bool,
    /// `bStrafe` (o fork usa `bStrafe != 0` para `aBaseX` ir para `aStrafe`).
    pub b_strafe: bool,
    /// `bLook` (`bAlwaysMouseLook` no INI).
    pub b_look: bool,
}

impl PlayerInputState {
    /// Bitmask de `Acceleration` do `ServerMove` (compativel com o protocolo).
    pub fn accel_bitmask(&self) -> u8 {
        let mut bits = 0;
        if self.b_run {
            bits |= ACCEL_BIT_RUN;
        }
        if self.b_duck {
            bits |= ACCEL_BIT_DUCK;
        }
        if self.b_pressed_jump {
            bits |= ACCEL_BIT_JUMP;
        }
        bits
    }

    /// Zera os acumuladores de um frame (as teclas seguradas continuam nos
    /// flags, mas o movimento ja foi consumido).
    pub fn clear_accumulators(&mut self) {
        self.a_base_x = 0.0;
        self.a_base_y = 0.0;
        self.a_base_z = 0.0;
        self.a_mouse_x = 0.0;
        self.a_mouse_y = 0.0;
        self.a_forward = 0.0;
        self.a_strafe = 0.0;
        self.a_turn = 0.0;
        self.a_look_up = 0.0;
        self.a_up = 0.0;
        self.b_pressed_jump = false;
    }
}

/// Resultado do `PlayerInput.PlayerInput(dt)` em Rust (ver docs do modulo).
///
/// E o mesmo calculo do `.uc`, incluindo o `SmoothMouse` do
/// `MouseConfig` (damping/smoothing).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ProcessedInput {
    pub a_forward: f32,
    pub a_strafe: f32,
    pub a_turn: f32,
    pub a_look_up: f32,
    pub a_up: f32,
    pub b_run: bool,
    pub b_duck: bool,
}

/// Aplica o `PlayerInput.PlayerInput(DeltaTime)` do fork em Rust puro.
///
/// `desired_fov` e o `DesiredFOV` do controller (90 padrao) e `look` traz os
/// deltas de mouse crus do frame; `mouse` aplica sensibilidade/inversao.
pub fn process_player_input(
    raw: &mut PlayerInputState,
    look: (f32, f32),
    mouse: &MouseConfig,
    desired_fov: f32,
    b_strafe: bool,
    dt: f32,
) -> ProcessedInput {
    let dt = if dt.is_finite() && dt > 0.0 {
        dt.min(0.1)
    } else {
        0.0
    };
    let fov = if desired_fov.is_finite() && desired_fov > 1.0 {
        desired_fov
    } else {
        90.0
    };
    let fov_scale = fov * 0.01111;
    let mouse_scale = mouse.effective_sensitivity() * fov_scale;

    raw.a_mouse_x = look.0;
    raw.a_mouse_y = look.1;
    raw.b_strafe = b_strafe;

    // `aMouseX = SmoothMouse(aMouseX*MouseScale, dt, bXAxis)` — o damping e o
    // mesmo `MouseDampingMode` do INI; aqui em versao pura (sem estado entre
    // frames, o smoothing forte fica no `MouseLook` do navegador).
    let scaled_x = raw.a_mouse_x * mouse_scale;
    let scaled_y = raw.a_mouse_y * mouse_scale;
    // `MouseConfig::apply` ja aplica `bInvertMouse`, o FOV/ADS e o
    // `MouseDampingMode` (suavizacao exponencial do INI).
    let (smooth_x, smooth_y) = mouse.apply(scaled_x, scaled_y, fov, false);
    let _ = dt;

    // `bStrafe` do UE2: `aStrafe += aBaseX + aMouseX`; senao
    // `aTurn += aBaseX*FOVScale + aMouseX`. **Nao** acumula no campo do
    // `PlayerInput` entre frames: o `.uc` reescreve `aTurn`/`aStrafe` todo
    // tick (so o `aMouseX` cru e consumido uma vez), senao a mira giraria
    // para sempre depois de um unico movimento de mouse.
    let mut turn = raw.a_base_x * fov_scale + smooth_x;
    let mut strafe = raw.a_strafe;
    if b_strafe {
        strafe += raw.a_base_x + smooth_x;
        turn = 0.0;
    }
    // `aBaseX/Y` **nao** sao zerados aqui: o `begin_tick` os recalcula das
    // teclas seguradas todo tick, e mante-los deixa `process` idempotente
    // (util em testes e no caminho `?debug` que processa duas vezes).

    // `aLookUp = aMouseY` (invertido por `bInvertMouse`) com o `bLook` do
    // controller; o `aUp` e o eixo vertical de escada/agua (`aBaseZ`).
    let look_up = smooth_y;
    // `aForward = aBaseY` — o eixo e recalculado todo tick a partir das
    // teclas seguradas (ver `InputSource::begin_tick`).
    let forward = raw.a_base_y;

    // `bFreeLook`: eixo Y do teclado vira olhar vertical.
    let up = raw.a_up + raw.a_base_z;

    let out = ProcessedInput {
        a_forward: clamp_axis(forward),
        // O strafe pode vir do mouse (`aMouseX`), entao usa o limite de olhar.
        a_strafe: clamp_look_axis(strafe),
        a_turn: clamp_look_axis(turn),
        a_look_up: clamp_look_axis(look_up),
        a_up: clamp_axis(up),
        b_run: raw.b_run,
        b_duck: raw.b_duck,
    };
    // Persiste o ultimo resultado (espelho fiel do objeto `PlayerInput` da VM
    // — o `inject_into_vm` escreve estes valores no controller).
    raw.a_forward = out.a_forward;
    raw.a_strafe = out.a_strafe;
    raw.a_turn = out.a_turn;
    raw.a_look_up = out.a_look_up;
    raw.a_up = out.a_up;
    out
}

/// Satura um eixo de movimento de teclado (`aForward`/`aStrafe`/`aUp`).
///
/// Estes vem do `aBaseX/Y/Z`, que o UE2 mantem em `-1..1`: um W+D nao vale 2.
fn clamp_axis(v: f32) -> f32 {
    if !v.is_finite() {
        0.0
    } else {
        v.clamp(-MAX_AXIS, MAX_AXIS)
    }
}

/// Satura um eixo **derivado do mouse** (`aTurn`/`aLookUp`/strafe).
///
/// No UE2 `aTurn += aMouseX * MouseScale`: o valor e uma taxa em "pixels de
/// janela por tick", nao um eixo unitario, entao pode passar de 1 com
/// facilidade (um flick de 400 px com `MouseScale` 1 vale ~400). O limite
/// existe so para conter um `movementX` absurdo (deltas de 32767 no Chrome
/// quando o cursor bate na borda), nao para normalizar.
fn clamp_look_axis(v: f32) -> f32 {
    if !v.is_finite() {
        0.0
    } else {
        v.clamp(-MAX_LOOK_AXIS, MAX_LOOK_AXIS)
    }
}

/// Acoes `exec` disparadas por borda de descida (para a VM chamar a funcao).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecRequest {
    /// Chamar `fn_name` no `PlayerController` (ex.: `Fire`, `Jump`, `Use`).
    Call(String),
    /// Comando de console (`Exec` do INI).
    Console(String),
}

/// Estado de entrada do runtime (teclas seguradas + bordas do frame).
///
/// E a ponte entre os eventos crus do navegador ([`InputEvent`]) e a VM.
#[derive(Debug, Clone)]
pub struct InputSource {
    pub bindings: KeyBindings,
    pub mouse: MouseConfig,
    /// Teclas fisicamente pressionadas (`InputKey`), para `keyup` tardio nao
    /// apagar uma tecla re-pressionada.
    held_keys: BTreeSet<InputKey>,
    /// Acoes seguradas (derivadas das teclas).
    held_actions: BTreeSet<GameAction>,
    /// Botoes do mouse pressionados (mesma logica das teclas).
    held_mouse: BTreeSet<u8>,
    /// Fila de eventos pendentes (o app drena no tick).
    queue: Vec<InputEvent>,
    /// Deltas de mouse acumulados desde o ultimo tick.
    look: MouseLook,
    /// Acoes que dispararam neste frame (borda).
    pressed_this_frame: Vec<GameAction>,
    /// Estado injetado no `PlayerInput`.
    pub state: PlayerInputState,
    /// `DesiredFOV` do controller (90 no fork).
    pub desired_fov: f32,
    /// `bAlwaysMouseLook` do INI.
    pub always_mouse_look: bool,
    /// Uma tecla de strafe foi pressionada **entre** ticks (o eixo `bStrafe`
    /// acompanha o mouse mesmo antes do proximo `begin_tick`).
    strafe_mouse: bool,
    /// `true` quando o menu/console esta aberto (entrada vai para a UI).
    ui_open: bool,
}

impl Default for InputSource {
    fn default() -> Self {
        Self {
            bindings: KeyBindings::default_game(),
            mouse: MouseConfig::default(),
            held_keys: BTreeSet::new(),
            held_actions: BTreeSet::new(),
            held_mouse: BTreeSet::new(),
            queue: Vec::new(),
            look: MouseLook::new(),
            pressed_this_frame: Vec::new(),
            state: PlayerInputState {
                b_look: true,
                ..PlayerInputState::default()
            },
            desired_fov: 90.0,
            always_mouse_look: true,
            strafe_mouse: false,
            ui_open: false,
        }
    }
}

impl InputSource {
    /// Cria com os binds padrao WASD da fase.
    pub fn new() -> Self {
        Self::default()
    }

    /// Aplica vols./sensibilidade do `User.ini`.
    pub fn apply_user_ini(&mut self, sections: &[(String, Vec<(String, String)>)]) {
        for (section, entries) in sections {
            let pairs: Vec<(&str, &str)> = entries
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            if section.eq_ignore_ascii_case("Engine.Input") {
                self.bindings.apply_ini_section(pairs);
            } else if section.eq_ignore_ascii_case("Engine.PlayerController")
                || section.eq_ignore_ascii_case("Engine.PlayerInput")
            {
                // Sensibilidade/inversao/smoothing e `bAlwaysMouseLook`.
                self.mouse.apply_ini(pairs.iter().copied());
                for (key, value) in &pairs {
                    let on = value.eq_ignore_ascii_case("true") || value.trim() == "1";
                    if key.eq_ignore_ascii_case("bAlwaysMouseLook") {
                        self.always_mouse_look = on;
                        self.state.b_look = on;
                    }
                }
            }
        }
    }

    /// Empilha um evento cru do navegador.
    pub fn push(&mut self, event: InputEvent) {
        if self.queue.len() < 512 {
            self.queue.push(event);
        }
    }

    /// Conveniencia: tecla por `KeyboardEvent.code`.
    pub fn push_key_code(&mut self, code: &str, pressed: bool) {
        if let Some(key) = key_code_to_input_key(code) {
            self.push(InputEvent::Key {
                key,
                pressed,
                repeat: false,
            });
        }
    }

    /// Acumula o delta de mouse do frame (pixels de `movementX/Y`).
    pub fn add_look(&mut self, dx: f64, dy: f64) {
        self.look.add(dx, dy);
    }

    /// Acumula a roda (`NextWeapon`/`PrevWeapon`), em notches.
    pub fn add_wheel(&mut self, delta: f32) {
        self.look.add_wheel(delta);
    }

    /// Roda pendente sem consumir (em notches), para HUD/testes.
    pub fn pending_wheel(&self) -> f32 {
        self.look.pending_wheel()
    }

    /// Abre/fecha a entrada de UI (menu/console): o jogador para de andar.
    pub fn set_ui_open(&mut self, open: bool) {
        if open == self.ui_open {
            return;
        }
        self.ui_open = open;
        if open {
            self.release_all();
        }
    }

    pub fn ui_open(&self) -> bool {
        self.ui_open
    }

    /// Solta todas as teclas (perda de foco/pointer lock/pausa).
    pub fn release_all(&mut self) {
        self.held_keys.clear();
        self.held_actions.clear();
        self.held_mouse.clear();
        self.look.clear();
        self.state.clear_accumulators();
    }

    /// `true` quando a acao esta pressionada agora.
    pub fn held(&self, action: &GameAction) -> bool {
        self.held_actions.contains(action)
    }

    /// `true` quando a acao foi pressionada **neste** tick (borda de descida).
    ///
    /// O `PlayerSession` usa isso para separar `Fire` (automatico, enquanto
    /// `held`) de `bFireOnRelease`/semi-auto (so na borda).
    pub fn pressed_this_tick(&self, action: &GameAction) -> bool {
        self.pressed_this_frame.contains(action)
    }

    /// Teclas seguradas (debug/HUD).
    pub fn held_key_count(&self) -> usize {
        self.held_keys.len()
    }

    /// Processa a fila e devolve as acoes `exec` que devem ir para a VM
    /// neste tick (bordas de descida).
    pub fn begin_tick(&mut self) -> Vec<ExecRequest> {
        let events = std::mem::take(&mut self.queue);
        self.pressed_this_frame.clear();
        let mut execs = Vec::new();
        for event in events {
            match event {
                InputEvent::Key {
                    key,
                    pressed: true,
                    repeat,
                } => {
                    if repeat {
                        // Repeticao automatica do navegador nao re-dispara
                        // `exec` nem bordas (o estado segurado ja conta).
                        continue;
                    }
                    if !self.held_keys.insert(key) {
                        continue;
                    }
                    // Copia a lista: `press_action` empresta `&mut self`.
                    let actions = self.bindings.actions_for(key).to_vec();
                    for action in &actions {
                        self.press_action(action, &mut execs);
                    }
                }
                InputEvent::Key {
                    key,
                    pressed: false,
                    ..
                } => {
                    if !self.held_keys.remove(&key) {
                        continue;
                    }
                    let actions = self.bindings.actions_for(key).to_vec();
                    for action in &actions {
                        self.release_action(action);
                    }
                }
                InputEvent::Mouse {
                    button,
                    pressed: true,
                } => {
                    let code = button.input_key().value();
                    if !self.held_mouse.insert(code) {
                        continue;
                    }
                    let actions = self.bindings.actions_for(button.input_key()).to_vec();
                    for action in &actions {
                        self.press_action(action, &mut execs);
                    }
                }
                InputEvent::Mouse {
                    button,
                    pressed: false,
                } => {
                    let code = button.input_key().value();
                    if !self.held_mouse.remove(&code) {
                        continue;
                    }
                    let actions = self.bindings.actions_for(button.input_key()).to_vec();
                    for action in &actions {
                        self.release_action(action);
                    }
                }
                InputEvent::Wheel { delta } => self.look.add_wheel(delta),
                InputEvent::FocusLost => self.release_all(),
            }
        }

        // Roda acumulada (dois `add_wheel` no mesmo frame = uma troca).
        let wheel = self.look.take_wheel();
        if wheel != 0 {
            // `deltaY > 0` (roda para baixo) = proxima arma, como no UE2.
            let action = if wheel > 0 {
                GameAction::NextWeapon
            } else {
                GameAction::PrevWeapon
            };
            self.press_action(&action, &mut execs);
            self.release_action(&action);
        }

        // Eixos das teclas seguradas -> `aBaseY`/`aBaseX`/`aBaseZ`.
        let mut base_y = 0.0;
        let mut base_x = 0.0;
        let mut strafing = false;
        for action in self.held_actions.clone() {
            match action {
                GameAction::MoveForward => base_y += 1.0,
                GameAction::MoveBackward => base_y -= 1.0,
                GameAction::StrafeLeft => {
                    base_x += 1.0;
                    strafing = true;
                }
                GameAction::StrafeRight => {
                    base_x -= 1.0;
                    strafing = true;
                }
                _ => {}
            }
        }
        self.state.a_base_x = clamp_axis(base_x);
        self.state.a_base_y = clamp_axis(base_y);
        self.state.b_strafe = strafing;
        self.strafe_mouse = strafing;
        self.state.b_run = self.held_actions.contains(&GameAction::Walking)
            || !self.held_actions.contains(&GameAction::Run);
        self.state.b_duck = self.held_actions.contains(&GameAction::Duck)
            || self.held_actions.contains(&GameAction::ToggleDuck);
        if self.ui_open {
            // Menu aberto: nenhum movimento vai para o jogo.
            self.state.a_base_x = 0.0;
            self.state.a_base_y = 0.0;
            self.state.b_run = true;
            self.state.b_duck = false;
        }
        execs
    }

    /// Consome o olhar acumulado e roda o `PlayerInput.PlayerInput(dt)`.
    ///
    /// Devolve o resultado ja pronto para [`inject_into_vm`].
    pub fn process(&mut self, dt: f32) -> ProcessedInput {
        let look = self.look.take();
        // `bStrafe` deste tick vem das teclas seguradas agora (o `begin_tick`
        // recalcula `aBaseX` e o flag juntos). O `InputEvent::Mouse` tambem
        // pode marcar strafe, por isso o OU.
        let strafe = self.state.b_strafe || self.strafe_mouse;
        let mut out = process_player_input(
            &mut self.state,
            look,
            &self.mouse,
            self.desired_fov,
            strafe,
            dt,
        );
        if !self.always_mouse_look {
            // Sem `bAlwaysMouseLook`, o mouse nao altera o pitch.
            out.a_look_up = 0.0;
            self.state.a_look_up = 0.0;
        }
        out
    }

    fn press_action(&mut self, action: &GameAction, execs: &mut Vec<ExecRequest>) {
        // Mantem `held_actions` como conjunto de acoes ativas (borda = inseriu).
        let was_held = !self.held_actions.insert(action.clone());
        if was_held {
            return;
        }
        self.pressed_this_frame.push(action.clone());
        if let GameAction::Exec(command) = action {
            execs.push(ExecRequest::Console(command.clone()));
            return;
        }
        if action.is_exec() {
            execs.push(ExecRequest::Call(action.command().to_string()));
        }
        match action {
            GameAction::Jump => self.state.b_pressed_jump = true,
            _ => {}
        }
    }

    fn release_action(&mut self, action: &GameAction) {
        self.held_actions.remove(action);
        if matches!(action, GameAction::Jump) {
            self.state.b_pressed_jump = false;
        }
    }
}

/// Escreve as propriedades do `PlayerInput`/`Controller` na VM.
///
/// As propriedades sao escritas **somente se o objeto declarar** o campo
/// (mapas/stubs parciais nao entram em panico); devolve quantas foram
/// aplicadas.
pub fn inject_into_vm(
    vm: &mut VirtualMachine,
    controller: crate::vm::value::ObjectId,
    input: &InputSource,
    processed: ProcessedInput,
) -> u32 {
    if controller.is_none() {
        return 0;
    }
    let player_input = vm
        .get_object_property(controller, "PlayerInput")
        .map(|v| v.as_object())
        .filter(|id| !id.is_none());

    // Valores a escrever: (alvo, nome, valor). Separar a coleta da escrita
    // evita conflito de borrow entre `vm` e os acessores.
    let mut writes: Vec<(crate::vm::value::ObjectId, &'static str, UValue)> = Vec::new();
    for (name, value) in [
        ("aBaseX", input.state.a_base_x),
        ("aBaseY", input.state.a_base_y),
        ("aBaseZ", input.state.a_base_z),
        ("aMouseX", input.state.a_mouse_x),
        ("aMouseY", input.state.a_mouse_y),
        ("aForward", processed.a_forward),
        ("aStrafe", processed.a_strafe),
        ("aTurn", processed.a_turn),
        ("aLookUp", processed.a_look_up),
        ("aUp", processed.a_up),
    ] {
        writes.push((controller, name, UValue::Float(value)));
    }
    // Flags do `Controller` (`bRun`/`bDuck`/`bPressedJump`).
    writes.push((controller, "bRun", UValue::Bool(processed.b_run)));
    writes.push((controller, "bDuck", UValue::Bool(processed.b_duck)));
    writes.push((
        controller,
        "bPressedJump",
        UValue::Bool(input.state.b_pressed_jump),
    ));
    // `PlayerInput` e o dono dos acumuladores crus (recebe os mesmos valores).
    if let Some(player_input) = player_input {
        for (name, value) in [
            ("aBaseX", input.state.a_base_x),
            ("aBaseY", input.state.a_base_y),
            ("aBaseZ", input.state.a_base_z),
            ("aMouseX", input.state.a_mouse_x),
            ("aMouseY", input.state.a_mouse_y),
        ] {
            writes.push((player_input, name, UValue::Float(value)));
        }
    }

    let mut written = 0u32;
    for (target, name, value) in writes {
        // `object_declares_property`/`get_object_property` evitam criar
        // campos que a classe nao tem (ex.: stub sem `aTurn`).
        let declared = vm.object_declares_property(target, name)
            || vm.get_object_property(target, name).is_some();
        if declared {
            vm.set_object_property(target, name, value);
            written += 1;
        }
    }
    written
}

/// Aplica um `bPressedJump` de um unico frame (usado pelo app quando o
/// jogador aperta `Space` e o tick seguinte ja limpa a borda).
pub fn take_jump_edge(input: &mut InputSource) -> bool {
    let jump = input.state.b_pressed_jump;
    input.state.b_pressed_jump = false;
    jump
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::browser::MouseButton;

    fn src() -> InputSource {
        let mut s = InputSource::new();
        s.mouse = MouseConfig {
            sensitivity: 1.0,
            smoothing_strength: 0.0,
            damping_mode: 0,
            ..MouseConfig::default()
        };
        s
    }

    #[test]
    fn default_binds_move_with_wasd() {
        let mut s = src();
        s.push_key_code("KeyW", true);
        s.begin_tick();
        assert_eq!(s.state.a_base_y, 1.0);
        assert!(s.held(&GameAction::MoveForward));
        s.push_key_code("KeyW", false);
        s.begin_tick();
        assert_eq!(s.state.a_base_y, 0.0);
        assert!(!s.held(&GameAction::MoveForward));
    }

    #[test]
    fn opposite_keys_cancel() {
        let mut s = src();
        s.push_key_code("KeyW", true);
        s.push_key_code("KeyS", true);
        s.begin_tick();
        assert_eq!(s.state.a_base_y, 0.0);
        s.push_key_code("KeyA", true);
        s.begin_tick();
        assert_eq!(s.state.a_base_x, 1.0, "A inclina para a esquerda (+X)");
        assert!(s.state.b_strafe);
    }

    #[test]
    fn space_jump_ctrl_duck_shift_run() {
        let mut s = src();
        s.push_key_code("Space", true);
        let execs = s.begin_tick();
        assert!(s.state.b_pressed_jump, "borda de pulo");
        assert!(execs
            .iter()
            .any(|e| matches!(e, ExecRequest::Call(f) if f == "Jump")));
        // Proximo tick sem tecla: a borda persiste ate ser consumida.
        let execs = s.begin_tick();
        assert!(execs.is_empty());
        assert!(s.state.b_pressed_jump, "o app limpa via take_jump_edge");
        assert!(take_jump_edge(&mut s));

        let mut s = src();
        s.push_key_code("ControlLeft", true);
        s.begin_tick();
        assert!(s.state.b_duck, "Ctrl agacha");
        assert_eq!(s.state.accel_bitmask() & ACCEL_BIT_DUCK, ACCEL_BIT_DUCK);

        let mut s = src();
        s.push_key_code("ShiftLeft", true);
        s.begin_tick();
        assert!(!s.state.b_run, "Shift = correr => bRun (andar) falso");
        s.push_key_code("ShiftLeft", false);
        s.begin_tick();
        assert!(s.state.b_run, "sem Shift o UE2 anda (bRun=1)");
    }

    #[test]
    fn exec_actions_fire_once_per_press() {
        let mut s = src();
        s.push_key_code("KeyE", true);
        let execs = s.begin_tick();
        assert_eq!(
            execs,
            vec![ExecRequest::Call("Use".to_string())],
            "E = Use"
        );
        // Auto-repeat nao redispara.
        s.push_key_code("KeyE", true);
        assert!(s.begin_tick().is_empty());
        s.push_key_code("KeyE", false);
        s.begin_tick();
        s.push_key_code("KeyE", true);
        assert_eq!(s.begin_tick().len(), 1);
    }

    #[test]
    fn reload_and_wheel_and_fire() {
        let mut s = src();
        s.push_key_code("KeyR", true);
        assert!(s
            .begin_tick()
            .iter()
            .any(|e| matches!(e, ExecRequest::Call(f) if f == "Reload")));

        let mut s = src();
        s.push(InputEvent::Mouse {
            button: MouseButton::Left,
            pressed: true,
        });
        let execs = s.begin_tick();
        assert!(execs
            .iter()
            .any(|e| matches!(e, ExecRequest::Call(f) if f == "Fire")));
        assert!(s.held(&GameAction::Fire), "segurar mantem o disparo");
        s.push(InputEvent::Mouse {
            button: MouseButton::Left,
            pressed: false,
        });
        s.begin_tick();
        assert!(!s.held(&GameAction::Fire));

        // Roda para baixo (`deltaY>0`) = proxima arma; para cima = anterior.
        // `MouseLook::add_wheel` guarda o valor em notches, entao 1.0 = 1 passo.
        let mut s = src();
        s.add_wheel(1.0);
        assert_eq!(s.pending_wheel(), 1.0, "roda acumulada");
        let execs = s.begin_tick();
        assert!(execs
            .iter()
            .any(|e| matches!(e, ExecRequest::Call(f) if f == "NextWeapon")));
        let mut s = src();
        s.add_wheel(-1.0);
        assert!(s
            .begin_tick()
            .iter()
            .any(|e| matches!(e, ExecRequest::Call(f) if f == "PrevWeapon")));
    }

    #[test]
    fn mouse_look_scales_with_fov_and_sensitivity() {
        let mut s = src();
        s.desired_fov = 90.0;
        s.add_look(10.0, 0.0);
        let out = s.process(0.016);
        // 10 px * (1.0 * 90 * 0.01111) = ~10.0
        assert!((out.a_turn - 9.999).abs() < 0.5, "{out:?}");
        // O delta do mouse e consumido uma vez: sem novo `mousemove`, o
        // proximo tick nao gira a mira de novo.
        let out2 = s.process(0.016);
        assert_eq!(out2.a_turn, 0.0, "delta consumido");
    }

    #[test]
    fn invert_y_and_smoothing_strength() {
        let mut s = src();
        s.mouse.invert_y = true;
        s.add_look(0.0, 10.0);
        let out = s.process(0.016);
        assert!(out.a_look_up < 0.0, "invertido desce: {out:?}");
        s.mouse.invert_y = false;
        s.add_look(0.0, 10.0);
        let out = s.process(0.016);
        assert!(out.a_look_up > 0.0 || out.a_look_up == 0.0);
    }

    #[test]
    fn strafe_mode_sends_mouse_x_to_strafe() {
        let mut s = src();
        // Segurando A (strafe) o mouse X vira strafe, nao turn.
        s.push_key_code("KeyA", true);
        s.begin_tick();
        s.add_look(20.0, 0.0);
        let out = s.process(0.016);
        assert!(out.a_strafe.abs() > 1.0, "{out:?}");
        assert_eq!(out.a_turn, 0.0);
    }

    #[test]
    fn ui_open_blocks_movement_and_releases_keys() {
        let mut s = src();
        s.push_key_code("KeyW", true);
        s.begin_tick();
        assert_eq!(s.state.a_base_y, 1.0);
        s.set_ui_open(true);
        assert_eq!(s.held_key_count(), 0);
        s.begin_tick();
        assert_eq!(s.state.a_base_y, 0.0);
        let out = s.process(0.016);
        assert_eq!(out.a_forward, 0.0);
        s.set_ui_open(false);
    }

    #[test]
    fn blocked_keys_do_not_leak_into_movement() {
        let mut s = src();
        // Teclas sem bind de movimento nao mexem nos eixos (`ArrowLeft` tem
        // bind de strafe de proposito, por isso nao entra na lista).
        for code in ["KeyZ", "F5", "Tab", "KeyP"] {
            s.push_key_code(code, true);
        }
        s.begin_tick();
        assert_eq!(s.state.a_base_x, 0.0);
        assert_eq!(s.state.a_base_y, 0.0);
        assert_eq!(s.state.b_pressed_jump, false);
    }

    #[test]
    fn process_is_safe_with_bad_input() {
        let mut s = src();
        s.add_look(f64::NAN, f64::INFINITY);
        let out = s.process(-1.0);
        assert!(out.a_forward.is_finite());
        assert!(out.a_turn.is_finite());
        s.state.a_base_y = f32::INFINITY;
        let out = s.process(0.016);
        assert!(out.a_forward.is_finite());
    }

    #[test]
    fn ini_overrides_default_binds() {
        let mut s = src();
        s.apply_user_ini(&[(
            "Engine.Input".to_string(),
            vec![("Up".to_string(), "MoveForward".to_string())],
        )]);
        s.push_key_code("ArrowUp", true);
        s.begin_tick();
        assert_eq!(s.state.a_base_y, 1.0, "INI adiciona ArrowUp");
    }

    #[test]
    fn accel_bitmask_matches_ue2_protocol() {
        let mut st = PlayerInputState::default();
        assert_eq!(st.accel_bitmask(), 0);
        st.b_run = true;
        st.b_duck = true;
        st.b_pressed_jump = true;
        assert_eq!(st.accel_bitmask(), 64 | 32 | 16);
    }
}
