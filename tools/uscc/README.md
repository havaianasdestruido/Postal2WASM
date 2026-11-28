# tools/uscc/

Compilador de UnrealScript 2.x. Roda no CI (Phase 02), não no navegador.

Entrada: `Classes/*.uc` do fork `havaianasdestruido/p2unrealscript` (mais `.int`, `.ini` e diretivas `#exec`).
Saída: pacotes `.u` no formato de export de pacote UE2, consumidos pelo runtime WASM (Phase 05).

Fase 00: apenas `Cargo.toml` + `src/main.rs` placeholder. Implementacao completa na Phase 02.
