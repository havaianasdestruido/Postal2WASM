# Renderer WebGPU (Fase 06)

Renderer do runtime nativo de Postal 2 para WASM. A regra de ouro do
desenho: **toda a decisão acontece em Rust puro (testado no host) e a
camada WebGPU só faz upload e submete passes**. Isso permite validar
matemática, layout de uniforms, culling e formato de mapa sem GPU — e sem
navegador no CI.

```
scene.rs ──► Scene (malhas, céu, luzes, post, canvas)
                  │
camera.rs ──► Camera/Frustum ──► cull/sort
                  │
framegraph.rs ──► passes (sky → opaque → transparent → bloom → composite → canvas)
                  │
shaders.rs ──► WGSL (WORLD / SCREEN / CANVAS)
                  │
gpu.rs (wasm32) ──► wgpu 30: pipelines, bind groups, buffers, targets
```

## Módulos puros (`runtime/src/renderer/`)

| Módulo | Conteúdo |
|---|---|
| `math.rs` | `Vec3`/`Mat4` column-major compatível com WGSL, TRS a partir de rotador UE2, projeção right-handed com profundidade em `[0,1]`, matriz de normais. |
| `camera.rs` | Câmera UE2 (posição + rotador em URU), `view`/`proj`, frustum (6 planos) e testes de esfera/AABB; uniform de 64 floats. |
| `bsp.rs` | Nível BSP: superfícies (vértices, índices, material, zona, UV de lightmap, plano), nós, zonas (fog/céu), portais, atores; parse/serialize binário; PVS por flood fill; `BspLevel::demo()`. |
| `lightmap.rs` | Atlas por shelf packing, luzes dinâmicas (ponto/spot/direcional/ambiente), avaliação em CPU e uniform de 144 floats (8 luzes). |
| `material.rs` | Grafo de materiais UE2 (`Texture`, `Combiner`, `Shader`, `FinalBlend`, `TexPanner/Rotator/Scaler/Oscillator`, `ColorModifier`, `Cubemap`, `ProjectorMaterial`) → `CompiledMaterial` (modo, blend, refs, cor, UV acumulada) + uniform de 32 floats. |
| `mesh.rs` | Malhas estáticas e esqueletais, skinning (referência CPU idêntica ao shader), amostragem de animação, `AttachToBone`, gancho de ragdoll (Fase 08). |
| `terrain.rs` | Terreno a partir de heightmap: vértices/normais, `sample_height`, 4 camadas de atlas. |
| `particles.rs` | Emitters UE2: pool de partículas, gravidade/arrasto, billboards e presets (sangue, faísca). |
| `sky.rs` | Céu gradiente + sol, corona (atenuação por distância), fog exponencial por distância/altura, uniform de 24 floats. |
| `post.rs` | Parâmetros de pós-processo (bloom, blur de dano, tela de morte, substâncias, vinheta, saturação, exposição), referências em CPU e uniform de 32 floats. |
| `framegraph.rs` | Alvos (cena HDR `Rgba16Float`, `Depth32Float`, bloom em meia resolução, superfície) e passes com ordem topológica e validação. |
| `canvas2d.rs` | `Canvas.DrawTile/DrawText/DrawRect` em resolução virtual 640×480 com letterbox e fonte bitmap 5×7. |
| `textures.rs` | Decode de texturas UE2 (P8, RGBA8, BGRA8, DXT1/3/5 inclusive em software), fallback xadrez, atlas de fonte. |
| `options.rs` | Resolução interna, FOV, VSync, qualidade (Low/Medium/High/Ultra), MSAA, bloom, luzes, partículas; INI `[Renderer]` e query string. |
| `input.rs` | Mouse look (URU), WASD/setas, sprint e limite de pitch. |
| `scene.rs` | `Scene` (itens de desenho + céu + luzes + post + canvas), `Scene::demo()` e `Scene::from_level()` (BSP → cena, com PVS/zonas/fog), culling e ordenação. |
| `shaders.rs` | Fonte WGSL dos três programas + testes de layout/uniformes/entry points no host. |

## Camada WebGPU (`renderer/gpu.rs`, `wasm32`)

* `WgpuRenderer::init` cria `Instance` → `Adapter` → `Device` **antes** da
  surface, para que qualquer falha pré-canvas caia em `draw_error_screen`
  (mensagem desenhada no canvas 2D; ADR-006).
* Pipelines: `vs_opaque`/`fs_opaque`, `vs_skinned`/`fs_opaque`,
  `vs_particle`/`fs_particle`, `vs_sky`/`fs_sky` (mundo, com depth e MSAA),
  `fs_composite`, `fs_bloom_bright`, `fs_blur_h`, `fs_blur_v` (tela) e
  `vs_canvas`/`fs_canvas` (HUD).
* Bind groups: `0` câmera+ceu, `1` modelo (offset dinâmico), `2` material
  (uniform + albedo + sampler + lightmap + luzes + ossos, offset dinâmico),
  e os grupos de tela/canvas.
* Uniforms por item usam **slots de 256 bytes com offset dinâmico**
  (`set_bind_group(.., &[offset])`): `write_buffer` só chega à GPU no
  submit, então um único bloco compartilhado faria todos os draws usarem o
  último material/model matrix.
* Alvos: cena `Rgba16Float` (com resolve MSAA), `Depth32Float`, bloom A/B em
  meia resolução e a superfície; recriados no resize e quando a resolução
  interna muda.
* Ordem de execução segue `FrameGraph`: céu (sem depth) → opacos (frente
  para trás) → transparentes (trás para frente) → bloom (bright + 2 blurs)
  → composite (bloom, dano, morte, substância, vinheta, saturação, tonemap)
  → canvas HUD por cima.

## Formato binário do nível (`BspLevel`)

Little-endian:

```
bsp_node_count : u32
bsp_surf_count : u32
zone_count     : u16
actor_count    : u32
```

Depois de cada superfície: `vert_count:u32`, `vert[3]:f32 * n`,
`idx_count:u32`, `idx:u32 * n`, `material_ref:i32`, `zone_index:u32`,
`lm_count:u32`, `lm_uv[2]:f32 * n`. Nós: `plane[4]:f32`, `front:i32`,
`back:i32`, `surf_count:u32`, `surf:u32 * n`. Zonas: nome (u16 len + bytes),
`fog_color[3]:f32`, `fog_density:f32`, `fog_height:f32`, `is_sky:u8`.
Portais: `zone_a:u16`, `zone_b:u16`, `surf_index:u32`. Atores: nome de classe
(u16 len + bytes), `position[3]:f32`, `rotation[3]:i32`, `scale[3]:f32`.

## Uniforms (layout validado por teste)

| Uniform | Floats | Bytes | Buffer |
|---|---|---|---|
| Câmera | 64 | 256 | 256 B |
| Céu | 24 | 96 | 96 B |
| Modelo (matriz + normal) | 32 | 128 | slot 256 B (offset dinâmico) |
| Material | 32 | 128 | slot 256 B (offset dinâmico) |
| Luzes | 144 | 576 | 576 B |
| Ossos | 1024 | 4096 | 4096 B |
| Pós-processo | 32 | 128 | 128 B |

`renderer/shaders.rs` recalcula tamanho/alinhamento dos `struct` WGSL
(vec3 = 16 B, mat4 = 64 B, `array<T, N>` com stride alinhado a 16) e falha o
`cargo test` se o struct crescer além do buffer correspondente — foi assim
que `Light`, `MaterialUniforms` e `PostUniforms` foram corrigidos.

## Opções

Precedência: defaults → preset de qualidade → chaves explícitas. Lidas da
query string no boot:

```
?quality=low|medium|high|ultra
?fov=60..120
?res=0.5..2.0          (escala da resolução interna; >1 = supersampling)
?msaa=1|4            (o WebGPU so garante 1 e 4 amostras; 2/8 caem para 1/4)
?bloom=0|1
?vsync=0|1
?lights=0..8
?particles=0.25..2.0
?debug                 (HUD de FPS/posição e logs)
```

`RenderOptions::to_ini`/`from_ini` já cobrem a seção `[Renderer]` do
`Postal2.ini`; a persistência em OPFS/`localStorage` é da Fase 09.

### Leitura de pixels (`?capture=1` e `?offscreen=1`)

Instrumentação usada pelo CI para provar que o renderer desenhou de verdade
(e não só que o loop de frames roda):

* `?capture=1` — a passada de composição vai para uma textura própria,
  copiada para um buffer e resumida em `globalThis.__POSTAL2_CAPTURE__`
  (`width`, `height`, `meanLuma`, `distinctColors`, `litPercent`,
  `samples`, `rendered`). O estado da leitura aparece em
  `__POSTAL2_METRICS__.capture` (`off`/`requested`/`pending`/`done`/`failed`).
* `?offscreen=1` — além da captura, **não usa a swapchain**: composição e HUD
  vão direto para a textura de captura. É o modo usado pelo smoke test, porque
  em Chromium headless com SwiftShader `get_current_texture`+`present` derruba
  o device (`destroyed: Device was destroyed.`) — limitação do ambiente, não
  do renderer.

A análise dos pixels é Rust puro (`renderer/capture.rs`, testada no host):
luminância média com 4 bits por canal e passo de amostragem limitado a ~16k
pixels. `capture::looks_rendered` é o critério "não está em preto".

O workflow `.github/workflows/webgpu-smoke.yml` valida o WGSL com o naga e
roda o jogo num Chromium headless em quatro configurações (padrão, com
resize, `quality=low` e supersampling 2x), exigindo imagem não-preta em
todas.

## Notas de implementação que custaram bugs reais

* **Depth é do pass, não só do pipeline.** A passada do mundo tem depth
  buffer, então *todo* pipeline usado nela precisa declarar
  `depth_stencil`; o pipeline do céu (que antes não declarava) invalidava o
  command buffer inteiro — nenhum draw rodava e o canvas ficava preto.
  `DepthMode::{None, Write, ReadOnly}` deixa a combinação explícita.
* **Bind group com offset dinâmico precisa de `size`.** Sem
  `BufferBinding::size` o range vai até o fim do buffer e qualquer offset
  dinâmico > 0 sai dos limites.
* **Uma textura não pode ser lida e escrita na mesma pass.** O bright pass do
  bloom lia `bloom-a` enquanto escrevia nela, e os blurs ligavam o alvo no
  slot secundário do bind group; ambos invalidavam o frame.
* **A `wgpu::Instance` precisa viver tanto quanto o renderer** (no backend
  web ela é dona do contexto do canvas).

## Limites desta fase

* A cena é montada a partir de `BspLevel`/`Scene`; transformar os `.unr`
  reais em `BspLevel` (modelos UE2 com `FVertices`/`FPolys`, lightmaps
  assados) depende do parser completo de `UModel`, que entra junto com os
  assets na Fase 08/10. `Scene::demo()` exercita exatamente o mesmo caminho
  de desenho (BSP + lightmap + zonas + portais + atores + partículas + céu +
  post + Canvas).
* Texturas de pacote já são decodificadas (`textures.rs`), mas o upload por
  referência usa um fallback procedural até o VFS popular os objetos.
* Ragdoll é apenas o gancho (`mesh.rs`); a física entra na Fase 08.
