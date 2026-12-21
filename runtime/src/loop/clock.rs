//! Loop fixo de simulacao + render interpolado (Fase 07) — logica pura.
//!
//! O loop do jogo separa **simulacao** (passos fixos de `1/60 s` ou `1/30 s`,
//! que e o que o `Tick()` do UE2 espera: `Level.TimeSeconds` avanca em
//! incrementos constantes) de **render** (`requestAnimationFrame`, taxa do
//! monitor). Entre dois ticks o render interpola o estado visual (`alpha` em
//! `0..1`), o que evita "jitter" sem colocar fisica dependente do frame.
//!
//! Robustez a aba em segundo plano:
//!
//! * o delta de parede e limitado (`max_frame_dt`), entao voltar de uma aba
//!   oculta nao simula minutos de uma vez;
//! * ha um teto de passos por frame (`max_steps_per_frame`); o excedente vira
//!   "tempo perdido" contabilizado em [`GameClock::dropped_seconds`];
//! * [`GameClock::reset`] e chamado em `visibilitychange` para descartar o
//!   intervalo inteiro.
//!
//! O tick pode ser mudado em runtime (`30`/`60` Hz) sem desincronizar: a
//! fracao acumulada e preservada na troca.

/// Resultado de um frame de render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameSteps {
    /// Passos fixos executados neste frame.
    pub steps: u32,
    /// Fracao de `1..=2` ticks ja simulados no instante do render
    /// (`alpha`: interpolacao entre o ultimo e o penultimo tick).
    pub alpha: f32,
    /// Segundos simulados neste frame (`steps / tick_hz`).
    pub simulated_seconds: f32,
    /// Segundos de parede descartados (teto de passos, aba em segundo plano).
    pub dropped_seconds: f32,
    /// `true` no primeiro frame depois de retomar (sem interpolacao).
    pub resumed: bool,
}

impl FrameSteps {
    pub const IDLE: Self = Self {
        steps: 0,
        alpha: 1.0,
        simulated_seconds: 0.0,
        dropped_seconds: 0.0,
        resumed: false,
    };
}

/// Relogio do jogo: converte delta de parede em passos fixos.
#[derive(Debug, Clone)]
pub struct GameClock {
    tick_hz: f32,
    /// Tempo de parede ainda nao simulado (segundos).
    accumulator: f64,
    /// `dt` de parede da ultima chamada (para o render).
    last_frame_dt: f64,
    /// Maior delta aceito de um frame (aba em segundo plano / travada).
    max_frame_dt: f64,
    /// Teto de passos por frame (custo maximo por render).
    max_steps_per_frame: u32,
    /// Segundos descartados desde o inicio (diagnostico).
    dropped_seconds: f64,
    /// Total de passos simulados (contador monotono).
    total_steps: u64,
    /// Suspenso (aba oculta/menu): `advance` devolve `IDLE`.
    paused: bool,
    /// Primeiro frame depois de retomar.
    pending_resume: bool,
}

impl Default for GameClock {
    fn default() -> Self {
        Self::new(60.0)
    }
}

/// Taxas de tick aceitas (`30` e `60` Hz; ver PHASES.md Fase 07).
pub const SUPPORTED_TICK_RATES: [f32; 2] = [30.0, 60.0];

impl GameClock {
    pub fn new(tick_hz: f32) -> Self {
        Self {
            tick_hz: sanitize_tick_rate(tick_hz),
            accumulator: 0.0,
            last_frame_dt: 0.0,
            max_frame_dt: 0.25,
            max_steps_per_frame: 8,
            dropped_seconds: 0.0,
            total_steps: 0,
            paused: false,
            pending_resume: false,
        }
    }

    /// Taxa de tick efetiva (Hz).
    pub fn tick_hz(&self) -> f32 {
        self.tick_hz
    }

    /// Duracao de um tick em segundos.
    pub fn tick_seconds(&self) -> f64 {
        1.0 / self.tick_hz as f64
    }

    /// Troca a taxa de tick preservando a fracao acumulada (30 <-> 60 Hz).
    pub fn set_tick_hz(&mut self, tick_hz: f32) {
        let new_hz = sanitize_tick_rate(tick_hz);
        if (new_hz - self.tick_hz).abs() < f32::EPSILON {
            return;
        }
        // Preserva a fracao de um tick antigo convertendo para tempo.
        let fraction = self.accumulator / (1.0 / self.tick_hz as f64);
        self.accumulator = fraction * (1.0 / new_hz as f64);
        self.tick_hz = new_hz;
    }

    /// Ajusta os limites de robustez (`max_frame_dt` em segundos).
    pub fn set_limits(&mut self, max_frame_dt: f64, max_steps_per_frame: u32) {
        if max_frame_dt.is_finite() && max_frame_dt > 0.0 {
            self.max_frame_dt = max_frame_dt.clamp(0.01, 1.0);
        }
        self.max_steps_per_frame = max_steps_per_frame.clamp(1, 64);
    }

    pub fn max_frame_dt(&self) -> f64 {
        self.max_frame_dt
    }

    pub fn max_steps_per_frame(&self) -> u32 {
        self.max_steps_per_frame
    }

    /// Pausa (aba oculta): o proximo `advance` zera o acumulado.
    pub fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.accumulator = 0.0;
        self.last_frame_dt = 0.0;
    }

    /// Retoma: o proximo frame nao interpola e nao simula o tempo parado.
    pub fn resume(&mut self) {
        if !self.paused && !self.pending_resume {
            return;
        }
        self.paused = false;
        self.pending_resume = true;
        self.accumulator = 0.0;
        self.last_frame_dt = 0.0;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Descarta o acumulado e o delta (usado em `visibilitychange`).
    pub fn reset(&mut self) {
        self.accumulator = 0.0;
        self.last_frame_dt = 0.0;
        self.dropped_seconds = 0.0;
        self.pending_resume = true;
    }

    /// Segundos de parede descartados por limite de passos (diagnostico).
    pub fn dropped_seconds(&self) -> f64 {
        self.dropped_seconds
    }

    pub fn total_steps(&self) -> u64 {
        self.total_steps
    }

    pub fn last_frame_dt(&self) -> f64 {
        self.last_frame_dt
    }

    /// Fracao ja acumulada (0..1 de um tick) sem consumir.
    pub fn pending_alpha(&self) -> f32 {
        (self.accumulator / self.tick_seconds()).clamp(0.0, 1.0) as f32
    }

    /// Alimenta um frame de parede e devolve quantos passos fixos rodar.
    ///
    /// `dt_wall` vem de `requestAnimationFrame` (segundos). Valores invalidos
    /// ou nao positivos devolvem `IDLE` sem mexer no acumulado.
    pub fn advance(&mut self, dt_wall: f64) -> FrameSteps {
        if self.paused {
            self.last_frame_dt = 0.0;
            return FrameSteps::IDLE;
        }
        if !dt_wall.is_finite() || dt_wall <= 0.0 {
            self.last_frame_dt = 0.0;
            return FrameSteps {
                alpha: 1.0,
                ..FrameSteps::IDLE
            };
        }
        let resumed = self.pending_resume;
        self.pending_resume = false;
        // Na retomada, ignora o delta de parede (pode ser o intervalo todo da
        // aba oculta); o jogo continua de onde parou.
        let dt_full = dt_wall.max(0.0);
        let dt = if resumed {
            0.0
        } else {
            dt_full.min(self.max_frame_dt)
        };
        self.last_frame_dt = dt;
        // Tempo de parede que o limite de frame cortou (aba em segundo plano,
        // breakpoint, GC longo) tambem e "perdido": o jogo nao o simula.
        let clipped = (dt_full - dt).max(0.0);
        if clipped > 0.0 {
            self.dropped_seconds += clipped;
        }

        let tick = self.tick_seconds();
        self.accumulator += dt;
        let mut steps = (self.accumulator / tick).floor() as u32;
        if steps > self.max_steps_per_frame {
            let dropped = (steps - self.max_steps_per_frame) as f64 * tick;
            self.dropped_seconds += dropped;
            self.accumulator -= dropped;
            steps = self.max_steps_per_frame;
        }
        self.accumulator -= steps as f64 * tick;
        // Erro de ponto flutuante: nunca deixa o acumulado negativo.
        if self.accumulator < 0.0 {
            self.accumulator = 0.0;
        }
        self.total_steps += steps as u64;
        let alpha = (self.accumulator / tick).clamp(0.0, 1.0) as f32;
        FrameSteps {
            steps,
            alpha: if resumed { 1.0f32 } else { alpha },
            simulated_seconds: steps as f32 / self.tick_hz,
            dropped_seconds: (dt - steps as f64 * tick) as f32,
            resumed,
        }
    }
}

/// Normaliza a taxa de tick para 30 ou 60 Hz (qualquer outro valor usa 60).
pub fn sanitize_tick_rate(tick_hz: f32) -> f32 {
    if !tick_hz.is_finite() || tick_hz <= 0.0 {
        return 60.0;
    }
    if (tick_hz - 30.0).abs() < 1.0 {
        30.0
    } else {
        60.0
    }
}

/// Limita o `dt` de uma simulacao (usado pelos componentes que recebem o
/// passo fixo, garantindo que nenhum frame avance demais).
pub fn clamp_tick_dt(dt: f32) -> f32 {
    if !dt.is_finite() || dt <= 0.0 {
        0.0
    } else {
        dt.min(0.1)
    }
}

/// Interpolacao linear usada pelo render (`alpha` entre dois ticks).
pub fn lerp_alpha(prev: f32, cur: f32, alpha: f32) -> f32 {
    let a = alpha.clamp(0.0, 1.0);
    prev + (cur - prev) * a
}

/// Interpolacao de rotador UE2 (em URU) escolhendo o caminho angular curto.
pub fn lerp_uru(prev: i32, cur: i32, alpha: f32) -> f32 {
    let mut delta = (cur - prev).rem_euclid(65536);
    if delta > 32768 {
        delta -= 65536;
    }
    prev as f32 + delta as f32 * alpha.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_frames(clock: &mut GameClock, frames: usize, dt: f64) -> (u32, f32) {
        let mut steps = 0;
        let mut last_alpha = 0.0;
        for _ in 0..frames {
            let f = clock.advance(dt);
            steps += f.steps;
            last_alpha = f.alpha;
        }
        (steps, last_alpha)
    }

    #[test]
    fn sixty_hz_step_from_60fps_frames() {
        let mut clock = GameClock::new(60.0);
        let (steps, _) = run_frames(&mut clock, 60, 1.0 / 60.0);
        // 1 s em 60 Hz = 60 passos (tolerancia de 1 por acumulacao).
        assert!((59..=60).contains(&steps), "steps={steps}");
        assert!((clock.tick_seconds() - 1.0 / 60.0).abs() < 1e-9);
    }

    #[test]
    fn thirty_hz_step_from_60fps_frames() {
        let mut clock = GameClock::new(30.0);
        let (steps, _) = run_frames(&mut clock, 60, 1.0 / 60.0);
        assert!((29..=30).contains(&steps), "steps={steps}");
    }

    #[test]
    fn render_alpha_is_between_zero_and_one() {
        let mut clock = GameClock::new(60.0);
        for _ in 0..30 {
            let f = clock.advance(1.0 / 144.0);
            assert!((0.0..=1.0).contains(&f.alpha), "alpha={}", f.alpha);
        }
    }

    #[test]
    fn lost_ticks_are_capped_and_counted() {
        let mut clock = GameClock::new(60.0);
        clock.set_limits(0.25, 8);
        // Frame de 3 s: limitado a 0.25 s = 15 ticks, mas o teto e 8 passos.
        let f = clock.advance(3.0);
        assert_eq!(f.steps, 8);
        assert!(f.dropped_seconds > 0.0);
        assert!(clock.dropped_seconds() > 0.0);
        // Nunca acumula um backlog gigante.
        let next = clock.advance(1.0 / 60.0);
        assert!(next.steps <= 8);
    }

    #[test]
    fn background_tab_pause_resume_does_not_simulate_catch_up() {
        let mut clock = GameClock::new(60.0);
        let _ = clock.advance(1.0 / 60.0);
        clock.pause();
        assert!(clock.is_paused());
        let paused = clock.advance(5.0);
        assert_eq!(paused, FrameSteps::IDLE);
        clock.resume();
        // Primeiro frame depois de voltar: sem passos e sem interpolacao.
        let resumed = clock.advance(120.0);
        assert!(resumed.resumed);
        assert_eq!(resumed.steps, 0);
        assert_eq!(resumed.alpha, 1.0);
        // E depois segue normal.
        let f = clock.advance(1.0 / 60.0);
        assert!(!f.resumed);
        assert!(f.steps <= 1);
    }

    #[test]
    fn switching_tick_rate_preserves_fraction() {
        let mut clock = GameClock::new(60.0);
        // Acumula meio tick.
        let _ = clock.advance(1.0 / 120.0);
        let alpha_before = clock.pending_alpha();
        clock.set_tick_hz(30.0);
        let alpha_after = clock.pending_alpha();
        assert!(
            (alpha_before - alpha_after).abs() < 1e-3,
            "{alpha_before} vs {alpha_after}"
        );
        assert_eq!(clock.tick_hz(), 30.0);
        clock.set_tick_hz(45.0);
        assert_eq!(clock.tick_hz(), 60.0, "taxas nao suportadas caem para 60");
    }

    #[test]
    fn invalid_dt_is_ignored() {
        let mut clock = GameClock::new(60.0);
        assert_eq!(clock.advance(0.0), FrameSteps::IDLE);
        assert_eq!(clock.advance(-1.0), FrameSteps::IDLE);
        assert_eq!(clock.advance(f64::NAN), FrameSteps::IDLE);
        assert_eq!(clock.total_steps(), 0);
    }

    #[test]
    fn total_steps_and_simulated_time_are_monotonic() {
        let mut clock = GameClock::new(60.0);
        let mut prev = clock.total_steps();
        let mut simulated = 0.0f64;
        let mut wall = 0.0f64;
        for i in 0..600 {
            let dt = if i % 7 == 0 { 0.033 } else { 0.016 };
            wall += dt;
            let f = clock.advance(dt);
            simulated += f.simulated_seconds as f64;
            assert!(clock.total_steps() >= prev);
            prev = clock.total_steps();
        }
        assert!(prev > 500, "passos={prev}");
        // Tempo simulado + descartado + acumulado ~ tempo de parede alimentado
        // (o acumulado fica < 1 tick, entao a diferenca e menor que 17 ms).
        assert!(
            (wall - simulated).abs() < 0.02,
            "sim={simulated} parede={wall}"
        );
    }

    #[test]
    fn interpolation_helpers_wrap_uru_correctly() {
        assert_eq!(lerp_alpha(0.0, 10.0, 0.5), 5.0);
        assert_eq!(lerp_alpha(0.0, 10.0, 2.0), 10.0);
        // 65000 -> 100 atravessa o zero pelo caminho curto (636 URU), entao o
        // meio fica logo antes de 65536 (= 0).
        let v = lerp_uru(65000, 100, 0.5);
        assert!((v - 65318.0).abs() < 2.0, "v={v}");
        // O delta curto e +636 (65000 -> 65636, que e o 100 em URU).
        assert_eq!(lerp_uru(65000, 100, 0.0), 65000.0);
        assert!((lerp_uru(65000, 100, 1.0) - 65636.0).abs() < 2.0);
        // 0 -> 100 com alpha 0.5 = 50.
        assert!((lerp_uru(0, 100, 0.5) - 50.0).abs() < 1e-3);
        assert_eq!(clamp_tick_dt(5.0), 0.1);
        assert_eq!(clamp_tick_dt(-1.0), 0.0);
    }
}
