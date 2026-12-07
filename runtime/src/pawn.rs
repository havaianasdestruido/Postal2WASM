//! Pawn do jogador para a demonstracao jogavel da Phase 07 — logica pura.
//!
//! Fisica cinematica simples (sem motor de fisica completo — o Karma fica
//! para a Phase 08): gravidade, chao, pulo com impulso, agachar (baixa a
//! camera) e corrida. A camera fica no olho do pawn (`eye_position`).
//!
//! Espaco UE2: X frente, Y esquerda, Z cima.

use crate::renderer::math::{vec3_add, vec3_scale, Vec3};

/// Constantes fisicas do pawn (unidades UE2 = cm).
pub const GRAVITY: f32 = -2200.0;
/// Impulso do pulo (unidades/s).
pub const JUMP_VELOCITY: f32 = 780.0;
/// Velocidade de andar (unidades/s).
pub const WALK_SPEED: f32 = 420.0;
/// Multiplicador correndo (Shift).
pub const SPRINT_MULTIPLIER: f32 = 1.9;
/// Multiplicador agachado (Ctrl).
pub const CROUCH_MULTIPLIER: f32 = 0.45;
/// Altura do olho em pe (unidades UE2).
pub const EYE_HEIGHT: f32 = 160.0;
/// Altura do olho agachado.
pub const CROUCH_EYE_HEIGHT: f32 = 80.0;
/// Aceleracao horizontal (unidades/s^2).
pub const ACCEL: f32 = 4000.0;
/// Friccao no chao (1/s).
pub const FRICTION: f32 = 10.0;

/// Pawn do jogador (posicao = pes, no chao).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pawn {
    pub position: Vec3,
    pub velocity: Vec3,
    pub on_ground: bool,
    pub crouching: bool,
    /// Altura do chao local (z do chao sob o pawn).
    pub ground_z: f32,
}

impl Default for Pawn {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            velocity: [0.0, 0.0, 0.0],
            on_ground: true,
            crouching: false,
            ground_z: 0.0,
        }
    }
}

/// Eixos de entrada do tick: `(forward, strafe)` em `-1..=1`, alem de
/// `jump` (borda de subida) e `sprint`/`crouch` (segurados).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PawnInput {
    pub forward: f32,
    pub strafe: f32,
    pub jump: bool,
    pub sprint: bool,
    pub crouch: bool,
}

impl Pawn {
    pub fn new(position: Vec3) -> Self {
        Self {
            position,
            ..Self::default()
        }
    }

    /// Posicao dos olhos (camera).
    pub fn eye_position(&self) -> Vec3 {
        let eye = if self.crouching {
            CROUCH_EYE_HEIGHT
        } else {
            EYE_HEIGHT
        };
        [self.position[0], self.position[1], self.position[2] + eye]
    }

    /// Velocidade horizontal maxima conforme estado.
    pub fn max_speed(&self) -> f32 {
        let mut s = WALK_SPEED;
        if self.sprint {
            s *= SPRINT_MULTIPLIER;
        }
        if self.crouching {
            s *= CROUCH_MULTIPLIER;
        }
        s
    }

    /// Avanca a fisica em `dt` segundos.
    ///
    /// `move_dir` e a direcao horizontal desejada no espaco do mundo
    /// (ja rotacionada pelo yaw da camera), normalizada ou zero.
    pub fn step(&mut self, input: &PawnInput, move_dir: Vec3, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.crouching = input.crouch;

        // Pulo (so no chao).
        if input.jump && self.on_ground {
            self.velocity[2] = JUMP_VELOCITY;
            self.on_ground = false;
        }

        // Direcao desejada horizontal.
        let wish_len = (move_dir[0] * move_dir[0] + move_dir[1] * move_dir[1]).sqrt();
        let max_speed = self.max_speed();

        if wish_len > 1e-6 {
            let wish = vec3_scale(move_dir, 1.0 / wish_len);
            // Acelera ate a velocidade maxima na direcao desejada.
            let current = [self.velocity[0], self.velocity[1]];
            let cur_along = current[0] * wish[0] + current[1] * wish[1];
            let add = (max_speed - cur_along).max(0.0).min(ACCEL * dt);
            self.velocity[0] += wish[0] * add;
            self.velocity[1] += wish[1] * add;
        } else if self.on_ground {
            // Friccao no chao.
            let f = (FRICTION * dt).min(1.0);
            self.velocity[0] -= self.velocity[0] * f;
            self.velocity[1] -= self.velocity[1] * f;
        }

        // Limita a velocidade horizontal.
        let h_speed = (self.velocity[0] * self.velocity[0] + self.velocity[1] * self.velocity[1]).sqrt();
        if h_speed > max_speed && h_speed > 1e-6 {
            let k = max_speed / h_speed;
            self.velocity[0] *= k;
            self.velocity[1] *= k;
        }

        // Gravidade.
        self.velocity[2] += GRAVITY * dt;

        // Integra.
        self.position = vec3_add(
            self.position,
            vec3_scale(self.velocity, dt),
        );

        // Chao.
        if self.position[2] <= self.ground_z {
            self.position[2] = self.ground_z;
            if !self.on_ground && self.velocity[2] < -600.0 {
                // Aterrissagem forte (o chamador toca o som de land).
                self.velocity[2] = 0.0;
                self.on_ground = true;
            } else if self.velocity[2] < 0.0 {
                self.velocity[2] = 0.0;
            }
            self.on_ground = true;
        } else if self.position[2] > self.ground_z + 1.0 {
            self.on_ground = false;
        }
    }

    /// Velocidade horizontal atual (para passos/som).
    pub fn horizontal_speed(&self) -> f32 {
        (self.velocity[0] * self.velocity[0] + self.velocity[1] * self.velocity[1]).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_forward() -> Vec3 {
        [1.0, 0.0, 0.0]
    }

    #[test]
    fn gravity_pulls_pawn_to_the_ground() {
        let mut p = Pawn::new([0.0, 0.0, 500.0]);
        p.on_ground = false;
        for _ in 0..120 {
            p.step(&PawnInput::default(), [0.0, 0.0, 0.0], 1.0 / 60.0);
        }
        assert!(p.on_ground);
        assert_eq!(p.position[2], 0.0);
        assert_eq!(p.velocity[2], 0.0);
    }

    #[test]
    fn jump_rises_then_lands() {
        let mut p = Pawn::new([0.0, 0.0, 0.0]);
        let jump = PawnInput {
            jump: true,
            ..PawnInput::default()
        };
        p.step(&jump, [0.0, 0.0, 0.0], 1.0 / 60.0);
        assert!(!p.on_ground);
        let mut peak = 0.0f32;
        for _ in 0..240 {
            let inp = PawnInput::default();
            p.step(&inp, [0.0, 0.0, 0.0], 1.0 / 60.0);
            peak = peak.max(p.position[2]);
        }
        assert!(peak > 100.0, "pico do pulo={peak}");
        assert!(p.on_ground, "volta ao chao");
        assert_eq!(p.position[2], 0.0);
    }

    #[test]
    fn double_jump_is_not_allowed() {
        let mut p = Pawn::new([0.0, 0.0, 0.0]);
        let jump = PawnInput {
            jump: true,
            ..PawnInput::default()
        };
        p.step(&jump, [0.0, 0.0, 0.0], 1.0 / 60.0);
        let vz_after_first = p.velocity[2];
        // Segundo pulo no ar nao deve renforcer.
        p.step(&jump, [0.0, 0.0, 0.0], 1.0 / 60.0);
        assert!(p.velocity[2] < vz_after_first, "sem double jump");
    }

    #[test]
    fn walk_moves_forward_and_sprint_is_faster() {
        let mut p = Pawn::new([0.0, 0.0, 0.0]);
        let walk = PawnInput {
            forward: 1.0,
            ..PawnInput::default()
        };
        for _ in 0..60 {
            p.step(&walk, dir_forward(), 1.0 / 60.0);
        }
        let walk_x = p.position[0];
        assert!(walk_x > 100.0, "andou {walk_x}");

        let mut p2 = Pawn::new([0.0, 0.0, 0.0]);
        let sprint = PawnInput {
            forward: 1.0,
            sprint: true,
            ..PawnInput::default()
        };
        for _ in 0..60 {
            p2.step(&sprint, dir_forward(), 1.0 / 60.0);
        }
        assert!(p2.position[0] > walk_x * 1.5, "corre mais longe");
    }

    #[test]
    fn crouch_lowers_the_eye_and_slows() {
        let mut p = Pawn::new([0.0, 0.0, 0.0]);
        assert_eq!(p.eye_position()[2], EYE_HEIGHT);
        let crouch = PawnInput {
            forward: 1.0,
            crouch: true,
            ..PawnInput::default()
        };
        for _ in 0..60 {
            p.step(&crouch, dir_forward(), 1.0 / 60.0);
        }
        assert!(p.crouching);
        assert_eq!(p.eye_position()[2], CROUCH_EYE_HEIGHT);
        assert!(p.max_speed() < WALK_SPEED);
    }

    #[test]
    fn strafe_moves_sideways() {
        let mut p = Pawn::new([0.0, 0.0, 0.0]);
        // Strafe para a direita no UE2 = -Y.
        let inp = PawnInput {
            strafe: 1.0,
            ..PawnInput::default()
        };
        for _ in 0..60 {
            p.step(&inp, [0.0, -1.0, 0.0], 1.0 / 60.0);
        }
        assert!(p.position[1] < -100.0, "strafe direita y={}", p.position[1]);
        assert!(p.position[0].abs() < 5.0);
    }

    #[test]
    fn zero_dt_keeps_pawn_still() {
        let mut p = Pawn::new([10.0, 20.0, 0.0]);
        p.step(
            &PawnInput {
                forward: 1.0,
                jump: true,
                ..PawnInput::default()
            },
            dir_forward(),
            0.0,
        );
        assert_eq!(p.position, [10.0, 20.0, 0.0]);
        assert!(p.on_ground);
    }
}
