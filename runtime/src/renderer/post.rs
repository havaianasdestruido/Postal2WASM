//! Pos-processamento (Fase 06) — logica pura.
//!
//! Passes do frame graph (`renderer/framegraph.rs`):
//!
//! * **Bloom:** bright-pass (limiar) + blur gaussiano em ping-pong em meia
//!   resolucao, somado na composicao.
//! * **Blur de dano:** blur radial a partir do centro (dano no Postal 2).
//! * **Tela de morte:** dessaturacao + vinheta vermelha.
//! * **Efeitos de substancias:** tint + oscilacao (cenas do Postal 2).
//! * **Tonemap:** Reinhard + gamma para a superficie sRGB.
//!
//! [`PostParams`] carrega todos os parametros; [`post_uniforms`] gera o
//! bloco de uniforms do shader de composicao. As funcoes `*_cpu` sao
//! referencias em CPU (testes e fallback).

/// Parametros de pos-processamento.
#[derive(Debug, Clone, PartialEq)]
pub struct PostParams {
    /// Bloom ligado/desligado.
    pub bloom_enabled: bool,
    /// Limiar de brilho do bright-pass (HDR, tipico 0.8-1.2).
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    /// Raio do blur em texels da textura de bloom.
    pub bloom_radius: f32,
    /// Blur de dano 0..1 (0 = desligado).
    pub damage_blur: f32,
    /// Tela de morte 0..1 (0 = desligado).
    pub death_screen: f32,
    /// Tint de substancia (RGB) + intensidade 0..1.
    pub substance_tint: [f32; 3],
    pub substance_amount: f32,
    /// Vinheta 0..1.
    pub vignette: f32,
    /// Saturacao (1 = normal).
    pub saturation: f32,
    /// Exposicao HDR antes do tonemap.
    pub exposure: f32,
}

impl Default for PostParams {
    fn default() -> Self {
        Self::game()
    }
}

impl PostParams {
    /// Pos-processamento padrao do jogo (bloom ligado, sem dano/morte).
    pub fn game() -> Self {
        Self {
            bloom_enabled: true,
            bloom_threshold: 0.85,
            bloom_intensity: 0.6,
            bloom_radius: 1.0,
            damage_blur: 0.0,
            death_screen: 0.0,
            substance_tint: [1.0, 1.0, 1.0],
            substance_amount: 0.0,
            vignette: 0.25,
            saturation: 1.0,
            exposure: 1.0,
        }
    }

    /// Tela de morte (dessaturada + vinheta vermelha).
    pub fn death() -> Self {
        Self {
            death_screen: 1.0,
            saturation: 0.2,
            vignette: 0.8,
            ..Self::game()
        }
    }

    /// Efeito de substancia (tint colorido + oscilacao).
    pub fn substance(tint: [f32; 3]) -> Self {
        Self {
            substance_tint: tint,
            substance_amount: 0.7,
            ..Self::game()
        }
    }

    /// Com dano recente (blur radial).
    pub fn damaged(amount: f32) -> Self {
        Self {
            damage_blur: amount.clamp(0.0, 1.0),
            ..Self::game()
        }
    }
}

/// Tonemap Reinhard + gamma (referencia em CPU do shader de composicao).
pub fn tonemap_cpu(color: [f32; 3], exposure: f32) -> [f32; 3] {
    let exp = if exposure.is_finite() && exposure > 0.0 {
        exposure
    } else {
        1.0
    };
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        let c = (color[i] * exp).max(0.0);
        let mapped = c / (c + 1.0);
        out[i] = mapped.powf(1.0 / 2.2);
    }
    out
}

/// Bright-pass do bloom (referencia em CPU).
pub fn bloom_bright_cpu(color: [f32; 3], threshold: f32) -> [f32; 3] {
    let lum = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
    if lum <= threshold {
        [0.0, 0.0, 0.0]
    } else {
        let scale = (lum - threshold) / lum.max(1e-6);
        [
            color[0] * scale,
            color[1] * scale,
            color[2] * scale,
        ]
    }
}

/// Dessaturacao (tela de morte, referencia em CPU).
pub fn desaturate_cpu(color: [f32; 3], amount: f32) -> [f32; 3] {
    let lum = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
    let a = amount.clamp(0.0, 1.0);
    [
        color[0] + (lum - color[0]) * a,
        color[1] + (lum - color[1]) * a,
        color[2] + (lum - color[2]) * a,
    ]
}

/// Tamanho (em floats) dos uniforms de pos-processamento no WGSL.
///
/// Layout: resolucao(2) + tempo(2), bloom(threshold, intensity, radius,
/// enabled), dano/morte(2) + substancia.x/y, substancia.z/amount +
/// vinheta/saturacao, exposicao + (reservado x3).
pub const POST_UNIFORM_FLOATS: usize = 32;

/// Gera os uniforms de pos-processamento para upload.
pub fn post_uniforms(
    params: &PostParams,
    time_s: f32,
    resolution: [f32; 2],
) -> [f32; POST_UNIFORM_FLOATS] {
    let mut out = [0.0f32; POST_UNIFORM_FLOATS];
    out[0] = resolution[0];
    out[1] = resolution[1];
    out[2] = time_s;
    out[4] = params.bloom_threshold;
    out[5] = params.bloom_intensity;
    out[6] = params.bloom_radius;
    out[7] = if params.bloom_enabled { 1.0 } else { 0.0 };
    out[8] = params.damage_blur.clamp(0.0, 1.0);
    out[9] = params.death_screen.clamp(0.0, 1.0);
    out[10] = params.substance_tint[0];
    out[11] = params.substance_tint[1];
    out[12] = params.substance_tint[2];
    out[13] = params.substance_amount.clamp(0.0, 1.0);
    out[14] = params.vignette.clamp(0.0, 1.0);
    out[15] = params.saturation;
    out[16] = params.exposure;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tonemap_maps_black_and_white() {
        assert_eq!(tonemap_cpu([0.0, 0.0, 0.0], 1.0), [0.0, 0.0, 0.0]);
        let white = tonemap_cpu([100.0, 100.0, 100.0], 1.0);
        assert!(white[0] > 0.9 && white[0] <= 1.0);
        // Exposicao maior = mais brilhante.
        let dim = tonemap_cpu([0.5, 0.5, 0.5], 1.0);
        let bright = tonemap_cpu([0.5, 0.5, 0.5], 2.0);
        assert!(bright[0] > dim[0]);
    }

    #[test]
    fn bloom_bright_thresholds() {
        // Abaixo do limiar: preto.
        assert_eq!(bloom_bright_cpu([0.1, 0.1, 0.1], 0.85), [0.0, 0.0, 0.0]);
        // Acima: preserva a cor atenuada.
        let bright = bloom_bright_cpu([2.0, 2.0, 2.0], 0.85);
        assert!(bright[0] > 0.0 && bright[0] < 2.0);
    }

    #[test]
    fn desaturate_blends_to_luminance() {
        let color = [1.0, 0.0, 0.0];
        assert_eq!(desaturate_cpu(color, 0.0), color);
        let gray = desaturate_cpu(color, 1.0);
        assert!((gray[0] - gray[1]).abs() < 1e-6 && (gray[1] - gray[2]).abs() < 1e-6);
    }

    #[test]
    fn presets_are_sane() {
        let game = PostParams::game();
        assert!(game.bloom_enabled);
        assert_eq!(game.damage_blur, 0.0);
        let death = PostParams::death();
        assert_eq!(death.death_screen, 1.0);
        assert!(death.saturation < 1.0);
        let sub = PostParams::substance([0.2, 1.0, 0.2]);
        assert!(sub.substance_amount > 0.0);
        let dmg = PostParams::damaged(2.0);
        assert_eq!(dmg.damage_blur, 1.0); // clamp
    }

    #[test]
    fn post_uniforms_layout() {
        let params = PostParams::game();
        let u = post_uniforms(&params, 3.0, [1920.0, 1080.0]);
        assert_eq!(u.len(), POST_UNIFORM_FLOATS);
        assert!((u[0] - 1920.0).abs() < 1e-3);
        assert!((u[2] - 3.0).abs() < 1e-6);
        assert!((u[7] - 1.0).abs() < 1e-6); // bloom on
        let off = post_uniforms(&PostParams { bloom_enabled: false, ..params }, 0.0, [1.0, 1.0]);
        assert!((off[7]).abs() < 1e-6);
    }
}
