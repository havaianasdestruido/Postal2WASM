//! Geometria pura do "hello WebGPU": triangulo base e rotacao no CPU.
//!
//! O triangulo nao tem buffer de vertices fixo: o CPU gera as posicoes
//! rotacionadas a cada frame e o app envia por `queue.write_buffer`.

/// Triangulo base formatado como `x, y, r, g, b, a` por vertice (3 vertices).
pub const BASE_TRIANGLE: [f32; 18] = [
    // topo — vermelho quente
    0.0, 0.62, 0.95, 0.25, 0.30, 1.0,
    // inferior esquerdo — azul
    -0.62, -0.50, 0.25, 0.55, 0.95, 1.0,
    // inferior direito — verde
    0.62, -0.50, 0.30, 0.90, 0.50, 1.0,
];

/// Aplica rotacao em torno da origem preservando as cores dos vertices.
pub fn rotated_triangle(base: &[f32; 18], angle_rad: f32) -> [f32; 18] {
    let (sin, cos) = angle_rad.sin_cos();
    let mut out = *base;
    for vertex in out.chunks_exact_mut(6) {
        let x = vertex[0];
        let y = vertex[1];
        vertex[0] = x * cos - y * sin;
        vertex[1] = x * sin + y * cos;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_preserves_vertex_count_and_colors() {
        let rotated = rotated_triangle(&BASE_TRIANGLE, 1.0);
        assert_eq!(rotated.len(), 18);
        for (base_v, out_v) in BASE_TRIANGLE.chunks(6).zip(rotated.chunks(6)) {
            assert_eq!(&base_v[2..], &out_v[2..], "cores nao podem mudar");
        }
    }

    #[test]
    fn zero_angle_is_identity() {
        let rotated = rotated_triangle(&BASE_TRIANGLE, 0.0);
        for (a, b) in BASE_TRIANGLE.iter().zip(rotated.iter()) {
            assert!((a - b).abs() < 1e-6, "{a} vs {b}");
        }
    }

    #[test]
    fn quarter_turn_maps_x_to_y() {
        // Vetor completo de 18 floats; so o primeiro vertice importa aqui.
        let mut base = [0.0f32; 18];
        base[0] = 1.0;
        base[2] = 0.5;
        base[3] = 0.5;
        base[4] = 0.5;
        base[5] = 1.0;
        let rotated = rotated_triangle(&base, std::f32::consts::FRAC_PI_2);
        assert!(rotated[0].abs() < 1e-6, "x={}", rotated[0]);
        assert!((rotated[1] - 1.0).abs() < 1e-6, "y={}", rotated[1]);
    }
}
