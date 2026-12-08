//! Loop fixo de simulacao + interpolacao visual da Fase 07.
//!
//! Separa o clock fisico da simulacao (tick fixo de `30 Hz` ou `60 Hz`, configuravel via `?tick=30|60`,
//! padrao `60 Hz`) da taxa variavel de renderizacao do navegador (`requestAnimationFrame`: 60, 120,
//! 144, 240 Hz ou quedas temporarias), garantindo:
//! - Determinismo e ausencia de desync de fisica/tiro/pulo independentemente do monitor;
//! - Resiliencia a abas em background (`visibilitychange` / congelamento de rAF): `max_frame_delta_s`
//!   limita o delta acumulado (`0.25 s` por padrao) e `max_substeps` evita a "espiral da morte",
//!   descartando o excesso de acumulo sem travar o navegador ao voltar p/ a aba;
//! - Fator `alpha = accumulator / fixed_dt` em `[0.0, 1.0)` para interpolar linearmente posicao e
//!   pelo menor arco angular (`lerp_angle_rad`) a camera/atores entre `prev_state` e `curr_state`.

use std::f32::consts::{PI, TAU};

/// Taxas canonicas de simulacao suportadas na Fase 07 (`30 Hz` ou `60 Hz`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickRateHz {
    Hz30 = 30,
    Hz60 = 60,
}

impl TickRateHz {
    pub fn from_query_value(val: &str) -> Self {
        match val.trim() {
            "30" => Self::Hz30,
            _ => Self::Hz60,
        }
    }

    pub fn hz(self) -> u32 {
        self as u32
    }

    pub fn fixed_dt_f64(self) -> f64 {
        1.0 / (self as u32 as f64)
    }

    pub fn fixed_dt_f32(self) -> f32 {
        1.0 / (self as u32 as f32)
    }
}

/// Resultado de `FixedStepClock::advance_to`, indicando quantos sub-passos fixos executar
/// neste quadro de `requestAnimationFrame` e o `alpha` de interpolacao p/ o renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStepPlan {
    /// Delta bruto observado no relogio monotomico antes do clamp (segundos).
    pub raw_delta_s: f64,
    /// Delta efetivamente injetado no acumulador apos clamp de aba em background (segundos).
    pub clamped_delta_s: f64,
    /// Numero de ticks fixos a simular neste quadro (`0 ..= max_substeps`).
    pub steps: u32,
    /// Duracao exata de cada tick fixo (`1/30` ou `1/60` s).
    pub fixed_dt_s: f32,
    /// Fracao residual `accumulator / fixed_dt` em `[0.0, 1.0)` para interpolar `prev -> curr`.
    pub alpha: f32,
    /// `true` quando o delta bruto excedeu `max_frame_delta_s` (ex.: retorno de aba em background).
    pub clamped_background_spike: bool,
}

/// Relogio de passo fixo resiliente a abas ocultas e oscilacoes de VSync.
#[derive(Debug, Clone)]
pub struct FixedStepClock {
    tick_rate: TickRateHz,
    fixed_dt_s: f64,
    max_frame_delta_s: f64,
    max_substeps: u32,
    accumulator_s: f64,
    last_timestamp_ms: Option<f64>,
    paused_or_hidden: bool,
    pub total_ticks: u64,
    pub total_sim_time_s: f64,
    pub background_clamps: u64,
}

impl Default for FixedStepClock {
    fn default() -> Self {
        Self::new(TickRateHz::Hz60)
    }
}

impl FixedStepClock {
    /// Cria um `FixedStepClock` com `max_frame_delta_s = 0.25 s` e `max_substeps = 8`.
    pub fn new(tick_rate: TickRateHz) -> Self {
        Self {
            tick_rate,
            fixed_dt_s: tick_rate.fixed_dt_f64(),
            max_frame_delta_s: 0.25,
            max_substeps: 8,
            accumulator_s: 0.0,
            last_timestamp_ms: None,
            paused_or_hidden: false,
            total_ticks: 0,
            total_sim_time_s: 0.0,
            background_clamps: 0,
        }
    }

    pub fn tick_rate(&self) -> TickRateHz {
        self.tick_rate
    }

    pub fn set_tick_rate(&mut self, tick_rate: TickRateHz) {
        self.tick_rate = tick_rate;
        self.fixed_dt_s = tick_rate.fixed_dt_f64();
        self.accumulator_s = self.accumulator_s.min(self.fixed_dt_s);
    }

    pub fn fixed_dt_f32(&self) -> f32 {
        self.fixed_dt_s as f32
    }

    /// Notifica mudanca de visibilidade da aba (`document.hidden`).
    /// Ao ocultar ou retornar, zera a referencia de timestamp para que o tempo em background
    /// nao cause salto nem fast-forward na simulacao.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.paused_or_hidden = hidden;
        if hidden {
            self.last_timestamp_ms = None;
            self.accumulator_s = 0.0;
        } else {
            self.last_timestamp_ms = None;
        }
    }

    pub fn is_hidden(&self) -> bool {
        self.paused_or_hidden
    }

    /// Alimenta o timestamp monotomico de `requestAnimationFrame` (em milissegundos, ex.: `DOMHighResTimeStamp`)
    /// e calcula quantos passos fixos rodar + `alpha` de interpolacao.
    pub fn advance_to(&mut self, now_ms: f64) -> FrameStepPlan {
        if !now_ms.is_finite() || self.paused_or_hidden {
            return FrameStepPlan {
                raw_delta_s: 0.0,
                clamped_delta_s: 0.0,
                steps: 0,
                fixed_dt_s: self.fixed_dt_s as f32,
                alpha: (self.accumulator_s / self.fixed_dt_s).clamp(0.0, 0.999_999) as f32,
                clamped_background_spike: false,
            };
        }

        let raw_delta_s = match self.last_timestamp_ms {
            Some(prev_ms) => ((now_ms - prev_ms) * 0.001).max(0.0),
            // No primeirissimo quadro avanca exatamente 1 passo fixo p/ popular `prev` e `curr`.
            None => self.fixed_dt_s,
        };
        self.last_timestamp_ms = Some(now_ms);

        let mut clamped_spike = false;
        let clamped_delta_s = if raw_delta_s > self.max_frame_delta_s {
            clamped_spike = true;
            self.background_clamps += 1;
            self.max_frame_delta_s
        } else {
            raw_delta_s
        };

        self.accumulator_s += clamped_delta_s;

        let mut steps = 0u32;
        while self.accumulator_s + 1e-9 >= self.fixed_dt_s && steps < self.max_substeps {
            self.accumulator_s = (self.accumulator_s - self.fixed_dt_s).max(0.0);
            steps += 1;
            self.total_ticks += 1;
            self.total_sim_time_s += self.fixed_dt_s;
        }

        // Protecao contra espiral da morte caso `steps == max_substeps` e ainda sobre tempo.
        if self.accumulator_s >= self.fixed_dt_s {
            self.accumulator_s %= self.fixed_dt_s;
            clamped_spike = true;
        }

        let alpha = (self.accumulator_s / self.fixed_dt_s).clamp(0.0, 0.999_999) as f32;
        FrameStepPlan {
            raw_delta_s,
            clamped_delta_s,
            steps,
            fixed_dt_s: self.fixed_dt_s as f32,
            alpha,
            clamped_background_spike: clamped_spike,
        }
    }
}

/// Interpolacao linear de vetor 3D (`prev + (curr - prev) * alpha`).
#[inline]
pub fn lerp_vec3(prev: [f32; 3], curr: [f32; 3], alpha: f32) -> [f32; 3] {
    let t = alpha.clamp(0.0, 1.0);
    [
        prev[0] + (curr[0] - prev[0]) * t,
        prev[1] + (curr[1] - prev[1]) * t,
        prev[2] + (curr[2] - prev[2]) * t,
    ]
}

/// Interpolacao escalar linear.
#[inline]
pub fn lerp_f32(prev: f32, curr: f32, alpha: f32) -> f32 {
    let t = alpha.clamp(0.0, 1.0);
    prev + (curr - prev) * t
}

/// Interpola dois angulos em radianos pelo menor arco (`[-PI, +PI]`), evitando giro de 360 graus
/// quando `yaw` cruza `+-PI`.
#[inline]
pub fn lerp_angle_rad(prev: f32, curr: f32, alpha: f32) -> f32 {
    let t = alpha.clamp(0.0, 1.0);
    let mut diff = (curr - prev) % TAU;
    if diff > PI {
        diff -= TAU;
    } else if diff < -PI {
        diff += TAU;
    }
    prev + diff * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_step_clock_runs_deterministic_ticks_across_variable_frame_rates() {
        // 1 segundo simulado a 144 Hz de monitor vs 60 Hz de monitor deve produzir os mesmos 60 ticks!
        let mut clk_144 = FixedStepClock::new(TickRateHz::Hz60);
        let mut t_ms = 1000.0;
        // Primeiro frame inicializa o relogio (+1 tick), depois 144 frames de `1000 / 144` ms = +1.0 s (+60 ticks).
        let p0 = clk_144.advance_to(t_ms);
        assert_eq!(p0.steps, 1);
        for _ in 0..144 {
            t_ms += 1000.0 / 144.0;
            let plan = clk_144.advance_to(t_ms);
            assert!(plan.alpha >= 0.0 && plan.alpha < 1.0);
            assert!(!plan.clamped_background_spike);
        }

        let mut clk_60 = FixedStepClock::new(TickRateHz::Hz60);
        let mut t2_ms = 1000.0;
        let _ = clk_60.advance_to(t2_ms);
        for _ in 0..60 {
            t2_ms += 1000.0 / 60.0;
            let _ = clk_60.advance_to(t2_ms);
        }

        assert_eq!(clk_144.total_ticks, 61);
        assert_eq!(clk_60.total_ticks, 61);
        assert!((clk_144.total_sim_time_s - clk_60.total_sim_time_s).abs() < 1e-6);
    }

    #[test]
    fn background_tab_spike_is_clamped_without_spiral_of_death() {
        let mut clk = FixedStepClock::new(TickRateHz::Hz60);
        let _ = clk.advance_to(0.0);

        // Simula 45 segundos com a aba congelada em background sem evento `visibilitychange`:
        let plan = clk.advance_to(45_000.0);
        assert!(plan.clamped_background_spike);
        assert!(plan.steps <= 8, "nunca pode exceder max_substeps=8: {}", plan.steps);
        assert_eq!(clk.background_clamps, 1);

        // E com `set_hidden(true)` -> `set_hidden(false)`, retoma limpo sem spike:
        clk.set_hidden(true);
        let hidden_plan = clk.advance_to(90_000.0);
        assert_eq!(hidden_plan.steps, 0);
        clk.set_hidden(false);
        let resume_plan = clk.advance_to(90_016.67);
        assert_eq!(resume_plan.steps, 1);
        assert!(!resume_plan.clamped_background_spike);
    }

    #[test]
    fn shortest_arc_angle_interpolation_wraps_cleanly() {
        let a = PI - 0.1;
        let b = -PI + 0.1;
        let mid = lerp_angle_rad(a, b, 0.5);
        // O ponto medio entre `+174 deg` e `-174 deg` deve estar em `+-PI`, nunca em `0`!
        assert!(mid.abs() > PI - 0.05, "mid={mid}");
    }
}
