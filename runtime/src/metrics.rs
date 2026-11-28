//! Metricas de frame (FPS e tempo de frame) — logica pura, testavel no host.
//!
//! O loop de render da Fase 03 alimenta [`FrameMetrics`] com o delta entre
//! frames; a cada intervalo fecha um [`FrameReport`] que o app publica em
//! `globalThis.__POSTAL2_METRICS__` (sempre) e no console (so com `?debug`).

/// Um relatorio consolidado de um intervalo de medicao.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameReport {
    /// Frames por segundo medios no intervalo.
    pub fps: f32,
    /// Tempo medio de frame no intervalo, em milissegundos.
    pub frame_ms: f32,
    /// Pior frame do intervalo, em milissegundos.
    pub max_frame_ms: f32,
    /// Quantidade de frames contados no intervalo.
    pub frames: u32,
}

/// Acumulador de frames que emite um relatorio por intervalo.
pub struct FrameMetrics {
    interval_s: f64,
    elapsed_s: f64,
    frames: u32,
    max_dt_s: f64,
    /// Ultimo relatorio emitido (tambem disponivel entre intervalos).
    pub last_report: Option<FrameReport>,
}

impl FrameMetrics {
    /// Cria o acumulador com intervalo de relatorio em segundos
    /// (valores invalidos caem para 1 s).
    pub fn new(interval_s: f64) -> Self {
        Self {
            interval_s: if interval_s.is_finite() && interval_s > 0.0 {
                interval_s
            } else {
                1.0
            },
            elapsed_s: 0.0,
            frames: 0,
            max_dt_s: 0.0,
            last_report: None,
        }
    }

    /// Registra um frame de `dt_s` segundos.
    ///
    /// Retorna `Some(FrameReport)` quando o intervalo fecha (o acumulado
    /// reinicia em seguida). Deltas invalidos (`<= 0`, NaN, infinito) sao
    /// ignorados; deltas gigantes (ex.: aba em segundo plano sem pausa) sao
    /// limitados a 1 s para nao distorcer o FPS.
    pub fn push(&mut self, dt_s: f64) -> Option<FrameReport> {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return None;
        }
        let dt = dt_s.min(1.0);
        self.elapsed_s += dt;
        self.frames += 1;
        if dt > self.max_dt_s {
            self.max_dt_s = dt;
        }
        if self.elapsed_s < self.interval_s {
            return None;
        }
        let report = FrameReport {
            fps: (self.frames as f64 / self.elapsed_s) as f32,
            frame_ms: (self.elapsed_s / self.frames as f64 * 1000.0) as f32,
            max_frame_ms: (self.max_dt_s * 1000.0) as f32,
            frames: self.frames,
        };
        self.elapsed_s = 0.0;
        self.frames = 0;
        self.max_dt_s = 0.0;
        self.last_report = Some(report.clone());
        Some(report)
    }

    /// Zera o acumulado sem emitir relatorio (usado ao retomar de pausa).
    pub fn reset(&mut self) {
        self.elapsed_s = 0.0;
        self.frames = 0;
        self.max_dt_s = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Delta exato em binario (1/8 s) para assercoes deterministicas.
    const DT: f64 = 0.125;

    fn push_frames(m: &mut FrameMetrics, n: usize, dt: f64) -> Vec<FrameReport> {
        (0..n).filter_map(|_| m.push(dt)).collect()
    }

    #[test]
    fn reports_once_per_interval() {
        let mut m = FrameMetrics::new(1.0);
        // 4 frames de 1/8 s ainda nao fecham 1 s.
        assert!(push_frames(&mut m, 4, DT).is_empty());
        // Os 4 seguintes fecham exatamente 1 s.
        let reports = push_frames(&mut m, 4, DT);
        assert_eq!(reports.len(), 1);
        let r = &reports[0];
        assert_eq!(r.frames, 8);
        assert!((r.fps - 8.0).abs() < 1e-6, "fps={}", r.fps);
        assert!((r.frame_ms - 125.0).abs() < 1e-6, "frame_ms={}", r.frame_ms);
        assert!((r.max_frame_ms - 125.0).abs() < 1e-6, "max={}", r.max_frame_ms);
    }

    #[test]
    fn invalid_deltas_are_ignored() {
        let mut m = FrameMetrics::new(1.0);
        assert!(m.push(0.0).is_none());
        assert!(m.push(-1.0).is_none());
        assert!(m.push(f64::NAN).is_none());
        assert!(m.push(f64::INFINITY).is_none());
        assert_eq!(m.frames, 0);
    }

    #[test]
    fn huge_gaps_are_clamped_to_one_second() {
        let mut m = FrameMetrics::new(1.0);
        // 10 s "de uma vez" (ex.: maquina suspensa) conta como 1 s.
        let reports = push_frames(&mut m, 1, 10.0);
        assert_eq!(reports.len(), 1);
        let r = &reports[0];
        assert!((r.max_frame_ms - 1000.0).abs() < 1e-6, "max={}", r.max_frame_ms);
        assert!((r.fps - 1.0).abs() < 1e-6, "fps={}", r.fps);
    }

    #[test]
    fn reset_clears_the_accumulator() {
        let mut m = FrameMetrics::new(1.0);
        assert!(m.push(0.5).is_none());
        m.reset();
        // Depois do reset,0.5 s de novo nao deve reportar junto com o antigo.
        assert!(m.push(0.5).is_none());
        assert!(m.push(0.5).is_some());
    }

    #[test]
    fn last_report_is_kept() {
        let mut m = FrameMetrics::new(0.5);
        assert!(m.last_report.is_none());
        push_frames(&mut m, 8, DT); // 1 s > 0.5 s => dois relatorios
        let report = m.last_report.expect("deveria guardar o ultimo relatorio");
        assert_eq!(report.frames, 4);
    }

    #[test]
    fn non_positive_interval_falls_back_to_one_second() {
        let m = FrameMetrics::new(0.0);
        assert!((m.interval_s - 1.0).abs() < f64::EPSILON);
        let m = FrameMetrics::new(f64::NAN);
        assert!((m.interval_s - 1.0).abs() < f64::EPSILON);
    }
}
