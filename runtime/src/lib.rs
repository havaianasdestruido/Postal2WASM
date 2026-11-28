//! `postal2-runtime` — runtime nativo de Postal 2 para WASM.
//!
//! Fase 03: esqueleto que roda no navegador. Este crate compila para
//! `wasm32-unknown-unknown` com `wasm-bindgen` + `wgpu` (backend WebGPU) +
//! `web-sys` e fornece:
//!
//! * canvas que ocupa 100% da tela e entra em fullscreen no primeiro gesto
//!   (clique, tecla ou botao de gamepad), com Pointer Lock em seguida e
//!   reentrada ao perder o fullscreen (`fullscreenchange`);
//! * redimensionamento correto por `devicePixelRatio` + `ResizeObserver` +
//!   `resize` + observer de resolucao, e pausa do loop em `visibilitychange`;
//! * triangulo animado renderizado com WebGPU; quando o WebGPU esta ausente
//!   a falha e detectada antes de tocar o canvas e a mensagem e desenhada
//!   DENTRO do canvas (2D), sem nenhuma pagina extra (ver ADR-006);
//! * metricas de FPS/tempo de frame via `?debug` (invisiveis por padrao):
//!   HUD de 7 segmentos no canvas + `globalThis.__POSTAL2_METRICS__` +
//!   log no console;
//! * runtime single-thread (ver ADR-007): sem SharedArrayBuffer/COOP/COEP.
//!
//! O runtime de verdade (VM de UnrealScript, renderer, audio, input, VFS de
//! pacotes UE2) e implementado nas Phases 04-09 sobre este mesmo projeto
//! (veja docs/adr/ADR-002).

pub mod hud;
pub mod metrics;
pub mod package;
pub mod shapes;
pub mod sizing;
pub mod vfs;
pub mod vm;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod gpu;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// Versao da ABI crua (`extern "C"`) exposta ao loader.
///
/// Mantida para o caminho legado do loader (instancia sem glue wasm-bindgen).
/// A Fase 03 passa a chamar `postal2_start` via glue; o loader novo loga esta
/// versao apenas no caminho legado.
#[no_mangle]
pub extern "C" fn postal2_runtime_version() -> u32 {
    2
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
    fn runtime_version_is_bumped_for_phase_03() {
        assert_eq!(postal2_runtime_version(), 2);
    }
}
