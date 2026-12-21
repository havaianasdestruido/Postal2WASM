//! Entrada de jogo (Fase 07) — teclado independente de layout, mouse com
//! Pointer Lock, binds do `User.ini` e traducao para `EInputKey`.
//!
//! | Modulo | Conteudo |
//! |---|---|
//! | [`keys`] | `KeyboardEvent.code` → `EInputKey` (posicao fisica) e vice-versa. |
//! | [`bindings`] | `[Engine.Input]` do `User.ini` → [`bindings::GameAction`], mouse look/config e binds padrao WASD. |
//! | [`browser`] | Acumulador de mouse cru, fila de eventos, captura de teclado (`Keyboard Lock API`) e botoes de gamepad. |
//! | [`inject`] | `PlayerInput.PlayerInput(dt)` em Rust + escrita das propriedades na VM (tick fixo). |

pub mod bindings;
pub mod browser;
pub mod inject;
pub mod keys;

pub use bindings::{GameAction, KeyBindings, MouseConfig};
pub use browser::{InputEvent, InputQueue, KeyboardCapture, MouseButton, MouseLook};
pub use inject::{
    inject_into_vm, process_player_input, ExecRequest, InputSource, PlayerInputState,
    ProcessedInput,
};
pub use keys::{input_key_to_key_code, key_code_to_input_key, InputKey};
