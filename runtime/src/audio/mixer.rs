//! Mixer de audio em Rust puro: categorias (`SFX` / `Voice` / `Music`), slots UE2 (`ESoundSlot`),
//! vozes 3D posicionais com pitch/loop/oclusao, reverb de zona (`SchroederReverb` / `ZoneReverbPreset`),
//! musica `.ogg` com loop e crossfade (`fade_in` / `fade_out`), ducking de flashbang (`PlayFlashbangSound`)
//! e protocolo de comandos para o `AudioWorkletProcessor`.

use std::collections::BTreeMap;

use crate::renderer::bsp::BspLevel;
use crate::vfs::Vfs;

use super::ogg::{build_default_looping_music_ogg, decode_ogg_stream, OggStreamInfo};
use super::spatial::{
    compute_spatial_gain, is_occluded_by_bsp, normalize_ue_sound_radius, ListenerPose,
    SchroederReverb, SoundOcclusionMode, ZoneReverbPreset,
};
use super::uax::{decode_uax_named_sound, decode_wav_bytes, procedural_sfx_for_name, DecodedSound};

/// Categorias de mixagem exigidas pela Fase 07 (`SFX`, `Voice`, `Music`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundCategory {
    Sfx,
    Voice,
    Music,
}

impl SoundCategory {
    /// Mapeia `Actor.ESoundSlot` do UE2 para a categoria de mixagem.
    /// `SLOT_Pain = 2` e `SLOT_Talk = 5` pertencem a `Voice`; os demais a `SFX`.
    pub fn from_ue_slot(slot: u8) -> Self {
        match slot {
            2 | 5 => Self::Voice,
            _ => Self::Sfx,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sfx => "sfx",
            Self::Voice => "voice",
            Self::Music => "music",
        }
    }
}

/// Configuracao de mixagem sincronizada com `[ALAudio.ALAudioSubsystem]` em `Postal2.ini`
/// (`ini:Engine.Engine.AudioDevice`).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioMixConfig {
    pub master_volume: f32,
    /// `SoundVolume` (`0.0 ..= 1.0`, padrao `0.85`).
    pub sfx_volume: f32,
    /// `VoiceVolume` (`0.0 ..= 1.0`, padrao `0.95`).
    pub voice_volume: f32,
    /// `MusicVolume` (`0.0 ..= 1.0`, padrao `0.55`).
    pub music_volume: f32,
    pub use_3d_sound: bool,
    pub use_eax_reverb: bool,
    pub reverse_stereo: bool,
    pub muted: bool,
}

impl Default for AudioMixConfig {
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            sfx_volume: 0.85,
            voice_volume: 0.95,
            music_volume: 0.55,
            use_3d_sound: true,
            use_eax_reverb: true,
            reverse_stereo: false,
            muted: false,
        }
    }
}

impl AudioMixConfig {
    pub fn category_gain(&self, cat: SoundCategory) -> f32 {
        if self.muted {
            return 0.0;
        }
        let m = self.master_volume.clamp(0.0, 2.0);
        let c = match cat {
            SoundCategory::Sfx => self.sfx_volume,
            SoundCategory::Voice => self.voice_volume,
            SoundCategory::Music => self.music_volume,
        };
        (m * c.clamp(0.0, 2.0)).clamp(0.0, 2.0)
    }
}

/// Parametros de disparo de um efeito sonoro / fala (`PlaySound` / `PlayOwnedSound` / gameplay).
#[derive(Debug, Clone, PartialEq)]
pub struct PlaySoundParams {
    pub sound_name: String,
    pub owner_actor_id: u32,
    pub slot: u8,
    pub category: SoundCategory,
    pub volume: f32,
    pub pitch: f32,
    pub radius: f32,
    pub attenuate: bool,
    pub no_override: bool,
    pub looping: bool,
    pub position: [f32; 3],
    pub occlusion: SoundOcclusionMode,
}

impl PlaySoundParams {
    pub fn sfx_3d(name: &str, position: [f32; 3], volume: f32, pitch: f32, radius: f32) -> Self {
        Self {
            sound_name: name.to_string(),
            owner_actor_id: 0,
            slot: 1, // SLOT_Misc
            category: SoundCategory::Sfx,
            volume,
            pitch,
            radius,
            attenuate: true,
            no_override: false,
            looping: false,
            position,
            occlusion: SoundOcclusionMode::Default,
        }
    }

    pub fn ui_2d(name: &str, volume: f32) -> Self {
        Self {
            sound_name: name.to_string(),
            owner_actor_id: 0,
            slot: 6, // SLOT_Interface
            category: SoundCategory::Sfx,
            volume,
            pitch: 1.0,
            radius: 1600.0,
            attenuate: false,
            no_override: false,
            looping: false,
            position: [0.0, 0.0, 0.0],
            occlusion: SoundOcclusionMode::None,
        }
    }
}

/// Voz ativa de SFX/Voice no mixer.
#[derive(Debug, Clone)]
pub struct ActiveVoice {
    pub handle: u32,
    pub sound_key: String,
    pub owner_actor_id: u32,
    pub slot: u8,
    pub category: SoundCategory,
    pub volume: f32,
    pub pitch: f32,
    pub radius: f32,
    pub attenuate: bool,
    pub looping: bool,
    pub position: [f32; 3],
    pub occlusion: SoundOcclusionMode,
    pub occluded: bool,
    pub cursor_frames: f64,
    lp_state_l: f32,
    lp_state_r: f32,
}

/// Faixa de musica `.ogg` ativa (com suporte a loop, fade-in/out e atenuacao 3D opcional de `PlayMusicAttenuate`).
#[derive(Debug, Clone)]
pub struct ActiveMusicTrack {
    pub handle: i32,
    pub song_key: String,
    pub volume_override: f32,
    pub pitch: f32,
    pub looping: bool,
    pub loop_start_frame: usize,
    pub loop_end_frame: Option<usize>,
    pub cursor_frames: f64,
    pub current_fade: f32,
    pub fade_target: f32,
    pub fade_rate_per_sec: f32,
    pub stop_when_faded: bool,
    pub spatial_source: Option<([f32; 3], f32)>,
}

/// Comando incremental emitido pelo `AudioEngine` para sincronizar o backend Web Audio / `AudioWorklet`.
#[derive(Debug, Clone, PartialEq)]
pub enum BackendAudioCmd {
    RegisterBankSound {
        key: String,
        sound: DecodedSound,
        raw_ogg_bytes: Option<Vec<u8>>,
    },
    StartVoice {
        handle: u32,
        key: String,
        category: SoundCategory,
        volume: f32,
        pitch: f32,
        radius: f32,
        attenuate: bool,
        looping: bool,
        position: [f32; 3],
        occluded: bool,
    },
    StopVoice {
        handle: u32,
    },
    StartMusic {
        handle: i32,
        key: String,
        volume: f32,
        fade_in_s: f32,
        loop_start_s: f32,
        loop_end_s: Option<f32>,
    },
    StopMusic {
        handle: i32,
        fade_out_s: f32,
    },
    StopAllMusic {
        fade_out_s: f32,
    },
    UpdateListener {
        pose: ListenerPose,
    },
    UpdateMixConfig {
        config: AudioMixConfig,
    },
    UpdateZoneReverb {
        zone_index: usize,
        preset: ZoneReverbPreset,
    },
}

/// Motor de audio completo (host-testavel e deterministico + gerador de comandos p/ `AudioWorklet`).
pub struct AudioEngine {
    pub sample_rate: u32,
    pub config: AudioMixConfig,
    pub listener: ListenerPose,
    pub current_reverb_preset: ZoneReverbPreset,
    reverb_dsp: SchroederReverb,
    sound_bank: BTreeMap<String, DecodedSound>,
    ogg_info_bank: BTreeMap<String, OggStreamInfo>,
    voices: Vec<ActiveVoice>,
    music_tracks: Vec<ActiveMusicTrack>,
    flashbang_duck_remaining_s: f32,
    next_voice_handle: u32,
    next_music_handle: i32,
    pending_backend_cmds: Vec<BackendAudioCmd>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new(44_100)
    }
}

impl AudioEngine {
    pub const MAX_VOICES: usize = 32;

    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000);
        let preset = ZoneReverbPreset::room_default();
        let reverb_dsp = SchroederReverb::new(sr, &preset);
        let mut engine = Self {
            sample_rate: sr,
            config: AudioMixConfig::default(),
            listener: ListenerPose::default(),
            current_reverb_preset: preset.clone(),
            reverb_dsp,
            sound_bank: BTreeMap::new(),
            ogg_info_bank: BTreeMap::new(),
            voices: Vec::new(),
            music_tracks: Vec::new(),
            flashbang_duck_remaining_s: 0.0,
            next_voice_handle: 1,
            next_music_handle: 1,
            pending_backend_cmds: Vec::new(),
        };
        engine.pending_backend_cmds.push(BackendAudioCmd::UpdateMixConfig {
            config: engine.config.clone(),
        });
        engine.pending_backend_cmds.push(BackendAudioCmd::UpdateZoneReverb {
            zone_index: 0,
            preset,
        });
        engine.preload_core_sfx();
        engine
    }

    /// Pre-carrega no banco os SFX procedurais do loop jogavel (passos, pulo, pouso, armas, reload, impacto, UI).
    pub fn preload_core_sfx(&mut self) {
        for key in [
            "pistol_fire",
            "shotgun_fire",
            "weapon_reload",
            "weapon_empty",
            "weapon_switch",
            "footstep_1",
            "footstep_2",
            "player_jump",
            "player_land",
            "bullet_impact",
            "dude_voice",
        ] {
            let snd = procedural_sfx_for_name(key);
            self.register_decoded_sound(key, snd, None);
        }
    }

    pub fn register_decoded_sound(
        &mut self,
        key: &str,
        sound: DecodedSound,
        raw_ogg_bytes: Option<Vec<u8>>,
    ) {
        let norm_key = normalize_sound_key(key);
        let resampled = sound.resample(self.sample_rate);
        self.sound_bank.insert(norm_key.clone(), resampled.clone());
        self.pending_backend_cmds
            .push(BackendAudioCmd::RegisterBankSound {
                key: norm_key,
                sound: resampled,
                raw_ogg_bytes,
            });
    }

    /// Garante que um som `.uax`/`.wav` ou `AssetRef` do VFS esteja decodificado no banco e retorna sua chave.
    pub fn ensure_sound_loaded(&mut self, vfs: Option<&Vfs>, sound_spec: &str) -> String {
        let norm_key = normalize_sound_key(sound_spec);
        if self.sound_bank.contains_key(&norm_key) {
            return norm_key;
        }

        let mut loaded: Option<DecodedSound> = None;
        if let Some(vfs) = vfs {
            // Ex.: `Weapons.PistolFire` -> procura `Sounds/Weapons.uax` ou caminho direto `.wav`/`.uax`.
            if let Some((pkg_stem, obj_name)) = sound_spec.split_once('.') {
                for cand in [
                    format!("Sounds/{pkg_stem}.uax"),
                    format!("{pkg_stem}.uax"),
                ] {
                    if let Some(bytes) = vfs.read(&cand) {
                        if let Ok(snd) = decode_uax_named_sound(bytes, obj_name) {
                            loaded = Some(snd);
                            break;
                        }
                    }
                }
            }
            if loaded.is_none() {
                for cand in [
                    sound_spec.to_string(),
                    format!("Sounds/{sound_spec}"),
                    format!("Sounds/{sound_spec}.wav"),
                ] {
                    if let Some(bytes) = vfs.read(&cand) {
                        if let Ok(snd) = decode_wav_bytes(bytes) {
                            loaded = Some(snd);
                            break;
                        }
                    }
                }
            }
        }

        let decoded = loaded.unwrap_or_else(|| procedural_sfx_for_name(sound_spec));
        self.register_decoded_sound(&norm_key, decoded, None);
        norm_key
    }

    /// Garante que uma faixa `.ogg` esteja carregada (lendo `Music/<song>.ogg` no VFS ou montando
    /// o `.ogg` procedural em loop padrao).
    pub fn ensure_music_loaded(&mut self, vfs: Option<&Vfs>, song_name: &str) -> String {
        let clean = song_name
            .trim()
            .trim_end_matches(".ogg")
            .trim_end_matches(".OGG");
        let norm_key = format!("music:{}", clean.to_ascii_lowercase());
        if self.sound_bank.contains_key(&norm_key) {
            return norm_key;
        }

        let mut raw_ogg: Option<Vec<u8>> = None;
        if let Some(vfs) = vfs {
            for cand in [
                song_name.to_string(),
                format!("{clean}.ogg"),
                format!("Music/{clean}.ogg"),
                format!("Music/{song_name}"),
            ] {
                if let Some(bytes) = vfs.read(&cand) {
                    raw_ogg = Some(bytes.to_vec());
                    break;
                }
            }
        }

        let ogg_bytes = raw_ogg.unwrap_or_else(|| build_default_looping_music_ogg(clean));
        match decode_ogg_stream(clean, &ogg_bytes) {
            Ok((info, decoded)) => {
                self.ogg_info_bank.insert(norm_key.clone(), info);
                self.register_decoded_sound(&norm_key, decoded, Some(ogg_bytes));
            }
            Err(_) => {
                let fallback = super::ogg::procedural_music_track(clean, self.sample_rate, 2, 4.0);
                self.register_decoded_sound(&norm_key, fallback, None);
            }
        }
        norm_key
    }

    /// Retorna a duracao em segundos de um som (`Actor.GetSoundDuration`).
    pub fn sound_duration(&mut self, vfs: Option<&Vfs>, sound_spec: &str) -> f32 {
        let key = self.ensure_sound_loaded(vfs, sound_spec);
        self.sound_bank
            .get(&key)
            .map(DecodedSound::duration_seconds)
            .filter(|&d| d > 0.0)
            .unwrap_or(0.25)
    }

    /// Dispara uma voz 3D ou 2D respeitando `ESoundSlot`, `bNoOverride`, oclusao BSP e limite de vozes.
    pub fn play_sound(
        &mut self,
        vfs: Option<&Vfs>,
        level: Option<&BspLevel>,
        params: PlaySoundParams,
    ) -> Option<u32> {
        let key = self.ensure_sound_loaded(vfs, &params.sound_name);

        // Regra de slot UE2 (`ESoundSlot`): se `slot != SLOT_None (0)` e o mesmo ator ja toca nesse slot:
        if params.owner_actor_id != 0 && params.slot != 0 {
            if let Some(idx) = self.voices.iter().position(|v| {
                v.owner_actor_id == params.owner_actor_id && v.slot == params.slot
            }) {
                if params.no_override {
                    return None;
                }
                let old_handle = self.voices[idx].handle;
                self.voices.remove(idx);
                self.pending_backend_cmds
                    .push(BackendAudioCmd::StopVoice { handle: old_handle });
            }
        }

        if self.voices.len() >= Self::MAX_VOICES {
            let dropped = self.voices.remove(0);
            self.pending_backend_cmds.push(BackendAudioCmd::StopVoice {
                handle: dropped.handle,
            });
        }

        let occluded = if params.attenuate {
            level.is_some_and(|lvl| {
                is_occluded_by_bsp(lvl, self.listener.position, params.position, params.occlusion)
            })
        } else {
            false
        };

        let handle = self.next_voice_handle;
        self.next_voice_handle = self.next_voice_handle.wrapping_add(1).max(1);
        let volume = params.volume.clamp(0.0, 4.0);
        let pitch = params.pitch.clamp(0.25, 4.0);
        let radius = normalize_ue_sound_radius(params.radius);

        self.voices.push(ActiveVoice {
            handle,
            sound_key: key.clone(),
            owner_actor_id: params.owner_actor_id,
            slot: params.slot,
            category: params.category,
            volume,
            pitch,
            radius,
            attenuate: params.attenuate,
            looping: params.looping,
            position: params.position,
            occlusion: params.occlusion,
            occluded,
            cursor_frames: 0.0,
            lp_state_l: 0.0,
            lp_state_r: 0.0,
        });

        self.pending_backend_cmds.push(BackendAudioCmd::StartVoice {
            handle,
            key,
            category: params.category,
            volume,
            pitch,
            radius,
            attenuate: params.attenuate,
            looping: params.looping,
            position: params.position,
            occluded,
        });

        Some(handle)
    }

    /// `Actor.PlayFlashbangSound`: toca o zumbido em 2D e aplica ducking temporario no restante do SFX.
    pub fn play_flashbang(&mut self, vfs: Option<&Vfs>, sound_name: &str, duration_override: f32) -> u32 {
        let dur = if duration_override > 0.0 {
            duration_override
        } else {
            2.5
        };
        self.flashbang_duck_remaining_s = self.flashbang_duck_remaining_s.max(dur);
        self.play_sound(vfs, None, PlaySoundParams::ui_2d(sound_name, 1.0))
            .unwrap_or(0)
    }

    /// `Actor.PlayMusic` / `PlayMusicAttenuate`: inicia musica `.ogg` em loop com fade-in.
    pub fn play_music(
        &mut self,
        vfs: Option<&Vfs>,
        song_name: &str,
        fade_in_time_s: f32,
        volume_override: f32,
        spatial_source: Option<([f32; 3], f32)>,
    ) -> i32 {
        let key = self.ensure_music_loaded(vfs, song_name);
        let handle = self.next_music_handle;
        self.next_music_handle = self.next_music_handle.saturating_add(1).max(1);

        let vol = if volume_override > 0.0 {
            volume_override.clamp(0.0, 2.0)
        } else {
            1.0
        };

        let (loop_start_frame, loop_end_frame, loop_start_s, loop_end_s) =
            if let Some(info) = self.ogg_info_bank.get(&key) {
                let ratio = self.sample_rate as f64 / info.sample_rate.max(1) as f64;
                let ls = info
                    .loop_start_sample
                    .map(|s| (s as f64 * ratio).round() as usize)
                    .unwrap_or(0);
                let le = info
                    .loop_end_sample
                    .map(|s| (s as f64 * ratio).round() as usize);
                let ls_s = ls as f32 / self.sample_rate as f32;
                let le_s = le.map(|f| f as f32 / self.sample_rate as f32);
                (ls, le, ls_s, le_s)
            } else {
                (0, None, 0.0, None)
            };

        let (current_fade, fade_rate_per_sec) = if fade_in_time_s > 0.001 {
            (0.0, 1.0 / fade_in_time_s)
        } else {
            (1.0, 1000.0)
        };

        self.music_tracks.push(ActiveMusicTrack {
            handle,
            song_key: key.clone(),
            volume_override: vol,
            pitch: 1.0,
            looping: true,
            loop_start_frame,
            loop_end_frame,
            cursor_frames: 0.0,
            current_fade,
            fade_target: 1.0,
            fade_rate_per_sec,
            stop_when_faded: false,
            spatial_source,
        });

        self.pending_backend_cmds.push(BackendAudioCmd::StartMusic {
            handle,
            key,
            volume: vol,
            fade_in_s: fade_in_time_s.max(0.0),
            loop_start_s,
            loop_end_s,
        });

        handle
    }

    pub fn stop_music(&mut self, handle: i32, fade_out_time_s: f32) {
        if fade_out_time_s <= 0.001 {
            self.music_tracks.retain(|m| m.handle != handle);
        } else if let Some(m) = self.music_tracks.iter_mut().find(|m| m.handle == handle) {
            m.fade_target = 0.0;
            m.fade_rate_per_sec = 1.0 / fade_out_time_s;
            m.stop_when_faded = true;
        }
        self.pending_backend_cmds.push(BackendAudioCmd::StopMusic {
            handle,
            fade_out_s: fade_out_time_s.max(0.0),
        });
    }

    pub fn stop_all_music(&mut self, fade_out_time_s: f32) {
        if fade_out_time_s <= 0.001 {
            self.music_tracks.clear();
        } else {
            let rate = 1.0 / fade_out_time_s;
            for m in &mut self.music_tracks {
                m.fade_target = 0.0;
                m.fade_rate_per_sec = rate;
                m.stop_when_faded = true;
            }
        }
        self.pending_backend_cmds.push(BackendAudioCmd::StopAllMusic {
            fade_out_s: fade_out_time_s.max(0.0),
        });
    }

    pub fn set_mix_config(&mut self, config: AudioMixConfig) {
        if self.config != config {
            self.config = config.clone();
            self.pending_backend_cmds
                .push(BackendAudioCmd::UpdateMixConfig { config });
        }
    }

    /// Atualiza a pose 3D do ouvinte, recalcula oclusao BSP das vozes e troca o reverb de zona se o ouvinte mudou de zona.
    pub fn update_listener(&mut self, mut pose: ListenerPose, level: Option<&BspLevel>) {
        if let Some(lvl) = level {
            pose.zone_index = lvl.zone_at(pose.position);
            let new_preset = ZoneReverbPreset::for_zone(lvl, pose.zone_index);
            if new_preset != self.current_reverb_preset {
                self.reverb_dsp.apply_preset(&new_preset);
                self.current_reverb_preset = new_preset.clone();
                self.pending_backend_cmds
                    .push(BackendAudioCmd::UpdateZoneReverb {
                        zone_index: pose.zone_index,
                        preset: new_preset,
                    });
            }
            for v in &mut self.voices {
                if v.attenuate {
                    v.occluded =
                        is_occluded_by_bsp(lvl, pose.position, v.position, v.occlusion);
                }
            }
        }
        if self.listener != pose {
            self.listener = pose;
            self.pending_backend_cmds
                .push(BackendAudioCmd::UpdateListener { pose });
        }
    }

    pub fn drain_backend_commands(&mut self) -> Vec<BackendAudioCmd> {
        std::mem::take(&mut self.pending_backend_cmds)
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.len()
    }

    pub fn active_music_count(&self) -> usize {
        self.music_tracks.len()
    }

    /// Renderiza `frames` estereo intercalados (`[L0, R0, L1, R1, ...]`) em software (usado por
    /// testes host-side para provar mixagem 3D, pan, atenuacao, reverb de zona, loop `.ogg` e categorias).
    pub fn mix_interleaved_stereo(&mut self, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * 2];
        if frames == 0 {
            return out;
        }
        let inv_sr = 1.0 / self.sample_rate as f32;
        let sfx_cat_gain = self.config.category_gain(SoundCategory::Sfx);
        let voice_cat_gain = self.config.category_gain(SoundCategory::Voice);
        let music_cat_gain = self.config.category_gain(SoundCategory::Music);

        for f in 0..frames {
            if self.flashbang_duck_remaining_s > 0.0 {
                self.flashbang_duck_remaining_s = (self.flashbang_duck_remaining_s - inv_sr).max(0.0);
            }
            let duck = if self.flashbang_duck_remaining_s > 0.0 {
                0.28
            } else {
                1.0
            };

            let mut dry_l = 0.0f32;
            let mut dry_r = 0.0f32;
            let mut reverb_send_sum = 0.0f32;

            // 1. Vozes SFX / Voice
            for v in &mut self.voices {
                let Some(buf) = self.sound_bank.get(&v.sound_key) else {
                    continue;
                };
                let total_frames = buf.frame_count();
                if total_frames == 0 {
                    continue;
                }
                if v.cursor_frames >= total_frames as f64 {
                    if v.looping {
                        v.cursor_frames %= total_frames as f64;
                    } else {
                        continue;
                    }
                }
                let (sl, sr_s) = sample_stereo_linear(buf, v.cursor_frames);
                v.cursor_frames += v.pitch as f64;

                let cat_gain = match v.category {
                    SoundCategory::Sfx => sfx_cat_gain * duck,
                    SoundCategory::Voice => voice_cat_gain * duck,
                    SoundCategory::Music => music_cat_gain,
                };
                let base_gain = v.volume * cat_gain;

                if v.attenuate && self.config.use_3d_sound {
                    let mono = (sl + sr_s) * 0.5;
                    let sp = compute_spatial_gain(
                        &self.listener,
                        v.position,
                        v.radius,
                        v.occluded,
                        self.config.reverse_stereo,
                    );
                    let raw_l = mono * base_gain * sp.left_gain;
                    let raw_r = mono * base_gain * sp.right_gain;
                    v.lp_state_l += sp.lowpass_factor * (raw_l - v.lp_state_l);
                    v.lp_state_r += sp.lowpass_factor * (raw_r - v.lp_state_r);
                    dry_l += v.lp_state_l;
                    dry_r += v.lp_state_r;
                    reverb_send_sum += mono * base_gain * sp.reverb_send;
                } else {
                    let (l, r) = if self.config.reverse_stereo {
                        (sr_s, sl)
                    } else {
                        (sl, sr_s)
                    };
                    dry_l += l * base_gain;
                    dry_r += r * base_gain;
                }
            }

            // 2. Trilhas de musica `.ogg` com loop e fade
            for m in &mut self.music_tracks {
                if (m.current_fade - m.fade_target).abs() > 1e-5 {
                    let step = m.fade_rate_per_sec * inv_sr;
                    if m.current_fade < m.fade_target {
                        m.current_fade = (m.current_fade + step).min(m.fade_target);
                    } else {
                        m.current_fade = (m.current_fade - step).max(m.fade_target);
                    }
                }
                let Some(buf) = self.sound_bank.get(&m.song_key) else {
                    continue;
                };
                let total_frames = buf.frame_count();
                if total_frames == 0 {
                    continue;
                }
                let loop_end = m.loop_end_frame.unwrap_or(total_frames).min(total_frames).max(1);
                let loop_start = m.loop_start_frame.min(loop_end.saturating_sub(1));
                if m.cursor_frames >= loop_end as f64 {
                    if m.looping {
                        let span = (loop_end - loop_start).max(1) as f64;
                        m.cursor_frames = loop_start as f64 + ((m.cursor_frames - loop_start as f64) % span);
                    } else {
                        continue;
                    }
                }
                let (ml, mr) = sample_stereo_linear(buf, m.cursor_frames);
                m.cursor_frames += m.pitch as f64;

                let mgain = m.volume_override * m.current_fade * music_cat_gain;
                if let Some((src_pos, src_rad)) = m.spatial_source {
                    let mono = (ml + mr) * 0.5;
                    let sp = compute_spatial_gain(
                        &self.listener,
                        src_pos,
                        src_rad,
                        false,
                        self.config.reverse_stereo,
                    );
                    dry_l += mono * mgain * sp.left_gain;
                    dry_r += mono * mgain * sp.right_gain;
                } else {
                    let (l, r) = if self.config.reverse_stereo {
                        (mr, ml)
                    } else {
                        (ml, mr)
                    };
                    dry_l += l * mgain;
                    dry_r += r * mgain;
                }
            }

            // 3. Reverb de zona (`UseEAX`)
            let (wet_l, wet_r) = if self.config.use_eax_reverb && !self.config.muted {
                self.reverb_dsp.process_stereo(reverb_send_sum)
            } else {
                (0.0, 0.0)
            };

            // Soft-clipping suave para evitar distorcao digital ao somar multiplas vozes.
            out[f * 2] = soft_limit(dry_l + wet_l);
            out[f * 2 + 1] = soft_limit(dry_r + wet_r);
        }

        // Limpa vozes e faixas encerradas.
        let bank = &self.sound_bank;
        self.voices.retain(|v| {
            v.looping
                || bank
                    .get(&v.sound_key)
                    .is_some_and(|b| v.cursor_frames < b.frame_count() as f64)
        });
        self.music_tracks
            .retain(|m| !(m.stop_when_faded && m.current_fade <= 1e-4));

        out
    }
}

fn normalize_sound_key(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

#[inline]
fn sample_stereo_linear(buf: &DecodedSound, pos: f64) -> (f32, f32) {
    let frames = buf.frame_count();
    if frames == 0 {
        return (0.0, 0.0);
    }
    let ch = buf.channels.max(1) as usize;
    let i0 = (pos.floor() as usize).min(frames - 1);
    let i1 = (i0 + 1).min(frames - 1);
    let frac = (pos - i0 as f64) as f32;
    if ch == 1 {
        let s = buf.samples[i0] + (buf.samples[i1] - buf.samples[i0]) * frac;
        (s, s)
    } else {
        let l0 = buf.samples[i0 * ch];
        let r0 = buf.samples[i0 * ch + 1];
        let l1 = buf.samples[i1 * ch];
        let r1 = buf.samples[i1 * ch + 1];
        (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
    }
}

#[inline]
fn soft_limit(x: f32) -> f32 {
    if x.abs() <= 0.85 {
        x
    } else {
        x.tanh()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_mixing_isolates_sfx_voice_and_music() {
        let mut engine = AudioEngine::new(22_050);
        engine.set_mix_config(AudioMixConfig {
            master_volume: 1.0,
            sfx_volume: 0.0,
            voice_volume: 1.0,
            music_volume: 0.0,
            use_3d_sound: false,
            use_eax_reverb: false,
            reverse_stereo: false,
            muted: false,
        });

        // Com SFX=0 e Music=0, apenas `SLOT_Talk` (Voice) deve gerar energia no mix!
        engine.play_sound(
            None,
            None,
            PlaySoundParams::sfx_3d("pistol_fire", [100.0, 0.0, 64.0], 1.0, 1.0, 1600.0),
        );
        engine.play_music(None, "ParadiseAmbient", 0.0, 1.0, None);
        let silent = engine.mix_interleaved_stereo(512);
        let sfx_energy: f32 = silent.iter().map(|s| s.abs()).sum();
        assert!(sfx_energy < 1e-5, "SFX e Music zerados devem produzir silencio, obtido {sfx_energy}");

        let mut talk = PlaySoundParams::ui_2d("dude_voice", 1.0);
        talk.slot = 5; // SLOT_Talk -> Voice
        talk.category = SoundCategory::from_ue_slot(talk.slot);
        assert_eq!(talk.category, SoundCategory::Voice);
        engine.play_sound(None, None, talk);

        let voiced = engine.mix_interleaved_stereo(1024);
        let voice_energy: f32 = voiced.iter().map(|s| s.abs()).sum();
        assert!(voice_energy > 5.0, "canal Voice ativo deve soar");
    }

    #[test]
    fn music_ogg_loops_seamlessly_past_track_end_and_fades_out() {
        let mut engine = AudioEngine::new(22_050);
        let handle = engine.play_music(None, "LoopTest", 0.0, 1.0, None);
        assert_eq!(engine.active_music_count(), 1);

        // A faixa padrao tem 4.0s (88_200 frames). Renderizamos 4.5s (99_225 frames) para cruzar a fronteira de loop.
        let rendered = engine.mix_interleaved_stereo(99_225);
        assert_eq!(engine.active_music_count(), 1, "musica em loop deve continuar ativa apos 4.5s");
        let tail_energy: f32 = rendered[rendered.len() - 2000..].iter().map(|s| s.abs()).sum();
        assert!(tail_energy > 1.0, "apos dar a volta no loop a musica continua tocando");

        // Fade-out rapido encerra a faixa.
        engine.stop_music(handle, 0.05);
        let _ = engine.mix_interleaved_stereo(4_000);
        assert_eq!(engine.active_music_count(), 0);
    }

    #[test]
    fn slot_override_and_no_override_match_ue2_semantics() {
        let mut engine = AudioEngine::new(22_050);
        let mut p1 = PlaySoundParams::sfx_3d("pistol_fire", [0.0, 0.0, 64.0], 1.0, 1.0, 1600.0);
        p1.owner_actor_id = 42;
        p1.slot = 3; // SLOT_Interact
        assert!(engine.play_sound(None, None, p1.clone()).is_some());
        assert_eq!(engine.active_voice_count(), 1);

        // `bNoOverride = true` no mesmo ator+slot nao interrompe o som em andamento.
        let mut p2 = p1.clone();
        p2.no_override = true;
        assert!(engine.play_sound(None, None, p2).is_none());
        assert_eq!(engine.active_voice_count(), 1);

        // `bNoOverride = false` substitui a voz existente do mesmo ator+slot.
        assert!(engine.play_sound(None, None, p1).is_some());
        assert_eq!(engine.active_voice_count(), 1);
    }
}
