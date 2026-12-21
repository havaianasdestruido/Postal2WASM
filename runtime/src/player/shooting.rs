//! Mira, armas e tiro (Fase 07) — logica pura.
//!
//! O `PlayerController.Fire()`/`AltFire()` do fork delegam para
//! `Pawn.Weapon.Fire()`; no runtime o tiro precisa de tres coisas que a VM
//! nao entrega sozinha:
//!
//! 1. **direcao de mira** — `AdjustAim()`/`vector(Rotation)` com thresh de
//!    auto-aim leve (o `AimingHelp` do `PlayerController`);
//! 2. **cadencia/estado da arma** — `FireMode`, `AmmoType`, `RemainingAmmo`,
//!    `bInstantHit`, `Spread`, `bFireOnRelease`;
//! 3. **efeitos** — flash do cano, recuo da viewmodel, som (`PlaySound`) e
//!    o impacto (particulas/som) que a Fase 06 desenha.
//!
//! [`WeaponState`] implementa a cadencia e o `WeaponView` a animacao da arma
//! na tela (bob/settle/recuo). [`trace_shot`] faz o raycast de balas nos
//! atores do mundo de demonstracao (esferas/caixas), reproduzindo o
//! `Trace()` do `Actor` usado pelo `Ammunition`.

use crate::renderer::math::{
    vec3, vec3_add, vec3_cross, vec3_dot, vec3_normalize, vec3_scale, Vec3,
};
use crate::renderer::scene::Aabb;

/// Tipo de tiro (`Ammunition.FireType`/`bInstantHit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireMode {
    /// Hitscan (`bInstantHit=true`): raycast imediato.
    InstantHit,
    /// Projetil (`Projectile`): spawna actor que voa.
    Projectile,
    /// Melee (soco/bastao): alcance curto, sem municao.
    Melee,
}

/// Estado de uma arma do `Inventory`/`Weapon`.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponState {
    /// Nome da classe UE2 (`Katana`, `M16`, `Shotgun`, ...).
    pub class_name: String,
    pub fire_mode: FireMode,
    /// Intervalo entre tiros (`MaxPressTime`/`FireRate`), segundos.
    pub fire_interval: f32,
    /// Tempo decorrido desde o ultimo tiro.
    time_since_shot: f32,
    /// Municao restante (arma melee ignora).
    pub ammo: i32,
    /// Capacidade do pente (0 = sem recarga).
    pub mag_size: i32,
    /// Municao no pente atual.
    pub mag_ammo: i32,
    /// Tempo de recarga (segundos).
    pub reload_time: f32,
    /// Recarga em andamento (progresso 0..1; `None` = parada).
    reload_progress: Option<f32>,
    /// Dispersao (graus) por tiro — a `Spread` do UE2.
    pub spread_deg: f32,
    /// `bFireOnRelease` (ex.: lançador de granadas).
    pub fire_on_release: bool,
    /// `bAutomatic` (`bAltFire`/`bInstantHit` automatico): com `false` a arma
    /// so dispara na borda de descida do botao (pistola/shotgun do UE2), com
    /// `true` dispara enquanto o botao estiver segurado (M16).
    pub automatic: bool,
    /// `bAltFire` (secundario) disponivel.
    pub has_alt_fire: bool,
    /// `AmmoPerShot`.
    pub ammo_per_shot: i32,
    /// Dano base (para o mundo de demonstracao).
    pub damage: f32,
    /// Alcance maximo (`MaxRange`/`Range`), unidades UE2.
    pub max_range: f32,
    /// Nome do som de tiro (`PlaySound`).
    pub fire_sound: String,
    /// Sons de recarga/impacto.
    pub reload_sound: String,
    /// `bIsMelee`.
    pub melee: bool,
}

impl WeaponState {
    /// Cria uma arma com os campos obrigatorios e defaults sensatos.
    pub fn new(class_name: impl Into<String>, fire_mode: FireMode) -> Self {
        Self {
            class_name: class_name.into(),
            fire_mode,
            fire_interval: 0.15,
            time_since_shot: 1.0,
            ammo: 999,
            mag_size: 0,
            mag_ammo: 0,
            reload_time: 0.0,
            reload_progress: None,
            spread_deg: 0.0,
            fire_on_release: false,
            automatic: false,
            has_alt_fire: false,
            ammo_per_shot: 1,
            damage: 20.0,
            max_range: 10_000.0,
            fire_sound: String::new(),
            reload_sound: String::new(),
            melee: false,
        }
    }

    /// Pistola padrao do Postal 2 (hitscan, 17 tiros no pente).
    pub fn pistol() -> Self {
        Self {
            class_name: "Pistol".to_string(),
            fire_mode: FireMode::InstantHit,
            fire_interval: 0.12,
            mag_size: 17,
            mag_ammo: 17,
            reload_time: 1.1,
            spread_deg: 0.4,
            damage: 14.0,
            max_range: 12_000.0,
            fire_sound: "WeaponSounds.pistol_fire".to_string(),
            // A PistolWeapon real nao declara som separado de recarga.
            reload_sound: String::new(),
            ..Self::new("Pistol", FireMode::InstantHit)
        }
    }

    /// M16 (automatica, tiros rapidos).
    pub fn m16() -> Self {
        Self {
            class_name: "M16".to_string(),
            fire_mode: FireMode::InstantHit,
            fire_interval: 0.09,
            mag_size: 30,
            mag_ammo: 30,
            reload_time: 1.6,
            spread_deg: 0.7,
            damage: 18.0,
            max_range: 20_000.0,
            automatic: true,
            fire_sound: "Weapons.M16Fire".to_string(),
            reload_sound: "Weapons.M16Reload".to_string(),
            ..Self::new("M16", FireMode::InstantHit)
        }
    }

    /// Katana (melee, sem municao).
    pub fn katana() -> Self {
        Self {
            class_name: "Katana".to_string(),
            fire_mode: FireMode::Melee,
            fire_interval: 0.55,
            melee: true,
            damage: 45.0,
            max_range: 150.0,
            spread_deg: 0.0,
            fire_sound: "Weapons.KatanaSwing".to_string(),
            ..Self::new("Katana", FireMode::Melee)
        }
    }

    /// `true` quando o pente esta vazio (precisa recarregar).
    pub fn mag_empty(&self) -> bool {
        !self.melee && self.mag_size > 0 && self.mag_ammo <= 0
    }

    /// `true` quando ha municao no pente.
    pub fn can_fire(&self) -> bool {
        if self.reloading() {
            return false;
        }
        if self.melee {
            return true;
        }
        if self.mag_size > 0 {
            self.mag_ammo >= self.ammo_per_shot.max(1)
        } else {
            self.ammo >= self.ammo_per_shot.max(1)
        }
    }

    pub fn reloading(&self) -> bool {
        self.reload_progress.is_some()
    }

    /// Progresso da recarga (0..1) ou `None`.
    pub fn reload_fraction(&self) -> Option<f32> {
        self.reload_progress
    }

    /// Inicia a recarga (se houver municao reserva e pente nao cheio).
    pub fn begin_reload(&mut self) -> bool {
        if self.melee || self.mag_size <= 0 || self.reloading() {
            return false;
        }
        if self.mag_ammo >= self.mag_size || self.ammo <= 0 {
            return false;
        }
        if self.reload_time <= 0.0 {
            self.finish_reload();
            return false;
        }
        self.reload_progress = Some(0.0);
        true
    }

    /// Conclui a recarga imediatamente (recarga instantanea/fim do tempo).
    pub fn finish_reload(&mut self) {
        if self.mag_size > 0 {
            let needed = (self.mag_size - self.mag_ammo).max(0);
            let take = needed.min(self.ammo.max(0));
            self.mag_ammo += take;
            self.ammo -= take;
        }
        self.reload_progress = None;
    }

    /// Consome a municao de um tiro.
    fn consume_ammo(&mut self) {
        if self.melee {
            return;
        }
        if self.mag_size > 0 {
            self.mag_ammo = (self.mag_ammo - self.ammo_per_shot).max(0);
        } else {
            self.ammo = (self.ammo - self.ammo_per_shot).max(0);
        }
    }

    /// Avanca o tempo (cadencia/recarga). Retorna `(reload_finished, can_fire)`.
    pub fn tick(&mut self, dt: f32) -> (bool, bool) {
        if !dt.is_finite() || dt <= 0.0 {
            return (false, self.can_fire());
        }
        self.time_since_shot += dt;
        let mut reload_finished = false;
        if let Some(p) = self.reload_progress {
            let np = p + dt / self.reload_time.max(1e-3);
            if np >= 1.0 {
                self.finish_reload();
                reload_finished = true;
            } else {
                self.reload_progress = Some(np);
            }
        }
        (reload_finished, self.can_fire())
    }

    /// Tentativa de tiro. Devolve `true` quando o tiro saiu (o chamador
    /// aplica o efeito/som).
    ///
    /// * `pressed` e a borda de descida; `held` e o estado continuo (arma
    ///   automatica usa `held`).
    pub fn try_fire(&mut self, pressed: bool, held: bool) -> bool {
        if self.fire_on_release {
            // `bFireOnRelease`: a borda de descida e a de **solto**.
            if held {
                return false;
            }
            if !pressed {
                return false;
            }
        } else if !self.automatic {
            // Semi-automatica do UE2: um tiro por clique. A borda
            // `pressed` vem do `InputSource::pressed_this_tick`, entao
            // segurar o botao nao vira rajada.
            if !pressed {
                return false;
            }
        } else if !pressed && !held {
            return false;
        }
        if !self.can_fire() {
            return false;
        }
        if self.time_since_shot < self.fire_interval {
            return false;
        }
        self.time_since_shot = 0.0;
        self.consume_ammo();
        true
    }

    /// Estatisticas para o HUD (`Ammo 12/17`).
    pub fn hud_ammo(&self) -> String {
        if self.melee {
            return self.class_name.clone();
        }
        if self.mag_size > 0 {
            format!("{} {}/{}", self.class_name, self.mag_ammo, self.ammo)
        } else {
            format!("{} {}", self.class_name, self.ammo)
        }
    }
}

/// Estado da mira: direcao, espalhamento e auto-aim leve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimState {
    /// Direcao normalizada (mundo, UE2).
    pub direction: Vec3,
    /// Origem do tiro (olho/arma).
    pub origin: Vec3,
    /// Rolagem de espalhamento acumulada (0..1) para o tiro atual.
    spread_roll: f32,
    /// Distancia do alvo de auto-aim (`AimingHelp`), quando achado.
    pub assist_target: Option<Vec3>,
}

impl Default for AimState {
    fn default() -> Self {
        Self {
            direction: [1.0, 0.0, 0.0],
            origin: [0.0, 0.0, 0.0],
            spread_roll: 0.0,
            assist_target: None,
        }
    }
}

/// Alvo candidato do auto-aim (`AdjustAim`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimTarget {
    pub center: Vec3,
    pub radius: f32,
}

/// Direcao de olhar do rotador UE2 (pitch, yaw) em espaco UE2.
pub fn look_direction(pitch: i32, yaw: i32) -> Vec3 {
    let (x, ..) = crate::vm::value::rotator_axes(pitch, yaw, 0);
    vec3_normalize([x.0, x.1, x.2])
}

/// Calcula o auto-aim: entre os alvos cujo centro esta dentro de `cone_deg` do
/// olhar, escolhe o de menor angulo (como o `AdjustAim` do `PlayerController`).
pub fn pick_assist_target(
    origin: Vec3,
    direction: Vec3,
    targets: &[AimTarget],
    cone_deg: f32,
    max_distance: f32,
) -> Option<AimTarget> {
    if !cone_deg.is_finite() || cone_deg <= 0.0 {
        return None;
    }
    let cos_limit = (cone_deg.to_radians()).cos();
    let mut best: Option<(f32, AimTarget)> = None;
    for target in targets {
        let to = crate::renderer::math::vec3_sub(target.center, origin);
        let dist = crate::renderer::math::vec3_length(to);
        if dist < 1e-3 || dist > max_distance {
            continue;
        }
        let dir_to = vec3_scale(to, 1.0 / dist);
        let cos_ang = vec3_dot(direction, dir_to);
        // Considera o raio do alvo: alvos grandes entram antes.
        let angular_radius = (target.radius / dist).clamp(0.0, 1.0).asin();
        let cos_with_radius = (cos_ang + angular_radius.sin()).min(1.0);
        if cos_with_radius < cos_limit {
            continue;
        }
        let score = cos_ang;
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, *target));
        }
    }
    best.map(|(_, t)| t)
}

/// Direcao final do tiro: olhar + ajuste de auto-aim (`aim_assist`) +
/// espalhamento (`spread_deg`) com o `roll` (0..1, deterministico).
pub fn shot_direction(
    origin: Vec3,
    direction: Vec3,
    assist: Option<AimTarget>,
    aim_assist: f32,
    spread_deg: f32,
    roll: f32,
) -> Vec3 {
    let mut dir = vec3_normalize(direction);
    if let Some(target) = assist {
        let to = crate::renderer::math::vec3_sub(target.center, origin);
        let len = crate::renderer::math::vec3_length(to);
        if len > 1e-3 {
            let toward = vec3_scale(to, 1.0 / len);
            let w = aim_assist.clamp(0.0, 1.0);
            dir = vec3_normalize([
                dir[0] * (1.0 - w) + toward[0] * w,
                dir[1] * (1.0 - w) + toward[1] * w,
                dir[2] * (1.0 - w) + toward[2] * w,
            ]);
        }
    }
    let spread = if spread_deg.is_finite() {
        spread_deg.clamp(0.0, 45.0).to_radians()
    } else {
        0.0
    };
    if spread > 0.0 {
        let angle = roll.clamp(0.0, 1.0) * std::f32::consts::TAU;
        let up = vec3(0.0, 0.0, 1.0);
        let right = vec3_normalize(vec3_cross(dir, up));
        let real_up = vec3_cross(right, dir);
        let offset = spread * roll.max(0.0);
        dir = vec3_normalize(vec3_add(
            dir,
            vec3_add(
                vec3_scale(right, angle.cos() * offset),
                vec3_scale(real_up, angle.sin() * offset),
            ),
        ));
    }
    dir
}

/// Corpo/ator alvo do raycast de balas.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotTarget {
    pub name: String,
    pub bounds: Aabb,
    /// `true` para atores destrutiveis (`Damageable`).
    pub damageable: bool,
    /// Distancia ao longo do raio.
    pub distance: f32,
}

/// Resultado do raycast de um tiro.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotHit {
    pub target: String,
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
    pub damage: f32,
    /// `true` quando o alvo e danificavel (sangue/faisca).
    pub damageable: bool,
}

/// Interseta um raio com uma AABB (slab method). Devolve `(t, normal)`.
pub fn ray_aabb(origin: Vec3, direction: Vec3, min: Vec3, max: Vec3) -> Option<(f32, Vec3)> {
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    let mut normal = [0.0f32; 3];
    for axis in 0..3 {
        let d = direction[axis];
        if d.abs() < 1e-8 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d;
        let mut t1 = (min[axis] - origin[axis]) * inv;
        let mut t2 = (max[axis] - origin[axis]) * inv;
        let mut axis_normal = [-0.0f32; 3];
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
            axis_normal[axis] = 1.0;
        } else {
            axis_normal[axis] = -1.0;
        }
        if t1 > tmin {
            tmin = t1;
            normal = axis_normal;
        }
        if t2 < tmax {
            tmax = t2;
        }
        if tmin > tmax {
            return None;
        }
    }
    if tmax < 0.0 {
        return None;
    }
    let t = if tmin >= 0.0 { tmin } else { tmax };
    Some((t, normal))
}

/// Dispara um raio contra os alvos e devolve o primeiro impacto.
pub fn trace_shot(
    origin: Vec3,
    direction: Vec3,
    targets: &[ShotTarget],
    max_range: f32,
    damage: f32,
) -> Option<ShotHit> {
    let dir = vec3_normalize(direction);
    let mut best: Option<ShotHit> = None;
    for target in targets {
        if let Some((t, normal)) = ray_aabb(origin, dir, target.bounds.min, target.bounds.max) {
            if t < 0.0 || t > max_range {
                continue;
            }
            let dmg = if target.damageable { damage } else { 0.0 };
            let hit = ShotHit {
                target: target.name.clone(),
                point: vec3_add(origin, vec3_scale(dir, t)),
                normal,
                distance: t,
                damage: dmg,
                damageable: target.damageable,
            };
            if best
                .as_ref()
                .map(|b| hit.distance < b.distance)
                .unwrap_or(true)
            {
                best = Some(hit);
            }
        }
    }
    best
}

/// Animacao da arma na tela (viewmodel) + bob/recuo/recarga.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponView {
    /// Deslocamento vertical do bob (`sin` do caminhar).
    pub bob_y: f32,
    /// Deslocamento lateral do bob.
    pub bob_x: f32,
    /// Recuo vertical (0 = parado; sobe ao atirar e volta suave).
    pub recoil: f32,
    /// Rotacao da arma na recarga (0..1).
    pub reload_swing: f32,
    /// Flash do cano (0..1, decai em ~50 ms).
    pub muzzle_flash: f32,
    /// Tempo do bob (fase acumulada).
    bob_phase: f32,
}

impl Default for WeaponView {
    fn default() -> Self {
        Self {
            bob_y: 0.0,
            bob_x: 0.0,
            recoil: 0.0,
            reload_swing: 0.0,
            muzzle_flash: 0.0,
            bob_phase: 0.0,
        }
    }
}

impl WeaponView {
    /// Avanca a animacao da viewmodel.
    ///
    /// * `speed` — velocidade horizontal do jogador (unidades/s);
    /// * `on_ground` — so balanca andando no chao;
    /// * `fired` — houve tiro neste tick;
    /// * `reload_fraction` — progresso da recarga (0..1), `None` se parada.
    pub fn update(
        &mut self,
        dt: f32,
        speed: f32,
        on_ground: bool,
        fired: bool,
        reload_fraction: Option<f32>,
        dt_since_shot: f32,
    ) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        // Bob: amplitude proporcional a velocidade (zero no ar).
        let amplitude = if on_ground {
            (speed / 420.0).clamp(0.0, 1.2) * 1.4
        } else {
            0.0
        };
        self.bob_phase += dt * (6.0 + speed / 140.0);
        let target_y = (self.bob_phase * 2.0).sin() * amplitude * 0.5;
        let target_x = (self.bob_phase).sin() * amplitude * 0.35;
        let k = (dt * 14.0).min(1.0);
        self.bob_y += (target_y - self.bob_y) * k;
        self.bob_x += (target_x - self.bob_x) * k;

        if fired {
            self.recoil = (self.recoil + 0.9).min(2.0);
            self.muzzle_flash = 1.0;
        }
        // Recoil volta ao repouso depois do tiro (spring simples).
        let settle = (dt * 9.0).min(1.0);
        self.recoil *= 1.0 - settle;
        self.muzzle_flash = (self.muzzle_flash - dt * 18.0).max(0.0);
        let _ = dt_since_shot;

        match reload_fraction {
            Some(f) => {
                // Swing: desce, gira e volta (meia onda).
                self.reload_swing = (f * std::f32::consts::PI).sin();
            }
            None => {
                self.reload_swing += (0.0 - self.reload_swing) * settle;
            }
        }
    }

    /// Offset final da arma em espaco de camera (unidades UE2).
    pub fn offset(&self) -> Vec3 {
        vec3(
            self.bob_x - self.reload_swing * 6.0,
            -(self.reload_swing * 18.0),
            self.bob_y + self.recoil * 2.2 - self.reload_swing * 10.0,
        )
    }

    /// Estado publicado no HUD (`RECOIL 1.2`).
    pub fn hud_line(&self) -> String {
        format!(
            "VM bob {:.1} recoil {:.1} flash {:.2}",
            self.bob_y, self.recoil, self.muzzle_flash
        )
    }
}

/// Efeito de impacto (particulas + som) gerado por um tiro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImpactKind {
    /// Sangue (ator danificavel).
    Blood,
    /// Faisca/poeira (parede/objeto solido).
    Sparks,
    /// Nada (tiro perdido no ceu).
    None,
}

impl ImpactKind {
    pub fn from_hit(hit: &Option<ShotHit>) -> Self {
        match hit {
            Some(h) if h.damageable => Self::Blood,
            Some(_) => Self::Sparks,
            None => Self::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pistol_has_mag_and_cadence() {
        let mut w = WeaponState::pistol();
        assert_eq!(w.mag_ammo, 17);
        assert!(w.can_fire());
        assert!(w.try_fire(true, false));
        assert!(!w.try_fire(true, true), "cadencia impede tiro duplo");
        assert_eq!(w.mag_ammo, 16);
        w.tick(0.13);
        assert!(w.try_fire(true, false));
        assert_eq!(w.mag_ammo, 15);
    }

    #[test]
    fn m16_is_full_auto_while_held() {
        let mut w = WeaponState::m16();
        // Segurar o botao dispara apos o intervalo.
        assert!(w.try_fire(true, true));
        let mut shots = 1;
        for _ in 0..20 {
            w.tick(0.05);
            if w.try_fire(false, true) {
                shots += 1;
            }
        }
        assert!(shots > 3, "shots={shots}");
        assert_eq!(w.mag_ammo, 30 - shots);
    }

    #[test]
    fn empty_mag_requires_reload() {
        let mut w = WeaponState::pistol();
        w.mag_ammo = 1;
        assert!(w.try_fire(true, false));
        assert_eq!(w.mag_ammo, 0);
        assert!(w.mag_empty());
        assert!(!w.try_fire(true, false));
        assert!(w.begin_reload());
        assert!(w.reloading());
        // Recarga nao termina antes do tempo.
        let (done, _) = w.tick(0.5);
        assert!(!done);
        let (done, _) = w.tick(0.7);
        assert!(done);
        assert_eq!(w.mag_ammo, 17);
        assert_eq!(w.ammo, 999 - 17);
    }

    #[test]
    fn reload_ignored_when_full_or_no_reserve() {
        let mut w = WeaponState::pistol();
        assert!(!w.begin_reload(), "pente cheio");
        w.mag_ammo = 3;
        w.ammo = 0;
        assert!(!w.begin_reload(), "sem reserva");
    }

    #[test]
    fn melee_never_needs_ammo() {
        let mut w = WeaponState::katana();
        assert!(w.melee);
        assert!(w.can_fire());
        for _ in 0..3 {
            assert!(w.try_fire(true, false));
            w.tick(0.6);
        }
        assert_eq!(w.hud_ammo(), "Katana");
        assert!(!w.begin_reload());
    }

    #[test]
    fn fire_on_release_waits_for_release() {
        let mut w = WeaponState::new("Grenade", FireMode::Projectile);
        w.fire_on_release = true;
        w.fire_interval = 0.0;
        assert!(!w.try_fire(true, true), "segurando nao dispara");
        w.tick(0.1);
        // Soltou: `pressed=false`/`held=false` nao dispara; o app manda
        // `pressed=true` na borda de soltura do `bFireOnRelease`.
        assert!(w.try_fire(true, false));
    }

    #[test]
    fn look_direction_and_assist_target() {
        // yaw 0 olha +X; pitch +16384 olha +Z.
        let d = look_direction(0, 0);
        assert!((d[0] - 1.0).abs() < 1e-3);
        let up = look_direction(16384, 0);
        assert!(up[2] > 0.9, "{up:?}");
        let targets = [
            AimTarget {
                center: [1000.0, 300.0, 0.0],
                radius: 30.0,
            },
            AimTarget {
                center: [800.0, 40.0, 0.0],
                radius: 30.0,
            },
        ];
        let picked = pick_assist_target([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &targets, 12.0, 2000.0);
        assert!(picked.is_some());
        assert_eq!(picked.unwrap().center[0], 800.0, "escolhe o mais alinhado");
        // Fora do cone: nada.
        assert!(
            pick_assist_target([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], &targets, 5.0, 2000.0).is_none()
        );
        // Fora do alcance: nada.
        assert!(
            pick_assist_target([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &targets, 12.0, 10.0).is_none()
        );
    }

    #[test]
    fn shot_direction_blends_assist_and_spread() {
        let origin = [0.0, 0.0, 0.0];
        let plain = shot_direction(origin, [1.0, 0.0, 0.0], None, 1.0, 0.0, 0.0);
        assert!((plain[0] - 1.0).abs() < 1e-6);
        // Com assist 100% a direcao vira a do alvo.
        let target = AimTarget {
            center: [100.0, 100.0, 0.0],
            radius: 10.0,
        };
        let assisted = shot_direction(origin, [1.0, 0.0, 0.0], Some(target), 1.0, 0.0, 0.0);
        assert!(assisted[1] > 0.5, "{assisted:?}");
        // Espalhamento desvia a direcao mas mantem unitaria.
        let spread = shot_direction(origin, [1.0, 0.0, 0.0], None, 0.0, 2.0, 0.25);
        let len = (spread[0] * spread[0] + spread[1] * spread[1] + spread[2] * spread[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-3);
        assert!(spread[1].abs() > 1e-3 || spread[2].abs() > 1e-3);
    }

    #[test]
    fn ray_aabb_hits_and_misses() {
        let min = [-10.0, -10.0, -10.0];
        let max = [10.0, 10.0, 10.0];
        let (t, normal) = ray_aabb([-100.0, 0.0, 0.0], [1.0, 0.0, 0.0], min, max).unwrap();
        assert!((t - 90.0).abs() < 1e-3);
        assert!((normal[0] + 1.0).abs() < 1e-3);
        assert!(ray_aabb([-100.0, 0.0, 0.0], [0.0, 1.0, 0.0], min, max).is_none());
        assert!(ray_aabb([-100.0, 0.0, 0.0], [-1.0, 0.0, 0.0], min, max).is_none());
        // Origem dentro da caixa: acerta a face de saida.
        let inside = ray_aabb([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], min, max).unwrap();
        assert!((inside.0 - 10.0).abs() < 1e-3);
    }

    #[test]
    fn trace_shot_picks_nearest_target() {
        let targets = vec![
            ShotTarget {
                name: "Far".to_string(),
                bounds: Aabb::from_min_max([400.0, -20.0, -20.0], [440.0, 20.0, 20.0]),
                damageable: true,
                distance: 0.0,
            },
            ShotTarget {
                name: "Near".to_string(),
                bounds: Aabb::from_min_max([100.0, -20.0, -20.0], [140.0, 20.0, 20.0]),
                damageable: false,
                distance: 0.0,
            },
        ];
        let hit =
            trace_shot([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &targets, 10_000.0, 20.0).expect("acerta");
        assert_eq!(hit.target, "Near");
        assert_eq!(hit.damage, 0.0, "objeto solido nao leva dano");
        // Alcance curto: nenhum alvo.
        assert!(trace_shot([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &targets, 50.0, 20.0).is_none());
        // Alvo danificavel leva dano.
        let h2 = trace_shot(
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            &targets[..1],
            1000.0,
            20.0,
        )
        .unwrap();
        assert_eq!(h2.damage, 20.0);
        assert_eq!(ImpactKind::from_hit(&Some(h2)), ImpactKind::Blood);
        assert_eq!(ImpactKind::from_hit(&None), ImpactKind::None);
    }

    #[test]
    fn weapon_view_bobs_recoils_and_recovers() {
        let mut view = WeaponView::default();
        // Parado: sem bob.
        for _ in 0..30 {
            view.update(0.016, 0.0, true, false, None, 1.0);
        }
        assert!(view.bob_y.abs() < 0.05);
        // Andando: bob aparece.
        for _ in 0..60 {
            view.update(0.016, 420.0, true, false, None, 1.0);
        }
        assert!(view.bob_y.abs() > 0.01 || view.bob_x.abs() > 0.01);
        // Tiro: recuo e flash.
        view.update(0.016, 0.0, true, true, None, 0.0);
        assert!(view.recoil > 0.5);
        assert!(view.muzzle_flash > 0.5);
        // Depois de um tempo, volta ao repouso.
        for _ in 0..120 {
            view.update(0.016, 0.0, true, false, None, 2.0);
        }
        assert!(view.recoil < 0.1);
        assert_eq!(view.muzzle_flash, 0.0);
        // Recarga: swing sobe e desce.
        view.update(0.016, 0.0, true, false, Some(0.5), 1.0);
        assert!(view.reload_swing > 0.9);
        view.update(0.016, 0.0, true, false, Some(0.0), 1.0);
        assert!(view.reload_swing < 0.1);
        let off = view.offset();
        assert!(off.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn weapon_tick_is_safe_with_bad_dt() {
        let mut w = WeaponState::pistol();
        assert!(!w.tick(0.0).0);
        assert!(!w.tick(-5.0).0);
        assert!(!w.tick(f32::NAN).0);
        assert_eq!(w.mag_ammo, 17);
    }
}
