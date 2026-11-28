//! Lightmaps e luzes dinamicas (Fase 06) — logica pura.
//!
//! * **Lightmaps estaticos (BSP):** cada superficie BSP tem coordenadas de
//!   lightmap; os retangulos sao empacotados num atlas
//!   ([`pack_lightmaps`], shelf packing) e amostrados no shader
//!   (`MaterialMode::Lightmapped`).
//! * **Luzes dinamicas:** ate 8 luzes por frame (ponto/spot/direcional),
//!   avaliadas no fragment shader a partir dos uniforms
//!   ([`lights_uniforms`]). [`evaluate_light`] e a referencia em CPU
//!   (usada nos testes e como fallback documentado).

use super::math::{vec3_dot, vec3_length, vec3_normalize, Vec3};

/// Tipo de luz dinamica UE2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightType {
    Point,
    Spot,
    Directional,
    Ambient,
}

impl LightType {
    pub fn from_ue_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "point" => Some(Self::Point),
            "spot" => Some(Self::Spot),
            "directional" => Some(Self::Directional),
            "ambient" => Some(Self::Ambient),
            _ => None,
        }
    }

    pub fn code(self) -> f32 {
        match self {
            Self::Point => 0.0,
            Self::Spot => 1.0,
            Self::Directional => 2.0,
            Self::Ambient => 3.0,
        }
    }
}

/// Luz dinamica (equivalente a um `Light` UE2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicLight {
    pub position: Vec3,
    /// Direcao (spot/direcional), normalizada no uso.
    pub direction: Vec3,
    pub color: [f32; 3],
    /// Raio de alcance (ponto/spot).
    pub radius: f32,
    pub brightness: f32,
    pub light_type: LightType,
    /// Cosseno do angulo interno do cone (spot).
    pub cone_cos: f32,
}

impl DynamicLight {
    pub fn point(position: Vec3, color: [f32; 3], radius: f32, brightness: f32) -> Self {
        Self {
            position,
            direction: [0.0, 0.0, -1.0],
            color,
            radius,
            brightness,
            light_type: LightType::Point,
            cone_cos: 0.0,
        }
    }

    pub fn directional(direction: Vec3, color: [f32; 3], brightness: f32) -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            direction: vec3_normalize(direction),
            color,
            radius: 0.0,
            brightness,
            light_type: LightType::Directional,
            cone_cos: 0.0,
        }
    }

    pub fn ambient(color: [f32; 3], brightness: f32) -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            direction: [0.0, 0.0, 0.0],
            color,
            radius: 0.0,
            brightness,
            light_type: LightType::Ambient,
            cone_cos: 0.0,
        }
    }
}

/// Retangulo de um lightmap dentro do atlas (pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightmapRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Empacota retangulos de lightmap num atlas quadrado (shelf packing).
///
/// Retorna um retangulo por entrada (mesma ordem). Se um retangulo nao
/// couber no atlas, ele e colocado na origem (o chamador deve dimensionar
/// o atlas com folga; ver [`required_atlas_size`]).
pub fn pack_lightmaps(sizes: &[(u32, u32)], atlas_size: u32) -> Vec<LightmapRect> {
    let atlas = atlas_size.max(1);
    let mut rects = Vec::with_capacity(sizes.len());
    let mut x = 0u32;
    let mut y = 0u32;
    let mut shelf_h = 0u32;
    for &(w, h) in sizes {
        let w = w.max(1);
        let h = h.max(1);
        if x + w > atlas {
            x = 0;
            y += shelf_h;
            shelf_h = 0;
        }
        if y + h > atlas {
            // Nao coube: origem (documentado; o atlas deve ser maior).
            rects.push(LightmapRect { x: 0, y: 0, w, h });
            continue;
        }
        rects.push(LightmapRect { x, y, w, h });
        x += w;
        shelf_h = shelf_h.max(h);
    }
    rects
}

/// Menor atlas potencia-de-2 que comporta os retangulos (heuristica).
pub fn required_atlas_size(sizes: &[(u32, u32)]) -> u32 {
    let total: u64 = sizes
        .iter()
        .map(|&(w, h)| (w.max(1) as u64) * (h.max(1) as u64))
        .sum();
    let mut size = 64u32;
    while (size as u64) * (size as u64) < total.saturating_mul(2) && size < 4096 {
        size *= 2;
    }
    size
}

/// Avalia uma luz dinamica num ponto com normal (referencia em CPU).
///
/// Retorna a contribuicao RGB (ja com atenuação por distancia/cone).
pub fn evaluate_light(light: &DynamicLight, point: Vec3, normal: Vec3) -> [f32; 3] {
    let n = vec3_normalize(normal);
    match light.light_type {
        LightType::Ambient => [
            light.color[0] * light.brightness,
            light.color[1] * light.brightness,
            light.color[2] * light.brightness,
        ],
        LightType::Directional => {
            let l = vec3_normalize(super::math::vec3_scale(light.direction, -1.0));
            let diff = vec3_dot(n, l).max(0.0);
            [
                light.color[0] * light.brightness * diff,
                light.color[1] * light.brightness * diff,
                light.color[2] * light.brightness * diff,
            ]
        }
        LightType::Point | LightType::Spot => {
            let to_light = super::math::vec3_sub(light.position, point);
            let dist = vec3_length(to_light);
            if dist > light.radius || dist < 1e-6 {
                return [0.0, 0.0, 0.0];
            }
            let l = super::math::vec3_scale(to_light, 1.0 / dist);
            let mut atten = 1.0 - dist / light.radius;
            atten *= atten;
            if light.light_type == LightType::Spot {
                let dir = vec3_normalize(light.direction);
                let cos = vec3_dot(super::math::vec3_scale(l, -1.0), dir);
                if cos < light.cone_cos {
                    return [0.0, 0.0, 0.0];
                }
            }
            let diff = vec3_dot(n, l).max(0.0) * atten * light.brightness;
            [
                light.color[0] * diff,
                light.color[1] * diff,
                light.color[2] * diff,
            ]
        }
    }
}

/// Numero maximo de luzes dinamicas por frame (uniform no WGSL).
pub const MAX_DYNAMIC_LIGHTS: usize = 8;

/// Tamanho (em floats) dos uniforms de luzes no WGSL.
///
/// Por luz (16 floats): posicao(3) + tipo, direcao(3) + raio,
/// cor(3) + brilho, cone_cos + (reservado x3). Mais um cabecalho de 4
/// floats (contagem + reservado). Total: 4 + 8*16 = 132 -> arredondado
/// para 144 (multiplo de 16 para alinhamento de `vec4`).
pub const LIGHTS_UNIFORM_FLOATS: usize = 144;

/// Gera os uniforms das luzes dinamicas para upload.
pub fn lights_uniforms(lights: &[DynamicLight]) -> [f32; LIGHTS_UNIFORM_FLOATS] {
    let mut out = [0.0f32; LIGHTS_UNIFORM_FLOATS];
    let count = lights.len().min(MAX_DYNAMIC_LIGHTS);
    out[0] = count as f32;
    for (i, light) in lights.iter().take(count).enumerate() {
        let base = 4 + i * 16;
        out[base..base + 3].copy_from_slice(&light.position);
        out[base + 3] = light.light_type.code();
        out[base + 4..base + 7].copy_from_slice(&light.direction);
        out[base + 7] = light.radius;
        out[base + 8..base + 11].copy_from_slice(&light.color);
        out[base + 11] = light.brightness;
        out[base + 12] = light.cone_cos;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_places_rects_without_overlap() {
        let sizes = [(32, 32), (32, 32), (64, 32), (16, 16)];
        let rects = pack_lightmaps(&sizes, 128);
        assert_eq!(rects.len(), 4);
        // Primeiros dois na mesma prateleira.
        assert_eq!(rects[0], LightmapRect { x: 0, y: 0, w: 32, h: 32 });
        assert_eq!(rects[1], LightmapRect { x: 32, y: 0, w: 32, h: 32 });
        // Terceiro (64) nao cabe em 128-64=64? 64+64=128 cabe exatamente.
        assert_eq!(rects[2], LightmapRect { x: 64, y: 0, w: 64, h: 32 });
        // Quarto vai para a proxima prateleira.
        assert_eq!(rects[3], LightmapRect { x: 0, y: 32, w: 16, h: 16 });
    }

    #[test]
    fn pack_overflow_goes_to_origin() {
        let sizes = [(128, 128), (128, 128)];
        let rects = pack_lightmaps(&sizes, 128);
        assert_eq!(rects[0], LightmapRect { x: 0, y: 0, w: 128, h: 128 });
        // Segundo nao coube (y=128 > atlas): origem.
        assert_eq!(rects[1], LightmapRect { x: 0, y: 0, w: 128, h: 128 });
    }

    #[test]
    fn required_atlas_size_grows_with_area() {
        assert_eq!(required_atlas_size(&[]), 64);
        assert!(required_atlas_size(&[(256, 256)]) >= 256);
        assert!(required_atlas_size(&[(1024, 1024)]) >= 1024);
    }

    #[test]
    fn ambient_light_is_constant() {
        let light = DynamicLight::ambient([0.2, 0.3, 0.4], 0.5);
        assert_eq!(evaluate_light(&light, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]), [0.1, 0.15, 0.2]);
    }

    #[test]
    fn directional_light_uses_normal_dot() {
        // Luz vindo de cima (+Z): superficie voltada para cima recebe tudo.
        let light = DynamicLight::directional([0.0, 0.0, -1.0], [1.0, 1.0, 1.0], 1.0);
        let up = evaluate_light(&light, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert!((up[0] - 1.0).abs() < 1e-6);
        // Superficie de costas: zero.
        let down = evaluate_light(&light, [0.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
        assert_eq!(down, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn point_light_attenuates_with_distance() {
        let light = DynamicLight::point([0.0, 0.0, 10.0], [1.0, 1.0, 1.0], 20.0, 1.0);
        let near = evaluate_light(&light, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        // Dentro do raio (distancia 15 de 20), porem mais longe que o near.
        let far = evaluate_light(&light, [0.0, 0.0, -5.0], [0.0, 0.0, 1.0]);
        assert!(near[0] > far[0] && far[0] > 0.0);
        // Fora do raio: zero.
        let out = evaluate_light(&light, [0.0, 0.0, -30.0], [0.0, 0.0, 1.0]);
        assert_eq!(out, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn spot_light_respects_cone() {
        let mut light = DynamicLight {
            position: [0.0, 0.0, 10.0],
            direction: [0.0, 0.0, -1.0],
            color: [1.0, 1.0, 1.0],
            radius: 50.0,
            brightness: 1.0,
            light_type: LightType::Spot,
            cone_cos: 0.9,
        };
        // Abaixo da luz (no cone): recebe.
        let inside = evaluate_light(&light, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert!(inside[0] > 0.0);
        // Longe lateral (fora do cone): zero.
        light.position = [0.0, 0.0, 10.0];
        let outside = evaluate_light(&light, [40.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert_eq!(outside, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn lights_uniforms_layout_and_clamp() {
        let lights = vec![DynamicLight::point([1.0, 2.0, 3.0], [1.0, 0.5, 0.25], 100.0, 2.0)];
        let u = lights_uniforms(&lights);
        assert_eq!(u.len(), LIGHTS_UNIFORM_FLOATS);
        assert!((u[0] - 1.0).abs() < 1e-6);
        assert_eq!(&u[4..7], &[1.0, 2.0, 3.0]);
        assert!((u[11] - 100.0).abs() < 1e-3);
        // Mais de 8 luzes e truncado.
        let many = vec![DynamicLight::ambient([1.0, 1.0, 1.0], 1.0); 20];
        let u2 = lights_uniforms(&many);
        assert!((u2[0] - 8.0).abs() < 1e-6);
    }

    #[test]
    fn light_type_names() {
        assert_eq!(LightType::from_ue_name("Point"), Some(LightType::Point));
        assert_eq!(LightType::from_ue_name("spot"), Some(LightType::Spot));
        assert_eq!(LightType::from_ue_name("nope"), None);
    }
}
