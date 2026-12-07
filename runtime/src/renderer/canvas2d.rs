//! Canvas 2D UE2 (Fase 06) — logica pura.
//!
//! Implementa o `Canvas` do UE2 (`DrawTile`, `DrawText`, `DrawRect`,
//! `DrawColoredText`) sobre o renderer WebGPU:
//!
//! * **Fonte bitmap 5x7** (ASCII imprimivel) com metricas proporcionais
//!   simplificadas — a mesma fonte e rasterizada num atlas de textura
//!   (`renderer/textures.rs`) e medida aqui.
//! * **Resolucao virtual UE2** (padrao 640x480) escalada para a tela com
//!   preservacao de aspecto (letterbox), como o `Canvas` original.
//! * **Comandos de desenho** (`DrawCommand`) convertidos em vertices
//!   `pos(2) + uv(2) + color(4)` (8 floats) para o pipeline de canvas.

/// Largura/altura da fonte bitmap em pixels.
pub const GLYPH_W: f32 = 5.0;
pub const GLYPH_H: f32 = 7.0;
/// Avanco padrao por caractere (inclui 1 px de tracking).
pub const GLYPH_ADVANCE: f32 = 6.0;
/// Altura da linha de texto.
pub const LINE_HEIGHT: f32 = 8.0;

/// Retorna o bitmap 5x7 de um caractere (7 bytes, 5 bits por linha).
///
/// `None` para caracteres fora do ASCII imprimivel (32..126).
pub fn glyph_bitmap(ch: char) -> Option<[u8; 7]> {
    let rows = glyph_rows(ch)?;
    let mut out = [0u8; 7];
    for (r, row) in rows.iter().enumerate() {
        let mut byte = 0u8;
        for (c, b) in row.bytes().enumerate() {
            if b == b'#' {
                byte |= 1 << (4 - c);
            }
        }
        out[r] = byte;
    }
    Some(out)
}

fn glyph_rows(ch: char) -> Option<[&'static str; 7]> {
    Some(match ch {
        ' ' => [".....", ".....", ".....", ".....", ".....", ".....", "....."],
        '!' => ["..#..", "..#..", "..#..", "..#..", "..#..", ".....", "..#.."],
        '"' => [".....", "..#..", "..#..", ".....", ".....", ".....", "..#.."],
        '#' => [".#.#.", ".#.#.", "#####", ".#.#.", "#####", ".#.#.", ".#.#."],
        '$' => ["..#..", ".####", "#.#..", ".###.", "..#.#", "####.", "..#.."],
        '%' => ["##..#", "##.#.", "...#.", "..#..", ".#...", "#..##", "#..##"],
        '&' => [".##..", "#..#.", "#.#..", "..#..", "#.#.#", "#..#.", ".##.#"],
        '\'' => ["..#..", "..#..", ".#...", ".....", ".....", ".....", "....."],
        '(' => ["...#.", "..#..", ".#...", ".#...", ".#...", "..#..", "...#."],
        ')' => [".#...", "..#..", "...#.", "...#.", "...#.", "..#..", ".#..."],
        '*' => [".....", "#.#.#", ".###.", "#####", ".###.", "#.#.#", "....."],
        '+' => [".....", "..#..", "..#..", "#####", "..#..", "..#..", "....."],
        ',' => [".....", ".....", ".....", ".....", ".#.#.", ".#.#.", ".#..."],
        '-' => [".....", ".....", ".....", "#####", ".....", ".....", "....."],
        '.' => [".....", ".....", ".....", ".....", ".....", ".##..", ".##.."],
        '/' => ["....#", "....#", "...#.", "..#..", ".#...", "#....", "#...."],
        '0' => [".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###."],
        '1' => ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###."],
        '2' => [".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####"],
        '3' => ["#####", "...#.", "..#..", "...#.", "....#", "#...#", ".###."],
        '4' => ["...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#."],
        '5' => ["#####", "#....", "####.", "....#", "....#", "#...#", ".###."],
        '6' => [".###.", "#....", "#....", "####.", "#...#", "#...#", ".###."],
        '7' => ["#####", "....#", "...#.", "..#..", "..#..", "..#..", "..#.."],
        '8' => [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###."],
        '9' => [".###.", "#...#", "#...#", ".####", "....#", "....#", ".###."],
        ':' => [".....", ".##..", ".##..", ".....", ".##..", ".##..", "....."],
        ';' => [".....", ".##..", ".##..", ".....", ".##..", ".#.#.", ".#..."],
        '<' => ["...#.", "..#..", ".#...", "#....", ".#...", "..#..", "...#."],
        '=' => [".....", ".....", "#####", ".....", "#####", ".....", "....."],
        '>' => [".#...", "..#..", "...#.", "....#", "...#.", "..#..", ".#..."],
        '?' => [".###.", "#...#", "....#", "...#.", "..#..", ".....", "..#.."],
        '@' => [".###.", "#...#", "#.###", "#.#.#", "#.###", "#....", ".###."],
        'A' => [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"],
        'B' => ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####."],
        'C' => [".###.", "#...#", "#....", "#....", "#....", "#...#", ".###."],
        'D' => ["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####."],
        'E' => ["#####", "#....", "#....", "####.", "#....", "#....", "#####"],
        'F' => ["#####", "#....", "#....", "####.", "#....", "#....", "#...."],
        'G' => [".###.", "#...#", "#....", "#.###", "#...#", "#...#", ".###."],
        'H' => ["#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"],
        'I' => [".###.", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."],
        'J' => ["..###", "...#.", "...#.", "...#.", "...#.", "#..#.", ".##.."],
        'K' => ["#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#"],
        'L' => ["#....", "#....", "#....", "#....", "#....", "#....", "#####"],
        'M' => ["#...#", "##.##", "#.#.#", "#.#.#", "#...#", "#...#", "#...#"],
        'N' => ["#...#", "##..#", "#.#.#", "#..##", "#...#", "#...#", "#...#"],
        'O' => [".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
        'P' => ["####.", "#...#", "#...#", "####.", "#....", "#....", "#...."],
        'Q' => [".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#"],
        'R' => ["####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#"],
        'S' => [".####", "#....", "#....", ".###.", "....#", "....#", "####."],
        'T' => ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."],
        'U' => ["#...#", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
        'V' => ["#...#", "#...#", "#...#", "#...#", "#...#", ".#.#.", "..#.."],
        'W' => ["#...#", "#...#", "#...#", "#.#.#", "#.#.#", "##.##", "#...#"],
        'X' => ["#...#", ".#.#.", "..#..", "..#..", "..#..", ".#.#.", "#...#"],
        'Y' => ["#...#", "#...#", ".#.#.", "..#..", "..#..", "..#..", "..#.."],
        'Z' => ["#####", "....#", "...#.", "..#..", ".#...", "#....", "#####"],
        '[' => [".###.", ".#...", ".#...", ".#...", ".#...", ".#...", ".###."],
        '\\' => ["#....", "#....", ".#...", "..#..", "...#.", "....#", "....#"],
        ']' => [".###.", "...#.", "...#.", "...#.", "...#.", "...#.", ".###."],
        '^' => ["..#..", ".#.#.", ".....", ".....", ".....", ".....", "....."],
        '_' => [".....", ".....", ".....", ".....", ".....", ".....", "#####"],
        '`' => [".#...", "..#..", ".....", ".....", ".....", ".....", "....."],
        'a' => [".....", ".....", ".###.", "....#", ".####", "#...#", ".####"],
        'b' => ["#....", "#....", "####.", "#...#", "#...#", "#...#", "####."],
        'c' => [".....", ".....", ".###.", "#....", "#....", "#...#", ".###."],
        'd' => ["....#", "....#", ".####", "#...#", "#...#", "#...#", ".####"],
        'e' => [".....", ".....", ".###.", "#...#", "#####", "#....", ".###."],
        'f' => ["..##.", ".#...", ".#...", "####.", ".#...", ".#...", ".#..."],
        'g' => [".....", ".....", ".####", "#...#", ".####", "....#", "####."],
        'h' => ["#....", "#....", "####.", "#...#", "#...#", "#...#", "#...#"],
        'i' => ["..#..", ".....", ".##..", "..#..", "..#..", "..#..", ".###."],
        'j' => ["...#.", ".....", "..##.", "...#.", "...#.", "#..#.", ".##.."],
        'k' => ["#....", "#....", "#..#.", "#.#..", "##...", "#.#..", "#..#."],
        'l' => [".##..", "..#..", "..#..", "..#..", "..#..", "..#..", ".###."],
        'm' => [".....", ".....", "##.#.", "#.#.#", "#.#.#", "#...#", "#...#"],
        'n' => [".....", ".....", "####.", "#...#", "#...#", "#...#", "#...#"],
        'o' => [".....", ".....", ".###.", "#...#", "#...#", "#...#", ".###."],
        'p' => [".....", ".....", "####.", "#...#", "#...#", "####.", "#...."],
        'q' => [".....", ".....", ".####", "#...#", "#...#", ".####", "....#"],
        'r' => [".....", ".....", "#.##.", "##..#", "#....", "#....", "#...."],
        's' => [".....", ".....", ".####", "#....", ".###.", "....#", "####."],
        't' => [".#...", ".#...", "####.", ".#...", ".#...", ".#...", "..#.."],
        'u' => [".....", ".....", "#...#", "#...#", "#...#", "#..##", ".##.#"],
        'v' => [".....", ".....", "#...#", "#...#", "#...#", ".#.#.", "..#.."],
        'w' => [".....", ".....", "#...#", "#...#", "#.#.#", "#.#.#", ".#.#."],
        'x' => [".....", ".....", "#...#", ".#.#.", "..#..", ".#.#.", "#...#"],
        'y' => [".....", ".....", "#...#", "#...#", ".####", "....#", "####."],
        'z' => [".....", ".....", "#####", "...#.", "..#..", ".#...", "#####"],
        '{' => ["...#.", "..#..", "..#..", ".##..", "..#..", "..#..", "...#."],
        '|' => ["..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."],
        '}' => [".#...", "..#..", "..#..", ".##..", "..#..", "..#..", ".#..."],
        '~' => [".....", ".....", ".....", ".#.#.", "#.....", ".....", "....."],
        _ => return None,
    })
}

/// Alinhamento de texto do Canvas UE2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// Comando de desenho do Canvas.
#[derive(Debug, Clone, PartialEq)]
pub enum DrawCommand {
    /// `DrawTile`: quad texturizado.
    Tile {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        color: [f32; 4],
    },
    /// `DrawText` / `DrawColoredText`.
    Text {
        x: f32,
        y: f32,
        text: String,
        scale: f32,
        color: [f32; 4],
        align: TextAlign,
    },
    /// `DrawRect`.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
    },
}

/// Canvas UE2 em resolucao virtual.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Canvas {
    pub virtual_w: f32,
    pub virtual_h: f32,
    pub commands: Vec<DrawCommand>,
}

impl Canvas {
    /// Canvas com resolucao virtual UE2 (padrao 640x480).
    pub fn new(virtual_w: f32, virtual_h: f32) -> Self {
        Self {
            virtual_w: if virtual_w > 0.0 { virtual_w } else { 640.0 },
            virtual_h: if virtual_h > 0.0 { virtual_h } else { 480.0 },
            commands: Vec::new(),
        }
    }

    /// `DrawTile`.
    pub fn draw_tile(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        color: [f32; 4],
    ) {
        self.commands.push(DrawCommand::Tile {
            x,
            y,
            w,
            h,
            u0,
            v0,
            u1,
            v1,
            color,
        });
    }

    /// `DrawText`.
    pub fn draw_text(
        &mut self,
        x: f32,
        y: f32,
        text: &str,
        scale: f32,
        color: [f32; 4],
        align: TextAlign,
    ) {
        self.commands.push(DrawCommand::Text {
            x,
            y,
            text: text.to_string(),
            scale: if scale > 0.0 { scale } else { 1.0 },
            color,
            align,
        });
    }

    /// `DrawRect`.
    pub fn draw_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        self.commands.push(DrawCommand::Rect {
            x,
            y,
            w,
            h,
            color,
        });
    }

    /// Largura de um texto na escala dada (pixels virtuais).
    pub fn measure_text(text: &str, scale: f32) -> f32 {
        let s = if scale > 0.0 { scale } else { 1.0 };
        text.chars().count() as f32 * GLYPH_ADVANCE * s
    }

    /// Escala/offset para encaixar a resolucao virtual na tela
    /// (preserva aspecto, letterbox centralizado).
    ///
    /// Retorna `(escala, offset_x, offset_y)` em pixels de tela.
    pub fn fit_to_screen(&self, screen_w: f32, screen_h: f32) -> (f32, f32, f32) {
        let sw = if screen_w > 0.0 { screen_w } else { 1.0 };
        let sh = if screen_h > 0.0 { screen_h } else { 1.0 };
        let scale = (sw / self.virtual_w).min(sh / self.virtual_h);
        let ox = (sw - self.virtual_w * scale) * 0.5;
        let oy = (sh - self.virtual_h * scale) * 0.5;
        (scale, ox, oy)
    }

    /// Converte os comandos em vertices NDC para o pipeline de canvas.
    ///
    /// Layout por vertice: `pos(2) + uv(2) + color(4)` (8 floats).
    /// `atlas_cols`/`atlas_rows` = grade do atlas de fonte (para os UVs).
    pub fn to_vertices(
        &self,
        screen_w: f32,
        screen_h: f32,
        atlas_cols: u32,
        atlas_rows: u32,
    ) -> Vec<f32> {
        let (scale, ox, oy) = self.fit_to_screen(screen_w, screen_h);
        let sw = if screen_w > 0.0 { screen_w } else { 1.0 };
        let sh = if screen_h > 0.0 { screen_h } else { 1.0 };
        let cols = atlas_cols.max(1) as f32;
        let rows = atlas_rows.max(1) as f32;
        let to_ndc = |x: f32, y: f32| -> [f32; 2] {
            let sx = ox + x * scale;
            let sy = oy + y * scale;
            [sx / sw * 2.0 - 1.0, 1.0 - sy / sh * 2.0]
        };
        let mut out = Vec::new();
        let quad = |x0: f32,
                        y0: f32,
                        x1: f32,
                        y1: f32,
                        uv: [[f32; 2]; 4],
                        color: [f32; 4],
                        out: &mut Vec<f32>| {
            let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
            // Dois triangulos CCW (0-1-2 e 0-2-3) para `PrimitiveTopology::TriangleList`.
            for &i in &[0usize, 1, 2, 0, 2, 3] {
                let (cx, cy) = corners[i];
                let ndc = to_ndc(cx, cy);
                out.extend_from_slice(&ndc);
                out.extend_from_slice(&uv[i]);
                out.extend_from_slice(&color);
            }
        };
        for cmd in &self.commands {
            match cmd {
                DrawCommand::Tile {
                    x,
                    y,
                    w,
                    h,
                    u0,
                    v0,
                    u1,
                    v1,
                    color,
                } => {
                    quad(
                        *x,
                        *y,
                        x + w,
                        y + h,
                        [[*u0, *v0], [*u1, *v0], [*u1, *v1], [*u0, *v1]],
                        *color,
                        &mut out,
                    );
                }
                DrawCommand::Rect {
                    x,
                    y,
                    w,
                    h,
                    color,
                } => {
                    // Retangulo sem textura: UV negativo sinaliza cor solida no `CANVAS_SHADER`.
                    quad(
                        *x,
                        *y,
                        x + w,
                        y + h,
                        [[-1.0, -1.0], [-1.0, -1.0], [-1.0, -1.0], [-1.0, -1.0]],
                        *color,
                        &mut out,
                    );
                }
                DrawCommand::Text {
                    x,
                    y,
                    text,
                    scale: ts,
                    color,
                    align,
                } => {
                    let width = Self::measure_text(text, *ts);
                    let start_x = match align {
                        TextAlign::Left => *x,
                        TextAlign::Center => x - width * 0.5,
                        TextAlign::Right => x - width,
                    };
                    let mut cursor = start_x;
                    for ch in text.chars() {
                        if glyph_bitmap(ch).is_some() {
                            // Celula do glifo no atlas (ASCII 32..126).
                            let idx = (ch as u32).saturating_sub(32);
                            let cell_col = (idx % atlas_cols) as f32;
                            let cell_row = (idx / atlas_cols) as f32;
                            // A celula tem 8x8 px no atlas e o glifo ocupa 5x7 px no canto superior esquerdo.
                            let u0 = cell_col / cols;
                            let v0 = cell_row / rows;
                            let u1 = (cell_col + GLYPH_W / 8.0) / cols;
                            let v1 = (cell_row + GLYPH_H / 8.0) / rows;
                            let gw = GLYPH_W * ts;
                            let gh = GLYPH_H * ts;
                            quad(
                                cursor,
                                *y,
                                cursor + gw,
                                y + gh,
                                [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                                *color,
                                &mut out,
                            );
                        }
                        cursor += GLYPH_ADVANCE * ts;
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_covers_printable_ascii() {
        for code in 32u32..=126 {
            let ch = char::from_u32(code).expect("ascii");
            assert!(glyph_bitmap(ch).is_some(), "sem glifo para {ch:?}");
        }
        assert!(glyph_bitmap('\n').is_none());
        assert!(glyph_bitmap('é').is_none());
    }

    #[test]
    fn glyph_a_has_expected_shape() {
        let a = glyph_bitmap('A').expect("A");
        // Linha do topo: .###. = 0b01110.
        assert_eq!(a[0], 0b01110);
        // Linha do meio: ##### = 0b11111.
        assert_eq!(a[3], 0b11111);
    }

    #[test]
    fn measure_text_counts_characters() {
        assert_eq!(Canvas::measure_text("", 1.0), 0.0);
        assert_eq!(Canvas::measure_text("AB", 1.0), 12.0);
        assert_eq!(Canvas::measure_text("AB", 2.0), 24.0);
    }

    #[test]
    fn fit_preserves_aspect_with_letterbox() {
        let canvas = Canvas::new(640.0, 480.0);
        // Tela 16:9: escala limitada pela altura.
        let (scale, ox, oy) = canvas.fit_to_screen(1920.0, 1080.0);
        assert!((scale - 2.25).abs() < 1e-6);
        assert!(ox > 0.0);
        assert!(oy.abs() < 1e-6);
        // Tela 4:3 exata: sem letterbox.
        let (scale2, ox2, oy2) = canvas.fit_to_screen(1280.0, 960.0);
        assert!((scale2 - 2.0).abs() < 1e-6);
        assert!(ox2.abs() < 1e-6 && oy2.abs() < 1e-6);
    }

    #[test]
    fn to_vertices_produces_quads() {
        let mut canvas = Canvas::new(640.0, 480.0);
        canvas.draw_rect(0.0, 0.0, 100.0, 50.0, [1.0, 0.0, 0.0, 1.0]);
        canvas.draw_text(10.0, 10.0, "AB", 1.0, [1.0, 1.0, 1.0, 1.0], TextAlign::Left);
        let verts = canvas.to_vertices(640.0, 480.0, 16, 6);
        // Rect (6 verts) + 2 glifos (12 verts) = 18 verts x 8 floats.
        assert_eq!(verts.len(), 18 * 8);
        assert_eq!((verts.len() / 8) % 3, 0);
        // NDC dentro de [-1, 1].
        for chunk in verts.chunks_exact(8) {
            assert!((-1.0001..=1.0001).contains(&chunk[0]));
            assert!((-1.0001..=1.0001).contains(&chunk[1]));
        }
    }

    #[test]
    fn text_alignment_offsets_start() {
        let mut left = Canvas::new(640.0, 480.0);
        left.draw_text(100.0, 0.0, "AB", 1.0, [1.0, 1.0, 1.0, 1.0], TextAlign::Left);
        let mut center = Canvas::new(640.0, 480.0);
        center.draw_text(100.0, 0.0, "AB", 1.0, [1.0, 1.0, 1.0, 1.0], TextAlign::Center);
        let lv = left.to_vertices(640.0, 480.0, 16, 6);
        let cv = center.to_vertices(640.0, 480.0, 16, 6);
        // Centro comeca 6 px (metade de 12) a esquerda do left.
        assert!(cv[0] < lv[0]);
    }
}
