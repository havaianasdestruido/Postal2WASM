//! Malhas estaticas e esqueletais (Fase 06) — logica pura.
//!
//! * **Static meshes:** vertices `pos + normal + uv`, secoes por material,
//!   conversao a partir de [`StaticMeshData`] do pacote e primitivas de
//!   demonstracao (caixa, plano).
//! * **Skeletal meshes (`.ukx`):** ossos, vertices com pesos, skinning em
//!   GPU (matrizes de osso por frame) com referencia em CPU
//!   ([`SkeletalMesh::skin_vertices_cpu`]), sequencias de animacao
//!   (tracks de posicao/rotacao/escala) e `AttachToBone`.
//! * **Ragdoll:** hook ([`RagdollHook`]) para a Phase 08 (Rapier); a
//!   implementacao atual e um stub documentado que mantem o esqueleto
//!   animado.

use super::math::{vec3, vec3_normalize, Mat4, Vec3};
use crate::package::objects::StaticMeshData;

/// Vertice de malha estatica.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticVertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: [f32; 2],
}

/// Secao de malha (faixa de indices com um material).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshSection {
    pub material_ref: i32,
    pub index_start: usize,
    pub index_count: usize,
}

/// Malha estatica (geometria + secoes).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticMesh {
    pub vertices: Vec<StaticVertex>,
    pub indices: Vec<u32>,
    pub sections: Vec<MeshSection>,
}

impl StaticMesh {
    /// Converte os dados do pacote (`StaticMeshData`) para a malha.
    pub fn from_package(data: &StaticMeshData) -> Self {
        let vertices = data
            .vertices
            .iter()
            .map(|v| StaticVertex {
                position: v.position,
                normal: vec3_normalize(v.normal),
                uv: v.uv,
            })
            .collect();
        let indices = data.indices.iter().map(|&i| i as u32).collect();
        let sections = if data.section_count > 0 {
            vec![MeshSection {
                material_ref: 0,
                index_start: 0,
                index_count: data.indices.len(),
            }]
        } else {
            Vec::new()
        };
        Self {
            vertices,
            indices,
            sections,
        }
    }

    /// Caixa centrada na origem com `size` (demo/testes).
    pub fn build_box(size: Vec3) -> Self {
        let hx = size[0] * 0.5;
        let hy = size[1] * 0.5;
        let hz = size[2] * 0.5;
        // 6 faces x 4 vertices (normais por face).
        let faces: [([Vec3; 4], Vec3); 6] = [
            (
                [
                    vec3(-hx, -hy, -hz),
                    vec3(hx, -hy, -hz),
                    vec3(hx, -hy, hz),
                    vec3(-hx, -hy, hz),
                ],
                [0.0, -1.0, 0.0],
            ),
            (
                [
                    vec3(hx, hy, -hz),
                    vec3(-hx, hy, -hz),
                    vec3(-hx, hy, hz),
                    vec3(hx, hy, hz),
                ],
                [0.0, 1.0, 0.0],
            ),
            (
                [
                    vec3(hx, -hy, -hz),
                    vec3(hx, hy, -hz),
                    vec3(hx, hy, hz),
                    vec3(hx, -hy, hz),
                ],
                [1.0, 0.0, 0.0],
            ),
            (
                [
                    vec3(-hx, hy, -hz),
                    vec3(-hx, -hy, -hz),
                    vec3(-hx, -hy, hz),
                    vec3(-hx, hy, hz),
                ],
                [-1.0, 0.0, 0.0],
            ),
            (
                [
                    vec3(-hx, -hy, hz),
                    vec3(hx, -hy, hz),
                    vec3(hx, hy, hz),
                    vec3(-hx, hy, hz),
                ],
                [0.0, 0.0, 1.0],
            ),
            (
                [
                    vec3(hx, hy, -hz),
                    vec3(-hx, hy, -hz),
                    vec3(-hx, -hy, -hz),
                    vec3(hx, -hy, -hz),
                ],
                [0.0, 0.0, -1.0],
            ),
        ];
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        for (face, normal) in &faces {
            let base = vertices.len() as u32;
            for (i, pos) in face.iter().enumerate() {
                vertices.push(StaticVertex {
                    position: *pos,
                    normal: *normal,
                    uv: uvs[i],
                });
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        let count = indices.len();
        Self {
            vertices,
            indices,
            sections: vec![MeshSection {
                material_ref: 0,
                index_start: 0,
                index_count: count,
            }],
        }
    }

    /// Plano horizontal `size x size` no chao (demo/testes).
    pub fn build_plane(size: f32) -> Self {
        let h = size * 0.5;
        let vertices = vec![
            StaticVertex {
                position: vec3(-h, -h, 0.0),
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
            },
            StaticVertex {
                position: vec3(h, -h, 0.0),
                normal: [0.0, 0.0, 1.0],
                uv: [1.0, 0.0],
            },
            StaticVertex {
                position: vec3(h, h, 0.0),
                normal: [0.0, 0.0, 1.0],
                uv: [1.0, 1.0],
            },
            StaticVertex {
                position: vec3(-h, h, 0.0),
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 1.0],
            },
        ];
        Self {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
            sections: vec![MeshSection {
                material_ref: 0,
                index_start: 0,
                index_count: 6,
            }],
        }
    }

    /// Vertices intercalados `pos(3) + normal(3) + uv(2) + lmuv(2)` (10
    /// floats) para o pipeline opaco. `lmuv` e zero (sem lightmap).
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

    /// AABB da malha (espaco local).
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for v in &self.vertices {
            for i in 0..3 {
                min[i] = min[i].min(v.position[i]);
                max[i] = max[i].max(v.position[i]);
            }
        }
        if min[0] == f32::INFINITY {
            return ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
        }
        (min, max)
    }
}

/// Osso de malha esqueletal.
#[derive(Debug, Clone, PartialEq)]
pub struct Bone {
    pub name: String,
    /// Indice do osso pai (`-1` = raiz).
    pub parent: i32,
    /// Matriz de bind pose (local ao pai).
    pub bind_matrix: Mat4,
    pub length: f32,
}

/// Vertice com skinning (ate 4 ossos).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinnedVertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: [f32; 2],
    pub bones: [u8; 4],
    pub weights: [f32; 4],
}

/// Chave de animacao (posicao + rotador UE2 + escala).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimKey {
    pub time: f32,
    pub position: Vec3,
    pub rotation: (i32, i32, i32),
    pub scale: Vec3,
}

/// Trilha de animacao de um osso.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimTrack {
    pub bone_index: usize,
    pub keys: Vec<AnimKey>,
}

/// Sequencia de animacao (`.ukx`).
#[derive(Debug, Clone, PartialEq)]
pub struct AnimSequence {
    pub name: String,
    pub duration: f32,
    pub tracks: Vec<AnimTrack>,
}

/// Malha esqueletal (`.ukx`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkeletalMesh {
    pub bones: Vec<Bone>,
    pub vertices: Vec<SkinnedVertex>,
    pub indices: Vec<u32>,
    pub sections: Vec<MeshSection>,
}

/// Numero maximo de ossos suportado pelo uniform de skinning no WGSL.
pub const MAX_BONES: usize = 64;

impl SkeletalMesh {
    /// Malha esqueletal de demonstracao: 2 ossos (raiz + espinha) e um
    /// quadriculado animavel.
    pub fn demo() -> Self {
        let bones = vec![
            Bone {
                name: "Root".to_string(),
                parent: -1,
                bind_matrix: Mat4::translation([0.0, 0.0, 0.0]),
                length: 50.0,
            },
            Bone {
                name: "Spine".to_string(),
                parent: 0,
                bind_matrix: Mat4::translation([0.0, 0.0, 50.0]),
                length: 50.0,
            },
        ];
        let vertices = vec![
            SkinnedVertex {
                position: vec3(-25.0, -25.0, 0.0),
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
                bones: [0, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            },
            SkinnedVertex {
                position: vec3(25.0, -25.0, 0.0),
                normal: [0.0, 0.0, 1.0],
                uv: [1.0, 0.0],
                bones: [0, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            },
            SkinnedVertex {
                position: vec3(25.0, 25.0, 100.0),
                normal: [0.0, 0.0, 1.0],
                uv: [1.0, 1.0],
                bones: [1, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            },
            SkinnedVertex {
                position: vec3(-25.0, 25.0, 100.0),
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 1.0],
                bones: [1, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            },
        ];
        Self {
            bones,
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
            sections: vec![MeshSection {
                material_ref: 0,
                index_start: 0,
                index_count: 6,
            }],
        }
    }

    /// Animacao de demonstracao: a espinha balanca em yaw.
    pub fn demo_anim() -> AnimSequence {
        AnimSequence {
            name: "DemoIdle".to_string(),
            duration: 2.0,
            tracks: vec![AnimTrack {
                bone_index: 1,
                keys: vec![
                    AnimKey {
                        time: 0.0,
                        position: [0.0, 0.0, 50.0],
                        rotation: (0, -8192, 0),
                        scale: [1.0, 1.0, 1.0],
                    },
                    AnimKey {
                        time: 1.0,
                        position: [0.0, 0.0, 50.0],
                        rotation: (0, 8192, 0),
                        scale: [1.0, 1.0, 1.0],
                    },
                    AnimKey {
                        time: 2.0,
                        position: [0.0, 0.0, 50.0],
                        rotation: (0, -8192, 0),
                        scale: [1.0, 1.0, 1.0],
                    },
                ],
            }],
        }
    }

    /// Matrizes de osso no mundo para `time_s` (referencia em CPU).
    ///
    /// Sem animacao, usa o bind pose. Com animacao, interpola as trilhas
    /// (posicao/escala linear, rotacao por slerp simplificado via lerp de
    /// eixos) e compoe a hierarquia pai -> filho.
    pub fn bone_world_matrices(
        &self,
        anim: Option<&AnimSequence>,
        time_s: f32,
    ) -> Vec<Mat4> {
        let count = self.bones.len().min(MAX_BONES);
        let mut world = vec![Mat4::identity(); count];
        for i in 0..count {
            let local = match anim.and_then(|a| a.tracks.iter().find(|t| t.bone_index == i)) {
                Some(track) => sample_track(track, time_s),
                None => self.bones[i].bind_matrix,
            };
            let parent = self.bones[i].parent;
            world[i] = if parent >= 0 && (parent as usize) < i {
                world[parent as usize].mul(local)
            } else {
                local
            };
        }
        world
    }

    /// Skinning em CPU (referencia para validar o skinning em GPU).
    pub fn skin_vertices_cpu(&self, bone_mats: &[Mat4]) -> Vec<StaticVertex> {
        self.vertices
            .iter()
            .map(|v| {
                let mut pos = [0.0f32; 3];
                let mut nrm = [0.0f32; 3];
                for k in 0..4 {
                    let w = v.weights[k];
                    if w <= 0.0 {
                        continue;
                    }
                    let bone = v.bones[k] as usize;
                    if let Some(m) = bone_mats.get(bone) {
                        let p = m.transform_point(v.position);
                        let n = m.transform_direction(v.normal);
                        pos[0] += p[0] * w;
                        pos[1] += p[1] * w;
                        pos[2] += p[2] * w;
                        nrm[0] += n[0] * w;
                        nrm[1] += n[1] * w;
                        nrm[2] += n[2] * w;
                    }
                }
                StaticVertex {
                    position: pos,
                    normal: vec3_normalize(nrm),
                    uv: v.uv,
                }
            })
            .collect()
    }

    /// Matrizes de osso achatadas para upload (uniform no WGSL).
    ///
    /// Retorna `MAX_BONES * 16` floats (ossos ausentes = identidade).
    pub fn bone_matrices_uniform(
        &self,
        anim: Option<&AnimSequence>,
        time_s: f32,
    ) -> [f32; MAX_BONES * 16] {
        let mats = self.bone_world_matrices(anim, time_s);
        let mut out = [0.0f32; MAX_BONES * 16];
        for i in 0..MAX_BONES {
            let m = mats.get(i).copied().unwrap_or(Mat4::identity());
            out[i * 16..(i + 1) * 16].copy_from_slice(&m.to_array());
        }
        out
    }

    /// Vertices intercalados para o pipeline esqueletal:
    /// `pos(3) + normal(3) + uv(2) + bones(4) + weights(4)` (16 floats).
    pub fn interleaved_skinned(&self) -> (Vec<f32>, Vec<u32>) {
        let mut verts = Vec::with_capacity(self.vertices.len() * 16);
        for v in &self.vertices {
            verts.extend_from_slice(&v.position);
            verts.extend_from_slice(&v.normal);
            verts.extend_from_slice(&v.uv);
            for b in v.bones {
                verts.push(b as f32);
            }
            verts.extend_from_slice(&v.weights);
        }
        (verts, self.indices.clone())
    }

    /// Anexa um ator a um osso (`AttachToBone` UE2).
    ///
    /// Retorna a matriz do mundo do anexo (osso * deslocamento local).
    pub fn attach_to_bone(
        &self,
        bone_mats: &[Mat4],
        bone_name: &str,
        offset: Vec3,
        rotation: (i32, i32, i32),
    ) -> Option<Mat4> {
        let idx = self.bones.iter().position(|b| b.name == bone_name)?;
        let bone = bone_mats.get(idx)?;
        let local = Mat4::from_trs(offset, rotation, [1.0, 1.0, 1.0]);
        Some(bone.mul(local))
    }
}

/// Amostra uma trilha de animacao no tempo (looping, lerp linear).
fn sample_track(track: &AnimTrack, time_s: f32) -> Mat4 {
    if track.keys.is_empty() {
        return Mat4::identity();
    }
    if track.keys.len() == 1 {
        let k = track.keys[0];
        return Mat4::from_trs(k.position, k.rotation, k.scale);
    }
    let duration = track.keys.last().map(|k| k.time).unwrap_or(0.0);
    let t = if duration > 0.0 {
        time_s.rem_euclid(duration)
    } else {
        0.0
    };
    // Encontra o segmento.
    let mut a = track.keys[0];
    let mut b = track.keys[track.keys.len() - 1];
    for pair in track.keys.windows(2) {
        if t >= pair[0].time && t <= pair[1].time {
            a = pair[0];
            b = pair[1];
            break;
        }
    }
    let span = (b.time - a.time).max(1e-6);
    let f = ((t - a.time) / span).clamp(0.0, 1.0);
    let pos = super::math::vec3_lerp(a.position, b.position, f);
    let scale = super::math::vec3_lerp(a.scale, b.scale, f);
    // Rotacao: lerp dos componentes URU (suficiente para idle/demo).
    let rot = (
        a.rotation.0 + ((b.rotation.0 - a.rotation.0) as f32 * f) as i32,
        a.rotation.1 + ((b.rotation.1 - a.rotation.1) as f32 * f) as i32,
        a.rotation.2 + ((b.rotation.2 - a.rotation.2) as f32 * f) as i32,
    );
    Mat4::from_trs(pos, rot, scale)
}

/// Hook de ragdoll para a Phase 08 (fisica Karma/Rapier).
///
/// A Phase 06 entrega o esqueleto animado; a fisica de ragdoll entra na
/// Phase 08. Este trait define o contrato: um sistema de ragdoll pode
/// sobrescrever as matrizes de osso a partir do estado fisico.
pub trait RagdollHook {
    /// Aplica o estado fisico as matrizes de osso. Retorna `true` se o
    /// ragdoll assumiu (a animacao e ignorada).
    fn apply_ragdoll(&mut self, bone_mats: &mut [Mat4]) -> bool;
}

/// Stub de ragdoll: nunca assume (a animacao continua valendo).
#[derive(Debug, Default)]
pub struct StubRagdoll;

impl RagdollHook for StubRagdoll {
    fn apply_ragdoll(&mut self, _bone_mats: &mut [Mat4]) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_has_24_vertices_and_36_indices() {
        let mesh = StaticMesh::build_box([100.0, 100.0, 100.0]);
        assert_eq!(mesh.vertices.len(), 24);
        assert_eq!(mesh.indices.len(), 36);
        let (min, max) = mesh.bounds();
        assert_eq!(min, [-50.0, -50.0, -50.0]);
        assert_eq!(max, [50.0, 50.0, 50.0]);
        let (data, idx) = mesh.interleaved();
        assert_eq!(data.len(), 24 * 10);
        assert_eq!(idx.len(), 36);
    }

    #[test]
    fn plane_faces_up() {
        let mesh = StaticMesh::build_plane(100.0);
        assert_eq!(mesh.vertices.len(), 4);
        assert!(mesh.vertices.iter().all(|v| v.normal == [0.0, 0.0, 1.0]));
    }

    #[test]
    fn from_package_converts_vertices() {
        let data = StaticMeshData {
            vertices: vec![crate::package::objects::StaticMeshVertex {
                position: [1.0, 2.0, 3.0],
                normal: [0.0, 0.0, 2.0],
                uv: [0.5, 0.5],
            }],
            indices: vec![0, 0, 0],
            section_count: 1,
        };
        let mesh = StaticMesh::from_package(&data);
        assert_eq!(mesh.vertices.len(), 1);
        // Normal normalizada.
        assert_eq!(mesh.vertices[0].normal, [0.0, 0.0, 1.0]);
        assert_eq!(mesh.sections.len(), 1);
    }

    #[test]
    fn bind_pose_skinning_is_identity() {
        let mesh = SkeletalMesh::demo();
        let mats = mesh.bone_world_matrices(None, 0.0);
        assert_eq!(mats.len(), 2);
        // Raiz na origem.
        assert_eq!(mats[0].translation_part(), [0.0, 0.0, 0.0]);
        // Espinha herdada: z = 50.
        assert_eq!(mats[1].translation_part(), [0.0, 0.0, 50.0]);
        let skinned = mesh.skin_vertices_cpu(&mats);
        // Vertice da raiz nao se move.
        assert_eq!(skinned[0].position, [-25.0, -25.0, 0.0]);
        // Vertice da espinha: bind pose move z 100 -> 150 (osso em z=50).
        assert_eq!(skinned[2].position, [25.0, 25.0, 150.0]);
    }

    #[test]
    fn anim_oscillates_spine() {
        let mesh = SkeletalMesh::demo();
        let anim = SkeletalMesh::demo_anim();
        let m0 = mesh.bone_world_matrices(Some(&anim), 0.0);
        let m1 = mesh.bone_world_matrices(Some(&anim), 1.0);
        // Em t=0 e t=1 a rotacao e oposta: matrizes diferentes.
        assert_ne!(m0[1].to_array(), m1[1].to_array());
        // Looping: t=2 volta ao estado de t=0.
        let m2 = mesh.bone_world_matrices(Some(&anim), 2.0);
        assert_eq!(m0[1].to_array(), m2[1].to_array());
    }

    #[test]
    fn bone_uniform_has_max_bones() {
        let mesh = SkeletalMesh::demo();
        let u = mesh.bone_matrices_uniform(None, 0.0);
        assert_eq!(u.len(), MAX_BONES * 16);
        // Osso 0 = identidade (bind pose na origem).
        assert_eq!(&u[0..16], &Mat4::identity().to_array());
    }

    #[test]
    fn skinned_interleaved_layout() {
        let mesh = SkeletalMesh::demo();
        let (data, idx) = mesh.interleaved_skinned();
        assert_eq!(data.len(), 4 * 16);
        assert_eq!(idx.len(), 6);
        // bones(4) comeca no float 8 do vertice 0.
        assert_eq!(&data[8..12], &[0.0, 0.0, 0.0, 0.0]);
        assert!((data[12] - 1.0).abs() < 1e-6); // peso 1.0
    }

    #[test]
    fn attach_to_bone_composes_offset() {
        let mesh = SkeletalMesh::demo();
        let mats = mesh.bone_world_matrices(None, 0.0);
        let attached = mesh
            .attach_to_bone(&mats, "Spine", [10.0, 0.0, 0.0], (0, 0, 0))
            .expect("osso Spine existe");
        // Osso em z=50 + offset x=10.
        assert_eq!(attached.translation_part(), [10.0, 0.0, 50.0]);
        assert!(mesh.attach_to_bone(&mats, "Nope", [0.0, 0.0, 0.0], (0, 0, 0)).is_none());
    }

    #[test]
    fn stub_ragdoll_never_assumes() {
        let mut ragdoll = StubRagdoll;
        let mut mats = vec![Mat4::identity()];
        assert!(!ragdoll.apply_ragdoll(&mut mats));
    }
}
