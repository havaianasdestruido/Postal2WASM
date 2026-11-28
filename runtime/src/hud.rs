//! HUD de depuracao desenhado com WebGPU (digitos de 7 segmentos).
//!
//! So e usado quando o loader passa `debug=true` (`?debug` na URL): sem isso
//! nenhum vertice e gerado e a tela fica sem overlay (invisivel por padrao).
//! A saida e uma lista de vertices em NDC (`x, y, r, g, b, a` por vertice,
//! 6 floats), pronta para `queue.write_buffer` + `draw`.

/// Pos (x, y) + cor (r, g, b, a) por vertice.
const FLOATS_PER_VERTEX: usize = 6;

/// Medidas do overlay em pixels de dispositivo.
const MARGIN: f32 = 12.0;
const DIGIT_W: f32 = 14.0;
const DIGIT_H: f32 = 24.0;
const THICKNESS: f32 = 3.5;
const TRACKING: f32 = 5.0;
const WORD_GAP: f32 = 12.0;
const BAR_H: f32 = 4.0;
const BAR_GAP: f32 = 6.0;
const BAR_MAX_W: f32 = 90.0;

/// Mascara de segmentos por caractere: bit 0 = a ... bit 6 = g.
///
/// Letras cobertas: `F`, `P`, `S` (usadas no rotulo "FPS").
fn segments_for(ch: char) -> u8 {
    match ch {
        '0' => 0b011_1111,
        '1' => 0b000_0110,
        '2' => 0b101_1011,
        '3' => 0b100_1111,
        '4' => 0b110_0110,
        '5' => 0b110_1101,
        '6' => 0b111_1101,
        '7' => 0b000_0111,
        '8' => 0b111_1111,
        '9' => 0b110_1111,
        'F' => 0b110_0001,
        'P' => 0b111_0011,
        'S' => 0b110_1101,
        _ => 0,
    }
}

/// Retangulos dos segmentos (bit, [x, y, w, h]) na celula do digito.
/// `y` cresce para baixo; as pecas se sobrepõem nas juncoes de proposito.
fn segment_rects() -> [(u8, [f32; 4]); 7] {
    let w = DIGIT_W;
    let h = DIGIT_H;
    let t = THICKNESS;
    [
        (0, [0.0, 0.0, w, t]),                          // a: topo
        (1, [w - t, 0.0, t, h / 2.0]),                  // b: superior direito
        (2, [w - t, h / 2.0, t, h / 2.0]),              // c: inferior direito
        (3, [0.0, h - t, w, t]),                        // d: base
        (4, [0.0, h / 2.0, t, h / 2.0]),                // e: inferior esquerdo
        (5, [0.0, 0.0, t, h / 2.0]),                    // f: superior esquerdo
        (6, [0.0, h / 2.0 - t / 2.0, w, t]),            // g: meio
    ]
}

/// Largura avancada por caractere (sem desenhar).
fn advance_for(ch: char) -> f32 {
    match ch {
        ' ' => WORD_GAP,
        '.' => 2.0 + THICKNESS * 1.8 + TRACKING,
        _ => DIGIT_W + TRACKING,
    }
}

fn text_width(text: &str) -> f32 {
    text.chars().map(advance_for).sum()
}

/// Converte pixels de dispositivo para NDC (origem no canto superior esquerdo).
struct HudWriter<'a> {
    out: &'a mut Vec<f32>,
    screen_w: f32,
    screen_h: f32,
}

impl HudWriter<'_> {
    fn quad(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]) {
        let to_x = |x: f32| x / self.screen_w * 2.0 - 1.0;
        let to_y = |y: f32| 1.0 - y / self.screen_h * 2.0;
        let (l, r) = (to_x(x0), to_x(x1));
        let (t, b) = (to_y(y0), to_y(y1));
        // Dois triangulos: (l,t)-(r,t)-(l,b) e (r,t)-(r,b)-(l,b).
        for (x, y) in [(l, t), (r, t), (l, b), (r, t), (r, b), (l, b)] {
            self.out.push(x);
            self.out.push(y);
            self.out.extend_from_slice(&color);
        }
    }

    fn text(&mut self, text: &str, x: f32, y: f32, color: [f32; 4]) {
        let mut cursor = x;
        for ch in text.chars() {
            match ch {
                ' ' => cursor += WORD_GAP,
                '.' => {
                    let size = THICKNESS * 1.8;
                    self.quad(
                        cursor + 2.0,
                        y + DIGIT_H - size - 1.0,
                        cursor + 2.0 + size,
                        y + DIGIT_H - 1.0,
                        color,
                    );
                    cursor += 2.0 + size + TRACKING;
                }
                _ => {
                    let mask = segments_for(ch);
                    for (bit, rect) in segment_rects() {
                        if mask & (1u8 << bit) == 0 {
                            continue;
                        }
                        let [sx, sy, sw, sh] = rect;
                        self.quad(cursor + sx, y + sy, cursor + sx + sw, y + sy + sh, color);
                    }
                    cursor += DIGIT_W + TRACKING;
                }
            }
        }
    }
}

/// Gera os vertices (NDC) do HUD de debug e retorna a contagem de vertices.
///
/// Layout: `<fps> FPS` em verde, `<ms>` em ciano e uma barra colorida sob o
/// tempo de frame (verde <= 17 ms, amarelo <= 34 ms, vermelho acima).
/// `screen_w/h` em pixels do buffer; dimensoes invalidas geram HUD vazio.
/// O vetor `out` e limpo antes de gerar.
pub fn build_hud_vertices(
    fps: f32,
    frame_ms: f32,
    screen_w: f32,
    screen_h: f32,
    out: &mut Vec<f32>,
) -> u32 {
    out.clear();
    if !(screen_w >= 1.0) || !(screen_h >= 1.0) {
        return 0;
    }
    let fps = if fps.is_finite() { fps.clamp(0.0, 9999.0) } else { 0.0 };
    let frame_ms = if frame_ms.is_finite() {
        frame_ms.clamp(0.0, 9999.0)
    } else {
        0.0
    };

    let mut writer = HudWriter {
        out,
        screen_w,
        screen_h,
    };

    let fps_text = format!("{:.1} FPS", fps);
    writer.text(&fps_text, MARGIN, MARGIN, [0.25, 1.0, 0.45, 1.0]);

    let ms_x = MARGIN + text_width(&fps_text) + WORD_GAP;
    let ms_text = format!("{:.1}", frame_ms);
    writer.text(&ms_text, ms_x, MARGIN, [0.45, 0.85, 1.0, 1.0]);

    // Barra de frame time: 0..33.4 ms mapeada para 0..BAR_MAX_W.
    let bar_y = MARGIN + DIGIT_H + BAR_GAP;
    let bar_x0 = ms_x;
    let bar_x1 = ms_x + (frame_ms / 33.4).clamp(0.0, 1.0) * BAR_MAX_W;
    if bar_x1 > bar_x0 {
        let bar_color: [f32; 4] = if frame_ms <= 17.0 {
            [0.25, 1.0, 0.45, 1.0]
        } else if frame_ms <= 34.0 {
            [1.0, 0.85, 0.25, 1.0]
        } else {
            [1.0, 0.35, 0.30, 1.0]
        };
        writer.quad(bar_x0, bar_y, bar_x1, bar_y + BAR_H, bar_color);
    }

    (writer.out.len() / FLOATS_PER_VERTEX) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn produces_six_floats_per_vertex() {
        let mut out = Vec::new();
        let n = build_hud_vertices(60.0, 16.6, 1280.0, 720.0, &mut out);
        assert!(n > 0, "HUD deveria ter vertices");
        assert_eq!(out.len(), n as usize * FLOATS_PER_VERTEX);
        assert_eq!(out.len() % FLOATS_PER_VERTEX, 0);
    }

    #[test]
    fn vertices_stay_in_ndc_bounds() {
        let mut out = Vec::new();
        build_hud_vertices(144.0, 6.9, 1920.0, 1080.0, &mut out);
        for (i, v) in out.iter().enumerate() {
            // Coordenadas (indices 0 e 1 de cada vertice) ficam em [-1, 1];
            // cores (2..6) ficam em [0, 1].
            let is_coord = i % FLOATS_PER_VERTEX < 2;
            if is_coord {
                assert!(
                    (-1.000_001..=1.000_001).contains(v),
                    "coordenada {v} fora de [-1, 1] (indice {i})"
                );
            } else {
                assert!(
                    (0.0..=1.000_001).contains(v),
                    "componente {v} fora de [0, 1] (indice {i})"
                );
            }
        }
    }

    #[test]
    fn invalid_screen_yields_empty() {
        let mut out = vec![1.0; 60];
        assert_eq!(build_hud_vertices(60.0, 16.0, 0.0, 720.0, &mut out), 0);
        assert!(out.is_empty(), "vetor deve ser limpo");
        assert_eq!(build_hud_vertices(60.0, 16.0, 1280.0, -1.0, &mut out), 0);
        assert!(out.is_empty());
    }

    #[test]
    fn clears_previous_contents() {
        let mut out = vec![9.0; 60];
        let n = build_hud_vertices(60.0, 16.0, 800.0, 600.0, &mut out);
        assert!(n > 0);
        assert_eq!(out.len(), n as usize * FLOATS_PER_VERTEX);
        assert!(!out.contains(&9.0), "conteudo antigo nao pode sobrar");
    }

    #[test]
    fn different_values_produce_different_geometry() {
        let mut fast = Vec::new();
        let mut slow = Vec::new();
        build_hud_vertices(60.0, 16.0, 1280.0, 720.0, &mut fast);
        build_hud_vertices(30.0, 33.0, 1280.0, 720.0, &mut slow);
        assert_ne!(fast, slow);
    }

    #[test]
    fn non_finite_values_do_not_panic() {
        let mut out = Vec::new();
        let n = build_hud_vertices(f32::NAN, f32::INFINITY, 800.0, 600.0, &mut out);
        assert!(n > 0);
        assert!(out.iter().all(|v| v.is_finite()));
    }
}
