//! Sessao de jogo (Fase 07): o loop de simulacao do jogador.
//!
//! Junta as pecas da fase num passo de tick fixo (30/60 Hz):
//!
//! ```text
//! InputSource::begin_tick ──► execs (Jump/Fire/Reload/Use) ──► VM
//!        │ aBase*/bRun/bDuck
//!        ├──► PlayerInputState ──► process_player_input (aForward/aStrafe/aLookUp)
//!        │                                  │
//!        │                                  ├──► inject_into_vm (PlayerController)
//!        │                                  └──► step_player (fisica do Pawn)
//!        ├──► WeaponState::tick/try_fire ──► AimState/shot_direction/trace_shot
//!        │                                  └──► AudioBridge::play_sound (tiro/impacto)
//!        └──► WeaponView::update (bob/recuo/flash)
//! ```
//!
//! O `PlayerSession` **nao** conhece DOM nem WebGPU: ele recebe eventos, um
//! `WorldCollider` e o relogio do mixer. No navegador o `app.rs` chama
//! [`PlayerSession::tick`] uma vez por passo fixo e desenha com o `alpha` de
//! interpolacao; nos testes roda no host.
//!
//! Estado de render: a camera do jogo vive aqui como `GameCamera`
//! (posicao/rotador do tick atual e do anterior) para o render interpolar
//! sem "dessincronia".
use crate::audio::bridge::{AudioBridge, PlaySoundRequest, SoundSlot};
use crate::player::movement::{step_player, MoveInputs, MovementConfig, PlayerBody, WorldCollider};
use crate::player::shooting::{
    look_direction, pick_assist_target, shot_direction, trace_shot, AimState, AimTarget,
    ImpactKind, ShotHit, ShotTarget, WeaponState, WeaponView,
};
use crate::renderer::math::{vec3, vec3_add, vec3_scale, vec3_sub, Vec3};
use crate::renderer::scene::Aabb;
use crate::vm::value::{rotator_axes, ObjectId};

/// Escala do `PlayerMove` do UE2 (`32 * DeltaTime` a ~60 Hz) normalizada
/// para uma taxa: 32 URU por passo de 1/60 s = 1920 URU/s.
pub const URU_PER_SEC_PER_AXIS: f32 = 32.0 * 60.0;

/// Camera do jogo em espaco UE2 (posicao + rotador `(pitch, yaw, roll)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameCamera {
    /// Posicao do olho (pes + altura dos olhos).
    pub position: [i32; 3],
    /// Rotador UE2 em URU.
    pub rotation: (i32, i32, i32),
}

impl Default for GameCamera {
    fn default() -> Self {
        Self {
            position: [0, 0, 0],
            rotation: (0, 0, 0),
        }
    }
}

impl GameCamera {
    pub fn from_f32(position: Vec3, rotation: (i32, i32, i32)) -> Self {
        Self {
            position: [
                position[0].round() as i32,
                position[1].round() as i32,
                position[2].round() as i32,
            ],
            rotation,
        }
    }

    pub fn eye(&self) -> Vec3 {
        vec3(
            self.position[0] as f32,
            self.position[1] as f32,
            self.position[2] as f32,
        )
    }

    /// Eixos `(frente, direita, cima)` da camera.
    pub fn axes(&self) -> (Vec3, Vec3, Vec3) {
        let (x, y, z) = rotator_axes(self.rotation.0, self.rotation.1, self.rotation.2);
        (
            vec3(x.0, x.1, x.2),
            vec3(y.0, y.1, y.2),
            vec3(z.0, z.1, z.2),
        )
    }

    /// Direcao de olhar (frente).
    pub fn forward(&self) -> Vec3 {
        self.axes().0
    }

    /// `true` quando a camera esta no mesmo estado (sem atualizacao).
    pub fn same_as(&self, other: &Self) -> bool {
        self.position == other.position && self.rotation == other.rotation
    }
}

/// Alvo de tiro do mundo (actor UE2 com `bProjTarget`/`Damageable`).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionTarget {
    pub name: String,
    pub bounds: Aabb,
    pub damageable: bool,
    /// `ObjectId` na VM (quando o alvo e um actor real).
    pub actor: ObjectId,
}

/// Opcoes da sessao (`User.ini`/`Postal2.ini`).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionConfig {
    pub movement: MovementConfig,
    /// `PlayerController.AimingHelp` (`bAimingHelp`): 0 desliga o auto-aim.
    pub aim_assist: f32,
    /// Cone do auto-aim em graus (o `AdjustAim` do fork usa ~15°).
    pub aim_cone_deg: f32,
    /// `SoundRadius` do tiro (`TransientSoundRadius`).
    pub shot_sound_radius: f32,
    /// Toca o som de tiro mesmo sem asset no banco (skip = silencioso).
    pub play_shot_sounds: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            movement: MovementConfig::default(),
            aim_assist: 0.35,
            aim_cone_deg: 12.0,
            shot_sound_radius: 512.0,
            play_shot_sounds: true,
        }
    }
}

/// Resultado observavel de um tick (HUD/testes/smoke).
#[derive(Debug, Clone, PartialEq)]
pub struct TickReport {
    /// Tiros disparados neste tick.
    pub shots: u32,
    /// Impactos (o primeiro de cada tiro).
    pub hits: Vec<ShotHit>,
    /// `true` quando o pulo comecou neste tick.
    pub jumped: bool,
    /// `true` quando pousou neste tick.
    pub landed: bool,
    /// Execs que foram para a VM (nomes).
    pub execs: Vec<String>,
    /// Custo do tick (s).
    pub dt: f32,
}

impl TickReport {
    pub fn empty(dt: f32) -> Self {
        Self {
            shots: 0,
            hits: Vec::new(),
            jumped: false,
            landed: false,
            execs: Vec::new(),
            dt,
        }
    }
}

/// Sessao de jogo (estado do jogador + armas + audio da fase).
pub struct PlayerSession {
    pub config: SessionConfig,
    pub body: PlayerBody,
    pub camera: GameCamera,
    /// Camera do tick anterior (interpolacao do render).
    pub prev_camera: GameCamera,
    pub weapon: WeaponState,
    pub view: WeaponView,
    pub aim: AimState,
    /// Alvos do mundo (raycast das balas).
    pub targets: Vec<SessionTarget>,
    /// `Pawn`/`Controller` da VM (injetados a cada tick).
    pub controller: ObjectId,
    pub pawn: ObjectId,
    /// Tempo total simulado (s).
    pub elapsed: f32,
    /// Tiros desde o inicio (HUD/diagnostico).
    pub shots_fired: u64,
    /// Rolagem deterministica do espalhamento (LCG proprio).
    spread_rng: u32,
    /// Nome da zona atual (reverb por zona).
    pub zone_name: String,
    /// Restos fracionarios da rotacao (`yaw`/`pitch`) entre ticks.
    yaw_accum: f32,
    pitch_accum: f32,
}

impl Default for PlayerSession {
    fn default() -> Self {
        Self::new(SessionConfig::default())
    }
}

impl PlayerSession {
    pub fn new(config: SessionConfig) -> Self {
        Self {
            config,
            body: PlayerBody::new([0.0, 0.0, 0.0]),
            camera: GameCamera::default(),
            prev_camera: GameCamera::default(),
            weapon: WeaponState::pistol(),
            view: WeaponView::default(),
            aim: AimState::default(),
            targets: Vec::new(),
            controller: ObjectId::NONE,
            pawn: ObjectId::NONE,
            elapsed: 0.0,
            shots_fired: 0,
            spread_rng: 0x9E37_79B9,
            zone_name: String::new(),
            yaw_accum: 0.0,
            pitch_accum: 0.0,
        }
    }

    /// Spawn: posiciona o jogador no `PlayerStart` e orienta a camera.
    pub fn spawn(&mut self, position: Vec3, rotation: (i32, i32, i32)) {
        self.body = PlayerBody::new(position);
        self.camera = GameCamera::from_f32(self.body.eye_position(&self.config.movement), rotation);
        self.prev_camera = self.camera;
        self.aim.direction = look_direction(rotation.0, rotation.1);
        self.aim.origin = self.camera.eye();
    }

    /// Arma atual (troca no `NextWeapon`/`PrevWeapon`/pickup).
    pub fn set_weapon(&mut self, weapon: WeaponState) {
        self.weapon = weapon;
        self.view = WeaponView::default();
    }

    /// Avanca explicitamente a arma (o tick tambem faz, via `weapon.tick`).
    pub fn advance_weapon(&mut self, dt: f32) {
        let _ = self.weapon.tick(dt);
    }

    /// Ponto de mira do tiro: `projStart` do UE2 (olho + offset da arma).
    pub fn shot_origin(&self) -> Vec3 {
        let eye = self.camera.eye();
        let (_, right, up) = self.camera.axes();
        vec3_add(vec3_add(eye, vec3_scale(right, 8.0)), vec3_scale(up, -6.0))
    }

    /// Direcao do disparo com auto-aim (`AdjustAim`) e espalhamento.
    pub fn compute_shot(&mut self) -> Vec3 {
        let origin = self.shot_origin();
        let look = self.camera.forward();
        let targets: Vec<AimTarget> = self
            .targets
            .iter()
            .map(|t| AimTarget {
                center: t.bounds.center(),
                radius: t.bounds.radius(),
            })
            .collect();
        let assist = if self.config.aim_assist > 0.0 {
            pick_assist_target(
                origin,
                look,
                &targets,
                self.config.aim_cone_deg,
                self.weapon.max_range,
            )
        } else {
            None
        };
        self.aim.assist_target = assist.map(|t| t.center);
        // Rolagem deterministica (mesma sequencia em qualquer navegador).
        self.spread_rng = self
            .spread_rng
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        let roll = (self.spread_rng >> 8) as f32 / 16_777_216.0;
        let dir = shot_direction(
            origin,
            look,
            assist,
            self.config.aim_assist,
            self.weapon.spread_deg,
            roll,
        );
        self.aim.direction = dir;
        self.aim.origin = origin;
        dir
    }

    /// Faz o raycast do tiro nos alvos do mundo.
    pub fn trace(&self) -> Option<ShotHit> {
        let shot_targets: Vec<ShotTarget> = self
            .targets
            .iter()
            .map(|t| ShotTarget {
                name: t.name.clone(),
                bounds: t.bounds,
                damageable: t.damageable,
                distance: 0.0,
            })
            .collect();
        trace_shot(
            self.aim.origin,
            self.aim.direction,
            &shot_targets,
            self.weapon.max_range,
            self.weapon.damage,
        )
    }

    /// Um passo de simulacao (tick fixo).
    ///
    /// * `inputs` — eixos ja processados pelo `PlayerInput`;
    /// * `world` — colisor do mapa;
    /// * `audio` — ponte de audio (opcional) para os sons de tiro/impacto;
    /// * `fire_pressed`/`fire_held` — estado do botao de tiro neste tick.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        inputs: &crate::input::inject::ProcessedInput,
        jump: bool,
        world: &dyn WorldCollider,
        mut audio: Option<&mut AudioBridge>,
        fire_pressed: bool,
        fire_held: bool,
        dt: f32,
    ) -> TickReport {
        let mut report = TickReport::empty(dt);
        if !dt.is_finite() || dt <= 0.0 {
            return report;
        }
        self.prev_camera = self.camera;
        self.elapsed += dt;

        // 1. Fisica do `Pawn` (walking/falling/duck/ladder).
        let move_inputs = MoveInputs::from_axes(
            (inputs.a_forward, inputs.a_strafe, inputs.a_up),
            !inputs.b_run,
            inputs.b_duck,
            jump,
        );
        let yaw = self.camera.rotation.1;
        step_player(
            &mut self.body,
            &self.config.movement,
            world,
            move_inputs,
            yaw,
            dt,
        );
        report.jumped = self.body.just_jumped;
        report.landed = self.body.just_landed;

        // 2. Camera: o olhar vem de `aTurn`/`aLookUp` (PlayerInput) e o
        //    `PlayerMove` do UE2 aplica no `ViewRotation`.
        self.update_camera(inputs, dt);

        // 3. Ouvinte do audio na camera deste tick (antes de tocar qualquer
        //    som, senao o pan/atenuação usaria a posicao do tick anterior).
        let zone = self.zone_name.clone();
        let (eye, yaw) = (self.camera.eye(), self.camera.rotation.1);
        if let Some(audio) = audio.as_deref_mut() {
            if zone.is_empty() {
                audio.mixer.set_listener(eye, yaw);
            } else {
                audio.update_space(&zone, eye, yaw);
            }
        }

        // 4. Arma: cadencia/recarga + tiro.
        let (reload_done, _) = self.weapon.tick(dt);
        if reload_done {
            run_sound(
                audio.as_deref_mut(),
                &self.weapon.reload_sound,
                self.body.position,
                0.6,
                256.0,
                1.0,
            );
        }
        let fired = self.weapon.try_fire(fire_pressed, fire_held);
        if fired {
            let _direction = self.compute_shot();
            let hit = self.trace();
            if let Some(audio) = audio {
                let sound_request = self.shot_sound_requests(&hit);
                for (request, position) in sound_request {
                    let _ = audio.play_sound(&request, position);
                }
            }
            report.shots += 1;
            self.shots_fired += 1;
            if let Some(hit) = hit {
                report.hits.push(hit);
            }
        }

        // 5. Viewmodel (bob/recuo/flash) e animacao da recarga.
        let speed = self.body.horizontal_speed();
        self.view.update(
            dt,
            speed,
            self.body.on_ground(),
            fired,
            self.weapon.reload_fraction(),
            self.elapsed,
        );

        report
    }

    /// Aplica `aTurn`/`aLookUp` na rotacao da camera (limite de pitch ±90°).
    fn update_camera(&mut self, inputs: &crate::input::inject::ProcessedInput, dt: f32) {
        // `PlayerController.PlayerMove` do UE2:
        //
        // ```text
        // ViewRotation.Yaw   += 32 * DeltaTime * aTurn
        // ViewRotation.Pitch += 32 * DeltaTime * aLookUp
        // ```
        //
        // O `32 * DeltaTime` foi escrito para o tick de ~60 Hz do motor, onde
        // vale 32 URU por passo. Aqui ele e normalizado para uma **taxa**
        // (`URU_PER_SEC_PER_AXIS`), senao a mira giraria metade da velocidade
        // no tick de 30 Hz e um `dt` grande (aba voltando) daria um salto.
        let yaw_delta = inputs.a_turn * dt * URU_PER_SEC_PER_AXIS;
        let pitch_delta = inputs.a_look_up * dt * URU_PER_SEC_PER_AXIS;
        // Rotacao por tick arredondada: mantem o acumulo suave entre ticks
        // (o valor float pequeno seria truncado para 0 em ticks rapidos).
        self.yaw_accum += yaw_delta;
        self.pitch_accum += pitch_delta;
        let yaw_steps = self.yaw_accum.trunc();
        let pitch_steps = self.pitch_accum.trunc();
        self.yaw_accum -= yaw_steps;
        self.pitch_accum -= pitch_steps;
        self.camera.rotation.1 = self
            .camera
            .rotation
            .1
            .wrapping_add(yaw_steps.clamp(-1.0e6, 1.0e6) as i32);
        self.camera.rotation.0 =
            (self.camera.rotation.0 + pitch_steps.clamp(-1.0e6, 1.0e6) as i32).clamp(-16384, 16384);
        let eye = self.body.eye_position(&self.config.movement);
        self.camera.position = [
            eye[0].round() as i32,
            eye[1].round() as i32,
            eye[2].round() as i32,
        ];
        self.aim.origin = eye;
    }

    /// Sons de um tiro: disparo (2D no jogador) e impacto (3D no ponto).
    ///
    /// Devolve os `PlaySoundRequest` em vez de tocar direto para o chamador
    /// (o `tick`) decidir quando pegar a ponte emprestada.
    fn shot_sound_requests(&self, hit: &Option<ShotHit>) -> Vec<(PlaySoundRequest, Vec3)> {
        if !self.config.play_shot_sounds {
            return Vec::new();
        }
        let mut out = Vec::new();
        let sound = if self.weapon.fire_sound.is_empty() {
            "Weapons.DefaultFire".to_string()
        } else {
            self.weapon.fire_sound.clone()
        };
        out.push((
            PlaySoundRequest {
                asset: sound,
                slot: SoundSlot::Misc,
                volume: 0.8,
                radius: self.config.shot_sound_radius,
                pitch: 1.0,
                attenuate: false,
                is_none: false,
            },
            self.camera.eye(),
        ));
        if let Some(hit) = hit {
            let asset = match ImpactKind::from_hit(&Some(hit.clone())) {
                ImpactKind::Blood => "Weapons.BulletHitFlesh",
                ImpactKind::Sparks => "Weapons.BulletHitWall",
                ImpactKind::None => return out,
            };
            out.push((
                PlaySoundRequest {
                    asset: asset.to_string(),
                    slot: SoundSlot::Misc,
                    volume: 0.7,
                    radius: 256.0,
                    pitch: 1.0,
                    attenuate: true,
                    is_none: false,
                },
                hit.point,
            ));
        }
        out
    }

    /// Recalcula os alvos do mundo a partir da VM (atores com colisao).
    ///
    /// Chamado no boot do mapa e quando um actor nasce/morre. Usa apenas
    /// propriedades que a VM ja mantem (`Location`, `CollisionRadius`,
    /// `CollisionHeight`, `bCollideActors`, `bProjTarget`).
    pub fn refresh_targets_from_vm(&mut self, vm: &crate::vm::VirtualMachine, ignore: ObjectId) {
        self.targets.clear();
        for &aid in &vm.actors {
            if aid == ignore || vm.is_actor_deleted(aid) {
                continue;
            }
            let Some(obj) = vm.heap.get(aid) else {
                continue;
            };
            let collide = obj.get_prop("bCollideActors").is_some_and(|v| v.as_bool());
            if !collide {
                continue;
            }
            let loc = obj
                .get_prop("Location")
                .map(|v| v.as_vector())
                .unwrap_or((0.0, 0.0, 0.0));
            let radius = obj
                .get_prop("CollisionRadius")
                .map(|v| v.as_float())
                .unwrap_or(32.0)
                .max(1.0);
            let height = obj
                .get_prop("CollisionHeight")
                .map(|v| v.as_float())
                .unwrap_or(64.0)
                .max(1.0);
            let damageable = obj.get_prop("bProjTarget").is_some_and(|v| v.as_bool());
            let name = obj
                .get_prop("Tag")
                .map(|v| v.as_name())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| obj.class_name.clone());
            self.targets.push(SessionTarget {
                name,
                bounds: Aabb::from_min_max(
                    [loc.0 - radius, loc.1 - radius, loc.2 - height],
                    [loc.0 + radius, loc.1 + radius, loc.2 + height],
                ),
                damageable,
                actor: aid,
            });
        }
    }

    /// Camera interpolada para o render (`alpha` 0..1 do `GameClock`).
    pub fn render_camera(&self, alpha: f32) -> GameCamera {
        let a = alpha.clamp(0.0, 1.0);
        let lerp_i = |from: i32, to: i32| -> i32 {
            let d = to.wrapping_sub(from);
            // Interpola no caminho curto do rotador (URU e circular).
            let wrapped = ((d + 32768).rem_euclid(65536)) - 32768;
            (from + (wrapped as f32 * a) as i32) & 0xFFFF_FFFFu32 as i32
        };
        let lerp_p = |from: i32, to: i32| from + ((to - from) as f32 * a) as i32;
        GameCamera {
            position: [
                lerp_p(self.prev_camera.position[0], self.camera.position[0]),
                lerp_p(self.prev_camera.position[1], self.camera.position[1]),
                lerp_p(self.prev_camera.position[2], self.camera.position[2]),
            ],
            rotation: (
                lerp_p(self.prev_camera.rotation.0, self.camera.rotation.0),
                lerp_i(self.prev_camera.rotation.1, self.camera.rotation.1),
                self.camera.rotation.2,
            ),
        }
    }

    /// Linhas de HUD de debug da fase (arma, municao, velocidade, audio).
    pub fn hud_lines(&self) -> Vec<String> {
        let p = self.body.position;
        let mut out = vec![
            format!(
                "POS {:.0} {:.0} {:.0} VEL {:.0} {}",
                p[0],
                p[1],
                p[2],
                self.body.horizontal_speed(),
                if self.body.on_ground() { "GND" } else { "AIR" }
            ),
            format!("WPN {}", self.weapon.hud_ammo()),
            self.view.hud_line(),
        ];
        if let Some(f) = self.weapon.reload_fraction() {
            out.push(format!("RELOAD {:.0}%", f * 100.0));
        }
        out
    }

    /// `true` quando o jogador pode atirar agora (HUD/mira).
    pub fn can_fire(&self) -> bool {
        self.weapon.can_fire()
    }

    /// Recarrega (acoes `Reload`/automatico ao esvaziar o pente).
    pub fn reload(&mut self) -> bool {
        self.weapon.begin_reload()
    }

    /// Dispara o `bPressedJump` de uma borda (o `Jump()` do UE2 seta o flag).
    pub fn request_jump(&mut self) {
        self.body.just_jumped = false;
    }
}

fn run_sound(
    audio: Option<&mut AudioBridge>,
    asset: &str,
    position: Vec3,
    volume: f32,
    radius: f32,
    pitch: f32,
) {
    let Some(audio) = audio else {
        return;
    };
    if asset.trim().is_empty() {
        return;
    }
    let request = PlaySoundRequest {
        asset: asset.to_string(),
        slot: SoundSlot::Misc,
        volume,
        radius,
        pitch,
        attenuate: true,
        is_none: false,
    };
    let _ = audio.play_sound(&request, position);
}

/// Helper para testes: caixa de alvo em `(x, y, z)` com meio-tamanho `half`.
pub fn target_box(name: &str, center: Vec3, half: f32, damageable: bool) -> SessionTarget {
    SessionTarget {
        name: name.to_string(),
        bounds: Aabb::from_min_max(
            [center[0] - half, center[1] - half, center[2] - half],
            [center[0] + half, center[1] + half, center[2] + half],
        ),
        damageable,
        actor: ObjectId::NONE,
    }
}

/// Helper para testes: mira a camera exatamente para `target`.
pub fn aim_at(session: &mut PlayerSession, target: Vec3) {
    let eye = session.camera.eye();
    let dir = vec3_sub(target, eye);
    let (pitch, yaw, _) = crate::vm::value::vector_to_rotator(dir[0], dir[1], dir[2]);
    session.camera.rotation = (pitch, yaw, 0);
    session.prev_camera = session.camera;
    session.aim.direction = look_direction(pitch, yaw);
    session.aim.origin = eye;
}

/// Audio de arma por tipo (usado no boot do mapa).
pub fn weapon_for_class(class_name: &str) -> WeaponState {
    let lower = class_name.to_ascii_lowercase();
    if lower.contains("katana") || lower.contains("pipe") || lower.contains("bat") {
        let mut w = WeaponState::katana();
        w.class_name = class_name.to_string();
        w
    } else if lower.contains("m16") || lower.contains("machinegun") || lower.contains("rifle") {
        let mut w = WeaponState::m16();
        w.class_name = class_name.to_string();
        w
    } else if lower.contains("shotgun") {
        let mut w = WeaponState::m16();
        w.class_name = class_name.to_string();
        // Shotgun do Postal 2 e semi-automatica (um tiro por clique).
        w.automatic = false;
        w.fire_interval = 0.75;
        w.mag_size = 8;
        w.mag_ammo = 8;
        w.spread_deg = 4.5;
        w.ammo_per_shot = 1;
        w.damage = 40.0;
        w.fire_sound = "Weapons.ShotgunFire".to_string();
        w.reload_sound = "Weapons.ShotgunReload".to_string();
        w
    } else {
        let mut w = WeaponState::pistol();
        if !class_name.trim().is_empty() {
            w.class_name = class_name.to_string();
        }
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::bindings::GameAction;
    use crate::input::inject::InputSource;
    use crate::player::movement::SimpleWorld;

    fn session() -> PlayerSession {
        let mut s = PlayerSession::default();
        s.spawn([0.0, 0.0, 0.0], (0, 0, 0));
        // Pistola (hitscan, 17 no pente) como no boot do app.
        s.set_weapon(weapon_for_class("Pistol"));
        s
    }

    fn input_forward() -> crate::input::inject::ProcessedInput {
        crate::input::inject::ProcessedInput {
            a_forward: 1.0,
            a_strafe: 0.0,
            a_turn: 0.0,
            a_look_up: 0.0,
            a_up: 0.0,
            b_run: false,
            b_duck: false,
        }
    }

    #[test]
    fn walking_forward_moves_the_body_and_camera() {
        let mut s = session();
        let world = SimpleWorld::room();
        let inputs = input_forward();
        let start = s.body.position;
        for _ in 0..30 {
            s.tick(&inputs, false, &world, None, false, false, 1.0 / 60.0);
        }
        assert!(
            s.body.position[0] > start[0] + 20.0,
            "andou {} unidades",
            s.body.position[0] - start[0]
        );
        // A camera acompanha (olho acima dos pes).
        assert!(s.camera.position[2] > 50);
        // Nada de desvio lateral com uma unica tecla.
        assert!(s.body.position[1].abs() < 1.0);
    }

    #[test]
    fn camera_interpolation_is_between_ticks() {
        let mut s = session();
        let world = SimpleWorld::room();
        let inputs = input_forward();
        s.tick(&inputs, false, &world, None, false, false, 1.0 / 60.0);
        let a = s.render_camera(0.0);
        let b = s.render_camera(0.5);
        let c = s.render_camera(1.0);
        assert_eq!(a, s.prev_camera);
        assert_eq!(c, s.camera);
        assert!(b.position[0] >= a.position[0]);
        assert!(b.position[0] <= c.position[0]);
        // Alpha fora do intervalo nao explode.
        let _ = s.render_camera(-1.0);
        let _ = s.render_camera(4.0);
    }

    #[test]
    fn jump_and_land_are_reported() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput {
            b_run: false,
            ..Default::default()
        };
        // Alguns ticks no chao para assentar.
        for _ in 0..5 {
            s.tick(&idle, false, &world, None, false, false, 1.0 / 60.0);
        }
        let jump = s.tick(&idle, true, &world, None, false, false, 1.0 / 60.0);
        assert!(jump.jumped, "borda de pulo reportada");
        let mut landed = false;
        for _ in 0..200 {
            let r = s.tick(&idle, false, &world, None, false, false, 1.0 / 60.0);
            if r.landed {
                landed = true;
                break;
            }
        }
        assert!(landed, "voltou ao chao");
        assert!(s.body.on_ground());
    }

    #[test]
    fn mouse_turn_rotates_camera_with_pitch_limit() {
        let mut s = session();
        let world = SimpleWorld::room();
        let mut inputs = crate::input::inject::ProcessedInput {
            a_turn: 1.0,
            b_run: false,
            ..Default::default()
        };
        // `URU_PER_SEC_PER_AXIS` = 1920 URU/s: ~9 s de olhar para cima
        // saturam o pitch em +90 graus (16384 URU).
        for _ in 0..600 {
            inputs.a_look_up = 1.0;
            s.tick(&inputs, false, &world, None, false, false, 1.0 / 60.0);
        }
        assert!(s.camera.rotation.1 > 0, "yaw mudou");
        assert_eq!(s.camera.rotation.0, 16384, "pitch limitado em 90 graus");
        inputs.a_look_up = -1.0;
        for _ in 0..1200 {
            s.tick(&inputs, false, &world, None, false, false, 1.0 / 60.0);
        }
        assert_eq!(s.camera.rotation.0, -16384);
    }

    #[test]
    fn firing_spawns_shots_and_respects_cadence() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        // Um tiro por clique, cadencia da pistola 0.12 s.
        let r1 = s.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
        assert_eq!(r1.shots, 1);
        let r2 = s.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
        assert_eq!(r2.shots, 0, "cadencia bloqueia");
        // Segurar o botao na pistola **nao** e automatico (o `bFireOnRelease`
        // do UE2 so dispara na borda); em 20 ticks de 16 ms passam 0.33 s, o
        // que daria ~2 tiros se fosse rajada.
        let mut held_shots = 0;
        for _ in 0..20 {
            let r = s.tick(&idle, false, &world, None, false, true, 1.0 / 60.0);
            held_shots += r.shots;
        }
        assert_eq!(held_shots, 0, "pistola nao e automatica");
        // A M16 e: segurar dispara varias vezes (intervalo de 0.09 s).
        s.set_weapon(weapon_for_class("M16"));
        let mut auto = 0;
        for _ in 0..60 {
            let r = s.tick(&idle, false, &world, None, false, true, 1.0 / 60.0);
            auto += r.shots;
        }
        assert!(auto >= 5, "M16 automatica: {auto} tiros em 1 s");
        assert_eq!(s.shots_fired, 1 + auto as u64);
    }

    #[test]
    fn shot_hits_target_in_front() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        s.targets = vec![target_box("Dude", [400.0, 0.0, 100.0], 40.0, true)];
        aim_at(&mut s, [400.0, 0.0, 100.0]);
        let r = s.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
        assert_eq!(r.shots, 1);
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].target, "Dude");
        assert!(r.hits[0].damage > 0.0);
        // Espingarda de perto nao erra por causa do espalhamento (cone pequeno
        // a 400 unidades).
        assert!(r.hits[0].distance > 300.0 && r.hits[0].distance < 460.0);
    }

    #[test]
    fn target_behind_does_not_block_shot() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        s.targets = vec![
            target_box("Back", [-400.0, 0.0, 100.0], 40.0, true),
            target_box("Front", [400.0, 0.0, 100.0], 40.0, true),
        ];
        aim_at(&mut s, [400.0, 0.0, 100.0]);
        let r = s.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
        assert_eq!(r.hits[0].target, "Front");
    }

    #[test]
    fn empty_mag_stops_firing_until_reload() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        s.weapon.mag_ammo = 1;
        let r = s.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
        assert_eq!(r.shots, 1);
        assert!(s.weapon.mag_empty());
        for _ in 0..10 {
            let r = s.tick(&idle, false, &world, None, true, true, 1.0 / 60.0);
            assert_eq!(r.shots, 0, "pente vazio");
        }
        assert!(s.reload());
        let mut done = false;
        for _ in 0..120 {
            s.tick(&idle, false, &world, None, false, false, 1.0 / 60.0);
            if !s.weapon.reloading() {
                done = true;
                break;
            }
        }
        assert!(done && s.weapon.mag_ammo > 0);
        let r = s.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
        assert_eq!(r.shots, 1, "volta a atirar");
    }

    #[test]
    fn shot_sounds_reach_the_audio_bridge() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        let mut audio = AudioBridge::new();
        s.tick(
            &idle,
            false,
            &world,
            Some(&mut audio),
            true,
            false,
            1.0 / 60.0,
        );
        assert_eq!(audio.mixer.voices().len(), 1, "som de tiro");
        let asset = &audio.mixer.voices()[0].asset;
        assert!(asset.contains("pistol_fire"), "{asset}");
        // Com alvo: som de impacto adicional.
        s.targets = vec![target_box("Wall", [300.0, 0.0, 100.0], 30.0, false)];
        aim_at(&mut s, [300.0, 0.0, 100.0]);
        for _ in 0..12 {
            s.tick(
                &idle,
                false,
                &world,
                Some(&mut audio),
                false,
                false,
                1.0 / 60.0,
            );
        }
        s.tick(
            &idle,
            false,
            &world,
            Some(&mut audio),
            true,
            false,
            1.0 / 60.0,
        );
        let impacts = audio
            .mixer
            .voices()
            .iter()
            .filter(|v| v.asset.contains("BulletHit"))
            .count();
        assert_eq!(impacts, 1, "impacto tocado na posicao do alvo");
    }

    #[test]
    fn sounds_can_be_disabled() {
        let mut s = session();
        s.config.play_shot_sounds = false;
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        let mut audio = AudioBridge::new();
        s.tick(
            &idle,
            false,
            &world,
            Some(&mut audio),
            true,
            false,
            1.0 / 60.0,
        );
        assert!(audio.mixer.voices().is_empty());
    }

    #[test]
    fn zone_reverb_updates() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        let mut audio = AudioBridge::new();
        s.zone_name = "Cave".to_string();
        s.tick(
            &idle,
            false,
            &world,
            Some(&mut audio),
            false,
            false,
            1.0 / 60.0,
        );
        assert_ne!(audio.mixer.reverb, crate::audio::mixer::ReverbPreset::Off);
    }

    #[test]
    fn weapon_factory_maps_class_names() {
        assert!(weapon_for_class("Katana").melee);
        assert_eq!(weapon_for_class("M16").mag_size, 30);
        let shotgun = weapon_for_class("Shotgun");
        assert_eq!(shotgun.mag_size, 8);
        assert!(shotgun.spread_deg > 3.0);
        let pistol = weapon_for_class("");
        assert_eq!(pistol.class_name, "Pistol");
    }

    #[test]
    fn hud_lines_report_weapon_and_position() {
        let s = session();
        let lines = s.hud_lines();
        assert!(lines.iter().any(|l| l.starts_with("POS")));
        assert!(lines.iter().any(|l| l.contains("Pistol")));
    }

    #[test]
    fn tick_is_safe_with_bad_dt_and_empty_targets() {
        let mut s = session();
        let world = SimpleWorld::room();
        let idle = crate::input::inject::ProcessedInput::default();
        assert_eq!(
            s.tick(&idle, false, &world, None, true, false, 0.0).shots,
            0
        );
        assert_eq!(
            s.tick(&idle, false, &world, None, true, false, f32::NAN)
                .shots,
            0
        );
        assert!(s.render_camera(0.5).position[2] > 0);
    }

    #[test]
    fn input_source_drives_the_session() {
        let mut s = session();
        let world = SimpleWorld::room();
        let mut input = InputSource::new();
        input.push_key_code("KeyW", true);
        input.begin_tick();
        let mut moved = 0.0;
        for _ in 0..40 {
            let processed = input.process(1.0 / 60.0);
            s.tick(&processed, false, &world, None, false, false, 1.0 / 60.0);
            moved = s.body.position[0];
        }
        assert!(moved > 20.0, "input -> sessao andou {moved}");
        assert!(input.held(&GameAction::MoveForward));
    }
}
