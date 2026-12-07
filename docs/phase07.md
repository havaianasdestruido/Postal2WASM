# Phase 07 — Áudio, input base e loop do jogo

Documento de entrega da Phase 07 (ver `PHASES.md`). Todo o código novo é
Rust puro testado no host, exceto o backend Web Audio (`runtime/src/audio/web.rs`,
só `wasm32`).

## 1. Áudio (`runtime/src/audio/`)

### Grafo (Web Audio API + AudioWorklet)

```text
source -> [PannerNode 3D (HRTF)] -> gain -> bus da categoria -> master -> [worklet limiter] -> destination
   |                                                                    ^
   +--> wet gain --> ConvolverNode (reverb da zona) --> reverb gain -----+
```

* **Decodificação**: `AudioContext.decodeAudioData` decodifica nativamente
  Ogg Vorbis (`.ogg`) e WAV. Os sons `.uax` do jogo chegam como bytes
  extraídos do pacote pela camada de pacotes (Phase 04); `WebAudio::load_url`
  busca `.ogg`/`.wav` embarcados no próprio site via `fetch`.
* **Demo sem assets**: os sons da demonstração (tiro, tiro distante, passo,
  pulo, aterrissagem, recarga, troca de arma, impacto, clique de UI e a
  trilha ambiente em loop) são **sintetizados em Rust** (`audio/synth.rs`,
  WAV PCM 16-bit determinístico) e decodificados pelo mesmo
  `decodeAudioData`. O impulso do reverb também é sintetizado
  (`synth::reverb_impulse`).
* **3D posicional**: `PannerNode` com `panningModel=HRTF`,
  `distanceModel=inverse`, `refDistance`/`maxDistance`/`rolloffFactor` vindos
  do modelo puro (`audio::spatial_gain`). O listener acompanha a camera a
  cada tick (`WebAudio::set_listener`).
* **Reverb por zona**: `ConvolverNode` cujo impulso troca com a zona do mapa
  (`ReverbProfile::indoor/cathedral/sewer` → `wet` + decaimento). Cada som
  manda `zone.wet + request.reverb_send` (clamp em 1) para o convolver.
* **Mix por categoria**: um `GainNode` por categoria — **Master, SFX, Voz,
  Música, UI** — sobre o master. Volumes em `?volume=`, `?sfx=`, `?voice=`,
  `?music=`, `?ui=`, `?mute=1`, `?nosound=1`.
* **Música**: `AudioBufferSourceNode` com `loop=true` no bus de Música
  (`music.ambient` na demo).
* **AudioWorklet**: limiter (soft clip `tanh`) num worklet carregado de um
  Blob URL (`install_limiter`); se o navegador recusar, o master segue
  ligado direto no destino (best effort, sem quebrar o jogo).
* **Gesto**: o `AudioContext` só roda após gesto do usuário — o app chama
  `resume()` no primeiro clique/tecla/botão de gamepad. Aba em segundo
  plano suspende o contexto (`visibilitychange`).

### Testes de fumaça

`globalThis.__POSTAL2_AUDIO__` publica `{supported, state, buffers, sources,
musicPlaying, worklet}` a cada frame; `__POSTAL2_METRICS__` ganha
`tickHz`, `ticks`, `simTime`, `weapon` e `audioState`.

## 2. Input (`runtime/src/input.rs`, `renderer/input.rs`, `app.rs`)

* **Pointer Lock** no primeiro gesto (já havia desde a Phase 03) +
  `mousemove` bruto (`movementX/Y`), sensibilidade (`?sens=64`, URU/pixel) e
  inverter Y (`?inverty=1`).
* **Layout independente**: tudo mapeado por `KeyboardEvent.code` (posição
  física) — WASD funciona em AZERTY/ABNT2.
* **Binds padrão**: `W/A/S/D` mover, `Espaço` pular, `Shift` correr,
  `Ctrl` agachar, `E` usar, `R` recarregar, mouse mira/atria (botão esquerdo
  atira, direito fogo alternativo), roda troca de arma, `Esc` menu.
* **Tradução para UE2**: `EInputKey` (`IK_W`, `IK_Space`, `IK_LeftMouse`,
  `IK_MouseWheelUp`...) e `PlayerInputFrame` por tick, injetado no
  `PlayerInput` do `PlayerController` local via
  `VirtualMachine::inject_player_input` (escreve `aForward`, `aStrafe`,
  `aTurn`, `aLookUp`, `bFire`, `bAltFire`, `bJump`, `bDuck`, `bRun`,
  `bPressedJump/Use/Reload` e dispara o evento `PlayerInput(DeltaTime)`).
  Testado headless em `runtime/tests/phase07_input_audio_loop.rs`.
* **Ações no jogo (demo)**: WASD move o pawn com física (gravidade/pulo/
  agachar/correr, `pawn.rs`), clique atira (raio + partículas de sangue/faísca
  + som de tiro + flash de luz), roda troca a arma no HUD, `R` recarrega, `E`
  usa, passos soam ao andar.

### Captura de teclas do navegador — limites documentados

O navegador **não permite** bloquear `Tab`, `F5`, `Ctrl+W`, `Ctrl+T`, etc.
— esses atalhos continuam do sistema operacional (com Pointer Lock ativo, o
`Esc` também é tratado pelo navegador e sai do lock). O que hacemos:

* `preventDefault()` em `wheel` e `contextmenu` (menu do botão direito) durante
  o jogo;
* **Keyboard Lock API** (`navigator.keyboard.lock()`), quando disponível
  (Chromium em fullscreen), chamada no `fullscreenchange` via `Reflect`
  (best-effort, sem depender de feature do web-sys): prende `Tab`/`F5`/etc.
  dentro da página;
* ao perder o Pointer Lock, todas as teclas são soltas (`InputState::clear` +
  `PlayerInputFrame::clear`) para o personagem não "andar sozinho".

## 3. Loop do jogo (`runtime/src/gameloop.rs`, `app.rs`)

* **Passo fixo**: a simulação roda em ticks de `1/tick_hz` (padrão **60 Hz**,
  `?tick=30` para 30 Hz) com acumulador (`FixedLoop`). O render usa
  `requestAnimationFrame` e **interpola** a posição da camera entre o estado
  anterior e o atual com o `alpha` do acumulador — sem dessincronia de tick.
* **Robustez**: delta de frame gigante (aba em segundo plano) é limitado a
  0.25 s e a no máximo 8 ticks por frame (anti "espiral da morte"); deltas
  inválidos (NaN/inf/<=0) são ignorados; ao pausar (`visibilitychange`) o
  acumulador e o relógio de jogo são zerados na retomada.
* Métricas de tick (`tickHz`, `ticks`, `simTime`) publicadas em
  `__POSTAL2_METRICS__`; `__POSTAL2_INPUT__` publica teclas seguradas, deltas
  de mouse, arma e eixos por frame.

## 4. Opções de query da Phase 07 (`launch.rs`)

`?tick=30&sens=64&inverty=1&mute=1&nosound=1&volume=0.8&sfx=0.9&voice=1&music=0.5&ui=1`

A persistência dessas opções em `User.ini`/`Postal2.ini` no OPFS fica para
a Phase 09.
