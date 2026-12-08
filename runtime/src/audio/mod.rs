//! Audio (Fase 07): decodificacao `.uax`/`.ogg`, mixer 3D, reverb por zona,
//! musica com loop e Web Audio no navegador.
//!
//! | Modulo | Conteudo | Roda no host? |
//! |---|---|---|
//! | [`codec`] | `Sound`/`Music` UE2 → PCM (`f32`), ADPCM do Xbox, container OGG/Vorbis. | sim |
//! | [`mixer`] | Categorias SFX/Voz/Musica/UI, 3D por `SoundRadius`, reverb por zona, roubo de voz, musica com loop/fade. | sim |
//! | [`bridge`] | `PlaySound`/`PlayMusic`/`StopMusic`/`GetSoundDuration` da VM → mixer. | sim |
//! | `browser` (`wasm32`) | `AudioContext` + `AudioWorklet`, buses por categoria, `ConvolverNode` e `decodeAudioData`. | nao |
//! | `driver` (`wasm32`) | Junta ponte + grafo por frame, desbloqueia o autoplay no gesto e publica `__POSTAL2_AUDIO__`. | nao |
//!
//! A regra das fases anteriores continua: **toda a decisao e Rust puro e
//! testado no host**; a camada Web Audio so executa os comandos
//! ([`mixer::MixCommand`]) do mixer.

pub mod bridge;
pub mod codec;
pub mod mixer;

#[cfg(target_arch = "wasm32")]
pub mod browser;
#[cfg(target_arch = "wasm32")]
pub mod driver;

pub use bridge::{
    decode_object_for_browser, emit_sound, queue_decode, take_pending, with_bridge, AudioBridge,
    PlaySoundRequest, SoundSlot,
};
pub use codec::{AudioCodec, AudioError, OggInfo, PcmBuffer};
pub use mixer::{
    AudioCategory, CategoryVolumes, MixCommand, Mixer, MixerStatus, ReverbPreset, SoundBank,
    SpatialMode,
};
