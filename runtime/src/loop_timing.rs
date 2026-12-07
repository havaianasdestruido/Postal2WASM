//! Loop de simulacao de passo fixo (Fase 07) — logica pura, testavel no host.
//!
//! O render roda em `requestAnimationFrame` (60 Hz nominal, mas variavel);
//! a simulacao roda em ticks fixos de 1/60 s (UE2 usa 1/64 s por padrao, mas
//! o alvo da Phase 07 e 30/60 Hz) e o render interpola entre os dois ultimos
//! estados. Isso elimina a dessincronia de tick mesmo com FPS irregular.
//!
//! Regras:
//!
//! * acumulador `+= dt`, com `dt` limitado por [`MAX_FRAME_DT`] (aba em
//!   segundo plano nao "anda" minutos de simulacao de uma vez);
//! * no maximo [`MAX_STEPS_PER_FRAME`] passos por frame (espiral da morte);
//! * `alpha` = fracao do proximo tick ja decorrida, para interpolacao;
//! * pausado nao acumula tempo (o tempo de jogo para junto);
//! * [`GameClock`] guarda o tempo de jogo continuo usado pelo UnrealScript
//!   (`Level.TimeSeconds`), sem saltos depois da pausa.

/// Frequencia de ticks padrao da simulacao (60 Hz).
pub const DEFAULT_TICK_HZ: f64 = 60.0;
/// Delta maximo aceito por frame (0.25 s = 15 ticks perdidos no pior caso).
pub const MAX_FRAME_DT: f64 = 0.25;
/// Teto de passos por frame para evitar a "espiral da morte".
pub const MAX_STEPS_PER_FRAME: u32 = 8;

/// Loop de passo fixo.
#[derive(Debug, Clone, PartialEq)]
pub struct FixedStep {
    tick_hz: f64,
    dt: f64,
    accumulator: f64,
    steps: u64,
    game_time: f64,
    dropped_steps: u64,
}

impl Default for FixedStep {
    fn default() -> Self {
        Self::new(DEFAULT_TICK_HZ)
    }
}

impl FixedStep {
    /// Cria o loop com a frequencia de tick pedida (30/60/120 Hz).
    ///
    /// Valores invalidos caem para [`DEFAULT_TICK_HZ`]; o delta fica no
    /// intervalo `1/240 ..= 1/10` s para nao travar nem exagerar.
    pub fn new(tick_hz: f64) -> Self {
        let hz = if tick_hz.is_finite() && tick_hz > 0.0 {
            tick_hz.clamp(10.0, 240.0)
        } else {
            DEFAULT_TICK_HZ
        };
        Self {
            tick_hz: hz,
            dt: 1.0 / hz,
            accumulator: 0.0,
            steps: 0,
            game_time: 0.0,
            dropped_steps: 0,
        }
    }

    /// Loop a 30 Hz (modo "simulacao leve").
    pub fn at_30hz() -> Self {
        Self::new(30.0)
    }

    /// Loop a 60 Hz (padrao do jogo).
    pub fn at_60hz() -> Self {
        Self::new(60.0)
    }

    /// Frequencia efetiva em Hz.
    pub fn tick_hz(&self) -> f64 {
        self.tick_hz
    }

    /// Delta fixo de cada tick, em segundos.
    pub fn dt(&self) -> f64 {
        self.dt
    }

    /// Numero de ticks executados desde a criacao.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Tempo de jogo ja simulado (soma dos ticks executados).
    pub fn game_time(&self) -> f64 {
        self.game_time
    }

    /// Fracao do proximo tick ja acumulada (para interpolacao do render).
    pub fn alpha(&self) -> f32 {
        (self.accumulator / self.dt).clamp(0.0, 1.0) as f32
    }

    /// Ticks descartados por excesso de acumulo (diagnostico de desempenho).
    pub fn dropped_steps(&self) -> u64 {
        self.dropped_steps
    }

    /// Zera o acumulador sem mexer no tempo de jogo (usado ao retomar da
    /// pausa, para nao simulacao um "salto" de tempo).
    pub fn reset_accumulator(&mut self) {
        self.accumulator = 0.0;
    }

    /// Reinicia tudo (novo mapa, recarga de cena).
    pub fn reset(&mut self) {
        self.accumulator = 0.0;
        self.game_time = 0.0;
        self.steps = 0;
        self.dropped_steps = 0;
    }

    /// Alimenta o frame com o delta real e devolve quantos ticks fixos rodar.
    ///
    /// `dt_s` e o tempo real desde o frame anterior; valores `<= 0`/NaN sao
    /// ignorados (retorna 0) e valores grandes sao truncados em
    /// [`MAX_FRAME_DT`]. O chamador executa `N` passos de `self.dt()` cada.
    pub fn advance(&mut self, dt_s: f64) -> u32 {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return 0;
        }
        self.accumulator += dt_s.min(MAX_FRAME_DT);
        // `1e-9` absorve o erro de ponto flutuante (0.25 s / 1/60 = 15 - eps).
        let mut steps = (self.accumulator / self.dt + 1e-9) as u32;
        if steps > MAX_STEPS_PER_FRAME {
            self.dropped_steps += (steps - MAX_STEPS_PER_FRAME) as u64;
            // Descarta o tempo que nao sera simulado para o acumulador nao
            // crescer sem limite.
            self.accumulator = (self.accumulator
                - (steps - MAX_STEPS_PER_FRAME) as f64 * self.dt)
                .max(0.0);
            steps = MAX_STEPS_PER_FRAME;
        }
        self.accumulator -= steps as f64 * self.dt;
        // Erro de ponto flutuante pode deixar um acumulo residual negativo.
        if self.accumulator < 0.0 {
            self.accumulator = 0.0;
        }
        steps
    }

    /// Marca a execucao de um tick (chamado pelo loop do jogo depois de
    /// simular o passo). Atualiza o tempo de jogo.
    pub fn commit_step(&mut self) {
        self.steps += 1;
        self.game_time += self.dt;
    }

    /// Executa `advance` + `commit_step` para todos os ticks do frame e chama
    /// `tick(dt)` em cada um. Retorna quantos ticks rodaram.
    pub fn run<F: FnMut(f32)>(&mut self, dt_s: f64, mut tick: F) -> u32 {
        let n = self.advance(dt_s);
        for _ in 0..n {
            tick(self.dt as f32);
            self.commit_step();
        }
        n
    }
}

/// Interpolacao linear entre os dois ultimos estados de simulacao.
///
/// O render desenha em `prev * (1 - alpha) + cur * alpha`, onde `alpha` vem
/// de [`FixedStep::alpha`]. Com `alpha == 0` desenha o estado atual exato
/// (sem mexer no ultimo frame de tick).
pub fn lerp(prev: f32, cur: f32, alpha: f32) -> f32 {
    let a = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        0.0
    };
    prev + (cur - prev) * a
}

/// Interpola um rotador UE2 em URU pelo caminho mais curto (trata o wrap de
/// 65536), usado para suavizar o olhar entre ticks.
pub fn lerp_rotator(
    prev: (i32, i32, i32),
    cur: (i32, i32, i32),
    alpha: f32,
) -> (i32, i32, i32) {
    fn angle(prev: i32, cur: i32, alpha: f32) -> i32 {
        let p = prev.rem_euclid(65536);
        let mut delta = cur.rem_euclid(65536) - p;
        if delta > 32768 {
            delta -= 65536;
        } else if delta < -32768 {
            delta += 65536;
        }
        // O resultado sempre volta ao intervalo URU (0..65535), mesmo
        // atravessando a volta de 65536.
        (p as f32 + delta as f32 * alpha.clamp(0.0, 1.0)).round().rem_euclid(65536.0) as i32
    }
    (
        angle(prev.0, cur.0, alpha),
        angle(prev.1, cur.1, alpha),
        angle(prev.2, cur.2, alpha),
    )
}

/// Interpola uma posicao de mundo UE2.
pub fn lerp_vec3(prev: [f32; 3], cur: [f32; 3], alpha: f32) -> [f32; 3] {
    [
        lerp(prev[0], cur[0], alpha),
        lerp(prev[1], cur[1], alpha),
        lerp(prev[2], cur[2], alpha),
    ]
}

/// Relogio de jogo monotono com pausa.
///
/// Diferente de `performance.now()`, ele para na pausa (aba oculta) e nunca
/// anda para tras. E o valor entregue ao UnrealScript como `DeltaTime`/
/// `TimeSeconds`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GameClock {
    time: f64,
    paused: bool,
    paused_total: f64,
    frames: u64,
}

impl GameClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tempo de jogo acumulado (segundos, sem contar pausas).
    pub fn time(&self) -> f64 {
        self.time
    }

    /// Frames/ticks contados.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Tempo total de pausa acumulado.
    pub fn paused_total(&self) -> f64 {
        self.paused_total
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Pausa o relogio; o `dt` recebido enquanto pausado e descartado.
    pub fn pause(&mut self) {
        self.paused = true;
    }

    /// Retoma o relogio.
    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// Avanca o relogio com o `dt` real do frame e devolve o `dt` de jogo
    /// (0.0 quando pausado). `dt` invalido vira 0.
    pub fn advance(&mut self, dt_s: f64) -> f64 {
        if self.paused || !dt_s.is_finite() || dt_s <= 0.0 {
            if self.paused && dt_s.is_finite() && dt_s > 0.0 {
                self.paused_total += dt_s.min(MAX_FRAME_DT);
            }
            return 0.0;
        }
        let dt = dt_s.min(MAX_FRAME_DT);
        self.time += dt;
        self.frames += 1;
        dt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixty_hz_produces_one_step_per_16_6ms() {
        let mut fs = FixedStep::at_60hz();
        assert_eq!(fs.tick_hz(), 60.0);
        assert!((fs.dt() - 1.0 / 60.0).abs() < 1e-12);
        assert_eq!(fs.advance(1.0 / 60.0), 1);
        assert_eq!(fs.steps(), 0);
        fs.commit_step();
        assert_eq!(fs.steps(), 1);
        assert!((fs.game_time() - 1.0 / 60.0).abs() < 1e-12);
    }

    #[test]
    fn thirty_hz_runs_two_steps_per_60hz_frame() {
        let mut fs = FixedStep::at_30hz();
        let mut ticks = 0;
        for _ in 0..10 {
            ticks += fs.run(1.0 / 60.0, |dt| assert!((dt - 1.0 / 30.0).abs() < 1e-6));
        }
        assert_eq!(ticks, 5);
    }

    #[test]
    fn irregular_frame_times_do_not_desync() {
        // 100 frames de duracao variavel somam o mesmo tempo de jogo que 100
        // ticks fixos equivalentes (tolerancia de um tick).
        let mut fs = FixedStep::at_60hz();
        let dts = [0.010, 0.022, 0.016, 0.041, 0.008, 0.017, 0.033];
        let mut total = 0.0;
        let mut ticks = 0;
        for i in 0..200 {
            let dt = dts[i % dts.len()];
            total += dt;
            ticks += fs.run(dt, |_| {});
        }
        assert!((fs.game_time() - total).abs() < fs.dt() * 1.5);
        assert!(ticks > 100);
    }

    #[test]
    fn huge_dt_is_clamped_and_drops_steps() {
        let mut fs = FixedStep::at_60hz();
        // 10 s de aba em segundo plano: o `dt` e limitado a `MAX_FRAME_DT`
        // (0.25 s = 15 ticks a 60 Hz) e o numero de passos por frame e capado
        // em `MAX_STEPS_PER_FRAME` (8); o excedente e descartado em vez de
        // virar uma espiral de catch-up.
        let ticks = fs.run(10.0, |_| {});
        assert!(ticks <= MAX_STEPS_PER_FRAME);
        assert_eq!(ticks, MAX_STEPS_PER_FRAME);
        assert!(fs.dropped_steps() > 0);
        // O acumulador nao fica gigante para o proximo frame.
        assert!(fs.alpha() <= 1.0);
    }

    #[test]
    fn zero_and_nan_dt_are_ignored() {
        let mut fs = FixedStep::at_60hz();
        assert_eq!(fs.advance(0.0), 0);
        assert_eq!(fs.advance(-1.0), 0);
        assert_eq!(fs.advance(f64::NAN), 0);
        assert_eq!(fs.advance(f64::INFINITY), 0);
        assert_eq!(fs.steps(), 0);
        assert_eq!(fs.game_time(), 0.0);
    }

    #[test]
    fn alpha_tracks_partial_tick() {
        let mut fs = FixedStep::at_60hz();
        fs.advance(1.0 / 120.0);
        assert!((fs.alpha() - 0.5).abs() < 1e-6);
        fs.advance(1.0 / 120.0);
        assert_eq!(fs.alpha(), 0.0);
    }

    #[test]
    fn reset_keeps_loop_usable() {
        let mut fs = FixedStep::at_60hz();
        fs.run(0.5, |_| {});
        assert!(fs.steps() > 0);
        fs.reset();
        assert_eq!(fs.steps(), 0);
        assert_eq!(fs.game_time(), 0.0);
        assert_eq!(fs.alpha(), 0.0);
        assert_eq!(fs.run(1.0 / 60.0, |_| {}), 1);
    }

    #[test]
    fn invalid_tick_hz_falls_back_to_default() {
        assert_eq!(FixedStep::new(0.0).tick_hz(), DEFAULT_TICK_HZ);
        assert_eq!(FixedStep::new(f64::NAN).tick_hz(), DEFAULT_TICK_HZ);
        assert_eq!(FixedStep::new(-5.0).tick_hz(), DEFAULT_TICK_HZ);
        // Clamp de valores extremos.
        assert_eq!(FixedStep::new(1.0).tick_hz(), 10.0);
        assert_eq!(FixedStep::new(10_000.0).tick_hz(), 240.0);
    }

    #[test]
    fn interpolation_lerps_between_states() {
        assert_eq!(lerp(0.0, 10.0, 0.0), 0.0);
        assert_eq!(lerp(0.0, 10.0, 1.0), 10.0);
        assert!((lerp(0.0, 10.0, 0.25) - 2.5).abs() < 1e-6);
        // Alpha invalido cai para 0.
        assert_eq!(lerp(3.0, 9.0, f32::NAN), 3.0);
        assert_eq!(lerp_vec3([0.0; 3], [1.0, 2.0, 3.0], 0.5), [0.5, 1.0, 1.5]);
    }

    #[test]
    fn rotator_interpolation_wraps_the_short_way() {
        // 65000 -> 100 atraves da volta de 65536.
        let r = lerp_rotator((0, 65000, 0), (0, 100, 0), 0.5);
        // 65000 -> 100 andando 636 URU para frente; metade = 65318.
        assert_eq!(r.1, 65318);
        assert_eq!(lerp_rotator((0, 65000, 0), (0, 100, 0), 1.0).1, 100);
        assert_eq!(lerp_rotator((0, 65000, 0), (0, 100, 0), 0.0).1, 65000);
        // Sem wrap, interpola direto.
        let r2 = lerp_rotator((0, 0, 0), (0, 1000, 0), 0.5);
        assert_eq!(r2.1, 500);
    }

    #[test]
    fn game_clock_pauses_without_jumping() {
        let mut clock = GameClock::new();
        assert!((clock.advance(0.016) - 0.016).abs() < 1e-9);
        clock.pause();
        assert_eq!(clock.advance(5.0), 0.0);
        assert!(clock.is_paused());
        assert!(clock.paused_total() > 0.0);
        clock.resume();
        assert!((clock.advance(0.016) - 0.016).abs() < 1e-9);
        assert!((clock.time() - 0.032).abs() < 1e-9);
        assert_eq!(clock.frames(), 2);
    }

    #[test]
    fn game_clock_ignores_bad_deltas() {
        let mut clock = GameClock::new();
        assert_eq!(clock.advance(f64::NAN), 0.0);
        assert_eq!(clock.advance(-1.0), 0.0);
        assert_eq!(clock.time(), 0.0);
        // Delta enorme e truncado.
        assert_eq!(clock.advance(60.0), MAX_FRAME_DT);
    }

    #[test]
    fn long_run_keeps_time_consistent() {
        // 10 minutos de jogo a 60 Hz simulados com frames irregulares.
        let mut fs = FixedStep::at_60hz();
        let mut real = 0.0;
        for i in 0..36_000 {
            let dt = 0.012 + (i % 7) as f64 * 0.001;
            real += dt;
            fs.run(dt, |_| {});
        }
        assert!((fs.game_time() - real).abs() < 0.05);
    }
}
