//! `postal2-runtime` — esqueleto vazio do runtime nativo de Postal 2 para WASM.
//!
//! Fase 00: apenas a estrutura da crate existe. Nenhuma dependencia externa;
//! compila em `wasm32-unknown-unknown` sem rede.
//!
//! O runtime de verdade (VM de UnrealScript, renderer WebGPU via wgpu, audio,
//! input, VFS de pacotes UE2) e implementado nas Phases 03-09 sobre este
//! mesmo projeto (veja docs/adr/ADR-002).

/// Placeholder: nao faz nada. Substituido pelo ponto de entrada real em
//! fase 03 (canvas fullscreen + loop de jogo WebGPU).
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
fn _runtime_placeholder() {}

/// Entrada de conveniencia para alvos nativos durante o desenvolvimento
/// local (nao usada no build para navegador).
fn main() {
    println!("postal2-runtime v0.0.0 (esqueleto fase 00) — sem implementacao ainda.");
}
