//! Ponte de entrada para o UnrealScript (Fase 07).
//!
//! O C++ do UE2 fazia tres coisas ao receber um evento de teclado:
//!
//! 1. atualizava as propriedades de eixo do `PlayerInput`
//!    (`aBaseX`/`aBaseY`/`aStrafe`/`aForward`/`aUp`/`aLookUp`/`aTurn`/
//!    `aMouseX`/`aMouseY`);
//! 2. executava `exec` para bindings nao-eixo (`Jump`, `Fire`, `Use`, ...);
//! 3. chamava `PlayerInput.PlayerInput(DeltaTime)` (o proprio `PlayerTick` do
//!    `PlayerController` faz isso — ver `Engine/Classes/PlayerController.uc`).
//!
//! Este modulo reproduz (1) e (2) na [`VirtualMachine`], deixando (3) para o
//! `tick()` da VM. Assim, quando a Phase 08 carregar um mapa de verdade, o
//! `PlayerController` do fork ja recebe entrada sem nenhuma alteracao nos
//! scripts.

use crate::input::{Command, PlayerInputFrame};
use crate::vfs::Vfs;
use crate::vm::value::{ObjectId, UValue};
use crate::vm::VirtualMachine;

/// Resultado da injecao de um frame de entrada na VM.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputInjectionReport {
    /// `true` quando havia um `PlayerController` local para receber.
    pub had_controller: bool,
    /// `true` quando o `PlayerInput` (objeto `within`) foi encontrado.
    pub had_player_input: bool,
    /// Propriedades de eixo efetivamente escritas.
    pub axes_written: Vec<&'static str>,
    /// `exec` disparados com sucesso.
    pub execs: Vec<String>,
    /// `exec` que nao encontraram funcao (normal em classes sem o exec).
    pub missing_execs: Vec<String>,
    /// Comandos de console crus executados (bindings nao reconhecidos).
    pub console_commands: Vec<String>,
}

impl InputInjectionReport {
    /// `true` quando algo chegou ao UnrealScript.
    pub fn delivered(&self) -> bool {
        self.had_controller && (self.had_player_input || !self.execs.is_empty())
    }
}

/// Propriedades de eixo do `PlayerInput` em ordem (para o INI/relatorios).
pub const AXIS_PROPERTIES: [&str; 9] = [
    "aBaseX", "aBaseY", "aStrafe", "aForward", "aLookUp", "aTurn", "aUp", "aMouseX", "aMouseY",
];

/// Execs que o `PlayerController` do fork declara (`exec function Fire`,
/// `Use`, `Jump`, `NextWeapon`, ...). A lista existe para diferenciar
/// "exec ausente na classe" de "exec falhou".
pub const KNOWN_EXECS: [&str; 12] = [
    "Fire",
    "AltFire",
    "Use",
    "Jump",
    "Reload",
    "Duck",
    "UnCrouch",
    "NextWeapon",
    "PrevWeapon",
    "ShowMenu",
    "Pause",
    "Walking",
];

/// Nome do `exec function` para um comando de entrada.
pub fn exec_name(cmd: Command) -> &'static str {
    match cmd {
        Command::Jump => "Jump",
        Command::Fire => "Fire",
        Command::AltFire => "AltFire",
        Command::Use => "Use",
        Command::Reload => "Reload",
        Command::Crouch => "Duck",
        Command::UnCrouch => "UnCrouch",
        Command::NextWeapon => "NextWeapon",
        Command::PrevWeapon => "PrevWeapon",
        Command::ShowMenu => "ShowMenu",
        Command::Other(name) => name,
    }
}

impl VirtualMachine {
    /// Resolve o objeto `PlayerInput` do `PlayerController` local.
    ///
    /// O `PlayerInput` e criado por `SpawnPlayerInput` (`new(self) InputClass`)
    /// em `InitInputSystem`; se o boot ainda nao chegou la, tentamos criar
    /// agora (o `UClass` esta registrado pelos `.uc` do fork).
    pub fn ensure_player_input(&mut self, vfs: &mut Vfs) -> Option<ObjectId> {
        let pc = self.local_player_controller;
        if !pc.is_some() {
            return None;
        }
        if let Some(UValue::Object(id)) = self.get_object_property(pc, "PlayerInput") {
            if id.is_some() && self.heap.get(id).is_some() {
                return Some(id);
            }
        }
        // Cria a partir do `InputClass` (default `Engine.PlayerInput`).
        let cls = self
            .get_class_default("PlayerController", "InputClass")
            .map(|v| v.as_string())
            .unwrap_or_else(|| "Engine.PlayerInput".to_string());
        let short = cls.rsplit('.').next().unwrap_or(&cls).to_string();
        if !self.classes.contains_key(&short.to_ascii_lowercase()) {
            return None;
        }
        let id = self.new_object(&short, pc, Some("PlayerInput0"), 0).ok()?;
        self.set_object_property(pc, "PlayerInput", UValue::Object(id));
        let _ = vfs;
        Some(id)
    }

    /// Escreve as propriedades de eixo do `PlayerInput` a partir do frame.
    fn write_input_axes(&mut self, pi: ObjectId, frame: &PlayerInputFrame) -> Vec<&'static str> {
        let mut written = Vec::new();
        let values: [(&'static str, f32); 9] = [
            ("aBaseX", frame.base_x),
            ("aBaseY", frame.base_y),
            ("aStrafe", frame.strafe),
            ("aForward", frame.forward),
            ("aLookUp", frame.look_up),
            ("aTurn", frame.turn),
            ("aUp", frame.up),
            ("aMouseX", frame.mouse_x),
            ("aMouseY", frame.mouse_y),
        ];
        for (name, value) in values {
            // O UE2 usa `float`; escrevemos sempre (mesmo 0.0) para que o
            // `PlayerInput.PlayerInput()` zere os eixos apos consumi-los.
            let v = if value.is_finite() { value } else { 0.0 };
            self.set_object_property(pi, name, UValue::Float(v));
            written.push(name);
        }
        written
    }

    /// Injeta o estado do mouse nos eixos `aMouseX`/`aMouseY` do
    /// `PlayerController` — o `PlayerInput` os consome em `PlayerInput()`.
    pub fn inject_mouse(&mut self, dx: f32, dy: f32) {
        let pc = self.local_player_controller;
        if !pc.is_some() {
            return;
        }
        let set = |vm: &mut VirtualMachine, name: &str, v: f32| {
            if vm.find_property_type("PlayerController", name).is_some() {
                vm.set_object_property(pc, name, UValue::Float(if v.is_finite() { v } else { 0.0 }));
            }
        };
        set(self, "aMouseX", dx);
        set(self, "aMouseY", dy);
    }

    /// Aplica um [`PlayerInputFrame`] na VM:
    ///
    /// * escreve os eixos no `PlayerInput` (dentro do `PlayerController`);
    /// * dispara os `exec` das bordas (`Jump`, `Fire`, `Use`, ...);
    /// * executa comandos de console crus quando o `User.ini` tem bindings
    ///   que nao sao nem eixo nem exec conhecido.
    ///
    /// Nada aqui falha o frame: erro de script fica registrado em
    /// `script_errors` e o jogo continua.
    pub fn apply_player_input(
        &mut self,
        vfs: &mut Vfs,
        frame: &PlayerInputFrame,
    ) -> InputInjectionReport {
        let mut report = InputInjectionReport::default();
        let pc = self.local_player_controller;
        if !pc.is_some() || self.heap.get(pc).is_none() {
            return report;
        }
        report.had_controller = true;

        if let Some(pi) = self.ensure_player_input(vfs) {
            report.had_player_input = true;
            report.axes_written = self.write_input_axes(pi, frame);
            // Flags que o `PlayerInput`/`Pawn` consultam.
            if self.find_property_type("PlayerInput", "bInvertMouse").is_some() {
                // A inversao ja foi aplicada no delta; nada a fazer alem de
                // manter a propriedade coerente com o INI.
            }
        }

        // Flags diretas no Pawn (agachar/andar).
        if let Some(pawn) = self
            .get_object_property(pc, "Pawn")
            .and_then(|v| v.as_object().is_some().then(|| v.as_object()))
        {
            if self.find_property_type("Pawn", "bWantsToCrouch").is_some() {
                self.set_object_property(pawn, "bWantsToCrouch", UValue::Bool(frame.crouch));
            }
            if self.find_property_type("Pawn", "bIsWalking").is_some() {
                self.set_object_property(pawn, "bIsWalking", UValue::Bool(frame.walk));
            }
        }

        // Execs de borda.
        for action in &frame.actions {
            let name = exec_name(*action);
            let has_fn = self
                .find_exec_method(pc, name)
                .is_some();
            if !has_fn {
                report.missing_execs.push(name.to_string());
                continue;
            }
            match self.call_function_with_vfs(vfs, pc, name, &[]) {
                Ok(_) => report.execs.push(name.to_string()),
                Err(e) => {
                    self.script_errors
                        .push(format!("exec {name} falhou: {e}"));
                    report.missing_execs.push(name.to_string());
                }
            }
        }

        // Comandos de console crus.
        for cmd in &frame.console_commands {
            let out = self.console_command(vfs, cmd);
            if out.is_empty() {
                report.console_commands.push(cmd.clone());
            }
        }

        report
    }

    /// Carrega os bindings do `User.ini` (`[Engine.Input]`) e garante os
    /// defaults da Phase 07 (`WASD`, `Space`, `Shift`, `Ctrl`, `E`, `R`,
    /// mouse, roda e `Esc`).
    ///
    /// O `User.ini` do fork ja tem quase tudo, mas pode ter sido editado pelo
    /// jogador; `apply_phase07_defaults` so adiciona o que falta, sem
    /// sobrescrever binds personalizados.
    pub fn load_input_bindings(&self) -> crate::input::UserBindings {
        let text = self
            .ini
            .doc("User")
            .and_then(|doc| doc.section("Engine.Input"))
            .map(|sec| {
                // Reconstroi `[Engine.Input]` a partir da secao carregada; o
                // `IniSection` preserva a ordem das chaves (BTreeMap) e os
                // valores multiplos separados por `|`.
                let mut text = String::from("[Engine.Input]\n");
                for (key, vals) in sec.entries.values() {
                    let value = vals
                        .iter()
                        .map(|(_, v)| v.as_str())
                        .collect::<Vec<_>>()
                        .join("|");
                    text.push_str(key);
                    text.push('=');
                    text.push_str(&value);
                    text.push('\n');
                }
                text
            })
            .unwrap_or_default();
        let mut bindings = crate::input::UserBindings::from_ini_text(&text);
        bindings.apply_phase07_defaults();
        bindings
    }

    /// Escreve a secao `[Engine.Input]` resultante de volta no `User.ini` do
    /// VFS (`System/User.ini`), preservando o resto do arquivo.
    pub fn sync_input_bindings_to_user_ini(
        &mut self,
        vfs: &mut Vfs,
        bindings: &crate::input::UserBindings,
    ) -> bool {
        if self.ini.doc("User").is_none() {
            return false;
        }
        for (key, cmds) in &bindings.by_key {
            let Some(name) = crate::input::einput_name(*key) else {
                continue;
            };
            let value = cmds.join("|");
            self.ini
                .doc_mut("User")
                .set("Engine.Input", &name, value);
        }
        self.ini.flush_stem(vfs, "User");
        true
    }

    /// Le de volta uma propriedade de eixo do `PlayerInput` (testes/diagnostico).
    pub fn player_input_axis(&self, name: &str) -> Option<f32> {
        let pc = self.local_player_controller;
        if !pc.is_some() {
            return None;
        }
        let pi = self
            .get_object_property(pc, "PlayerInput")
            .map(|v| v.as_object())
            .filter(|id| id.is_some())?;
        self.get_object_property(pi, name).map(|v| v.as_float())
    }

    /// Zera todos os eixos (perda de foco / pointer lock).
    pub fn clear_player_input(&mut self) {
        for name in AXIS_PROPERTIES {
            if let Some(pi) = self
                .get_object_property(self.local_player_controller, "PlayerInput")
                .map(|v| v.as_object())
                .filter(|id| id.is_some())
            {
                self.set_object_property(pi, name, UValue::Float(0.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_property_list_covers_the_fork_fields() {
        // Campos de `PlayerController.uc` (linhas 57-58).
        assert_eq!(AXIS_PROPERTIES.len(), 9);
        assert!(AXIS_PROPERTIES.contains(&"aBaseX"));
        assert!(AXIS_PROPERTIES.contains(&"aLookUp"));
        assert!(AXIS_PROPERTIES.contains(&"aMouseY"));
    }

    #[test]
    fn exec_names_match_the_user_ini_bindings() {
        assert_eq!(exec_name(Command::Jump), "Jump");
        assert_eq!(exec_name(Command::Fire), "Fire");
        assert_eq!(exec_name(Command::Use), "Use");
        assert_eq!(exec_name(Command::Reload), "Reload");
        assert_eq!(exec_name(Command::NextWeapon), "NextWeapon");
        assert_eq!(exec_name(Command::Other("MiddleFinger")), "MiddleFinger");
        for name in KNOWN_EXECS {
            assert!(!name.is_empty());
        }
    }

    #[test]
    fn frame_axis_tuple_matches_property_order() {
        let frame = PlayerInputFrame {
            base_x: 1.0,
            base_y: 2.0,
            strafe: 3.0,
            forward: 4.0,
            look_up: 5.0,
            turn: 6.0,
            up: 7.0,
            mouse_x: 8.0,
            mouse_y: 9.0,
            ..PlayerInputFrame::default()
        };
        let t = frame.axes_tuple();
        let expected = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0];
        assert_eq!(
            [t.0, t.1, t.2, t.3, t.4, t.5, t.6, t.7, t.8],
            expected
        );
    }
}
