//! Ponte entre a VM (`PlaySound`/`PlayMusic`) e o mixer (Fase 07).
//!
//! As funcoes nativas de audio do UE2 (`Actor.PlaySound`, `PlayOwnedSound`,
//! `PlayMusic`, `PlayMusicAttenuate`, `StopMusic`, `StopAllMusic`,
//! `GetSoundDuration`) rodam no motor em C++ no UE2 original. Na VM da Fase
//! 05 elas sao stubs (retornam sucesso sem tocar nada). Esta ponte implementa
//! o comportamento do motor em Rust puro:
//!
//! 1. le os argumentos com os defaults do UE2 (`Volume=TransientSoundVolume`,
//!    `Radius=TransientSoundRadius`, `Pitch=1`, `Slot=SLOT_None`);
//! 2. resolve o asset (`Sound'Footsteps.Walk1'` → caminho normalizado);
//! 3. escolhe a categoria pelo `ESoundSlot` (`SLOT_Talk` → Voz,
//!    `SLOT_Interface` → UI, resto → SFX);
//! 4. registra no [`Mixer`] (3D posicional quando `Attenuate`) e devolve o
//!    id/duracao que o script espera.
//!
//! O runtime guarda um [`AudioBridge`] ao lado da `VirtualMachine`; os
//! handlers de native que precisam de audio consultam a ponte via
//! `std::thread_local` (mesmo padrao usado pelo console/metricas), porque o
//! `NativeHandler` e `fn` sem acesso ao app.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::audio::codec::{silent_fallback, synth_beep, AudioCodec, AudioError, PcmBuffer};
use crate::audio::mixer::{
    distance, AudioCategory, MixCommand, Mixer, ReverbPreset, SoundBank, SoundEntry, SpatialMode,
};
use crate::renderer::math::Vec3;
use crate::vfs::Vfs;
use crate::vm::value::UValue;

/// `ESoundSlot` do UE2 (`Actor.uc`), na ordem do enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundSlot {
    None,
    Misc,
    Pain,
    Interact,
    Ambient,
    Talk,
    Interface,
}

impl SoundSlot {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Misc,
            2 => Self::Pain,
            3 => Self::Interact,
            4 => Self::Ambient,
            5 => Self::Talk,
            6 => Self::Interface,
            _ => Self::None,
        }
    }

    /// Categoria de mixagem correspondente.
    pub fn category(self) -> AudioCategory {
        match self {
            Self::Talk => AudioCategory::Voice,
            Self::Interface => AudioCategory::UI,
            _ => AudioCategory::Sfx,
        }
    }

    /// Prioridade de voz (maior vence o roubo).
    pub fn priority(self) -> u8 {
        match self {
            Self::Talk => 200,
            Self::Pain => 180,
            Self::Interface => 160,
            Self::Interact => 140,
            Self::Misc => 128,
            Self::Ambient => 60,
            Self::None => 100,
        }
    }
}

/// Argumentos resolvidos de um `PlaySound` UE2.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaySoundRequest {
    pub asset: String,
    pub slot: SoundSlot,
    /// Volume 0..1 (o UE2 usa 0..1 com `TransientSoundVolume` como default).
    pub volume: f32,
    /// Raio de audibilidade (`SoundRadius`).
    pub radius: f32,
    /// Pitch (1 = normal).
    pub pitch: f32,
    /// 3D posicional (`Attenuate`).
    pub attenuate: bool,
    /// `Sound` era `None` (nada a tocar).
    pub is_none: bool,
}

impl PlaySoundRequest {
    /// Extrai o caminho de asset de um `UValue` (`Object`/`AssetRef`/nome).
    pub fn asset_path(value: &UValue) -> Option<String> {
        match value {
            UValue::None => None,
            UValue::AssetRef { path, .. } => {
                if path.is_empty() {
                    None
                } else {
                    Some(path.clone())
                }
            }
            UValue::String(s) | UValue::Name(s) => {
                if s.trim().is_empty() {
                    None
                } else {
                    Some(s.trim().to_string())
                }
            }
            UValue::Object(id) => {
                if id.is_none() {
                    None
                } else {
                    Some(format!("Object{}", id.0))
                }
            }
            other => {
                let s = other.as_string();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            }
        }
    }

    /// Le os argumentos do `PlaySound` na ordem do fork, com os defaults do
    /// `Actor` (`TransientSoundVolume=0.5`, `TransientSoundRadius=256`,
    /// `SoundPitch=64`, `Attenuate=true` para `PlaySound`).
    pub fn from_args(args: &[UValue], default_volume: f32, default_radius: f32) -> Self {
        let asset = args.first().and_then(Self::asset_path).unwrap_or_default();
        let is_none = asset.is_empty();
        let slot = SoundSlot::from_u8(args.get(1).map(UValue::as_byte).unwrap_or(0));
        let volume = args
            .get(2)
            .filter(|v| !matches!(v, UValue::None))
            .map(|v| normalized_volume(v.as_float()))
            .unwrap_or(default_volume.clamp(0.0, 1.0));
        // Argumento 3 = `bNoOverride` (ignorado: sem slots exclusivos).
        let radius = args
            .get(4)
            .filter(|v| !matches!(v, UValue::None))
            .map(|v| v.as_float())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(default_radius.max(1.0));
        let pitch = args
            .get(5)
            .filter(|v| !matches!(v, UValue::None))
            .map(|v| v.as_float())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(1.0);
        let attenuate = args
            .get(6)
            .filter(|v| !matches!(v, UValue::None))
            .map(UValue::as_bool)
            .unwrap_or(true);
        Self {
            asset,
            slot,
            volume,
            radius,
            pitch,
            attenuate,
            is_none,
        }
    }

    /// Modo de espacializacao para o [`Mixer`] na posicao do emissor.
    pub fn spatial(&self, position: Vec3, occluded: bool) -> SpatialMode {
        if self.attenuate {
            SpatialMode::Positional {
                position,
                radius: self.radius,
                volume: self.volume,
                pitch: self.pitch,
                occluded,
            }
        } else {
            SpatialMode::Flat
        }
    }
}

/// Volume no estilo UE2: 0..1 direto; 1..255 tratado como byte/255.
pub fn normalized_volume(v: f32) -> f32 {
    if !v.is_finite() || v <= 0.0 {
        return 0.0;
    }
    if v > 1.0 {
        (v / 255.0).clamp(0.0, 1.0)
    } else {
        v
    }
}

/// Estado de audio do runtime: mixer + banco de sons + dados da zona.
#[derive(Debug, Clone)]
pub struct AudioBridge {
    pub mixer: Mixer,
    pub bank: SoundBank,
    /// Caminhos que falharam ao decodificar (evita tentar de novo a cada frame).
    failed: Vec<String>,
    /// Toca um beep de diagnostico quando um som falha (modo debug).
    pub debug_beeps: bool,
    /// Handle de musica atual (`PlayMusic` devolve este id para `StopMusic`).
    next_music_handle: i32,
    music_handles: Vec<i32>,
    /// Contador de sons silenciosos (fallback) para o HUD.
    pub silent_plays: u64,
    /// Reverb da zona atual (atualizado pelo loop com o BSP).
    zone_preset: ReverbPreset,
    /// Estatisticas de decodificacao.
    pub decoded: u64,
    pub decode_failures: u64,
    /// Bytes crus do `Sound`/`Music` para o `decodeAudioData` do navegador
    /// (chave = caminho do asset normalizado). No host fica so como diagnostico.
    raw_assets: BTreeMap<String, Vec<u8>>,
}

impl Default for AudioBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioBridge {
    pub fn new() -> Self {
        Self {
            mixer: Mixer::new(),
            bank: SoundBank::new(),
            failed: Vec::new(),
            debug_beeps: false,
            next_music_handle: 1,
            music_handles: Vec::new(),
            silent_plays: 0,
            zone_preset: ReverbPreset::Off,
            decoded: 0,
            decode_failures: 0,
            raw_assets: BTreeMap::new(),
        }
    }

    /// Registra um som decodificado no banco (com duracao e formato).
    pub fn register_decoded(&mut self, path: &str, buffer: &PcmBuffer) {
        self.bank.insert(SoundEntry {
            path: path.to_string(),
            sample_rate: buffer.sample_rate,
            channels: buffer.channels,
            duration: buffer.duration_seconds(),
            needs_browser_decode: matches!(buffer.codec, AudioCodec::Vorbis),
        });
        self.decoded += 1;
    }

    /// Registra um `Sound` que precisa do `decodeAudioData` do navegador.
    pub fn register_browser_decoded(
        &mut self,
        path: &str,
        sample_rate: u32,
        channels: u16,
        duration: f32,
    ) {
        self.bank.insert(SoundEntry {
            path: path.to_string(),
            sample_rate,
            channels,
            duration,
            needs_browser_decode: true,
        });
        self.decoded += 1;
    }

    /// Processa um `PlaySound`: toca via mixer e devolve o id da voz.
    ///
    /// Sons sem metadados no banco (pacotes ainda nao decodificados) tocam como
    /// fallback silencioso curto, para nao travar a logica do script.
    pub fn play_sound(&mut self, request: &PlaySoundRequest, position: Vec3) -> Option<u32> {
        if request.is_none || request.volume <= 0.0 {
            return None;
        }
        // Asset ainda sem metadados: o banco devolve o fallback de 250 ms. O
        // caminho normal e o `decode_object_for_browser` preencher antes.
        let occluded = self.failed.contains(&request.asset);
        let spatial = request.spatial(position, occluded);
        let id = self
            .mixer
            .play(request.asset.clone(), request.slot.category(), spatial);
        // Prioridade por slot (o roubo de voz usa esse campo).
        let priority = request.slot.priority();
        self.mixer.set_voice_priority(id, priority);
        // Duracao conhecida (banco) ou fallback curto (250 ms, como o stub).
        match self.bank.get(&request.asset) {
            Some(entry) => {
                let duration = entry.duration;
                self.mixer.set_voice_duration(id, duration);
                // Nome canonico do banco (o asset do script pode variar em
                // caixa: `footsteps/walk1` x `Footsteps.Walk1`).
                self.mixer.set_voice_asset(id, entry.path.clone());
            }
            None => {
                self.silent_plays += 1;
                self.mixer.set_voice_duration(id, 0.25);
                if self.debug_beeps {
                    self.mixer
                        .set_voice_asset(id, format!("beep:{}", request.asset));
                }
            }
        }
        Some(id)
    }

    /// Processa `PlayMusic`/`PlayMusicAttenuate` e devolve o handle do UE2.
    pub fn play_music(&mut self, song: &str, fade_in: f32, looping: bool) -> i32 {
        if song.trim().is_empty() {
            return 0;
        }
        self.mixer
            .play_music(song.trim().to_string(), looping, fade_in);
        // O mixer toca **uma** musica por vez: um novo `PlayMusic` invalida os
        // handles anteriores (um `StopMusic` velho nao derruba a musica nova).
        self.music_handles.clear();
        let handle = self.next_music_handle;
        self.next_music_handle = self.next_music_handle.wrapping_add(1).max(1);
        self.music_handles.push(handle);
        handle
    }

    /// `StopMusic(SongHandle, FadeOutTime)`.
    pub fn stop_music(&mut self, handle: i32, fade_out: f32) {
        if handle == 0 {
            return;
        }
        if self.music_handles.contains(&handle) {
            self.music_handles.retain(|&h| h != handle);
            self.mixer.stop_music(fade_out);
        }
    }

    /// `StopAllMusic(FadeOutTime)`.
    pub fn stop_all_music(&mut self, fade_out: f32) {
        self.music_handles.clear();
        self.mixer.stop_music(fade_out);
    }

    /// Guarda os bytes crus de um asset (para o `decodeAudioData`).
    ///
    /// O `.ogg`/Vorbis e o `.uax` comprimido so viram `AudioBuffer` no
    /// navegador; o app drena `raw_asset` + `pending_browser_decode` e chama
    /// `WebAudio::register_raw`/`decode_pending`.
    pub fn store_raw_asset(&mut self, path: &str, bytes: Vec<u8>) {
        let key = path.trim().to_string();
        if key.is_empty() || bytes.is_empty() {
            return;
        }
        self.raw_assets.insert(key.to_ascii_lowercase(), bytes);
    }

    /// Bytes crus de um asset, se guardados.
    pub fn raw_asset(&self, path: &str) -> Option<&[u8]> {
        self.raw_assets
            .get(&path.trim().to_ascii_lowercase())
            .map(|v| v.as_slice())
    }

    /// Todos os assets crus (o app leva isso para o `WebAudio` no boot).
    pub fn all_raw_assets(&self) -> Vec<(String, Vec<u8>)> {
        self.raw_assets
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// De quantos assets o navegador precisa para tocar som de verdade.
    pub fn browser_decode_worklist(&self) -> Vec<String> {
        let mut out: Vec<String> = self.bank.pending_browser_decode();
        out.extend(self.raw_assets.keys().cloned());
        out.sort();
        out.dedup();
        out
    }

    /// Atualiza a duracao de um asset depois do `decodeAudioData` do navegador.
    ///
    /// O `.ogg`/Vorbis nao e decodificado no host (ver `codec`), entao a
    /// duracao real so aparece quando o `AudioBuffer` nasce; sem isso
    /// `GetSoundDuration` responderia o default de 0.25 s e as vozes
    /// cortariam cedo.
    pub fn set_browser_duration(&mut self, asset: &str, duration: f32) -> bool {
        if !duration.is_finite() || duration <= 0.0 {
            return false;
        }
        let key = asset.trim();
        if key.is_empty() {
            return false;
        }
        if let Some(entry) = self.bank.get_mut(key) {
            entry.duration = duration;
            entry.needs_browser_decode = false;
            return true;
        }
        self.register_browser_decoded(key, 44100, 2, duration);
        true
    }

    /// `GetSoundDuration(Sound)`: duracao do banco ou o default do UE2 (0.25).
    pub fn sound_duration(&self, asset: &str) -> f32 {
        self.bank
            .get(asset)
            .map(|e| e.duration)
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(0.25)
    }

    /// Atualiza a zona (reverb) e o ouvinte a partir da camera.
    pub fn update_space(&mut self, zone_name: &str, listener: Vec3, yaw: i32) {
        let preset = ReverbPreset::from_zone_name(zone_name);
        if preset != self.zone_preset {
            self.zone_preset = preset;
            self.mixer.set_reverb(preset);
        }
        self.mixer.set_listener(listener, yaw);
    }

    /// Avanca o mixer e devolve os comandos para a camada Web Audio.
    pub fn tick(&mut self, dt: f32) -> Vec<MixCommand> {
        self.mixer.tick(dt);
        self.mixer.drain()
    }

    /// Marca um asset como falho (nao tenta decodificar de novo).
    pub fn mark_failed(&mut self, asset: &str, reason: &str) {
        let path = asset.to_string();
        if !self.failed.contains(&path) {
            self.failed.push(path);
        }
        self.decode_failures += 1;
        let _ = reason;
    }

    /// Decodifica e registra um `Sound` do pacote `.uax` (host/testes).
    pub fn decode_and_register(
        &mut self,
        path: &str,
        data: &crate::package::objects::SoundData,
    ) -> Result<(), AudioError> {
        match crate::audio::codec::decode_sound(data) {
            Ok(buffer) => {
                self.register_decoded(path, &buffer);
                Ok(())
            }
            Err(AudioError::Unsupported(_)) => {
                // Vorbis delegado: o navegador decodifica; o host usa fallback
                // silencioso para ainda ter duracao plausivel.
                let buf = silent_fallback(data.sample_rate.max(22050), data.channels.max(1), 0.25);
                self.register_decoded(path, &buf);
                Err(AudioError::Unsupported(data.format_tag.clone()))
            }
            Err(e) => {
                self.mark_failed(path, &e.to_string());
                Err(e)
            }
        }
    }

    /// `ESoundSlot` + voz para o HUD de debug (nome + ganho).
    pub fn hud_lines(&self) -> Vec<String> {
        let status = self.mixer.status();
        let mut out = vec![format!(
            "AUDIO {} v{} music={} rev={:?}",
            if status.muted { "MUTE" } else { "ON" },
            status.voices,
            status.music.as_deref().unwrap_or("-"),
            status.reverb
        )];
        out.push(format!(
            "BANK {} sons {:.1}s failures={}",
            self.bank.len(),
            self.bank.total_duration(),
            self.decode_failures
        ));
        out
    }

    /// Distancia ate um som (para debug).
    pub fn distance_to(&self, position: Vec3) -> f32 {
        distance(self.mixer.listener().position, position)
    }
}

thread_local! {
    /// Ponte ativa do thread do runtime (o `NativeHandler` e `fn` puro).
    static ACTIVE: RefCell<Option<Rc<RefCell<AudioBridge>>>> = const { RefCell::new(None) };
    /// VFS pendente para decodificar assets de audio sob demanda.
    static PENDING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Instala uma ponte no thread atual (chamado no boot do runtime).
///
/// A forma "owned" serve aos testes; o navegador usa [`install_shared`] para
/// que o `AudioDriver` e os handlers nativos (que sao `fn` sem estado) vejam o
/// **mesmo** mixer.
pub fn install(bridge: AudioBridge) {
    let shared = Rc::new(RefCell::new(bridge));
    install_shared(shared);
}

/// Instala uma ponte ja compartilhada (`Rc<RefCell<..>>`).
pub fn install_shared(bridge: Rc<RefCell<AudioBridge>>) {
    ACTIVE.with(|a| *a.borrow_mut() = Some(bridge));
}

/// Handle da ponte instalada (clone do `Rc`).
pub fn shared() -> Option<Rc<RefCell<AudioBridge>>> {
    ACTIVE.with(|a| a.borrow().clone())
}

/// Remove a ponte (testes / desligar audio).
pub fn uninstall() {
    ACTIVE.with(|a| *a.borrow_mut() = None);
}

/// Executa `f` com a ponte ativa, se houver.
///
/// Devolve `None` quando nao ha ponte **ou** quando ela ja esta emprestada
/// (o `try_borrow_mut` protege contra reentrada durante o `tick` da VM).
pub fn with_bridge<R>(f: impl FnOnce(&mut AudioBridge) -> R) -> Option<R> {
    let shared = ACTIVE.with(|a| a.borrow_mut().as_ref().map(|b| b.clone()))?;
    let mut guard = shared.try_borrow_mut().ok()?;
    Some(f(&mut guard))
}

/// Toca um som direto (usado pelos handlers nativos de audio).
pub fn emit_sound(request: &PlaySoundRequest, position: Vec3) {
    if request.is_none {
        return;
    }
    with_bridge(|b| {
        let _ = b.play_sound(request, position);
    });
}

/// Registra um asset pendente de decodificacao (feito pelo app no boot).
pub fn queue_decode(path: &str) {
    PENDING.with(|p| {
        let mut p = p.borrow_mut();
        if !p.iter().any(|e| e == path) {
            p.push(path.to_string());
        }
    });
}

/// Retira a lista de assets pendentes.
pub fn take_pending() -> Vec<String> {
    PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Resolve um `Sound` UE2 no VFS (`.uax`) e o decodifica para a ponte.
///
/// Caminhos aceitos: `Package.Object`, `Package.Object.uax`, `Sounds/X.wav`.
/// Devolve o `PcmBuffer` quando o formato e decodificavel no runtime; Vorbis
/// fica para o navegador (retorna `Unsupported`, mas registra metadados).
pub fn decode_object_from_vfs(
    bridge: &mut AudioBridge,
    vfs: &Vfs,
    asset: &str,
) -> Result<PcmBuffer, AudioError> {
    let asset = asset.trim();
    if asset.is_empty() {
        return Err(AudioError::Package("asset vazio".to_string()));
    }
    // 1. `Sound` direto em `.uax` visivel no VFS.
    let candidates = [
        format!("Sounds/{asset}.uax"),
        format!("{asset}.uax"),
        format!("Sounds/{asset}"),
        asset.to_string(),
    ];
    let mut pkg_bytes: Option<Vec<u8>> = None;
    for cand in &candidates {
        if let Some(bytes) = vfs.read(cand) {
            pkg_bytes = Some(bytes.to_vec());
            break;
        }
    }
    let Some(bytes) = pkg_bytes else {
        return Err(AudioError::Package(format!(
            "pacote de audio '{asset}' nao encontrado no VFS"
        )));
    };
    let pkg = crate::package::UPackage::parse(bytes)?;
    // 2. Objeto dentro do pacote (`Package.Object` -> `Object`).
    let short = asset.rsplit('.').next().unwrap_or(asset);
    let objects = pkg.list_objects();
    let mut chosen = None;
    for (idx, obj) in objects.iter().enumerate() {
        if obj.name.eq_ignore_ascii_case(short) || obj.name.eq_ignore_ascii_case(asset) {
            chosen = Some((idx, obj.class_name.clone()));
            break;
        }
    }
    let Some((idx, class_name)) = chosen else {
        return Err(AudioError::Package(format!(
            "objeto '{short}' ausente no pacote de audio"
        )));
    };
    let export_bytes = pkg.export_bytes(idx)?;
    if class_name.eq_ignore_ascii_case("Music") {
        let music = crate::package::objects::MusicData::parse(export_bytes)?;
        let info = crate::audio::codec::inspect_music(&music)?;
        bridge.register_browser_decoded(
            asset,
            info.sample_rate,
            info.channels,
            info.duration_seconds,
        );
        return Err(AudioError::Unsupported(format!(
            "musica vorbis {:.1}s (decodeAudioData)",
            info.duration_seconds
        )));
    }
    let sound = crate::package::objects::SoundData::parse(export_bytes)?;
    // Vorbis delegado: decodifica o `.ogg` para metadados.
    let codec = AudioCodec::from_tag(&sound.format_tag);
    if matches!(codec, AudioCodec::Vorbis) {
        if let Ok(info) = crate::audio::codec::parse_ogg(&sound.payload) {
            bridge.register_browser_decoded(
                asset,
                info.sample_rate,
                info.channels,
                info.duration_seconds,
            );
            return Err(AudioError::Unsupported(
                "sound vorbis (decodeAudioData)".to_string(),
            ));
        }
    }
    let buffer = crate::audio::codec::decode_sound(&sound)?;
    bridge.register_decoded(asset, &buffer);
    Ok(buffer)
}

/// Decodifica um `Sound`/`Music` do VFS e guarda o payload para o navegador.
///
/// Diferente de [`decode_object_from_vfs`], esta funcao **nunca** descarta o
/// payload: mesmo quando o host nao decodifica (Vorbis/ADPCM do codigo), os
/// bytes do `.ogg`/`.wav` vao para [`AudioBridge::store_raw_asset`], que e o
/// que a camada Web Audio precisa para o `decodeAudioData`.
///
/// Devolve `Ok(())` quando o asset entrou (decodificado no host ou guardado
/// para o navegador) e `Err` com o motivo quando nem o pacote foi encontrado.
pub fn decode_object_for_browser(
    bridge: &mut AudioBridge,
    vfs: &Vfs,
    asset: &str,
) -> Result<(), AudioError> {
    let asset = asset.trim();
    if asset.is_empty() {
        return Err(AudioError::Package("asset vazio".to_string()));
    }
    // Raw OGG files are mounted directly by the site asset manifest, in
    // addition to Music exports stored inside UE2 packages.
    for candidate in [
        asset.to_string(),
        format!("Music/{asset}"),
        format!("Music/{asset}.ogg"),
    ] {
        if let Some(bytes) = vfs.read(&candidate) {
            if let Ok(info) = crate::audio::codec::parse_ogg(bytes) {
                bridge.store_raw_asset(asset, bytes.to_vec());
                bridge.register_browser_decoded(
                    asset,
                    info.sample_rate,
                    info.channels,
                    info.duration_seconds,
                );
                return Ok(());
            }
        }
    }
    let short = asset.rsplit('.').next().unwrap_or(asset);
    // `TestAudio.Footstep` = objeto `Footstep` no pacote `TestAudio`: o `.uax`
    // pode estar pelo nome do pacote (`Sounds/TestAudio.uax`) ou pelo nome do
    // objeto (`Sounds/Footstep.uax`) — o fork usa as duas formas.
    let package = asset.rsplit_once('.').map(|(pkg, _)| pkg).unwrap_or(asset);
    let package_short = package.rsplit('/').next().unwrap_or(package);
    let candidates = [
        format!("Sounds/{short}.uax"),
        format!("Sounds/{package_short}.uax"),
        format!("Music/{package_short}.uax"),
        format!("Music/{short}.uax"),
        format!("Sounds/{asset}.uax"),
        format!("{package_short}.uax"),
        format!("{asset}.uax"),
        format!("Sounds/{short}"),
        format!("Sounds/{package_short}"),
        format!("Music/{package_short}"),
        format!("Sounds/{asset}"),
        package_short.to_string(),
        asset.to_string(),
    ];
    let mut pkg_bytes: Option<Vec<u8>> = None;
    for cand in &candidates {
        if let Some(bytes) = vfs.read(cand) {
            pkg_bytes = Some(bytes.to_vec());
            break;
        }
    }
    let Some(bytes) = pkg_bytes else {
        return Err(AudioError::Package(format!(
            "pacote de audio '{asset}' nao encontrado no VFS"
        )));
    };
    let pkg = crate::package::UPackage::parse(bytes)?;
    let objects = pkg.list_objects();
    let mut chosen = None;
    for (idx, obj) in objects.iter().enumerate() {
        if obj.name.eq_ignore_ascii_case(short) || obj.name.eq_ignore_ascii_case(asset) {
            chosen = Some((idx, obj.class_name.clone()));
            break;
        }
    }
    let Some((idx, class_name)) = chosen else {
        return Err(AudioError::Package(format!(
            "objeto '{short}' ausente no pacote de audio"
        )));
    };
    let export_bytes = pkg.export_bytes(idx)?;

    if class_name.eq_ignore_ascii_case("Music") {
        let music = crate::package::objects::MusicData::parse(export_bytes)?;
        // `.ogg` inteiro pronto para o `decodeAudioData`.
        let ogg = extract_ogg(&music.payload).unwrap_or_else(|| music.payload.clone());
        bridge.store_raw_asset(asset, ogg);
        if let Ok(info) = crate::audio::codec::parse_ogg(&music.payload) {
            bridge.register_browser_decoded(
                asset,
                info.sample_rate,
                info.channels,
                info.duration_seconds,
            );
        }
        return Ok(());
    }

    let sound = crate::package::objects::SoundData::parse(export_bytes)?;
    match crate::audio::codec::decode_sound(&sound) {
        Ok(buffer) => {
            bridge.register_decoded(asset, &buffer);
            // O navegador toca o OGG/WAV cru (melhor qualidade que o ADPCM
            // interpolado); guardamos o payload quando ele e um container
            // reconhecivel.
            if let Some(payload) = browser_playable_payload(&sound.payload) {
                bridge.store_raw_asset(asset, payload);
            }
            Ok(())
        }
        Err(AudioError::Unsupported(_)) => {
            if let Some(info) = crate::audio::codec::parse_ogg(&sound.payload)
                .ok()
                .or_else(|| info_from_container(&sound.payload))
            {
                bridge.register_browser_decoded(
                    asset,
                    info.sample_rate,
                    info.channels,
                    info.duration_seconds,
                );
            }
            bridge.store_raw_asset(asset, sound.payload.clone());
            Ok(())
        }
        Err(e) => {
            bridge.mark_failed(asset, &e.to_string());
            Err(e)
        }
    }
}

/// Extrai o `.ogg` de dentro de um payload (alguns `Music` vem com cabecalho
/// UE2 antes do container).
fn extract_ogg(payload: &[u8]) -> Option<Vec<u8>> {
    let pos = payload.windows(4).position(|w| w == b"OggS")?;
    Some(payload[pos..].to_vec())
}

/// Devolve o payload quando o navegador consegue decodifica-lo diretamente.
fn browser_playable_payload(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.len() < 12 {
        return None;
    }
    // RIFF/WAVE.
    if &payload[0..4] == b"RIFF" && &payload[8..12] == b"WAVE" {
        return Some(payload.to_vec());
    }
    // OGG (com ou sem prefixo).
    if let Some(ogg) = extract_ogg(payload) {
        return Some(ogg);
    }
    None
}

/// Metadados `(sample_rate, channels, duration)` de um container sem decoder
/// no host (fallback do `.wav` cru).
fn info_from_container(payload: &[u8]) -> Option<crate::audio::codec::OggInfo> {
    if payload.len() < 44 || &payload[0..4] != b"RIFF" {
        return None;
    }
    let channels = u16::from_le_bytes([payload[22], payload[23]]).max(1);
    let rate = u32::from_le_bytes([payload[24], payload[25], payload[26], payload[27]]).max(1);
    let bits = u16::from_le_bytes([payload[34], payload[35]]).max(8) as u32;
    let data_bytes = (payload.len().saturating_sub(44)) as u32;
    let frames = data_bytes / (channels as u32 * (bits / 8).max(1));
    Some(crate::audio::codec::OggInfo {
        sample_rate: rate,
        channels,
        duration_seconds: frames as f32 / rate as f32,
        page_count: 0,
        has_loop_tags: false,
        crc_errors: 0,
    })
}

/// Conveniencia: sintetiza um beep (debug de audio no navegador).
pub fn debug_beep_asset() -> String {
    let beep = synth_beep(22050, 1, 440.0, 0.12);
    format!("beep:{:.1}s", beep.duration_seconds())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::objects::SoundData;

    fn req(asset: &str) -> PlaySoundRequest {
        PlaySoundRequest {
            asset: asset.to_string(),
            slot: SoundSlot::Misc,
            volume: 1.0,
            radius: 500.0,
            pitch: 1.0,
            attenuate: true,
            is_none: false,
        }
    }

    #[test]
    fn sound_slot_maps_to_category_and_priority() {
        assert_eq!(SoundSlot::Talk.category(), AudioCategory::Voice);
        assert_eq!(SoundSlot::Interface.category(), AudioCategory::UI);
        assert_eq!(SoundSlot::Pain.category(), AudioCategory::Sfx);
        assert!(SoundSlot::Talk.priority() > SoundSlot::Misc.priority());
        assert_eq!(SoundSlot::from_u8(5), SoundSlot::Talk);
        assert_eq!(SoundSlot::from_u8(200), SoundSlot::None);
    }

    #[test]
    fn play_sound_args_follow_ue_contract() {
        let args = vec![
            UValue::AssetRef {
                class_name: "Sound".to_string(),
                path: "Footsteps.Walk1".to_string(),
            },
            UValue::Byte(5),      // SLOT_Talk
            UValue::Float(0.8),   // Volume
            UValue::Bool(false),  // bNoOverride
            UValue::Float(900.0), // Radius
            UValue::Float(1.25),  // Pitch
            UValue::Bool(true),   // Attenuate
        ];
        let r = PlaySoundRequest::from_args(&args, 0.5, 256.0);
        assert_eq!(r.asset, "Footsteps.Walk1");
        assert_eq!(r.slot, SoundSlot::Talk);
        assert!((r.volume - 0.8).abs() < 1e-6);
        assert!((r.radius - 900.0).abs() < 1e-6);
        assert!((r.pitch - 1.25).abs() < 1e-6);
        assert!(r.attenuate);
        assert!(!r.is_none);
    }

    #[test]
    fn play_sound_defaults_come_from_transient_props() {
        let args = vec![UValue::String("A.B".to_string())];
        let r = PlaySoundRequest::from_args(&args, 0.35, 384.0);
        assert!((r.volume - 0.35).abs() < 1e-6);
        assert!((r.radius - 384.0).abs() < 1e-6);
        assert!((r.pitch - 1.0).abs() < 1e-6);
        assert!(r.attenuate, "PlaySound attenua por padrao");
    }

    #[test]
    fn volume_255_is_normalized() {
        assert!((normalized_volume(255.0) - 1.0).abs() < 1e-6);
        assert!((normalized_volume(190.0) - 190.0 / 255.0).abs() < 1e-6);
        assert_eq!(normalized_volume(-1.0), 0.0);
        assert_eq!(normalized_volume(f32::NAN), 0.0);
        assert!((normalized_volume(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn play_sound_registers_voice_and_default_duration() {
        let mut bridge = AudioBridge::new();
        bridge.update_space("Room", [0.0, 0.0, 0.0], 0);
        let id = bridge
            .play_sound(&req("Footsteps.Walk1"), [10.0, 0.0, 0.0])
            .expect("voz criada");
        assert_eq!(bridge.mixer.voices().len(), 1);
        let voice = bridge.mixer.voices().iter().find(|v| v.id == id).unwrap();
        assert_eq!(voice.duration, Some(0.25));
        assert_eq!(voice.priority, SoundSlot::Misc.priority());
        assert_eq!(bridge.silent_plays, 1);
        // Nada a tocar quando o asset e None.
        let mut none_req = req("");
        none_req.is_none = true;
        assert!(bridge.play_sound(&none_req, [0.0, 0.0, 0.0]).is_none());
    }

    #[test]
    fn known_bank_entry_sets_real_duration() {
        let mut bridge = AudioBridge::new();
        let buf = crate::audio::codec::synth_beep(22050, 1, 440.0, 0.5);
        bridge.register_decoded("Footsteps.Walk1", &buf);
        assert!((bridge.sound_duration("Footsteps.Walk1") - 0.5).abs() < 0.01);
        assert!((bridge.sound_duration("Desconhecido") - 0.25).abs() < 1e-6);
        bridge.play_sound(&req("footsteps/walk1"), [0.0, 0.0, 0.0]);
        let voice = bridge.mixer.voices().first().unwrap();
        assert!(voice.duration.unwrap() > 0.4);
    }

    #[test]
    fn music_handles_start_and_stop() {
        let mut bridge = AudioBridge::new();
        let h1 = bridge.play_music("Music.Monday", 0.5, true);
        assert!(h1 > 0);
        assert_eq!(bridge.mixer.music_asset(), Some("Music.Monday"));
        let h2 = bridge.play_music("Music.Tuesday", 0.0, true);
        assert_ne!(h1, h2);
        bridge.stop_music(h1, 0.3);
        // h1 nao estava mais tocando (trocado por h2): nada acontece.
        assert_eq!(bridge.mixer.music_asset(), Some("Music.Tuesday"));
        bridge.stop_music(h2, 0.3);
        assert_eq!(bridge.mixer.music_asset(), None);
        assert_eq!(bridge.play_music("", 0.0, true), 0);
    }

    #[test]
    fn stop_all_music_clears_handles() {
        let mut bridge = AudioBridge::new();
        bridge.play_music("A", 0.0, true);
        bridge.stop_all_music(1.0);
        assert_eq!(bridge.mixer.music_asset(), None);
        // Handle antigo nao derruba musica nova.
        let h = bridge.play_music("B", 0.0, true);
        bridge.stop_all_music(0.0);
        assert_eq!(bridge.mixer.music_asset(), None);
        assert!(h > 0);
    }

    #[test]
    fn zone_change_updates_reverb_once() {
        let mut bridge = AudioBridge::new();
        bridge.update_space("SewerTunnel", [0.0, 0.0, 0.0], 0);
        assert_eq!(bridge.mixer.reverb, ReverbPreset::Cave);
        bridge.mixer.drain();
        bridge.update_space("SewerTunnel", [1.0, 0.0, 0.0], 0);
        let cmds = bridge.mixer.drain();
        assert!(!cmds.iter().any(|c| matches!(c, MixCommand::Reverb { .. })));
    }

    #[test]
    fn decode_sound_data_registers_metadata() {
        let mut bridge = AudioBridge::new();
        // 1 s de PCM 16-bit mono. A heuristica do `Sound` sem campo de bits
        // so decide 16 bits quando o payload e multiplo de `2*canais`, entao
        // os 22050 bytes "crus" seriam lidos como 8-bit (1 s, mas metade do
        // rate). Um payload de verdade vem em pares.
        let data = SoundData {
            format_tag: "PCM".to_string(),
            sample_rate: 22050,
            channels: 1,
            payload: vec![0u8; 22050 * 2],
        };
        bridge
            .decode_and_register("Test.Sound", &data)
            .expect("PCM decodifica");
        // O banco normaliza `.`/`/` e caixa (`Test.Sound` -> `test/sound`).
        let entry = bridge
            .bank
            .get("Test.Sound")
            .or_else(|| bridge.bank.get("test.sound"))
            .unwrap();
        assert_eq!(entry.sample_rate, 22050);
        assert!((entry.duration - 1.0).abs() < 0.1);
        assert!(!entry.needs_browser_decode);
    }

    #[test]
    fn tick_returns_mixer_commands() {
        let mut bridge = AudioBridge::new();
        bridge.play_sound(&req("X"), [10.0, 0.0, 0.0]);
        let cmds = bridge.tick(0.016);
        assert!(!cmds.is_empty());
        assert!(cmds.iter().any(|c| matches!(c, MixCommand::Update { .. })));
    }

    #[test]
    fn hud_lines_include_status() {
        let mut bridge = AudioBridge::new();
        bridge.play_sound(&req("A"), [0.0, 0.0, 0.0]);
        let lines = bridge.hud_lines();
        assert!(lines[0].contains("AUDIO"));
        assert!(lines[1].contains("BANK"));
    }

    #[test]
    fn install_and_uninstall_thread_bridge() {
        install(AudioBridge::new());
        assert!(with_bridge(|b| b.bank.len()).is_some());
        emit_sound(&req("A"), [0.0, 0.0, 0.0]);
        let voices = with_bridge(|b| b.mixer.voices().len()).unwrap();
        assert_eq!(voices, 1);
        uninstall();
        assert!(with_bridge(|_| ()).is_none());
        // Sem ponte, emitir nao entra em pânico.
        emit_sound(&req("A"), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn pending_decode_queue_dedups() {
        queue_decode("A.B");
        queue_decode("A.B");
        queue_decode("C.D");
        let pending = take_pending();
        assert_eq!(pending.len(), 2);
        assert!(take_pending().is_empty());
    }
}
