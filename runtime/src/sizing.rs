//! Calculo do tamanho de buffer do canvas em pixels de dispositivo.
//!
//! O CSS mantem o canvas em `100vw x 100vh`; o backing store precisa ser
//! `css * devicePixelRatio` para o WebGPU renderizar na resolucao real do
//! monitor (requisito de redimensionamento da Fase 03).

/// Converte tamanho CSS + `devicePixelRatio` para o buffer (backing store)
/// do canvas, arredondando e garantindo pelo menos 1x1 pixel.
///
/// `devicePixelRatio` invalido (0, negativo, NaN, infinito) e tratado como 1.
pub fn compute_backing_size(css_w: i32, css_h: i32, device_pixel_ratio: f64) -> (u32, u32) {
    let dpr = if device_pixel_ratio.is_finite() && device_pixel_ratio > 0.0 {
        device_pixel_ratio
    } else {
        1.0
    };
    (scale_axis(css_w, dpr), scale_axis(css_h, dpr))
}

fn scale_axis(css: i32, dpr: f64) -> u32 {
    let px = (css.max(1) as f64 * dpr).round();
    if !(px >= 1.0) {
        // NaN ou resultado < 1 apos arredondar.
        return 1;
    }
    if px >= u32::MAX as f64 {
        return u32::MAX;
    }
    px as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_device_pixel_ratio() {
        assert_eq!(compute_backing_size(800, 600, 1.0), (800, 600));
        assert_eq!(compute_backing_size(800, 600, 2.0), (1600, 1200));
        assert_eq!(compute_backing_size(800, 600, 1.5), (1200, 900));
        assert_eq!(compute_backing_size(1920, 1080, 1.25), (2400, 1350));
    }

    #[test]
    fn rounds_fractional_pixels() {
        // 101 * 1.5 = 151.5 -> 152; 51 * 1.5 = 76.5 -> 77.
        assert_eq!(compute_backing_size(101, 51, 1.5), (152, 77));
    }

    #[test]
    fn clamps_to_at_least_one_pixel() {
        assert_eq!(compute_backing_size(0, -5, 2.0), (2, 2));
        // dpr invalido vira 1.0.
        assert_eq!(compute_backing_size(10, 10, 0.0), (10, 10));
        assert_eq!(compute_backing_size(10, 10, -3.0), (10, 10));
        assert_eq!(compute_backing_size(10, 10, f64::NAN), (10, 10));
        // 1 * 0.4 arredonda para 0 -> sobe para 1.
        assert_eq!(compute_backing_size(1, 1, 0.4), (1, 1));
    }
}
