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
- contexto WebGPU (wgpu, backend `webgpu`) com adapter/device **antes** da
  surface para que toda falha pré-canvas caia em `draw_error_screen`
  (mensagem desenhada dentro do canvas em 2D, sem página extra — ADR-006);
  na Fase 06 esse contexto passou a ser `src/renderer/gpu.rs`.
- `src/hud.rs` — HUD de debug (dígitos de 7 segmentos) em vértices NDC
  (helper puro da Fase 03, mantido e testado; o HUD da Fase 06 é o
  `Canvas` UE2 do renderer).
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

## Entregue nas Fases 04 e 05 (Pacotes UE2, VFS e Runtime/VM de UnrealScript)

- `src/package/` — parser de `UPackage` UE2 (`BinaryReader`, tabelas de nomes, imports e exports), loaders (`Texture`, `StaticMesh`, `Mesh`/`Animation`, `Sound`, `Music`, `Level`, `Material`/`Shader`/`Combiner`, `Terrain`, `Prefab`) e serializador de pacotes (`build_upackage`).
- `src/vfs.rs` — VFS case-insensitive em camadas (`ModsOpfs` → `SiteAssets` → `SiteScripts`) com deleção por tombstone (`delete`), leitura/escrita textual BOM-aware e manifesto de integridade FNV-1a.
- `src/vm/` — VM completa de UnrealScript 2.x (Phase 05):
  - `object.rs`, `value.rs`, `bytecode.rs` — `UObject`/`UClass`/`UState`/`UFunction`/`UProperty`, GC Mark-and-Sweep, coerções e matemática UE2 (vetores/rotators 65536 URU) e opcodes `EX_*`.
  - `lexer.rs`, `compiler.rs` — compilador de `.uc` e loader de `.usir.json` para bytecode, suportando `defaultproperties` (`Begin Object`), `within`, `replication` (stub SP), `state`/`goto`/`latent`, `delegate`, `foreach` e `new(...)`.
  - `natives.rs` — 100% dos 467 callables `native`/`intrinsic` do fork (`Core`, `Engine`, `FPSGame`, `BaseFX`, `Editor`, `UWeb`) + stubs externos `IpDrv` e `Window` (rastreados em `docs/natives.md` via `scripts/scan_natives.py`).
  - `ini.rs`, `int_loc.rs`, `console.rs`, `savegame.rs`, `exec.rs` — `Postal2.ini`/`User.ini` e `.int` no VFS, `ConsoleCommand()`/`exec`, serialização `.usa` (`SaveGame`/`LoadGame`), `PostInitialize`, `boot_map_headless` e `Tick`.

## Entregue na Fase 06 (renderer WebGPU)

`src/renderer/` separa a lógica (Rust puro, testada no host) da execução em
GPU (`wasm32`):

- `math.rs`, `camera.rs` — vetor/matriz column-major compatível com WGSL,
  câmera UE2 (posição + rotador) e frustum (extração de planos, testes de
  esfera/AABB).
- `bsp.rs` — formato de nível (superfícies, nós, zonas, portais, atores),
  parse/serialize binário, PVS por flood fill e nível de demonstração.
- `lightmap.rs` — atlas por shelf packing, luzes dinâmicas (ponto/spot/
  direcional/ambiente) e uniform de 144 floats (`MAX_DYNAMIC_LIGHTS = 8`).
- `material.rs` — grafo de materiais UE2 (`Texture`, `Combiner`, `Shader`,
  `FinalBlend`, `TexPanner/Rotator/Scaler/Oscillator`, `ColorModifier`,
  `Cubemap`, `ProjectorMaterial`): acumulação de UV e uniform de 32 floats.
- `mesh.rs` — malhas estáticas/esqueletais, skinning (referência CPU igual à
  do shader), amostragem de animação, `AttachToBone` e hook de ragdoll.
- `terrain.rs`, `particles.rs` — terreno por heightmap (normais, 4 camadas) e
  emitters UE2 (gravidade/arrasto, billboards, presets sangue/faísca).
- `sky.rs`, `post.rs` — céu gradiente+sol, corona, fog de zona; bloom, blur de
  dano, tela de morte, substâncias, vinheta, saturação e tonemap.
- `framegraph.rs` — alvos (HDR/depth/bloom/surface) e passes em ordem
  topológica com validação de dependências; `options.rs` — resolução interna,
  FOV, VSync, qualidade, MSAA, bloom, luzes e partículas (INI `[Renderer]` e
  query string). A persistência em OPFS fica para a Fase 09.
- `canvas2d.rs`, `textures.rs` — `Canvas.DrawTile/DrawText/DrawRect` em
  resolução virtual 640×480 com letterbox, fonte bitmap 5×7; decode de
  texturas UE2 (P8/RGBA/BGRA/DXT1/3/5, inclusive em software) e atlas de fonte.
- `input.rs` — mouse look (URU), WASD/setas, sprint, limite de pitch.
- `scene.rs` — montagem da cena (culling por frustum, ordenação opaco/
  transparente, atualização de partículas) e `Scene::demo()`.
- `shaders.rs` — WGSL de `WORLD`/`SCREEN`/`CANVAS` em um módulo testável no
  host: os testes recalculam tamanho/alinhamento de cada `struct` WGSL e
  falham se ele não couber no buffer correspondente.
- `capture.rs` — leitura/análise dos pixels do frame composto (luminância
  média, cores distintas) usada pelos testes de fumaça.
- `gpu.rs` (`wasm32`) — pipelines WGSL (opaco, esqueletal, partículas, céu,
  bloom, composite, canvas) com `DepthMode` explícito por pass, MSAA (1x/4x),
  bind groups com offset dinâmico por item, upload de texturas, execução do
  frame graph e HUD Canvas por cima do composite.

Com `?capture=1` (ou `?offscreen=1`, que dispensa a swapchain) o renderer lê o
frame composto de volta da GPU e publica o resumo em
`globalThis.__POSTAL2_CAPTURE__`; é isso que o workflow
`.github/workflows/webgpu-smoke.yml` usa para garantir, num Chromium headless,
que o jogo realmente desenha (e não só que o loop de frames roda).

Checklist e critérios de aceite: `PHASES.md` (Phase 06).

## Conteúdo planejado (phases 07–09)

- `src/audio.rs` — Web Audio API (Phase 07)
- `src/input.rs` — Pointer Lock, teclado, mouse, gamepad completos (Phase 07;
  `src/renderer/input.rs` já cobre o movimento/mouse look da câmera)
