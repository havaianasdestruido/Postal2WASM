//! Loop do jogo com passo fixo (Phase 07) — logica pura, testavel no host.
//!
//! O navegador entrega frames em `requestAnimationFrame` com delta
//! variavel (VSync, aba em segundo plano, GC). Para o jogo nao dessincronizar
//! ("sem dessincronia de tick"), a **simulacao** avanca em passos fixos de
//! `1/tick_hz` segundos e a **renderizacao** interpola entre o estado
//! anterior e o atual com o alfa devolvido por [`FixedLoop::advance`].
//!
//! Protecoes:
//!
//! * delta de frame gigante (aba em segundo plano, janela suspensa) e
//!   limitado a `max_frame_dt` — o tempo de jogo nunca "pula";
//! * `max_steps` por frame evita a "espiral da morte" (se o render nao
//!   acompanhar, o resto do acumulado e descartado em vez de simular
//!   infinitamente);
//! * deltas invalidos (NaN, infinito, <= 0) nao alteram o acumulador.

/// Resultado de [`FixedLoop::advance`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoopStep {
    /// Quantos ticks de simulacao devem rodar neste frame.
    pub ticks: u32,
    /// Alfa de interpolacao em `[0, 1)`: quanto do proximo tick ja acumulou.
    pub alpha: f32,
    /// Delta de frame realmente usado (depois do clamp), em segundos.
    pub frame_dt: f32,
}

/// Configuracao do passo fixo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickConfig {
    /// Ticks por segundo da simulacao (10 ..= 240; padrao 60, `?tick=30`).
    pub hz: f32,
}

impl Default for TickConfig {
    fn default() -> Self {
        Self { hz: 60.0 }
    }
}

impl TickConfig {
    /// Duracao de um tick em segundos (sempre valida e > 0).
    pub fn tick_dt(&self) -> f32 {
        let hz = if self.hz.is_finite() && self.hz >= 10.0 {
            self.hz.min(240.0)
        } else {
            60.0
        };
        1.0 / hz
    }
}

/// Loop de passo fixo com acumulador e interpolacao.
#[derive(Debug, Clone)]
pub struct FixedLoop {
    cfg: TickConfig,
    accumulator: f32,
    /// Delta maximo de frame aceito (padrao 0.25 s).
    max_frame_dt: f32,
    /// Maximo de ticks por frame (padrao 8).
    max_steps: u32,
    total_ticks: u64,
    /// Ultimo passo devolvido (para metricas/debug).
    pub last_step: LoopStep,
}

impl Default for FixedLoop {
    fn default() -> Self {
        Self::new(TickConfig::default())
    }
}

impl FixedLoop {
    pub fn new(cfg: TickConfig) -> Self {
        let tick_dt = cfg.tick_dt();
        Self {
            cfg,
            accumulator: 0.0,
            max_frame_dt: 0.25,
            max_steps: 8,
            total_ticks: 0,
            last_step: LoopStep {
                ticks: 0,
                alpha: 0.0,
                frame_dt: 0.0,
            },
        }
        .with_limits(0.25, 8)
    }

    /// Ajusta os limites (clamp de frame dt e max de ticks por frame).
    pub fn with_limits(mut self, max_frame_dt: f32, max_steps: u32) -> Self {
        self.max_frame_dt = if max_frame_dt.is_finite() && max_frame_dt > 0.0 {
            max_frame_dt
        } else {
            0.25
        };
        self.max_steps = max_steps.clamp(1, 64);
        self
    }

    pub fn config(&self) -> TickConfig {
        self.cfg
    }

    pub fn tick_dt(&self) -> f32 {
        self.cfg.tick_dt()
    }

    /// Tempo de simulacao acumulado (sempre multiplo exato do tick).
    pub fn sim_time(&self) -> f32 {
        self.total_ticks as f32 * self.tick_dt()
    }

    pub fn total_ticks(&self) -> u64 {
        self.total_ticks
    }

    /// Avanca o loop com o delta do frame de render.
    ///
    /// Retorna quantos ticks de simulacao rodar e o alfa de interpolacao
    /// para o render. Um frame pausado (`frame_dt <= 0`) nao acumula nada.
    pub fn advance(&mut self, frame_dt: f32) -> LoopStep {
        if !frame_dt.is_finite() || frame_dt <= 0.0 {
            let step = LoopStep {
                ticks: 0,
                alpha: (self.accumulator / self.tick_dt()).min(1.0),
                frame_dt: 0.0,
            };
            self.last_step = step;
            return step;
        }
        let dt = frame_dt.min(self.max_frame_dt);
        self.accumulator += dt;
        let tick_dt = self.tick_dt();
        let mut ticks = (self.accumulator / tick_dt).floor() as u32;
        if ticks > self.max_steps {
            // Descarta o excesso: simular "tudo que ficou para tras" travaria
            // o frame (espiral da morte).
            ticks = self.max_steps;
            self.accumulator = 0.0;
        } else {
            self.accumulator -= ticks as f32 * tick_dt;
        }
        // Por precisao de ponto flutuante, o acumulador pode ficar negativo
        // ou >= tick_dt de novo; normaliza.
        if self.accumulator < 0.0 {
            self.accumulator = 0.0;
        }
        let alpha = (self.accumulator / tick_dt).clamp(0.0, 1.0);
        self.total_ticks += ticks as u64;
        let step = LoopStep {
            ticks,
            alpha,
            frame_dt: dt,
        };
        self.last_step = step;
        step
    }

    /// Zera o acumulador (usado ao retomar de uma pausa longa).
    pub fn reset(&mut self) {
        self.accumulator = 0.0;
        self.last_step = LoopStep {
            ticks: 0,
            alpha: 0.0,
            frame_dt: 0.0,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(loop_: &mut FixedLoop, frame_dts: &[f32]) -> Vec<LoopStep> {
        frame_dts.iter().map(|&dt| loop_.advance(dt)).collect()
    }

    #[test]
    fn sixty_hz_exact_ticks() {
        let mut l = FixedLoop::new(TickConfig { hz: 60.0 });
        // 60 frames de 1/60 s = exatamente 60 ticks.
        let steps = run(&mut l, &[1.0 / 60.0; 60]);
        let total: u32 = steps.iter().map(|s| s.ticks).sum();
        assert_eq!(total, 60, "60 frames @60Hz devono dar 60 ticks");
        assert_eq!(l.total_ticks(), 60);
        assert!((l.sim_time() - 1.0).abs() < 1e-4);
        for s in &steps {
            assert!(s.alpha >= 0.0 && s.alpha <= 1.0);
        }
    }

    #[test]
    fn thirty_hz_tick() {
        let mut l = FixedLoop::new(TickConfig { hz: 30.0 });
        let steps = run(&mut l, &[1.0 / 60.0; 60]);
        let total: u32 = steps.iter().map(|s| s.ticks).sum();
        assert_eq!(total, 30);
    }

    #[test]
    fn variable_frame_delta_accumulates() {
        let mut l = FixedLoop::new(TickConfig { hz: 60.0 });
        // Frames irregulares (30 fps medio com jitter): 0.02, 0.01, 0.04...
        let dts = [0.02, 0.01, 0.04, 0.005, 0.03, 0.033, 0.012];
        let steps = run(&mut l, &dts);
        let total: u32 = steps.iter().map(|s| s.ticks).sum();
        let sum_dt: f32 = dts.iter().sum();
        let expected = (sum_dt * 60.0) as u32;
        assert!(
            (total as i64 - expected as i64).abs() <= 1,
            "total={total} esperado~{expected}"
        );
    }

    #[test]
    fn huge_delta_is_clamped_and_no_death_spiral() {
        let mut l = FixedLoop::new(TickConfig { hz: 60.0 }).with_limits(0.25, 8);
        // 10 s "de uma vez" (aba suspensa): vira no maximo 8 ticks.
        let step = l.advance(10.0);
        assert_eq!(step.ticks, 8);
        assert_eq!(step.frame_dt, 0.25);
        assert_eq!(l.accumulator, 0.0);
        // O proximo frame normal nao compensa o tempo perdido.
        let step2 = l.advance(1.0 / 60.0);
        assert!(step2.ticks <= 1);
    }

    #[test]
    fn invalid_deltas_do_nothing() {
        let mut l = FixedLoop::new(TickConfig { hz: 60.0 });
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let step = l.advance(bad);
            assert_eq!(step.ticks, 0);
            assert_eq!(step.frame_dt, 0.0);
        }
        assert_eq!(l.total_ticks(), 0);
        assert_eq!(l.accumulator, 0.0);
    }

    #[test]
    fn alpha_stays_in_unit_interval() {
        let mut l = FixedLoop::new(TickConfig { hz: 60.0 });
        let mut rng = 12345u32;
        for _ in 0..500 {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let dt = ((rng >> 8) as f32 / 16_777_216.0) * 0.2; // 0..0.2 s
            let step = l.advance(dt);
            assert!((0.0..=1.0).contains(&step.alpha), "alpha={}", step.alpha);
            assert!(step.ticks <= 8);
        }
    }

    #[test]
    fn determinism_same_frames_same_ticks() {
        let dts: Vec<f32> = (0..120)
            .map(|i| 0.008 + ((i * 37) % 11) as f32 * 0.003)
            .collect();
        let mut a = FixedLoop::new(TickConfig { hz: 60.0 });
        let mut b = FixedLoop::new(TickConfig { hz: 60.0 });
        for &dt in &dts {
            assert_eq!(a.advance(dt), b.advance(dt));
        }
        assert_eq!(a.total_ticks(), b.total_ticks());
    }

    #[test]
    fn reset_clears_accumulator() {
        let mut l = FixedLoop::new(TickConfig { hz: 60.0 });
        l.advance(0.1);
        l.reset();
        assert_eq!(l.accumulator, 0.0);
        let step = l.advance(1.0 / 60.0);
        assert_eq!(step.ticks, 1);
    }

    #[test]
    fn tick_config_validates_hz() {
        assert!((TickConfig { hz: 60.0 }.tick_dt() - 1.0 / 60.0).abs() < 1e-6);
        // Hz invalido cai para 60.
        assert!((TickConfig { hz: 0.0 }.tick_dt() - 1.0 / 60.0).abs() < 1e-6);
        assert!((TickConfig { hz: f32::NAN }.tick_dt() - 1.0 / 60.0).abs() < 1e-6);
        // 30 Hz suportado (Postal 2 roda bem a 30 tambem).
        assert!((TickConfig { hz: 30.0 }.tick_dt() - 1.0 / 30.0).abs() < 1e-6);
        // Limite superior.
        assert!((TickConfig { hz: 10000.0 }.tick_dt() - 1.0 / 240.0).abs() < 1e-6);
    }
}
