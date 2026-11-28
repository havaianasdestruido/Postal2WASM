# runtime/

Runtime nativo de Postal 2 para WASM (Rust, alvo `wasm32-unknown-unknown`).

## Entregue na Fase 03 ("hello WebGPU" fullscreen)

- `src/lib.rs` — crate `postal2-runtime`: expõe `postal2_start(debug)`
  (via `wasm-bindgen`) para o glue ESM e mantém a ABI crua
  `postal2_runtime_version` para o caminho legado do loader.
- `src/app.rs` — boot, gestos de fullscreen/Pointer Lock
  (`click`/`keydown`/borda de gamepad → `requestFullscreen()` →
  `fullscreenchange` → Pointer Lock com limite de reentradas), resize
  (`devicePixelRatio` + `ResizeObserver` + `resize` + `matchMedia` de
  resolução), pausa/retoma em `visibilitychange`, loop de
  `requestAnimationFrame`, métricas e publicação de
  `globalThis.__POSTAL2_METRICS__`.
- `src/gpu.rs` — contexto WebGPU (wgpu, backend `webgpu`): adapter/device
  **antes** da surface para que toda falha pré-canvas caia em
  `draw_error_screen` (mensagem desenhada dentro do canvas em 2D, sem
  página extra — ADR-006), pipeline WGSL, triângulo + HUD, tratamento de
  `CurrentSurfaceTexture` (Outdated/Lost/Timeout/…).
- `src/hud.rs` — HUD de debug (dígitos de 7 segmentos) em vértices NDC;
  só é gerado com `?debug` (invisível por padrão).
- `src/metrics.rs` — FPS/tempo de frame (puro, testado no host).
- `src/sizing.rs` — backing store `css × devicePixelRatio` (puro, testado).
- `src/shapes.rs` — triângulo base + rotação no CPU (puro, testado).

Dependências ficam gated em `[target.'cfg(target_arch = "wasm32")']`
(wasm-bindgen 0.2.130, wgpu 30.0.2, web-sys/js-sys 0.3.107,
console_error_panic_hook 0.1.6) — no host `cargo test` roda sem nenhuma
dependência externa. O CI compila com
`cargo build --release --target wasm32-unknown-unknown`, gera o glue com
`wasm-bindgen --target web` e otimiza com `wasm-opt -O3`.

Decisões relacionadas: ADR-002 (Rust + wgpu), ADR-006 (sem fallback
WebGL2 na Fase 03), ADR-007 (single-thread, sem SharedArrayBuffer/COOP/COEP).

## Conteúdo planejado (phases 04–09)

- `src/vm.rs` — VM de bytecode UnrealScript (Phase 05)
- `src/natives.rs` — implementacao dos natives de Core/Engine e pacotes do Postal 2 (Phase 05)
- `src/renderer.rs` — renderer WebGPU via wgpu (Phase 06)
- `src/audio.rs` — Web Audio API (Phase 07)
- `src/input.rs` — Pointer Lock, teclado, mouse, gamepad (Phase 07)
- `src/vfs.rs` — leitura de pacotes UE2 + VFS em camadas (Phase 04, compartilhado com tools)
