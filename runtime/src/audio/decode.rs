//! Decodificacao de audio de assets UE2 (Fase 07) — logica pura.
//!
//! O `UPackage` ja sabe extrair `SoundData` (`Engine/Classes/Sound.uc`,
//! `.uax`) e `MusicData` (`.umx`/`.ogg`), ver `package::objects`. Este modulo
//! transforma esse payload no que a Web Audio API precisa:
//!
//! * **PCM 8/16 bits** (`Sound.Format == "PCM"`) -> `AudioBuffer`
//!   (intercalado, normalizado para f32);
//! * **OGG Vorbis** -> o payload e entregue cru para
//!   `AudioContext.decodeAudioData` (o navegador decodifica; so as
//!   informacoes de cabecalho sao lidas aqui para duracao/canais/taxa);
//! * **MP3/ADPCM/UMX** -> marcados como "passar para o navegador" com o MIME
//!   correto.
//!
//! Tambem calcula o `num_samples` para `GetSoundDuration` (native da VM) e o
//! `ESoundSlot` do UE2 (`SLOT_None`..`SLOT_Interface`), que define o modelo
//! de atenuacao padrao.

use std::collections::BTreeMap;

/// `ESoundSlot` do UE2 (`Engine/Classes/Actor.uc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundSlot {
    None,
    Ambient,
    Weapon,
    Voice,
    UnrealRadius,
    VoiceRadius,
    QuietRadius,
    Damaged,
    Interface,
}

impl SoundSlot {
    /// Converte o inteiro do bytecode (`PlaySound(Snd, Slot, ...)`).
    pub fn from_int(v: u8) -> Self {
        match v {
            1 => Self::Ambient,
            2 => Self::Weapon,
            3 => Self::Voice,
            4 => Self::UnrealRadius,
            5 => Self::VoiceRadius,
            6 => Self::QuietRadius,
            7 => Self::Damaged,
            8 => Self::Interface,
            _ => Self::None,
        }
    }

    pub fn as_int(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Ambient => 1,
            Self::Weapon => 2,
            Self::Voice => 3,
            Self::UnrealRadius => 4,
            Self::VoiceRadius => 5,
            Self::QuietRadius => 6,
            Self::Damaged => 7,
            Self::Interface => 8,
        }
    }

    /// Raio padrao quando o UnrealScript chama `PlaySound` sem `Radius`.
    pub fn default_radius(self) -> f32 {
        match self {
            Self::None | Self::Interface => 0.0,
            Self::Ambient => 3000.0,
            Self::Weapon => 1500.0,
            Self::Voice | Self::VoiceRadius => 2000.0,
            Self::UnrealRadius => 1200.0,
            Self::QuietRadius => 600.0,
            Self::Damaged => 1200.0,
        }
    }

    /// `true` quando o som e 2D (sem atenuacao).
    pub fn is_2d(self) -> bool {
        matches!(self, Self::None | Self::Interface)
    }

    /// Categoria de mixagem correspondente.
    pub fn category(self) -> crate::audio::AudioCategory {
        use crate::audio::AudioCategory;
        match self {
            Self::Voice | Self::VoiceRadius => AudioCategory::Voice,
            Self::Ambient => AudioCategory::Ambient,
            Self::Interface | Self::None => AudioCategory::Ui,
            _ => AudioCategory::Sfx,
        }
    }

    /// Prioridade (para o pool de vozes).
    pub fn priority(self) -> u8 {
        match self {
            Self::Voice | Self::VoiceRadius => 200,
            Self::Weapon => 180,
            Self::Damaged => 190,
            Self::Ambient => 40,
            Self::QuietRadius => 30,
            Self::UnrealRadius => 100,
            Self::Interface => 220,
            Self::None => 60,
        }
    }
}

/// Formato de amostra do `Sound` UE2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    /// 8 bits sem sinal (PCM do UE2).
    Pcm8,
    /// 16 bits little-endian com sinal (PCM do UE2).
    Pcm16,
    /// OGG Vorbis (`.ogg`, ou `Sound.Format == "OGG"`).
    OggVorbis,
    /// MP3 (`.mp3`).
    Mp3,
    /// ADPCM (`.wav`/`.umx`, `Sound.Format == "ADPCM"`).
    Adpcm,
    /// Formato desconhecido (passthrough).
    Unknown,
}

impl SampleFormat {
    /// Deduz o formato a partir da string `Sound.Format` do pacote UE2.
    pub fn from_ue_format(tag: &str) -> Self {
        match tag.trim().to_ascii_uppercase().as_str() {
            "PCM" => Self::Pcm16,
            "PCM8" | "PCM_8" => Self::Pcm8,
            "OGG" | "OGG-VORBIS" | "VORBIS" => Self::OggVorbis,
            "MP3" => Self::Mp3,
            "ADPCM" | "ADPCM16" => Self::Adpcm,
            _ => Self::Unknown,
        }
    }

    /// MIME para `AudioContext.decodeAudioData`.
    pub fn mime(self) -> &'static str {
        match self {
            Self::OggVorbis => "audio/ogg",
            Self::Mp3 => "audio/mpeg",
            Self::Pcm8 | Self::Pcm16 => "audio/wav",
            Self::Adpcm => "audio/wav",
            Self::Unknown => "application/octet-stream",
        }
    }

    /// `true` quando o payload precisa ir cru para o navegador decodificar.
    pub fn needs_browser_decode(self) -> bool {
        matches!(self, Self::OggVorbis | Self::Mp3)
    }
}

/// Erro de decodificacao.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDecodeError(pub String);

impl std::fmt::Display for AudioDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for AudioDecodeError {}

/// Payload decodificado para a Web Audio API.
#[derive(Debug, Clone, PartialEq)]
pub enum DecodedAudio {
    /// PCM pronto para `AudioBuffer.copyToChannel` (intercalado, -1..1).
    Pcm {
        sample_rate: u32,
        channels: u16,
        /// Amostras intercaladas (`frames * channels`).
        samples: Vec<f32>,
    },
    /// Payload comprimido: passar para `decodeAudioData` com o MIME.
    Encoded {
        mime: &'static str,
        bytes: Vec<u8>,
        /// Duracao estimada (0 quando desconhecida antes do decode).
        duration_s: f32,
    },
}

impl DecodedAudio {
    /// Numero de frames de audio.
    pub fn frames(&self) -> usize {
        match self {
            Self::Pcm {
                channels, samples, ..
            } => {
                if *channels == 0 {
                    0
                } else {
                    samples.len() / *channels as usize
                }
            }
            Self::Encoded { duration_s, .. } => (*duration_s * 48000.0).max(0.0) as usize,
        }
    }

    /// Duracao em segundos (0 quando desconhecida sem decode).
    pub fn duration_s(&self) -> f32 {
        match self {
            Self::Pcm {
                sample_rate,
                samples,
                channels,
            } => {
                if *sample_rate == 0 || *channels == 0 {
                    0.0
                } else {
                    samples.len() as f32 / (*channels as f32 * *sample_rate as f32)
                }
            }
            Self::Encoded { duration_s, .. } => *duration_s,
        }
    }

    pub fn channels(&self) -> u16 {
        match self {
            Self::Pcm { channels, .. } => *channels,
            Self::Encoded { .. } => 2,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        match self {
            Self::Pcm { sample_rate, .. } => *sample_rate,
            Self::Encoded { .. } => 44_100,
        }
    }
}

/// Decodifica o payload cru de um `Sound` UE2.
///
/// O payload segue o layout "WAVE" do UE2: 16 bytes de cabecalho
/// (`u16 FormatTag, u16 Channels, u32 SamplesPerSec, u32 AvgBytesPerSec,
/// u16 BlockAlign, u16 BitsPerSample`) seguido das amostras — exatamente o
/// que `USound` grava depois de `ULinker` remover o RIFF.
pub fn decode_ue_sound_payload(
    format_tag: &str,
    payload: &[u8],
) -> Result<DecodedAudio, AudioDecodeError> {
    // Assinatura OGG: "OggS".
    if payload.starts_with(b"OggS") {
        let info = parse_ogg_info(payload).unwrap_or_default();
        return Ok(DecodedAudio::Encoded {
            mime: SampleFormat::OggVorbis.mime(),
            bytes: payload.to_vec(),
            duration_s: info.duration_s,
        });
    }
    // Assinatura RIFF (WAV completo em alguns pacotes).
    if payload.len() > 12 && &payload[0..4] == b"RIFF" && &payload[8..12] == b"WAVE" {
        if let Some((rate, channels, samples)) = decode_riff_wav(payload) {
            return Ok(DecodedAudio::Pcm {
                sample_rate: rate,
                channels,
                samples,
            });
        }
    }
    // Assinatura MP3 (frame sync 0xFFEx/0xFFFx ou tag ID3).
    if payload.starts_with(b"ID3") || (payload.len() > 2 && payload[0] == 0xFF && payload[1] & 0xE0 == 0xE0)
    {
        return Ok(DecodedAudio::Encoded {
            mime: SampleFormat::Mp3.mime(),
            bytes: payload.to_vec(),
            duration_s: 0.0,
        });
    }

    let fmt = SampleFormat::from_ue_format(format_tag);
    if payload.len() < 16 {
        return Err(AudioDecodeError(format!(
            "payload curto demais para o cabecalho UE2 ({} bytes)",
            payload.len()
        )));
    }
    let read_u16 = |o: usize| u16::from_le_bytes([payload[o], payload[o + 1]]);
    let read_u32 = |o: usize| {
        u32::from_le_bytes([payload[o], payload[o + 1], payload[o + 2], payload[o + 3]])
    };
    let _format_tag = read_u16(0);
    let channels = read_u16(2).max(1);
    let sample_rate = read_u32(4).max(1);
    let _avg_bytes = read_u32(8);
    let _block_align = read_u16(12);
    let bits = read_u16(14);
    let data = &payload[16..];

    let effective = match (fmt, bits) {
        (SampleFormat::Pcm8, _) => SampleFormat::Pcm8,
        (SampleFormat::Pcm16, 8) => SampleFormat::Pcm8,
        (SampleFormat::Pcm16, _) => SampleFormat::Pcm16,
        (SampleFormat::OggVorbis, _) | (SampleFormat::Mp3, _) => {
            return Ok(DecodedAudio::Encoded {
                mime: fmt.mime(),
                bytes: payload.to_vec(),
                duration_s: 0.0,
            })
        }
        (_, 8) => SampleFormat::Pcm8,
        _ => SampleFormat::Pcm16,
    };

    let samples = match effective {
        SampleFormat::Pcm8 => data
            .iter()
            .map(|&b| (b as f32 - 128.0) / 128.0)
            .collect::<Vec<f32>>(),
        SampleFormat::Pcm16 => {
            let n = data.len() / 2;
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let v = i16::from_le_bytes([data[i * 2], data[i * 2 + 1]]);
                out.push(v as f32 / 32768.0);
            }
            out
        }
        _ => {
            return Err(AudioDecodeError(format!(
                "formato de amostra nao suportado no payload PCM ({bits} bits)"
            )))
        }
    };

    Ok(DecodedAudio::Pcm {
        sample_rate,
        channels,
        samples,
    })
}

/// Informacoes de cabecalho de um fluxo OGG Vorbis (sem decodificar).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OggInfo {
    pub channels: u16,
    pub sample_rate: u32,
    pub duration_s: f32,
}

/// Le `vorbis`/`OggS` o suficiente para canais, taxa e duracao aproximada.
pub fn parse_ogg_info(bytes: &[u8]) -> Option<OggInfo> {
    if bytes.len() < 64 || &bytes[0..4] != b"OggS" {
        return None;
    }
    // Identificacao do pacote Vorbis: "\x01vorbis" em algum lugar dos
    // primeiros 256 bytes do fluxo.
    let head_end = bytes.len().min(1024);
    let pos = bytes[..head_end]
        .windows(7)
        .position(|w| w == b"\x01vorbis")?;
    let p = pos + 7;
    if p + 12 > bytes.len() {
        return None;
    }
    let channels = bytes[p + 4] as u16;
    let sample_rate =
        u32::from_le_bytes([bytes[p + 5], bytes[p + 6], bytes[p + 7], bytes[p + 8]]);
    // Duracao: procura o ultimo "OggS" e usa o granule position (offset 6..14).
    let mut duration = 0.0;
    if sample_rate > 0 {
        if let Some(last) = bytes.windows(4).rposition(|w| w == b"OggS") {
            if last + 14 <= bytes.len() {
                let granule = u64::from_le_bytes([
                    bytes[last + 6],
                    bytes[last + 7],
                    bytes[last + 8],
                    bytes[last + 9],
                    bytes[last + 10],
                    bytes[last + 11],
                    bytes[last + 12],
                    bytes[last + 13],
                ]);
                let g = granule & 0x0FFF_FFFF_FFFF_FFFF;
                if g > 0 {
                    duration = g as f32 / sample_rate as f32;
                }
            }
        }
    }
    Some(OggInfo {
        channels,
        sample_rate,
        duration_s: duration,
    })
}

/// Decodifica um WAV RIFF completo (usado por `.ogg`/`.wav` em mods e por
/// `Sound.Format == "PCM"` com cabecalho completo).
fn decode_riff_wav(bytes: &[u8]) -> Option<(u32, u16, Vec<f32>)> {
    let mut pos = 12usize;
    let mut channels = 1u16;
    let mut rate = 44_100u32;
    let mut bits = 16u16;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body = pos + 8;
        if id == b"fmt " && body + 16 <= bytes.len() {
            channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]).max(1);
            rate = u32::from_le_bytes([
                bytes[body + 4],
                bytes[body + 5],
                bytes[body + 6],
                bytes[body + 7],
            ])
            .max(1);
            bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
        } else if id == b"data" {
            let end = (body + size).min(bytes.len());
            let data = &bytes[body..end];
            let samples = if bits == 8 {
                data.iter().map(|&b| (b as f32 - 128.0) / 128.0).collect()
            } else {
                let n = data.len() / 2;
                (0..n)
                    .map(|i| i16::from_le_bytes([data[i * 2], data[i * 2 + 1]]) as f32 / 32768.0)
                    .collect()
            };
            return Some((rate, channels, samples));
        }
        pos = body + size + (size & 1);
    }
    None
}

/// Tabela de sons/musicas conhecidos extraida dos `.int` do fork.
///
/// Serve para resolver `PlaySound(Sound'P2Sound.Impact.Sledge.1', ...)` (o
/// nome chega como `String`/`Name` no bytecode) no asset empacotado no VFS.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundCatalog {
    /// Nome normalizado -> caminho no VFS.
    entries: BTreeMap<String, String>,
}

impl SoundCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Normaliza um nome de objeto UE2 (`Package.Group.Name`).
    pub fn normalize(name: &str) -> String {
        let trimmed = name.trim().trim_matches('"').trim_matches('\'');
        trimmed
            .split('.')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(".")
            .to_ascii_lowercase()
    }

    /// Registra um asset; o caminho e o do VFS (`"Sounds/Impact.uax"`).
    pub fn insert(&mut self, object_name: &str, vfs_path: &str) {
        self.entries
            .insert(Self::normalize(object_name), vfs_path.to_string());
    }

    /// Resolve um nome para o caminho do pacote que o contem.
    pub fn resolve(&self, object_name: &str) -> Option<&str> {
        let key = Self::normalize(object_name);
        if let Some(hit) = self.entries.get(&key) {
            return Some(hit);
        }
        // Fallback: o nome do pacote e o primeiro segmento.
        let pkg = key.split('.').next()?;
        if pkg.is_empty() {
            return None;
        }
        // O nome do pacote sozinho (`Impact`) aponta para o arquivo que o
        // contem (`Sounds/Impact.uax`), o que cobre `PlaySound(Sound'Impact..')`
        // quando os nomes das exportacoes nao estao indexados.
        if let Some(hit) = self.entries.get(pkg) {
            return Some(hit);
        }
        self.entries
            .iter()
            .find(|(k, _)| k.starts_with(&format!("{pkg}.")))
            .map(|(_, v)| v.as_str())
    }

    /// Monta o catalogo a partir dos pacotes de som presentes no VFS
    /// (`Sounds/*.uax`, `Music/*.ogg` e `.umx`).
    ///
    /// O nome do objeto e derivado do pacote + grupo + nome do arquivo, o que
    /// cobre o padrao `Package.Group.Name` usado pelo fork. Sons embutidos em
    /// `.uax` nao sao enumerados individualmente (o indice de exportacao vem
    /// do `package::objects::SoundData`); o fallback por pacote do
    /// [`SoundCatalog::resolve`] cobre esses casos.
    pub fn from_vfs(vfs: &crate::vfs::Vfs) -> Self {
        let mut catalog = Self::new();
        let mut add = |path: &str| {
            let lower = path.to_ascii_lowercase();
            let Some(pos) = lower.rfind('/') else {
                return;
            };
            let (dir, file) = path.split_at(pos + 1);
            let Some((stem, _ext)) = file.rsplit_once('.') else {
                return;
            };
            // O pacote UE2 e o nome do arquivo (`Sounds/Impact.uax` ->
            // `Impact`); um subdiretorio vira grupo (`Sounds/Weapons/Gun.uax`
            // -> `Weapons.Gun`).
            let parent = dir.trim_end_matches('/').rsplit('/').next().unwrap_or("");
            let group = if parent.eq_ignore_ascii_case("sounds")
                || parent.eq_ignore_ascii_case("music")
            {
                ""
            } else {
                parent
            };
            let object = if group.is_empty() {
                stem.to_string()
            } else {
                format!("{group}.{stem}")
            };
            catalog.insert(&object, path);
            // Aliases: nome do arquivo sozinho (`Sledge`), `Dir.Stem`
            // (`Music.City`) e o nome completo do grupo (`Weapons.Gun`).
            catalog.insert(stem, path);
            if !parent.is_empty() {
                catalog.insert(&format!("{parent}.{stem}"), path);
            }
        };
        for path in vfs.list("") {
            let lower = path.to_ascii_lowercase();
            let audio = lower.ends_with(".uax")
                || lower.ends_with(".ogg")
                || lower.ends_with(".umx");
            if audio {
                add(&path);
            }
        }
        catalog
    }

    /// Duracao conhecida de um asset (sem decodificar), quando registrada.
    pub fn duration_of(&self, _asset: &str) -> Option<f32> {
        // As duracoes vem do `decode_ue_sound_payload` no carregamento; o
        // catalogo guarda apenas o mapeamento nome -> caminho.
        None
    }

    /// Numero de assets registrados.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Monta uma `Voice` de [`crate::audio`] a partir dos argumentos do native
/// `Actor.PlaySound`.
#[allow(clippy::too_many_arguments)]
pub fn voice_for_play_sound(
    asset: impl Into<String>,
    slot: SoundSlot,
    location: [f32; 3],
    volume: f32,
    radius: f32,
    pitch: f32,
    looping: bool,
) -> crate::audio::Voice {
    let r = if radius > 0.0 {
        radius
    } else {
        slot.default_radius()
    };
    let mut v = crate::audio::Voice::new(0, asset, slot.category())
        .at(location[0], location[1], location[2])
        .with_volume(volume)
        .with_radius(r)
        .with_pitch(pitch)
        .with_priority(slot.priority())
        .looping(looping);
    if slot.is_2d() {
        // Slots 2D (`SLOT_None`, `SLOT_Interface`) nao sofrem atenuacao por
        // distancia: raio 0 desliga o modelo de distancia.
        v.radius = 0.0;
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ue_pcm16_payload(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&1u16.to_le_bytes()); // format tag = PCM
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        out.extend_from_slice(&(channels * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn pcm16_roundtrip_produces_normalized_samples() {
        let payload = ue_pcm16_payload(22050, 2, &[0, 16384, -16384, 32767]);
        let d = decode_ue_sound_payload("PCM", &payload).unwrap();
        match &d {
            DecodedAudio::Pcm {
                sample_rate,
                channels,
                samples,
            } => {
                assert_eq!(*sample_rate, 22050);
                assert_eq!(*channels, 2);
                assert_eq!(samples.len(), 4);
                assert!((samples[0]).abs() < 1e-6);
                assert!((samples[1] - 0.5).abs() < 1e-3);
                assert!((samples[2] + 0.5).abs() < 1e-3);
                assert!((samples[3] - 0.9999).abs() < 1e-3);
            }
            _ => panic!("esperava PCM"),
        }
        // 4 amostras intercaladas em 2 canais = 2 frames.
        assert!((d.duration_s() - 2.0 / 22050.0).abs() < 1e-6);
        assert_eq!(d.frames(), 2);
    }

    #[test]
    fn pcm8_is_unsigned_centered() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&1u16.to_le_bytes());
        payload.extend_from_slice(&1u16.to_le_bytes());
        payload.extend_from_slice(&8000u32.to_le_bytes());
        payload.extend_from_slice(&8000u32.to_le_bytes());
        payload.extend_from_slice(&1u16.to_le_bytes());
        payload.extend_from_slice(&8u16.to_le_bytes());
        payload.extend_from_slice(&[128, 0, 255]);
        let d = decode_ue_sound_payload("PCM", &payload).unwrap();
        match d {
            DecodedAudio::Pcm { samples, .. } => {
                assert!(samples[0].abs() < 1e-6);
                assert!((samples[1] + 1.0).abs() < 1e-6);
                assert!((samples[2] - 0.9921875).abs() < 1e-3);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn short_payload_is_an_error() {
        let err = decode_ue_sound_payload("PCM", &[1, 2, 3]).unwrap_err();
        assert!(err.0.contains("curto"));
    }

    #[test]
    fn ogg_payload_is_passthrough_with_mime() {
        // Cabecalho minimo de identificacao Vorbis.
        let mut bytes = vec![0u8; 128];
        bytes[0..4].copy_from_slice(b"OggS");
        bytes[28..35].copy_from_slice(b"\x01vorbis");
        bytes[28 + 7 + 4] = 2; // canais
        bytes[28 + 7 + 5..28 + 7 + 9].copy_from_slice(&44100u32.to_le_bytes());
        let d = decode_ue_sound_payload("OGG", &bytes).unwrap();
        match d {
            DecodedAudio::Encoded { mime, duration_s, .. } => {
                assert_eq!(mime, "audio/ogg");
                assert_eq!(duration_s, 0.0);
            }
            _ => panic!("esperava passthrough"),
        }
    }

    #[test]
    fn ogg_info_reads_channels_and_rate() {
        let mut bytes = vec![0u8; 4096];
        bytes[0..4].copy_from_slice(b"OggS");
        bytes[28..35].copy_from_slice(b"\x01vorbis");
        let p = 35;
        bytes[p + 4] = 6;
        bytes[p + 5..p + 9].copy_from_slice(&48000u32.to_le_bytes());
        // Ultima pagina com granule de 48000*3 s.
        let last = bytes.len() - 64;
        bytes[last..last + 4].copy_from_slice(b"OggS");
        bytes[last + 6..last + 14].copy_from_slice(&144_000u64.to_le_bytes());
        let info = parse_ogg_info(&bytes).unwrap();
        assert_eq!(info.channels, 6);
        assert_eq!(info.sample_rate, 48_000);
        assert!((info.duration_s - 3.0).abs() < 1e-3);
        assert!(parse_ogg_info(b"nope").is_none());
    }

    #[test]
    fn riff_wav_is_decoded() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&0u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&22050u32.to_le_bytes());
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        let data: Vec<u8> = [1000i16, -1000]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        let d = decode_ue_sound_payload("", &wav).unwrap();
        match d {
            DecodedAudio::Pcm {
                sample_rate,
                channels,
                samples,
            } => {
                assert_eq!(sample_rate, 22050);
                assert_eq!(channels, 1);
                assert_eq!(samples.len(), 2);
                assert!(samples[0] > 0.0 && samples[1] < 0.0);
            }
            _ => panic!("esperava WAV PCM"),
        }
    }

    #[test]
    fn mp3_payload_is_passthrough() {
        let bytes = [b'I', b'D', b'3', 0, 0, 0, 0, 0, 0, 0];
        let d = decode_ue_sound_payload("", &bytes).unwrap();
        match d {
            DecodedAudio::Encoded { mime, .. } => assert_eq!(mime, "audio/mpeg"),
            _ => panic!(),
        }
    }

    #[test]
    fn sound_slot_roundtrip_and_defaults() {
        for i in 0..=8u8 {
            assert_eq!(SoundSlot::from_int(i).as_int(), i);
        }
        assert_eq!(SoundSlot::from_int(200), SoundSlot::None);
        assert!(SoundSlot::None.is_2d());
        assert!(SoundSlot::Interface.is_2d());
        assert!(!SoundSlot::Weapon.is_2d());
        assert_eq!(SoundSlot::Voice.category(), crate::audio::AudioCategory::Voice);
        assert_eq!(SoundSlot::Ambient.category(), crate::audio::AudioCategory::Ambient);
        assert_eq!(SoundSlot::Weapon.category(), crate::audio::AudioCategory::Sfx);
        assert!(SoundSlot::Voice.priority() > SoundSlot::Ambient.priority());
        assert_eq!(SoundSlot::None.default_radius(), 0.0);
    }

    #[test]
    fn format_tags_map_to_mimes() {
        assert_eq!(SampleFormat::from_ue_format("OGG"), SampleFormat::OggVorbis);
        assert_eq!(SampleFormat::from_ue_format("pcm"), SampleFormat::Pcm16);
        assert_eq!(SampleFormat::from_ue_format("ADPCM"), SampleFormat::Adpcm);
        assert_eq!(SampleFormat::from_ue_format("weird"), SampleFormat::Unknown);
        assert!(SampleFormat::OggVorbis.needs_browser_decode());
        assert!(!SampleFormat::Pcm16.needs_browser_decode());
    }

    #[test]
    fn catalog_resolves_by_package_prefix() {
        let mut c = SoundCatalog::new();
        c.insert("P2Sounds.Impact.Sledge", "Sounds/P2Sounds.uax");
        assert_eq!(c.resolve("P2Sounds.Impact.Sledge"), Some("Sounds/P2Sounds.uax"));
        assert_eq!(c.resolve("p2sounds.impact.sledge"), Some("Sounds/P2Sounds.uax"));
        // Fallback pelo pacote.
        assert_eq!(c.resolve("P2Sounds.Outro"), Some("Sounds/P2Sounds.uax"));
        assert_eq!(c.resolve("Desconhecido.X"), None);
        assert_eq!(c.len(), 1);
        assert!(!c.is_empty());
        // Aspas e espacos sao normalizados.
        assert_eq!(SoundCatalog::normalize("  'P2Sounds.Impact.Sledge' "), "p2sounds.impact.sledge");
    }

    #[test]
    fn play_sound_builds_positional_voice() {
        let v = voice_for_play_sound("A.b", SoundSlot::Weapon, [10.0, 20.0, 30.0], 0.5, 0.0, 1.2, false);
        assert_eq!(v.category, crate::audio::AudioCategory::Sfx);
        assert_eq!(v.position, [10.0, 20.0, 30.0]);
        assert_eq!(v.volume, 0.5);
        assert_eq!(v.radius, SoundSlot::Weapon.default_radius());
        assert!((v.pitch - 1.2).abs() < 1e-6);
        // Slot 2D (interface) nao tem atenuacao por distancia nem posicao.
        let v2 = voice_for_play_sound("a", SoundSlot::Interface, [0.0; 3], 1.0, 500.0, 1.0, false);
        assert_eq!(v2.radius, 0.0);
        assert!(!v2.category.is_positional());
    }
}
