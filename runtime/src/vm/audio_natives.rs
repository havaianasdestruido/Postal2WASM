//! Natives de audio (Fase 07).
//!
//! Os `native final function` de som/musica de `Engine/Classes/Actor.uc`
//! precisam de estado (o [`AudioEngine`]); como o [`NativeRegistry`] guarda
//! apenas `fn` ponteiros, o mixer vive em [`VirtualMachine`] e estes handlers
//! apenas o consultam.
//!
//! Contrato do UE2 reproduzido aqui ([`Actor.uc`][actor]):
//!
//! ```text
//! PlaySound(Sound, optional ESoundSlot Slot, optional float Volume,
//!           optional bool bNoOverride, optional float Radius,
//!           optional float Pitch, optional bool Attenuate,
//!           optional bool bAllowPause, optional bool bMaxPriority)
//! PlayOwnedSound(... mesmos argumentos ...)
//! PlayFlashbangSound(Sound, optional float OverrideDuration)
//! GetSoundDuration(sound Sound) -> float
//! PlayMusic(string Song, float FadeInTime, optional float VolumeOverride,
//!           optional bool bAllowPause) -> int
//! PlayMusicAttenuate(string Song, float FadeInTime, optional float Volume,
//!           optional float Radius, optional float Pitch,
//!           optional float VolumeOverride, optional bool bAllowPause,
//!           optional bool bLegacy) -> int
//! StopMusic(int SongHandle, float FadeOutTime)
//! StopAllMusic(float FadeOutTime)
//! ```
//!
//! [actor]: https://github.com/havaianasdestruido/p2unrealscript

use crate::audio::decode::{voice_for_play_sound, SoundCatalog, SoundSlot};
use crate::audio::{AudioCategory, AudioEngine, Listener, Voice};
use crate::vfs::Vfs;
use crate::vm::natives::NativeOutcome;
use crate::vm::value::{ObjectId, UValue};
use crate::vm::VirtualMachine;

/// Resolve um argumento `sound`/`string` no caminho de audio do VFS.
///
/// O argumento pode chegar como `Object` (referencia a um objeto `Sound` do
/// pacote `.uax`) ou como `String`/`Name` (`"P2Sounds.Impact.Sledge"`). Nos
/// dois casos o catalogo resolve o caminho dentro do VFS.
pub fn resolve_sound_asset(vm: &VirtualMachine, catalog: &SoundCatalog, value: &UValue) -> Option<String> {
    match value {
        UValue::Object(id) if id.is_some() => {
            let name = vm
                .heap
                .get(*id)
                .map(|o| o.name.clone())
                .unwrap_or_default();
            let class = vm
                .heap
                .get(*id)
                .map(|o| o.class_name.clone())
                .unwrap_or_default();
            let full = if class.is_empty() {
                name.clone()
            } else {
                format!("{class}.{name}")
            };
            catalog
                .resolve(&full)
                .or_else(|| catalog.resolve(&name))
                .map(|s| s.to_string())
        }
        UValue::Object(_) | UValue::None => None,
        _ => {
            let s = value.as_string();
            catalog
                .resolve(&s)
                .or_else(|| catalog.resolve(&SoundCatalog::normalize(&s)))
                .map(|p| p.to_string())
                .or_else(|| (!s.is_empty()).then_some(s))
        }
    }
}

/// Duracao em segundos de um asset (do catalogo/decoder) ou o default do UE2.
fn sound_duration_for(asset: &str, catalog: &SoundCatalog) -> f32 {
    catalog
        .duration_of(asset)
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(0.25)
}

/// Executa `PlaySound`/`PlayOwnedSound`/`PlayFlashbangSound`.
fn play_sound_impl(
    vm: &mut VirtualMachine,
    this: ObjectId,
    args: &[UValue],
    flashbang: bool,
) -> NativeOutcome {
    let catalog = vm.audio_catalog.clone();
    let asset = match args.first() {
        Some(v) => resolve_sound_asset(vm, &catalog, v),
        None => None,
    };
    let Some(asset) = asset else {
        return NativeOutcome::void();
    };

    // Posicao: do proprio ator (`Location`) — `PlayOwnedSound` idem no UE2.
    let location = vm
        .get_object_property(this, "Location")
        .map(|v| {
            let (x, y, z) = v.as_vector();
            [x, y, z]
        })
        .unwrap_or([0.0; 3]);

    let (slot, volume, radius, pitch) = if flashbang {
        // `PlayFlashbangSound` nao tem slot/volume: toca no maximo e com
        // prioridade alta (o UE2 abaixa o resto do mix).
        (SoundSlot::Damaged, 1.0, 4000.0, 1.0)
    } else {
        let slot = SoundSlot::from_int(args.get(1).map(|v| v.as_int().clamp(0, 8) as u8).unwrap_or(0));
        let volume = args
            .get(2)
            .filter(|v| !matches!(v, UValue::None))
            .map(|v| v.as_float())
            .unwrap_or(1.0);
        let radius = args
            .get(4)
            .filter(|v| !matches!(v, UValue::None))
            .map(|v| v.as_float())
            .unwrap_or(0.0);
        let pitch = args
            .get(5)
            .filter(|v| !matches!(v, UValue::None))
            .map(|v| v.as_float())
            .unwrap_or(1.0);
        (slot, volume, radius, pitch)
    };

    let mut voice: Voice = voice_for_play_sound(&asset, slot, location, volume, radius, pitch, false);
    if flashbang {
        voice.priority = 15;
        voice.category = AudioCategory::Sfx;
    }
    let listener = vm.audio_listener();
    let _ = listener;
    vm.audio
        .as_mut()
        .and_then(|engine| engine.play(voice))
        .or_else(|| {
            // Sem mixer ainda: registra a requisicao para o HUD/teste.
            vm.audio_requests.push(asset.clone());
            None
        });
    if flashbang {
        vm.audio_requests.push(format!("flashbang:{asset}"));
    }
    NativeOutcome::void()
}

impl VirtualMachine {
    /// Listener derivado da camera/pawn atual (para 3D e 2D).
    pub fn audio_listener(&self) -> Listener {
        let pc = self.local_player_controller;
        if !pc.is_some() {
            return Listener::default();
        }
        // `PlayerController.GetPlayerViewPoint`.
        let (loc, rot) = (
            self.get_object_property(pc, "Location")
                .map(|v| v.as_vector())
                .unwrap_or((0.0, 0.0, 0.0)),
            self.get_object_property(pc, "Rotation")
                .map(|v| v.as_rotator())
                .unwrap_or((0, 0, 0)),
        );
        Listener::from_camera([loc.0, loc.1, loc.2], rot)
    }

    /// Garante que o mixer existe (criado no boot, com os volumes do INI).
    pub fn ensure_audio_engine(&mut self) -> &mut AudioEngine {
        if self.audio.is_none() {
            let mut engine = AudioEngine::new();
            if let Some(text) = self.ini
                .get_value("Postal2", "Audio.ALAudioSubsystem", "MasterVolume") {
                if let Ok(v) = text.trim().parse::<f32>() {
                    engine.settings.set_master(v);
                }
            }
            if let Some(text) = self.ini
                .get_value("Postal2", "Audio.ALAudioSubsystem", "MusicVolume") {
                if let Ok(v) = text.trim().parse::<f32>() {
                    engine.settings.set_volume(AudioCategory::Music, v);
                }
            }
            self.audio = Some(engine);
        }
        self.audio.as_mut().expect("audio criado acima")
    }

    /// Avanca o mixer em `dt` segundos e devolve o snapshot para o backend.
    pub fn step_audio(&mut self, dt: f32) -> Option<crate::audio::MixSnapshot> {
        let listener = self.audio_listener();
        let engine = self.audio.as_mut()?;
        Some(engine.mix_step(dt, &listener, &[]))
    }

    /// Registra a tabela de sons do VFS (chamada no boot e ao trocar de mapa).
    pub fn rebuild_audio_catalog(&mut self, vfs: &Vfs) {
        self.audio_catalog = SoundCatalog::from_vfs(vfs);
        if let Some(cat) = self.audio.as_mut() {
            let _ = cat;
        }
    }

    /// Define o reverb da zona corrente (`ZoneInfo.ZoneEffect`).
    pub fn set_zone_reverb_from(
        &mut self,
        fields: &std::collections::BTreeMap<String, f32>,
    ) {
        let target = AudioEngine::reverb_from_i3dl2(fields);
        if let Some(engine) = self.audio.as_mut() {
            engine.set_zone_reverb(target);
        }
    }
}

/// Handlers registrados em [`crate::vm::natives::NativeRegistry`].
///
/// Chamado por [`VirtualMachine::load_builtin_stubs`] **depois** dos stubs, para
/// substituir as versoes que devolviam constantes por implementacoes ligadas ao
/// [`AudioEngine`].
pub fn register_audio_natives(registry: &mut crate::vm::natives::NativeRegistry) {
    registry.register("Actor", "PlaySound", |vm, _vfs, this, args| {
        Ok(play_sound_impl(vm, this, args, false))
    });
    registry.register("Actor", "PlayOwnedSound", |vm, _vfs, this, args| {
        Ok(play_sound_impl(vm, this, args, false))
    });
    registry.register("Actor", "PlayFlashbangSound", |vm, _vfs, this, args| {
        Ok(play_sound_impl(vm, this, args, true))
    });
    registry.register("Actor", "DemoPlaySound", |vm, _vfs, this, args| {
        Ok(play_sound_impl(vm, this, args, false))
    });
    registry.register("Actor", "GetSoundDuration", |vm, _vfs, _this, args| {
        let catalog = vm.audio_catalog.clone();
        let asset = args
            .first()
            .and_then(|v| resolve_sound_asset(vm, &catalog, v))
            .unwrap_or_default();
        Ok(NativeOutcome::val(UValue::Float(sound_duration_for(
            &asset, &catalog,
        ))))
    });
    registry.register("Actor", "PlayMusic", |vm, _vfs, _this, args| {
        let song = args.first().map(UValue::as_string).unwrap_or_default();
        let fade = arg_float_or(args, 1, 0.0);
        let ok = vm.ensure_audio_engine().play_music(song, 0.0, fade);
        Ok(NativeOutcome::val(UValue::Int(if ok { 1 } else { 0 })))
    });
    registry.register("Actor", "PlayMusicAttenuate", |vm, _vfs, _this, args| {
        // `PlayMusicAttenuate` toca a mesma faixa, mas com atenuacao 3D a
        // partir de `this.Location` (usada por jukeboxes/radios do jogo).
        let song = args.first().map(UValue::as_string).unwrap_or_default();
        let fade = arg_float_or(args, 1, 0.0);
        let radius = arg_float_or(args, 3, 0.0);
        let ok = vm.ensure_audio_engine().play_music(song, 0.0, fade);
        if radius > 0.0 {
            if let Some(engine) = vm.audio.as_mut() {
                engine.set_music_attenuation(radius);
            }
        }
        Ok(NativeOutcome::val(UValue::Int(if ok { 1 } else { 0 })))
    });
    registry.register("Actor", "StopMusic", |vm, _vfs, _this, args| {
        let fade = arg_float_or(args, 1, 0.0);
        if let Some(engine) = vm.audio.as_mut() {
            engine.stop_music(fade);
        }
        vm.music_requests.push("stop".to_string());
        Ok(NativeOutcome::void())
    });
    registry.register("Actor", "StopAllMusic", |vm, _vfs, _this, args| {
        let fade = arg_float_or(args, 0, 0.0);
        if let Some(engine) = vm.audio.as_mut() {
            engine.stop_music(fade);
        }
        vm.music_requests.push("stop_all".to_string());
        Ok(NativeOutcome::void())
    });
}

fn arg_float_or(args: &[UValue], i: usize, default: f32) -> f32 {
    match args.get(i) {
        Some(v) if !matches!(v, UValue::None) => v.as_float(),
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_slot_defaults_follow_the_fork_header() {
        // `ESoundSlot` do `Actor.uc`: 0=SLOT_None ... 8=SLOT_Interface.
        assert_eq!(SoundSlot::from_int(0), SoundSlot::None);
        assert_eq!(SoundSlot::from_int(8), SoundSlot::Interface);
        // Slot invalido cai em `None` (2D).
        assert_eq!(SoundSlot::from_int(200), SoundSlot::None);
    }

    #[test]
    fn duration_default_is_the_ue2_fallback() {
        let catalog = SoundCatalog::new();
        assert_eq!(sound_duration_for("qualquer", &catalog), 0.25);
    }

    #[test]
    fn float_args_accept_none_as_default() {
        let args = vec![UValue::None, UValue::Float(2.5)];
        assert_eq!(arg_float_or(&args, 0, 1.0), 1.0);
        assert_eq!(arg_float_or(&args, 1, 1.0), 2.5);
        assert_eq!(arg_float_or(&args, 9, 0.75), 0.75);
    }
}
