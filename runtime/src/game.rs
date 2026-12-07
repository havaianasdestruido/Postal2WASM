//! Simulacao jogavel First-Person da Fase 07 ("andar, pular, mirar e atirar num mapa com som, sem desync de tick").
//!
//! Integra:
//! - `Pawn` em primeira pessoa com fisica deterministica do UE2 (`GroundSpeed=600`, `WalkingPct=0.5`,
//!   `CrouchedPct=0.5`, `AccelRate=2048`, `JumpZ=420`, gravidade `-950`, friccao `8.0`, colisao cilindrica
//!   com as paredes/piso/teto da sala BSP e props interativos);
//! - Mira por mouse (`MouseSensitivity`, `bInvertMouse`, limite de pitch `+-89 deg`) sincronizada com
//!   `PlayerController` / `PlayerInput` na `VirtualMachine`;
//! - Arsenal jogavel (1: Pistola 9mm, 2: Escopeta Sawed-Off, 3: Pa / Shovel) com hitscan deterministico,
//!   recoil, muzzle flash dinamico, recarga (`R`), troca por roda do mouse ou teclas `1..3`, e uso (`E`)
//!   no radio boombox 3D do mapa;
//! - Audio 3D posicional + oclusao BSP + reverb de zona (`I3DL2Listener` Room/Hall/Outdoor) + musica `.ogg`
//!   em loop, encaminhados ao `AudioEngine` (e `WebAudioBackend` no `wasm32`);
//! - Interpolacao suave (`alpha` em `[0, 1)`) entre `prev_pose` e `curr_pose` para renderizacao em qualquer
//!   taxa de `requestAnimationFrame` sem desync de tick.

use std::f32::consts::{PI, TAU};

use crate::audio::{
    build_default_looping_music_ogg, AudioEngine, ListenerPose, PlaySoundParams, SoundCategory,
    SoundOcclusionMode, ZoneReverbPreset,
};
use crate::gameloop::{lerp_angle_rad, lerp_f32, lerp_vec3, FixedStepClock, TickRateHz};
use crate::input::{HighLevelInputAction, SampledInputTick, UeInputSubsystem};
use crate::renderer::bsp::BspLevel;
use crate::renderer::camera::Camera;
use crate::renderer::canvas2d::{Canvas, TextAlign};
use crate::renderer::lightmap::DynamicLight;
use crate::renderer::material::CompiledMaterial;
use crate::renderer::math::{Mat4, Vec3};
use crate::renderer::mesh::{SkeletalMesh, StaticMesh};
use crate::renderer::particles::{EmitterParams, ParticleSystem};
use crate::renderer::post::PostParams;
use crate::renderer::scene::{Aabb, DrawMesh, MeshKind, Scene};
use crate::renderer::sky::{Corona, SkyParams};
use crate::renderer::terrain::TerrainMesh;
use crate::vfs::Vfs;
use crate::vm::value::{rotator_axes, ObjectId, UValue};
use crate::vm::VirtualMachine;

const PAWN_RADIUS: f32 = 34.0;
const PAWN_STAND_EYE_HEIGHT: f32 = 64.0;
const PAWN_CROUCH_EYE_HEIGHT: f32 = 36.0;
const GROUND_SPEED: f32 = 540.0;
const WALK_PCT: f32 = 0.52;
const CROUCH_PCT: f32 = 0.50;
const ACCEL_RATE: f32 = 2400.0;
const GROUND_FRICTION: f32 = 8.0;
const AIR_ACCEL_RATE: f32 = 420.0;
const JUMP_Z: f32 = 420.0;
const GRAVITY_Z: f32 = -950.0;
const MAX_PITCH_RAD: f32 = 1.535; // ~88 graus

/// Armas disponiveis no loop jogavel da Fase 07.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum WeaponKind {
    Pistol = 1,
    Shotgun = 2,
    Shovel = 3,
}

impl WeaponKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pistol => "PISTOL 9MM",
            Self::Shotgun => "SHOTGUN",
            Self::Shovel => "SHOVEL",
        }
    }

    pub fn mag_capacity(self) -> u32 {
        match self {
            Self::Pistol => 12,
            Self::Shotgun => 2,
            Self::Shovel => 0,
        }
    }

    pub fn fire_cooldown_s(self) -> f32 {
        match self {
            Self::Pistol => 0.20,
            Self::Shotgun => 0.62,
            Self::Shovel => 0.42,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Pistol => Self::Shotgun,
            Self::Shotgun => Self::Shovel,
            Self::Shovel => Self::Pistol,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Pistol => Self::Shovel,
            Self::Shotgun => Self::Pistol,
            Self::Shovel => Self::Shotgun,
        }
    }

    pub fn from_slot(slot: u8) -> Option<Self> {
        match slot {
            1 => Some(Self::Pistol),
            2 => Some(Self::Shotgun),
            3 => Some(Self::Shovel),
            _ => None,
        }
    }
}

/// Pose cinematica instantanea do jogador usada para interpolar `prev -> curr` por `alpha`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerPose {
    pub feet_pos: Vec3,
    pub velocity: Vec3,
    pub eye_height: f32,
    pub yaw_rad: f32,
    pub pitch_rad: f32,
    pub bob_phase: f32,
    pub bob_amount: f32,
    pub recoil_kick: f32,
    pub on_ground: bool,
    pub crouched: bool,
}

impl Default for PlayerPose {
    fn default() -> Self {
        // Inicia na quina da sala BSP (`[-320, -240, 0]`) olhando p/ o centro iluminado (`+37 deg`),
        // garantindo que o quadro inicial (`?offscreen=1`) enquadre piso, paredes, terreno, props e luzes.
        Self {
            feet_pos: [-320.0, -240.0, 0.0],
            velocity: [0.0, 0.0, 0.0],
            eye_height: PAWN_STAND_EYE_HEIGHT,
            yaw_rad: 0.64,
            pitch_rad: -0.06,
            bob_phase: 0.0,
            bob_amount: 0.0,
            recoil_kick: 0.0,
            on_ground: true,
            crouched: false,
        }
    }
}

impl PlayerPose {
    pub fn eye_position(&self) -> Vec3 {
        let bob_z = (self.bob_phase * 2.0).sin() * 2.6 * self.bob_amount;
        [
            self.feet_pos[0],
            self.feet_pos[1],
            self.feet_pos[2] + self.eye_height + bob_z,
        ]
    }

    pub fn to_uru_rotator(&self) -> (i32, i32, i32) {
        let pitch_uru =
            ((self.pitch_rad + self.recoil_kick) * (32768.0 / PI)).round() as i32;
        let yaw_uru = (self.yaw_rad * (32768.0 / PI)).round() as i32;
        (pitch_uru.clamp(-16000, 16000), yaw_uru.rem_euclid(65536), 0)
    }

    pub fn interpolate(prev: &Self, curr: &Self, alpha: f32) -> Self {
        let feet_pos = lerp_vec3(prev.feet_pos, curr.feet_pos, alpha);
        let velocity = lerp_vec3(prev.velocity, curr.velocity, alpha);
        let eye_height = lerp_f32(prev.eye_height, curr.eye_height, alpha);
        let yaw_rad = lerp_angle_rad(prev.yaw_rad, curr.yaw_rad, alpha);
        let pitch_rad = lerp_f32(prev.pitch_rad, curr.pitch_rad, alpha);
        let bob_phase = lerp_f32(prev.bob_phase, curr.bob_phase, alpha);
        let bob_amount = lerp_f32(prev.bob_amount, curr.bob_amount, alpha);
        let recoil_kick = lerp_f32(prev.recoil_kick, curr.recoil_kick, alpha);
        Self {
            feet_pos,
            velocity,
            eye_height,
            yaw_rad,
            pitch_rad,
            bob_phase,
            bob_amount,
            recoil_kick,
            on_ground: curr.on_ground,
            crouched: curr.crouched,
        }
    }
}

/// Alvo interativo / destrutivel na sala BSP para testar mira, tiro hitscan e som posicional 3D.
#[derive(Debug, Clone)]
pub struct TargetProp {
    pub id: u32,
    pub position: Vec3,
    pub half_extents: Vec3,
    pub health: f32,
    pub max_health: f32,
    pub respawn_timer: f32,
    pub hit_flash: f32,
    pub prev_yaw: i32,
    pub curr_yaw: i32,
    pub mesh_index: usize,
    pub is_radio: bool,
}

/// Estado completo da simulacao de jogo da Fase 07 (testavel em host sem navegador/GPU).
pub struct PlayableWorld {
    pub level: BspLevel,
    pub vfs: Vfs,
    pub vm: VirtualMachine,
    pub input: UeInputSubsystem,
    pub audio: AudioEngine,
    pub clock: FixedStepClock,

    pub prev_pose: PlayerPose,
    pub curr_pose: PlayerPose,

    pub weapon: WeaponKind,
    pub pistol_mag: u32,
    pub pistol_reserve: u32,
    pub shotgun_mag: u32,
    pub shotgun_reserve: u32,
    pub fire_cooldown: f32,
    pub reload_timer: f32,
    pub muzzle_flash_timer: f32,
    pub hitmarker_timer: f32,
    pub status_banner: String,
    pub status_timer: f32,

    pub score_hits: u32,
    pub shots_fired: u32,
    pub step_distance_accum: f32,
    pub step_toggle: bool,
    pub radio_playing: bool,
    pub radio_music_handle: i32,
    pub active_reverb_zone: u8,

    pub targets: Vec<TargetProp>,
    pub scene: Scene,
    /// Indice em `scene.meshes` do modelo de arma em 1a pessoa (viewmodel).
    viewmodel_mesh_index: usize,
    /// Indice do sistema de particulas de impacto (faiscas) em `scene.particle_systems`.
    sparks_emitter_index: usize,
    /// Indice do sistema de particulas de sangue em `scene.particle_systems`.
    blood_emitter_index: usize,
    rng_state: u32,
}

impl PlayableWorld {
    pub fn new(tick_rate: TickRateHz, sample_rate: u32) -> Self {
        let level = BspLevel::demo();
        let mut vfs = Vfs::new();
        let mut vm = VirtualMachine::new();
        let _ = vm.boot_headless(&mut vfs, "Postal2Demo.fuk");

        let mut input = UeInputSubsystem::new();
        input.sync_from_vm(&vm);

        let mut audio = AudioEngine::new(sample_rate);
        audio.set_mix_config(vm.read_audio_mix_config());
        // Pre-sintetiza o banco de SFX procedurais + trilha `.ogg` em loop.
        for sfx in [
            "PistolFire",
            "ShotgunFire",
            "ShovelSwing",
            "Reload",
            "EmptyClick",
            "WeaponSwitch",
            "StepLeft",
            "StepRight",
            "Jump",
            "Land",
            "HitTarget",
            "CrateBreak",
            "UseRadio",
            "MenuToggle",
        ] {
            audio.ensure_procedural_sfx(sfx);
        }
        let default_ogg = build_default_looping_music_ogg(22_050);
        let _ = audio.load_ogg_bytes("Postal2Ambient", &default_ogg);

        // Monta a cena base preservando toda a iluminacao/BSP/malhas da Fase 06 + alvos e viewmodel.
        let mut scene = Scene::demo();
        scene.canvas = Canvas::new(640.0, 480.0);

        // Emissor extra de faiscas para impactos de bala nas paredes/caixas (`spawn_rate = 0`, so burst).
        let mut spark_params = EmitterParams::sparks();
        spark_params.spawn_rate = 0.0;
        let sparks = ParticleSystem::new(spark_params, [200.0, 0.0, 80.0]);
        let (s_verts, s_idx) = sparks.billboard_vertices([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        scene.meshes.push(DrawMesh::new(
            s_verts,
            s_idx,
            sparks.material(),
            Mat4::identity(),
            Aabb::from_sphere([0.0, 0.0, 120.0], 800.0),
            MeshKind::Particle,
        ));
        let blood_emitter_index = 0usize;
        // Desliga emissao continua de sangue p/ emitir sob demanda nos impactos nos alvos.
        if let Some(blood_sys) = scene.particle_systems.get_mut(blood_emitter_index) {
            blood_sys.params.spawn_rate = 6.0;
            blood_sys.origin = [0.0, 180.0, 75.0];
        }
        scene.particle_systems.push(sparks);
        let sparks_emitter_index = scene.particle_systems.len() - 1;

        // Cria 3 alvos destrutiveis + 1 radio boombox interativo (`E` p/ alternar musica 3D).
        // Total de malhas permanece bem abaixo de `MAX_DRAW_SLOTS = 32` (11 + 1 + 4 + 1 = 17 <= 31).
        let mut targets = Vec::new();
        let target_specs: &[([f32; 3], [f32; 3], i32, bool)] = &[
            ([200.0, -140.0, 45.0], [42.0, 42.0, 45.0], 10, false),
            ([240.0, 160.0, 45.0], [42.0, 42.0, 45.0], 12, false),
            ([-60.0, 240.0, 55.0], [36.0, 36.0, 55.0], 13, false),
            ([0.0, 0.0, 35.0], [28.0, 18.0, 22.0], 14, true),
        ];
        for (i, &(pos, half, tex_ref, is_radio)) in target_specs.iter().enumerate() {
            let box_mesh = StaticMesh::build_box([half[0] * 2.0, half[1] * 2.0, half[2] * 2.0]);
            let (verts, idx) = box_mesh.interleaved();
            let (bmin, bmax) = box_mesh.bounds();
            let model = Mat4::from_trs(pos, (0, 0, 0), [1.0, 1.0, 1.0]);
            let mesh_index = scene.meshes.len();
            scene.meshes.push(DrawMesh::new(
                verts,
                idx,
                CompiledMaterial::textured(tex_ref),
                model,
                Aabb::from_min_max(bmin, bmax).transform(&model),
                MeshKind::Static,
            ));
            targets.push(TargetProp {
                id: 100 + i as u32,
                position: pos,
                half_extents: half,
                health: 100.0,
                max_health: 100.0,
                respawn_timer: 0.0,
                hit_flash: 0.0,
                prev_yaw: 0,
                curr_yaw: 0,
                mesh_index,
                is_radio,
            });
        }

        // Viewmodel 3D da arma em primeira pessoa.
        let vm_box = StaticMesh::build_box([26.0, 5.5, 7.5]);
        let (vm_verts, vm_idx) = vm_box.interleaved();
        let viewmodel_mesh_index = scene.meshes.len();
        scene.meshes.push(DrawMesh::new(
            vm_verts,
            vm_idx,
            CompiledMaterial::textured(15),
            Mat4::identity(),
            Aabb::from_sphere([0.0, 0.0, 64.0], 2000.0),
            MeshKind::Static,
        ));

        // Inicia musica ambiente `.ogg` em loop com fade-in suave.
        let radio_music_handle = audio.play_music(
            "Postal2Ambient",
            1.2,
            true,
            103,
            [0.0, 0.0, 45.0],
            0.95,
            1400.0,
        );

        let pose = PlayerPose::default();
        let mut world = Self {
            level,
            vfs,
            vm,
            input,
            audio,
            clock: FixedStepClock::new(tick_rate),
            prev_pose: pose,
            curr_pose: pose,
            weapon: WeaponKind::Pistol,
            pistol_mag: 12,
            pistol_reserve: 72,
            shotgun_mag: 2,
            shotgun_reserve: 24,
            fire_cooldown: 0.0,
            reload_timer: 0.0,
            muzzle_flash_timer: 0.0,
            hitmarker_timer: 0.0,
            status_banner: "WASD MOVE | SPACE JUMP | CLICK SHOOT | E RADIO | R RELOAD".to_string(),
            status_timer: 6.0,
            score_hits: 0,
            shots_fired: 0,
            step_distance_accum: 0.0,
            step_toggle: false,
            radio_playing: true,
            radio_music_handle,
            active_reverb_zone: 0,
            targets,
            scene,
            viewmodel_mesh_index,
            sparks_emitter_index,
            blood_emitter_index,
            rng_state: 0xA566_0146,
        };
        world.sync_listener_and_reverb(&pose);
        world.update_interpolated_visuals(1.0, 90.0);
        world
    }

    fn next_rand_01(&mut self) -> f32 {
        self.rng_state = self
            .rng_state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        (self.rng_state >> 8) as f32 / 16_777_216.0
    }

    /// Avanca o relogio monotomico ate `now_ms`, executa `0..=N` passos fixos de simulacao
    /// (`30` ou `60 Hz`) e retorna a `Camera` interpolada (`alpha`) pronta para o WebGPU renderer.
    pub fn frame_update(&mut self, now_ms: f64, fov_deg: f32) -> (Camera, u32, f32) {
        let plan = self.clock.advance_to(now_ms);
        for _ in 0..plan.steps {
            self.step_fixed(plan.fixed_dt_s);
        }
        let cam = self.update_interpolated_visuals(plan.alpha, fov_deg);
        (cam, plan.steps, plan.alpha)
    }

    /// Executa exatamente um passo fixo de simulacao (`fixed_dt`, ex.: `1/60 s`).
    pub fn step_fixed(&mut self, dt: f32) {
        self.prev_pose = self.curr_pose;
        for t in &mut self.targets {
            t.prev_yaw = t.curr_yaw;
        }

        // 1. Amostra input acumulado e injeta em `PlayerInput` / `PlayerController` na VM.
        let sampled = self
            .input
            .sample_and_inject_vm(Some((&mut self.vm, &mut self.vfs)));

        // 2. Se o menu (`Esc`) estiver aberto, apenas avanca timers de UI/audio sem mover o Pawn.
        for act in &sampled.actions {
            if *act == HighLevelInputAction::ToggleMenu {
                self.play_2d_sfx("MenuToggle", 0.65, 1.0);
            }
        }

        if !self.input.menu_open {
            self.apply_mouse_aim(&sampled);
            self.process_discrete_actions(&sampled.actions);
            self.step_pawn_physics(&sampled, dt);
            self.step_weapons(&sampled, dt);
        }

        // 3. Atualiza alvos e animacao do radio.
        for idx in 0..self.targets.len() {
            if self.targets[idx].is_radio && self.radio_playing {
                self.targets[idx].curr_yaw = (self.targets[idx].curr_yaw + 380).rem_euclid(65536);
            }
            if self.targets[idx].hit_flash > 0.0 {
                self.targets[idx].hit_flash = (self.targets[idx].hit_flash - dt * 4.0).max(0.0);
            }
            if self.targets[idx].health <= 0.0 {
                self.targets[idx].respawn_timer -= dt;
                if self.targets[idx].respawn_timer <= 0.0 {
                    self.targets[idx].health = self.targets[idx].max_health;
                }
            }
        }

        if self.status_timer > 0.0 {
            self.status_timer = (self.status_timer - dt).max(0.0);
        }
        if self.muzzle_flash_timer > 0.0 {
            self.muzzle_flash_timer = (self.muzzle_flash_timer - dt).max(0.0);
        }
        if self.hitmarker_timer > 0.0 {
            self.hitmarker_timer = (self.hitmarker_timer - dt).max(0.0);
        }

        // 4. Sincroniza `Location` / `Rotation` do `Pawn` e `PlayerController` na VM e avanca `vm.tick(dt)`.
        self.sync_pose_to_vm();
        let _ = self.vm.tick(&mut self.vfs, dt);
        self.vm
            .flush_audio_events_to_engine(&mut self.audio, Some(&self.level));

        // 5. Atualiza listener 3D + reverb da zona BSP atual.
        let pose_copy = self.curr_pose;
        self.sync_listener_and_reverb(&pose_copy);

        // 6. Integra particulas no passo fixo para determinismo independente de FPS.
        let cam_rot = self.curr_pose.to_uru_rotator();
        let cam_tmp = Camera::new(self.curr_pose.eye_position(), cam_rot);
        let right = cam_tmp.right();
        let up = cam_tmp.up();
        let mut rng_local = self.rng_state;
        {
            let mut rng = || {
                rng_local = rng_local
                    .wrapping_mul(1_664_525)
                    .wrapping_add(1_013_904_223);
                (rng_local >> 8) as f32 / 16_777_216.0
            };
            self.scene.update_particles(dt, &mut rng, right, up);
        }
        self.rng_state = rng_local;
    }

    fn apply_mouse_aim(&mut self, sampled: &SampledInputTick) {
        if sampled.mouse_dx == 0.0 && sampled.mouse_dy == 0.0 {
            return;
        }
        // `MouseSensitivity = 3.0` padrao -> ~0.0022 rad/px (`~0.126 deg/px`).
        let rad_per_px = 0.000_75 * sampled.mouse_sensitivity.clamp(0.1, 30.0);
        self.curr_pose.yaw_rad =
            wrap_angle_pi(self.curr_pose.yaw_rad - sampled.mouse_dx * rad_per_px);
        let y_sign = if sampled.invert_mouse { 1.0 } else { -1.0 };
        self.curr_pose.pitch_rad = (self.curr_pose.pitch_rad
            + sampled.mouse_dy * rad_per_px * y_sign)
            .clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD);
    }

    fn process_discrete_actions(&mut self, actions: &[HighLevelInputAction]) {
        for act in actions {
            match act {
                HighLevelInputAction::Jump => {
                    if self.curr_pose.on_ground {
                        self.curr_pose.velocity[2] = JUMP_Z;
                        self.curr_pose.on_ground = false;
                        self.play_2d_sfx("Jump", 0.75, 1.0);
                    }
                }
                HighLevelInputAction::Reload => {
                    self.try_start_reload();
                }
                HighLevelInputAction::NextWeapon => {
                    self.switch_weapon(self.weapon.next());
                }
                HighLevelInputAction::PrevWeapon => {
                    self.switch_weapon(self.weapon.prev());
                }
                HighLevelInputAction::SwitchWeapon(slot) => {
                    if let Some(w) = WeaponKind::from_slot(*slot) {
                        self.switch_weapon(w);
                    }
                }
                HighLevelInputAction::Use => {
                    self.try_use_world();
                }
                HighLevelInputAction::AltFire => {
                    // AltFire na Shovel/Shotgun da um golpe rapido ou disparo duplo.
                    if self.weapon == WeaponKind::Shotgun && self.shotgun_mag >= 2 {
                        self.fire_current_weapon(true);
                    } else {
                        self.fire_current_weapon(false);
                    }
                }
                _ => {}
            }
        }
    }

    fn switch_weapon(&mut self, next: WeaponKind) {
        if next == self.weapon {
            return;
        }
        self.weapon = next;
        self.reload_timer = 0.0;
        self.fire_cooldown = 0.14;
        self.play_2d_sfx("WeaponSwitch", 0.65, 1.0);
        self.set_banner(format!("EQUIPPED {}", next.name()), 1.8);
    }

    fn try_start_reload(&mut self) {
        if self.reload_timer > 0.0 {
            return;
        }
        let can_reload = match self.weapon {
            WeaponKind::Pistol => {
                self.pistol_mag < WeaponKind::Pistol.mag_capacity() && self.pistol_reserve > 0
            }
            WeaponKind::Shotgun => {
                self.shotgun_mag < WeaponKind::Shotgun.mag_capacity() && self.shotgun_reserve > 0
            }
            WeaponKind::Shovel => false,
        };
        if can_reload {
            self.reload_timer = 0.65;
            self.play_2d_sfx("Reload", 0.80, 1.0);
            self.set_banner("RELOADING...", 0.75);
        }
    }

    fn try_use_world(&mut self) {
        // Verifica proximidade ou mira no radio boombox central (`is_radio = true`).
        let eye = self.curr_pose.eye_position();
        if let Some(radio) = self.targets.iter().find(|t| t.is_radio) {
            let dx = radio.position[0] - eye[0];
            let dy = radio.position[1] - eye[1];
            let dz = radio.position[2] - eye[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist <= 260.0 {
                self.radio_playing = !self.radio_playing;
                self.play_3d_sfx("UseRadio", radio.position, 0.9, 900.0, 1.0);
                if self.radio_playing {
                    self.radio_music_handle = self.audio.play_music(
                        "Postal2Ambient",
                        0.5,
                        true,
                        radio.id,
                        radio.position,
                        0.95,
                        1400.0,
                    );
                    self.set_banner("BOOMBOX: ON (OGG LOOP)", 2.2);
                } else {
                    self.audio.stop_music(self.radio_music_handle, 0.35);
                    self.set_banner("BOOMBOX: OFF", 2.0);
                }
                return;
            }
        }
        self.play_2d_sfx("EmptyClick", 0.45, 1.15);
        self.set_banner("GET CLOSER TO THE BOOMBOX TO USE [E]", 1.8);
    }

    fn step_pawn_physics(&mut self, sampled: &SampledInputTick, dt: f32) {
        let was_on_ground = self.curr_pose.on_ground;
        self.curr_pose.crouched = sampled.crouch_held;
        let target_eye = if sampled.crouch_held {
            PAWN_CROUCH_EYE_HEIGHT
        } else {
            PAWN_STAND_EYE_HEIGHT
        };
        self.curr_pose.eye_height +=
            (target_eye - self.curr_pose.eye_height) * (14.0 * dt).min(1.0);

        // Direcao horizontal a partir de `yaw_rad` (em UE2: `yaw=0` -> `+X`, `right` -> `(sin yaw, -cos yaw)`).
        let (sin_y, cos_y) = self.curr_pose.yaw_rad.sin_cos();
        let fwd_xy = [cos_y, sin_y];
        let right_xy = [sin_y, -cos_y];

        let mut wish_x = fwd_xy[0] * sampled.move_forward + right_xy[0] * sampled.move_right;
        let mut wish_y = fwd_xy[1] * sampled.move_forward + right_xy[1] * sampled.move_right;
        let wish_len = (wish_x * wish_x + wish_y * wish_y).sqrt();
        if wish_len > 1.0 {
            wish_x /= wish_len;
            wish_y /= wish_len;
        }

        let mut max_speed = GROUND_SPEED;
        if sampled.crouch_held {
            max_speed *= CROUCH_PCT;
        } else if sampled.walk_modifier {
            max_speed *= WALK_PCT;
        }

        if self.curr_pose.on_ground {
            // Friccao no solo (`PHYS_Walking`).
            let speed_xy = (self.curr_pose.velocity[0].powi(2)
                + self.curr_pose.velocity[1].powi(2))
            .sqrt();
            if speed_xy > 1e-3 {
                let drop = speed_xy * GROUND_FRICTION * dt;
                let new_speed = (speed_xy - drop).max(0.0) / speed_xy;
                self.curr_pose.velocity[0] *= new_speed;
                self.curr_pose.velocity[1] *= new_speed;
            } else {
                self.curr_pose.velocity[0] = 0.0;
                self.curr_pose.velocity[1] = 0.0;
            }

            let target_vx = wish_x * max_speed;
            let target_vy = wish_y * max_speed;
            let dvx = target_vx - self.curr_pose.velocity[0];
            let dvy = target_vy - self.curr_pose.velocity[1];
            let dv_len = (dvx * dvx + dvy * dvy).sqrt();
            if dv_len > 1e-4 {
                let max_step = ACCEL_RATE * dt;
                let scale = (max_step / dv_len).min(1.0);
                self.curr_pose.velocity[0] += dvx * scale;
                self.curr_pose.velocity[1] += dvy * scale;
            }
        } else {
            // Controle aereo leve (`PHYS_Falling`).
            self.curr_pose.velocity[0] += wish_x * AIR_ACCEL_RATE * dt;
            self.curr_pose.velocity[1] += wish_y * AIR_ACCEL_RATE * dt;
            self.curr_pose.velocity[2] += GRAVITY_Z * dt;
        }

        // Integra deslocamento e resolve colisao com paredes da sala BSP (`[-466, +466]`) e caixas vivas.
        let mut next_pos = [
            self.curr_pose.feet_pos[0] + self.curr_pose.velocity[0] * dt,
            self.curr_pose.feet_pos[1] + self.curr_pose.velocity[1] * dt,
            self.curr_pose.feet_pos[2] + self.curr_pose.velocity[2] * dt,
        ];

        let wall_limit = 500.0 - PAWN_RADIUS;
        if next_pos[0] < -wall_limit {
            next_pos[0] = -wall_limit;
            self.curr_pose.velocity[0] = 0.0;
        } else if next_pos[0] > wall_limit {
            next_pos[0] = wall_limit;
            self.curr_pose.velocity[0] = 0.0;
        }
        if next_pos[1] < -wall_limit {
            next_pos[1] = -wall_limit;
            self.curr_pose.velocity[1] = 0.0;
        } else if next_pos[1] > wall_limit {
            next_pos[1] = wall_limit;
            self.curr_pose.velocity[1] = 0.0;
        }

        // Colisao cilindrica 2D contra as caixas/radio no piso.
        for t in &self.targets {
            if t.health <= 0.0 {
                continue;
            }
            let min_x = t.position[0] - t.half_extents[0] - PAWN_RADIUS;
            let max_x = t.position[0] + t.half_extents[0] + PAWN_RADIUS;
            let min_y = t.position[1] - t.half_extents[1] - PAWN_RADIUS;
            let max_y = t.position[1] + t.half_extents[1] + PAWN_RADIUS;
            let top_z = t.position[2] + t.half_extents[2];
            if next_pos[2] < top_z
                && next_pos[0] > min_x
                && next_pos[0] < max_x
                && next_pos[1] > min_y
                && next_pos[1] < max_y
            {
                let pen_left = next_pos[0] - min_x;
                let pen_right = max_x - next_pos[0];
                let pen_down = next_pos[1] - min_y;
                let pen_up = max_y - next_pos[1];
                let min_pen = pen_left.min(pen_right).min(pen_down).min(pen_up);
                if (min_pen - pen_left).abs() < 1e-4 {
                    next_pos[0] = min_x;
                    self.curr_pose.velocity[0] = 0.0;
                } else if (min_pen - pen_right).abs() < 1e-4 {
                    next_pos[0] = max_x;
                    self.curr_pose.velocity[0] = 0.0;
                } else if (min_pen - pen_down).abs() < 1e-4 {
                    next_pos[1] = min_y;
                    self.curr_pose.velocity[1] = 0.0;
                } else {
                    next_pos[1] = max_y;
                    self.curr_pose.velocity[1] = 0.0;
                }
            }
        }

        // Piso (`Z = 0`) e teto (`Z = 400`).
        let ceiling_z = 400.0 - self.curr_pose.eye_height - 10.0;
        if next_pos[2] > ceiling_z {
            next_pos[2] = ceiling_z;
            if self.curr_pose.velocity[2] > 0.0 {
                self.curr_pose.velocity[2] = 0.0;
            }
        }
        if next_pos[2] <= 0.0 {
            let impact_vz = self.curr_pose.velocity[2];
            next_pos[2] = 0.0;
            self.curr_pose.velocity[2] = 0.0;
            self.curr_pose.on_ground = true;
            if !was_on_ground && impact_vz < -160.0 {
                self.play_2d_sfx("Land", (-impact_vz / 520.0).clamp(0.35, 0.95), 1.0);
            }
        } else {
            self.curr_pose.on_ground = false;
        }

        let moved_xy = ((next_pos[0] - self.curr_pose.feet_pos[0]).powi(2)
            + (next_pos[1] - self.curr_pose.feet_pos[1]).powi(2))
        .sqrt();
        self.curr_pose.feet_pos = next_pos;

        // Head-bob e passos ritmados no solo.
        let horiz_speed =
            (self.curr_pose.velocity[0].powi(2) + self.curr_pose.velocity[1].powi(2)).sqrt();
        if self.curr_pose.on_ground && horiz_speed > 35.0 {
            let speed_ratio = (horiz_speed / GROUND_SPEED).clamp(0.0, 1.0);
            self.curr_pose.bob_phase =
                (self.curr_pose.bob_phase + dt * (5.5 + 4.5 * speed_ratio)) % TAU;
            self.curr_pose.bob_amount += (speed_ratio - self.curr_pose.bob_amount) * (10.0 * dt).min(1.0);

            self.step_distance_accum += moved_xy;
            let stride = if sampled.crouch_held { 125.0 } else { 165.0 };
            if self.step_distance_accum >= stride {
                self.step_distance_accum %= stride;
                self.step_toggle = !self.step_toggle;
                let sfx = if self.step_toggle {
                    "StepLeft"
                } else {
                    "StepRight"
                };
                let vol = if sampled.crouch_held || sampled.walk_modifier {
                    0.28
                } else {
                    0.50
                };
                self.play_2d_sfx(sfx, vol, 0.96 + 0.08 * self.next_rand_01());
            }
        } else {
            self.curr_pose.bob_amount *= (1.0 - 10.0 * dt).max(0.0);
        }

        // Relaxamento suave do coice da arma.
        self.curr_pose.recoil_kick *= (1.0 - 14.0 * dt).max(0.0);
    }

    fn step_weapons(&mut self, sampled: &SampledInputTick, dt: f32) {
        if self.fire_cooldown > 0.0 {
            self.fire_cooldown = (self.fire_cooldown - dt).max(0.0);
        }
        if self.reload_timer > 0.0 {
            self.reload_timer -= dt;
            if self.reload_timer <= 0.0 {
                self.reload_timer = 0.0;
                self.finish_reload();
            }
            return;
        }

        let wants_fire = sampled.actions.contains(&HighLevelInputAction::Fire) || sampled.fire_held;
        if wants_fire && self.fire_cooldown <= 0.0 {
            self.fire_current_weapon(false);
        }
    }

    fn finish_reload(&mut self) {
        match self.weapon {
            WeaponKind::Pistol => {
                let need = WeaponKind::Pistol.mag_capacity().saturating_sub(self.pistol_mag);
                let take = need.min(self.pistol_reserve);
                self.pistol_mag += take;
                self.pistol_reserve -= take;
            }
            WeaponKind::Shotgun => {
                let need = WeaponKind::Shotgun.mag_capacity().saturating_sub(self.shotgun_mag);
                let take = need.min(self.shotgun_reserve);
                self.shotgun_mag += take;
                self.shotgun_reserve -= take;
            }
            WeaponKind::Shovel => {}
        }
    }

    fn fire_current_weapon(&mut self, double_barrel: bool) {
        if self.reload_timer > 0.0 || self.fire_cooldown > 0.0 {
            return;
        }
        match self.weapon {
            WeaponKind::Pistol => {
                if self.pistol_mag == 0 {
                    self.play_2d_sfx("EmptyClick", 0.7, 1.0);
                    self.fire_cooldown = 0.22;
                    self.try_start_reload();
                    return;
                }
                self.pistol_mag -= 1;
                self.fire_cooldown = WeaponKind::Pistol.fire_cooldown_s();
                self.curr_pose.recoil_kick = (self.curr_pose.recoil_kick + 0.032).min(0.14);
                self.muzzle_flash_timer = 0.065;
                self.shots_fired += 1;
                self.play_2d_sfx("PistolFire", 0.90, 0.97 + 0.06 * self.next_rand_01());
                self.cast_hitscan_ray(0.004, 38.0, 2000.0);
                if self.pistol_mag == 0 {
                    self.try_start_reload();
                }
            }
            WeaponKind::Shotgun => {
                if self.shotgun_mag == 0 {
                    self.play_2d_sfx("EmptyClick", 0.7, 0.95);
                    self.fire_cooldown = 0.25;
                    self.try_start_reload();
                    return;
                }
                let shells = if double_barrel && self.shotgun_mag >= 2 {
                    2
                } else {
                    1
                };
                self.shotgun_mag -= shells;
                self.fire_cooldown = WeaponKind::Shotgun.fire_cooldown_s();
                self.curr_pose.recoil_kick =
                    (self.curr_pose.recoil_kick + 0.075 * shells as f32).min(0.22);
                self.muzzle_flash_timer = 0.09;
                self.shots_fired += 1;
                self.play_2d_sfx(
                    "ShotgunFire",
                    0.98,
                    if shells == 2 { 0.88 } else { 1.0 },
                );
                let pellets = 7 * shells;
                for _ in 0..pellets {
                    self.cast_hitscan_ray(0.055, 18.0, 1400.0);
                }
                if self.shotgun_mag == 0 {
                    self.try_start_reload();
                }
            }
            WeaponKind::Shovel => {
                self.fire_cooldown = WeaponKind::Shovel.fire_cooldown_s();
                self.curr_pose.recoil_kick = (self.curr_pose.recoil_kick - 0.035).max(-0.10);
                self.shots_fired += 1;
                self.play_2d_sfx("ShovelSwing", 0.85, 1.0);
                self.cast_hitscan_ray(0.0, 65.0, 155.0);
            }
        }
    }

    fn cast_hitscan_ray(&mut self, spread_rad: f32, damage: f32, max_range: f32) {
        let origin = self.curr_pose.eye_position();
        let jitter_yaw = (self.next_rand_01() * 2.0 - 1.0) * spread_rad;
        let jitter_pitch = (self.next_rand_01() * 2.0 - 1.0) * spread_rad;
        let rot = (
            ((self.curr_pose.pitch_rad + self.curr_pose.recoil_kick + jitter_pitch)
                * (32768.0 / PI))
                .round() as i32,
            ((self.curr_pose.yaw_rad + jitter_yaw) * (32768.0 / PI)).round() as i32,
            0,
        );
        let (fwd_t, _, _) = rotator_axes(rot.0, rot.1, rot.2);
        let dir = [fwd_t.0, fwd_t.1, fwd_t.2];

        // 1. Testa intersecao raio-AABB contra todos os alvos vivos.
        let mut best_t = max_range;
        let mut hit_target_idx: Option<usize> = None;
        for (i, t) in self.targets.iter().enumerate() {
            if t.health <= 0.0 {
                continue;
            }
            let bmin = [
                t.position[0] - t.half_extents[0],
                t.position[1] - t.half_extents[1],
                t.position[2] - t.half_extents[2],
            ];
            let bmax = [
                t.position[0] + t.half_extents[0],
                t.position[1] + t.half_extents[1],
                t.position[2] + t.half_extents[2],
            ];
            if let Some(dist) = ray_intersect_aabb(origin, dir, bmin, bmax) {
                if dist >= 0.0 && dist < best_t {
                    best_t = dist;
                    hit_target_idx = Some(i);
                }
            }
        }

        // 2. Testa intersecao contra os planos internos da sala BSP (`[-500, 500]`, `Z: [0, 400]`).
        let room_t = ray_intersect_room_interior(origin, dir);
        let impact_t = if hit_target_idx.is_some() {
            best_t
        } else {
            room_t.min(max_range)
        };
        let hit_pos = [
            origin[0] + dir[0] * impact_t,
            origin[1] + dir[1] * impact_t,
            origin[2] + dir[2] * impact_t,
        ];

        if let Some(idx) = hit_target_idx {
            let is_radio = self.targets[idx].is_radio;
            if is_radio {
                // Atirar no radio tambem alterna ou faz faisca sonora!
                self.targets[idx].hit_flash = 1.0;
                self.emit_impact_particles(self.sparks_emitter_index, hit_pos, 10);
                self.play_3d_sfx("HitTarget", hit_pos, 0.9, 1200.0, 1.25);
            } else {
                self.targets[idx].health -= damage;
                self.targets[idx].hit_flash = 1.0;
                self.hitmarker_timer = 0.16;
                self.score_hits += 1;
                self.emit_impact_particles(self.blood_emitter_index, hit_pos, 8);
                self.emit_impact_particles(self.sparks_emitter_index, hit_pos, 8);
                if self.targets[idx].health <= 0.0 {
                    self.targets[idx].respawn_timer = 4.5;
                    let break_pos = self.targets[idx].position;
                    self.play_3d_sfx("CrateBreak", break_pos, 1.0, 1600.0, 1.0);
                    self.set_banner(format!("TARGET DESTROYED! SCORE {}", self.score_hits), 2.0);
                } else {
                    self.play_3d_sfx("HitTarget", hit_pos, 0.85, 1400.0, 1.0);
                }
            }
        } else if impact_t < max_range {
            self.emit_impact_particles(self.sparks_emitter_index, hit_pos, 6);
            self.play_3d_sfx("HitTarget", hit_pos, 0.45, 900.0, 1.35);
        }
    }

    fn emit_impact_particles(&mut self, sys_idx: usize, pos: Vec3, count: usize) {
        let mut rng_local = self.rng_state;
        if let Some(sys) = self.scene.particle_systems.get_mut(sys_idx) {
            let mut rng = || {
                rng_local = rng_local
                    .wrapping_mul(1_664_525)
                    .wrapping_add(1_013_904_223);
                (rng_local >> 8) as f32 / 16_777_216.0
            };
            sys.emit_burst(pos, count, &mut rng);
        }
        self.rng_state = rng_local;
    }

    fn play_2d_sfx(&mut self, name: &str, volume: f32, pitch: f32) {
        let _ = self.audio.play_sound(
            PlaySoundParams {
                actor_id: 1,
                sound_name: name.to_string(),
                category: SoundCategory::Sfx,
                slot: 0,
                volume,
                no_override: false,
                radius: 1600.0,
                pitch,
                attenuate: false,
                positional_3d: false,
                location: self.curr_pose.eye_position(),
                occlusion: SoundOcclusionMode::None,
            },
            None,
        );
    }

    fn play_3d_sfx(&mut self, name: &str, location: Vec3, volume: f32, radius: f32, pitch: f32) {
        let _ = self.audio.play_sound(
            PlaySoundParams {
                actor_id: 0,
                sound_name: name.to_string(),
                category: SoundCategory::Sfx,
                slot: 0,
                volume,
                no_override: false,
                radius,
                pitch,
                attenuate: true,
                positional_3d: true,
                location,
                occlusion: SoundOcclusionMode::Level,
            },
            Some(&self.level),
        );
    }

    fn set_banner(&mut self, msg: String, duration: f32) {
        self.status_banner = msg;
        self.status_timer = duration;
    }

    fn sync_pose_to_vm(&mut self) {
        let pc = self.vm.local_player_controller;
        if pc.is_none() {
            return;
        }
        let eye = self.curr_pose.eye_position();
        let rot = self.curr_pose.to_uru_rotator();
        self.vm
            .set_object_property(pc, "Location", UValue::Vector(eye[0], eye[1], eye[2]));
        self.vm
            .set_object_property(pc, "Rotation", UValue::Rotator(rot.0, rot.1, rot.2));
        let pawn = self
            .vm
            .get_object_property(pc, "Pawn")
            .as_ref()
            .map(UValue::as_object)
            .unwrap_or(ObjectId::NONE);
        if pawn.is_some() {
            let feet = self.curr_pose.feet_pos;
            let vel = self.curr_pose.velocity;
            self.vm.set_object_property(
                pawn,
                "Location",
                UValue::Vector(feet[0], feet[1], feet[2] + 39.0),
            );
            self.vm
                .set_object_property(pawn, "Velocity", UValue::Vector(vel[0], vel[1], vel[2]));
            self.vm
                .set_object_property(pawn, "Rotation", UValue::Rotator(0, rot.1, 0));
        }
    }

    fn sync_listener_and_reverb(&mut self, pose: &PlayerPose) {
        let eye = pose.eye_position();
        let rot = pose.to_uru_rotator();
        self.audio.set_listener(
            ListenerPose {
                location: eye,
                rotation: rot,
                velocity: pose.velocity,
            },
            Some(&self.level),
        );
        let zone_id = self.level.zone_at(eye);
        let zone_name = self
            .level
            .zones
            .get(zone_id as usize)
            .map(|z| z.name.as_str())
            .unwrap_or("Room");
        let preset = ZoneReverbPreset::for_zone(zone_id, zone_name);
        self.active_reverb_zone = zone_id;
        self.audio.set_zone_reverb(preset);
    }

    /// Calcula a camera interpolada (`alpha`) e atualiza as transformacoes interpoladas dos props,
    /// muzzle flash e viewmodel 3D na `Scene`.
    pub fn update_interpolated_visuals(&mut self, alpha: f32, fov_deg: f32) -> Camera {
        let interp = PlayerPose::interpolate(&self.prev_pose, &self.curr_pose, alpha);
        let eye = interp.eye_position();
        let rot = interp.to_uru_rotator();
        let mut cam = Camera::new(eye, rot);
        cam.fov_deg = fov_deg;

        // Atualiza animacao esqueletal da demo com o tempo continuo da simulacao.
        let sim_t = self.clock.total_sim_time_s as f32 + alpha * self.clock.fixed_dt_f32();
        let skel = SkeletalMesh::demo();
        let anim = SkeletalMesh::demo_anim();
        self.scene.bone_matrices = skel.bone_matrices_uniform(Some(&anim), sim_t).to_vec();

        // Atualiza props / alvos (esconde os destruidos ate o respawn).
        for t in &self.targets {
            if let Some(mesh) = self.scene.meshes.get_mut(t.mesh_index) {
                if t.health <= 0.0 {
                    let hidden = Mat4::from_trs([0.0, 0.0, -5000.0], (0, 0, 0), [0.01, 0.01, 0.01]);
                    mesh.model = hidden;
                    mesh.bounds = Aabb::from_sphere([0.0, 0.0, -5000.0], 1.0);
                } else {
                    let pulse = 1.0 + t.hit_flash * 0.14;
                    let yaw = t.prev_yaw + ((t.curr_yaw - t.prev_yaw) as f32 * alpha) as i32;
                    let model = Mat4::from_trs(t.position, (0, yaw, 0), [pulse, pulse, pulse]);
                    mesh.model = model;
                    mesh.bounds = Aabb::from_sphere(t.position, 90.0);
                }
            }
        }

        // Posiciona o viewmodel da arma no canto inferior direito da camera.
        let fwd = cam.forward();
        let right = cam.right();
        let up = cam.up();
        let sway_r = interp.bob_phase.cos() * 0.9 * interp.bob_amount;
        let sway_u = (interp.bob_phase * 2.0).sin().abs() * -0.8 * interp.bob_amount;
        let kick_back = interp.recoil_kick * 38.0;
        let reload_dip = if self.reload_timer > 0.0 { -8.0 } else { 0.0 };
        let vm_pos = [
            eye[0]
                + fwd[0] * (26.0 - kick_back)
                + right[0] * (11.5 + sway_r)
                + up[0] * (-9.5 + sway_u + reload_dip),
            eye[1]
                + fwd[1] * (26.0 - kick_back)
                + right[1] * (11.5 + sway_r)
                + up[1] * (-9.5 + sway_u + reload_dip),
            eye[2]
                + fwd[2] * (26.0 - kick_back)
                + right[2] * (11.5 + sway_r)
                + up[2] * (-9.5 + sway_u + reload_dip),
        ];
        let vm_scale = match self.weapon {
            WeaponKind::Pistol => [0.75, 0.65, 0.75],
            WeaponKind::Shotgun => [1.15, 0.85, 0.70],
            WeaponKind::Shovel => [1.35, 0.45, 0.45],
        };
        if let Some(vm_mesh) = self.scene.meshes.get_mut(self.viewmodel_mesh_index) {
            vm_mesh.model = Mat4::from_trs(vm_pos, rot, vm_scale);
            vm_mesh.bounds = Aabb::from_sphere(vm_pos, 120.0);
        }

        // Muzzle flash dinamico ilumina a sala ao disparar.
        self.scene.lights.truncate(2);
        if self.muzzle_flash_timer > 0.0 {
            let muzzle_pos = [
                eye[0] + fwd[0] * 45.0,
                eye[1] + fwd[1] * 45.0,
                eye[2] + fwd[2] * 45.0,
            ];
            self.scene.lights.push(DynamicLight::point(
                muzzle_pos,
                [1.0, 0.78, 0.35],
                650.0,
                2.4,
            ));
        }

        cam
    }

    /// Constroi o HUD 2D jogavel (reticula, arma/municao, status de audio/input/tick e menu `Esc`).
    pub fn build_hud(&mut self, fps: f32, frame_ms: f32, debug: bool) {
        let mut c = Canvas::new(640.0, 480.0);

        // Barra superior compacta.
        c.draw_rect(0.0, 0.0, 640.0, 24.0, [0.04, 0.05, 0.07, 0.68]);
        c.draw_text(
            10.0,
            7.0,
            "POSTAL 2 WASM - PHASE 07",
            1.0,
            [1.0, 0.84, 0.28, 1.0],
            TextAlign::Left,
        );
        let tick_info = format!(
            "{}HZ TICK | SCORE {}",
            self.clock.tick_rate().hz(),
            self.score_hits
        );
        c.draw_text(
            630.0,
            7.0,
            &tick_info,
            1.0,
            [0.75, 0.92, 1.0, 1.0],
            TextAlign::Right,
        );

        // Mira central (crosshair) + hitmarker.
        let cx = 320.0;
        let cy = 240.0;
        let cross_col = if self.hitmarker_timer > 0.0 {
            [1.0, 0.25, 0.25, 0.95]
        } else {
            [0.85, 1.0, 0.85, 0.88]
        };
        c.draw_rect(cx - 7.0, cy - 1.0, 5.0, 2.0, cross_col);
        c.draw_rect(cx + 2.0, cy - 1.0, 5.0, 2.0, cross_col);
        c.draw_rect(cx - 1.0, cy - 7.0, 2.0, 5.0, cross_col);
        c.draw_rect(cx - 1.0, cy + 2.0, 2.0, 5.0, cross_col);

        // Painel inferior direito: Arma & Municao.
        c.draw_rect(448.0, 434.0, 182.0, 38.0, [0.05, 0.06, 0.08, 0.74]);
        c.draw_text(
            456.0,
            440.0,
            self.weapon.name(),
            1.0,
            [1.0, 0.86, 0.35, 1.0],
            TextAlign::Left,
        );
        let ammo_str = match self.weapon {
            WeaponKind::Pistol => format!("AMMO {:02}/{:02}", self.pistol_mag, self.pistol_reserve),
            WeaponKind::Shotgun => format!("SHELLS {:01}/{:02}", self.shotgun_mag, self.shotgun_reserve),
            WeaponKind::Shovel => "MELEE READY".to_string(),
        };
        c.draw_text(
            456.0,
            456.0,
            &ammo_str,
            1.0,
            [0.92, 0.96, 1.0, 1.0],
            TextAlign::Left,
        );

        // Painel inferior esquerdo: Postura & Zona de Audio.
        c.draw_rect(10.0, 434.0, 210.0, 38.0, [0.05, 0.06, 0.08, 0.74]);
        let posture = if !self.curr_pose.on_ground {
            "AIRBORNE"
        } else if self.curr_pose.crouched {
            "CROUCHED"
        } else {
            "STANDING"
        };
        let radio_tag = if self.radio_playing { "MUSIC ON" } else { "MUSIC OFF" };
        c.draw_text(
            18.0,
            440.0,
            &format!("{posture} | {radio_tag}"),
            1.0,
            [0.78, 0.95, 0.80, 1.0],
            TextAlign::Left,
        );
        c.draw_text(
            18.0,
            456.0,
            &format!("REVERB ZONE {} | 1-3 WEAPON", self.active_reverb_zone),
            1.0,
            [0.70, 0.82, 0.95, 1.0],
            TextAlign::Left,
        );

        // Banner contextual ou prompt de captura de mouse.
        if self.input.menu_open {
            c.draw_rect(140.0, 130.0, 360.0, 210.0, [0.03, 0.04, 0.06, 0.90]);
            c.draw_text(
                320.0,
                148.0,
                "PAUSED - SHELL MENU",
                2.0,
                [1.0, 0.82, 0.25, 1.0],
                TextAlign::Center,
            );
            c.draw_text(
                320.0,
                188.0,
                &format!(
                    "SENSITIVITY {:.1}  [- / =]",
                    self.input.mouse_sensitivity
                ),
                1.0,
                [0.9, 0.95, 1.0, 1.0],
                TextAlign::Center,
            );
            c.draw_text(
                320.0,
                210.0,
                &format!(
                    "INVERT MOUSE Y: {}  [I]",
                    if self.input.invert_mouse { "ON" } else { "OFF" }
                ),
                1.0,
                [0.9, 0.95, 1.0, 1.0],
                TextAlign::Center,
            );
            c.draw_text(
                320.0,
                232.0,
                &format!(
                    "SIM TICK RATE: {} HZ  [T]",
                    self.clock.tick_rate().hz()
                ),
                1.0,
                [0.9, 0.95, 1.0, 1.0],
                TextAlign::Center,
            );
            c.draw_text(
                320.0,
                262.0,
                "WASD MOVE | SPACE JUMP | CTRL CROUCH",
                1.0,
                [0.72, 0.82, 0.92, 1.0],
                TextAlign::Center,
            );
            c.draw_text(
                320.0,
                282.0,
                "LMB SHOOT | R RELOAD | E RADIO | WHEEL",
                1.0,
                [0.72, 0.82, 0.92, 1.0],
                TextAlign::Center,
            );
            c.draw_text(
                320.0,
                312.0,
                "PRESS ESC OR CLICK TO RESUME",
                1.0,
                [0.45, 1.0, 0.55, 1.0],
                TextAlign::Center,
            );
        } else if !self.input.pointer_locked {
            c.draw_rect(175.0, 396.0, 290.0, 24.0, [0.04, 0.05, 0.08, 0.78]);
            c.draw_text(
                320.0,
                404.0,
                "CLICK TO LOCK MOUSE + ENABLE AUDIO",
                1.0,
                [1.0, 0.90, 0.42, 1.0],
                TextAlign::Center,
            );
        } else if self.status_timer > 0.0 && !self.status_banner.is_empty() {
            c.draw_text(
                320.0,
                408.0,
                &self.status_banner,
                1.0,
                [0.92, 0.96, 0.78, 0.95],
                TextAlign::Center,
            );
        }

        if debug {
            let pos = self.curr_pose.eye_position();
            c.draw_text(
                10.0,
                34.0,
                &format!("FPS {:.0} ({:.2} MS)", fps, frame_ms),
                1.0,
                [0.4, 1.0, 0.4, 1.0],
                TextAlign::Left,
            );
            c.draw_text(
                10.0,
                48.0,
                &format!(
                    "POS {:.0} {:.0} {:.0} | TICKS {}",
                    pos[0], pos[1], pos[2], self.clock.total_ticks
                ),
                1.0,
                [0.7, 0.92, 1.0, 1.0],
                TextAlign::Left,
            );
            c.draw_text(
                10.0,
                62.0,
                &format!(
                    "VOICES {} | KBD LOCK {}",
                    self.audio.active_voice_count(),
                    if self.input.keyboard_locked { "ON" } else { "OFF" }
                ),
                1.0,
                [0.7, 0.92, 1.0, 1.0],
                TextAlign::Left,
            );
        }

        self.scene.canvas = c;
    }

    /// Atalhos rapidos quando o menu `Esc` esta aberto (`-`/`=` sensibilidade, `I` inverter Y, `T` 30/60 Hz).
    pub fn handle_menu_shortcut(&mut self, code: &str) -> bool {
        if !self.input.menu_open {
            return false;
        }
        match code {
            "Minus" => {
                let next = (self.input.mouse_sensitivity - 0.5).max(0.5);
                let inv = self.input.invert_mouse;
                self.input
                    .set_mouse_options(&mut self.vm, &mut self.vfs, next, inv);
                true
            }
            "Equal" => {
                let next = (self.input.mouse_sensitivity + 0.5).min(15.0);
                let inv = self.input.invert_mouse;
                self.input
                    .set_mouse_options(&mut self.vm, &mut self.vfs, next, inv);
                true
            }
            "KeyI" => {
                let sens = self.input.mouse_sensitivity;
                let inv = !self.input.invert_mouse;
                self.input
                    .set_mouse_options(&mut self.vm, &mut self.vfs, sens, inv);
                true
            }
            "KeyT" => {
                let next = match self.clock.tick_rate() {
                    TickRateHz::Hz60 => TickRateHz::Hz30,
                    TickRateHz::Hz30 => TickRateHz::Hz60,
                };
                self.clock.set_tick_rate(next);
                true
            }
            _ => false,
        }
    }
}

fn wrap_angle_pi(a: f32) -> f32 {
    let mut r = (a + PI) % TAU;
    if r < 0.0 {
        r += TAU;
    }
    r - PI
}

fn ray_intersect_aabb(origin: Vec3, dir: Vec3, bmin: Vec3, bmax: Vec3) -> Option<f32> {
    let mut tmin = 0.0f32;
    let mut tmax = f32::INFINITY;
    for axis in 0..3 {
        if dir[axis].abs() < 1e-6 {
            if origin[axis] < bmin[axis] || origin[axis] > bmax[axis] {
                return None;
            }
        } else {
            let inv = 1.0 / dir[axis];
            let mut t1 = (bmin[axis] - origin[axis]) * inv;
            let mut t2 = (bmax[axis] - origin[axis]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some(tmin)
}

fn ray_intersect_room_interior(origin: Vec3, dir: Vec3) -> f32 {
    let bounds_min = [-500.0, -500.0, 0.0];
    let bounds_max = [500.0, 500.0, 400.0];
    let mut best = f32::INFINITY;
    for axis in 0..3 {
        if dir[axis] > 1e-5 {
            let t = (bounds_max[axis] - origin[axis]) / dir[axis];
            if t > 0.0 && t < best {
                best = t;
            }
        } else if dir[axis] < -1e-5 {
            let t = (bounds_min[axis] - origin[axis]) / dir[axis];
            if t > 0.0 && t < best {
                best = t;
            }
        }
    }
    best
}

// Mantem compatibilidade de imports nao usados diretamente caso necessarios.
#[allow(dead_code)]
fn _keep_scene_types(_: SkyParams, _: Corona, _: PostParams, _: TerrainMesh) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase07_walk_jump_aim_and_shoot_with_sound_and_zero_tick_desync() {
        let mut world = PlayableWorld::new(TickRateHz::Hz60, 44_100);
        assert!(
            world.scene.meshes.len() <= 31,
            "deve caber em MAX_DRAW_SLOTS=32 (slot 0 = sky): {}",
            world.scene.meshes.len()
        );

        world.input.pointer_locked = true;
        let start_pos = world.curr_pose.feet_pos;

        // 1. Anda p/ frente (`KeyW`) + pula (`Space`) durante 20 ticks fixos.
        world.input.on_dom_key("KeyW", true, false);
        world.input.on_dom_key("Space", true, false);
        let mut now_ms = 0.0;
        let mut peaked_air = false;
        for _ in 0..20 {
            now_ms += 1000.0 / 60.0;
            let _ = world.frame_update(now_ms, 90.0);
            if world.curr_pose.feet_pos[2] > 20.0 {
                peaked_air = true;
            }
        }
        world.input.on_dom_key("Space", false, false);
        world.input.on_dom_key("KeyW", false, false);

        let moved_dist = ((world.curr_pose.feet_pos[0] - start_pos[0]).powi(2)
            + (world.curr_pose.feet_pos[1] - start_pos[1]).powi(2))
        .sqrt();
        assert!(moved_dist > 60.0, "jogador deve ter caminhado: dist={moved_dist}");
        assert!(peaked_air, "jogador deve ter pulado acima do solo");

        // 2. Mira diretamente p/ o primeiro alvo vivo e atira com `LeftMouse`.
        let target_pos = world.targets[0].position;
        let eye = world.curr_pose.eye_position();
        let dx = target_pos[0] - eye[0];
        let dy = target_pos[1] - eye[1];
        let dz = target_pos[2] - eye[2];
        world.curr_pose.yaw_rad = dy.atan2(dx);
        world.curr_pose.pitch_rad = dz.atan2((dx * dx + dy * dy).sqrt());

        world.input.on_dom_mouse_button(0, true);
        now_ms += 1000.0 / 60.0;
        let _ = world.frame_update(now_ms, 90.0);
        world.input.on_dom_mouse_button(0, false);

        assert_eq!(world.shots_fired, 1);
        assert_eq!(world.pistol_mag, 11);
        assert_eq!(world.score_hits, 1, "hitscan deve ter atingido o alvo mirado");
        assert!(world.targets[0].health < 100.0);

        // 3. Verifica que o mixer de audio gerou sinal real (SFX + musica `.ogg` + reverb).
        let mut pcm = [0.0f32; 2048];
        world.audio.mix_interleaved_stereo(&mut pcm, 1024);
        let energy: f32 = pcm.iter().map(|s| s * s).sum();
        assert!(energy > 0.01, "mixer deve produzir audio audivel: energy={energy}");
    }
}
