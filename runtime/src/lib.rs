//! `postal2-runtime` — runtime nativo de Postal 2 para WASM.
//!
//! Este crate compila para `wasm32-unknown-unknown` com `wasm-bindgen` +
//! `wgpu` (backend WebGPU) + `web-sys` e fornece:
//!
//! * **Fase 03 (base do navegador)**: canvas que ocupa 100% da tela e entra
//!   em fullscreen no primeiro gesto (clique, tecla ou botao de gamepad),
//!   com Pointer Lock em seguida e reentrada ao perder o fullscreen;
//!   redimensionamento por `devicePixelRatio` + `ResizeObserver` + `resize`
//!   + observer de resolucao, e pausa do loop em `visibilitychange`; quando
//!   o WebGPU esta ausente a falha e detectada antes de tocar o canvas e a
//!   mensagem e desenhada DENTRO do canvas (2D), sem pagina extra
//!   (ADR-006); metricas de FPS/frame time via `?debug`, publicadas em
//!   `globalThis.__POSTAL2_METRICS__`; runtime single-thread (ADR-007).
//! * **Fase 04**: VFS em camadas (`ModsOpfs` -> `SiteAssets` ->
//!   `SiteScripts`) e parser de pacotes UE2.
//! * **Fase 05**: VM de UnrealScript (467/467 natives) com boot headless.
//! * **Fase 06**: renderer WebGPU — frame graph, BSP/lightmaps/luzes
//!   dinamicas, malhas estaticas e esqueletais (GPU skinning), materiais
//!   UE2, terreno, particulas, ceu/fog, pos-processamento e HUD Canvas 2D,
//!   com opcoes de resolucao interna/FOV/VSync/qualidade.
//! * **Fase 07**: audio (Web Audio + AudioWorklet, 3D posicional, reverb
//!   por zona, mix por categoria, musica em loop), input completo
//!   (Pointer Lock + WASD/mouse traduzido para `EInputKey` e injetado no
//!   `PlayerInput`) e loop de jogo com passo fixo + interpolacao.
//!
//! Toda a logica do renderer vive em [`renderer`] em Rust puro (testado no
//! host); a camada `wgpu` fica gated em `wasm32`. O mesmo vale para audio
//! ([`audio`]), input ([`input`]), loop ([`gameloop`]) e fisica do pawn
//! ([`pawn`]): so o backend Web Audio ([`audio::web`]) e `wasm32`.
//!
//! O save game e a persistencia em OPFS entram na Phase 09 sobre este mesmo
//! projeto (veja docs/adr/ADR-002).

pub mod audio;
pub mod gameloop;
pub mod hud;
pub mod input;
pub mod launch;
pub mod metrics;
pub mod package;
pub mod pawn;
pub mod renderer;
pub mod shapes;
pub mod sizing;
pub mod vfs;
pub mod vm;

#[cfg(target_arch = "wasm32")]
mod app;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// Versao da ABI crua (`extern "C"`) exposta ao loader.
///
/// Mantida para o caminho legado do loader (instancia sem glue wasm-bindgen).
/// O loader novo chama `postal2_start` via glue; a versao e logada apenas no
/// caminho legado. Valor = fase entregue (7 = audio + input + loop do jogo).
#[no_mangle]
pub extern "C" fn postal2_runtime_version() -> u32 {
    7
}

/// Ponto de entrada chamado pelo loader depois do `init` do wasm-bindgen.
///
/// `debug` vem de `?debug`: liga o HUD de FPS/frame time no canvas e os logs
/// de metricas no console. Sem `?debug` nada e visivel (requisito da Fase 03).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn postal2_start(debug: bool) {
    console_error_panic_hook::set_once();
    app::start(debug);
}

#[cfg(test)]
mod tests {
    use super::postal2_runtime_version;

    #[test]
    fn runtime_version_is_bumped_for_phase_06() {
        assert_eq!(postal2_runtime_version(), 6);
    }
}
