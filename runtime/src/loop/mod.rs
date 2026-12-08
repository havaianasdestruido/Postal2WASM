//! Loop do jogo (Fase 07): tick fixo de simulacao + render interpolado.
//!
//! [`clock::GameClock`] converte o delta de parede do `requestAnimationFrame`
//! em passos fixos de 30/60 Hz, devolve o `alpha` de interpolacao e e robusto
//! a aba em segundo plano (pausa/retomada com `visibilitychange`).

pub mod clock;

pub use clock::{clamp_tick_dt, lerp_alpha, lerp_uru, FrameSteps, GameClock, SUPPORTED_TICK_RATES};
