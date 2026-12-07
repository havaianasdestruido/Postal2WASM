# Áudio, Input Base e Loop do Jogo (Fase 07)

Documentação técnica da **Fase 07** do runtime nativo WebAssembly + WebGPU de Postal 2 (`runtime/src/{audio,input,gameloop,game}.rs`). Seguindo a mesma diretriz arquitetural das Fases 04–06 e do **ADR-007** (sem `SharedArrayBuffer`/COOP-COEP), toda a matemática de espacialização 3D, DSP de reverb, demuxer `.uax`/`.ogg`, tradução `EInputKey` → `PlayerInput`, simulação física de passo fixo e interpolação visual vive em **Rust puro** (100% testada no host em `cargo test`), enquanto a camada de navegador (`AudioWorklet`, Web Audio, Pointer Lock, Keyboard Lock e eventos DOM) fica isolada em `#[cfg(target_arch = "wasm32")]`.

---

## 1. Subsistema de Áudio (`runtime/src/audio/`)

```
UPackage (.uax) / .ogg ──► uax.rs / ogg.rs (decode PCM float32 + loop points)
                                   │
VM Actor Natives ────────► AudioEngine (mixer.rs) ◄── ListenerPose + BspLevel (spatial.rs)
(PlaySound/PlayMusic)              │
                                   ▼ BackendAudioCmd
                     WebAudioBackend (webaudio.rs, wasm32)
                    ┌──────────────┴──────────────┐
                    ▼                             ▼
       AudioWorkletNode (primário)     Web Audio Graph (fallback + decode Vorbis)
  ("postal2-mixer-processor" via Blob) (AudioBufferSource + Panner + Convolver + Gain)
```

### Módulos

- **`uax.rs`**:
  - Extrai exports `Sound` de pacotes `.uax` (`UPackage` UE2 `0x9E2A83C1`), decodificando payloads RIFF/WAVE PCM 8/16/24/32-bit, IEEE Float32, **IMA ADPCM** (`0x0011`) e **MS ADPCM** (`0x0002`), com reamostragem linear para a taxa do mixer.
  - Inclui sintetizador procedural determinístico (`procedural_sfx_for_name`) para disparo de armas (`PistolFire`, `ShotgunFire`, `ShovelSwing`), recarga, passos, pulo/pouso e impactos 3D quando pacotes comerciais não estão montados.
- **`ogg.rs`**:
  - Demuxer RFC 3533 de páginas Ogg (`OggS`, verificação de CRC-32 polinomial `0x04C11DB7`), parser dos cabeçalhos Vorbis I (`\x01vorbis` + `\x03vorbis` com tags `LOOPSTART`, `LOOPLENGTH` e `LOOPEND`) e gerador procedural de faixas `.ogg` com loop perfeito em cruzamento por zero (`build_default_looping_music_ogg`).
  - No `wasm32`, arquivos `.ogg` Vorbis comprimidos externos são decodificados assincronamente pelo codec nativo do navegador via `BaseAudioContext::decode_audio_data` e transferidos por `MessagePort` ao `AudioWorklet`.
- **`spatial.rs`**:
  - Conversão do sistema left-handed do UE2 (`+X` frente, `+Y` esquerda, `+Z` cima, `1 m ≈ 52.5 UU`) para pan equal-power, atenuação quadrática suave até `SoundRadius`, sombra acústica traseira, filtro passa-baixas de 1 polo por distância e **oclusão geométrica BSP** (`SOUND_OCCLUSION_Level` testando interseção segmento–superfície no `BspLevel`), além de suporte a `ReverseStereo`.
  - Presets de reverb por zona (`ZoneReverbPreset` / `I3DL2Listener`: `Room`, `Hall`, `Outdoor`), gerador de resposta ao impulso estéreo (para `ConvolverNode`) e reverb **Schroeder** em tempo real (4 filtros comb paralelos + 2 all-pass em série com offset estéreo).
- **`mixer.rs` & `webaudio.rs`**:
  - Categorias independentes **`SFX`**, **`Voice`** (`SLOT_Talk`) e **`Music`** configuráveis via `[ALAudio.ALAudioSubsystem]` em `Postal2.ini` (`SoundVolume`, `VoiceVolume`, `MusicVolume`, `Use3DSound`, `UseEAX`, `ReverseStereo`) e comando de console `SOUND_REBOOT`.
  - Regras de slots UE2 (`ESoundSlot` por `(actor_id, slot)` + `bNoOverride`), `PlayFlashbangSound` com ducking automático e música `.ogg` em loop contínuo com `fade_in` / `fade_out` e `PlayMusicAttenuate` 3D.
  - Em `wasm32`, o `AudioWorkletProcessor` (`WORKLET_PROCESSOR_JS`) é registrado via `Blob` URL sem exigir headers COOP/COEP nem `SharedArrayBuffer` (em conformidade com o ADR-007). O `AudioContext` é criado/retomado no primeiro gesto do usuário (`unlock_on_user_gesture`) e suspenso automaticamente quando a aba vai para segundo plano (`visibilitychange`).

---

## 2. Input Base, WASD Independente de Idioma e Captura de Teclas (`runtime/src/input/`)

### Mapeamento físico (`KeyboardEvent.code` → `EInputKey` → `PlayerInput`)

Toda leitura de teclado usa **exclusivamente `KeyboardEvent.code`** (posição física da tecla no hardware segundo a especificação W3C UI Events), **nunca** `KeyboardEvent.key` ou `keyCode`:
- Em um teclado **QWERTY** (EUA/BR), **AZERTY** (França — onde as posições físicas `KeyW`/`KeyA` imprimem `Z`/`Q`) ou **QWERTZ** (Alemanha), o triângulo físico superior esquerdo continua produzindo `KeyW`, `KeyA`, `KeyS`, `KeyD`, traduzidos para `IK_W` (`0x57`), `IK_A` (`0x41`), `IK_S` (`0x53`), `IK_D` (`0x44`).

### Bindings padrão (`DEFAULT_USER_INI` / `UeInputSubsystem`)

| Entrada Física | `EInputKey` | Binding Padrão (`[Engine.Input]`) | Efeito em `PlayerInput` / Jogo |
|---|---|---|---|
| `KeyW` / `KeyS` | `IK_W` / `IK_S` | `MoveForward` / `MoveBackward` | `Axis aBaseY Speed=±300.0` (andar frente/trás) |
| `KeyA` / `KeyD` | `IK_A` / `IK_D` | `StrafeLeft` / `StrafeRight` | `Axis aStrafe Speed=∓300.0` (strafe esquerda/direita) |
| `Space` | `IK_Space` | `Jump` | `Jump \| Axis aUp Speed=+300.0` (pulo `JumpZ=420`) |
| `ShiftLeft`/`Right` | `IK_Shift` | `Walking` | `Button bRun` (alterna corrida/caminhada silenciosa) |
| `ControlLeft`/`Right`, `KeyC` | `IK_Ctrl`, `IK_C` | `Duck` | `Button bDuck` (agachar) |
| `KeyE` | `IK_E` | `Use` | Interagir no mapa (ex.: ligar/desligar rádio `.ogg` 3D) |
| `KeyR` / `MiddleMouse` | `IK_R` / `IK_MiddleMouse` | `Reload` | Recarregar arma equipada |
| `MouseLeft` / `MouseRight` | `IK_LeftMouse` / `IK_RightMouse` | `Fire` / `AltFire` | `Button bFire` / `Button bAltFire` + disparo |
| `WheelUp` / `WheelDown` | `IK_MouseWheelUp` / `Down` | `NextWeapon` / `PrevWeapon` | Troca cíclica de arma |
| `Digit1`..`Digit3` | `IK_1`..`IK_3` | `SwitchWeapon 1..3` | Seleção direta (Pistola / Escopeta / Pá) |
| `Escape` | `IK_Escape` | `ShowMenu` | Abre/fecha o Shell Menu (sensibilidade, inverter Y, tick Hz) |
| Raw `mousemove` | `IK_MouseX` / `IK_MouseY` | `Axis aMouseX/Y Speed=2.0` | Mira sem aceleração do SO (`MouseSensitivity`, `bInvertMouse`) |

Comandos de console usados pelos menus de configuração da Shell (`ControlsConfigPage.uc` / `GameConfigPage.uc`) também estão implementados em `vm/console.rs`: `KEYNAME`, `KEYBINDING`, `BINDING2KEYSTR`, `BINDING2KEYVAL`, `FINDAXIS` e `ISKEYBIND`.

### Captura de Teclas do Navegador e `Keyboard Lock API`

Navegadores modernos impõem restrições de segurança sobre quais atalhos uma página pode interceptar:

1. **Modo Janela + Pointer Lock ativo (`event.preventDefault()`):**
   - `Tab`, `Space`, setas, `/`, `'` e `F1`..`F10` têm a ação padrão da página suprimida via `KeyboardEvent.preventDefault()` (`should_prevent_browser_default`), impedindo rolagem da página, perda de foco para a barra de endereços ou abertura de busca rápida.
   - `F12` é preservado deliberadamente fora do bloqueio para permitir abertura do DevTools durante depuração.
2. **Modo Fullscreen + `Keyboard Lock API` (`navigator.keyboard.lock`):**
   - Ao entrar em tela cheia (`fullscreenchange`), o runtime invoca `navigator.keyboard.lock(KEYBOARD_LOCK_CODES)` (suportado em navegadores baseados em Chromium em contexto seguro HTTPS/`localhost` top-level).
   - Com o lock ativo, teclas antes reservadas como **`Escape`** (toque curto abre o menu `ShowMenu` do jogo sem derrubar o fullscreen; segurar `Escape` por ~1.5s continua saindo do fullscreen pelo navegador), **`Tab`** e **`F5`** passam a ser entregues ao jogo. Ao sair do fullscreen, `navigator.keyboard.unlock()` é chamado automaticamente.
3. **Teclas e atalhos não-bloqueáveis pelo navegador / SO (limitação de plataforma):**
   - **Nunca interceptáveis por JavaScript sob qualquer API:** `Ctrl+Alt+Del`, `Alt+Tab`, `Win`/`Cmd` (troca de janela do SO), `Alt+F4` (fechar janela do SO) e segurar `Escape` por ~2 segundos (saída de segurança obrigatória do Fullscreen/Keyboard Lock).
   - **Reservados pelo navegador fora de Fullscreen + Keyboard Lock (ou em Firefox/Safari, que não implementam `navigator.keyboard.lock`):** `Ctrl+W` (fechar aba), `Ctrl+T` (nova aba), `Ctrl+N` (nova janela), `Ctrl+Tab` / `Ctrl+Shift+Tab` (trocar aba), `F5` / `Ctrl+R` (recarregar página) e `Escape` (sai imediatamente do Pointer Lock / Fullscreen em navegadores sem Keyboard Lock).
   - **Mitigação no runtime:** sempre que a janela perde foco (`blur`), visibilidade (`visibilitychange`) ou Pointer Lock (`pointerlockchange`), `UeInputSubsystem::release_all()` zera imediatamente todas as teclas e botões retidos, evitando que um `keyup` engolido por `Alt+Tab` ou `Ctrl+T` deixe o personagem andando ou atirando sozinho.

---

## 3. Loop Fixo de Simulação e Interpolação (`runtime/src/gameloop.rs`)

- **Separação entre Simulação e Renderização:**
  - `requestAnimationFrame` roda na frequência nativa do display (60, 120, 144, 240 Hz).
  - `FixedStepClock` acumula o tempo real e avança a física/VM/armas em passos constantes de **`60 Hz`** (`16.666 ms`, padrão) ou **`30 Hz`** (`33.333 ms`, selecionável via `?tick=30` ou tecla `T` no menu `Esc`).
- **Interpolação Visual (`alpha`):**
  - Após executar `0..=N` sub-passos fixos no quadro atual, o resíduo `alpha = accumulator / fixed_dt` (`0.0 <= alpha < 1.0`) interpola linearmente posição/altura de olho (`lerp_vec3`, `lerp_f32`) e pelo menor arco angular (`lerp_angle_rad`) a rotação da câmera e dos atores entre `prev_pose` e `curr_pose`.
- **Resiliência a Abas em Background:**
  - Quando `document.hidden` fica `true` (`visibilitychange`), o `requestAnimationFrame` é cancelado, `FixedStepClock::set_hidden(true)` descarta o acumulador e `WebAudioBackend::set_suspended(true)` congela o `AudioContext`.
  - Mesmo que o SO/navegador atrase um callback sem disparar `visibilitychange`, `max_frame_delta_s = 0.25 s` e `max_substeps = 8` limitam o trabalho por frame e descartam o excesso residual (`clamped_background_spike = true`), impedindo fast-forward brusco ou travamento ("espiral da morte").
