//! Matematica do renderer WebGPU (Fase 06) — logica pura, testavel no host.
//!
//! Convencoes (consistentes com `vm::value::rotator_axes`, fonte da verdade
//! do projeto para o espaco UE2):
//!
//! * Espaco do mundo UE2: **X para frente, Y para a esquerda, Z para cima**,
//!   sistema destro (`X x Y = Z`), unidade = 1 cm (unidades UE2).
//! * Rotadores UE2: `65536 = 2*PI` (`vm::value::uru_to_rad`).
//! * `Mat4` em **column-major** (mesmo layout de `mat4x4<f32>` no WGSL):
//!   `m[col*4 + row]`. Vetores sao tratados como coluna (`M * v`).
//! * Clip space WebGPU: NDC `x/y` em `[-1, 1]`, `z` em `[0, 1]` (a projecao
//!   [`Mat4::perspective`] ja produz esse intervalo).

use std::f32::consts::PI;

use crate::vm::value::rotator_axes;

/// Vetor 3D (`[x, y, z]`).
pub type Vec3 = [f32; 3];

pub fn vec3(x: f32, y: f32, z: f32) -> Vec3 {
    [x, y, z]
}

pub fn vec3_add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn vec3_sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn vec3_scale(a: Vec3, s: f32) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn vec3_dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn vec3_cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn vec3_length(a: Vec3) -> f32 {
    vec3_dot(a, a).sqrt()
}

pub fn vec3_length_sq(a: Vec3) -> f32 {
    vec3_dot(a, a)
}

pub fn vec3_normalize(a: Vec3) -> Vec3 {
    let len = vec3_length(a);
    if len > 1e-12 {
        vec3_scale(a, 1.0 / len)
    } else {
        [0.0, 0.0, 0.0]
    }
}

pub fn vec3_lerp(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub fn vec3_distance(a: Vec3, b: Vec3) -> f32 {
    vec3_length(vec3_sub(a, b))
}

/// Matriz 4x4 em column-major (`m[col*4 + row]`), compativel com WGSL.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4 {
    pub m: [f32; 16],
}

impl Mat4 {
    pub fn identity() -> Self {
        Self {
            m: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
        }
    }

    pub fn from_array(m: [f32; 16]) -> Self {
        Self { m }
    }

    pub fn to_array(self) -> [f32; 16] {
        self.m
    }

    /// Translacao pura.
    pub fn translation(pos: Vec3) -> Self {
        let mut m = Self::identity().m;
        m[12] = pos[0];
        m[13] = pos[1];
        m[14] = pos[2];
        Self { m }
    }

    /// Escala nao-uniforme pura.
    pub fn scale(s: Vec3) -> Self {
        let mut m = Self::identity().m;
        m[0] = s[0];
        m[5] = s[1];
        m[10] = s[2];
        Self { m }
    }

    /// Compoe `T * R * S` a partir de posicao, rotador UE2 e escala.
    ///
    /// As colunas da rotacao sao os eixos `(X, Y, Z)` de
    /// [`rotator_axes`] (frente, esquerda, cima no espaco UE2).
    pub fn from_trs(pos: Vec3, rot: (i32, i32, i32), scale: Vec3) -> Self {
        let (x, y, z) = rotator_axes(rot.0, rot.1, rot.2);
        let mut m = [0.0f32; 16];
        m[0] = x.0 * scale[0];
        m[1] = x.1 * scale[0];
        m[2] = x.2 * scale[0];
        m[4] = y.0 * scale[1];
        m[5] = y.1 * scale[1];
        m[6] = y.2 * scale[1];
        m[8] = z.0 * scale[2];
        m[9] = z.1 * scale[2];
        m[10] = z.2 * scale[2];
        m[12] = pos[0];
        m[13] = pos[1];
        m[14] = pos[2];
        m[15] = 1.0;
        Self { m }
    }

    /// Projecao em perspectiva WebGPU (NDC `z` em `[0, 1]`, right-handed).
    ///
    /// O espaco de vista (de [`Mat4::look_at`]) olha para `-Z`, entao pontos
    /// na frente tem `z` negativo e sao mapeados para `[0, 1]`.
    ///
    /// `fov_y_rad` = campo de visao vertical em radianos.
    pub fn perspective(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self {
        let aspect = if aspect.is_finite() && aspect > 1e-6 {
            aspect
        } else {
            1.0
        };
        let near = if near.is_finite() && near > 1e-6 { near } else { 1.0 };
        let far = if far.is_finite() && far > near { far } else { near + 1.0 };
        let f = 1.0 / (fov_y_rad * 0.5).tan();
        let mut m = [0.0f32; 16];
        m[0] = f / aspect;
        m[5] = f;
        // Right-handed com profundidade em [0, 1] (convencao WebGPU):
        // z=-near -> 0, z=-far -> 1.
        m[10] = far / (near - far);
        m[11] = -1.0;
        m[14] = far * near / (near - far);
        Self { m }
    }

    /// Vista "olhe para": `eye` -> `target` com `up` aproximado.
    ///
    /// Produz o espaco de vista destro (X = direita, Y = cima,
    /// olhando para `-Z`), como o WebGPU espera.
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let forward = vec3_normalize(vec3_sub(target, eye));
        let right = vec3_normalize(vec3_cross(forward, up));
        let true_up = vec3_cross(right, forward);
        // Linhas da vista: [right, true_up, -forward].
        let mut m = [0.0f32; 16];
        m[0] = right[0];
        m[4] = right[1];
        m[8] = right[2];
        m[1] = true_up[0];
        m[5] = true_up[1];
        m[9] = true_up[2];
        m[2] = -forward[0];
        m[6] = -forward[1];
        m[10] = -forward[2];
        m[12] = -vec3_dot(right, eye);
        m[13] = -vec3_dot(true_up, eye);
        m[14] = vec3_dot(forward, eye);
        m[15] = 1.0;
        Self { m }
    }

    /// Produto `self * other` (aplica `other` primeiro, depois `self`).
    pub fn mul(self, other: Self) -> Self {
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0;
                for k in 0..4 {
                    sum += self.m[k * 4 + row] * other.m[col * 4 + k];
                }
                out[col * 4 + row] = sum;
            }
        }
        Self { m: out }
    }

    /// Multiplica a matriz por um vetor coluna `[x, y, z, w]`.
    pub fn mul_vec4(self, v: [f32; 4]) -> [f32; 4] {
        let mut out = [0.0f32; 4];
        for row in 0..4 {
            out[row] = self.m[row] * v[0]
                + self.m[4 + row] * v[1]
                + self.m[8 + row] * v[2]
                + self.m[12 + row] * v[3];
        }
        out
    }

    /// Transforma um ponto (w = 1) e faz a divisao perspectiva.
    pub fn transform_point(self, p: Vec3) -> Vec3 {
        let v = self.mul_vec4([p[0], p[1], p[2], 1.0]);
        if v[3].abs() > 1e-12 {
            [v[0] / v[3], v[1] / v[3], v[2] / v[3]]
        } else {
            [v[0], v[1], v[2]]
        }
    }

    /// Transforma uma direcao (w = 0, sem translacao).
    pub fn transform_direction(self, d: Vec3) -> Vec3 {
        let v = self.mul_vec4([d[0], d[1], d[2], 0.0]);
        [v[0], v[1], v[2]]
    }

    pub fn transpose(self) -> Self {
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                out[col * 4 + row] = self.m[row * 4 + col];
            }
        }
        Self { m: out }
    }

    /// Matriz de normais: inversa transposta do 3x3 superior.
    ///
    /// Usada para transformar normais sob escala nao-uniforme. Se o 3x3
    /// for singular, devolve a identidade (normais passam sem alteracao).
    pub fn normal_matrix(self) -> Self {
        // 3x3 superior em row-major para a inversa.
        let a = [
            [self.m[0], self.m[4], self.m[8]],
            [self.m[1], self.m[5], self.m[9]],
            [self.m[2], self.m[6], self.m[10]],
        ];
        let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
            - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
            + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
        if det.abs() < 1e-12 {
            return Self::identity();
        }
        let inv_det = 1.0 / det;
        // Cofatores transpostos (= adjunta).
        let inv = [
            [
                (a[1][1] * a[2][2] - a[1][2] * a[2][1]) * inv_det,
                (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * inv_det,
                (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * inv_det,
            ],
            [
                (a[1][2] * a[2][0] - a[1][0] * a[2][2]) * inv_det,
                (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * inv_det,
                (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * inv_det,
            ],
            [
                (a[1][0] * a[2][1] - a[1][1] * a[2][0]) * inv_det,
                (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * inv_det,
                (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * inv_det,
            ],
        ];
        // Inversa transposta = matriz de cofatores (row-major acima).
        let mut m = Self::identity().m;
        // inv[row][col] -> column-major m[col*4+row].
        for row in 0..3 {
            for col in 0..3 {
                m[col * 4 + row] = inv[row][col];
            }
        }
        Self { m }
    }

    /// Extracao da posicao (coluna de translacao).
    pub fn translation_part(self) -> Vec3 {
        [self.m[12], self.m[13], self.m[14]]
    }
}

/// Converte graus para radianos.

/// Intersecao raio-AABB (slab method): retorna a distancia `t` ao longo do
/// raio (`origin + t * dir`) ou `None` se nao bater. `dir` precisa estar
/// normalizado. Usado pelo tiro da Phase 07 para achar o ponto de impacto.
pub fn ray_aabb(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<f32> {
    let mut t_min = f32::NEG_INFINITY;
    let mut t_max = f32::INFINITY;
    for i in 0..3 {
        let d = dir[i];
        if d.abs() < 1e-9 {
            // Raio paralelo ao slab: precisa estar dentro.
            if origin[i] < min[i] || origin[i] > max[i] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t0 = (min[i] - origin[i]) * inv;
            let mut t1 = (max[i] - origin[i]) * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            t_min = t_min.max(t0);
            t_max = t_max.min(t1);
            if t_min > t_max {
                return None;
            }
        }
    }
    if t_max < 0.0 {
        return None; // AABB atras do raio
    }
    Some(if t_min >= 0.0 { t_min } else { 0.0 })
}

pub fn deg_to_rad(deg: f32) -> f32 {
    deg * (PI / 180.0)
}

/// Converte radianos para graus.
pub fn rad_to_deg(rad: f32) -> f32 {
    rad * (180.0 / PI)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    fn vec_approx(a: Vec3, b: Vec3) -> bool {
        approx(a[0], b[0]) && approx(a[1], b[1]) && approx(a[2], b[2])
    }

    #[test]
    fn vec3_ops() {
        assert!(vec_approx(vec3_add([1.0, 2.0, 3.0], [4.0, 5.0, 6.0]), [5.0, 7.0, 9.0]));
        assert!(vec_approx(vec3_sub([4.0, 5.0, 6.0], [1.0, 2.0, 3.0]), [3.0, 3.0, 3.0]));
        assert!(approx(vec3_dot([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), 0.0));
        assert!(vec_approx(vec3_cross([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]));
        assert!(approx(vec3_length([3.0, 4.0, 0.0]), 5.0));
        assert!(vec_approx(vec3_normalize([0.0, 3.0, 0.0]), [0.0, 1.0, 0.0]));
        assert!(vec_approx(vec3_normalize([0.0, 0.0, 0.0]), [0.0, 0.0, 0.0]));
        assert!(vec_approx(vec3_lerp([0.0, 0.0, 0.0], [10.0, 20.0, 30.0], 0.5), [5.0, 10.0, 15.0]));
    }

    #[test]
    fn identity_and_translation() {
        let id = Mat4::identity();
        assert!(vec_approx(id.transform_point([1.0, 2.0, 3.0]), [1.0, 2.0, 3.0]));
        let t = Mat4::translation([10.0, 20.0, 30.0]);
        assert!(vec_approx(t.transform_point([1.0, 2.0, 3.0]), [11.0, 22.0, 33.0]));
        assert!(vec_approx(t.translation_part(), [10.0, 20.0, 30.0]));
        // Direcao nao e afetada por translacao.
        assert!(vec_approx(t.transform_direction([1.0, 0.0, 0.0]), [1.0, 0.0, 0.0]));
    }

    #[test]
    fn trs_with_zero_rotation_is_translate_scale() {
        let m = Mat4::from_trs([100.0, 200.0, 300.0], (0, 0, 0), [2.0, 3.0, 4.0]);
        assert!(vec_approx(m.transform_point([1.0, 1.0, 1.0]), [102.0, 203.0, 304.0]));
        assert!(vec_approx(m.transform_direction([1.0, 0.0, 0.0]), [2.0, 0.0, 0.0]));
    }

    #[test]
    fn trs_yaw_90_rotates_forward_to_left() {
        // Yaw de 90 graus (16384 URU): frente +X -> +Y (esquerda UE2).
        let m = Mat4::from_trs([0.0, 0.0, 0.0], (0, 16384, 0), [1.0, 1.0, 1.0]);
        assert!(vec_approx(m.transform_direction([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]));
        assert!(vec_approx(m.transform_direction([0.0, 1.0, 0.0]), [-1.0, 0.0, 0.0]));
    }

    #[test]
    fn perspective_maps_near_far_to_zero_one() {
        let p = Mat4::perspective(deg_to_rad(90.0), 1.0, 1.0, 100.0);
        // Pontos no eixo -Z da vista: near -> z=0, far -> z=1.
        let near = p.transform_point([0.0, 0.0, -1.0]);
        let far = p.transform_point([0.0, 0.0, -100.0]);
        assert!(approx(near[2], 0.0), "near z={}", near[2]);
        assert!(approx(far[2], 1.0), "far z={}", far[2]);
        // Centro continua no centro.
        assert!(approx(near[0], 0.0) && approx(near[1], 0.0));
    }

    #[test]
    fn look_at_looks_down_negative_z() {
        // Olho na origem olhando para +X (frente UE2), cima +Z.
        let v = Mat4::look_at([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        // Ponto a frente deve ter z negativo na vista.
        let ahead = v.transform_point([10.0, 0.0, 0.0]);
        assert!(ahead[2] < -9.9, "ahead={ahead:?}");
        // Ponto a esquerda (+Y) deve ter x positivo? Na vista, direita = F x U.
        // F=+X, U=+Z => direita = -Y, entao +Y (esquerda) => x negativo.
        let left = v.transform_point([0.0, 10.0, 0.0]);
        assert!(left[0] < -9.9, "left={left:?}");
        // Ponto acima (+Z) => y positivo.
        let up = v.transform_point([0.0, 0.0, 10.0]);
        assert!(up[1] > 9.9, "up={up:?}");
    }

    #[test]
    fn mul_applies_right_operand_first() {
        let t = Mat4::translation([10.0, 0.0, 0.0]);
        let s = Mat4::scale([2.0, 2.0, 2.0]);
        // (T * S) * p = T * (S * p): escala primeiro.
        let m = t.mul(s);
        assert!(vec_approx(m.transform_point([1.0, 1.0, 1.0]), [12.0, 2.0, 2.0]));
    }

    #[test]
    fn transpose_is_involution() {
        let m = Mat4::from_trs([1.0, 2.0, 3.0], (1000, 2000, 3000), [2.0, 1.0, 3.0]);
        let tt = m.transpose().transpose();
        for (a, b) in m.m.iter().zip(tt.m.iter()) {
            assert!(approx(*a, *b));
        }
    }

    #[test]
    fn normal_matrix_handles_uniform_scale() {
        // Escala uniforme: normal_matrix deve ser rotacao/escala inversa.
        let m = Mat4::from_trs([0.0, 0.0, 0.0], (0, 0, 0), [2.0, 2.0, 2.0]);
        let n = m.normal_matrix();
        // Normal (1,0,0) transformada: (0.5, 0, 0).
        assert!(vec_approx(n.transform_direction([1.0, 0.0, 0.0]), [0.5, 0.0, 0.0]));
    }

    #[test]
    fn normal_matrix_handles_nonuniform_scale() {
        let m = Mat4::from_trs([0.0, 0.0, 0.0], (0, 0, 0), [2.0, 4.0, 1.0]);
        let n = m.normal_matrix();
        assert!(vec_approx(n.transform_direction([1.0, 0.0, 0.0]), [0.5, 0.0, 0.0]));
        assert!(vec_approx(n.transform_direction([0.0, 1.0, 0.0]), [0.0, 0.25, 0.0]));
        assert!(vec_approx(n.transform_direction([0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]));
    }

    #[test]
    fn normal_matrix_singular_falls_back_to_identity() {
        let m = Mat4::from_trs([0.0, 0.0, 0.0], (0, 0, 0), [0.0, 1.0, 1.0]);
        let n = m.normal_matrix();
        assert_eq!(n, Mat4::identity());
    }

    #[test]
    fn deg_rad_roundtrip() {
        assert!(approx(deg_to_rad(180.0), PI));
        assert!(approx(rad_to_deg(PI), 180.0));
    }

    #[test]
    fn ray_aabb_hits_and_misses() {
        let min = [0.0, 0.0, 0.0];
        let max = [100.0, 100.0, 100.0];
        // Raio de longe para o centro da caixa.
        let t = ray_aabb([-500.0, 50.0, 50.0], [1.0, 0.0, 0.0], min, max);
        assert_eq!(t, Some(500.0));
        // Fora do slab Y -> nao bate.
        assert_eq!(ray_aabb([-500.0, 500.0, 50.0], [1.0, 0.0, 0.0], min, max), None);
        // Caixa atras do raio.
        assert_eq!(ray_aabb([500.0, 50.0, 50.0], [1.0, 0.0, 0.0], min, max), None);
        // Origem dentro da caixa -> t = 0.
        assert_eq!(ray_aabb([50.0, 50.0, 50.0], [1.0, 0.0, 0.0], min, max), Some(0.0));
        // Raio paralelo fora do slab Z.
        assert_eq!(ray_aabb([-500.0, 50.0, 500.0], [1.0, 0.0, 0.0], min, max), None);
        // Direcao negativa.
        let t2 = ray_aabb([600.0, 50.0, 50.0], [-1.0, 0.0, 0.0], min, max);
        assert_eq!(t2, Some(500.0));
    }
}
