//! Subsistema de Audio da Fase 07 (Web Audio API + `AudioWorklet`, `.uax` / `.ogg`,
//! espacializacao 3D UE2, reverb de zona `I3DL2Listener`, musica em loop e categorias `SFX`/`Voice`/`Music`).

pub mod mixer;
pub mod ogg;
pub mod spatial;
pub mod uax;

#[cfg(target_arch = "wasm32")]
pub mod webaudio;

pub use mixer::{
    ActiveMusicTrack, ActiveVoice, AudioEngine, AudioMixConfig, BackendAudioCmd, PlaySoundParams,
    SoundCategory,
};
pub use ogg::{
    build_default_looping_music_ogg, decode_ogg_stream, demux_ogg_pages, encode_ogg_pcm_container,
    inspect_ogg_vorbis, OggError, OggPage, OggStreamInfo,
};
pub use spatial::{
    compute_spatial_gain, is_occluded_by_bsp, ListenerPose, SchroederReverb, SoundOcclusionMode,
    SpatialGain, ZoneReverbPreset,
};
pub use uax::{
    decode_sound_data, decode_uax_export_bytes, decode_uax_named_sound, decode_uax_package,
    decode_wav_bytes, encode_wav_pcm16, procedural_sfx_for_name, DecodedSound, UaxDecodeError,
};
