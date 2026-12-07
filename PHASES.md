# PHASES.md — Postal 2 → WASM (nativo, estático, fullscreen)

> Fonte dos scripts: <https://github.com/havaianasdestruido/p2unrealscript> (fork de `Kizoky/p2unrealscript`)
> Destino: site estático no GitHub Pages, publicado **só** via GitHub Actions. O site contém **apenas o jogo em 100% fullscreen**.

---

## 0. Fatos que moldam o plano

1. **O fork contém só UnrealScript (`.uc`)**, não o motor. As pastas `Core/`, `Engine/`, `Editor/` etc. são *declarações* de classes cujas funções `native` vivem em C++ no motor Unreal Engine 2 (fechado). Portanto, "port nativo para WASM" significa **reimplementar o runtime do UE2** (VM de UnrealScript + natives + renderer + áudio + input) em Rust/C++ → WASM.
2. **Os assets do jogo vão empacotados com o site.** Pacotes (`.utx`, `.usx`, `.uax`, `.ukx`, `.unr`, `.ogg`, etc.) são servidos pelo próprio deploy e **o jogador não precisa ter nem fornecer nenhuma cópia do Postal 2** (ver Phase 04). Consequência: o repo/Pages passa a distribuir conteúdo da Running With Scissors — se houver DMCA, o repo é removido do GitHub (ver *Jurídico e DMCA*).
3. **Fullscreen exige gesto do usuário.** O navegador bloqueia fullscreen/pointer lock automáticos. A "tela de entrada" é o próprio canvas: qualquer clique/tecla/botão de controle entra em fullscreen.
4. **Sincronia com o fork:** nenhum código de script é copiado para este repo. O CI sempre faz checkout do fork, compila e publica.

## Visão geral

| Fase | Nome | Resultado |
|---|---|---|
| 00 | Fundação e decisões | Repo, licenças, arquitetura, ADRs |
| 01 | CI + Pages + sync com o fork | Deploy automático a cada push no fork |
| 02 | Compilador de UnrealScript (CI) | `.uc` do fork → `.u` compilados |
| 03 | Toolchain WASM + hello WebGPU | Canvas fullscreen rodando WASM |
| 04 | Pacotes Unreal + VFS + assets embarcados | Lê `.u/.utx/.usx/.uax/.unr` do site, cacheados em OPFS |
| 05 | Runtime UnrealScript (VM) | Executa bytecode e natives de Core/Engine |
| 06 | Renderer WebGPU | Mapas, meshes, materiais, luz, efeitos |
| 07 | Áudio + input base + loop do jogo | WASD+mouse, som, tick estável |
| 08 | Jogo jogável | Menu → mapa → gameplay completo |
| 09 | Persistência + gamepad | Opções, keybinds, saves, mods, controles |
| 10 | **Port nativo 100%** | Definition of Done completa |

---

## PHASE 00 — Fundação e decisões

**Objetivo:** fechar o escopo e a arquitetura antes de escrever código.

- [x] Criar repo `postal2-wasm` (público) com `docs/adr/` para decisões.
- [x] ADR-001: **Caminho escolhido = reimplementar runtime UE2 nativamente em WASM** (descartar emulação x86/v86: não é "nativo" e é lenta).
- [x] ADR-002: linguagem do runtime — **Rust (`wasm32-unknown-unknown` + `wgpu`)** *ou* C++ (Emscripten). Recomendado: Rust + wgpu (WebGPU nativo, binários menores, `wasm-bindgen`/`web-sys` para APIs do navegador).
- [x] ADR-003: política de assets — **assets empacotados no bundle do site** (nenhuma cópia do jogo exigida do jogador). Registrar explicitamente a consequência legal: se houver DMCA, o repo é removido do GitHub.
- [x] ADR-004: política de sync com o fork (Phase 01).
- [x] ADR-005: versão alvo — Postal 2 (UE 2.x, Share the Pain/Apocalypse Weekend/Paradise Lost: decidir o que entra; base = o que o fork cobre).
- [x] Layout do repo:
  ```
  /runtime/        # Rust: engine, VM, renderer, áudio, input (→ WASM)
  /tools/uscc/     # compilador UnrealScript (roda no CI)
  /web/            # index.html mínimo + loader JS (sem UI de site)
  /scripts/        # CI helpers
  /.github/workflows/
  /docs/adr/
  ```
- [x] Definir "gate de compatibilidade": mapas e sons originais devem carregar com os `.u` compilados do fork.

**Aceite:** ADRs 001–005 commitados; repo com estrutura vazia mas buildável.

---

## PHASE 01 — CI, GitHub Pages e sync com o fork

**Objetivo:** todo push no fork vira um deploy novo, sem intervenção manual.

- [x] Workflow `build-deploy.yml` no repo WASM, com gatilhos:
  - `repository_dispatch` (tipo `p2script-updated`) — disparado pelo fork;
  - `schedule` (cron, ex.: a cada 6 h) — rede de segurança;
  - `workflow_dispatch` e `push` no próprio repo.
- [x] Passo de checkout do fork:
  ```yaml
  - uses: actions/checkout@v4
    with:
      repository: havaianasdestruido/p2unrealscript
      ref: master
      path: p2script
  ```
- [ ] Workflow `notify-wasm.yml` **no fork** (`on: push` em `master`) que envia `repository_dispatch` ao repo WASM usando fine-grained PAT (`secrets.WASM_DISPATCH_TOKEN`, permissão só de *Contents: write* / dispatch no repo WASM).
- [x] Gravar SHA do fork usado no build em `build-info.json` (visível só em debug/console, não na UI).
- [x] Deploy com `actions/upload-pages-artifact` + `actions/deploy-pages` (Pages source = GitHub Actions).
- [x] Cache: `actions/cache` para toolchain Rust, `wasm-opt` e artefatos de compilação dos scripts (chave = hash do fork).
- [x] Arquivos com **hash no nome** + `service worker` com estratégia *stale-while-revalidate* para que o jogador receba a versão nova após o deploy.
- [x] `index.html` mínimo: `<canvas>` 100vw × 100vh, `margin:0`, `overflow:hidden`, **sem** título visível, header, footer, links ou texto.

**Aceite:** editar um `.uc` no fork → em minutos o Pages publica nova versão; `build-info.json` mostra o novo SHA.

---

## PHASE 02 — Compilador de UnrealScript no CI

**Status (2026-11-28): caminho IR implementado; sem comparação com exports desktop como gate.** `tools/uscc` inventaria os pacotes, classes e fontes `.uc`, deriva uma ordem de dependência pela herança e gera IR versionada `.usir.json` por pacote, preservando fonte/tokens, declarações e referências `#exec`. O workflow testa o compilador, valida que cada fonte aparece exatamente uma vez no IR e publica relatório de diagnósticos recuperáveis. Esta é a alternativa de IR própria prevista abaixo — não geração de pacote binário UE2. A comparação de exports originais é opcional e não bloqueia este objetivo; veja `tools/uscc/README.md` para pesquisa pública de gramáticas/compiladores e limites.

**Objetivo:** transformar os `.uc` do fork em IR própria consumível pelo runtime futuro (Phase 05), mantendo o `.uc` como fonte da verdade.

- [x] Inventariar o fork: ordem derivada das dependências de herança, arquivos `Classes/*.uc`, `.int`, `.ini` e contagem de `#exec` (em `compile-report.json`).
- [x] Implementar `uscc` (Rust): lexer, extração de classes/superclasses e inventário das declarações `defaultproperties`, `replication`, `states` e `native`; fonte e tokens completos são preservados no IR. **Limite explícito:** ainda não é parser semântico completo de UnrealScript 2.x.
- [ ] Geração de bytecode compatível com o formato de pacote UE2 (tokens `EX_*`), tabela de nomes/imports/exports; fica fora do caminho de IR próprio e só será necessária se o runtime exigir `.u` binário.
- [x] Tratar `#exec`: registrar linha, comando e atributos como referências; não embutir assets.
- [x] Alternativa/fallback documentada: gerar IR próprio por pacote com fonte/tokens serializados, mantendo o `.uc` como fonte da verdade para a Phase 05.
- [x] Suite de cobertura: verificar que 100% das fontes `.uc` do checkout constam uma vez no inventário e no IR. Comparação com exports dos `.u` desktop é diagnóstico de compatibilidade opcional, não requisito de conclusão do pipeline de IR.
- [x] Integrar `uscc` ao workflow; falhas fatais (encoding, léxico, cabeçalho, símbolos duplicados no pacote, ciclo de dependência) quebram o build e incluem caminho/linha. Recuperações estruturais são mantidas como diagnósticos explícitos, não descartadas.

**Aceite do caminho IR:** CI produz IR para todas as classes/fontes do fork, registra diretivas e diagnósticos, e bloqueia erros fatais do compilador. O IR não é pacote UE2 e não implica compatibilidade binária; validação do runtime é Phase 05. Comparar exports desktop não bloqueia esta fase.

---

## PHASE 03 — Toolchain WASM + "hello WebGPU" fullscreen

**Objetivo:** esqueleto do runtime rodando no navegador.

- [x] Crate `runtime` com `wasm-bindgen`, `wgpu` (backend WebGPU), `web-sys`.
- [x] Build no CI: `cargo build --release --target wasm32-unknown-unknown` + `wasm-bindgen` + `wasm-opt -O3`.
- [x] Fullscreen: entrar no primeiro gesto (clique/tecla/botão de gamepad) com `requestFullscreen()`; `Pointer Lock` em seguida; reentrar ao perder (`fullscreenchange`).
- [x] Redimensionamento correto (`devicePixelRatio`, `ResizeObserver`), `visibilitychange` (pausar).
- [x] Triângulo/quad com WebGPU; detecção de WebGPU ausente → **mensagem dentro do canvas** (sem página extra) + fallback WebGL2 *opcional* (decisão em ADR).
- [x] Threads: avaliar `SharedArrayBuffer` + Web Workers (exige COOP/COEP; GitHub Pages **não** permite headers custom → usar service worker `coi-serviceworker` ou desenhar para single-thread + workers sem SAB). Registrar em ADR.
- [x] Métricas: FPS/frame time via `?debug` (invisível por padrão).

**Aceite:** abrir a URL → fullscreen 100% com render WebGPU a 60 fps, **sem nenhum pedido de arquivos ao usuário**.

---

## PHASE 04 — Pacotes Unreal, VFS e assets empacotados

**Objetivo:** ler o formato de pacotes UE2 e servir os assets **já embarcados no site**, sem pedir nada ao usuário.

- [x] Parser de `UPackage` (header, name/import/export tables, versão de licença, compressão).
- [x] Loaders de objetos: `Texture` (DXT/P8/RGBA), `StaticMesh`, `Mesh`/`Animation` (`.ukx`), `Sound` (`.uax`), `Music`, `Level` (`.unr`: BSP, actors, zones), `Material`/`Shader`/`Combiner`, `Terrain`, `Prefab`.
- [x] **VFS** em camadas: `[mods (OPFS)] → [assets embarcados do site] → [scripts compilados do site]`.
- [x] **Assets empacotados no deploy:** os pacotes originais são versionados/fornecidos ao build e publicados como parte do artefato do Pages (com hash no nome). **Não existe tela de seleção de pasta, nem `showDirectoryPicker()`, nem seletor de arquivos** — o jogo começa a partir dos próprios assets.
- [x] Estratégia de entrega: assets **não** entram inline no WASM; são buscados por `fetch` do mesmo origin, com cache HTTP + `service worker` (Phase 01) para que a primeira carga baixe e as seguintes saiam do cache.
- [x] Cache local em **OPFS/`CacheStorage`** com barra de progresso desenhada no canvas **apenas** na primeira visita (download do site, não importação do usuário); reabrir não baixa de novo.
- [x] Validação de integridade do pacote publicado (tamanhos/hashes) para detectar artefato corrompido no deploy e falhar cedo com erro *dentro do canvas*.
- [x] Streaming/lazy load de pacotes grandes; `Worker` dedicado para I/O e descompressão.
- [x] Cota: `navigator.storage.persist()` e `estimate()`.
- [x] **Jurídico:** registrar em `docs/` a origem dos assets empacotados, o aviso de que a distribuição é da Running With Scissors e o procedimento de remoção do repo em caso de DMCA (ver *Jurídico e DMCA*).

**Aceite:** abrir a URL numa máquina limpa (navegador sem dados anteriores) carrega o jogo direto dos assets embarcados, abre qualquer `.unr` e lista seus objetos, **sem nenhuma interação do usuário além do gesto de fullscreen**; reabrir o site não rebaixa os pacotes.

---

## PHASE 05 — Runtime de UnrealScript (VM)

**Objetivo:** executar a lógica do jogo vinda dos scripts do fork.

- [x] Modelo de objetos: `UObject/UClass/UState/UFunction/UProperty`, GC, `defaultproperties`, herança, `config` (INI), `localized` (`.int`).
- [x] VM de bytecode: chamadas, `state`/`goto`/`latent`, `replication` (stub para single-player), `delegate`, `iterator`, `foreach`, `Spawn`/`Destroy`, timers, `Tick`.
- [x] **Natives:** implementar o que `Core`/`Engine`/`Fire`/`IpDrv`(stub)/`Window`/`UWindow` e pacotes do Postal 2 declaram como `native` — gerar a lista automaticamente varrendo os `.uc` do fork (`native`/`intrinsic`) e acompanhar cobertura em `docs/natives.md`.
- [x] Serialização: `SaveGame`/`LoadGame` compatível com o formato do jogo (Phase 09 consome).
- [x] Console/`exec` commands, `ConsoleCommand()` e INIs (`Postal2.ini`, `User.ini`) lidos/gravados no VFS.
- [x] Testes: executar `PostInitialize`, `GameInfo.InitGame`, `PlayerController` básico em modo headless.

**Aceite:** relatório de cobertura de natives com 100% das chamadas alcançáveis em single-player implementadas; boot headless de um mapa sem exceções de script.

---

## PHASE 06 — Renderer WebGPU

**Objetivo:** visual fiel ao jogo original.

- [x] Pipeline base: frame graph, bind groups, buffers, depth, MSAA opcional.
- [x] **BSP** (superfícies, zonas, portais/visibilidade), **lightmaps**, luzes dinâmicas, fog de zona.
- [x] **Static meshes**, **skeletal meshes** (skinning em GPU), animações, `AttachToBone`, ragdoll hook (Phase 08).
- [x] **Materiais UE2:** `Texture`, `Combiner`, `Shader`, `FinalBlend`, `TexPanner/Rotator/Scaler/Oscillator`, `ColorModifier`, `Cubemap`, `ProjectorMaterial`.
- [x] **Terrain**, **Emitters/partículas**, sprites, decals/projectors (sangue!), corona, skybox/zonas de céu.
- [x] Pós-processo: bloom/blur de dano, tela de morte, efeitos de substâncias (cenas do Postal 2).
- [x] Shaders **WGSL** (traduzir fixed-function do UE2 para WGSL).
- [x] HUD/canvas 2D: `Canvas.DrawTile/DrawText`, fontes UE2, escala por resolução/aspect ratio.
- [x] Opções: resolução interna, FOV, VSync, qualidade (persistidas na Phase 09).

**Entregue:** `runtime/src/renderer/` — módulos puros testados no host
(`math`, `camera`, `bsp`, `lightmap`, `material`, `mesh`, `terrain`,
`particles`, `sky`, `post`, `framegraph`, `canvas2d`, `textures`, `options`,
`input`, `scene`) + camada `renderer/gpu.rs` (wgpu 30: pipelines WORLD/
SCREEN/CANVAS, depth `Depth32Float`, MSAA configurável, bind groups por
material, atlas de lightmap, upload de texturas P8/RGBA/BGRA/DXT, passes do
frame graph, HUD Canvas). A cena de demonstração (`Scene::demo`) percorre o
mesmo caminho de desenho do jogo (sala BSP com lightmap, caixa estática,
malha esqueletal com skinning/animação, terreno, partículas de sangue, céu com
corona, luzes dinâmicas, pós-processamento e HUD). Opções em `[Renderer]` do
INI e na query string (`?quality=low&fov=100&msaa=2&res=0.75`); a persistência
em OPFS fica para a Phase 09.

**Aceite:** mapa inicial renderiza com paridade visual aceitável vs. original; ≥ 60 fps em GPU integrada moderna em 1080p.

---

## PHASE 07 — Áudio, input base e loop do jogo

**Objetivo:** jogo "sentível" com teclado e mouse.

- [x] **Áudio:** Web Audio API (+ `AudioWorklet`): decodificar `.uax`/`.ogg`, 3D posicional, reverb por zona, música (`.ogg`) com loop, mixagem por categoria (SFX/Voz/Música).
- [x] **Input:** Pointer Lock + `mousemove` bruto (`movementX/Y`, `unadjustedMovement`), sensibilidade, inverter Y.
- [x] **WASD por padrão** (`W/A/S/D` mover, `Espaço` pular, `Shift` correr/andar, `Ctrl` agachar, `E` usar, `R` recarregar, mouse para mirar/atirar, roda para trocar arma, `Esc` menu) — traduzido para `EInputKey` do UE2 e injetado no `PlayerInput`.
- [x] Layout independente de idioma: usar `KeyboardEvent.code` (posição física) — WASD funciona em AZERTY/ABNT2.
- [x] Loop fixo de simulação (tick a 30/60 Hz) + render com interpolação; `requestAnimationFrame`; tempo de jogo robusto a aba em segundo plano.
- [x] Captura de teclas do navegador (`Tab`, `F5`, `Ctrl+W` não são bloqueáveis; documentar) e `Keyboard Lock API` quando disponível em fullscreen.

**Aceite:** andar, pular, mirar e atirar num mapa com som, sem dessincronia de tick.

**Implementação (`runtime/src/`):**

| módulo | o que faz |
|---|---|
| `audio/mod.rs` | mixer puro: categorias (SFX/Voz/Música/Ambiente/UI), pools com prioridade, atenuação 3D (`DistanceModel`), pan, oclusão, reverb por zona (I3DL2 de `ZoneInfo.ZoneEffect`), música com fade/loop, `MixSnapshot`. |
| `audio/decode.rs` | payload de `Sound` do UE2 (header WAVE de 16 bytes, PCM8/16, RIFF, OggS, MP3/ID3), `ESoundSlot` (0–8) → raio/prioridade/categoria, catálogo nome→asset do VFS. |
| `audio/webaudio.rs` (`wasm32`) | grafo Web Audio: `master → categoria → (panner → gain)` + `ConvolverNode` por zona + `AudioWorkletNode` (`postal2-mixer`) que mede o pico e publica em `globalThis.__POSTAL2_AUDIO__`. |
| `input/keys.rs` | tabela `EInputKey` completa (254 entradas, ordem de `Interactions.uc`) e `KeyboardEvent.code` ↔ `IK_*`. |
| `input/mod.rs` | `UserBindings` (`[Engine.Input]` do `User.ini` + defaults), `RawInput`, `translate_frame` → eixos `aBaseY`/`aStrafe`/`aMouseX/Y` e execs de borda, `MouseConfig` (sensibilidade + inverter Y). |
| `vm/input_bridge.rs` | escreve os eixos no `PlayerInput` real do `PlayerController`, dispara `exec` (`Jump`/`Fire`/`Use`/…), carrega/regrava `[Engine.Input]` no `User.ini`. |
| `vm/audio_natives.rs` | `PlaySound`, `PlayOwnedSound`, `PlayFlashbangSound`, `GetSoundDuration`, `PlayMusic`, `PlayMusicAttenuate`, `StopMusic`, `StopAllMusic` ligados ao mixer. |
| `player.rs` | física do jogador com as constantes do `Pawn` (GroundSpeed/AccelRate/JumpZ/AirControl/CollisionRadius), colisão AABB com degraus/teto/inclinação, gravidade do `LevelInfo`, agachar, *bob*. |
| `player_camera.rs` | ponte física → câmera do renderer (posição dos olhos, interpolação, recuo). |
| `loop_timing.rs` | `FixedStep` a 30/60/120 Hz (`MAX_FRAME_DT` 0.25 s, `MAX_STEPS_PER_FRAME` 8), `alpha()` para interpolação, `GameClock` com pausa. |
| `browser_input.rs` (`wasm32`) | listeners de `keydown`/`keyup`/`mousemove`/`wheel`/`blur`, Pointer Lock com `unadjustedMovement`, `navigator.keyboard.lock()` em fullscreen, `preventDefault` seletivo. |

**Teclas não bloqueáveis (documentado e reportado no console com `?debug`):**
`Ctrl+W`/`Ctrl+T`/`Ctrl+N`/`Ctrl+Tab` (o navegador fecha/abre abas antes do
`keydown`), `F5`/`Ctrl+R` (recarrega), `Alt+Tab`/`Meta`/`F11` (sistema
operacional). `Esc` chega ao jogo mas também sai do fullscreen; `Tab` é
capturada pelo `preventDefault` fora de fullscreen e pela Keyboard Lock
(Chrome/Edge) quando o lock está ativo.

**Verificação:** `cargo test --lib --tests` (280 testes unitários + 4 da Fase 05
no fork real + 13 de integração da Fase 07 em `runtime/tests/phase07_audio_input_loop.rs`),
que exercitam WASD→`PlayerInput` na VM do fork, 3D/reverb/música no mixer,
colisão, pulo, tiro, loop fixo a 144 fps e aba em segundo plano.

---

## PHASE 08 — Jogo jogável de ponta a ponta

**Objetivo:** do menu ao fim de um dia de jogo.

- [ ] Shell/UWindow: menu principal, opções, carregar/salvar, créditos funcionando sobre o renderer 2D.
- [ ] Transição de mapas (`ClientTravel`/`Level change`), carregamento com tela do jogo.
- [ ] IA (`AIPack`, `People`, `BasePeople`, `AWPawns`), navegação (`NavigationPoint`/pathnodes), percepção, diálogos.
- [ ] Armas/inventário (`Inventory`, `AWInventory`, `AWPStuff*`), projéteis, gás, fogo, mijo, gatos, etc.
- [ ] Física: `Karma`/ragdoll (reimplementar com um motor WASM leve — ex.: Rapier) ou fallback documentado; colisão de movimento, escadas, água, fogo.
- [ ] Cutscenes/Matinee (`InterpolationPoint`), vídeo/intro se aplicável.
- [ ] Missões (Segunda a Domingo), economia, lojas, cheats do jogo.
- [ ] Testes de regressão automatizados no CI: **headless smoke test** (Playwright + Chromium com WebGPU/SwiftShader) que carrega mapa de teste e valida N frames sem erro.

**Aceite:** completar a Segunda-feira sem crashes nem soft-locks; todas as classes do fork usadas na campanha exercitadas.

---

## PHASE 09 — Persistência e gamepad

**Objetivo:** nada se perde ao fechar a aba; controles completos.

### Persistência (OPFS/IndexedDB)
- [ ] **Opções do menu** (vídeo, áudio, jogo, mouse, idioma) → gravadas em `Postal2.ini`/`User.ini` virtuais no OPFS, aplicadas no boot.
- [ ] **Keybinds** (teclado/mouse/gamepad) → persistidos por perfil; migração de versão.
- [ ] **Saves** (slots + autosave) → OPFS; exportar/importar `.zip` via atalho **dentro do jogo** (sem UI de site).
- [ ] **Mods:** pasta `Mods/` no OPFS (importável por seletor/arrastar-e-soltar *no canvas*); ordem de carga, ativar/desativar no menu do jogo; suporte a `.u/.utx/.usx/.uax/.unr/.int/.ini`; **mods sobrescrevem** o VFS na camada superior; checagem de compatibilidade e fallback seguro se um mod quebrar o boot (modo seguro).
- [ ] `navigator.storage.persist()`; versão de esquema de armazenamento + migrações; "Resetar dados" só pelo menu do jogo.

### Gamepad
- [ ] Gamepad API com mapeamento **standard**; detecção de **Xbox** vs **PlayStation** (DualShock 4/DualSense) por `id`/`vendor`.
- [ ] **Presets mudáveis:** `Xbox` e `PlayStation`, trocáveis no menu (glifos/nomes dos botões mudam: A/B/X/Y ↔ ✕/○/□/△, LB/RB ↔ L1/R1, LT/RT ↔ L2/R2). Padrão = auto-detectado; escolha do jogador persiste.
- [ ] Sticks com deadzone configurável, curvas de resposta, sensibilidade separada; gatilhos analógicos; D-Pad; touchpad do DualSense (opcional).
- [ ] **Rumble** (`vibrationActuator`), quando suportado.
- [ ] Mapeamento padrão: LS mover, RS mirar, RT atirar, LT mirar/secundário, A/✕ pular, B/○ agachar, X/□ usar/recarregar, Y/△ trocar arma, bumpers, Start = menu.
- [ ] **Rebind completo** de botões, sem conflitos, persistido por preset.
- [ ] Navegação de menu por gamepad (D-Pad/stick + confirmar/voltar).
- [ ] Reconexão a quente, múltiplos controles (usar o primeiro ativo), alternância automática teclado ↔ controle.

**Aceite:** fechar e reabrir o navegador preserva opções, keybinds, saves e mods; jogar uma fase inteira só com controle Xbox e outra só com PlayStation.

---

## PHASE 10 — Port nativo 100% (Definition of Done)

**Objetivo:** o jogo completo, nativamente em WASM, estável e atualizado automaticamente a partir do fork.

### Checklist final
- [x] **100% nativo WASM:** nenhum emulador de CPU, nenhum binário original do motor; apenas runtime próprio + scripts do fork compilados no CI.
- [ ] **Sync:** qualquer commit em `havaianasdestruido/p2unrealscript` (`master`) é refletido no site automaticamente (Phase 01); build quebra visivelmente se o script não compilar.
- [x] **Site = só o jogo:** nenhuma página, texto, menu, rodapé ou link; canvas em 100% da tela, fullscreen no primeiro gesto.
- [x] **WebGPU** como renderer principal, com tela de erro *dentro do canvas* se indisponível.
- [ ] **WASD + mouse** completos e rebindáveis.
- [ ] **Gamepad** Xbox e PlayStation, **presets alternáveis**, rebind, rumble, navegação de menu.
- [ ] **Persistência:** mods, opções do menu, keybinds, saves, preset de controle — tudo no OPFS, com migração de versão.
- [ ] **Campanha completa** jogável (Segunda → Domingo) + expansões decididas na ADR-005.
- [ ] **Desempenho:** ≥ 60 fps em 1080p (GPU integrada recente), tempo de boot < 10 s após primeira visita (pacotes já em cache), tamanho do WASM otimizado (`wasm-opt`, brotli pelo Pages).
- [ ] **Estabilidade:** smoke tests Playwright no CI em Chromium (WebGPU); matriz manual Chrome/Edge/Firefox/Safari documentada.
- [ ] **Acessibilidade e robustez:** `prefers-reduced-motion`/legendas se o jogo tiver, recuperação de contexto perdido da GPU, aba em segundo plano pausa.
- [ ] **Jurídico:** README com aviso de que os assets do jogo **são empacotados e distribuídos** pelo site (© Running With Scissors, uso sem licença), créditos à Running With Scissors e ao upstream `Kizoky/p2unrealscript`, e nota de que, **em caso de DMCA, o repo é removido do GitHub** sem aviso prévio (procedimento em *Jurídico e DMCA*).
- [ ] **Release:** tag `v1.0.0`, changelog gerado do histórico do fork + repo WASM.

**Aceite final:** abrir a URL em máquina limpa → o jogo carrega os assets empacotados sozinho (nenhuma cópia do Postal 2 pedida ao usuário) → clique → fullscreen → jogar a campanha com teclado/mouse **ou** controle Xbox/PlayStation; fechar e reabrir mantém tudo; um commit novo no fork aparece no jogo sem intervenção.

---

## Riscos principais

| Risco | Impacto | Mitigação |
|---|---|---|
| UE2 é fechado; natives precisam ser reimplementadas | Muito alto | Cobertura de natives guiada por varredura automática do fork (Phase 05) |
| Compatibilidade entre `.u` recompilados e mapas/assets originais | Alto | Gate de compatibilidade na Phase 02; fallback IR |
| Física Karma/ragdoll | Médio | Rapier/WASM ou fallback simplificado |
| GitHub Pages sem headers COOP/COEP | Médio | Single-thread por padrão; service worker se SAB for necessário |
| WebGPU não disponível em todos os navegadores | Médio | Mensagem no canvas + fallback WebGL2 opcional (ADR) |
| Direitos sobre assets | Alto | Assets empacotados no site (decisão consciente); sem licença da RWS → **takedown DMCA remove o repo do GitHub**. Mitigação: aceitar o risco, manter cópia local do código-fonte para não perder o trabalho |
| Tamanho do deploy com assets | Médio | Pacotes grandes no Pages (limite ~1 GB/artefato): comprimir, split/lazy load e cache no cliente |

---

## Jurídico e DMCA

- **Assets empacotados:** os pacotes originais do Postal 2 são distribuídos junto com o site. **Não é necessário pedir ao usuário nenhuma cópia do jogo** — nem pasta, nem arquivo, nem upload.
- **Sem licença:** a distribuição é feita sem autorização da Running With Scissors. O projeto reconhece que isso é uma violação de direitos autorais, não um uso permitido.
- **Em caso de DMCA / takedown:** o repo **é removido do GitHub**. Isso é aceito como consequência esperada e não será contestado com counter-notice.
  - O deploy do Pages cai junto (o site fica offline).
  - Manter sempre um clone local do código-fonte (`runtime/`, `tools/`, `web/`, `docs/`) para que o trabalho sobreviva à remoção.
  - Os assets empacotados somem com o repo; não há como redistribuí-los depois do takedown. Se for preciso ressuscitar o projeto, o build volta a rodar apenas em local/CI privado com uma cópia própria do jogo.
- **README:** deve declarar em destaque que o site distribui assets da RWS, dar os créditos, e informar o procedimento de remoção.
