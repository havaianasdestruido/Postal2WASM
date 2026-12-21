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
//!
//! * **Fase 07**: jogabilidade — audio (`Web Audio` + `AudioWorklet`,
//!   `decodeAudioData` de `.uax`/`.ogg`, 3D, reverb por zona, musica com
//!   loop, mixagem por categoria), entrada (Pointer Lock + `movementX/Y`,
//!   binds WASD -> `EInputKey` -> `PlayerInput`, `Keyboard Lock API`),
//!   fisica do `Pawn` (andar/correr/agachar/pular), mira/armas/tiro e o
//!   **loop de tick fixo (30/60 Hz) com render interpolado**.
//!
//! Toda a logica do renderer vive em [`renderer`] em Rust puro (testado no
//! host); a camada `wgpu` fica gated em `wasm32`. O mesmo vale para audio
//! ([`audio`]), entrada ([`input`]), jogador ([`player`]) e relogio
//! ([`game_loop`]) — so as cascas `wasm32` (Web Audio, listeners do DOM,
//! `requestAnimationFrame`) dependem do navegador.
//!
//! O SaveGame persistente entra na Fase 08 e o polimento/performance na 09
//! (veja docs/adr/ADR-002).

pub mod audio;
/// O diretorio se chama `loop` (palavra reservada em Rust); o modulo publico
/// fica em [`game_loop`] para bater com o nome usado em `app.rs`/testes.
#[path = "loop/mod.rs"]
pub mod game_loop;
pub mod hud;
pub mod input;
pub mod metrics;
pub mod package;
pub mod player;
pub mod renderer;
pub mod shapes;
pub mod sizing;
pub mod vfs;
pub mod vm;

#[cfg(target_arch = "wasm32")]
mod app;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[cfg(target_arch = "wasm32")]
thread_local! {
    static PRELOADED_ASSETS: std::cell::RefCell<Vec<(String, Vec<u8>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn postal2_mount_asset(path: &str, bytes: &[u8]) -> Result<(), JsValue> {
    let path = path.trim().replace('\\', "/");
    if path.is_empty() || path.split('/').any(|part| part == "..") {
        return Err(JsValue::from_str("invalid VFS asset path"));
    }
    if bytes.is_empty() {
        return Err(JsValue::from_str("empty VFS asset"));
    }
    PRELOADED_ASSETS.with(|assets| assets.borrow_mut().push((path, bytes.to_vec())));
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn take_preloaded_assets() -> Vec<(String, Vec<u8>)> {
    PRELOADED_ASSETS.with(|assets| std::mem::take(&mut *assets.borrow_mut()))
}

/// Versao da ABI crua (`extern "C"`) exposta ao loader.
///
/// Mantida para o caminho legado do loader (instancia sem glue wasm-bindgen).
/// O loader novo chama `postal2_start` via glue; a versao e logada apenas no
/// caminho legado. Valor = fase entregue (7 = audio + input + tick fixo).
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
    app::start(debug, take_preloaded_assets());
}

#[cfg(test)]
mod tests {
    use super::postal2_runtime_version;

    #[test]
    fn runtime_version_is_bumped_for_phase_07() {
        assert_eq!(postal2_runtime_version(), 7);
    }
}
