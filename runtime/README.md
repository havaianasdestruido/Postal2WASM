# runtime/

Runtime nativo de Postal 2 para WASM (Rust, alvo `wasm32-unknown-unknown`).

Conteúdo planejado (preenchido nas fases 03–09):

- `src/vm.rs` — VM de bytecode UnrealScript (Phase 05)
- `src/natives.rs` — implementacao dos natives de Core/Engine e pacotes do Postal 2 (Phase 05)
- `src/renderer.rs` — renderer WebGPU via wgpu (Phase 06)
- `src/audio.rs` — Web Audio API (Phase 07)
- `src/input.rs` — Pointer Lock, teclado, mouse, gamepad (Phase 07)
- `src/vfs.rs` — leitura de pacotes UE2 + VFS em camadas (Phase 04, compartilhado com tools)

Fase 00: apenas `Cargo.toml` + `src/lib.rs` placeholder, sem dependencias,
para que `cargo build --release --target wasm32-unknown-unknown` compile sem rede.
