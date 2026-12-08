//! Decodificacao de audio (Fase 07) — `.uax` (UE2 `Sound`/`Music`) e `.ogg`.
//!
//! O UE2 guarda dois tipos de objeto de audio nos pacotes `.uax`:
//!
//! * **`Sound`** — [`SoundData`](crate::package::objects::SoundData): tag de
//!   formato, taxa, canais e os bytes crus. Os formatos reais do Postal 2 sao
//!   PCM 8/16 bits, **Xbox ADPCM**, **Xbox WMA** (raro) e o formato "vorbis
//!   delegado" (a tag aponta para um `.ogg` interno).
//! * **`Music`** — [`MusicData`](crate::package::objects::MusicData): codec
//!   (`OGG`) + payload, usado nas musicas com stream.
//!
//! Este modulo faz o parse **puro** (host-testavel) de:
//!
//! * PCM (`PCM`/tag vazia, 8/16 bits, mono/estereo) → `f32` intercalado;
//! * ADPCM do Xbox (blocos de 36 amostras por canal, o mesmo do UE2/Xbox);
//! * container **Ogg** (paginas, CRC, granule) + o pacote **Vorbis** de
//!   identificacao (taxa, canais) — os *pacotes de audio* sao decodificados
//!   pelo navegador (`decodeAudioData`) ou pelo `AudioWorklet`, entao aqui
//!   extraimos os metadados e o comprimento para loop/duracao.
//!
//! O resultado alimenta [`crate::audio::mixer`] (efeitos) e os sons posicionais
//! do renderer; o caminho Web Audio fica em [`crate::audio::browser`]
//! (`wasm32`).

use crate::package::objects::{MusicData, SoundData};
use crate::package::PackageError;

/// Formato detectado de um `Sound`/`Music` UE2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    /// PCM sem compressao (8 ou 16 bits).
    Pcm,
    /// ADPCM do Xbox (blocos de 36 amostras).
    XboxAdpcm,
    /// Vorbis/OGG (payload completo, decodificado pelo navegador).
    Vorbis,
    /// WMA do Xbox (nao decodificavel no navegador; fallback silencioso).
    XboxWma,
    /// Desconhecido (payload opaco; o mixer toca silencio).
    Unknown,
}

impl AudioCodec {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pcm => "PCM",
            Self::XboxAdpcm => "XboxADPCM",
            Self::Vorbis => "Vorbis",
            Self::XboxWma => "XboxWMA",
            Self::Unknown => "Unknown",
        }
    }

    /// Interpreta a tag `Format` do objeto UE2 (`Sound.Format`/`Music.Codec`).
    pub fn from_tag(tag: &str) -> Self {
        let t = tag.trim();
        if t.eq_ignore_ascii_case("pcm") || t.is_empty() || t.eq_ignore_ascii_case("raw") {
            return Self::Pcm;
        }
        let lower = t.to_ascii_lowercase();
        if lower.contains("adpcm") || lower.contains("xboxadpcm") || lower.contains("xbox_adpcm") {
            return Self::XboxAdpcm;
        }
        if lower.contains("ogg") || lower.contains("vorbis") {
            return Self::Vorbis;
        }
        if lower.contains("wma") {
            return Self::XboxWma;
        }
        // "Xbox" puro aparece em alguns pacotes: o payload comeca com o
        // cabecalho WMA ou com os blocos ADPCM; decide pelo magic.
        if lower.contains("xbox") {
            return Self::XboxWma;
        }
        Self::Unknown
    }
}

/// Faixa de audio decodificada em `f32` (intercalado, `-1..1`).
#[derive(Debug, Clone, PartialEq)]
pub struct PcmBuffer {
    pub sample_rate: u32,
    pub channels: u16,
    /// Amostras intercaladas por canal.
    pub samples: Vec<f32>,
    pub codec: AudioCodec,
    /// `true` quando o resultado foi sintetizado (fallback de codec ausente).
    pub synthesized: bool,
}

impl PcmBuffer {
    pub fn frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }

    pub fn duration_seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames() as f32 / self.sample_rate as f32
        }
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Amostra de um canal em um frame (com bounds check).
    pub fn sample(&self, frame: usize, channel: u16) -> f32 {
        if self.channels == 0 {
            return 0.0;
        }
        let idx = frame * self.channels as usize + channel as usize;
        self.samples.get(idx).copied().unwrap_or(0.0)
    }
}

/// Erro de decodificacao (mensagem legivel para o console).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    /// Objeto UE2 invalido.
    Package(String),
    /// Formato sem suporte (WMA etc.): usar [`silent_fallback`].
    Unsupported(String),
    /// Payload corrompido.
    Corrupt(String),
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Package(s) => write!(f, "pacote de audio invalido: {s}"),
            Self::Unsupported(s) => write!(f, "formato de audio sem suporte: {s}"),
            Self::Corrupt(s) => write!(f, "audio corrompido: {s}"),
        }
    }
}

impl From<PackageError> for AudioError {
    fn from(e: PackageError) -> Self {
        Self::Package(format!("{e}"))
    }
}

/// PCM 8 bits sem sinal -> `f32` `-1..1` (centro em 128).
fn pcm_u8_to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes
        .iter()
        .map(|&b| (b as f32 - 128.0) / 128.0)
        .collect()
}

/// PCM 16 bits little-endian com sinal -> `f32` `-1..1`.
fn pcm_i16_to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
        .collect()
}

/// Tabela de coeficientes do ADPCM do Xbox (mesma do `xadpcm`).
const XADPCM_COEFFS: [i32; 16] = [
    0, 0, 0x100, 0, 0x200, -0x100, 0x100, -0x100, 0x200, -0x200, 0x0E0, -0x0F0, 0x1C0, -0x1C0,
    0x120, -0x140,
];

/// Decodifica um bloco ADPCM do Xbox (36 amostras por canal, 4 bits).
///
/// Formato do bloco (por canal): 4 bytes de cabecalho (`i16` preditor +
/// `i16` indice de passo), 32 bytes com 36 amostras de 4 bits (as primeiras 4
/// amostras de 4 bits sao descartadas) e um byte de padding.
fn decode_xbox_adpcm_channel(block: &[u8], out: &mut Vec<f32>) -> Result<(), AudioError> {
    if block.len() < 36 {
        return Err(AudioError::Corrupt(
            "bloco ADPCM do Xbox menor que 36 bytes".to_string(),
        ));
    }
    let predictor = i16::from_le_bytes([block[0], block[1]]) as i32;
    let step_index = (block[2] as usize) & 0x0F;
    let mut coeff1 = XADPCM_COEFFS[(step_index * 2) % XADPCM_COEFFS.len()];
    let mut coeff2 = XADPCM_COEFFS[(step_index * 2 + 1) % XADPCM_COEFFS.len()];
    // O nibble mais alto marca a variante mono/estereo; normaliza pelos
    // coeficientes mais usados quando o indice tem o bit 3 ligado.
    if step_index & 0x08 != 0 {
        coeff1 = XADPCM_COEFFS[0];
        coeff2 = XADPCM_COEFFS[1];
    }
    let mut sample = predictor;
    let mut sample1 = predictor;
    let mut sample2 = predictor;
    out.push(sample as f32 / 32768.0);
    // 36 amostras de 4 bits = 18 bytes, mas o bloco do Xbox tem 32 bytes de
    // dados (64 nibbles): as 4 primeiras amostras sao lixo/padding.
    let data = &block[4..36.min(block.len())];
    let mut nibble_index = 0usize;
    let mut produced = 1;
    for &byte in data {
        for shift in [4u8, 0u8] {
            let nibble = ((byte >> shift) & 0x0F) as i32;
            nibble_index += 1;
            if nibble_index <= 4 {
                // Amostras iniciais descartadas.
                continue;
            }
            let signed = if nibble >= 8 { nibble - 16 } else { nibble };
            sample = (sample1 * coeff1 + sample2 * coeff2) / 256 + signed * 16;
            sample = sample.clamp(i16::MIN as i32, i16::MAX as i32);
            sample2 = sample1;
            sample1 = sample;
            out.push(sample as f32 / 32768.0);
            produced += 1;
            if produced >= 36 {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Decodifica o payload ADPCM do Xbox (mono ou estereo intercalado por bloco).
pub fn decode_xbox_adpcm(
    payload: &[u8],
    channels: u16,
    sample_rate: u32,
) -> Result<PcmBuffer, AudioError> {
    let ch = channels.max(1) as usize;
    let block_size = 36 * ch;
    if payload.len() < block_size {
        return Err(AudioError::Corrupt(format!(
            "payload ADPCM ({}) menor que um bloco ({block_size})",
            payload.len()
        )));
    }
    let blocks = payload.len() / block_size;
    let mut per_channel: Vec<Vec<f32>> = vec![Vec::with_capacity(blocks * 36); ch];
    for block_idx in 0..blocks {
        let base = block_idx * block_size;
        for c in 0..ch {
            let start = base + c * 36;
            let end = (start + 36).min(payload.len());
            decode_xbox_adpcm_channel(&payload[start..end], &mut per_channel[c])?;
        }
    }
    let frames = per_channel.iter().map(|v| v.len()).min().unwrap_or(0);
    let mut samples = Vec::with_capacity(frames * ch);
    for f in 0..frames {
        for v in per_channel.iter() {
            samples.push(v[f]);
        }
    }
    Ok(PcmBuffer {
        sample_rate,
        channels: ch as u16,
        samples,
        codec: AudioCodec::XboxAdpcm,
        synthesized: false,
    })
}

/// Decodifica um objeto `Sound` UE2 (`.uax`) para PCM `f32`.
///
/// Formatos sem suporte (WMA) devolvem [`AudioError::Unsupported`]; o
/// chamador deve usar [`silent_fallback`] para nao interromper o jogo.
pub fn decode_sound(data: &SoundData) -> Result<PcmBuffer, AudioError> {
    let codec = AudioCodec::from_tag(&data.format_tag);
    let channels = data.channels.max(1);
    match codec {
        AudioCodec::Pcm => {
            // Sem `bits` no objeto: UE2 usa 8 bits quando o payload tem
            // exatamente `frames * canais` bytes e 16 bits caso contrario
            // (heuristica do `Sound` sem cabecalho de bits).
            let bytes = &data.payload;
            if bytes.is_empty() {
                return Ok(PcmBuffer {
                    sample_rate: data.sample_rate.max(1),
                    channels,
                    samples: Vec::new(),
                    codec: AudioCodec::Pcm,
                    synthesized: false,
                });
            }
            // Se o payload comeca com um cabecalho de onda, pula.
            let body = strip_wave_header(bytes);
            let samples = if body.len() % (2 * channels as usize) == 0 && body.len() >= 4 {
                pcm_i16_to_f32(body)
            } else {
                pcm_u8_to_f32(body)
            };
            Ok(PcmBuffer {
                sample_rate: data.sample_rate.max(1),
                channels,
                samples,
                codec: AudioCodec::Pcm,
                synthesized: false,
            })
        }
        AudioCodec::XboxAdpcm => {
            decode_xbox_adpcm(&data.payload, channels, data.sample_rate.max(1))
        }
        AudioCodec::Vorbis => {
            // A tag "vorbis" pode carregar o `.ogg` inteiro (stream) ou vir
            // vazia com o payload em outro objeto; o navegador decodifica.
            let info = parse_ogg(&data.payload)?;
            Err(AudioError::Unsupported(format!(
                "vorbis delegado ({} Hz, {} canais, {:.2} s) precisa do decodeAudioData",
                info.sample_rate, info.channels, info.duration_seconds
            )))
        }
        AudioCodec::XboxWma => Err(AudioError::Unsupported(
            "Xbox WMA nao e decodificavel no navegador".to_string(),
        )),
        AudioCodec::Unknown => Err(AudioError::Unsupported(format!(
            "tag de formato desconhecida {:?}",
            data.format_tag
        ))),
    }
}

/// Remove um cabecalho RIFF/WAVE (`fmt `/`data`) se presente.
fn strip_wave_header(bytes: &[u8]) -> &[u8] {
    if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        if let Some(pos) = find_subslice(bytes, b"data") {
            let start = pos + 8;
            if start <= bytes.len() {
                return &bytes[start..];
            }
        }
    }
    bytes
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|w| w == needle)
}

/// Metadados de um stream OGG/Vorbis.
#[derive(Debug, Clone, PartialEq)]
pub struct OggInfo {
    pub sample_rate: u32,
    pub channels: u16,
    /// Duracao estimada pelo ultimo granule position (segundos).
    pub duration_seconds: f32,
    /// Numero de paginas do container.
    pub page_count: u32,
    /// `true` quando o stream declara loop (comentario `LOOPSTART`/`LOOPEND`).
    pub has_loop_tags: bool,
    /// CRC-32 Ogg invalido em alguma pagina (arquivo corrompido).
    pub crc_errors: u32,
}

/// CRC-32 do Ogg (polinomio 0x04C11DB7, sem reflexao, init 0).
fn ogg_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    for &byte in data {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            if crc & 0x8000_0000 != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Faz o parse do container OGG e extrai a identificacao Vorbis.
pub fn parse_ogg(bytes: &[u8]) -> Result<OggInfo, AudioError> {
    if bytes.len() < 27 {
        return Err(AudioError::Corrupt("OGG menor que uma pagina".to_string()));
    }
    let mut pos = 0usize;
    let mut page_count = 0u32;
    let mut crc_errors = 0u32;
    let mut sample_rate = 0u32;
    let mut channels = 0u16;
    let mut last_granule = 0u64;
    let mut has_loop_tags = false;
    let mut first_packet = Vec::new();
    while pos + 27 <= bytes.len() {
        if &bytes[pos..pos + 4] != b"OggS" {
            return Err(AudioError::Corrupt(format!(
                "magic OggS ausente em {pos}"
            )));
        }
        let header_type = bytes[pos + 5];
        let granule = u64::from_le_bytes([
            bytes[pos + 6],
            bytes[pos + 7],
            bytes[pos + 8],
            bytes[pos + 9],
            bytes[pos + 10],
            bytes[pos + 11],
            bytes[pos + 12],
            bytes[pos + 13],
        ]);
        let stored_crc = u32::from_le_bytes([
            bytes[pos + 22],
            bytes[pos + 23],
            bytes[pos + 24],
            bytes[pos + 25],
        ]);
        let segs = bytes[pos + 26] as usize;
        if pos + 27 + segs > bytes.len() {
            return Err(AudioError::Corrupt("tabela de segmentos truncada".to_string()));
        }
        let seg_table = &bytes[pos + 27..pos + 27 + segs];
        let body_len: usize = seg_table.iter().map(|&s| s as usize).sum();
        let body_start = pos + 27 + segs;
        let body_end = body_start + body_len;
        if body_end > bytes.len() {
            return Err(AudioError::Corrupt("corpo de pagina truncado".to_string()));
        }
        // CRC: zera os 4 bytes do campo e calcula sobre a pagina inteira.
        let mut page = bytes[pos..body_end].to_vec();
        if page.len() >= 26 {
            page[22] = 0;
            page[23] = 0;
            page[24] = 0;
            page[25] = 0;
        }
        if ogg_crc32(&page) != stored_crc {
            crc_errors += 1;
        }
        if granule != u64::MAX {
            last_granule = granule;
        }
        if page_count == 0 && header_type & 0x02 == 0 {
            // Primeira pagina de um stream: guarda para parse do pacote.
        }
        let body = &bytes[body_start..body_end];
        if first_packet.is_empty() && body.len() > 7 && &body[0..7] == b"\x01vorbis" {
            first_packet.extend_from_slice(body);
            if first_packet.len() >= 16 {
                channels = u8::from_le_bytes([first_packet[11]]) as u16;
                sample_rate = u32::from_le_bytes([
                    first_packet[12],
                    first_packet[13],
                    first_packet[14],
                    first_packet[15],
                ]);
            }
        } else if body.len() > 7 && &body[0..7] == b"\x03vorbis" {
            // Comentarios: procura tags de loop (convencao de jogos).
            let text = String::from_utf8_lossy(body);
            let upper = text.to_ascii_uppercase();
            if upper.contains("LOOPSTART") || upper.contains("LOOP") {
                has_loop_tags = true;
            }
        }
        page_count += 1;
        pos = body_end;
    }
    if pos != bytes.len() {
        // Bytes sobrando no fim: nao invalida o stream.
        crc_errors += 0;
    }
    if sample_rate == 0 || channels == 0 {
        return Err(AudioError::Corrupt(
            "pacote de identificacao Vorbis ausente".to_string(),
        ));
    }
    let duration_seconds = last_granule as f32 / sample_rate as f32;
    Ok(OggInfo {
        sample_rate,
        channels,
        duration_seconds,
        page_count,
        has_loop_tags,
        crc_errors,
    })
}

/// Decodifica um objeto `Music` UE2 (`.uax` de musica) para metadados OGG.
///
/// A musica do Postal 2 e stream OGG: o navegador decodifica o payload; aqui
/// validamos o container e devolvemos o resumo usado pelo mixer (loop).
pub fn inspect_music(data: &MusicData) -> Result<OggInfo, AudioError> {
    let codec = AudioCodec::from_tag(&data.codec);
    if !matches!(codec, AudioCodec::Vorbis | AudioCodec::Unknown) {
        return Err(AudioError::Unsupported(format!(
            "musica com codec {}",
            codec.name()
        )));
    }
    parse_ogg(&data.payload)
}

/// Fallback silencioso (payload de duracao conhecida) para codecs ausentes.
///
/// Evita que um som WMA ou corrompido interrompa o jogo: o `PlaySound` do
/// script continua, so nao ha audio. `seconds` e a duracao assumida.
pub fn silent_fallback(sample_rate: u32, channels: u16, seconds: f32) -> PcmBuffer {
    let rate = sample_rate.max(1);
    let ch = channels.max(1) as usize;
    let frames = ((seconds.max(0.0) * rate as f32) as usize).min(rate as usize * 30);
    PcmBuffer {
        sample_rate: rate,
        channels: ch as u16,
        samples: vec![0.0; frames * ch],
        codec: AudioCodec::Unknown,
        synthesized: true,
    }
}

/// Sintetiza um "beep" para sons que falharam (modo debug) — tom curto.
pub fn synth_beep(sample_rate: u32, channels: u16, freq: f32, seconds: f32) -> PcmBuffer {
    let rate = sample_rate.max(1);
    let ch = channels.max(1) as usize;
    let total = (seconds.max(0.0) * rate as f32) as usize;
    let mut samples = Vec::with_capacity(total * ch);
    for i in 0..total {
        let t = i as f32 / rate as f32;
        let env = (1.0 - t / seconds.max(1e-3)).max(0.0);
        let v = (t * freq * std::f32::consts::TAU).sin() * 0.25 * env;
        for _ in 0..ch {
            samples.push(v);
        }
    }
    PcmBuffer {
        sample_rate: rate,
        channels: ch as u16,
        samples,
        codec: AudioCodec::Pcm,
        synthesized: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_ogg_page(seq_granule: u64, packet: &[u8]) -> Vec<u8> {
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS");
        page.push(0); // versao
        page.push(0); // header type
        page.extend_from_slice(&seq_granule.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes()); // serial
        page.extend_from_slice(&0u32.to_le_bytes()); // seq
        page.extend_from_slice(&0u32.to_le_bytes()); // crc (preenchido depois)
        page.push(1); // segmentos
        page.push(packet.len().min(255) as u8);
        page.extend_from_slice(&packet[..packet.len().min(255)]);
        let crc = ogg_crc32(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        page
    }

    fn vorbis_id_packet(sample_rate: u32, channels: u8) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(b"\x01vorbis");
        p.extend_from_slice(&0u32.to_le_bytes()); // version
        p.push(channels);
        p.extend_from_slice(&sample_rate.to_le_bytes());
        p.extend_from_slice(&0i32.to_le_bytes()); // bitrate max
        p.extend_from_slice(&0i32.to_le_bytes()); // nominal
        p.extend_from_slice(&0i32.to_le_bytes()); // min
        p
    }

    #[test]
    fn codec_tags_map_to_known_codecs() {
        assert_eq!(AudioCodec::from_tag(""), AudioCodec::Pcm);
        assert_eq!(AudioCodec::from_tag("PCM"), AudioCodec::Pcm);
        assert_eq!(AudioCodec::from_tag("XboxADPCM"), AudioCodec::XboxAdpcm);
        assert_eq!(AudioCodec::from_tag("Xbox ADPCM"), AudioCodec::XboxAdpcm);
        assert_eq!(AudioCodec::from_tag("OGG"), AudioCodec::Vorbis);
        assert_eq!(AudioCodec::from_tag("Vorbis"), AudioCodec::Vorbis);
        assert_eq!(AudioCodec::from_tag("XboxWMA"), AudioCodec::XboxWma);
        assert_eq!(AudioCodec::from_tag("weird"), AudioCodec::Unknown);
    }

    #[test]
    fn pcm8_is_decoded_around_128() {
        // Sem campo de bits no objeto, a heuristica e: multiplo de
        // `2*canais` = 16 bits; qualquer outro tamanho = 8 bits (payload
        // impar aqui de proposito).
        let data = SoundData {
            format_tag: String::new(),
            sample_rate: 22050,
            channels: 1,
            payload: vec![128, 0, 255, 128, 64],
        };
        let buf = decode_sound(&data).unwrap();
        assert_eq!(buf.codec, AudioCodec::Pcm);
        assert_eq!(buf.channels, 1);
        assert_eq!(buf.sample_rate, 22050);
        assert!((buf.sample(0, 0) - 0.0).abs() < 1e-6);
        assert!((buf.sample(1, 0) + 1.0).abs() < 1e-6);
        assert!((buf.sample(2, 0) - (127.0 / 128.0)).abs() < 1e-6);
    }

    #[test]
    fn pcm16_is_decoded_and_clamped() {
        let mut payload = Vec::new();
        for v in [0i16, 32767, -32768, 16384] {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        let data = SoundData {
            format_tag: "PCM".to_string(),
            sample_rate: 44100,
            channels: 2,
            payload,
        };
        let buf = decode_sound(&data).unwrap();
        assert_eq!(buf.channels, 2);
        assert_eq!(buf.frames(), 2);
        assert!((buf.sample(0, 0)).abs() < 1e-6);
        assert!(buf.sample(0, 1) > 0.99);
        assert!(buf.sample(1, 0) < -0.99);
    }

    #[test]
    fn wave_header_is_stripped() {
        let mut payload = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00".to_vec();
        payload.extend_from_slice(b"\x00\x00\x00\x00data\x04\x00\x00\x00");
        payload.extend_from_slice(&1000i16.to_le_bytes());
        payload.extend_from_slice(&(-1000i16).to_le_bytes());
        let data = SoundData {
            format_tag: "PCM".to_string(),
            sample_rate: 8000,
            channels: 1,
            payload,
        };
        let buf = decode_sound(&data).unwrap();
        assert_eq!(buf.frames(), 2);
        assert!(buf.sample(0, 0) > 0.0);
        assert!(buf.sample(1, 0) < 0.0);
    }

    #[test]
    fn xbox_adpcm_block_decodes_36_samples_per_channel() {
        // Bloco mono: predictor=0, step_index=0, padding e nibbles zerados.
        let mut block = vec![0u8; 36];
        block[0] = 0;
        block[1] = 0;
        block[2] = 0;
        block[3] = 0;
        let buf = decode_xbox_adpcm(&block, 1, 22050).unwrap();
        assert_eq!(buf.codec, AudioCodec::XboxAdpcm);
        assert_eq!(buf.frames(), 36);
        assert!(buf.samples.iter().all(|s| s.is_finite()));
        // Sem sinal de entrada o predictor zerado fica em zero.
        assert!(buf.samples.iter().all(|&s| s.abs() < 1e-6));
    }

    #[test]
    fn adpcm_with_signal_produces_bounded_output() {
        let mut payload = Vec::new();
        for _ in 0..4 {
            let mut block = vec![0u8; 36];
            block[0..2].copy_from_slice(&1000i16.to_le_bytes());
            block[2] = 2;
            for b in block[4..36].iter_mut() {
                *b = 0x77;
            }
            payload.extend_from_slice(&block);
        }
        let buf = decode_xbox_adpcm(&payload, 1, 11025).unwrap();
        assert_eq!(buf.frames(), 36 * 4);
        assert!(buf.samples.iter().all(|s| s.abs() <= 1.0));
        // O bloco ADPCM curto demais e rejeitado.
        assert!(decode_xbox_adpcm(&[0u8; 10], 1, 8000).is_err());
    }

    #[test]
    fn stereo_pcm_interleaves_channels() {
        let mut payload = Vec::new();
        payload.extend_from_slice(&5000i16.to_le_bytes());
        payload.extend_from_slice(&(-5000i16).to_le_bytes());
        let data = SoundData {
            format_tag: "PCM".to_string(),
            sample_rate: 22050,
            channels: 2,
            payload,
        };
        let buf = decode_sound(&data).unwrap();
        assert!(buf.sample(0, 0) > 0.0);
        assert!(buf.sample(0, 1) < 0.0);
        assert!((buf.duration_seconds() - 1.0 / 22050.0).abs() < 1e-6);
    }

    #[test]
    fn ogg_container_is_parsed_with_metadata_and_crc() {
        let id = vorbis_id_packet(44100, 2);
        let page = build_ogg_page(44100, &id);
        let info = parse_ogg(&page).unwrap();
        assert_eq!(info.sample_rate, 44100);
        assert_eq!(info.channels, 2);
        assert_eq!(info.page_count, 1);
        assert_eq!(info.crc_errors, 0);
        assert!((info.duration_seconds - 1.0).abs() < 1e-3);
        assert!(!info.has_loop_tags);
        // Corromper um byte do header (granule) invalida o CRC sem estragar o
        // pacote de identificacao Vorbis.
        let mut broken = page.clone();
        broken[7] ^= 0xFF;
        let info2 = parse_ogg(&broken).unwrap();
        assert_eq!(info2.sample_rate, 44100);
        assert!(info2.crc_errors > 0);
    }

    #[test]
    fn ogg_without_vorbis_id_is_rejected() {
        let page = build_ogg_page(0, b"nonsense-packet");
        assert!(parse_ogg(&page).is_err());
        assert!(parse_ogg(b"OggS").is_err());
        assert!(parse_ogg(&[0u8; 3]).is_err());
    }

    #[test]
    fn music_inspect_returns_ogg_info() {
        let id = vorbis_id_packet(22050, 1);
        let page = build_ogg_page(22050 * 3, &id);
        let music = MusicData {
            codec: "OGG".to_string(),
            payload: page,
        };
        let info = inspect_music(&music).unwrap();
        assert_eq!(info.sample_rate, 22050);
        assert_eq!(info.channels, 1);
        assert!((info.duration_seconds - 3.0).abs() < 0.1);
        let bad = MusicData {
            codec: "XboxWMA".to_string(),
            payload: Vec::new(),
        };
        assert!(inspect_music(&bad).is_err());
    }

    #[test]
    fn vorbis_delegated_sound_reports_unsupported_with_info() {
        let id = vorbis_id_packet(32000, 2);
        let page = build_ogg_page(32000, &id);
        let data = SoundData {
            format_tag: "Vorbis".to_string(),
            sample_rate: 0,
            channels: 0,
            payload: page,
        };
        match decode_sound(&data) {
            Err(AudioError::Unsupported(msg)) => {
                assert!(msg.contains("32000"), "{msg}");
                assert!(msg.contains("decodeAudioData"), "{msg}");
            }
            other => panic!("esperava Unsupported, veio {other:?}"),
        }
    }

    #[test]
    fn silent_and_beep_fallbacks_have_expected_shape() {
        let silent = silent_fallback(8000, 2, 0.5);
        assert_eq!(silent.frames(), 4000);
        assert!(silent.synthesized);
        assert!(silent.samples.iter().all(|&s| s == 0.0));
        let beep = synth_beep(8000, 1, 440.0, 0.25);
        assert_eq!(beep.frames(), 2000);
        assert!(beep.samples.iter().any(|&s| s.abs() > 0.01));
        assert!(beep.samples.iter().all(|s| s.is_finite() && s.abs() <= 0.3));
    }
}
