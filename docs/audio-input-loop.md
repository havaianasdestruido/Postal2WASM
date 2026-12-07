# Áudio, input e loop do jogo (Fase 07)

Runtime de áudio/entrada do Postal 2 em WASM. Mesma regra de ouro das fases
anteriores: **toda a decisão acontece em Rust puro (testado no host) e a
camada `wasm32` só fala com o navegador**. Assim é possível validar mixagem,
física, bindings e temporização sem GPU, sem áudio e sem navegador no CI.

```
teclado ──► browser_input.rs (wasm32)          audio: .uax/.ogg
              │  KeyboardEvent.code                 │
              ▼                                      ▼
        input/keys.rs (EInputKey)             audio/decode.rs (PCM/OGG/MP3,
              │                                ESoundSlot, SoundCatalog)
              ▼                                      │
        input/mod.rs (User.ini + defaults)           ▼
              │  aBaseY/aStrafe/aMouseX/Y      audio/mod.rs (mixer 3D,
              ▼                                reverb de zona, música)
   vm/input_bridge.rs ──► PlayerInput (VM)            │  MixSnapshot
              │                                      ▼
              ▼                              audio/webaudio.rs (wasm32)
        player.rs (física do Pawn)            WebAudio + AudioWorklet
              │                                      ▲
              ▼                                      │
   loop_timing.rs (tick fixo 60 Hz + alpha) ─────────┘
              │
              ▼
   player_camera.rs ──► Camera ──► renderer (Fase 06)
```

## Módulos

| Módulo | Conteúdo |
|---|---|
| `input/keys.rs` | Tabela `EInputKey` completa (254 entradas, ordem de `Interactions.uc`), `code_to_einput`/`einput_to_code`, pseudo-códigos de mouse/roda. |
| `input/mod.rs` | `UserBindings` (leitura/escrita de `[Engine.Input]`), `RawInput`, `MouseConfig` (sensibilidade + inverter Y), `translate_frame` → `PlayerInputFrame` (eixos + `exec` de borda + comandos de console crus). |
| `vm/input_bridge.rs` | Escreve os eixos no `PlayerInput` do `PlayerController`, dispara `exec` (`Jump`, `Fire`, `AltFire`, `Use`, `Reload`, `Duck`, `NextWeapon`, …), `clear_player_input`, round-trip do `User.ini`. |
| `player.rs` | Física do jogador com as constantes do `Pawn` do fork: `GroundSpeed`, `AirSpeed`, `AccelRate`, `JumpZ`, `AirControl`, `MaxStepHeight`, `CollisionRadius/Height`, `BaseEyeHeight`, `CrouchedEyeHeight`, gravidade do `LevelInfo`. Colisão AABB por eixo, degraus, teto, pouso, agachar, *bob*. |
| `player_camera.rs` | Sincroniza física → `Camera` (posição dos olhos, interpolação, *bob*, recuo). |
| `loop_timing.rs` | `FixedStep` (30/60/120 Hz, `MAX_FRAME_DT` = 0.25 s, `MAX_STEPS_PER_FRAME` = 8), `alpha()`, `lerp`/`lerp_rotator`/`lerp_vec3`, `GameClock` com pausa. Sem dependências externas. |
| `browser_input.rs` (`wasm32`) | Listeners (`keydown`/`keyup`/`mousemove`/`wheel`/`blur`/Pointer Lock), `requestPointerLock({unadjustedMovement:true})` via `Reflect` (o `web-sys` 0.3.107 não expõe a variante com opções), `navigator.keyboard.lock()` em fullscreen, `preventDefault` seletivo. |
| `audio/mod.rs` | Mixer: categorias (SFX/Voz/Música/Ambiente/UI), pools com prioridade, atenuação por `DistanceModel`, pan estéreo, oclusão, reverb por zona (I3DL2), música com fade/loop, `MixSnapshot`. |
| `audio/decode.rs` | Payload de `Sound` do UE2 (header WAVE de 16 bytes, PCM8/PCM16, RIFF, OggS, MP3/ID3), duração por granule do Ogg, `ESoundSlot` → raio/prioridade/categoria, `SoundCatalog` (nome → asset do VFS). |
| `audio/webaudio.rs` (`wasm32`) | Grafo `AudioContext`: `master → categoria → (panner → gain)` por voz, `ConvolverNode` com impulso sintético por zona, `AudioWorkletNode` (`postal2-mixer`) que mede o pico e publica em `globalThis.__POSTAL2_AUDIO__`. |
| `vm/audio_natives.rs` | `PlaySound`, `PlayOwnedSound`, `PlayFlashbangSound`, `GetSoundDuration`, `PlayMusic`, `PlayMusicAttenuate`, `StopMusic`, `StopAllMusic`. |

## Natives de áudio

| Native (`Actor.uc`) | Comportamento |
|---|---|
| `PlaySound(Sound, Slot, Volume, bNoOverride, Radius, Pitch, Attenuate, bAllowPause, bMaxPriority)` | Cria uma `Voice` 3D em `this.Location`; raio/piscina vêm do `ESoundSlot`. |
| `PlayOwnedSound(...)` | Igual (o cliente local é o dono). |
| `PlayFlashbangSound(Sound, OverrideDuration)` | Volume máximo, prioridade 15 (abaixa o resto do mix). |
| `GetSoundDuration(Sound)` | Duração do buffer decodificado; `0.25` quando o asset ainda não foi carregado. |
| `PlayMusic(Song, FadeInTime, VolumeOverride, bAllowPause)` | Faixa 2D com fade in e loop. |
| `PlayMusicAttenuate(Song, FadeInTime, Volume, Radius, Pitch, VolumeOverride, bAllowPause, bLegacy)` | Mesma faixa com raio de atenuação (jukeboxes/rádios). |
| `StopMusic(Handle, FadeOutTime)` / `StopAllMusic(FadeOutTime)` | Fade out e liberação da faixa. |

## Loop fixo e aba em segundo plano

```
requestAnimationFrame(dt real)
   ├─ GameClock::advance(dt)      → 0 quando pausado
   ├─ FixedStep::advance(game_dt) → N ticks de 1/60 s (máx. 8)
   │     └─ simulate(): física + audio (sempre dt fixo)
   └─ alpha ∈ [0,1) → interpolate(câmera) → render
```

`dt` maior que `MAX_FRAME_DT` (0.25 s) é truncado e o excedente fica em
`dropped_steps()`; ao voltar de uma aba oculta o jogo **não** tenta recuperar
30 s de simulação (evita a espiral de *catch-up* e o salto de mundo).

## Teclas não bloqueáveis

| Combinação | Motivo |
|---|---|
| `Ctrl+W`, `Ctrl+Shift+W`, `Ctrl+T`, `Ctrl+N`, `Ctrl+Tab` | O navegador fecha/abre abas antes de entregar o `keydown`; nenhum `preventDefault` funciona. |
| `F5`, `Ctrl+R` | Recarregam a página (o jogo trata `F5` só quando o evento chega). |
| `Alt+Tab`, `Meta+*`, `F11` | Do sistema operacional. |
| `Esc` | O `keydown` chega ao jogo (abre o menu), mas também sai do fullscreen. |

`Tab` é bloqueado com `preventDefault` quando o foco não está no chrome do
navegador e, em fullscreen com a **Keyboard Lock API** (Chrome/Edge), também
é capturado. Firefox/Safari não implementam a API: o jogo continua
funcionando, apenas `Tab` escapa. `browser_input::NON_CAPTURABLE_KEYS` lista
tudo isso e o app registra no console quando `?debug` está ativo.

## Como testar sem navegador

```bash
cargo test --lib --tests                      # host: 280 unit + 17 integração
P2SCRIPT_DIR=../p2script cargo test --tests    # compila o fork real e injeta input na VM
```

`runtime/tests/phase07_audio_input_loop.rs` cobre a aceite da fase:

1. WASD/`Space`/`Shift`/`Ctrl`/`E`/`R`/mouse/roda/`Esc` → eixos e `exec` do `PlayerInput`;
2. mouse raw, sensibilidade e invert Y;
3. andar, pular, colidir com parede/degrau/teto numa sala;
4. injeção na VM do fork real (`PlayerInput` de `P2Player`) + `User.ini` ida e volta;
5. `PlaySound`/`PlayMusic`/`StopAllMusic` no mixer, atenuação 3D e reverb de zona;
6. loop fixo a 144 fps de *wall clock*, aba oculta e interpolação do render.
