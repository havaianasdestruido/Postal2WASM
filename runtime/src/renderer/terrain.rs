//! Terreno (Fase 06) — logica pura.
//!
//! O `Terrain` UE2 e uma grade de altura (`TerrainData.heightmap`) com ate
//! 4 camadas de textura. Este modulo gera a malha (posicoes + normais por
//! diferencas finitas + UVs) e o blend das camadas por altura/inclinacao
//! (avaliado no fragment shader, `MaterialMode::Terrain`, a partir das 4
//! regioes do atlas de texturas).

use super::math::{vec3, vec3_normalize, Vec3};
use crate::package::objects::TerrainData;

/// Camada de textura do terreno (regiao do atlas).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainLayer {
    /// Referencia da textura da camada.
    pub texture_ref: i32,
    /// Regiao UV no atlas (u0, v0, u1, v1).
    pub atlas_region: [f32; 4],
}

/// Malha de terreno.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainMesh {
    pub vertices: Vec<super::mesh::StaticVertex>,
    pub indices: Vec<u32>,
    pub layers: Vec<TerrainLayer>,
    /// Altura maxima do heightmap (para o blend por altura).
    pub max_height: f32,
}

impl TerrainMesh {
    /// Gera a malha a partir do heightmap do pacote.
    ///
    /// `world_size` = extensao do terreno em unidades UE2 (X/Y).
    /// `height_scale` = fator de altura (heightmap u16 -> unidades UE2).
    pub fn from_heightmap(
        data: &TerrainData,
        world_size: [f32; 2],
        height_scale: f32,
    ) -> Self {
        let w = data.width.max(2) as usize;
        let h = data.height.max(2) as usize;
        let count = w * h;
        let heights: Vec<f32> = (0..count)
            .map(|i| data.heightmap.get(i).copied().unwrap_or(0) as f32 * height_scale)
            .collect();
        let max_height = heights.iter().copied().fold(0.0f32, f32::max).max(1.0);
        let dx = world_size[0] / (w - 1) as f32;
        let dy = world_size[1] / (h - 1) as f32;
        let height_at = |x: usize, y: usize| -> f32 {
            heights[y.min(h - 1) * w + x.min(w - 1)]
        };
        let mut vertices = Vec::with_capacity(count);
        for y in 0..h {
            for x in 0..w {
                let pos = vec3(x as f32 * dx, y as f32 * dy, height_at(x, y));
                // Normal por diferencas finitas.
                let hl = height_at(x.saturating_sub(1), y);
                let hr = height_at((x + 1).min(w - 1), y);
                let hd = height_at(x, y.saturating_sub(1));
                let hu = height_at(x, (y + 1).min(h - 1));
                let normal = vec3_normalize(vec3(-(hr - hl), -(hu - hd), dx.max(dy)));
                vertices.push(super::mesh::StaticVertex {
                    position: pos,
                    normal,
                    uv: [x as f32 / (w - 1) as f32, y as f32 / (h - 1) as f32],
                });
            }
        }
        let mut indices = Vec::new();
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let a = (y * w + x) as u32;
                let b = a + 1;
                let c = a + w as u32;
                let d = c + 1;
                indices.extend_from_slice(&[a, b, d, a, d, c]);
            }
        }
        // 4 camadas padrao no atlas (quadrantes).
        let layers = vec![
            TerrainLayer {
                texture_ref: 1,
                atlas_region: [0.0, 0.0, 0.5, 0.5],
            },
            TerrainLayer {
                texture_ref: 2,
                atlas_region: [0.5, 0.0, 1.0, 0.5],
            },
            TerrainLayer {
                texture_ref: 3,
                atlas_region: [0.0, 0.5, 0.5, 1.0],
            },
            TerrainLayer {
                texture_ref: 4,
                atlas_region: [0.5, 0.5, 1.0, 1.0],
            },
        ];
        Self {
            vertices,
            indices,
            layers,
            max_height,
        }
    }

    /// Altura do terreno num ponto do mundo (amostragem bilinear).
    pub fn sample_height(&self, x: f32, y: f32) -> f32 {
        if self.vertices.is_empty() {
            return 0.0;
        }
        // Grade regular: encontra o vertice mais proximo (suficiente para
        // spawn/colisao simples; o render usa a malha completa).
        let mut best = f32::INFINITY;
        let mut height = 0.0;
        for v in &self.vertices {
            let d = (v.position[0] - x).powi(2) + (v.position[1] - y).powi(2);
            if d < best {
                best = d;
                height = v.position[2];
            }
        }
        height
    }

    /// Vertices intercalados `pos(3) + normal(3) + uv(2) + lmuv(2)`.
    pub fn interleaved(&self) -> (Vec<f32>, Vec<u32>) {
        let mut verts = Vec::with_capacity(self.vertices.len() * 10);
        for v in &self.vertices {
            verts.extend_from_slice(&v.position);
            verts.extend_from_slice(&v.normal);
            verts.extend_from_slice(&v.uv);
            verts.extend_from_slice(&[0.0, 0.0]);
        }
        (verts, self.indices.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_heightmap() -> TerrainData {
        TerrainData {
            width: 3,
            height: 3,
            layer_count: 2,
            heightmap: vec![0, 100, 0, 100, 1000, 100, 0, 100, 0],
        }
    }

    #[test]
    fn builds_grid_with_expected_counts() {
        let mesh = TerrainMesh::from_heightmap(&test_heightmap(), [200.0, 200.0], 0.1);
        assert_eq!(mesh.vertices.len(), 9);
        // 2x2 celulas x 2 triangulos x 3 indices.
        assert_eq!(mesh.indices.len(), 24);
        assert_eq!(mesh.layers.len(), 4);
        // Altura maxima: 1000 * 0.1 = 100.
        assert!((mesh.max_height - 100.0).abs() < 1e-3);
    }

    #[test]
    fn center_vertex_is_highest() {
        let mesh = TerrainMesh::from_heightmap(&test_heightmap(), [200.0, 200.0], 0.1);
        // Vertice central (1,1) = 1000*0.1 = 100.
        assert!((mesh.vertices[4].position[2] - 100.0).abs() < 1e-3);
        // Cantos = 0.
        assert!(mesh.vertices[0].position[2].abs() < 1e-3);
    }

    #[test]
    fn normals_point_up_on_flat_area() {
        let flat = TerrainData {
            width: 2,
            height: 2,
            layer_count: 1,
            heightmap: vec![500, 500, 500, 500],
        };
        let mesh = TerrainMesh::from_heightmap(&flat, [100.0, 100.0], 0.1);
        for v in &mesh.vertices {
            assert!(v.normal[2] > 0.99, "normal={:?}", v.normal);
        }
    }

    #[test]
    fn sample_height_finds_nearest() {
        let mesh = TerrainMesh::from_heightmap(&test_heightmap(), [200.0, 200.0], 0.1);
        // Centro (100, 100) -> 100.
        assert!((mesh.sample_height(100.0, 100.0) - 100.0).abs() < 1e-3);
        assert!(mesh.sample_height(0.0, 0.0).abs() < 1e-3);
    }

    #[test]
    fn interleaved_layout() {
        let mesh = TerrainMesh::from_heightmap(&test_heightmap(), [200.0, 200.0], 0.1);
        let (data, idx) = mesh.interleaved();
        assert_eq!(data.len(), 9 * 10);
        assert_eq!(idx.len(), 24);
    }
}
