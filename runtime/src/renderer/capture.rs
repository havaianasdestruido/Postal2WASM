//! Leitura e analise de pixels do frame composto.
//!
//! Serve para *testes de fumaca*: com `?capture=1` a camada WebGPU copia o
//! resultado da passada de composicao para um buffer e esta analise resume o
//! conteudo (luminancia media, cores distintas, fracao de pixels acesos). O
//! resumo vira `globalThis.__POSTAL2_CAPTURE__`, que o CI le para provar que o
//! frame realmente desenhou algo — nao apenas que o loop roda.
//!
//! A analise e Rust puro (testada no host); a copia GPU->CPU fica em
//! [`super::gpu`].
//!
//! Formato esperado: 8 bits por canal, 4 canais (RGBA ou BGRA), alinhamento de
//! linha de 256 bytes (exigencia do `copy_texture_to_buffer` do WebGPU).

/// Canais por pixel no formato lido.
pub const CHANNELS: u32 = 4;

/// Alinhamento de `bytes_per_row` exigido pelo WebGPU.
pub const ROW_ALIGN: u32 = 256;

/// `bytes_per_row` valido para uma textura de `width` pixels.
pub fn padded_bytes_per_row(width: u32) -> u32 {
    let raw = width.saturating_mul(CHANNELS);
    raw.div_ceil(ROW_ALIGN) * ROW_ALIGN
}

/// Resumo do conteudo de um frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelStats {
    /// Largura da imagem lida.
    pub width: u32,
    /// Altura da imagem lida.
    pub height: u32,
    /// Luminancia media (0..=255).
    pub mean_luma: u32,
    /// Cores quantizadas (4 bits por canal) presentes na amostra.
    pub distinct_colors: u32,
    /// Percentual de pixels com luminancia >= `LIT_THRESHOLD`.
    pub lit_percent: u32,
    /// Pixels amostrados (o passo e escolhido para no maximo ~16k amostras).
    pub samples: u32,
}

/// Luminancia minima para um pixel contar como "aceso".
pub const LIT_THRESHOLD: u32 = 8;

/// Objetivo minimo de um frame valido: nao totalmente preto e com variacao.
pub fn looks_rendered(stats: &PixelStats) -> bool {
    stats.mean_luma >= 3 && stats.distinct_colors >= 6
}

/// Resume os pixels de um buffer lido da GPU.
///
/// * `data` — bytes crus (linha alinhada em [`ROW_ALIGN`]).
/// * `swapped_rb` — `true` quando o formato e BGRA (`bgra8unorm[-srgb]`):
///   a luminancia e indiferente, mas as cores quantizadas nao seriam.
///
/// Retorna `None` se o buffer for menor que `padded_bytes_per_row(width) *
/// height` (leitura invalida).
pub fn analyze(
    data: &[u8],
    width: u32,
    height: u32,
    swapped_rb: bool,
) -> Option<PixelStats> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_bytes = padded_bytes_per_row(width);
    let needed = (row_bytes as usize).checked_mul(height as usize)?;
    if data.len() < needed {
        return None;
    }

    // Amostra no maximo ~16k pixels: passo = raiz do fator de reducao (passo
    // aplicado nos dois eixos, entao o custo cai com o quadrado).
    let total = width as u64 * height as u64;
    let step = (total / 16_384).max(1).isqrt().max(1) as u32;

    let mut samples = 0u32;
    let mut luma_sum = 0u64;
    let mut lit = 0u32;
    let mut colors = [false; 4096];

    let mut y = 0;
    while y < height {
        let row = (y as usize) * (row_bytes as usize);
        let mut x = 0;
        while x < width {
            let i = row + (x as usize) * (CHANNELS as usize);
            let (r, g, b) = if swapped_rb {
                (data[i + 2], data[i + 1], data[i])
            } else {
                (data[i], data[i + 1], data[i + 2])
            };
            // Luminancia ITU-R BT.601 em aritmetica inteira.
            let luma = (299 * r as u32 + 587 * g as u32 + 114 * b as u32) / 1000;
            luma_sum += u64::from(luma);
            if luma >= LIT_THRESHOLD {
                lit += 1;
            }
            let key = ((r as usize >> 4) << 8) | ((g as usize >> 4) << 4) | (b as usize >> 4);
            colors[key] = true;
            samples += 1;
            x += step;
        }
        y += step;
    }

    if samples == 0 {
        return None;
    }
    let mean_luma = (luma_sum / u64::from(samples)) as u32;
    let distinct_colors = colors.iter().filter(|c| **c).count() as u32;
    let lit_percent = lit * 100 / samples;

    Some(PixelStats {
        width,
        height,
        mean_luma,
        distinct_colors,
        lit_percent,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Buffer preenchido por uma funcao `(x, y) -> (r, g, b)`.
    fn image(width: u32, height: u32, f: impl Fn(u32, u32) -> (u8, u8, u8)) -> Vec<u8> {
        let row = padded_bytes_per_row(width) as usize;
        let mut data = vec![0u8; row * height as usize];
        for y in 0..height {
            for x in 0..width {
                let i = y as usize * row + x as usize * CHANNELS as usize;
                let (r, g, b) = f(x, y);
                data[i] = r;
                data[i + 1] = g;
                data[i + 2] = b;
                data[i + 3] = 255;
            }
        }
        data
    }

    #[test]
    fn row_alignment_matches_webgpu_rules() {
        assert_eq!(padded_bytes_per_row(1), 256);
        assert_eq!(padded_bytes_per_row(63), 256);
        assert_eq!(padded_bytes_per_row(64), 256);
        assert_eq!(padded_bytes_per_row(65), 512);
        assert_eq!(padded_bytes_per_row(128), 512);
        // 800 * 4 = 3200 nao e multiplo de 256 -> sobe para 3328.
        assert_eq!(padded_bytes_per_row(800), 3328);
        assert_eq!(padded_bytes_per_row(801), 3328);
    }

    #[test]
    fn black_frame_is_detected() {
        let stats = analyze(&image(64, 64, |_, _| (0, 0, 0)), 64, 64, false).unwrap();
        assert_eq!(stats.mean_luma, 0);
        assert_eq!(stats.distinct_colors, 1);
        assert_eq!(stats.lit_percent, 0);
        assert!(!looks_rendered(&stats));
    }

    #[test]
    fn uniform_color_frame_is_not_rendered() {
        // Cinza claro: aceso, mas sem variacao (nao prova que a cena desenhou).
        let stats = analyze(&image(64, 64, |_, _| (200, 200, 200)), 64, 64, false).unwrap();
        assert!(stats.mean_luma > 190);
        assert_eq!(stats.distinct_colors, 1);
        assert!(!looks_rendered(&stats));
    }

    #[test]
    fn gradient_frame_is_rendered() {
        let stats = analyze(
            &image(128, 64, |x, y| ((x * 2) as u8, (y * 4) as u8, 64)),
            128,
            64,
            false,
        )
        .unwrap();
        assert!(stats.mean_luma > 20);
        assert!(stats.distinct_colors > 20, "{}", stats.distinct_colors);
        assert!(looks_rendered(&stats));
        assert_eq!(stats.width, 128);
        assert_eq!(stats.height, 64);
    }

    #[test]
    fn bg_r_swaps_red_and_blue() {
        let data = image(32, 32, |_, _| (10, 0, 240));
        let rgba = analyze(&data, 32, 32, false).unwrap();
        let bgra = analyze(&data, 32, 32, true).unwrap();
        // (10, 0, 240) em RGBA e um azul escuro; lido como BGRA vira um
        // vermelho vivo, que pesa mais na luminancia (0.299 vs 0.114).
        assert!(bgra.mean_luma > rgba.mean_luma, "{} {}", bgra.mean_luma, rgba.mean_luma);
    }

    #[test]
    fn short_buffer_is_rejected() {
        let row = padded_bytes_per_row(64) as usize;
        // Uma linha a menos do que o necessario.
        let short = vec![0u8; row * 63];
        assert!(analyze(&short, 64, 64, false).is_none());
        assert!(analyze(&[], 64, 64, false).is_none());
        assert!(analyze(&[0; 4], 0, 0, false).is_none());
    }

    #[test]
    fn padding_between_rows_is_ignored() {
        // Linha de 63 px usa 256 bytes de linha, 4 bytes uteis sobrando por
        // linha preenchidos com branco: nao podem contaminar a media.
        let width = 63;
        let height = 8;
        let row = padded_bytes_per_row(width) as usize;
        let mut data = vec![255u8; row * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                data[y * row + x * 4..y * row + x * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        let stats = analyze(&data, width, height, false).unwrap();
        assert_eq!(stats.mean_luma, 0);
        assert!(!looks_rendered(&stats));
    }

    #[test]
    fn alpha_is_ignored() {
        let transparent = image(16, 16, |_, _| (0, 0, 0));
        let mut opaque = transparent.clone();
        for byte in opaque.chunks_mut(4) {
            byte[3] = 0;
        }
        assert_eq!(
            analyze(&transparent, 16, 16, false).unwrap().mean_luma,
            analyze(&opaque, 16, 16, false).unwrap().mean_luma
        );
    }

    #[test]
    fn sampling_step_keeps_cost_bounded() {
        let stats = analyze(&image(2048, 2048, |x, _| (x as u8, 40, 40)), 2048, 2048, false).unwrap();
        assert!(stats.samples <= 20_000, "{}", stats.samples);
        assert!(stats.samples >= 4_000, "{}", stats.samples);
    }
}
