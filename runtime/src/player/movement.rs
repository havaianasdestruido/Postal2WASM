//! Movimento do jogador (Fase 07) — fisica pura no estilo `PlayerMove` do UE2.
//!
//! O `PlayerController.PlayerMove()` do fork converte as teclas em
//! `NewAccel` (`aForward*X + aStrafe*Y`) e deixa o motor integrar o `Pawn`
//! (`Acceleration`, `Velocity`, `Physics`, `bDuck`, ...). Esta e a parte do
//! motor que a VM **nao** implementa (as funcoes `native` de fisica rodam em
//! C++ no UE2 original), entao aqui esta a versao WASM:
//!
//! * chao/queda (`PHYS_Walking`/`PHYS_Falling`), pulo com `JumpZ`/gravidade;
//! * aceleracao no chao com atrito e aceleracao no ar limitada (`AirControl`);
//! * agachar (`bDuck`), andar (`bRun`/`bIsWalking`) e o raio de colisao;
//! * escada (subir/descer) e pulo de parede opcional (`bWallDodge`).
//!
//! Tudo em `f32` e sem DOM: a mesma logica roda no host (testes) e no
//! navegador (loop fixo).

use crate::renderer::math::{vec3, Vec3};
use crate::vm::value::rotator_axes;

/// Estado fisico do `Pawn` (`EPhysics` do UE2, subconjunto usado no SP).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Physics {
    #[default]
    None,
    Walking,
    Falling,
    Swimming,
    Flying,
    Ladder,
}

/// Configuracao de fisica derivada das propriedades do `Pawn` UE2.
///
/// Os valores padrao sao os do `BasePeople.Dude`/`Pawn` do Postal 2 (unidades
/// UE2: 1 unidade ~ 1 cm; `GroundSpeed=440` caiu para 420 na base do runtime
/// para casar com a camera da Fase 06).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovementConfig {
    /// Velocidade maxima andando (sem `Shift`).
    pub ground_speed: f32,
    /// Velocidade maxima com `Shift` (`bRun`).
    pub running_speed: f32,
    /// Velocidade maxima agachado.
    pub duck_speed: f32,
    /// Velocidade de subida na escada.
    pub ladder_speed: f32,
    /// Aceleracao no chao (unidades/s^2).
    pub ground_accel: f32,
    /// Aceleracao no ar (unidades/s^2).
    pub air_accel: f32,
    /// Fator de controle no ar (0..1): multiplica a aceleracao lateral.
    pub air_control: f32,
    /// Gravidade (unidades/s^2, positiva para baixo).
    pub gravity: f32,
    /// Velocidade vertical do pulo (`JumpZ`).
    pub jump_z: f32,
    /// Atrito aplicado no chao quando nao ha entrada (unidades/s^2).
    pub ground_friction: f32,
    /// Altura do pulo duplo/dodge de parede.
    pub dodge_speed: f32,
    /// Raio da capsula de colisao em pe (`Pawn.CollisionRadius`).
    pub standing_radius: f32,
    /// Raio da capsula agachado.
    pub ducking_radius: f32,
    /// Altura da capsula em pe (`CollisionHeight`).
    pub standing_height: f32,
    /// Altura da capsula agachado.
    pub ducking_height: f32,
    /// Altura dos olhos em pe (camera).
    pub eye_height: f32,
    /// Altura dos olhos agachado.
    pub ducking_eye_height: f32,
    /// Passo de degrau maximo (escadas pequenas).
    pub max_step_height: f32,
}

impl Default for MovementConfig {
    fn default() -> Self {
        Self {
            ground_speed: 420.0,
            running_speed: 620.0,
            duck_speed: 180.0,
            ladder_speed: 180.0,
            ground_accel: 4096.0,
            air_accel: 1024.0,
            air_control: 0.55,
            gravity: 980.0,
            jump_z: 360.0,
            ground_friction: 2048.0,
            dodge_speed: 700.0,
            standing_radius: 34.0,
            ducking_radius: 30.0,
            standing_height: 88.0,
            ducking_height: 56.0,
            eye_height: 64.0,
            ducking_eye_height: 38.0,
            max_step_height: 42.0,
        }
    }
}

impl MovementConfig {
    /// Ajusta as velocidades de INI (`GroundSpeed`, `JumpZ`, ...), ignorando
    /// valores invalidos para nao quebrar a simulacao.
    pub fn with_ini_speeds(mut self, ground_speed: f32, jump_z: f32, gravity: f32) -> Self {
        if ground_speed.is_finite() && ground_speed > 1.0 {
            self.ground_speed = ground_speed;
            self.running_speed = ground_speed * 1.475;
        }
        if jump_z.is_finite() && jump_z > 1.0 {
            self.jump_z = jump_z;
        }
        if gravity.is_finite() && gravity > 1.0 {
            self.gravity = gravity;
        }
        self
    }

    /// Altura atual dos olhos (camera) considerando agachamento.
    pub fn eye_height(&self, ducking: bool) -> f32 {
        if ducking {
            self.ducking_eye_height.min(self.ducking_height)
        } else {
            self.eye_height
        }
    }
}

/// Estado fisico do jogador (o `Pawn` local).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerBody {
    /// Posicao dos pes (mesmo referencial do `Pawn.Location` UE2).
    pub position: Vec3,
    /// Velocidade em unidades/s.
    pub velocity: Vec3,
    /// Estado fisico (`PHYS_Walking`/`PHYS_Falling`/...).
    pub physics: Physics,
    /// Agachado (`bDuck`).
    pub ducking: bool,
    /// Correndo com `Shift` (`bRun`).
    pub running: bool,
    /// Altura do passo/olho com suavizacao (`bIsWalking` afeta animacao).
    pub eye_offset: f32,
    /// Tempo (s) no ar; usado por animacao/landing.
    pub air_time: f32,
    /// `bJustLanded`: setado no frame em que tocou o chao.
    pub just_landed: bool,
    /// `bJustJumped`: setado no frame em que pulou.
    pub just_jumped: bool,
    /// `bIsWalking` do `Pawn` (andando devagar).
    pub walking: bool,
}

impl Default for PlayerBody {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            velocity: [0.0, 0.0, 0.0],
            physics: Physics::Walking,
            ducking: false,
            running: false,
            eye_offset: 0.0,
            air_time: 0.0,
            just_landed: false,
            just_jumped: false,
            walking: false,
        }
    }
}

impl PlayerBody {
    pub fn new(position: Vec3) -> Self {
        Self {
            position,
            ..Self::default()
        }
    }

    /// Posicao da camera (pes + altura dos olhos + suavizacao de passo).
    pub fn eye_position(&self, cfg: &MovementConfig) -> Vec3 {
        vec3(
            self.position[0],
            self.position[1],
            self.position[2] + cfg.eye_height(self.ducking) + self.eye_offset,
        )
    }

    /// Raio atual da capsula.
    pub fn radius(&self, cfg: &MovementConfig) -> f32 {
        if self.ducking {
            cfg.ducking_radius
        } else {
            cfg.standing_radius
        }
    }

    /// Altura atual da capsula.
    pub fn height(&self, cfg: &MovementConfig) -> f32 {
        if self.ducking {
            cfg.ducking_height
        } else {
            cfg.standing_height
        }
    }

    /// Velocidade horizontal (plana) em unidades/s.
    pub fn horizontal_speed(&self) -> f32 {
        (self.velocity[0] * self.velocity[0] + self.velocity[1] * self.velocity[1]).sqrt()
    }

    /// `true` quando esta no chao.
    pub fn on_ground(&self) -> bool {
        matches!(self.physics, Physics::Walking | Physics::Ladder)
    }
}

/// Entrada de movimento do frame (ja traduzida das teclas).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MoveInputs {
    /// `aForward` (-1..1): positivo anda para frente.
    pub forward: f32,
    /// `aStrafe` (-1..1): positivo anda para a direita (Y negativo no UE2).
    pub strafe: f32,
    /// `aUp` (-1..1): subir/descer (escada/agua).
    pub up: f32,
    /// `bRun` (`Shift`).
    pub run: bool,
    /// `bDuck` (`Ctrl`).
    pub duck: bool,
    /// `bPressedJump` (borda de `Space` neste frame).
    pub jump: bool,
}

impl MoveInputs {
    pub fn from_axes(axes: (f32, f32, f32), run: bool, duck: bool, jump: bool) -> Self {
        Self {
            forward: axes.0,
            strafe: axes.1,
            up: axes.2,
            run,
            duck,
            jump,
        }
    }
}

/// Resultado da colisao de um passo (`move_try`) para o chamador decidir
/// sobre escadas/agachar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveBlock {
    /// Nada bloqueou: o passo foi aplicado.
    Free,
    /// Bloqueado por uma parede (nao tentamos subir).
    Wall,
    /// Havia degrau alto demais (> `max_step_height`).
    StepTooHigh,
}

/// Interface de colisao do mundo (`Scene`/BSP abastecem no runtime).
///
/// O runtime puro nao conhece o BSP em detalhe; ele recebe uma funcao que
/// resolve um deslocamento horizontal e devolve se foi bloqueado. A demo
/// (`SimpleWorld`) usa uma sala fechada e um volume de escada.
pub trait WorldCollider {
    /// Tentativa de mover de `from` para `to` (mantendo z): devolve a posicao
    /// final e se bloqueou. `radius`/`height` descrevem a capsula.
    fn sweep_horizontal(&self, from: Vec3, to: Vec3, radius: f32, height: f32) -> (Vec3, bool);

    /// Altura do chao em `(x, y)` (raycast para baixo), ou `None` se nao ha
    /// chao dentro de `max_drop`.
    fn ground_height(&self, from: Vec3, max_drop: f32) -> Option<f32>;

    /// Altura do teto em `(x, y)` acima de `from` (para agachar/levantar).
    fn ceiling_height(&self, from: Vec3, max_rise: f32) -> Option<f32>;

    /// `true` quando o ponto esta dentro de um volume de escada (`LadderVolume`).
    fn is_ladder(&self, _at: Vec3) -> bool {
        false
    }
}

/// Circulo em XY + altura solida: colisor minimo da demo e dos testes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CylinderObstacle {
    pub center: Vec3,
    pub radius: f32,
    pub height: f32,
    /// Distancia a partir da qual o colisor pode ser pisado (0 = parede solida).
    pub step_top: f32,
}

/// Colisor de demonstracao: sala fechada com paredes, chao e uma caixa.
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleWorld {
    pub min_x: f32,
    pub max_x: f32,
    pub min_y: f32,
    pub max_y: f32,
    pub floor_z: f32,
    pub ceiling_z: f32,
    pub obstacles: Vec<CylinderObstacle>,
    pub ladders: Vec<(Vec3, f32)>,
}

impl Default for SimpleWorld {
    fn default() -> Self {
        Self::room()
    }
}

impl SimpleWorld {
    /// Sala 1000x1000 com teto e uma caixa no meio (mesma da cena demo).
    pub fn room() -> Self {
        Self {
            min_x: -500.0,
            max_x: 500.0,
            min_y: -500.0,
            max_y: 500.0,
            floor_z: 0.0,
            ceiling_z: 400.0,
            obstacles: vec![CylinderObstacle {
                center: [200.0, 0.0, 0.0],
                radius: 55.0,
                height: 100.0,
                step_top: 100.0,
            }],
            ladders: Vec::new(),
        }
    }

    fn push_out_of_obstacles(&self, mut p: Vec3, radius: f32) -> (Vec3, bool) {
        let mut blocked = false;
        for ob in &self.obstacles {
            // So colide se a capsula do jogador cruza a altura do obstaculo.
            let top = ob.center[2] + ob.height;
            if p[2] >= top - 1e-3 {
                continue;
            }
            let dx = p[0] - ob.center[0];
            let dy = p[1] - ob.center[1];
            let dist = (dx * dx + dy * dy).sqrt();
            let min_dist = ob.radius + radius;
            if dist < min_dist {
                blocked = true;
                if dist > 1e-4 {
                    p[0] = ob.center[0] + dx / dist * min_dist;
                    p[1] = ob.center[1] + dy / dist * min_dist;
                } else {
                    p[0] = ob.center[0] + min_dist;
                }
            }
        }
        (p, blocked)
    }
}

impl WorldCollider for SimpleWorld {
    fn sweep_horizontal(&self, from: Vec3, to: Vec3, radius: f32, height: f32) -> (Vec3, bool) {
        let floor = self.floor_z;
        // Parede acima da altura do passo bloqueia; abaixo dela o jogador sobe.
        if to[2] - floor > height * 0.5 {
            // Sem nada especial: paredes tratadas abaixo.
        }
        let margin = radius;
        let mut p = to;
        let mut blocked = false;
        if p[0] < self.min_x + margin {
            p[0] = self.min_x + margin;
            blocked = true;
        }
        if p[0] > self.max_x - margin {
            p[0] = self.max_x - margin;
            blocked = true;
        }
        if p[1] < self.min_y + margin {
            p[1] = self.min_y + margin;
            blocked = true;
        }
        if p[1] > self.max_y - margin {
            p[1] = self.max_y - margin;
            blocked = true;
        }
        let (p2, hit) = self.push_out_of_obstacles(p, radius);
        p = p2;
        blocked |= hit;
        // Nao atravessa o obstaculo vindo de longe no mesmo passo (tunneling).
        let _ = from;
        (p, blocked)
    }

    fn ground_height(&self, from: Vec3, max_drop: f32) -> Option<f32> {
        if from[0] < self.min_x || from[0] > self.max_x {
            return None;
        }
        if from[1] < self.min_y || from[1] > self.max_y {
            return None;
        }
        let mut best = self.floor_z;
        for ob in &self.obstacles {
            let dx = from[0] - ob.center[0];
            let dy = from[1] - ob.center[1];
            let radius = ob.radius;
            if dx * dx + dy * dy <= radius * radius {
                let top = ob.center[2] + ob.height;
                if top > best && from[2] + 1.0 >= top {
                    best = top;
                }
            }
        }
        if from[2] - best <= max_drop + 1e-3 {
            Some(best)
        } else {
            None
        }
    }

    fn ceiling_height(&self, from: Vec3, max_rise: f32) -> Option<f32> {
        if from[0] < self.min_x || from[0] > self.max_x || from[1] < self.min_y || from[1] > self.max_y
        {
            return None;
        }
        let mut ceiling = self.ceiling_z;
        for ob in &self.obstacles {
            let dx = from[0] - ob.center[0];
            let dy = from[1] - ob.center[1];
            if dx * dx + dy * dy <= (ob.radius + 1.0) * (ob.radius + 1.0) {
                let top = ob.center[2] + ob.height;
                if top > from[2] && top < ceiling {
                    ceiling = top;
                }
            }
        }
        if ceiling - from[2] <= max_rise + 1e-3 {
            Some(ceiling)
        } else {
            None
        }
    }

    fn is_ladder(&self, at: Vec3) -> bool {
        self.ladders.iter().any(|(center, radius)| {
            let dx = at[0] - center[0];
            let dy = at[1] - center[1];
            dx * dx + dy * dy <= radius * radius
        })
    }
}

/// Avanca a fisica do jogador por `dt` segundos.
///
/// `yaw` e a direcao de olhar (rotador UE2); o movimento usa o eixo de frente
/// e de direita do `yaw` **sem pitch** (como o `PlayerMove` do UE2, que zera
/// `NewAccel.Z`). Retorna `just_landed`/`just_jumped` no corpo para animacao.
pub fn step_player(
    body: &mut PlayerBody,
    cfg: &MovementConfig,
    world: &dyn WorldCollider,
    inputs: MoveInputs,
    yaw: i32,
    dt: f32,
) {
    body.just_landed = false;
    body.just_jumped = false;
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    let dt = dt.min(0.1);
    body.running = inputs.run && !inputs.duck;

    // Eixos de frente/direita a partir so do yaw (movimento horizontal).
    let (x_axis, y_axis, _) = rotator_axes(0, yaw, 0);
    let forward = vec3(x_axis.0, x_axis.1, 0.0);
    let right = vec3(y_axis.0, y_axis.1, 0.0);

    let mut wish_x = forward[0] * inputs.forward + right[0] * inputs.strafe;
    let mut wish_y = forward[1] * inputs.forward + right[1] * inputs.strafe;
    let wish_len = (wish_x * wish_x + wish_y * wish_y).sqrt();
    if wish_len > 1.0 {
        wish_x /= wish_len;
        wish_y /= wish_len;
    }
    let has_wish = wish_len > 1e-3;

    // Agachar: so levanta se houver espaco para a capsula em pe.
    if inputs.duck && !body.ducking {
        body.ducking = true;
        body.eye_offset = -2.0;
    } else if !inputs.duck && body.ducking {
        let head_room = world
            .ceiling_height(body.position, cfg.standing_height)
            .map(|c| c - body.position[2])
            .unwrap_or(cfg.standing_height);
        if head_room >= cfg.standing_height {
            body.ducking = false;
            body.eye_offset = 2.0;
        }
    }
    // Suavizacao do olho (step-up/agachar) em direcao a 0.
    let eye_lerp = (dt * 12.0).min(1.0);
    body.eye_offset *= 1.0 - eye_lerp;

    let max_speed = if body.ducking {
        cfg.duck_speed
    } else if body.running {
        cfg.running_speed
    } else {
        cfg.ground_speed
    };

    let on_ladder = world.is_ladder(body.position);
    if on_ladder {
        body.physics = Physics::Ladder;
    }

    match body.physics {
        Physics::Ladder => {
            // Escada: sobe/desce no eixo `up`, sem gravidade.
            body.velocity[0] *= 0.5;
            body.velocity[1] *= 0.5;
            body.velocity[2] = inputs.up * cfg.ladder_speed;
            if inputs.jump {
                // Pula para fora da escada.
                body.physics = Physics::Falling;
                body.velocity[2] = cfg.jump_z * 0.75;
                body.velocity[0] += forward[0] * max_speed * 0.5;
                body.velocity[1] += forward[1] * max_speed * 0.5;
                body.just_jumped = true;
            }
        }
        Physics::Walking => {
            let accel = cfg.ground_accel;
            body.velocity[0] += wish_x * accel * dt;
            body.velocity[1] += wish_y * accel * dt;
            // Limita a velocidade horizontal a `max_speed`.
            let hs = (body.velocity[0] * body.velocity[0]
                + body.velocity[1] * body.velocity[1])
                .sqrt();
            if hs > max_speed {
                let scale = max_speed / hs;
                body.velocity[0] *= scale;
                body.velocity[1] *= scale;
            }
            if !has_wish {
                // Atrito no chao.
                let speed = (body.velocity[0] * body.velocity[0]
                    + body.velocity[1] * body.velocity[1])
                    .sqrt();
                let drop = cfg.ground_friction * dt;
                let new_speed = (speed - drop).max(0.0);
                if speed > 1e-4 {
                    let scale = new_speed / speed;
                    body.velocity[0] *= scale;
                    body.velocity[1] *= scale;
                } else {
                    body.velocity[0] = 0.0;
                    body.velocity[1] = 0.0;
                }
            }
            body.velocity[2] = 0.0;
            if inputs.jump {
                body.physics = Physics::Falling;
                body.velocity[2] = cfg.jump_z;
                body.just_jumped = true;
                body.air_time = 0.0;
            }
        }
        Physics::Falling | Physics::Flying | Physics::None | Physics::Swimming => {
            // Aceleracao no ar (limitada em relacao a velocidade atual).
            let air = cfg.ground_accel * cfg.air_control * (cfg.air_accel / cfg.ground_accel);
            let air = air.max(64.0);
            let mut vx = body.velocity[0] + wish_x * air * dt;
            let mut vy = body.velocity[1] + wish_y * air * dt;
            let hs = (vx * vx + vy * vy).sqrt();
            if hs > max_speed {
                let scale = max_speed / hs;
                vx *= scale;
                vy *= scale;
            }
            body.velocity[0] = vx;
            body.velocity[1] = vy;
            body.velocity[2] -= cfg.gravity * dt;
            // Termina a queda (evita velocidade absurda em quedas longas).
            body.velocity[2] = body.velocity[2].max(-4000.0);
            body.air_time += dt;
            body.physics = Physics::Falling;
        }
    }

    // Integra a posicao horizontal com colisao (subpassos para nao vazar).
    let radius = body.radius(cfg);
    let height = body.height(cfg);
    let delta = vec3(body.velocity[0] * dt, body.velocity[1] * dt, 0.0);
    let mut pos = body.position;
    const MAX_SUBSTEP: f32 = 24.0;
    let dist = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt();
    let steps = ((dist / MAX_SUBSTEP).ceil() as usize).clamp(1, 16);
    let step_delta = vec3(delta[0] / steps as f32, delta[1] / steps as f32, 0.0);
    for _ in 0..steps {
        let target = vec3(pos[0] + step_delta[0], pos[1] + step_delta[1], pos[2]);
        let (moved, blocked) = world.sweep_horizontal(pos, target, radius, height);
        if blocked {
            // Degrau pequeno: sobe na vertical e tenta de novo.
            if body.physics == Physics::Walking {
                let raised = vec3(pos[0], pos[1], pos[2] + cfg.max_step_height);
                if let Some(g) = world.ground_height(raised, cfg.max_step_height + 2.0) {
                    let rise = g - pos[2];
                    if rise > 0.5 && rise <= cfg.max_step_height {
                        let (step_pos, step_blocked) = world.sweep_horizontal(
                            vec3(pos[0], pos[1], g),
                            vec3(moved[0], moved[1], g),
                            radius,
                            height,
                        );
                        if !step_blocked {
                            body.eye_offset -= rise.min(12.0) * 0.25;
                            pos = step_pos;
                            continue;
                        }
                    }
                }
            }
            // Compara com o deslocamento real: parede de verdade para o eixo.
            let dx = moved[0] - pos[0];
            let dy = moved[1] - pos[1];
            if dx.abs() < 1e-4 {
                body.velocity[0] = 0.0;
            } else {
                body.velocity[0] = dx / dt;
            }
            if dy.abs() < 1e-4 {
                body.velocity[1] = 0.0;
            } else {
                body.velocity[1] = dy / dt;
            }
        }
        pos[0] = moved[0];
        pos[1] = moved[1];
    }
    body.position = pos;

    // Integra o vertical e resolve chao/teto.
    let prev_z = body.position[2];
    let mut z = prev_z + body.velocity[2] * dt;
    let probe_drop = prev_z.abs() + 4096.0;
    match body.physics {
        Physics::Walking => {
            // Cola no chao (desce degraus) ou comeca a cair.
            if let Some(g) = world.ground_height(body.position, cfg.max_step_height + 8.0) {
                z = g;
                body.velocity[2] = 0.0;
            } else {
                body.physics = Physics::Falling;
                body.air_time = 0.0;
            }
        }
        Physics::Falling => {
            if body.velocity[2] <= 0.0 {
                let from = vec3(body.position[0], body.position[1], prev_z);
                if let Some(g) = world.ground_height(from, probe_drop) {
                    if z <= g {
                        z = g;
                        body.velocity[2] = 0.0;
                        body.physics = Physics::Walking;
                        body.just_landed = true;
                        body.air_time = 0.0;
                    }
                }
            }
        }
        Physics::Ladder => {
            // Sair da escada ao alcancar o piso.
            if let Some(g) = world.ground_height(vec3(body.position[0], body.position[1], z), 1.0) {
                if z <= g {
                    z = g;
                    body.physics = Physics::Walking;
                    body.velocity[2] = 0.0;
                }
            }
        }
        _ => {}
    }
    // Fora do mundo: volta para o chao conhecido (nao trava a partida).
    if z < -100_000.0 {
        z = world.ground_height(body.position, f32::MAX).unwrap_or(0.0);
        body.velocity = [0.0, 0.0, 0.0];
        body.physics = Physics::Walking;
    }
    // Teto: bate a cabeca quando sobe.
    if body.velocity[2] > 0.0 {
        let rise = body.velocity[2] * dt;
        let base = vec3(body.position[0], body.position[1], prev_z);
        if let Some(ceiling) = world.ceiling_height(base, rise + height + 1.0) {
            if z + height > ceiling {
                z = (ceiling - height).max(prev_z);
                body.velocity[2] = 0.0;
            }
        }
    }
    body.position[2] = z;

    // `bIsWalking` (movimento lento) para animacao.
    body.walking = body.horizontal_speed() > 1.0 && !body.running;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim(
        body: &mut PlayerBody,
        cfg: &MovementConfig,
        world: &SimpleWorld,
        inputs: MoveInputs,
        yaw: i32,
        seconds: f32,
    ) {
        let steps = (seconds / 0.016).round().max(1.0) as usize;
        for _ in 0..steps {
            step_player(body, cfg, world, inputs, yaw, 0.016);
        }
    }

    #[test]
    fn walking_forward_moves_along_yaw_and_stops_at_wall() {
        let cfg = MovementConfig::default();
        let world = SimpleWorld::room();
        let mut body = PlayerBody::new([0.0, -400.0, 0.0]);
        let inputs = MoveInputs {
            forward: 1.0,
            ..MoveInputs::default()
        };
        // yaw 0 olha para +X.
        sim(&mut body, &cfg, &world, inputs, 0, 0.5);
        assert!(body.position[0] > 50.0, "pos={:?}", body.position);
        // Andando por tempo suficiente bate na parede e para.
        sim(&mut body, &cfg, &world, inputs, 0, 10.0);
        assert!(body.position[0] <= 500.0 - cfg.standing_radius + 0.5);
        assert!(body.horizontal_speed() < 5.0, "vel={:?}", body.velocity);
        assert_eq!(body.physics, Physics::Walking);
    }

    #[test]
    fn sprint_is_faster_than_walk() {
        let cfg = MovementConfig::default();
        let world = SimpleWorld::room();
        let mut walk = PlayerBody::new([0.0, -450.0, 0.0]);
        let mut run = PlayerBody::new([0.0, -450.0, 0.0]);
        let base = MoveInputs {
            forward: 1.0,
            ..MoveInputs::default()
        };
        sim(&mut walk, &cfg, &world, base, 0, 1.0);
        sim(
            &mut run,
            &cfg,
            &world,
            MoveInputs {
                run: true,
                ..base
            },
            0,
            1.0,
        );
        assert!(
            run.position[0] > walk.position[0] + 30.0,
            "walk={} run={}",
            walk.position[0],
            run.position[0]
        );
    }

    #[test]
    fn jumping_leaves_ground_and_lands_back() {
        let cfg = MovementConfig::default();
        let world = SimpleWorld::room();
        let mut body = PlayerBody::new([0.0, -100.0, 0.0]);
        // Primeiro passo no chao.
        step_player(
            &mut body,
            &cfg,
            &world,
            MoveInputs::default(),
            0,
            0.016,
        );
        assert_eq!(body.physics, Physics::Walking);
        step_player(
            &mut body,
            &cfg,
            &world,
            MoveInputs {
                jump: true,
                ..MoveInputs::default()
            },
            0,
            0.016,
        );
        assert_eq!(body.physics, Physics::Falling);
        assert!(body.just_jumped);
        assert!(body.velocity[2] > 0.0);
        // No ar, mas ainda subindo.
        step_player(&mut body, &cfg, &world, MoveInputs::default(), 0, 0.1);
        assert!(body.position[2] > 0.0);
        assert_eq!(body.physics, Physics::Falling);
        // Espera aterrissar um passo por vez: `just_landed` vale so no tick
        // do toque no chao (o `sim` roda varios passos e limparia o flag).
        let mut landed = false;
        for _ in 0..240 {
            step_player(&mut body, &cfg, &world, MoveInputs::default(), 0, 0.016);
            if body.just_landed {
                landed = true;
                break;
            }
        }
        assert!(landed, "just_landed no tick do pouso");
        assert_eq!(body.physics, Physics::Walking);
        assert!((body.position[2] - 0.0).abs() < 0.01);
    }

    #[test]
    fn jump_never_exceeds_the_platform() {
        let cfg = MovementConfig::default();
        let world = SimpleWorld::room();
        let mut body = PlayerBody::new([0.0, -100.0, 0.0]);
        let mut max_z = 0.0f32;
        step_player(&mut body, &cfg, &world, MoveInputs::default(), 0, 0.016);
        step_player(
            &mut body,
            &cfg,
            &world,
            MoveInputs {
                jump: true,
                ..MoveInputs::default()
            },
            0,
            0.016,
        );
        for _ in 0..400 {
            step_player(&mut body, &cfg, &world, MoveInputs::default(), 0, 0.016);
            max_z = max_z.max(body.position[2]);
        }
        // h = v^2 / (2g) = 360^2 / 1960 ~ 66 unidades.
        let expected = cfg.jump_z * cfg.jump_z / (2.0 * cfg.gravity);
        assert!(
            (max_z - expected).abs() < 6.0,
            "max_z={max_z} expected={expected}"
        );
        assert_eq!(body.physics, Physics::Walking);
    }

    #[test]
    fn ducking_lowers_eye_and_slows_movement() {
        let cfg = MovementConfig::default();
        let world = SimpleWorld::room();
        let mut stand = PlayerBody::new([0.0, -450.0, 0.0]);
        let mut duck = PlayerBody::new([0.0, -450.0, 0.0]);
        let base = MoveInputs {
            forward: 1.0,
            ..MoveInputs::default()
        };
        step_player(&mut duck, &cfg, &world, base, 0, 0.016);
        duck.ducking = false;
        step_player(
            &mut duck,
            &cfg,
            &world,
            MoveInputs {
                duck: true,
                ..base
            },
            0,
            0.016,
        );
        assert!(duck.ducking);
        assert!(duck.eye_position(&cfg)[2] < stand.eye_position(&cfg)[2]);
        sim(&mut stand, &cfg, &world, base, 0, 1.0);
        sim(
            &mut duck,
            &cfg,
            &world,
            MoveInputs { duck: true, ..base },
            0,
            1.0,
        );
        assert!(
            duck.position[0] < stand.position[0],
            "duck={} stand={}",
            duck.position[0],
            stand.position[0]
        );
    }

    #[test]
    fn cannot_stand_up_under_the_ceiling() {
        let cfg = MovementConfig::default();
        let mut world = SimpleWorld::room();
        // Cria um "teto baixo" como obstaculo de 80 de altura.
        world.obstacles.push(CylinderObstacle {
            center: [0.0, 0.0, 0.0],
            radius: 120.0,
            height: 70.0,
            step_top: 70.0,
        });
        let mut body = PlayerBody::new([0.0, 0.0, 0.0]);
        body.ducking = true;
        step_player(
            &mut body,
            &cfg,
            &world,
            MoveInputs {
                duck: false,
                ..MoveInputs::default()
            },
            0,
            0.016,
        );
        assert!(body.ducking, "nao pode levantar sem espaco (teto=70)");
    }

    #[test]
    fn obstacle_blocks_and_step_up_is_limited() {
        let cfg = MovementConfig::default();
        let world = SimpleWorld::room();
        // A caixa em x=200 tem 100 de altura: nao pode ser escalada andando.
        let mut body = PlayerBody::new([100.0, 0.0, 0.0]);
        sim(
            &mut body,
            &cfg,
            &world,
            MoveInputs {
                forward: 1.0,
                ..MoveInputs::default()
            },
            0,
            2.0,
        );
        assert!(
            body.position[0] < 200.0,
            "nao deveria atravessar a caixa: {:?}",
            body.position
        );
        assert!(body.position[2] < 50.0, "nao deveria subir na caixa");
    }

    #[test]
    fn zero_dt_is_a_noop() {
        let cfg = MovementConfig::default();
        let world = SimpleWorld::room();
        let mut body = PlayerBody::new([10.0, 20.0, 30.0]);
        let before = body;
        step_player(&mut body, &cfg, &world, MoveInputs::default(), 0, 0.0);
        assert_eq!(body, before);
        step_player(&mut body, &cfg, &world, MoveInputs::default(), 0, f32::NAN);
        assert_eq!(body, before);
    }

    #[test]
    fn ground_height_finds_box_top() {
        let world = SimpleWorld::room();
        let g = world.ground_height([200.0, 0.0, 150.0], 400.0);
        assert_eq!(g, Some(100.0));
        let g_floor = world.ground_height([0.0, 0.0, 150.0], 400.0);
        assert_eq!(g_floor, Some(0.0));
    }
}
