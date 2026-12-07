//! Cena do renderer (Fase 06) — logica pura.
//!
//! A [`Scene`] e a lista de itens de desenho do frame (malhas, ceu,
//! coronas, luzes, pos-processamento, canvas HUD), com culling por
//! frustum e ordenacao (opaco frente->tras, transparente tras->frente).
//! A execucao em WebGPU vive em `renderer/gpu.rs`.
//!
//! [`Scene::demo`] constrói a cena de demonstracao procedural (sala BSP +
//! caixa + terreno + particulas + ceu + HUD) que exercita todo o caminho
//! de desenho sem assets externos.

use super::bsp::BspLevel;
use super::camera::Frustum;
use super::canvas2d::{Canvas, TextAlign};
use super::lightmap::DynamicLight;
use super::material::CompiledMaterial;
use super::math::{vec3, Mat4, Vec3};
use super::mesh::{SkeletalMesh, StaticMesh};
use super::particles::{EmitterParams, ParticleSystem};
use super::post::PostParams;
use super::sky::{Corona, SkyParams};
use super::terrain::TerrainMesh;

/// AABB no espaco do mundo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn from_sphere(center: Vec3, radius: f32) -> Self {
        let r = if radius.is_finite() && radius > 0.0 {
            radius
        } else {
            0.0
        };
        Self {
            min: [
                center[0] - r,
                center[1] - r,
                center[2] - r,
            ],
            max: [
                center[0] + r,
                center[1] + r,
                center[2] + r,
            ],
        }
    }

    pub fn from_min_max(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    /// Transforma a AABB pela matriz (8 cantos).
    pub fn transform(&self, m: &Mat4) -> Self {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for xi in 0..2 {
            for yi in 0..2 {
                for zi in 0..2 {
                    let corner = [
                        if xi == 0 { self.min[0] } else { self.max[0] },
                        if yi == 0 { self.min[1] } else { self.max[1] },
                        if zi == 0 { self.min[2] } else { self.max[2] },
                    ];
                    let p = m.transform_point(corner);
                    for i in 0..3 {
                        min[i] = min[i].min(p[i]);
                        max[i] = max[i].max(p[i]);
                    }
                }
            }
        }
        Self { min, max }
    }

    pub fn center(&self) -> Vec3 {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
            (self.min[2] + self.max[2]) * 0.5,
        ]
    }

    pub fn radius(&self) -> f32 {
        let dx = (self.max[0] - self.min[0]) * 0.5;
        let dy = (self.max[1] - self.min[1]) * 0.5;
        let dz = (self.max[2] - self.min[2]) * 0.5;
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}

/// Tipo de malha (layout de vertices).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshKind {
    /// `pos + normal + uv + lmuv` (BSP, estatica, terreno, decal).
    Static,
    /// `pos + normal + uv + bones + weights` (esqueletal).
    Skinned,
    /// `pos + uv + color + size` (particulas billboard).
    Particle,
}

/// Item de desenho de malha.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawMesh {
    /// Vertices intercalados (layout conforme `kind`).
    pub vertices: Vec<f32>,
    pub indices: Vec<u32>,
    pub material: CompiledMaterial,
    pub model: Mat4,
    pub bounds: Aabb,
    pub kind: MeshKind,
    /// Incrementado quando os vertices mudam (cache de buffers no GPU).
    pub version: u64,
}

impl DrawMesh {
    pub fn new(
        vertices: Vec<f32>,
        indices: Vec<u32>,
        material: CompiledMaterial,
        model: Mat4,
        bounds: Aabb,
        kind: MeshKind,
    ) -> Self {
        Self {
            vertices,
            indices,
            material,
            model,
            bounds,
            kind,
            version: 0,
        }
    }
}

/// Cena completa de um frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    pub meshes: Vec<DrawMesh>,
    pub sky: SkyParams,
    pub coronas: Vec<Corona>,
    pub lights: Vec<DynamicLight>,
    pub post: PostParams,
    pub canvas: Canvas,
    /// Matrizes de osso achatadas (para itens `Skinned`).
    pub bone_matrices: Vec<f32>,
    /// Sistemas de particulas vivos (re-bakeados por frame).
    pub particle_systems: Vec<ParticleSystem>,
}

impl Scene {
    /// Cena de demonstracao procedural.
    pub fn demo() -> Self {
        let mut meshes = Vec::new();

        // Sala BSP (superficies com lightmap).
        let level = BspLevel::demo();
        for surf in &level.surfaces {
            let (verts, idx) = surf.interleaved();
            let material = CompiledMaterial::lightmapped(surf.material_ref, 100);
            let bounds = Aabb::from_sphere(surf.centroid(), 600.0);
            meshes.push(DrawMesh::new(
                verts,
                idx,
                material,
                Mat4::identity(),
                bounds,
                MeshKind::Static,
            ));
        }

        // Caixa estatica (crate) no centro da sala.
        let crate_mesh = StaticMesh::build_box([100.0, 100.0, 100.0]);
        let (verts, idx) = crate_mesh.interleaved();
        let (min, max) = crate_mesh.bounds();
        let model = Mat4::from_trs([200.0, 0.0, 50.0], (0, 8192, 0), [1.0, 1.0, 1.0]);
        meshes.push(DrawMesh::new(
            verts,
            idx,
            CompiledMaterial::textured(10),
            model,
            Aabb::from_min_max(min, max).transform(&model),
            MeshKind::Static,
        ));

        // Malha esqueletal de demonstracao (quad animado).
        let skel = SkeletalMesh::demo();
        let anim = SkeletalMesh::demo_anim();
        let (verts, idx) = skel.interleaved_skinned();
        let model = Mat4::from_trs([-200.0, 0.0, 0.0], (0, 0, 0), [1.0, 1.0, 1.0]);
        meshes.push(DrawMesh::new(
            verts,
            idx,
            CompiledMaterial::textured(11),
            model,
            Aabb::from_sphere([-200.0, 0.0, 100.0], 150.0),
            MeshKind::Skinned,
        ));
        let bone_matrices = skel
            .bone_matrices_uniform(Some(&anim), 0.0)
            .to_vec();

        // Terreno pequeno no canto da sala.
        let terrain_data = crate::package::objects::TerrainData {
            width: 8,
            height: 8,
            layer_count: 4,
            heightmap: (0..64)
                .map(|i| ((i % 8) * 40 + (i / 8) * 30) as u16)
                .collect(),
        };
        let terrain = TerrainMesh::from_heightmap(&terrain_data, [300.0, 300.0], 0.5);
        let (verts, idx) = terrain.interleaved();
        let model = Mat4::from_trs([-350.0, -350.0, 0.0], (0, 0, 0), [1.0, 1.0, 1.0]);
        meshes.push(DrawMesh::new(
            verts,
            idx,
            CompiledMaterial::terrain(20),
            model,
            Aabb::from_sphere([-200.0, -200.0, 50.0], 250.0),
            MeshKind::Static,
        ));

        // Particulas de sangue no centro.
        let mut blood = ParticleSystem::new(EmitterParams::blood(), [0.0, 0.0, 100.0]);
        let mut rng = || 0.5f32;
        blood.update(0.5, &mut rng);
        let (verts, idx) = blood.billboard_vertices([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        meshes.push(DrawMesh::new(
            verts,
            idx,
            blood.material(),
            Mat4::identity(),
            Aabb::from_sphere([0.0, 0.0, 100.0], 100.0),
            MeshKind::Particle,
        ));
        let particle_systems = vec![blood];

        // HUD do Canvas: titulo + instrucao.
        let mut canvas = Canvas::new(640.0, 480.0);
        canvas.draw_text(
            320.0,
            20.0,
            "POSTAL 2 WASM",
            3.0,
            [1.0, 0.85, 0.3, 1.0],
            TextAlign::Center,
        );
        canvas.draw_text(
            320.0,
            60.0,
            "PHASE 07 - AUDIO + INPUT + LOOP",
            1.0,
            [0.8, 0.9, 1.0, 1.0],
            TextAlign::Center,
        );
        canvas.draw_text(
            320.0,
            450.0,
            "CLIQUE PARA FULLSCREEN",
            1.0,
            [0.6, 0.6, 0.6, 1.0],
            TextAlign::Center,
        );

        Self {
            meshes,
            sky: SkyParams::default(),
            coronas: vec![Corona::sun([500.0, 300.0, 800.0])],
            lights: vec![
                DynamicLight::point([0.0, 0.0, 300.0], [1.0, 0.9, 0.7], 1200.0, 1.2),
                DynamicLight::directional([0.3, 0.2, -1.0], [0.6, 0.7, 0.9], 0.4),
            ],
            post: PostParams::game(),
            canvas,
            bone_matrices,
            particle_systems,
        }
    }

    /// Monta a cena a partir de um nivel BSP (mapa real ou demo).
    ///
    /// Usa a zona da camera para escolher as superficies visiveis (PVS +
    /// portais, ver [`BspLevel::visible_surfaces`]), aplica o fog da zona
    /// atual e a cor da zona de ceu, e instancia os atores do nivel como
    /// caixas (placeholder ate as malhas reais entrarem na Phase 08).
    pub fn from_level(level: &BspLevel, camera_pos: Vec3) -> Self {
        let camera_zone = level.zone_at(camera_pos);
        let mut meshes = Vec::new();

        // Superficies visiveis da zona da camera.
        for surf_idx in level.visible_surfaces(camera_zone) {
            let Some(surf) = level.surfaces.get(surf_idx) else {
                continue;
            };
            let (verts, idx) = surf.interleaved();
            if verts.is_empty() || idx.is_empty() {
                continue;
            }
            let center = surf.centroid();
            // Raio conservador a partir dos vertices reais da superficie.
            let radius = surf
                .vertices
                .iter()
                .map(|v| {
                    let d = [v[0] - center[0], v[1] - center[1], v[2] - center[2]];
                    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
                })
                .fold(1.0f32, f32::max);
            meshes.push(DrawMesh::new(
                verts,
                idx,
                CompiledMaterial::lightmapped(surf.material_ref, 64),
                Mat4::identity(),
                Aabb::from_sphere(center, radius),
                MeshKind::Static,
            ));
        }

        // Atores do nivel como caixas (StaticMesh procedural).
        for actor in &level.actors {
            let size = [
                50.0 * actor.scale[0].abs().max(0.1),
                50.0 * actor.scale[1].abs().max(0.1),
                50.0 * actor.scale[2].abs().max(0.1),
            ];
            let mesh = StaticMesh::build_box(size);
            let (verts, idx) = mesh.interleaved();
            let (min, max) = mesh.bounds();
            let model = Mat4::from_trs(actor.position, actor.rotation, [1.0, 1.0, 1.0]);
            meshes.push(DrawMesh::new(
                verts,
                idx,
                CompiledMaterial::textured(0),
                model,
                Aabb::from_min_max(min, max).transform(&model),
                MeshKind::Static,
            ));
        }

        // Ceu: gradiente da zona de ceu + fog da zona atual.
        let mut sky = SkyParams::default();
        if let Some(zone) = level.zones.iter().find(|z| z.is_sky) {
            sky.horizon_color = zone.fog_color;
            sky.zenith_color = [
                zone.fog_color[0] * 0.45,
                zone.fog_color[1] * 0.55,
                zone.fog_color[2] * 0.85,
            ];
        }
        if let Some(zone) = level.zones.get(camera_zone) {
            sky.fog_color = zone.fog_color;
            sky.fog_density = zone.fog_density;
            sky.fog_height = zone.fog_height;
        }

        Self {
            meshes,
            sky,
            coronas: Vec::new(),
            lights: Vec::new(),
            post: PostParams::game(),
            canvas: Canvas::default(),
            bone_matrices: Vec::new(),
            particle_systems: Vec::new(),
        }
    }

    /// Indices das malhas visiveis no frustum.
    pub fn cull(&self, frustum: &Frustum) -> Vec<usize> {
        self.meshes
            .iter()
            .enumerate()
            .filter(|(_, m)| frustum.test_aabb(m.bounds.min, m.bounds.max))
            .map(|(i, _)| i)
            .collect()
    }

    /// Malhas opacas visiveis, ordenadas frente->tras (early-z).
    pub fn sorted_opaque(&self, visible: &[usize], camera_pos: Vec3) -> Vec<usize> {
        let mut items: Vec<usize> = visible
            .iter()
            .copied()
            .filter(|&i| !self.meshes[i].material.is_transparent())
            .collect();
        items.sort_by(|&a, &b| {
            let da = dist_sq(self.meshes[a].bounds.center(), camera_pos);
            let db = dist_sq(self.meshes[b].bounds.center(), camera_pos);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
        items
    }

    /// Malhas transparentes visiveis, ordenadas tras->frente (blend).
    pub fn sorted_transparent(&self, visible: &[usize], camera_pos: Vec3) -> Vec<usize> {
        let mut items: Vec<usize> = visible
            .iter()
            .copied()
            .filter(|&i| self.meshes[i].material.is_transparent())
            .collect();
        items.sort_by(|&a, &b| {
            let da = dist_sq(self.meshes[a].bounds.center(), camera_pos);
            let db = dist_sq(self.meshes[b].bounds.center(), camera_pos);
            db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
        });
        items
    }

    /// Dispara uma rajada de particulas numa origem (tiro da Phase 07).
    ///
    /// Cria o [`ParticleSystem`] e a malha billboard correspondente (a
    /// mesma ordem e mantida para o [`Scene::update_particles`] casar os
    /// sistemas com as malhas). Limite de sistemas vivos para nao crescer
    /// sem parar: o mais antigo e descartado.
    pub fn spawn_burst(&mut self, origin: Vec3, params: EmitterParams, right: Vec3, up: Vec3) {
        const MAX_SYSTEMS: usize = 16;
        if self.particle_systems.len() >= MAX_SYSTEMS {
            self.particle_systems.remove(0);
            if let Some(pos) = self.meshes.iter().position(|m| m.kind == MeshKind::Particle) {
                self.meshes.remove(pos);
            }
        }
        let mut system = ParticleSystem::new(params, origin);
        let mut rng = || 0.5f32;
        system.update(0.02, &mut rng);
        let (verts, idx) = system.billboard_vertices(right, up);
        self.meshes.push(DrawMesh::new(
            verts,
            idx,
            system.material(),
            Mat4::identity(),
            Aabb::from_sphere(origin, 250.0),
            MeshKind::Particle,
        ));
        self.particle_systems.push(system);
    }

    /// Atualiza as particulas da cena e re-bakeia os vertices billboard.
    ///
    /// `right`/`up` sao os eixos da camera (para os billboards).
    /// Cada sistema corresponde, em ordem, a uma malha `Particle`.
    pub fn update_particles(
        &mut self,
        dt: f32,
        rng: &mut dyn FnMut() -> f32,
        right: Vec3,
        up: Vec3,
    ) {
        let mut particle_mesh_idx = 0usize;
        for system in &mut self.particle_systems {
            system.update(dt, rng);
            let (verts, idx) = system.billboard_vertices(right, up);
            // Encontra a malha de particulas correspondente.
            let mut found = None;
            let mut seen = 0usize;
            for (i, mesh) in self.meshes.iter().enumerate() {
                if mesh.kind == MeshKind::Particle {
                    if seen == particle_mesh_idx {
                        found = Some(i);
                        break;
                    }
                    seen += 1;
                }
            }
            if let Some(i) = found {
                let mesh = &mut self.meshes[i];
                mesh.vertices = verts;
                mesh.indices = idx;
                mesh.version = mesh.version.wrapping_add(1);
            }
            particle_mesh_idx += 1;
        }
    }
}

fn dist_sq(a: Vec3, b: Vec3) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// Ponto de spawn da demonstracao (centro da sala BSP).
pub fn demo_camera_position(time_s: f32) -> Vec3 {
    // Orbita lenta ao redor do centro da sala.
    let angle = time_s * 0.15;
    vec3(angle.cos() * 350.0, angle.sin() * 350.0, 200.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::camera::Camera;

    #[test]
    fn aabb_transform_and_radius() {
        let aabb = Aabb::from_min_max([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]);
        assert_eq!(aabb.center(), [0.0, 0.0, 0.0]);
        assert!((aabb.radius() - 1.732).abs() < 0.01);
        let moved = aabb.transform(&Mat4::translation([10.0, 0.0, 0.0]));
        assert_eq!(moved.center(), [10.0, 0.0, 0.0]);
    }

    #[test]
    fn demo_scene_has_all_item_types() {
        let scene = Scene::demo();
        // 7 BSP + caixa + esqueletal + terreno + particulas = 11.
        assert_eq!(scene.meshes.len(), 11);
        assert!(scene.meshes.iter().any(|m| m.kind == MeshKind::Skinned));
        assert!(scene.meshes.iter().any(|m| m.kind == MeshKind::Particle));
        assert!(!scene.lights.is_empty());
        assert_eq!(scene.coronas.len(), 1);
        assert!(!scene.canvas.commands.is_empty());
        assert!(!scene.bone_matrices.is_empty());
    }

    #[test]
    fn from_level_uses_visible_zone_surfaces_and_fog() {
        let level = BspLevel::demo();
        let spawn = [0.0, 0.0, 200.0];
        let scene = Scene::from_level(&level, spawn);
        // Uma malha por superficie visivel da zona da camera (PVS) + uma
        // caixa por ator do nivel.
        let visible = level.visible_surfaces(level.zone_at(spawn)).len();
        assert!(visible > 0);
        let lit = scene
            .meshes
            .iter()
            .filter(|m| m.material.lightmap_ref >= 0)
            .count();
        assert_eq!(lit, visible);
        assert_eq!(scene.meshes.len(), visible + level.actors.len());
        // Todas as malhas sao estaticas.
        assert!(scene.meshes.iter().all(|m| m.kind == MeshKind::Static));
        // Fog veio da zona atual (nao do default).
        let zone = &level.zones[level.zone_at(spawn)];
        assert_eq!(scene.sky.fog_color, zone.fog_color);
        assert!((scene.sky.fog_density - zone.fog_density).abs() < 1e-9);
        assert!((scene.sky.fog_height - zone.fog_height).abs() < 1e-9);
    }

    #[test]
    fn from_level_culls_by_zone_visibility() {
        let level = BspLevel::demo();
        let inside = Scene::from_level(&level, [0.0, 0.0, 200.0]);
        // Muito longe/fora da sala: nao inventa geometria nova.
        let outside = Scene::from_level(&level, [100000.0, 100000.0, 0.0]);
        let lit = |s: &Scene| {
            s.meshes
                .iter()
                .filter(|m| m.material.lightmap_ref >= 0)
                .count()
        };
        assert!(lit(&inside) <= level.surfaces.len());
        assert!(lit(&outside) <= level.surfaces.len());
        // O ceu da zona de ceu vira o gradiente do horizonte.
        if let Some(sky_zone) = level.zones.iter().find(|z| z.is_sky) {
            assert_eq!(outside.sky.horizon_color, sky_zone.fog_color);
            assert_eq!(inside.sky.horizon_color, sky_zone.fog_color);
        }
    }

    #[test]
    fn from_level_instantiates_actors() {
        let mut level = BspLevel::demo();
        level.actors.push(crate::renderer::bsp::BspActor {
            class_name: "Crate".to_string(),
            position: [100.0, 0.0, 50.0],
            rotation: (0, 0, 0),
            scale: [1.0, 1.0, 1.0],
        });
        let scene = Scene::from_level(&level, [0.0, 0.0, 200.0]);
        // Atores sao caixas sem lightmap (material texturizado).
        let actor_meshes = scene
            .meshes
            .iter()
            .filter(|m| m.material.lightmap_ref < 0)
            .count();
        assert_eq!(actor_meshes, level.actors.len());
        assert!(actor_meshes >= 1);
    }

    #[test]
    fn cull_removes_behind_camera() {
        // Cena sintetica: uma caixa a frente (+X) e outra atras (-X).
        let mut scene = Scene::default();
        let mesh = StaticMesh::build_box([100.0, 100.0, 100.0]);
        let (verts, idx) = mesh.interleaved();
        let (min, max) = mesh.bounds();
        for x in [500.0f32, -500.0] {
            let model = Mat4::translation([x, 0.0, 0.0]);
            scene.meshes.push(DrawMesh::new(
                verts.clone(),
                idx.clone(),
                CompiledMaterial::textured(1),
                model,
                Aabb::from_min_max(min, max).transform(&model),
                MeshKind::Static,
            ));
        }
        // Olhando para +X: so a caixa da frente.
        let camera = Camera::new([0.0, 0.0, 0.0], (0, 0, 0));
        let visible = scene.cull(&camera.frustum(16.0 / 9.0));
        assert_eq!(visible, vec![0]);
        // Yaw 180 (olhando para -X): so a caixa de tras.
        let back = Camera::new([0.0, 0.0, 0.0], (0, 32768, 0));
        let visible_back = scene.cull(&back.frustum(16.0 / 9.0));
        assert_eq!(visible_back, vec![1]);
    }

    #[test]
    fn opaque_and_transparent_split() {
        let scene = Scene::demo();
        let visible: Vec<usize> = (0..scene.meshes.len()).collect();
        let opaque = scene.sorted_opaque(&visible, [0.0, 0.0, 0.0]);
        let transparent = scene.sorted_transparent(&visible, [0.0, 0.0, 0.0]);
        assert_eq!(opaque.len() + transparent.len(), scene.meshes.len());
        // Particulas sao transparentes.
        let particle_idx = scene
            .meshes
            .iter()
            .position(|m| m.kind == MeshKind::Particle)
            .expect("particulas");
        assert!(transparent.contains(&particle_idx));
        assert!(!opaque.contains(&particle_idx));
    }

    #[test]
    fn demo_camera_orbits() {
        let a = demo_camera_position(0.0);
        let b = demo_camera_position(10.0);
        assert_ne!(a, b);
        // Raio constante (350) no plano XY.
        let r = (a[0] * a[0] + a[1] * a[1]).sqrt();
        assert!((r - 350.0).abs() < 1e-3);
    }
}
