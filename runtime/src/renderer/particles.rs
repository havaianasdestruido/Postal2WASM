//! Emissores e particulas (Fase 06) — logica pura.
//!
//! O `Emitter` UE2 (`ParticleEmitter`, `SpriteEmitter`, `MeshEmitter`,
//! `SparkEmitter`, `BeamEmitter`) gera particulas com vida, velocidade,
//! tamanho e cor. Este modulo implementa o pool de particulas, a
//! atualizacao (gravidade/arrasto) e a geracao de vertices billboard
//! (orientados para a camera) para o pipeline de particulas.

use super::math::{vec3_add, vec3_scale, Vec3};
use super::material::{BlendMode, CompiledMaterial};

/// Parametros de um emissor UE2.
#[derive(Debug, Clone, PartialEq)]
pub struct EmitterParams {
    pub max_particles: usize,
    /// Vida (min, max) em segundos.
    pub lifetime: [f32; 2],
    /// Taxa de emissao (particulas/segundo).
    pub spawn_rate: f32,
    /// Velocidade base + dispersao.
    pub velocity: Vec3,
    pub velocity_spread: f32,
    /// Tamanho (min, max) em unidades UE2.
    pub size: [f32; 2],
    pub color: [f32; 4],
    /// Gravidade (unidades UE2/s^2, negativa = cai).
    pub gravity: f32,
    /// Arrasto (0 = nenhum).
    pub drag: f32,
    pub texture_ref: i32,
    pub blend: BlendMode,
}

impl Default for EmitterParams {
    fn default() -> Self {
        Self {
            max_particles: 256,
            lifetime: [0.5, 1.5],
            spawn_rate: 32.0,
            velocity: [0.0, 0.0, 100.0],
            velocity_spread: 50.0,
            size: [10.0, 20.0],
            color: [1.0, 1.0, 1.0, 1.0],
            gravity: -300.0,
            drag: 0.0,
            texture_ref: -1,
            blend: BlendMode::Additive,
        }
    }
}

impl EmitterParams {
    /// Emissor de sangue (decal/particula do Postal 2).
    pub fn blood() -> Self {
        Self {
            max_particles: 512,
            lifetime: [0.3, 0.8],
            spawn_rate: 64.0,
            velocity: [0.0, 0.0, 50.0],
            velocity_spread: 150.0,
            size: [8.0, 16.0],
            color: [0.6, 0.05, 0.05, 1.0],
            gravity: -500.0,
            drag: 0.5,
            texture_ref: -1,
            blend: BlendMode::AlphaBlend,
        }
    }

    /// Emissor de faisca (aditivo).
    pub fn sparks() -> Self {
        Self {
            max_particles: 256,
            lifetime: [0.2, 0.6],
            spawn_rate: 48.0,
            velocity: [0.0, 0.0, 80.0],
            velocity_spread: 200.0,
            size: [4.0, 8.0],
            color: [1.0, 0.8, 0.3, 1.0],
            gravity: -400.0,
            drag: 0.0,
            texture_ref: -1,
            blend: BlendMode::Additive,
        }
    }
}

/// Particula viva.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    pub position: Vec3,
    pub velocity: Vec3,
    pub age: f32,
    pub lifetime: f32,
    pub size: f32,
    pub color: [f32; 4],
    pub alive: bool,
}

impl Particle {
    fn dead() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            velocity: [0.0, 0.0, 0.0],
            age: 0.0,
            lifetime: 0.0,
            size: 0.0,
            color: [0.0, 0.0, 0.0, 0.0],
            alive: false,
        }
    }
}

/// Sistema de particulas de um emissor.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleSystem {
    pub params: EmitterParams,
    pub origin: Vec3,
    particles: Vec<Particle>,
    spawn_accumulator: f32,
}

impl ParticleSystem {
    pub fn new(params: EmitterParams, origin: Vec3) -> Self {
        let max = params.max_particles.max(1);
        Self {
            params,
            origin,
            particles: vec![Particle::dead(); max],
            spawn_accumulator: 0.0,
        }
    }

    /// Numero de particulas vivas.
    pub fn alive_count(&self) -> usize {
        self.particles.iter().filter(|p| p.alive).count()
    }

    /// Emite imediatamente `count` particulas a partir de `origin` (ex.: impacto de tiro / sangue / faiscas).
    pub fn emit_burst(&mut self, origin: Vec3, count: usize, rng: &mut dyn FnMut() -> f32) {
        self.origin = origin;
        for _ in 0..count {
            self.spawn_one(rng);
        }
    }

    /// Atualiza o sistema (`dt` em segundos).
    ///
    /// `rng` devolve valores em `[0, 1)` (injetado para testes).
    pub fn update(&mut self, dt: f32, rng: &mut dyn FnMut() -> f32) {
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        // Emite novas particulas.
        self.spawn_accumulator += self.params.spawn_rate * dt;
        while self.spawn_accumulator >= 1.0 {
            self.spawn_accumulator -= 1.0;
            self.spawn_one(rng);
        }
        // Integra as vivas.
        for p in &mut self.particles {
            if !p.alive {
                continue;
            }
            p.age += dt;
            if p.age >= p.lifetime {
                p.alive = false;
                continue;
            }
            p.velocity[2] += self.params.gravity * dt;
            if self.params.drag > 0.0 {
                let drag_factor = (1.0 - self.params.drag * dt).max(0.0);
                p.velocity = vec3_scale(p.velocity, drag_factor);
            }
            p.position = vec3_add(p.position, vec3_scale(p.velocity, dt));
        }
    }

    fn spawn_one(&mut self, rng: &mut dyn FnMut() -> f32) {
        let Some(slot) = self.particles.iter_mut().find(|p| !p.alive) else {
            return;
        };
        let spread = self.params.velocity_spread;
        let vel = [
            self.params.velocity[0] + (rng() * 2.0 - 1.0) * spread,
            self.params.velocity[1] + (rng() * 2.0 - 1.0) * spread,
            self.params.velocity[2] + (rng() * 2.0 - 1.0) * spread,
        ];
        let life_span = (self.params.lifetime[1] - self.params.lifetime[0]).max(0.0);
        let size_span = (self.params.size[1] - self.params.size[0]).max(0.0);
        *slot = Particle {
            position: self.origin,
            velocity: vel,
            age: 0.0,
            lifetime: self.params.lifetime[0] + rng() * life_span,
            size: self.params.size[0] + rng() * size_span,
            color: self.params.color,
            alive: true,
        };
    }

    /// Vertices billboard das particulas vivas.
    ///
    /// Layout por vertice: `pos(3) + uv(2) + color(4) + size(1)` (10
    /// floats). Cada particula gera 2 triangulos (4 vertices) orientados
    /// pelos eixos da camera (`right`, `up`).
    pub fn billboard_vertices(&self, right: Vec3, up: Vec3) -> (Vec<f32>, Vec<u32>) {
        let alive = self.alive_count();
        let mut verts = Vec::with_capacity(alive * 4 * 10);
        let mut indices = Vec::with_capacity(alive * 6);
        for p in &self.particles {
            if !p.alive {
                continue;
            }
            // Alfa desvanece no fim da vida.
            let fade = 1.0 - (p.age / p.lifetime.max(1e-6)).clamp(0.0, 1.0);
            let color = [p.color[0], p.color[1], p.color[2], p.color[3] * fade];
            let half = p.size * 0.5;
            let corners = [
                (
                    vec3_add(
                        p.position,
                        vec3_add(vec3_scale(right, -half), vec3_scale(up, -half)),
                    ),
                    [0.0, 0.0],
                ),
                (
                    vec3_add(
                        p.position,
                        vec3_add(vec3_scale(right, half), vec3_scale(up, -half)),
                    ),
                    [1.0, 0.0],
                ),
                (
                    vec3_add(
                        p.position,
                        vec3_add(vec3_scale(right, half), vec3_scale(up, half)),
                    ),
                    [1.0, 1.0],
                ),
                (
                    vec3_add(
                        p.position,
                        vec3_add(vec3_scale(right, -half), vec3_scale(up, half)),
                    ),
                    [0.0, 1.0],
                ),
            ];
            let base = (verts.len() / 10) as u32;
            for (pos, uv) in &corners {
                verts.extend_from_slice(pos);
                verts.extend_from_slice(uv);
                verts.extend_from_slice(&color);
                verts.push(p.size);
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        (verts, indices)
    }

    /// Material compilado do emissor.
    pub fn material(&self) -> CompiledMaterial {
        match self.params.blend {
            BlendMode::Additive => {
                CompiledMaterial::additive(self.params.texture_ref, self.params.color)
            }
            _ => CompiledMaterial::alpha_blend(self.params.texture_ref, self.params.color),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed_rng() -> impl FnMut() -> f32 {
        let mut state = 0.5f32;
        move || {
            state = (state * 1.618).fract();
            state
        }
    }

    #[test]
    fn spawns_and_kills_particles() {
        let params = EmitterParams {
            max_particles: 10,
            spawn_rate: 100.0,
            lifetime: [0.1, 0.1],
            ..EmitterParams::default()
        };
        let mut sys = ParticleSystem::new(params, [0.0, 0.0, 0.0]);
        let mut rng = fixed_rng();
        sys.update(0.05, &mut rng);
        assert!(sys.alive_count() > 0);
        // Apos 0.2 s, as primeiras ja morreram (vida 0.1 s).
        sys.update(0.2, &mut rng);
        // Novas foram emitidas; o total vivo e limitado pelo pool.
        assert!(sys.alive_count() <= 10);
    }

    #[test]
    fn gravity_pulls_particles_down() {
        let params = EmitterParams {
            max_particles: 4,
            spawn_rate: 1000.0,
            lifetime: [10.0, 10.0],
            velocity: [0.0, 0.0, 0.0],
            velocity_spread: 0.0,
            gravity: -100.0,
            ..EmitterParams::default()
        };
        let mut sys = ParticleSystem::new(params, [0.0, 0.0, 100.0]);
        let mut rng = fixed_rng();
        sys.update(0.5, &mut rng);
        let (verts, _) = sys.billboard_vertices([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert!(!verts.is_empty());
        // Centro da primeira particula (media dos 4 cantos) caiu de z=100.
        let mut z_sum = 0.0;
        for i in 0..4 {
            z_sum += verts[i * 10 + 2];
        }
        let center_z = z_sum / 4.0;
        assert!(center_z < 100.0, "center_z={center_z}");
    }

    #[test]
    fn billboard_layout_and_indices() {
        let params = EmitterParams {
            max_particles: 2,
            spawn_rate: 1000.0,
            lifetime: [10.0, 10.0],
            ..EmitterParams::default()
        };
        let mut sys = ParticleSystem::new(params, [0.0, 0.0, 0.0]);
        let mut rng = fixed_rng();
        sys.update(0.01, &mut rng);
        let (verts, idx) = sys.billboard_vertices([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let alive = sys.alive_count();
        assert!(alive > 0);
        assert_eq!(verts.len(), alive * 4 * 10);
        assert_eq!(idx.len(), alive * 6);
        // UVs do primeiro quad: (0,0), (1,0), (1,1), (0,1).
        assert_eq!(&verts[3..5], &[0.0, 0.0]);
        assert_eq!(&verts[13..15], &[1.0, 0.0]);
    }

    #[test]
    fn blood_and_sparks_presets() {
        let blood = EmitterParams::blood();
        assert_eq!(blood.blend, BlendMode::AlphaBlend);
        assert!(blood.color[0] > blood.color[1]);
        let sparks = EmitterParams::sparks();
        assert_eq!(sparks.blend, BlendMode::Additive);
        let sys = ParticleSystem::new(blood, [0.0, 0.0, 0.0]);
        assert!(sys.material().is_transparent());
    }

    #[test]
    fn invalid_dt_is_ignored() {
        let mut sys = ParticleSystem::new(EmitterParams::default(), [0.0, 0.0, 0.0]);
        let mut rng = fixed_rng();
        sys.update(f32::NAN, &mut rng);
        sys.update(-1.0, &mut rng);
        assert_eq!(sys.alive_count(), 0);
    }
}
