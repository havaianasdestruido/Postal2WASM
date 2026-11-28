//! BSP, zonas e portais (Fase 06) — logica pura.
//!
//! O nivel UE2 (`.unr`) e descrito por uma arvore BSP de brushes: cada
//! folha contem superficies (`BspSurf`) com vertices, material, zona e
//! coordenadas de lightmap. Este modulo:
//!
//! * define o formato binario simplificado do nivel (consistente com o
//!   prefixo de [`crate::package::objects::LevelData`]: contagens de
//!   nos/superficies/zonas/atores, seguido dos dados detalhados);
//! * faz o parse ([`BspLevel::parse`]);
//! * resolve visibilidade por zona/portal (flood fill a partir da zona da
//!   camera — PVS simplificado, sem oclusao por pixel);
//! * fornece um nivel de demonstracao procedural ([`BspLevel::demo`])
//!   que exercita o mesmo caminho de desenho do mapa real.

use super::math::{vec3, vec3_cross, vec3_dot, vec3_normalize, Vec3};
use crate::package::{BinaryReader, PackageError};

/// Superficie BSP (poligono triangulado).
#[derive(Debug, Clone, PartialEq)]
pub struct BspSurf {
    /// Vertices no espaco do mundo (UE2).
    pub vertices: Vec<Vec3>,
    /// Indices de triangulos (fan a partir de `vertices`).
    pub indices: Vec<u32>,
    /// Referencia do material (objeto UE2).
    pub material_ref: i32,
    /// Indice da zona a qual a superficie pertence.
    pub zone_index: usize,
    /// Coordenadas de lightmap por vertice (UV 0..1 no atlas).
    pub lightmap_uv: Vec<[f32; 2]>,
    /// Normal da superficie (calculada dos vertices).
    pub normal: Vec3,
    /// Plano `(a, b, c, d)` com `a*x+b*y+c*z+d = 0`.
    pub plane: [f32; 4],
}

impl BspSurf {
    /// Constrói uma superficie a partir de vertices (fan triangulation).
    pub fn new(
        vertices: Vec<Vec3>,
        material_ref: i32,
        zone_index: usize,
        lightmap_uv: Vec<[f32; 2]>,
    ) -> Self {
        let mut indices = Vec::new();
        if vertices.len() >= 3 {
            for i in 1..vertices.len() - 1 {
                indices.push(0);
                indices.push(i as u32);
                indices.push((i + 1) as u32);
            }
        }
        let normal = if vertices.len() >= 3 {
            let e1 = super::math::vec3_sub(vertices[1], vertices[0]);
            let e2 = super::math::vec3_sub(vertices[2], vertices[0]);
            vec3_normalize(vec3_cross(e1, e2))
        } else {
            [0.0, 0.0, 1.0]
        };
        let d = -vec3_dot(normal, vertices.first().copied().unwrap_or([0.0, 0.0, 0.0]));
        Self {
            vertices,
            indices,
            material_ref,
            zone_index,
            lightmap_uv,
            normal,
            plane: [normal[0], normal[1], normal[2], d],
        }
    }

    /// Centroide da superficie (media dos vertices).
    pub fn centroid(&self) -> Vec3 {
        if self.vertices.is_empty() {
            return [0.0, 0.0, 0.0];
        }
        let mut sum = [0.0f32; 3];
        for v in &self.vertices {
            sum[0] += v[0];
            sum[1] += v[1];
            sum[2] += v[2];
        }
        let n = self.vertices.len() as f32;
        [sum[0] / n, sum[1] / n, sum[2] / n]
    }

    /// Vertices intercalados `pos(3) + normal(3) + uv(2) + lmuv(2)` para o
    /// pipeline opaco (10 floats por vertice).
    pub fn interleaved(&self) -> (Vec<f32>, Vec<u32>) {
        let mut verts = Vec::with_capacity(self.vertices.len() * 10);
        for (i, v) in self.vertices.iter().enumerate() {
            verts.extend_from_slice(v);
            verts.extend_from_slice(&self.normal);
            // UV planar simples a partir da posicao (fallback sem UVs).
            verts.push(v[0] * 0.01);
            verts.push(v[1] * 0.01);
            let lm = self
                .lightmap_uv
                .get(i)
                .copied()
                .unwrap_or([0.0, 0.0]);
            verts.extend_from_slice(&lm);
        }
        (verts, self.indices.clone())
    }
}

/// No da arvore BSP (plano + filhos; folhas referenciam superficies).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BspNode {
    /// Plano de divisao `(a, b, c, d)`.
    pub plane: [f32; 4],
    /// Filho da frente (`-1` = folha).
    pub front: i32,
    /// Filho de tras (`-1` = folha).
    pub back: i32,
    /// Superficies da folha (vazio em nos internos).
    pub surf_indices: Vec<usize>,
}

/// Zona do nivel (area com fog/ceu proprios).
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub name: String,
    pub fog_color: [f32; 3],
    pub fog_density: f32,
    pub fog_height: f32,
    /// `true` se e uma zona de ceu (skybox).
    pub is_sky: bool,
}

impl Default for Zone {
    fn default() -> Self {
        Self {
            name: "Zone0".to_string(),
            fog_color: [0.5, 0.6, 0.7],
            fog_density: 0.0,
            fog_height: 0.0,
            is_sky: false,
        }
    }
}

/// Portal entre duas zonas (visibilidade PVS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Portal {
    pub from_zone: usize,
    pub to_zone: usize,
    /// Superficie do portal (para culling futuro por pixel).
    pub surf_index: usize,
}

/// Ator estatico do nivel (posicao/rotacao/escala).
#[derive(Debug, Clone, PartialEq)]
pub struct BspActor {
    pub class_name: String,
    pub position: Vec3,
    pub rotation: (i32, i32, i32),
    pub scale: Vec3,
}

/// Nivel BSP completo (geometria + zonas + portais + atores).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BspLevel {
    pub surfaces: Vec<BspSurf>,
    pub nodes: Vec<BspNode>,
    pub zones: Vec<Zone>,
    pub portals: Vec<Portal>,
    pub actors: Vec<BspActor>,
}

impl BspLevel {
    /// Faz o parse do formato binario simplificado do nivel.
    ///
    /// Layout (little-endian, consistente com `LevelData::parse`):
    /// `bsp_node_count:u32, bsp_surf_count:u32, zone_count:u16,
    /// actor_count:u32`, seguido de superficies, nos, zonas, portais e
    /// atores (ver `docs/renderer.md` para a especificacao completa).
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let node_count = r.read_u32()? as usize;
        let surf_count = r.read_u32()? as usize;
        let zone_count = r.read_u16()? as usize;
        let actor_count = r.read_u32()? as usize;

        let mut surfaces = Vec::with_capacity(surf_count.min(1_000_000));
        for _ in 0..surf_count {
            let vert_count = r.read_u32()? as usize;
            let mut vertices = Vec::with_capacity(vert_count.min(1_000_000));
            for _ in 0..vert_count {
                vertices.push([r.read_f32()?, r.read_f32()?, r.read_f32()?]);
            }
            let idx_count = r.read_u32()? as usize;
            let mut indices = Vec::with_capacity(idx_count.min(1_000_000));
            for _ in 0..idx_count {
                indices.push(r.read_u32()?);
            }
            let material_ref = r.read_i32()?;
            let zone_index = r.read_u32()? as usize;
            let lm_count = r.read_u32()? as usize;
            let mut lightmap_uv = Vec::with_capacity(lm_count.min(1_000_000));
            for _ in 0..lm_count {
                lightmap_uv.push([r.read_f32()?, r.read_f32()?]);
            }
            // Normal/plano recalculados dos vertices (fonte da verdade).
            let mut surf = BspSurf::new(vertices, material_ref, zone_index, lightmap_uv);
            if !indices.is_empty() {
                surf.indices = indices;
            }
            surfaces.push(surf);
        }

        let mut nodes = Vec::with_capacity(node_count.min(1_000_000));
        for _ in 0..node_count {
            let plane = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
            let front = r.read_i32()?;
            let back = r.read_i32()?;
            let surf_count_n = r.read_u32()? as usize;
            let mut surf_indices = Vec::with_capacity(surf_count_n.min(1_000_000));
            for _ in 0..surf_count_n {
                surf_indices.push(r.read_u32()? as usize);
            }
            nodes.push(BspNode {
                plane,
                front,
                back,
                surf_indices,
            });
        }

        let mut zones = Vec::with_capacity(zone_count.min(1_000_000));
        for _ in 0..zone_count {
            let name = r.read_fstring()?;
            let fog_color = [r.read_f32()?, r.read_f32()?, r.read_f32()?];
            let fog_density = r.read_f32()?;
            let fog_height = r.read_f32()?;
            let is_sky = r.read_u8()? != 0;
            zones.push(Zone {
                name,
                fog_color,
                fog_density,
                fog_height,
                is_sky,
            });
        }

        let portal_count = r.read_u32()? as usize;
        let mut portals = Vec::with_capacity(portal_count.min(1_000_000));
        for _ in 0..portal_count {
            portals.push(Portal {
                from_zone: r.read_u32()? as usize,
                to_zone: r.read_u32()? as usize,
                surf_index: r.read_u32()? as usize,
            });
        }

        let mut actors = Vec::with_capacity(actor_count.min(1_000_000));
        for _ in 0..actor_count {
            let class_name = r.read_fstring()?;
            let position = [r.read_f32()?, r.read_f32()?, r.read_f32()?];
            let rotation = (r.read_i32()?, r.read_i32()?, r.read_i32()?);
            let scale = [r.read_f32()?, r.read_f32()?, r.read_f32()?];
            actors.push(BspActor {
                class_name,
                position,
                rotation,
                scale,
            });
        }

        Ok(Self {
            surfaces,
            nodes,
            zones,
            portals,
            actors,
        })
    }

    /// Serializa o nivel no formato binario (inverso de [`BspLevel::parse`]).
    pub fn serialize(&self) -> Vec<u8> {
        use crate::package::write_fstring;
        let mut buf = Vec::new();
        buf.extend_from_slice(&(self.nodes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(self.surfaces.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(self.zones.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(self.actors.len() as u32).to_le_bytes());
        for surf in &self.surfaces {
            buf.extend_from_slice(&(surf.vertices.len() as u32).to_le_bytes());
            for v in &surf.vertices {
                buf.extend_from_slice(&v[0].to_le_bytes());
                buf.extend_from_slice(&v[1].to_le_bytes());
                buf.extend_from_slice(&v[2].to_le_bytes());
            }
            buf.extend_from_slice(&(surf.indices.len() as u32).to_le_bytes());
            for idx in &surf.indices {
                buf.extend_from_slice(&idx.to_le_bytes());
            }
            buf.extend_from_slice(&surf.material_ref.to_le_bytes());
            buf.extend_from_slice(&(surf.zone_index as u32).to_le_bytes());
            buf.extend_from_slice(&(surf.lightmap_uv.len() as u32).to_le_bytes());
            for uv in &surf.lightmap_uv {
                buf.extend_from_slice(&uv[0].to_le_bytes());
                buf.extend_from_slice(&uv[1].to_le_bytes());
            }
        }
        for node in &self.nodes {
            for c in node.plane {
                buf.extend_from_slice(&c.to_le_bytes());
            }
            buf.extend_from_slice(&node.front.to_le_bytes());
            buf.extend_from_slice(&node.back.to_le_bytes());
            buf.extend_from_slice(&(node.surf_indices.len() as u32).to_le_bytes());
            for s in &node.surf_indices {
                buf.extend_from_slice(&(*s as u32).to_le_bytes());
            }
        }
        for zone in &self.zones {
            write_fstring(&mut buf, &zone.name);
            for c in zone.fog_color {
                buf.extend_from_slice(&c.to_le_bytes());
            }
            buf.extend_from_slice(&zone.fog_density.to_le_bytes());
            buf.extend_from_slice(&zone.fog_height.to_le_bytes());
            buf.push(if zone.is_sky { 1 } else { 0 });
        }
        buf.extend_from_slice(&(self.portals.len() as u32).to_le_bytes());
        for p in &self.portals {
            buf.extend_from_slice(&(p.from_zone as u32).to_le_bytes());
            buf.extend_from_slice(&(p.to_zone as u32).to_le_bytes());
            buf.extend_from_slice(&(p.surf_index as u32).to_le_bytes());
        }
        for actor in &self.actors {
            write_fstring(&mut buf, &actor.class_name);
            for c in actor.position {
                buf.extend_from_slice(&c.to_le_bytes());
            }
            buf.extend_from_slice(&actor.rotation.0.to_le_bytes());
            buf.extend_from_slice(&actor.rotation.1.to_le_bytes());
            buf.extend_from_slice(&actor.rotation.2.to_le_bytes());
            for c in actor.scale {
                buf.extend_from_slice(&c.to_le_bytes());
            }
        }
        buf
    }

    /// Zonas visiveis a partir de `start_zone` (flood fill pelos portais).
    ///
    /// PVS simplificado: segue portais bidirecionais. Retorna o conjunto
    /// de zonas alcancaveis (incluindo a inicial).
    pub fn visible_zones(&self, start_zone: usize) -> Vec<bool> {
        let mut visible = vec![false; self.zones.len()];
        if start_zone >= self.zones.len() {
            return visible;
        }
        let mut stack = vec![start_zone];
        visible[start_zone] = true;
        while let Some(zone) = stack.pop() {
            for portal in &self.portals {
                let next = if portal.from_zone == zone {
                    Some(portal.to_zone)
                } else if portal.to_zone == zone {
                    Some(portal.from_zone)
                } else {
                    None
                };
                if let Some(n) = next {
                    if n < visible.len() && !visible[n] {
                        visible[n] = true;
                        stack.push(n);
                    }
                }
            }
        }
        visible
    }

    /// Superficies visiveis a partir da zona da camera.
    pub fn visible_surfaces(&self, camera_zone: usize) -> Vec<usize> {
        let zones = self.visible_zones(camera_zone);
        self.surfaces
            .iter()
            .enumerate()
            .filter(|(_, s)| zones.get(s.zone_index).copied().unwrap_or(false))
            .map(|(i, _)| i)
            .collect()
    }

    /// Zona que contem o ponto (primeira superficie cujo plano o contem).
    ///
    /// Heuristica simples para o PVS: usa a zona da superficie BSP mais
    /// proxima. Para o nivel de demonstracao (2 zonas) e exata.
    pub fn zone_at(&self, point: Vec3) -> usize {
        let mut best: Option<(usize, f32)> = None;
        for surf in &self.surfaces {
            let d = (surf.plane[0] * point[0]
                + surf.plane[1] * point[1]
                + surf.plane[2] * point[2]
                + surf.plane[3])
            .abs();
            let better = match best {
                None => true,
                Some((_, bd)) => d < bd,
            };
            if better {
                best = Some((surf.zone_index, d));
            }
        }
        best.map(|(z, _)| z).unwrap_or(0)
    }

    /// Nivel de demonstracao procedural (sala BSP + ceu).
    ///
    /// Exercita o caminho completo de desenho (BSP + lightmap + zonas +
    /// portais) sem depender de assets externos. A sala tem 6 superficies
    /// (chao, 4 paredes, teto) na zona 0 e um plano de ceu na zona 1.
    pub fn demo() -> Self {
        let half = 500.0f32; // sala 1000x1000
        let height = 400.0f32;
        // Vertices no sentido anti-horario visto de fora (normal para fora).
        let floor = vec![
            vec3(-half, -half, 0.0),
            vec3(half, -half, 0.0),
            vec3(half, half, 0.0),
            vec3(-half, half, 0.0),
        ];
        let ceiling = vec![
            vec3(-half, half, height),
            vec3(half, half, height),
            vec3(half, -half, height),
            vec3(-half, -half, height),
        ];
        let wall_n = vec![
            vec3(-half, half, 0.0),
            vec3(half, half, 0.0),
            vec3(half, half, height),
            vec3(-half, half, height),
        ];
        let wall_s = vec![
            vec3(half, -half, 0.0),
            vec3(-half, -half, 0.0),
            vec3(-half, -half, height),
            vec3(half, -half, height),
        ];
        let wall_e = vec![
            vec3(half, half, 0.0),
            vec3(half, -half, 0.0),
            vec3(half, -half, height),
            vec3(half, half, height),
        ];
        let wall_w = vec![
            vec3(-half, -half, 0.0),
            vec3(-half, half, 0.0),
            vec3(-half, half, height),
            vec3(-half, -half, height),
        ];
        // Plano de ceu bem acima (zona de ceu).
        let sky = vec![
            vec3(-2000.0, -2000.0, 2000.0),
            vec3(-2000.0, 2000.0, 2000.0),
            vec3(2000.0, 2000.0, 2000.0),
            vec3(2000.0, -2000.0, 2000.0),
        ];
        let lm = |verts: &[Vec3]| -> Vec<[f32; 2]> {
            verts
                .iter()
                .map(|v| [v[0] * 0.001 + 0.5, v[1] * 0.001 + 0.5])
                .collect()
        };
        let surfaces = vec![
            BspSurf::new(floor.clone(), 1, 0, lm(&floor)),
            BspSurf::new(ceiling.clone(), 2, 0, lm(&ceiling)),
            BspSurf::new(wall_n.clone(), 3, 0, lm(&wall_n)),
            BspSurf::new(wall_s.clone(), 3, 0, lm(&wall_s)),
            BspSurf::new(wall_e.clone(), 3, 0, lm(&wall_e)),
            BspSurf::new(wall_w.clone(), 3, 0, lm(&wall_w)),
            BspSurf::new(sky.clone(), 4, 1, lm(&sky)),
        ];
        let zones = vec![
            Zone {
                name: "Room".to_string(),
                fog_color: [0.6, 0.65, 0.7],
                fog_density: 0.0005,
                fog_height: 0.0,
                is_sky: false,
            },
            Zone {
                name: "Sky".to_string(),
                fog_color: [0.4, 0.6, 0.9],
                fog_density: 0.0,
                fog_height: 0.0,
                is_sky: true,
            },
        ];
        // Portal da sala para o ceu (abertura no teto).
        let portals = vec![Portal {
            from_zone: 0,
            to_zone: 1,
            surf_index: 6,
        }];
        let actors = vec![
            BspActor {
                class_name: "PlayerStart".to_string(),
                position: [0.0, 0.0, 64.0],
                rotation: (0, 0, 0),
                scale: [1.0, 1.0, 1.0],
            },
            BspActor {
                class_name: "StaticMeshActor".to_string(),
                position: [200.0, 0.0, 50.0],
                rotation: (0, 8192, 0),
                scale: [1.0, 1.0, 1.0],
            },
        ];
        // No unico cobrindo todas as superficies (folha raiz).
        let nodes = vec![BspNode {
            plane: [0.0, 0.0, 1.0, 0.0],
            front: -1,
            back: -1,
            surf_indices: (0..surfaces.len()).collect(),
        }];
        Self {
            surfaces,
            nodes,
            zones,
            portals,
            actors,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surf_new_computes_normal_and_fan() {
        // Quadrado no plano XY: normal +Z.
        let verts = vec![
            vec3(0.0, 0.0, 0.0),
            vec3(1.0, 0.0, 0.0),
            vec3(1.0, 1.0, 0.0),
            vec3(0.0, 1.0, 0.0),
        ];
        let surf = BspSurf::new(verts, 1, 0, vec![[0.0, 0.0]; 4]);
        assert_eq!(surf.indices, vec![0, 1, 2, 0, 2, 3]);
        assert!((surf.normal[2] - 1.0).abs() < 1e-6);
        assert_eq!(surf.centroid(), [0.5, 0.5, 0.0]);
    }

    #[test]
    fn surf_interleaved_layout() {
        let verts = vec![vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0)];
        let surf = BspSurf::new(verts, 1, 0, vec![[0.5, 0.5]; 3]);
        let (data, idx) = surf.interleaved();
        assert_eq!(data.len(), 3 * 10);
        assert_eq!(idx, vec![0, 1, 2]);
        // pos(3) + normal(3) + uv(2) + lmuv(2) por vertice.
        assert_eq!(&data[8..10], &[0.5, 0.5]);
    }

    #[test]
    fn demo_level_has_room_and_sky() {
        let level = BspLevel::demo();
        assert_eq!(level.surfaces.len(), 7);
        assert_eq!(level.zones.len(), 2);
        assert!(level.zones[1].is_sky);
        assert_eq!(level.actors.len(), 2);
        // Todas as superficies da sala tem normal valida.
        for surf in &level.surfaces {
            let len = (surf.normal[0] * surf.normal[0]
                + surf.normal[1] * surf.normal[1]
                + surf.normal[2] * surf.normal[2])
                .sqrt();
            assert!((len - 1.0).abs() < 1e-4, "normal={:?}", surf.normal);
        }
    }

    #[test]
    fn visible_zones_follows_portals() {
        let level = BspLevel::demo();
        let from_room = level.visible_zones(0);
        assert_eq!(from_room, vec![true, true]);
        let from_sky = level.visible_zones(1);
        assert_eq!(from_sky, vec![true, true]);
        // Zona invalida: nada visivel.
        assert_eq!(level.visible_zones(99), vec![false, false]);
    }

    #[test]
    fn visible_surfaces_filters_by_zone() {
        let level = BspLevel::demo();
        let vis = level.visible_surfaces(0);
        assert_eq!(vis.len(), 7);
    }

    #[test]
    fn serialize_parse_roundtrip() {
        let level = BspLevel::demo();
        let bytes = level.serialize();
        let parsed = BspLevel::parse(&bytes).expect("parse do nivel serializado");
        assert_eq!(parsed.surfaces.len(), level.surfaces.len());
        assert_eq!(parsed.zones.len(), level.zones.len());
        assert_eq!(parsed.portals, level.portals);
        assert_eq!(parsed.actors.len(), level.actors.len());
        assert_eq!(parsed.actors[0].class_name, "PlayerStart");
        // Vertices preservados.
        assert_eq!(parsed.surfaces[0].vertices, level.surfaces[0].vertices);
        assert_eq!(parsed.surfaces[0].material_ref, 1);
    }

    #[test]
    fn parse_rejects_truncated_input() {
        assert!(BspLevel::parse(&[1, 2, 3]).is_err());
        assert!(BspLevel::parse(&[]).is_err());
    }

    #[test]
    fn zone_at_finds_nearest_surface_zone() {
        let level = BspLevel::demo();
        // Ponto no centro da sala: zona 0.
        assert_eq!(level.zone_at([0.0, 0.0, 100.0]), 0);
    }
}
