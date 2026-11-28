//! Ceu, corona e fog de zona (Fase 06) — logica pura.
//!
//! * **Skybox:** gradiente horizonte/zenite + disco solar, com amostragem
//!   planar opcional de um `Cubemap` (ver `MaterialMode::Cubemap`).
//! * **Corona:** sprite aditivo do sol/luz (halo), desenhado como billboard.
//! * **Fog de zona:** exponencial ao quadrado por distancia + altura,
//!   com a cor/densidade da zona atual (`Zone` do BSP).

use super::math::{vec3_dot, vec3_length, vec3_normalize, Vec3};

/// Parametros do ceu e do fog.
#[derive(Debug, Clone, PartialEq)]
pub struct SkyParams {
    pub horizon_color: [f32; 3],
    pub zenith_color: [f32; 3],
    pub sun_direction: Vec3,
    pub sun_color: [f32; 3],
    /// Referencia do cubemap (`-1` = gradiente puro).
    pub cubemap_ref: i32,
    pub fog_color: [f32; 3],
    /// Densidade do fog exponencial.
    pub fog_density: f32,
    /// Altura de referencia do fog (abaixo dela o fog aumenta).
    pub fog_height: f32,
}

impl Default for SkyParams {
    fn default() -> Self {
        Self {
            horizon_color: [0.75, 0.82, 0.92],
            zenith_color: [0.25, 0.45, 0.75],
            sun_direction: vec3_normalize([0.5, 0.3, 0.8]),
            sun_color: [1.0, 0.95, 0.8],
            cubemap_ref: -1,
            fog_color: [0.75, 0.82, 0.92],
            fog_density: 0.0008,
            fog_height: 0.0,
        }
    }
}

impl SkyParams {
    /// Ceu noturno (cenas do Postal 2).
    pub fn night() -> Self {
        Self {
            horizon_color: [0.08, 0.10, 0.16],
            zenith_color: [0.01, 0.02, 0.05],
            sun_direction: vec3_normalize([0.2, 0.1, 0.9]),
            sun_color: [0.8, 0.85, 1.0],
            cubemap_ref: -1,
            fog_color: [0.08, 0.10, 0.16],
            fog_density: 0.001,
            fog_height: 0.0,
        }
    }
}

/// Corona (halo de luz/sol).
#[derive(Debug, Clone, PartialEq)]
pub struct Corona {
    pub position: Vec3,
    pub size: f32,
    pub color: [f32; 4],
    pub texture_ref: i32,
}

impl Corona {
    pub fn sun(position: Vec3) -> Self {
        Self {
            position,
            size: 200.0,
            color: [1.0, 0.95, 0.75, 0.8],
            texture_ref: -1,
        }
    }
}

/// Fator de fog exponencial ao quadrado: `1 - exp(-(d*density)^2)`.
pub fn fog_factor(distance: f32, density: f32) -> f32 {
    let d = if distance.is_finite() && distance > 0.0 {
        distance
    } else {
        0.0
    };
    let dens = if density.is_finite() && density > 0.0 {
        density
    } else {
        0.0
    };
    let x = d * dens;
    1.0 - (-x * x).exp()
}

/// Aplica o fog a uma cor (referencia em CPU; o shader faz o mesmo).
pub fn apply_fog(color: [f32; 3], fog_color: [f32; 3], factor: f32) -> [f32; 3] {
    let f = factor.clamp(0.0, 1.0);
    [
        color[0] + (fog_color[0] - color[0]) * f,
        color[1] + (fog_color[1] - color[1]) * f,
        color[2] + (fog_color[2] - color[2]) * f,
    ]
}

/// Cor do ceu numa direcao (gradiente + disco solar, referencia em CPU).
pub fn sky_color(params: &SkyParams, direction: Vec3) -> [f32; 3] {
    let dir = vec3_normalize(direction);
    // Altura no espaco UE2 (Z para cima).
    let h = dir[2].clamp(-1.0, 1.0);
    let t = (h * 0.5 + 0.5).clamp(0.0, 1.0);
    let mut color = [
        params.horizon_color[0] + (params.zenith_color[0] - params.horizon_color[0]) * t,
        params.horizon_color[1] + (params.zenith_color[1] - params.horizon_color[1]) * t,
        params.horizon_color[2] + (params.zenith_color[2] - params.horizon_color[2]) * t,
    ];
    // Disco solar.
    let sun_dot = vec3_dot(dir, vec3_normalize(params.sun_direction)).max(0.0);
    let disc = sun_dot.powf(350.0);
    let glow = sun_dot.powf(8.0) * 0.35;
    for i in 0..3 {
        color[i] += params.sun_color[i] * (disc + glow);
    }
    color
}

/// Intensidade da corona vista da camera (atenuação por distancia).
pub fn corona_intensity(corona: &Corona, camera_pos: Vec3) -> f32 {
    let dist = vec3_length(super::math::vec3_sub(corona.position, camera_pos));
    if dist < 1e-6 {
        return corona.color[3];
    }
    let atten = (corona.size / (dist + corona.size)).clamp(0.0, 1.0);
    corona.color[3] * atten
}

/// Tamanho (em floats) dos uniforms do ceu no WGSL.
///
/// Layout alinhado a 16 bytes (vec3 do WGSL ocupa 4 floats):
/// horizonte(3)+pad, zenite(3)+pad, direcao do sol(3)+pad,
/// cor do sol(3)+pad, fog(3)+densidade, altura/`cubemap_ref`/reservado.
pub const SKY_UNIFORM_FLOATS: usize = 24;

/// Gera os uniforms do ceu para upload.
pub fn sky_uniforms(params: &SkyParams) -> [f32; SKY_UNIFORM_FLOATS] {
    let mut out = [0.0f32; SKY_UNIFORM_FLOATS];
    out[0..3].copy_from_slice(&params.horizon_color);
    out[4..7].copy_from_slice(&params.zenith_color);
    out[8..11].copy_from_slice(&params.sun_direction);
    out[12..15].copy_from_slice(&params.sun_color);
    out[16..19].copy_from_slice(&params.fog_color);
    out[19] = params.fog_density;
    out[20] = params.fog_height;
    out[21] = params.cubemap_ref as f32;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_factor_grows_with_distance() {
        assert!(fog_factor(0.0, 0.01) < 1e-6);
        let near = fog_factor(100.0, 0.01);
        let far = fog_factor(1000.0, 0.01);
        assert!(near < far && far > 0.99);
        // Densidade zero: sem fog.
        assert!(fog_factor(10000.0, 0.0) < 1e-6);
    }

    #[test]
    fn apply_fog_blends_toward_fog_color() {
        let color = [1.0, 0.0, 0.0];
        let fog = [0.0, 0.0, 1.0];
        assert_eq!(apply_fog(color, fog, 0.0), color);
        assert_eq!(apply_fog(color, fog, 1.0), fog);
        assert_eq!(apply_fog(color, fog, 0.5), [0.5, 0.0, 0.5]);
    }

    #[test]
    fn sky_gradient_zenith_vs_horizon() {
        let sky = SkyParams::default();
        let zenith = sky_color(&sky, [0.0, 0.0, 1.0]);
        let horizon = sky_color(&sky, [1.0, 0.0, 0.0]);
        // Zenite mais azul/escuro que o horizonte.
        assert!(zenith[2] > horizon[2] || zenith[0] < horizon[0]);
        // Direcao do sol: mais brilhante.
        let sun = sky_color(&sky, sky.sun_direction);
        let away = sky_color(&sky, [-sky.sun_direction[0], -sky.sun_direction[1], sky.sun_direction[2]]);
        assert!(sun[0] >= away[0]);
    }

    #[test]
    fn corona_attenuates_with_distance() {
        let corona = Corona::sun([1000.0, 0.0, 0.0]);
        let near = corona_intensity(&corona, [900.0, 0.0, 0.0]);
        let far = corona_intensity(&corona, [0.0, 0.0, 0.0]);
        assert!(near > far && far > 0.0);
    }

    #[test]
    fn sky_uniforms_layout() {
        let sky = SkyParams::default();
        let u = sky_uniforms(&sky);
        assert_eq!(u.len(), SKY_UNIFORM_FLOATS);
        assert_eq!(&u[0..3], &sky.horizon_color);
        assert_eq!(&u[4..7], &sky.zenith_color);
        assert_eq!(&u[8..11], &sky.sun_direction);
        assert_eq!(&u[12..15], &sky.sun_color);
        assert_eq!(&u[16..19], &sky.fog_color);
        assert!((u[19] - sky.fog_density).abs() < 1e-9);
        assert!((u[20] - sky.fog_height).abs() < 1e-9);
        assert!((u[21] - sky.cubemap_ref as f32).abs() < 1e-9);
    }
}
