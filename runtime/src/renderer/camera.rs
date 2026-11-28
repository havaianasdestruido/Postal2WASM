//! Camera UE2 + frustum de visibilidade (Fase 06) — logica pura.
//!
//! A camera usa posicao + rotador UE2 (`65536 = 2*PI`, ver
//! `vm::value::rotator_axes`) e gera as matrizes de vista/projecao em
//! column-major para o WGSL. O frustum e extraido dos planos da matriz
//! combinada (view * proj) e usado para culling de esferas/AABBs no
//! [`crate::renderer::scene`].

use super::math::{deg_to_rad, vec3, vec3_cross, Mat4, Vec3};
use crate::vm::value::rotator_axes;

/// Camera em espaco UE2 (X frente, Y esquerda, Z cima).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub position: Vec3,
    /// Rotador UE2 `(pitch, yaw, roll)` em URU (65536 = 2*PI).
    pub rotation: (i32, i32, i32),
    /// Campo de visao vertical em graus.
    pub fov_deg: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            rotation: (0, 0, 0),
            fov_deg: 90.0,
            near: 1.0,
            far: 100000.0,
        }
    }
}

impl Camera {
    pub fn new(position: Vec3, rotation: (i32, i32, i32)) -> Self {
        Self {
            position,
            rotation,
            ..Self::default()
        }
    }

    /// Eixo de frente (X local) no espaco do mundo.
    pub fn forward(&self) -> Vec3 {
        let (x, _, _) = rotator_axes(self.rotation.0, self.rotation.1, self.rotation.2);
        [x.0, x.1, x.2]
    }

    /// Eixo de cima (Z local) no espaco do mundo.
    pub fn up(&self) -> Vec3 {
        let (_, _, z) = rotator_axes(self.rotation.0, self.rotation.1, self.rotation.2);
        [z.0, z.1, z.2]
    }

    /// Eixo da direita no espaco do mundo (`frente x cima`).
    pub fn right(&self) -> Vec3 {
        vec3_cross(self.forward(), self.up())
    }

    /// Matriz de vista (mundo -> vista, olhando para `-Z`).
    pub fn view_matrix(&self) -> Mat4 {
        let target = super::math::vec3_add(self.position, self.forward());
        Mat4::look_at(self.position, target, self.up())
    }

    /// Matriz de projecao WebGPU (NDC `z` em `[0, 1]`).
    pub fn projection_matrix(&self, aspect: f32) -> Mat4 {
        Mat4::perspective(deg_to_rad(self.fov_deg), aspect, self.near, self.far)
    }

    /// Matriz combinada `proj * view`.
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection_matrix(aspect).mul(self.view_matrix())
    }

    /// Frustum extraido da matriz combinada para o `aspect` dado.
    pub fn frustum(&self, aspect: f32) -> Frustum {
        Frustum::from_view_projection(&self.view_projection(aspect))
    }
}

/// Plano do frustum `(a, b, c, d)`: dentro se `a*x + b*y + c*z + d >= 0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
}

impl Plane {
    pub fn distance(&self, p: Vec3) -> f32 {
        self.a * p[0] + self.b * p[1] + self.c * p[2] + self.d
    }

    fn normalized(mut self) -> Self {
        let len = (self.a * self.a + self.b * self.b + self.c * self.c).sqrt();
        if len > 1e-12 {
            self.a /= len;
            self.b /= len;
            self.c /= len;
            self.d /= len;
        }
        self
    }
}

/// Frustum de visibilidade com 6 planos (esquerda, direita, baixo, cima,
/// perto, longe).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frustum {
    pub planes: [Plane; 6],
}

impl Frustum {
    /// Extrai os planos da matriz combinada `vp = proj * view`.
    ///
    /// Usa o metodo classico de extracao por linhas (Gribb/Hartmann):
    /// cada plano e combinacao das linhas da matriz.
    pub fn from_view_projection(vp: &Mat4) -> Self {
        // Linhas da matriz (column-major: linha r = m[r], m[4+r], m[8+r], m[12+r]).
        let row = |r: usize| -> [f32; 4] {
            [vp.m[r], vp.m[4 + r], vp.m[8 + r], vp.m[12 + r]]
        };
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);
        let add = |a: [f32; 4], b: [f32; 4]| -> Plane {
            Plane {
                a: a[0] + b[0],
                b: a[1] + b[1],
                c: a[2] + b[2],
                d: a[3] + b[3],
            }
            .normalized()
        };
        let sub = |a: [f32; 4], b: [f32; 4]| -> Plane {
            Plane {
                a: a[0] - b[0],
                b: a[1] - b[1],
                c: a[2] - b[2],
                d: a[3] - b[3],
            }
            .normalized()
        };
        Self {
            planes: [
                add(r3, r0), // esquerda
                sub(r3, r0), // direita
                add(r3, r1), // baixo
                sub(r3, r1), // cima
                // Perto no WebGPU: z_clip >= 0 (NDC z em [0, 1]).
                Plane {
                    a: r2[0],
                    b: r2[1],
                    c: r2[2],
                    d: r2[3],
                }
                .normalized(),
                sub(r3, r2), // longe (w - z >= 0)
            ],
        }
    }

    /// `true` se a esfera esta (parcialmente) dentro do frustum.
    pub fn test_sphere(&self, center: Vec3, radius: f32) -> bool {
        let r = if radius.is_finite() && radius > 0.0 {
            radius
        } else {
            0.0
        };
        self.planes.iter().all(|p| p.distance(center) >= -r)
    }

    /// `true` se a AABB esta (parcialmente) dentro do frustum.
    ///
    /// Teste conservador: usa o vertice mais "dentro" de cada plano.
    pub fn test_aabb(&self, min: Vec3, max: Vec3) -> bool {
        for p in &self.planes {
            let x = if p.a >= 0.0 { max[0] } else { min[0] };
            let y = if p.b >= 0.0 { max[1] } else { min[1] };
            let z = if p.c >= 0.0 { max[2] } else { min[2] };
            if p.distance(vec3(x, y, z)) < 0.0 {
                return false;
            }
        }
        true
    }
}

/// Tamanho (em floats) do bloco de uniforms da camera no WGSL.
///
/// Layout (column-major, 16 floats por mat4):
/// * `0..16`  = view * proj
/// * `16..32` = view (para o ceu e billboards)
/// * `32..35` = posicao da camera
/// * `35`     = tempo (segundos)
/// * `36..39` = frente / `39` = tempo2 (reservado)
/// * `40..43` = direita / `43` = resolucao.x
/// * `44..47` = cima / `47` = resolucao.y
/// * `48..51` = cor do fog / `51` = densidade do fog
/// * `52..55` = (reservado) / `55` = altura do fog
pub const CAMERA_UNIFORM_FLOATS: usize = 64;

/// Gera os uniforms da camera para upload via `queue.write_buffer`.
pub fn camera_uniforms(
    camera: &Camera,
    aspect: f32,
    time_s: f32,
    resolution: [f32; 2],
    fog_color: [f32; 3],
    fog_density: f32,
    fog_height: f32,
) -> [f32; CAMERA_UNIFORM_FLOATS] {
    let mut out = [0.0f32; CAMERA_UNIFORM_FLOATS];
    out[0..16].copy_from_slice(&camera.view_projection(aspect).to_array());
    out[16..32].copy_from_slice(&camera.view_matrix().to_array());
    out[32..35].copy_from_slice(&camera.position);
    out[35] = time_s;
    out[36..39].copy_from_slice(&camera.forward());
    out[40..43].copy_from_slice(&camera.right());
    out[43] = resolution[0];
    out[44..47].copy_from_slice(&camera.up());
    out[47] = resolution[1];
    out[48..51].copy_from_slice(&fog_color);
    out[51] = fog_density;
    out[55] = fog_height;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::value::rad_to_uru;

    #[test]
    fn default_camera_looks_along_positive_x() {
        let cam = Camera::default();
        assert_eq!(cam.forward(), [1.0, 0.0, 0.0]);
        assert_eq!(cam.up(), [0.0, 0.0, 1.0]);
        // Direita = frente x cima = -Y (Y e esquerda no UE2).
        assert_eq!(cam.right(), [0.0, -1.0, 0.0]);
    }

    #[test]
    fn yaw_turns_camera_left() {
        // Yaw de +90 graus: frente +X -> +Y (esquerda).
        let cam = Camera::new([0.0, 0.0, 0.0], (0, 16384, 0));
        let f = cam.forward();
        assert!((f[0]).abs() < 1e-5 && (f[1] - 1.0).abs() < 1e-5, "f={f:?}");
    }

    #[test]
    fn pitch_up_looks_up() {
        // Pitch de +90 graus: frente sobe para +Z.
        let cam = Camera::new([0.0, 0.0, 0.0], (16384, 0, 0));
        let f = cam.forward();
        assert!((f[2] - 1.0).abs() < 1e-5, "f={f:?}");
    }

    #[test]
    fn frustum_contains_point_in_front() {
        let cam = Camera::new([0.0, 0.0, 0.0], (0, 0, 0));
        let frustum = cam.frustum(1.0);
        assert!(frustum.test_sphere([10.0, 0.0, 0.0], 1.0));
        // Exatamente no plano near (near = 1): a esfera ainda toca o frustum.
        assert!(frustum.test_sphere([1.0, 0.0, 0.0], 0.5));
        // Esfera envolvendo a camera fica atras do plano near: fora.
        assert!(!frustum.test_sphere([0.0, 0.0, 0.0], 0.5));
        // Atras da camera: fora.
        assert!(!frustum.test_sphere([-10.0, 0.0, 0.0], 1.0));
        // Muito a esquerda: fora (FOV 90 => meia-largura a 10 un = 10).
        assert!(!frustum.test_sphere([10.0, 30.0, 0.0], 1.0));
        // Muito acima: fora.
        assert!(!frustum.test_sphere([10.0, 0.0, 30.0], 1.0));
    }

    #[test]
    fn frustum_respects_near_and_far() {
        let mut cam = Camera::new([0.0, 0.0, 0.0], (0, 0, 0));
        cam.near = 5.0;
        cam.far = 50.0;
        let frustum = cam.frustum(1.0);
        assert!(!frustum.test_sphere([2.0, 0.0, 0.0], 0.5));
        assert!(frustum.test_sphere([10.0, 0.0, 0.0], 0.5));
        assert!(!frustum.test_sphere([100.0, 0.0, 0.0], 0.5));
    }

    #[test]
    fn frustum_aabb_test() {
        let cam = Camera::new([0.0, 0.0, 0.0], (0, 0, 0));
        let frustum = cam.frustum(16.0 / 9.0);
        assert!(frustum.test_aabb([5.0, -5.0, -5.0], [15.0, 5.0, 5.0]));
        assert!(!frustum.test_aabb([-20.0, -5.0, -5.0], [-10.0, 5.0, 5.0]));
    }

    #[test]
    fn camera_uniforms_layout() {
        let cam = Camera::default();
        let u = camera_uniforms(&cam, 1.0, 12.5, [1920.0, 1080.0], [0.1, 0.2, 0.3], 0.01, 100.0);
        assert_eq!(u.len(), CAMERA_UNIFORM_FLOATS);
        assert_eq!(&u[32..35], &[0.0, 0.0, 0.0]);
        assert!((u[35] - 12.5).abs() < 1e-6);
        assert_eq!(&u[36..39], &[1.0, 0.0, 0.0]);
        assert!((u[43] - 1920.0).abs() < 1e-3);
        assert!((u[47] - 1080.0).abs() < 1e-3);
        assert_eq!(&u[48..51], &[0.1, 0.2, 0.3]);
        assert!((u[51] - 0.01).abs() < 1e-6);
        assert!((u[55] - 100.0).abs() < 1e-3);
        // VP nao e identidade.
        assert!(u[0..16].iter().any(|v| *v != 0.0));
    }

    #[test]
    fn rad_to_uru_roundtrip_for_camera() {
        // 90 graus em URU = 16384 (usado nos testes acima).
        assert_eq!(rad_to_uru(std::f32::consts::FRAC_PI_2), 16384);
    }
}
