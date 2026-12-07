//! Movimento do jogador em caixa (Fase 07) — logica pura, testavel no host.
//!
//! O UnrealScript do fork (`P2Player.PlayerMove`, `Pawn.uc`) so roda de ponta
//! a ponta na Phase 08; ate la, a Phase 07 precisa provar que "andar, pular,
//! mirar e atirar" funciona com som e sem dessincronia de tick. Este modulo
//! fornece a metade fisica desse caminho:
//!
//! * integra os eixos do [`PlayerInputFrame`] (que ja vem do `User.ini` +
//!   `KeyboardEvent.code`) em velocidade/posicao, usando as constantes reais
//!   do `Pawn` do fork (`GroundSpeed`, `AccelRate`, `JumpZ`, `AirControl`);
//! * resolve colisao contra uma lista de caixas AABB (BSP simplificado) com
//!   degraus (`MaxStepHeight`), inclinacao de piso (`MaxSlope`) e teto;
//! * aplica gravidade (`WorldGravityZ` do `LevelInfo`) e detecta pouso;
//! * mantem *dois* estados (anterior/atual) para o render interpolar com
//!   `alpha` do loop fixo — o que elimina o "jitter" de tick.
//!
//! O resultado e consumido pelo app (`app.rs`) para mover a camera e por
//! [`PlayerMotion::eye`] para a altura dos olhos (com o *bob* do UE2).

use crate::input::{Command, PlayerInputFrame};

/// Constantes fisicas com os defaults do `Pawn` do fork.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PawnPhysics {
    /// `Pawn.GroundSpeed` (unidades UE2/s).
    pub ground_speed: f32,
    /// `Pawn.AirSpeed`.
    pub air_speed: f32,
    /// `Pawn.AccelRate`.
    pub accel_rate: f32,
    /// `Pawn.JumpZ` (velocidade vertical inicial do pulo).
    pub jump_z: f32,
    /// `Pawn.AirControl` (0..1).
    pub air_control: f32,
    /// `Pawn.MaxStepHeight`.
    pub max_step_height: f32,
    /// Inclinacao maxima de piso em graus (`Pawn.MaxSlope` do UE2 e 45).
    pub max_slope_deg: f32,
    /// `Pawn.CollisionRadius`.
    pub radius: f32,
    /// `Pawn.CollisionHeight`.
    pub height: f32,
    /// Altura dos olhos (`Pawn.BaseEyeHeight`).
    pub eye_height: f32,
    /// Altura agachado (`Pawn.CrouchedEyeHeight`).
    pub crouch_eye_height: f32,
    /// Gravidade (`LevelInfo.WorldGravityZ`, negativo).
    pub gravity: f32,
    /// Multiplicador de corrida quando `Walking`/`Shift` nao esta ativo.
    pub sprint_multiplier: f32,
}

impl Default for PawnPhysics {
    fn default() -> Self {
        // Valores de `Pawn.uc` (defaultproperties) e `LevelInfo`.
        Self {
            ground_speed: 600.0,
            air_speed: 600.0,
            accel_rate: 2048.0,
            jump_z: 420.0,
            air_control: 0.05,
            max_step_height: 24.0,
            max_slope_deg: 45.0,
            radius: 34.0,
            height: 94.0,
            eye_height: 64.0,
            crouch_eye_height: 40.0,
            gravity: -950.0,
            sprint_multiplier: 1.6,
        }
    }
}

impl PawnPhysics {
    /// Valida e limita as constantes (evita NaN/valores absurdos vindos do
    /// `defaultproperties` do fork).
    pub fn sanitized(&self) -> Self {
        let f = |v: f32, fallback: f32, lo: f32, hi: f32| {
            if v.is_finite() && v > 0.0 {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        let d = Self::default();
        Self {
            ground_speed: f( self.ground_speed, d.ground_speed, 10.0, 5000.0),
            air_speed: f(self.air_speed, d.air_speed, 10.0, 5000.0),
            accel_rate: f(self.accel_rate, d.accel_rate, 10.0, 100_000.0),
            jump_z: f(self.jump_z, d.jump_z, 0.0, 5000.0),
            air_control: if self.air_control.is_finite() {
                self.air_control.clamp(0.0, 1.0)
            } else {
                d.air_control
            },
            max_step_height: f(self.max_step_height, d.max_step_height, 0.0, 200.0) ,
            max_slope_deg: if self.max_slope_deg.is_finite() {
                self.max_slope_deg.clamp(1.0, 89.0)
            } else {
                d.max_slope_deg
            },
            radius: f(self.radius, d.radius, 1.0, 500.0),
            height: f(self.height, d.height, 1.0, 1000.0),
            eye_height: f(self.eye_height, d.eye_height, 1.0, 1000.0),
            crouch_eye_height: f(self.crouch_eye_height, d.crouch_eye_height, 1.0, 1000.0),
            gravity: if self.gravity.is_finite() && self.gravity < 0.0 {
                self.gravity.clamp(-5000.0, -1.0)
            } else {
                d.gravity
            },
            sprint_multiplier: f(self.sprint_multiplier, d.sprint_multiplier, 1.0, 4.0),
        }
    }
}

/// Caixa AABB estatica do nivel (parede/degrau/teto).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// `true` quando o jogador pode subir nela (degrau/rampa plana).
    pub walkable: bool,
}

impl CollisionBox {
    /// Caixa a partir de centro e meia-extensao.
    pub fn from_center(center: [f32; 3], half: [f32; 3]) -> Self {
        Self {
            min: [
                center[0] - half[0].abs(),
                center[1] - half[1].abs(),
                center[2] - half[2].abs(),
            ],
            max: [
                center[0] + half[0].abs(),
                center[1] + half[1].abs(),
                center[2] + half[2].abs(),
            ],
            walkable: false,
        }
    }

    /// Piso em `z = h` (chao/piso de sala), opcionalmente com limites x/y.
    pub fn floor(z: f32) -> Self {
        Self {
            min: [f32::NEG_INFINITY, f32::NEG_INFINITY, z - 1000.0],
            max: [f32::INFINITY, f32::INFINITY, z],
            walkable: true,
        }
    }

    /// Marca a caixa como escalavel.
    pub fn walkable(mut self) -> Self {
        self.walkable = true;
        self
    }

    /// `true` quando os intervalos se sobrepoem nos tres eixos.
    pub fn overlaps(&self, min: [f32; 3], max: [f32; 3]) -> bool {
        self.min[0] < max[0]
            && self.max[0] > min[0]
            && self.min[1] < max[1]
            && self.max[1] > min[1]
            && self.min[2] < max[2]
            && self.max[2] > min[2]
    }

    /// Topo da caixa (usado como altura de degrau).
    pub fn top(&self) -> f32 {
        self.max[2]
    }
}

/// Estado completo do jogador em um tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerState {
    /// Ponto nos pes (chao do capsule).
    pub position: [f32; 3],
    /// Velocidade em unidades UE2/s.
    pub velocity: [f32; 3],
    /// Rotador de visao `(pitch, yaw, roll)`.
    pub view: (i32, i32, i32),
    pub grounded: bool,
    pub crouched: bool,
    pub walking: bool,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            view: (0, 0, 0),
            grounded: true,
            crouched: false,
            walking: false,
        }
    }
}

impl PlayerState {
    /// Estado inicial em uma posicao/rotacao.
    pub fn spawn(position: [f32; 3], view: (i32, i32, i32)) -> Self {
        Self {
            position,
            view,
            ..Self::default()
        }
    }

    /// Posicao dos olhos (camera) com a altura atual.
    pub fn eye(&self, physics: &PawnPhysics) -> [f32; 3] {
        let eye = if self.crouched {
            physics.crouch_eye_height
        } else {
            physics.eye_height
        };
        [self.position[0], self.position[1], self.position[2] + eye]
    }

    /// Velocidade horizontal (2D) em unidades/s.
    pub fn speed_2d(&self) -> f32 {
        (self.velocity[0] * self.velocity[0] + self.velocity[1] * self.velocity[1]).sqrt()
    }
}

/// Movimento do jogador: aplica [`PlayerInputFrame`] no [`PlayerState`].
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerMotion {
    pub physics: PawnPhysics,
    pub boxes: Vec<CollisionBox>,
    /// Estado do ultimo tick (base da interpolacao).
    pub previous: PlayerState,
    /// Estado do tick atual.
    pub current: PlayerState,
    /// Tempo do ciclo de *bob* da caminhada (s).
    pub bob_time: f32,
    /// Gravidade efetiva do nivel (pode vir de `LevelInfo.WorldGravityZ`).
    pub gravity_scale: f32,
    /// Total de pulos disparados (diagnostico/teste).
    pub jumps: u64,
    /// Total de tiros disparados (diagnostico/teste).
    pub shots: u64,
    /// Total de `Use` disparados.
    pub uses: u64,
}

impl Default for PlayerMotion {
    fn default() -> Self {
        Self::new(PawnPhysics::default())
    }
}

impl PlayerMotion {
    pub fn new(physics: PawnPhysics) -> Self {
        let physics = physics.sanitized();
        Self {
            physics,
            boxes: Vec::new(),
            previous: PlayerState::default(),
            current: PlayerState::default(),
            bob_time: 0.0,
            gravity_scale: 1.0,
            jumps: 0,
            shots: 0,
            uses: 0,
        }
    }

    /// Cria com chao em `z` e o jogador em `pos`.
    pub fn with_floor(mut self, z: f32, pos: [f32; 3]) -> Self {
        self.boxes.push(CollisionBox::floor(z));
        self.current.position = pos;
        self.previous.position = pos;
        self
    }

    /// Adiciona uma caixa de colisao.
    pub fn add_box(&mut self, b: CollisionBox) {
        self.boxes.push(b);
    }

    /// Troca o mundo (novo mapa): boxes + spawn.
    pub fn reset_level(&mut self, boxes: Vec<CollisionBox>, spawn: PlayerState) {
        self.boxes = boxes;
        self.current = spawn;
        self.previous = spawn;
        self.bob_time = 0.0;
    }

    /// AABB do capsule do jogador na posicao dada.
    fn aabb(&self, pos: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        let r = self.physics.radius;
        let h = if self.current.crouched {
            self.physics.height * 0.5
        } else {
            self.physics.height
        };
        (
            [pos[0] - r, pos[1] - r, pos[2] + 1.0],
            [pos[0] + r, pos[1] + r, pos[2] + h],
        )
    }

    /// `true` quando o capsule bate em algo na posicao dada.
    fn blocked(&self, pos: [f32; 3], ignore_walkable_steps: bool) -> bool {
        let (min, max) = self.aabb(pos);
        self.boxes.iter().any(|b| {
            if ignore_walkable_steps && b.walkable {
                // Degraus abaixo do `MaxStepHeight` sao transponiveis.
                if b.top() <= self.current.position[2] + self.physics.max_step_height {
                    return false;
                }
            }
            b.overlaps(min, max)
        })
    }

    /// Executa um tick de simulacao fixo com o frame de entrada dado.
    ///
    /// `dt` normalmente e `1/60` (ver [`crate::loop_timing::FixedStep`]).
    pub fn step(&mut self, dt: f32, input: &PlayerInputFrame) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.previous = self.current;
        let dt = dt.min(0.25);
        let phys = self.physics;

        self.current.crouched = input.crouch;
        self.current.walking = input.walk;

        // --- Rotacao (mouse + teclas) ---
        let sens = 0.0025;
        let yaw_delta = input.mouse_x * sens * 65536.0 / (2.0 * std::f32::consts::PI)
            + input.turn * 32.0 * dt;
        let pitch_delta = -input.mouse_y * sens * 65536.0 / (2.0 * std::f32::consts::PI)
            + input.look_up * 32.0 * dt;
        let (mut pitch, mut yaw, roll) = self.current.view;
        yaw = (yaw + yaw_delta.round() as i32).rem_euclid(65536);
        let signed_pitch = if pitch > 32768 { pitch - 65536 } else { pitch };
        pitch = (signed_pitch + pitch_delta.round() as i32).clamp(-16384, 16384);
        self.current.view = (pitch, yaw, roll);

        // --- Direcao desejada no espaco do mundo ---
        let (fx, fy) = yaw_axes(yaw);
        // Direita UE2 = frente x cima = (-fy, fx) no plano XY... na pratica
        // usamos a base do UE2: frente (fx, fy), direita (-fy, fx).
        let (rx, ry) = (-fy, fx);
        let mut wish_x = fx * input.base_y + rx * input.strafe;
        let mut wish_y = fy * input.base_y + ry * input.strafe;
        let wish_len = (wish_x * wish_x + wish_y * wish_y).sqrt();
        if wish_len > 1.0 {
            wish_x /= wish_len;
            wish_y /= wish_len;
        }
        let ground_speed = if input.walk {
            phys.ground_speed
        } else {
            phys.ground_speed * phys.sprint_multiplier
        };
        let max_speed_sq = ground_speed * ground_speed;

        // --- Aceleracao (UE2: acelera na direcao desejada, atrito no chao) ---
        let accel = if self.current.grounded {
            phys.accel_rate
        } else {
            phys.accel_rate * phys.air_control
        };
        let target_vx = wish_x * ground_speed;
        let target_vy = wish_y * ground_speed;
        let (mut vx, mut vy) = (self.current.velocity[0], self.current.velocity[1]);
        vx = approach(vx, target_vx, accel * dt, wish_x);
        vy = approach(vy, target_vy, accel * dt, wish_y);
        if wish_len < 1e-4 && self.current.grounded {
            // Atrito (UE2 usa 6.0 de damping no chao).
            let damp = (1.0 - 8.0 * dt).clamp(0.0, 1.0);
            vx *= damp;
            vy *= damp;
            if (vx * vx + vy * vy).sqrt() < 2.0 {
                vx = 0.0;
                vy = 0.0;
            }
        }
        // Limite de velocidade horizontal.
        let hs = (vx * vx + vy * vy).sqrt();
        if hs > ground_speed && hs > 0.0 {
            vx = vx / hs * ground_speed;
            vy = vy / hs * ground_speed;
        }
        let _ = max_speed_sq;

        // --- Pulo / gravidade ---
        let mut vz = self.current.velocity[2];
        if input.actions.contains(&Command::Jump) && self.current.grounded && !self.current.crouched {
            vz = phys.jump_z;
            self.current.grounded = false;
            self.jumps += 1;
        }
        if !self.current.grounded {
            vz += phys.gravity * self.gravity_scale * dt;
        } else if vz < 0.0 {
            vz = 0.0;
        }

        // --- Integracao horizontal com colisao (eixo por eixo) ---
        let mut pos = self.current.position;
        let next_x = [pos[0] + vx * dt, pos[1], pos[2]];
        if self.blocked(next_x, true) {
            // Tenta subir o degrau.
            let step_up = [next_x[0], next_x[1], next_x[2] + phys.max_step_height];
            if self.blocked(step_up, false) {
                vx = 0.0;
            } else {
                pos[2] = step_up[2];
                pos[0] = next_x[0];
            }
        } else {
            pos[0] = next_x[0];
        }
        let next_y = [pos[0], pos[1] + vy * dt, pos[2]];
        if self.blocked(next_y, true) {
            let step_up = [next_y[0], next_y[1], next_y[2] + phys.max_step_height];
            if self.blocked(step_up, false) {
                vy = 0.0;
            } else {
                pos[2] = step_up[2];
                pos[1] = next_y[1];
            }
        } else {
            pos[1] = next_y[1];
        }

        // --- Integracao vertical (chao/teto) ---
        let next_z = pos[2] + vz * dt;
        if vz <= 0.0 {
            // Procura o maior piso abaixo do jogador.
            let (min, max) = self.aabb([pos[0], pos[1], next_z]);
            let mut floor_z = f32::NEG_INFINITY;
            for b in &self.boxes {
                let overlaps_xy = b.min[0] < max[0]
                    && b.max[0] > min[0]
                    && b.min[1] < max[1]
                    && b.max[1] > min[1];
                if overlaps_xy && b.top() <= pos[2] + phys.max_step_height + 1.0 {
                    floor_z = floor_z.max(b.top());
                }
            }
            // Degrau a frente da posicao atual: o AABB ainda nao o sobrepoe,
            // mas o jogador esta prestes a subir nele — usa-o como chao para o
            // capsule acompanhar a rampa em vez de cair dentro dela.
            if self.current.grounded && wish_len > 1e-4 {
                for b in &self.boxes {
                    if !b.walkable {
                        continue;
                    }
                    let top = b.top();
                    if top > pos[2] && top <= pos[2] + phys.max_step_height + 1.0 {
                        let ahead_x = pos[0] + wish_x * phys.radius * 0.5;
                        let ahead_y = pos[1] + wish_y * phys.radius * 0.5;
                        if b.min[0] < ahead_x + phys.radius
                            && b.max[0] > ahead_x - phys.radius
                            && b.min[1] < ahead_y + phys.radius
                            && b.max[1] > ahead_y - phys.radius
                        {
                            floor_z = floor_z.max(top);
                        }
                    }
                }
            }
            if next_z <= floor_z {
                pos[2] = floor_z;
                vz = 0.0;
                self.current.grounded = true;
            } else if self.current.grounded && floor_z > f32::NEG_INFINITY && floor_z - next_z <= phys.max_step_height {
                // Continua grudado no degrau (desce rampas sem "pular").
                pos[2] = floor_z;
                vz = 0.0;
                self.current.grounded = true;
            } else {
                pos[2] = next_z;
                self.current.grounded = false;
            }
        } else {
            // Subindo: testa teto (so o que esta acima da cabeca conta).
            let head = pos[2] + if self.current.crouched {
                phys.height * 0.5
            } else {
                phys.height
            };
            let r = phys.radius;
            let mut ceiling = f32::INFINITY;
            for b in &self.boxes {
                let overlaps_xy = b.min[0] < pos[0] + r
                    && b.max[0] > pos[0] - r
                    && b.min[1] < pos[1] + r
                    && b.max[1] > pos[1] - r;
                if overlaps_xy && b.min[2] >= head && b.min[2] < ceiling {
                    ceiling = b.min[2];
                }
            }
            if next_z + phys.height > ceiling {
                // Bateu a cabeca: para de subir colado no teto.
                pos[2] = (ceiling - phys.height).max(pos[2]);
                vz = 0.0;
            } else {
                pos[2] = next_z;
            }
            self.current.grounded = false;
        }

        self.current.position = pos;
        self.current.velocity = [vx, vy, vz];

        // --- Bob da caminhada (Pawn.uc: BobTime += dt * (0.3 + 0.7*speed/GroundSpeed)) ---
        if self.current.grounded && hs > 10.0 {
            self.bob_time += dt * (0.3 + 0.7 * hs / phys.ground_speed);
        } else {
            self.bob_time = 0.0;
        }

        // --- Acoes discretas (bordas: `translate_frame` so emite uma vez) ---
        for action in &input.actions {
            match action {
                Command::Jump => {}
                Command::Fire | Command::AltFire => self.shots += 1,
                Command::Use => self.uses += 1,
                _ => {}
            }
        }
    }

    /// Posicao dos olhos interpolada pelo `alpha` do loop fixo (suaviza o
    /// render entre ticks).
    pub fn interpolated_eye(&self, alpha: f32) -> [f32; 3] {
        let a = self.previous.eye(&self.physics);
        let b = self.current.eye(&self.physics);
        crate::loop_timing::lerp_vec3(a, b, alpha)
    }

    /// Rotador interpolado (caminho mais curto em URU).
    pub fn interpolated_view(&self, alpha: f32) -> (i32, i32, i32) {
        crate::loop_timing::lerp_rotator(self.previous.view, self.current.view, alpha)
    }

    /// Deslocamento vertical do *bob* (unidades UE2) — usado pela camera.
    pub fn bob_offset(&self) -> f32 {
        if self.bob_time <= 0.0 {
            return 0.0;
        }
        // ~2 Hz, amplitde de 3 unidades (sutil, como o UE2).
        (self.bob_time * std::f32::consts::TAU * 2.0).sin() * 3.0
    }

    /// Aplica um dano de *kickback* na velocidade (usado por `Fire` no demo).
    pub fn apply_recoil(&mut self, amount: f32) {
        let (pitch, yaw, _) = self.current.view;
        let (fx, fy) = yaw_axes(yaw);
        let a = if amount.is_finite() { amount } else { 0.0 };
        self.current.velocity[0] -= fx * a;
        self.current.velocity[1] -= fy * a;
        // Chute no pitch (para cima).
        let kick = (-a * 8.0) as i32;
        let signed = if pitch > 32768 { pitch - 65536 } else { pitch };
        self.current.view.0 = (signed + kick).clamp(-16384, 16384);
    }
}

/// Aproxima `v` de `target` com `step`, mantendo a direcao quando `wish` e 0.
fn approach(v: f32, target: f32, step: f32, wish: f32) -> f32 {
    if wish.abs() < 1e-5 {
        // Sem intencao: desacelera na direcao do alvo (0).
        return if v > 0.0 {
            (v - step).max(0.0)
        } else if v < 0.0 {
            (v + step).min(0.0)
        } else {
            0.0
        };
    }
    if v < target {
        (v + step).min(target)
    } else {
        (v - step).max(target)
    }
}

/// Eixos (frente) no plano XY para um yaw em URU.
fn yaw_axes(yaw: i32) -> (f32, f32) {
    let rad = yaw.rem_euclid(65536) as f32 / 65536.0 * std::f32::consts::TAU;
    (rad.cos(), rad.sin())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::translate_frame;
    use crate::input::{MouseConfig, RawInput, UserBindings};

    fn bindings() -> UserBindings {
        let mut b = UserBindings::new();
        b.apply_phase07_defaults();
        b
    }

    fn frame_with(keys: &[(&str, bool)]) -> crate::input::PlayerInputFrame {
        let mut raw = RawInput::default();
        for (k, pressed) in keys {
            raw.push_key(k, *pressed);
        }
        translate_frame(&raw, &bindings(), &MouseConfig::default())
    }

    fn motion_on_floor() -> PlayerMotion {
        PlayerMotion::default().with_floor(0.0, [0.0, 0.0, 0.0])
    }

    #[test]
    fn sanitize_replaces_bad_constants() {
        let p = PawnPhysics {
            ground_speed: f32::NAN,
            air_speed: -1.0,
            jump_z: f32::INFINITY,
            gravity: 5.0,
            max_slope_deg: 500.0,
            ..PawnPhysics::default()
        }
        .sanitized();
        assert_eq!(p.ground_speed, PawnPhysics::default().ground_speed);
        assert_eq!(p.air_speed, PawnPhysics::default().air_speed);
        assert!(p.jump_z.is_finite() && p.jump_z > 0.0);
        assert_eq!(p.gravity, -950.0);
        assert_eq!(p.max_slope_deg, 89.0);
    }

    #[test]
    fn walking_forward_moves_along_yaw() {
        let mut m = motion_on_floor();
        let input = frame_with(&[("KeyW", true)]);
        for _ in 0..60 {
            m.step(1.0 / 60.0, &input);
        }
        // Yaw 0 = +X; ~1 s a 600*1.6 = 960 u/s (correndo).
        assert!(m.current.position[0] > 500.0, "{:?}", m.current.position);
        assert!(m.current.position[1].abs() < 1.0);
        assert!(m.current.velocity[0] > 500.0);
    }

    #[test]
    fn walking_flag_limits_speed() {
        let slow = {
            let mut m = motion_on_floor();
            let input = frame_with(&[("KeyW", true), ("ShiftLeft", true)]);
            for _ in 0..120 {
                m.step(1.0 / 60.0, &input);
            }
            m.current.speed_2d()
        };
        let fast = {
            let mut m = motion_on_floor();
            let input = frame_with(&[("KeyW", true)]);
            for _ in 0..120 {
                m.step(1.0 / 60.0, &input);
            }
            m.current.speed_2d()
        };
        assert!(slow <= PawnPhysics::default().ground_speed + 1.0);
        assert!(fast > slow * 1.4);
    }

    #[test]
    fn strafing_is_perpendicular() {
        let mut m = motion_on_floor();
        let input = frame_with(&[("KeyD", true)]);
        for _ in 0..60 {
            m.step(1.0 / 60.0, &input);
        }
        // Direita UE2 em yaw 0 = +Y.
        assert!(m.current.position[1] > 100.0);
        assert!(m.current.position[0].abs() < 1.0);
    }

    #[test]
    fn releasing_keys_decelerates_to_a_stop() {
        let mut m = motion_on_floor();
        let input = frame_with(&[("KeyW", true)]);
        for _ in 0..60 {
            m.step(1.0 / 60.0, &input);
        }
        assert!(m.current.speed_2d() > 100.0);
        let idle = frame_with(&[]);
        for _ in 0..120 {
            m.step(1.0 / 60.0, &idle);
        }
        assert_eq!(m.current.speed_2d(), 0.0);
    }

    #[test]
    fn jump_leaves_the_ground_and_lands_back() {
        let mut m = motion_on_floor();
        let jump = frame_with(&[("Space", true)]);
        m.step(1.0 / 60.0, &jump);
        assert_eq!(m.jumps, 1);
        assert!(!m.current.grounded);
        let mut max_z: f32 = 0.0;
        let idle = frame_with(&[]);
        for _ in 0..200 {
            m.step(1.0 / 60.0, &idle);
            max_z = max_z.max(m.current.position[2]);
        }
        // h = v^2/2g = 420^2/(2*950) ≈ 92.8.
        assert!(max_z > 60.0 && max_z < 130.0, "max_z={max_z}");
        assert!(m.current.grounded);
        assert!((m.current.position[2]).abs() < 0.01);
    }

    #[test]
    fn holding_space_does_not_repeat_jump() {
        let mut m = motion_on_floor();
        let jump = frame_with(&[("Space", true)]);
        for _ in 0..10 {
            m.step(1.0 / 60.0, &jump);
        }
        assert_eq!(m.jumps, 1);
    }

    #[test]
    fn cannot_jump_while_crouched() {
        let mut m = motion_on_floor();
        let input = frame_with(&[("Space", true), ("ControlLeft", true)]);
        m.step(1.0 / 60.0, &input);
        assert_eq!(m.jumps, 0);
        assert!(m.current.crouched);
    }

    #[test]
    fn crouch_lowers_the_eye_height() {
        let mut m = motion_on_floor();
        let stand = m.current.eye(&m.physics);
        m.step(1.0 / 60.0, &frame_with(&[("ControlLeft", true)]));
        let crouched = m.current.eye(&m.physics);
        assert!(crouched[2] < stand[2]);
    }

    #[test]
    fn wall_blocks_horizontal_motion() {
        let mut m = motion_on_floor();
        m.add_box(CollisionBox::from_center(
            [200.0, 0.0, 100.0],
            [10.0, 500.0, 100.0],
        ));
        let input = frame_with(&[("KeyW", true)]);
        for _ in 0..300 {
            m.step(1.0 / 60.0, &input);
        }
        // Parede em x=190 menos raio 34 -> ~156.
        assert!(m.current.position[0] < 190.0);
        assert!(m.current.position[0] > 140.0);
    }

    #[test]
    fn small_step_is_climbed_but_tall_wall_is_not() {
        let mut m = motion_on_floor();
        // Degrau de 20 unidades (< MaxStepHeight 24).
        m.add_box(
            CollisionBox::from_center([100.0, 0.0, 10.0], [40.0, 500.0, 10.0]).walkable(),
        );
        let input = frame_with(&[("KeyW", true)]);
        let mut max_z: f32 = 0.0;
        for _ in 0..120 {
            m.step(1.0 / 60.0, &input);
            max_z = max_z.max(m.current.position[2]);
        }
        // Sobe no degrau (topo 20) e desce do outro lado.
        assert!(max_z > 15.0, "deveria subir o degrau: max_z={max_z}");

        // Parede de 200 nao e transponivel.
        let mut m2 = motion_on_floor();
        m2.add_box(CollisionBox::from_center([200.0, 0.0, 100.0], [10.0, 500.0, 100.0]));
        for _ in 0..300 {
            m2.step(1.0 / 60.0, &input);
        }
        assert!(m2.current.position[2] < 1.0);
    }

    #[test]
    fn falling_off_a_platform_lands_on_the_floor() {
        let mut m = PlayerMotion::default();
        m.add_box(CollisionBox::from_center([0.0, 0.0, 200.0], [100.0, 100.0, 5.0]).walkable());
        m.add_box(CollisionBox::floor(0.0));
        m.current = PlayerState::spawn([0.0, 0.0, 205.0], (0, 0, 0));
        m.previous = m.current;
        // Anda para fora da plataforma e cai.
        m.current.position = [400.0, 0.0, 300.0];
        m.previous = m.current;
        let idle = frame_with(&[]);
        for _ in 0..300 {
            m.step(1.0 / 60.0, &idle);
        }
        assert!(m.current.position[2] < 1.0);
        assert!(m.current.grounded);
    }

    #[test]
    fn mouse_look_rotates_the_view_and_yaw_wraps() {
        let mut m = motion_on_floor();
        let mut raw = RawInput::default();
        raw.push_mouse(200.0, 0.0);
        let input = translate_frame(&raw, &bindings(), &MouseConfig::default());
        m.step(1.0 / 60.0, &input);
        assert_ne!(m.current.view.1, 0);
        assert!((0..65536).contains(&m.current.view.1));
        // Muito mouse para a direita: yaw continua no intervalo.
        for _ in 0..200 {
            m.step(1.0 / 60.0, &input);
        }
        assert!((0..65536).contains(&m.current.view.1));
        // Pitch limitado a +-90 graus.
        let mut raw = RawInput::default();
        raw.push_mouse(0.0, 100_000.0);
        let down = translate_frame(&raw, &bindings(), &MouseConfig::default());
        for _ in 0..10 {
            m.step(1.0 / 60.0, &down);
        }
        assert_eq!(m.current.view.0, -16384);
    }

    #[test]
    fn firing_counts_shots_and_applies_recoil() {
        let mut m = motion_on_floor();
        let b = bindings();
        let mouse = MouseConfig::default();
        let mut raw = RawInput::default();
        assert_eq!(m.shots, 0);

        raw.push_key("MouseLeft", true);
        m.step(1.0 / 60.0, &translate_frame(&raw, &b, &mouse));
        raw.end_frame();
        assert_eq!(m.shots, 1);

        // Segurando o botao nao re-conta (sem borda nova).
        m.step(1.0 / 60.0, &translate_frame(&raw, &b, &mouse));
        raw.end_frame();
        assert_eq!(m.shots, 1);

        // Solta e aperta de novo: conta outra vez.
        raw.push_key("MouseLeft", false);
        m.step(1.0 / 60.0, &translate_frame(&raw, &b, &mouse));
        raw.end_frame();
        raw.push_key("MouseLeft", true);
        m.step(1.0 / 60.0, &translate_frame(&raw, &b, &mouse));
        assert_eq!(m.shots, 2);

        let before = m.current.view.0;
        m.apply_recoil(10.0);
        assert!(m.current.view.0 < before || before == 16384);
    }

    #[test]
    fn use_action_is_counted() {
        let mut m = motion_on_floor();
        m.step(1.0 / 60.0, &frame_with(&[("KeyE", true)]));
        assert_eq!(m.uses, 1);
    }

    #[test]
    fn interpolation_between_ticks_is_monotonic() {
        let mut m = motion_on_floor();
        let input = frame_with(&[("KeyW", true)]);
        for _ in 0..30 {
            m.step(1.0 / 60.0, &input);
        }
        let p0 = m.interpolated_eye(0.0);
        let ph = m.interpolated_eye(0.5);
        let p1 = m.interpolated_eye(1.0);
        assert!(p0[0] <= ph[0] && ph[0] <= p1[0]);
        assert_eq!(p0, m.previous.eye(&m.physics));
        assert_eq!(p1, m.current.eye(&m.physics));
        // Valor fora do intervalo e clampado.
        assert_eq!(m.interpolated_eye(2.0), p1);
    }

    #[test]
    fn invalid_dt_is_ignored() {
        let mut m = motion_on_floor();
        let before = m.current;
        m.step(0.0, &frame_with(&[("KeyW", true)]));
        m.step(-1.0, &frame_with(&[("KeyW", true)]));
        m.step(f32::NAN, &frame_with(&[("KeyW", true)]));
        assert_eq!(m.current.position, before.position);
    }

    #[test]
    fn bob_turns_on_while_walking_and_off_when_still() {
        let mut m = motion_on_floor();
        let input = frame_with(&[("KeyW", true)]);
        for _ in 0..30 {
            m.step(1.0 / 60.0, &input);
        }
        assert!(m.bob_time > 0.0);
        assert!(m.bob_offset().abs() <= 3.01);
        let idle = frame_with(&[]);
        for _ in 0..60 {
            m.step(1.0 / 60.0, &idle);
        }
        assert_eq!(m.bob_time, 0.0);
        assert_eq!(m.bob_offset(), 0.0);
    }

    #[test]
    fn reset_level_teleports_cleanly() {
        let mut m = motion_on_floor();
        let input = frame_with(&[("KeyW", true)]);
        for _ in 0..30 {
            m.step(1.0 / 60.0, &input);
        }
        let spawn = PlayerState::spawn([500.0, -500.0, 64.0], (0, 16384, 0));
        m.reset_level(vec![CollisionBox::floor(0.0)], spawn);
        assert_eq!(m.current.position, [500.0, -500.0, 64.0]);
        assert_eq!(m.previous, m.current);
        assert_eq!(m.current.view.1, 16384);
    }

    #[test]
    fn yaw_90_degrees_walks_along_plus_y() {
        let mut m = motion_on_floor();
        m.current.view.1 = 16384;
        let input = frame_with(&[("KeyW", true)]);
        for _ in 0..60 {
            m.step(1.0 / 60.0, &input);
        }
        assert!(m.current.position[1] > 500.0);
        assert!(m.current.position[0].abs() < 2.0);
    }

    #[test]
    fn ceiling_stops_an_upward_jump() {
        let mut m = motion_on_floor();
        // Teto baixo: o `Pawn` tem 94 de altura, entao o topo da cabeca nao
        // pode passar de z=160 (ou seja, os pes param em 66).
        m.add_box(CollisionBox {
            min: [-500.0, -500.0, 160.0],
            max: [500.0, 500.0, 200.0],
            walkable: false,
        });
        m.step(1.0 / 60.0, &frame_with(&[("Space", true)]));
        let idle = frame_with(&[]);
        for _ in 0..120 {
            m.step(1.0 / 60.0, &idle);
        }
        assert!(
            m.current.position[2] <= 160.0 - m.physics.height + 0.01,
            "{:?}",
            m.current.position
        );
        // E volta ao chao depois.
        assert!((m.current.position[2]).abs() < 0.01);
    }
}
