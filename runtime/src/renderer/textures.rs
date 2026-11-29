//! Decodificacao e geracao procedural de texturas (Fase 06) — logica pura.
//!
//! * **Pacote UE2:** [`decode_texture`] converte `TextureData` (P8, RGBA8,
//!   BGRA8, DXT1/3/5) para RGBA8 pronto para `queue.write_texture`.
//!   DXT e descomprimido em software (algoritmo padrao BC1/BC2/BC3).
//! * **Procedural:** checkerboard, gradiente e o atlas da fonte bitmap
//!   (para o Canvas 2D) — usados na cena de demonstracao e como fallback
//!   quando a textura do pacote esta ausente.

use crate::package::objects::{TextureData, TextureFormat};

/// Textura decodificada em RGBA8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedTexture {
    pub width: u32,
    pub height: u32,
    /// Pixels RGBA8 (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

impl DecodedTexture {
    /// Textura de fallback (magenta/preto) para refs ausentes.
    pub fn fallback(width: u32, height: u32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let magenta = ((x / 8) + (y / 8)) % 2 == 0;
                if magenta {
                    rgba.extend_from_slice(&[255, 0, 255, 255]);
                } else {
                    rgba.extend_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
        Self {
            width: w,
            height: h,
            rgba,
        }
    }
}

/// Decodifica uma textura do pacote para RGBA8.
pub fn decode_texture(data: &TextureData) -> DecodedTexture {
    let w = data.width.max(1);
    let h = data.height.max(1);
    let mip = data.mipmaps.first();
    match data.format {
        TextureFormat::Rgba8 => {
            let bytes = mip.map(|m| m.data.as_slice()).unwrap_or(&[]);
            rgba_from_bytes(bytes, w, h, false)
        }
        TextureFormat::Bgra8 => {
            let bytes = mip.map(|m| m.data.as_slice()).unwrap_or(&[]);
            rgba_from_bytes(bytes, w, h, true)
        }
        TextureFormat::Dxt1 => {
            let bytes = mip.map(|m| m.data.as_slice()).unwrap_or(&[]);
            decode_dxt(bytes, w, h, DxtMode::Dxt1)
        }
        TextureFormat::Dxt3 => {
            let bytes = mip.map(|m| m.data.as_slice()).unwrap_or(&[]);
            decode_dxt(bytes, w, h, DxtMode::Dxt3)
        }
        TextureFormat::Dxt5 => {
            let bytes = mip.map(|m| m.data.as_slice()).unwrap_or(&[]);
            decode_dxt(bytes, w, h, DxtMode::Dxt5)
        }
        // P8 sem paleta no TextureData: usa o indice como luminancia
        // (documentado; a paleta completa e gap da Phase 04).
        TextureFormat::P8 => {
            let bytes = mip.map(|m| m.data.as_slice()).unwrap_or(&[]);
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for i in 0..(w * h) as usize {
                let v = bytes.get(i).copied().unwrap_or(0);
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
            DecodedTexture {
                width: w,
                height: h,
                rgba,
            }
        }
        TextureFormat::Unknown(_) => DecodedTexture::fallback(w, h),
    }
}

fn rgba_from_bytes(bytes: &[u8], w: u32, h: u32, swap_rb: bool) -> DecodedTexture {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for i in 0..(w * h) as usize {
        let base = i * 4;
        let px = [
            bytes.get(base).copied().unwrap_or(0),
            bytes.get(base + 1).copied().unwrap_or(0),
            bytes.get(base + 2).copied().unwrap_or(0),
            bytes.get(base + 3).copied().unwrap_or(255),
        ];
        if swap_rb {
            rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        } else {
            rgba.extend_from_slice(&px);
        }
    }
    DecodedTexture {
        width: w,
        height: h,
        rgba,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DxtMode {
    Dxt1,
    Dxt3,
    Dxt5,
}

/// Descompressao DXT1/3/5 em software (blocos 4x4).
fn decode_dxt(bytes: &[u8], w: u32, h: u32, mode: DxtMode) -> DecodedTexture {
    let block_size = match mode {
        DxtMode::Dxt1 => 8,
        DxtMode::Dxt3 | DxtMode::Dxt5 => 16,
    };
    let blocks_x = (w as usize).div_ceil(4);
    let blocks_y = (h as usize).div_ceil(4);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block_idx = by * blocks_x + bx;
            let offset = block_idx * block_size;
            let block = &bytes[offset..(offset + block_size).min(bytes.len())];
            if block.len() < block_size {
                continue;
            }
            let (alpha_block, color_block) = match mode {
                DxtMode::Dxt1 => (&[][..], block),
                DxtMode::Dxt3 | DxtMode::Dxt5 => (&block[..8], &block[8..16]),
            };
            let palette = dxt_color_palette(color_block);
            let indices = u32::from_le_bytes([
                color_block[4],
                color_block[5],
                color_block[6],
                color_block[7],
            ]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= w as usize || y >= h as usize {
                        continue;
                    }
                    let bit = (py * 4 + px) * 2;
                    let sel = ((indices >> bit) & 0x3) as usize;
                    let mut color = palette[sel];
                    if mode == DxtMode::Dxt1 && sel == 3 {
                        // DXT1 com c0 <= c1: indice 3 = transparente.
                        color[3] = 0;
                    }
                    if mode != DxtMode::Dxt1 {
                        color[3] = dxt_alpha(alpha_block, px, py, mode);
                    }
                    let dst = (y * w as usize + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&color);
                }
            }
        }
    }
    DecodedTexture {
        width: w,
        height: h,
        rgba,
    }
}

/// Paleta de 4 cores RGB565 de um bloco de cor DXT.
fn dxt_color_palette(block: &[u8]) -> [[u8; 4]; 4] {
    let c0 = u16::from_le_bytes([block[0], block[1]]);
    let c1 = u16::from_le_bytes([block[2], block[3]]);
    let rgb0 = rgb565_to_rgba(c0);
    let rgb1 = rgb565_to_rgba(c1);
    let mut palette = [[0u8; 4]; 4];
    palette[0] = rgb0;
    palette[1] = rgb1;
    if c0 > c1 {
        palette[2] = mix_rgba(rgb0, rgb1, 1, 3);
        palette[3] = mix_rgba(rgb0, rgb1, 2, 3);
    } else {
        palette[2] = mix_rgba(rgb0, rgb1, 1, 2);
        palette[3] = [0, 0, 0, 0];
    }
    palette
}

fn rgb565_to_rgba(c: u16) -> [u8; 4] {
    let r = ((c >> 11) & 0x1F) as u8;
    let g = ((c >> 5) & 0x3F) as u8;
    let b = (c & 0x1F) as u8;
    [
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
        255,
    ]
}

fn mix_rgba(a: [u8; 4], b: [u8; 4], wa: u32, wb: u32) -> [u8; 4] {
    let total = (wa + wb) as u32;
    let mut out = [0u8; 4];
    for i in 0..3 {
        out[i] = ((a[i] as u32 * wa + b[i] as u32 * wb) / total) as u8;
    }
    out[3] = 255;
    out
}

/// Alfa de um bloco DXT3 (4 bits por texel) ou DXT5 (interpolado).
fn dxt_alpha(block: &[u8], px: usize, py: usize, mode: DxtMode) -> u8 {
    let idx = py * 4 + px;
    match mode {
        DxtMode::Dxt3 => {
            let byte = block[idx / 2];
            let nibble = if idx % 2 == 0 { byte & 0x0F } else { byte >> 4 };
            (nibble << 4) | nibble
        }
        DxtMode::Dxt5 => {
            let a0 = block[0] as u32;
            let a1 = block[1] as u32;
            let mut table = [0u32; 8];
            table[0] = a0;
            table[1] = a1;
            if a0 > a1 {
                for i in 1..7 {
                    table[i + 1] = ((7 - i as u32) * a0 + i as u32 * a1) / 7;
                }
            } else {
                for i in 1..5 {
                    table[i + 1] = ((5 - i as u32) * a0 + i as u32 * a1) / 5;
                }
                table[6] = 0;
                table[7] = 255;
            }
            // Indices de 3 bits empacotados (48 bits apos os 2 bytes base).
            let mut bits = 0u64;
            for i in 0..6 {
                bits |= (block[2 + i] as u64) << (i * 8);
            }
            let sel = ((bits >> (idx * 3)) & 0x7) as usize;
            table[sel] as u8
        }
        DxtMode::Dxt1 => 255,
    }
}

/// Checkerboard procedural (demo/fallback).
pub fn checkerboard(width: u32, height: u32, cell: u32, a: [u8; 4], b: [u8; 4]) -> DecodedTexture {
    let w = width.max(1);
    let h = height.max(1);
    let cell = cell.max(1);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let px = if ((x / cell) + (y / cell)) % 2 == 0 { a } else { b };
            rgba.extend_from_slice(&px);
        }
    }
    DecodedTexture {
        width: w,
        height: h,
        rgba,
    }
}

/// Atlas da fonte bitmap 5x7 (ASCII 32..126) para o Canvas 2D.
///
/// Cada glifo ocupa uma celula de 8x8 px (5x7 + padding) num atlas de
/// `cols x rows` celulas. Retorna a textura + (cols, rows).
pub fn font_atlas(cols: u32, rows: u32) -> (DecodedTexture, u32, u32) {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let cell = 8u32;
    let w = cols * cell;
    let h = rows * cell;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for code in 32u32..=126 {
        let Some(ch) = char::from_u32(code) else {
            continue;
        };
        let Some(bitmap) = super::canvas2d::glyph_bitmap(ch) else {
            continue;
        };
        let idx = code - 32;
        let cx = (idx % cols) * cell;
        let cy = (idx / cols) * cell;
        for (row, byte) in bitmap.iter().enumerate() {
            for col in 0..5 {
                if byte & (1 << (4 - col)) != 0 {
                    let x = (cx + col as u32) as usize;
                    let y = (cy + row as u32) as usize;
                    let dst = (y * w as usize + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
    }
    (
        DecodedTexture {
            width: w,
            height: h,
            rgba,
        },
        cols,
        rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::objects::Mipmap;

    fn tex(format: TextureFormat, w: u32, h: u32, data: Vec<u8>) -> TextureData {
        TextureData {
            format,
            width: w,
            height: h,
            mipmaps: vec![Mipmap {
                width: w,
                height: h,
                data,
            }],
        }
    }

    #[test]
    fn decodes_rgba8() {
        let data = tex(TextureFormat::Rgba8, 2, 1, vec![255, 0, 0, 255, 0, 255, 0, 128]);
        let decoded = decode_texture(&data);
        assert_eq!(decoded.rgba, vec![255, 0, 0, 255, 0, 255, 0, 128]);
    }

    #[test]
    fn decodes_bgra8_swaps_channels() {
        let data = tex(TextureFormat::Bgra8, 1, 1, vec![0, 0, 255, 255]);
        let decoded = decode_texture(&data);
        assert_eq!(decoded.rgba, vec![255, 0, 0, 255]);
    }

    #[test]
    fn decodes_dxt1_solid_block() {
        // Bloco 4x4: c0 = branco (0xFFFF), c1 = preto, indices todos 0.
        let mut block = vec![0xFF, 0xFF, 0x00, 0x00, 0, 0, 0, 0];
        block.extend_from_slice(&[0u8; 0]);
        let data = tex(TextureFormat::Dxt1, 4, 4, block);
        let decoded = decode_texture(&data);
        assert_eq!(decoded.rgba.len(), 4 * 4 * 4);
        // Todos os texels = cor 0 (branco).
        assert_eq!(&decoded.rgba[0..4], &[255, 255, 255, 255]);
        assert_eq!(&decoded.rgba[60..64], &[255, 255, 255, 255]);
    }

    #[test]
    fn decodes_dxt1_transparent_index() {
        // c0 (0x0000) <= c1 (0xFFFF): indice 3 = transparente.
        let block = vec![0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        let data = tex(TextureFormat::Dxt1, 4, 4, block);
        let decoded = decode_texture(&data);
        assert_eq!(&decoded.rgba[0..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn decodes_dxt5_alpha_interpolation() {
        // Bloco DXT5: a0=255, a1=0, indices todos 0 => alfa 255.
        let mut block = vec![255, 0, 0, 0, 0, 0, 0, 0];
        // Cor: c0 branco, indices 0.
        block.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00, 0, 0, 0, 0]);
        let data = tex(TextureFormat::Dxt5, 4, 4, block);
        let decoded = decode_texture(&data);
        assert_eq!(decoded.rgba[3], 255);
    }

    #[test]
    fn decodes_p8_as_luminance() {
        let data = tex(TextureFormat::P8, 2, 1, vec![10, 200]);
        let decoded = decode_texture(&data);
        assert_eq!(decoded.rgba, vec![10, 10, 10, 255, 200, 200, 200, 255]);
    }

    #[test]
    fn fallback_is_magenta_checker() {
        let tex = DecodedTexture::fallback(16, 16);
        assert_eq!(tex.rgba.len(), 16 * 16 * 4);
        assert_eq!(&tex.rgba[0..4], &[255, 0, 255, 255]);
    }

    #[test]
    fn checkerboard_alternates() {
        let tex = checkerboard(4, 4, 2, [255, 255, 255, 255], [0, 0, 0, 255]);
        assert_eq!(&tex.rgba[0..4], &[255, 255, 255, 255]);
        // Pixel (2, 0) esta na outra celula.
        let dst = (0 * 4 + 2) * 4;
        assert_eq!(&tex.rgba[dst..dst + 4], &[0, 0, 0, 255]);
    }

    #[test]
    fn font_atlas_rasterizes_glyphs() {
        let (atlas, cols, rows) = font_atlas(16, 6);
        assert_eq!((cols, rows), (16, 6));
        assert_eq!(atlas.width, 16 * 8);
        assert_eq!(atlas.height, 6 * 8);
        // 'A' (65) esta na celula 33: alguma pixel branco no atlas.
        assert!(atlas.rgba.chunks_exact(4).any(|px| px == [255, 255, 255, 255]));
        // Espaco (32) e vazio: celula 0 toda transparente.
        let mut empty = true;
        for y in 0..8 {
            for x in 0..8 {
                let dst = (y * atlas.width as usize + x) * 4;
                if atlas.rgba[dst + 3] != 0 {
                    empty = false;
                }
            }
        }
        assert!(empty);
    }
}
