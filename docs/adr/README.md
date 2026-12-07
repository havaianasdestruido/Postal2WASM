# Decisões de Arquitetura (ADRs)

| ADR | Título | Status |
|-----|--------|--------|
| ADR-001 | Caminho escolhido: reimplementar o runtime UE2 nativamente em WASM (descartar emulação x86/v86) | Aceito |
| ADR-002 | Linguagem do runtime: Rust (`wasm32-unknown-unknown` + `wgpu`) | Aceito |
| ADR-003 | Política de assets: empacotados no bundle do site (consequência legal: DMCA → repo removido) | Aceito |
| ADR-004 | Política de sync com o fork `havaianasdestruido/p2unrealscript` | Aceito |
| ADR-005 | Versão alvo: Postal 2 (base = o que o fork cobre); gate de compatibilidade | Aceito |
| ADR-006 | Fallback WebGL2: fora do escopo da Phase 03 (mensagem de erro dentro do canvas) | Aceito |
| ADR-007 | Threads: single-thread na Phase 03; sem SharedArrayBuffer/COOP-COEP (GitHub Pages) | Aceito |
| ADR-008 | Phase 07: áudio Web Audio (modelo puro + worklet), input por `EInputKey` no `PlayerInput`, loop de passo fixo com interpolação | Aceito |
