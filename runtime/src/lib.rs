//! `postal2-runtime` — esqueleto do runtime nativo de Postal 2 para WASM.
//!
//! Fases 00–01: crate sem dependencias externas que compila para
//! `wasm32-unknown-unknown` e produz o artefato `.wasm` otimizado via `wasm-opt`
//! no pipeline de CI/Pages.
//!
//! O runtime de verdade (VM de UnrealScript, renderer WebGPU via wgpu, audio,
//! input, VFS de pacotes UE2) e implementado nas Phases 03-09 sobre este
//! mesmo projeto (veja docs/adr/ADR-002).

/// Versao minima da ABI de placeholder exposta ao loader JS (Phase 01).
/// Sera substituida pelas exportacoes `wasm-bindgen` na Phase 03.
#[no_mangle]
pub extern "C" fn postal2_runtime_version() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::postal2_runtime_version;

    #[test]
    fn runtime_version_is_positive() {
        assert_eq!(postal2_runtime_version(), 1);
    }
}
