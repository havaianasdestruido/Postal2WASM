//! Decodificador de pacotes `.uax` (`UPackage` com exports `Sound` / `SoundGroup`) e
//! payloads `SoundData` (RIFF WAV PCM 8/16-bit, IEEE float 32, IMA ADPCM, MS ADPCM e
//! sintetizador procedural deterministico para testes/demo sem assets proprietarios).

use crate::package::objects::SoundData;
use crate::package::UPackage;

/// Buffer de audio PCM decodificado em `f32` (`-1.0 ..= 1.0`), intercalado por canal.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedSound {
    pub sample_rate: u32,
    pub channels: u16,
    /// Amostras intercaladas (`[L0, R0, L1, R1, ...]` para estereo, `[M0, M1, ...]` para mono).
    pub samples: Vec<f32>,
}

impl DecodedSound {
    pub fn frame_count(&self) -> usize {
        let ch = self.channels.max(1) as usize;
        self.samples.len() / ch
    }

    pub fn duration_seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.frame_count() as f32 / self.sample_rate as f32
    }

    /// Converte para canais separados (`[left, right]` ou `[mono]`) prontos para `AudioBuffer` / `AudioWorklet`.
    pub fn planar_channels(&self) -> Vec<Vec<f32>> {
        let ch = self.channels.max(1) as usize;
        let frames = self.frame_count();
        let mut out = vec![Vec::with_capacity(frames); ch];
        for f in 0..frames {
            for c in 0..ch {
                out[c].push(self.samples[f * ch + c]);
            }
        }
        out
    }

    /// Reamostra linearmente para `dst_rate` mantendo a contagem de canais.
    pub fn resample(&self, dst_rate: u32) -> Self {
        let dst_rate = dst_rate.max(1);
        if self.sample_rate == dst_rate || self.samples.is_empty() || self.sample_rate == 0 {
            return Self {
                sample_rate: dst_rate,
                channels: self.channels.max(1),
                samples: self.samples.clone(),
            };
        }
        let ch = self.channels.max(1) as usize;
        let src_frames = self.frame_count();
        if src_frames <= 1 {
            return Self {
                sample_rate: dst_rate,
                channels: self.channels.max(1),
                samples: self.samples.clone(),
            };
        }
        let ratio = self.sample_rate as f64 / dst_rate as f64;
        let dst_frames = ((src_frames as f64 / ratio).round() as usize).max(1);
        let mut out = Vec::with_capacity(dst_frames * ch);
        for df in 0..dst_frames {
            let src_pos = (df as f64 * ratio).min((src_frames - 1) as f64);
            let i0 = src_pos.floor() as usize;
            let i1 = (i0 + 1).min(src_frames - 1);
            let frac = (src_pos - i0 as f64) as f32;
            for c in 0..ch {
                let s0 = self.samples[i0 * ch + c];
                let s1 = self.samples[i1 * ch + c];
                out.push(s0 + (s1 - s0) * frac);
            }
        }
        Self {
            sample_rate: dst_rate,
            channels: self.channels.max(1),
            samples: out,
        }
    }

    /// Converte para mono tirando a media dos canais.
    pub fn to_mono(&self) -> Vec<f32> {
        let ch = self.channels.max(1) as usize;
        if ch == 1 {
            return self.samples.clone();
        }
        let frames = self.frame_count();
        let inv = 1.0 / ch as f32;
        let mut mono = Vec::with_capacity(frames);
        for f in 0..frames {
            let mut acc = 0.0f32;
            for c in 0..ch {
                acc += self.samples[f * ch + c];
            }
            mono.push(acc * inv);
        }
        mono
    }
}

/// Erro de decodificacao de audio `.uax` / WAV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UaxDecodeError {
    InvalidPackage(String),
    SoundExportNotFound(String),
    TruncatedWav,
    UnsupportedWavFormat(u16),
}

impl std::fmt::Display for UaxDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPackage(e) => write!(f, "pacote .uax invalido: {e}"),
            Self::SoundExportNotFound(n) => write!(f, "som '{n}' nao encontrado no .uax"),
            Self::TruncatedWav => write!(f, "payload WAV truncado"),
            Self::UnsupportedWavFormat(t) => write!(f, "formato WAV 0x{t:04X} nao suportado"),
        }
    }
}

impl std::error::Error for UaxDecodeError {}

/// Extrai e decodifica todos os objetos `Sound` de um pacote `.uax` (`UPackage`).
pub fn decode_uax_package(bytes: &[u8]) -> Result<Vec<(String, DecodedSound)>, UaxDecodeError> {
    let pkg = UPackage::parse(bytes.to_vec()).map_err(|e| UaxDecodeError::InvalidPackage(e.to_string()))?;
    let mut out = Vec::new();
    for summary in pkg.list_objects() {
        if !summary.class_name.eq_ignore_ascii_case("sound") {
            continue;
        }
        let Ok(raw_export) = pkg.export_bytes(summary.index) else {
            continue;
        };
        let sound = decode_uax_export_bytes(&summary.name, raw_export)?;
        out.push((summary.name, sound));
    }
    Ok(out)
}

/// Decodifica um export `Sound` especifico de um pacote `.uax` pelo nome (case-insensitive).
pub fn decode_uax_named_sound(bytes: &[u8], sound_name: &str) -> Result<DecodedSound, UaxDecodeError> {
    let pkg = UPackage::parse(bytes.to_vec()).map_err(|e| UaxDecodeError::InvalidPackage(e.to_string()))?;
    let short_wanted = sound_name.rsplit('.').next().unwrap_or(sound_name);
    for summary in pkg.list_objects() {
        if summary.class_name.eq_ignore_ascii_case("sound")
            && summary.name.eq_ignore_ascii_case(short_wanted)
        {
            let raw_export = pkg
                .export_bytes(summary.index)
                .map_err(|e| UaxDecodeError::InvalidPackage(e.to_string()))?;
            return decode_uax_export_bytes(&summary.name, raw_export);
        }
    }
    Err(UaxDecodeError::SoundExportNotFound(sound_name.to_string()))
}

/// Decodifica os bytes de um export `Sound` UE2 (suporta tanto `SoundData` canonico quanto
/// container `USound` UE2 com propriedades serializadas antes do `RIFF....WAVE`).
pub fn decode_uax_export_bytes(name_hint: &str, raw_export: &[u8]) -> Result<DecodedSound, UaxDecodeError> {
    // 1. Tenta localizar um container RIFF/WAVE direto no payload (com ou sem header de propriedades UE2).
    if let Some(riff_pos) = find_riff_wave(raw_export) {
        return decode_wav_bytes(&raw_export[riff_pos..]);
    }

    // 2. Tenta o parser canonico `SoundData` (Fase 02).
    if let Ok(sd) = SoundData::parse(raw_export) {
        return decode_sound_data(name_hint, &sd);
    }

    // 3. Fallback: interpreta bytes crus como PCM 16-bit LE mono @ 22050 Hz ou gera sintese deterministica.
    if raw_export.len() >= 4 {
        let mut samples = Vec::with_capacity(raw_export.len() / 2);
        for chunk in raw_export.chunks_exact(2) {
            let v = i16::from_le_bytes([chunk[0], chunk[1]]);
            samples.push((v as f32 / 32768.0).clamp(-1.0, 1.0));
        }
        return Ok(DecodedSound {
            sample_rate: 22_050,
            channels: 1,
            samples,
        });
    }

    Ok(procedural_sfx_for_name(name_hint))
}

/// Decodifica um `SoundData` ja extraido do `UPackage`.
pub fn decode_sound_data(name_hint: &str, sd: &SoundData) -> Result<DecodedSound, UaxDecodeError> {
    let sample_rate = sd.sample_rate.max(8_000);
    let channels = sd.channels.max(1);

    if let Some(riff_pos) = find_riff_wave(&sd.payload) {
        return decode_wav_bytes(&sd.payload[riff_pos..]);
    }

    let tag = sd.format_tag.trim().to_ascii_uppercase();
    match tag.as_str() {
        "PCM8" | "U8" => {
            let samples = sd
                .payload
                .iter()
                .map(|&b| ((b as f32 - 128.0) / 128.0).clamp(-1.0, 1.0))
                .collect();
            Ok(DecodedSound {
                sample_rate,
                channels,
                samples,
            })
        }
        "PCM16" | "PCM" | "S16LE" | "WAV" if sd.payload.len() >= 2 => {
            let mut samples = Vec::with_capacity(sd.payload.len() / 2);
            for chunk in sd.payload.chunks_exact(2) {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]);
                samples.push((s as f32 / 32768.0).clamp(-1.0, 1.0));
            }
            Ok(DecodedSound {
                sample_rate,
                channels,
                samples,
            })
        }
        "F32" | "FLOAT" if sd.payload.len() >= 4 => {
            let mut samples = Vec::with_capacity(sd.payload.len() / 4);
            for chunk in sd.payload.chunks_exact(4) {
                let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                samples.push(if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 });
            }
            Ok(DecodedSound {
                sample_rate,
                channels,
                samples,
            })
        }
        "IMA_ADPCM" | "ADPCM_IMA" => {
            let samples = decode_ima_adpcm(&sd.payload, channels as usize, 256);
            Ok(DecodedSound {
                sample_rate,
                channels,
                samples,
            })
        }
        _ => Ok(procedural_sfx_for_name(name_hint)),
    }
}

fn find_riff_wave(buf: &[u8]) -> Option<usize> {
    if buf.len() < 12 {
        return None;
    }
    for i in 0..=buf.len() - 12 {
        if &buf[i..i + 4] == b"RIFF" && &buf[i + 8..i + 12] == b"WAVE" {
            return Some(i);
        }
    }
    None
}

/// Decodifica um container RIFF/WAVE padrao (PCM 8/16/24/32-bit, IEEE Float 32, MS ADPCM `0x0002`, IMA ADPCM `0x0011`).
pub fn decode_wav_bytes(wav: &[u8]) -> Result<DecodedSound, UaxDecodeError> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err(UaxDecodeError::TruncatedWav);
    }

    let mut pos = 12usize;
    let mut format_tag = 0u16;
    let mut channels = 1u16;
    let mut sample_rate = 22_050u32;
    let mut block_align = 2u16;
    let mut bits_per_sample = 16u16;
    let mut fmt_extra: &[u8] = &[];
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= wav.len() {
        let chunk_id = &wav[pos..pos + 4];
        let chunk_len = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
        let body_start = pos + 8;
        let body_end = body_start.saturating_add(chunk_len).min(wav.len());
        let body = &wav[body_start..body_end];

        if chunk_id == b"fmt " {
            if body.len() < 16 {
                return Err(UaxDecodeError::TruncatedWav);
            }
            format_tag = u16::from_le_bytes([body[0], body[1]]);
            channels = u16::from_le_bytes([body[2], body[3]]).max(1);
            sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]).max(1);
            block_align = u16::from_le_bytes([body[12], body[13]]).max(1);
            bits_per_sample = u16::from_le_bytes([body[14], body[15]]);
            if body.len() > 18 {
                fmt_extra = &body[18..];
            }
        } else if chunk_id == b"data" {
            data_slice = Some(body);
            break;
        }

        // Chunks RIFF sao alinhados em 2 bytes.
        let padded = chunk_len + (chunk_len & 1);
        pos = body_start.saturating_add(padded);
    }

    let data = data_slice.ok_or(UaxDecodeError::TruncatedWav)?;
    let samples = match format_tag {
        // WAVE_FORMAT_PCM
        0x0001 => match bits_per_sample {
            8 => data
                .iter()
                .map(|&b| ((b as f32 - 128.0) / 128.0).clamp(-1.0, 1.0))
                .collect(),
            16 => {
                let mut out = Vec::with_capacity(data.len() / 2);
                for c in data.chunks_exact(2) {
                    let s = i16::from_le_bytes([c[0], c[1]]);
                    out.push((s as f32 / 32768.0).clamp(-1.0, 1.0));
                }
                out
            }
            24 => {
                let mut out = Vec::with_capacity(data.len() / 3);
                for c in data.chunks_exact(3) {
                    let raw = ((c[2] as i32) << 24) | ((c[1] as i32) << 16) | ((c[0] as i32) << 8);
                    let s = raw >> 8;
                    out.push((s as f32 / 8_388_608.0).clamp(-1.0, 1.0));
                }
                out
            }
            32 => {
                let mut out = Vec::with_capacity(data.len() / 4);
                for c in data.chunks_exact(4) {
                    let s = i32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    out.push((s as f64 / 2_147_483_648.0).clamp(-1.0, 1.0) as f32);
                }
                out
            }
            _ => return Err(UaxDecodeError::UnsupportedWavFormat(format_tag)),
        },
        // WAVE_FORMAT_IEEE_FLOAT
        0x0003 if bits_per_sample == 32 => {
            let mut out = Vec::with_capacity(data.len() / 4);
            for c in data.chunks_exact(4) {
                let s = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                out.push(if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 });
            }
            out
        }
        // WAVE_FORMAT_ADPCM (Microsoft ADPCM)
        0x0002 => decode_ms_adpcm(data, channels as usize, block_align as usize, fmt_extra),
        // WAVE_FORMAT_IMA_ADPCM (DVI/IMA ADPCM — muito usado em `.uax` do UE2)
        0x0011 => decode_ima_adpcm(data, channels as usize, block_align as usize),
        other => return Err(UaxDecodeError::UnsupportedWavFormat(other)),
    };

    Ok(DecodedSound {
        sample_rate,
        channels,
        samples,
    })
}

/// Constroi um container RIFF/WAVE PCM 16-bit LE a partir de amostras `f32` (util para testes e serializacao `.uax`).
pub fn encode_wav_pcm16(sound: &DecodedSound) -> Vec<u8> {
    let channels = sound.channels.max(1);
    let sample_rate = sound.sample_rate.max(1);
    let byte_rate = sample_rate * channels as u32 * 2;
    let block_align = channels * 2;
    let data_bytes = (sound.samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in &sound.samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}

const IMA_INDEX_TABLE: [i32; 16] = [
    -1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8,
];

const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408,
    449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630,
    9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];

fn ima_step_nibble(nibble: u8, predictor: &mut i32, step_idx: &mut i32) -> f32 {
    let step = IMA_STEP_TABLE[(*step_idx).clamp(0, 88) as usize];
    let mut diff = step >> 3;
    if nibble & 4 != 0 {
        diff += step;
    }
    if nibble & 2 != 0 {
        diff += step >> 1;
    }
    if nibble & 1 != 0 {
        diff += step >> 2;
    }
    if nibble & 8 != 0 {
        *predictor -= diff;
    } else {
        *predictor += diff;
    }
    *predictor = (*predictor).clamp(-32768, 32767);
    *step_idx = (*step_idx + IMA_INDEX_TABLE[(nibble & 0x0F) as usize]).clamp(0, 88);
    *predictor as f32 / 32768.0
}

fn decode_ima_adpcm(data: &[u8], channels: usize, block_align: usize) -> Vec<f32> {
    let ch = channels.clamp(1, 2);
    let align = block_align.max(4 * ch);
    let mut out = Vec::new();
    for block in data.chunks(align) {
        if block.len() < 4 * ch {
            break;
        }
        let mut pred = [0i32; 2];
        let mut idx = [0i32; 2];
        for c in 0..ch {
            let off = c * 4;
            pred[c] = i16::from_le_bytes([block[off], block[off + 1]]) as i32;
            idx[c] = (block[off + 2] as i32).clamp(0, 88);
            out.push((pred[c] as f32 / 32768.0).clamp(-1.0, 1.0));
        }
        let payload = &block[4 * ch..];
        if ch == 1 {
            for &byte in payload {
                out.push(ima_step_nibble(byte & 0x0F, &mut pred[0], &mut idx[0]));
                out.push(ima_step_nibble(byte >> 4, &mut pred[0], &mut idx[0]));
            }
        } else {
            // IMA ADPCM estereo intercala palavras de 4 bytes (8 amostras) por canal.
            for word_pair in payload.chunks_exact(8) {
                let mut left_s = [0.0f32; 8];
                let mut right_s = [0.0f32; 8];
                for i in 0..4 {
                    let lb = word_pair[i];
                    left_s[i * 2] = ima_step_nibble(lb & 0x0F, &mut pred[0], &mut idx[0]);
                    left_s[i * 2 + 1] = ima_step_nibble(lb >> 4, &mut pred[0], &mut idx[0]);
                    let rb = word_pair[4 + i];
                    right_s[i * 2] = ima_step_nibble(rb & 0x0F, &mut pred[1], &mut idx[1]);
                    right_s[i * 2 + 1] = ima_step_nibble(rb >> 4, &mut pred[1], &mut idx[1]);
                }
                for i in 0..8 {
                    out.push(left_s[i]);
                    out.push(right_s[i]);
                }
            }
        }
    }
    out
}

const MS_ADPCM_ADAPT_TABLE: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];

const MS_ADPCM_DEFAULT_COEFFS: [(i32, i32); 7] = [
    (256, 0),
    (512, -256),
    (0, 0),
    (192, 64),
    (240, 0),
    (460, -208),
    (392, -232),
];

fn decode_ms_adpcm(data: &[u8], channels: usize, block_align: usize, fmt_extra: &[u8]) -> Vec<f32> {
    let ch = channels.clamp(1, 2);
    let align = block_align.max(7 * ch);
    let mut coeffs: Vec<(i32, i32)> = Vec::new();
    if fmt_extra.len() >= 4 {
        let num_coef = u16::from_le_bytes([fmt_extra[2], fmt_extra[3]]) as usize;
        for i in 0..num_coef {
            let off = 4 + i * 4;
            if off + 4 <= fmt_extra.len() {
                let c1 = i16::from_le_bytes([fmt_extra[off], fmt_extra[off + 1]]) as i32;
                let c2 = i16::from_le_bytes([fmt_extra[off + 2], fmt_extra[off + 3]]) as i32;
                coeffs.push((c1, c2));
            }
        }
    }
    if coeffs.is_empty() {
        coeffs.extend_from_slice(&MS_ADPCM_DEFAULT_COEFFS);
    }

    let step_nibble = |nib: u8,
                       c1: i32,
                       c2: i32,
                       delta: &mut i32,
                       s1: &mut i32,
                       s2: &mut i32|
     -> f32 {
        let signed = if nib >= 8 { (nib as i32) - 16 } else { nib as i32 };
        let pred = ((*s1 * c1 + *s2 * c2) >> 8) + signed * (*delta);
        let clamped = pred.clamp(-32768, 32767);
        *s2 = *s1;
        *s1 = clamped;
        *delta = ((*delta * MS_ADPCM_ADAPT_TABLE[(nib & 0x0F) as usize]) >> 8).max(16);
        clamped as f32 / 32768.0
    };

    let mut out = Vec::new();
    for block in data.chunks(align) {
        if block.len() < 7 * ch {
            break;
        }
        let mut pred_idx = [0usize; 2];
        let mut delta = [16i32; 2];
        let mut samp1 = [0i32; 2];
        let mut samp2 = [0i32; 2];
        let mut pos = 0usize;
        for c in 0..ch {
            pred_idx[c] = (block[pos] as usize).min(coeffs.len() - 1);
            pos += 1;
        }
        for c in 0..ch {
            delta[c] = (i16::from_le_bytes([block[pos], block[pos + 1]]) as i32).max(16);
            pos += 2;
        }
        for c in 0..ch {
            samp1[c] = i16::from_le_bytes([block[pos], block[pos + 1]]) as i32;
            pos += 2;
        }
        for c in 0..ch {
            samp2[c] = i16::from_le_bytes([block[pos], block[pos + 1]]) as i32;
            pos += 2;
        }
        for c in 0..ch {
            out.push((samp2[c] as f32 / 32768.0).clamp(-1.0, 1.0));
        }
        for c in 0..ch {
            out.push((samp1[c] as f32 / 32768.0).clamp(-1.0, 1.0));
        }
        for &byte in &block[pos..] {
            if ch == 1 {
                let (c1, c2) = coeffs[pred_idx[0]];
                out.push(step_nibble(
                    byte >> 4,
                    c1,
                    c2,
                    &mut delta[0],
                    &mut samp1[0],
                    &mut samp2[0],
                ));
                out.push(step_nibble(
                    byte & 0x0F,
                    c1,
                    c2,
                    &mut delta[0],
                    &mut samp1[0],
                    &mut samp2[0],
                ));
            } else {
                let (lc1, lc2) = coeffs[pred_idx[0]];
                let (rc1, rc2) = coeffs[pred_idx[1]];
                out.push(step_nibble(
                    byte >> 4,
                    lc1,
                    lc2,
                    &mut delta[0],
                    &mut samp1[0],
                    &mut samp2[0],
                ));
                out.push(step_nibble(
                    byte & 0x0F,
                    rc1,
                    rc2,
                    &mut delta[1],
                    &mut samp1[1],
                    &mut samp2[1],
                ));
            }
        }
    }
    out
}

/// Gera efeitos sonoros procedurais limpos e deterministicos (sem direitos autorais)
/// para o mapa jogavel da Fase 07 e como fallback para sons `AssetRef` nao carregados.
pub fn procedural_sfx_for_name(name: &str) -> DecodedSound {
    let low = name.to_ascii_lowercase();
    let sr = 44_100u32;
    if low.contains("shotgun") || low.contains("blast") {
        synth_shotgun(sr)
    } else if low.contains("pistol") || low.contains("fire") || low.contains("shoot") || low.contains("gun") {
        synth_pistol(sr)
    } else if low.contains("reload") || low.contains("cock") || low.contains("clip") {
        synth_reload(sr)
    } else if low.contains("jump") {
        synth_jump(sr)
    } else if low.contains("land") {
        synth_land(sr)
    } else if low.contains("step") || low.contains("foot") || low.contains("walk") {
        synth_footstep(sr, low.contains('2') || low.contains("right"))
    } else if low.contains("empty") || low.contains("dry") || low.contains("switch") || low.contains("use") {
        synth_click(sr)
    } else if low.contains("hit") || low.contains("impact") || low.contains("ricochet") {
        synth_impact(sr)
    } else if low.contains("voice") || low.contains("talk") || low.contains("pain") || low.contains("quip") {
        synth_voice_blip(sr)
    } else {
        synth_click(sr)
    }
}

fn next_noise(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    ((*seed >> 8) as f32 / 8_388_608.0) - 1.0
}

fn synth_pistol(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.24) as usize;
    let mut samples = Vec::with_capacity(frames);
    let mut seed = 0x5157_0101u32;
    let mut lp = 0.0f32;
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let transient = (-t * 48.0).exp();
        let body_env = (-t * 18.0).exp();
        let freq = 180.0 * (-t * 22.0).exp() + 55.0;
        let punch = (2.0 * std::f32::consts::PI * freq * t).sin() * body_env * 0.65;
        let n = next_noise(&mut seed);
        lp = lp * 0.55 + n * 0.45;
        let crack = (n * 0.6 + lp * 0.4) * transient * 0.85;
        samples.push((punch + crack).clamp(-0.98, 0.98));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_shotgun(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.42) as usize;
    let mut samples = Vec::with_capacity(frames);
    let mut seed = 0x5807_6000u32;
    let mut lp = 0.0f32;
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let boom = (2.0 * std::f32::consts::PI * (120.0 * (-t * 12.0).exp() + 42.0) * t).sin()
            * (-t * 10.0).exp()
            * 0.75;
        let n = next_noise(&mut seed);
        lp = lp * 0.72 + n * 0.28;
        let blast = lp * (-t * 14.0).exp() * 0.9 + n * (-t * 40.0).exp() * 0.5;
        // Pequeno click mecanico do pump em t ~ 0.24s.
        let pump = if (0.23..0.31).contains(&t) {
            let pt = t - 0.23;
            next_noise(&mut seed) * (-pt * 65.0).exp() * 0.35
        } else {
            0.0
        };
        samples.push((boom + blast + pump).clamp(-0.98, 0.98));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_reload(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.36) as usize;
    let mut samples = Vec::with_capacity(frames);
    let mut seed = 0x2E10_AD00u32;
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let click1 = if t < 0.09 {
            let dt = t;
            ((2.0 * std::f32::consts::PI * 920.0 * dt).sin() * 0.5 + next_noise(&mut seed) * 0.5)
                * (-dt * 55.0).exp()
        } else {
            0.0
        };
        let click2 = if t >= 0.18 {
            let dt = t - 0.18;
            ((2.0 * std::f32::consts::PI * 1340.0 * dt).sin() * 0.55 + next_noise(&mut seed) * 0.45)
                * (-dt * 48.0).exp()
        } else {
            0.0
        };
        samples.push(((click1 + click2) * 0.75).clamp(-0.95, 0.95));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_footstep(sr: u32, alt: bool) -> DecodedSound {
    let frames = (sr as f32 * 0.11) as usize;
    let mut samples = Vec::with_capacity(frames);
    let mut seed = if alt { 0xF007_0002 } else { 0xF007_0001 };
    let base_f = if alt { 96.0 } else { 84.0 };
    let mut lp = 0.0f32;
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let env = (-t * 42.0).exp();
        let thud = (2.0 * std::f32::consts::PI * base_f * t).sin() * env * 0.45;
        let n = next_noise(&mut seed);
        lp = lp * 0.75 + n * 0.25;
        let scuff = lp * (-t * 55.0).exp() * 0.45;
        samples.push((thud + scuff).clamp(-0.9, 0.9));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_jump(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.14) as usize;
    let mut samples = Vec::with_capacity(frames);
    let mut seed = 0x1049_0001u32;
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let f = 130.0 + 220.0 * (t / 0.14);
        let env = (-t * 20.0).exp();
        let whoosh = next_noise(&mut seed) * (-t * 35.0).exp() * 0.22;
        let tone = (2.0 * std::f32::consts::PI * f * t).sin() * env * 0.42;
        samples.push((tone + whoosh).clamp(-0.9, 0.9));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_land(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.16) as usize;
    let mut samples = Vec::with_capacity(frames);
    let mut seed = 0x1A4D_0001u32;
    let mut lp = 0.0f32;
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let thump = (2.0 * std::f32::consts::PI * (110.0 * (-t * 16.0).exp() + 45.0) * t).sin()
            * (-t * 24.0).exp()
            * 0.65;
        let n = next_noise(&mut seed);
        lp = lp * 0.8 + n * 0.2;
        samples.push((thump + lp * (-t * 32.0).exp() * 0.4).clamp(-0.95, 0.95));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_impact(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.12) as usize;
    let mut samples = Vec::with_capacity(frames);
    let mut seed = 0x4170_AC70u32;
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let ping = (2.0 * std::f32::consts::PI * (1650.0 - 700.0 * t) * t).sin()
            * (-t * 38.0).exp()
            * 0.35;
        let grit = next_noise(&mut seed) * (-t * 50.0).exp() * 0.55;
        samples.push((ping + grit).clamp(-0.95, 0.95));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_click(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.06) as usize;
    let mut samples = Vec::with_capacity(frames);
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let s = (2.0 * std::f32::consts::PI * 1100.0 * t).sin() * (-t * 85.0).exp() * 0.5;
        samples.push(s.clamp(-0.9, 0.9));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

fn synth_voice_blip(sr: u32) -> DecodedSound {
    let frames = (sr as f32 * 0.28) as usize;
    let mut samples = Vec::with_capacity(frames);
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let f0 = 135.0 + 18.0 * (2.0 * std::f32::consts::PI * 5.0 * t).sin();
        let env = (t * 40.0).min(1.0) * (-t * 7.5).exp();
        let glottal = (2.0 * std::f32::consts::PI * f0 * t).sin() * 0.55
            + (2.0 * std::f32::consts::PI * f0 * 2.0 * t).sin() * 0.28
            + (2.0 * std::f32::consts::PI * f0 * 3.0 * t).sin() * 0.15;
        samples.push((glottal * env * 0.7).clamp(-0.95, 0.95));
    }
    DecodedSound {
        sample_rate: sr,
        channels: 1,
        samples,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{write_compact_index, write_fstring, UPACKAGE_MAGIC};

    fn build_synthetic_uax(sound_name: &str, wav_payload: &[u8]) -> Vec<u8> {
        // Monta um UPackage `.uax` valido com 2 nomes (`Sound`, `<sound_name>`),
        // 1 import (`Engine.Sound`) e 1 export contendo `wav_payload`.
        let names = ["Sound", sound_name, "Engine"];
        let mut name_table = Vec::new();
        for n in names {
            write_fstring(&mut name_table, n);
            name_table.extend_from_slice(&0u32.to_le_bytes());
        }

        let mut import_table = Vec::new();
        // Import 0 (ref -1): Class Sound
        write_compact_index(&mut import_table, 2); // class_package = Engine
        write_compact_index(&mut import_table, 0); // class_name = Sound
        import_table.extend_from_slice(&0i32.to_le_bytes()); // outer = 0
        write_compact_index(&mut import_table, 0); // object_name = Sound

        let header_len = 64usize;
        let name_offset = header_len as u32;
        let import_offset = name_offset + name_table.len() as u32;
        let serial_offset = import_offset + import_table.len() as u32 + 32; // folga p/ export table

        let mut export_table = Vec::new();
        write_compact_index(&mut export_table, -1); // class_index = Import 1 (`Sound`)
        write_compact_index(&mut export_table, 0); // super_index
        export_table.extend_from_slice(&0i32.to_le_bytes()); // outer
        write_compact_index(&mut export_table, 1); // object_name = sound_name
        export_table.extend_from_slice(&0u32.to_le_bytes()); // object_flags
        write_compact_index(&mut export_table, wav_payload.len() as i32); // serial_size
        write_compact_index(&mut export_table, serial_offset as i32); // serial_offset

        let export_offset = import_offset + import_table.len() as u32;
        let real_serial_offset = export_offset + export_table.len() as u32;

        // Regrava export_table com o `real_serial_offset` exato.
        export_table.clear();
        write_compact_index(&mut export_table, -1);
        write_compact_index(&mut export_table, 0);
        export_table.extend_from_slice(&0i32.to_le_bytes());
        write_compact_index(&mut export_table, 1);
        export_table.extend_from_slice(&0u32.to_le_bytes());
        write_compact_index(&mut export_table, wav_payload.len() as i32);
        write_compact_index(&mut export_table, real_serial_offset as i32);
        let final_serial_offset = export_offset + export_table.len() as u32;
        assert_eq!(real_serial_offset, final_serial_offset);

        let mut pkg = Vec::new();
        pkg.extend_from_slice(&UPACKAGE_MAGIC.to_le_bytes());
        pkg.extend_from_slice(&119u16.to_le_bytes()); // version UE2
        pkg.extend_from_slice(&0u16.to_le_bytes()); // licensee
        pkg.extend_from_slice(&0u32.to_le_bytes()); // package_flags
        pkg.extend_from_slice(&(names.len() as u32).to_le_bytes());
        pkg.extend_from_slice(&name_offset.to_le_bytes());
        pkg.extend_from_slice(&1u32.to_le_bytes()); // export_count
        pkg.extend_from_slice(&export_offset.to_le_bytes());
        pkg.extend_from_slice(&1u32.to_le_bytes()); // import_count
        pkg.extend_from_slice(&import_offset.to_le_bytes());
        pkg.extend_from_slice(&[0u8; 16]); // guid
        pkg.extend_from_slice(&1u32.to_le_bytes()); // generation_count
        pkg.extend_from_slice(&1u32.to_le_bytes()); // gen export_count
        pkg.extend_from_slice(&(names.len() as u32).to_le_bytes()); // gen name_count
        assert_eq!(pkg.len(), header_len);

        pkg.extend_from_slice(&name_table);
        pkg.extend_from_slice(&import_table);
        pkg.extend_from_slice(&export_table);
        pkg.extend_from_slice(wav_payload);
        pkg
    }

    #[test]
    fn encodes_and_decodes_wav_pcm16_and_uax_package() {
        let orig = procedural_sfx_for_name("pistol_fire");
        assert!(orig.duration_seconds() > 0.1);
        let wav = encode_wav_pcm16(&orig);
        let decoded = decode_wav_bytes(&wav).expect("WAV valido");
        assert_eq!(decoded.sample_rate, orig.sample_rate);
        assert_eq!(decoded.channels, orig.channels);
        assert_eq!(decoded.samples.len(), orig.samples.len());
        for (a, b) in orig.samples.iter().zip(&decoded.samples) {
            assert!((a - b).abs() < 1e-3);
        }

        let uax = build_synthetic_uax("PistolFire", &wav);
        let all = decode_uax_package(&uax).expect(".uax valido");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].0, "PistolFire");
        let named = decode_uax_named_sound(&uax, "Weapons.PistolFire").expect("som nomeado");
        assert_eq!(named.samples.len(), orig.samples.len());
    }

    #[test]
    fn resamples_and_splits_planar_channels() {
        let stereo = DecodedSound {
            sample_rate: 22_050,
            channels: 2,
            samples: vec![0.2, -0.2, 0.4, -0.4, 0.6, -0.6, 0.8, -0.8],
        };
        let planar = stereo.planar_channels();
        assert_eq!(planar.len(), 2);
        assert_eq!(planar[0], vec![0.2, 0.4, 0.6, 0.8]);
        assert_eq!(planar[1], vec![-0.2, -0.4, -0.6, -0.8]);

        let up = stereo.resample(44_100);
        assert_eq!(up.sample_rate, 44_100);
        assert_eq!(up.channels, 2);
        assert_eq!(up.frame_count(), 8);
    }

    #[test]
    fn decodes_ima_adpcm_blocks() {
        // 1 bloco mono IMA ADPCM: pred=4096, step_idx=10, 4 bytes de nibbles.
        let mut block = Vec::new();
        block.extend_from_slice(&4096i16.to_le_bytes());
        block.push(10);
        block.push(0);
        block.extend_from_slice(&[0x12, 0x34, 0x9A, 0xBC]);
        let out = decode_ima_adpcm(&block, 1, 8);
        // 1 amostra do header + 8 nibbles = 9 amostras.
        assert_eq!(out.len(), 9);
        assert!(out.iter().all(|s| (-1.0..=1.0).contains(s)));
    }
}
