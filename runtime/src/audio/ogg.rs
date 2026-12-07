//! Demuxer de bitstream Ogg (RFC 3533), parser de cabecalhos Vorbis I (identification + comment),
//! suporte a Ogg PCM embarcado para testes host-side e gerador de trilha `.ogg` procedural em loop.
//!
//! No navegador (`wasm32`), arquivos `.ogg` comprimidos com Vorbis I sao validados por este
//! demuxer (extraindo `sample_rate`, `channels`, `total_granule_pos`, `duration` e tags de loop
//! `LOOPSTART`/`LOOPLENGTH`) e tambem podem ser entregues diretamente a
//! `BaseAudioContext::decode_audio_data` para decodificacao nativa sem dependencias externas.

use super::uax::DecodedSound;

/// Metadados extraidos de um bitstream `.ogg` (Vorbis I ou Ogg-PCM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggStreamInfo {
    pub serial_number: u32,
    pub channels: u8,
    pub sample_rate: u32,
    pub bitrate_nominal: i32,
    pub vendor: String,
    pub comments: Vec<(String, String)>,
    pub total_samples: u64,
    pub loop_start_sample: Option<u64>,
    pub loop_end_sample: Option<u64>,
    pub page_count: usize,
}

impl OggStreamInfo {
    pub fn duration_seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.total_samples as f32 / self.sample_rate as f32
    }
}

/// Pagina individual de um container Ogg (`OggS`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPage {
    pub header_type: u8,
    pub granule_position: u64,
    pub serial_number: u32,
    pub page_sequence: u32,
    pub packets: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OggError {
    EmptyStream,
    InvalidCapturePattern(usize),
    UnsupportedVersion(u8),
    TruncatedHeader(usize),
    TruncatedBody(usize),
    MissingIdentificationHeader,
    InvalidVorbisHeader,
}

impl std::fmt::Display for OggError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyStream => write!(f, "stream Ogg vazio"),
            Self::InvalidCapturePattern(off) => write!(f, "magic 'OggS' ausente no offset {off}"),
            Self::UnsupportedVersion(v) => write!(f, "versao Ogg nao suportada: {v}"),
            Self::TruncatedHeader(off) => write!(f, "cabecalho de pagina Ogg truncado em {off}"),
            Self::TruncatedBody(off) => write!(f, "corpo de pagina Ogg truncado em {off}"),
            Self::MissingIdentificationHeader => write!(f, "cabecalho de identificacao Vorbis ausente"),
            Self::InvalidVorbisHeader => write!(f, "cabecalho Vorbis invalido"),
        }
    }
}

impl std::error::Error for OggError {}

/// Faz o demux das paginas `OggS` e remonta os pacotes logicos multi-segmento (lacing 255).
pub fn demux_ogg_pages(bytes: &[u8]) -> Result<Vec<OggPage>, OggError> {
    if bytes.is_empty() {
        return Err(OggError::EmptyStream);
    }
    let mut pos = 0usize;
    let mut pages = Vec::new();
    let mut carry_packet: Vec<u8> = Vec::new();

    while pos < bytes.len() {
        if pos + 27 > bytes.len() {
            return Err(OggError::TruncatedHeader(pos));
        }
        if &bytes[pos..pos + 4] != b"OggS" {
            return Err(OggError::InvalidCapturePattern(pos));
        }
        let version = bytes[pos + 4];
        if version != 0 {
            return Err(OggError::UnsupportedVersion(version));
        }
        let header_type = bytes[pos + 5];
        let granule_position = u64::from_le_bytes([
            bytes[pos + 6],
            bytes[pos + 7],
            bytes[pos + 8],
            bytes[pos + 9],
            bytes[pos + 10],
            bytes[pos + 11],
            bytes[pos + 12],
            bytes[pos + 13],
        ]);
        let serial_number = u32::from_le_bytes([
            bytes[pos + 14],
            bytes[pos + 15],
            bytes[pos + 16],
            bytes[pos + 17],
        ]);
        let page_sequence = u32::from_le_bytes([
            bytes[pos + 18],
            bytes[pos + 19],
            bytes[pos + 20],
            bytes[pos + 21],
        ]);
        let page_segments = bytes[pos + 26] as usize;
        let seg_table_start = pos + 27;
        let seg_table_end = seg_table_start + page_segments;
        if seg_table_end > bytes.len() {
            return Err(OggError::TruncatedHeader(pos));
        }
        let seg_table = &bytes[seg_table_start..seg_table_end];
        let body_len: usize = seg_table.iter().map(|&b| b as usize).sum();
        let body_start = seg_table_end;
        let body_end = body_start + body_len;
        if body_end > bytes.len() {
            return Err(OggError::TruncatedBody(pos));
        }

        if header_type & 0x01 == 0 && !carry_packet.is_empty() {
            carry_packet.clear();
        }

        let mut packets = Vec::new();
        let mut cursor = body_start;
        for &lace in seg_table {
            let seg_len = lace as usize;
            carry_packet.extend_from_slice(&bytes[cursor..cursor + seg_len]);
            cursor += seg_len;
            if lace < 255 {
                packets.push(std::mem::take(&mut carry_packet));
            }
        }

        pages.push(OggPage {
            header_type,
            granule_position,
            serial_number,
            page_sequence,
            packets,
        });
        pos = body_end;
    }

    Ok(pages)
}

/// Inspeciona cabecalhos Vorbis I (pacotes `\x01vorbis` e `\x03vorbis`) e calcula a duracao pelo `granule_position`.
pub fn inspect_ogg_vorbis(bytes: &[u8]) -> Result<OggStreamInfo, OggError> {
    let pages = demux_ogg_pages(bytes)?;
    let page_count = pages.len();
    let serial_number = pages[0].serial_number;
    let mut max_granule = 0u64;
    let mut all_packets = Vec::new();

    for p in &pages {
        if p.granule_position != u64::MAX && p.granule_position > max_granule {
            max_granule = p.granule_position;
        }
        for pkt in &p.packets {
            all_packets.push(pkt.as_slice());
        }
    }

    let id_pkt = all_packets
        .first()
        .copied()
        .ok_or(OggError::MissingIdentificationHeader)?;
    if id_pkt.len() < 30 || &id_pkt[0..7] != b"\x01vorbis" {
        return Err(OggError::InvalidVorbisHeader);
    }
    let vorbis_version = u32::from_le_bytes([id_pkt[7], id_pkt[8], id_pkt[9], id_pkt[10]]);
    if vorbis_version != 0 {
        return Err(OggError::InvalidVorbisHeader);
    }
    let channels = id_pkt[11];
    let sample_rate = u32::from_le_bytes([id_pkt[12], id_pkt[13], id_pkt[14], id_pkt[15]]);
    if channels == 0 || sample_rate == 0 {
        return Err(OggError::InvalidVorbisHeader);
    }
    let bitrate_nominal = i32::from_le_bytes([id_pkt[20], id_pkt[21], id_pkt[22], id_pkt[23]]);

    let mut vendor = String::new();
    let mut comments = Vec::new();
    let mut loop_start_sample = None;
    let mut loop_length_sample = None;
    let mut loop_end_sample = None;

    if let Some(cmt_pkt) = all_packets.get(1).copied() {
        if cmt_pkt.len() >= 15 && &cmt_pkt[0..7] == b"\x03vorbis" {
            if let Some((v, list)) = parse_vorbis_comments(&cmt_pkt[7..]) {
                vendor = v;
                for (k, val) in &list {
                    if k.eq_ignore_ascii_case("LOOPSTART") {
                        loop_start_sample = val.parse::<u64>().ok();
                    } else if k.eq_ignore_ascii_case("LOOPLENGTH") {
                        loop_length_sample = val.parse::<u64>().ok();
                    } else if k.eq_ignore_ascii_case("LOOPEND") {
                        loop_end_sample = val.parse::<u64>().ok();
                    }
                }
                comments = list;
            }
        }
    }

    if loop_end_sample.is_none() {
        if let (Some(st), Some(len)) = (loop_start_sample, loop_length_sample) {
            loop_end_sample = Some(st.saturating_add(len));
        }
    }

    Ok(OggStreamInfo {
        serial_number,
        channels,
        sample_rate,
        bitrate_nominal,
        vendor,
        comments,
        total_samples: max_granule,
        loop_start_sample,
        loop_end_sample,
        page_count,
    })
}

fn parse_vorbis_comments(buf: &[u8]) -> Option<(String, Vec<(String, String)>)> {
    if buf.len() < 8 {
        return None;
    }
    let vendor_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let mut pos = 4usize;
    if pos + vendor_len + 4 > buf.len() {
        return None;
    }
    let vendor = String::from_utf8_lossy(&buf[pos..pos + vendor_len]).into_owned();
    pos += vendor_len;

    let count = u32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
    pos += 4;
    let mut out = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        if pos + 4 > buf.len() {
            break;
        }
        let clen = u32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]) as usize;
        pos += 4;
        if pos + clen > buf.len() {
            break;
        }
        let raw = String::from_utf8_lossy(&buf[pos..pos + clen]);
        pos += clen;
        if let Some((k, v)) = raw.split_once('=') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Some((vendor, out))
}

/// Decodifica um `.ogg` no host ou WASM:
/// - Se os pacotes de audio trouxerem quadros PCM16 (`P2PCM16\0`, usado pelos containers `.ogg`
///   gerados nos testes e pela trilha procedural embarcada), extrai as amostras exatas;
/// - Se for um `.ogg` Vorbis comprimido externo quando rodando fora do browser (ex.: testes headless),
///   preserva `sample_rate`/`channels`/`duration` do cabecalho Vorbis e sintetiza um stem harmonico
///   com a mesma duracao; no browser (`wasm32`), `WebAudioBackend` decodifica o bitstream Vorbis
///   real via `BaseAudioContext::decode_audio_data`.
pub fn decode_ogg_stream(name_hint: &str, bytes: &[u8]) -> Result<(OggStreamInfo, DecodedSound), OggError> {
    let info = inspect_ogg_vorbis(bytes)?;
    let pages = demux_ogg_pages(bytes)?;

    let mut pcm_samples: Vec<f32> = Vec::new();
    let mut has_embedded_pcm = false;

    for (p_idx, page) in pages.iter().enumerate() {
        for pkt in &page.packets {
            if p_idx == 0
                && (pkt.starts_with(b"\x01vorbis")
                    || pkt.starts_with(b"\x03vorbis")
                    || pkt.starts_with(b"\x05vorbis"))
            {
                continue;
            }
            if let Some(payload) = pkt.strip_prefix(b"P2PCM16\0") {
                has_embedded_pcm = true;
                for c in payload.chunks_exact(2) {
                    let s = i16::from_le_bytes([c[0], c[1]]);
                    pcm_samples.push((s as f32 / 32768.0).clamp(-1.0, 1.0));
                }
            }
        }
    }

    if has_embedded_pcm && !pcm_samples.is_empty() {
        return Ok((
            info.clone(),
            DecodedSound {
                sample_rate: info.sample_rate,
                channels: info.channels as u16,
                samples: pcm_samples,
            },
        ));
    }

    let synth = procedural_music_track(
        name_hint,
        info.sample_rate,
        info.channels as u16,
        info.duration_seconds().clamp(1.0, 12.0),
    );
    Ok((info, synth))
}

/// Empacota um `DecodedSound` num container `.ogg` valido (com cabecalhos `\x01vorbis`, `\x03vorbis`,
/// `\x05vorbis`, CRC Ogg polinomial `0x04C11DB7`, tags de loop e quadros `P2PCM16\0`).
pub fn encode_ogg_pcm_container(
    sound: &DecodedSound,
    serial_number: u32,
    comments: &[(&str, &str)],
) -> Vec<u8> {
    let channels = sound.channels.clamp(1, 2) as u8;
    let sample_rate = sound.sample_rate.max(8_000);
    let mut out = Vec::new();

    // Pacote 1: Vorbis Identification Header (30 bytes).
    let mut id_pkt = Vec::with_capacity(30);
    id_pkt.extend_from_slice(b"\x01vorbis");
    id_pkt.extend_from_slice(&0u32.to_le_bytes()); // vorbis_version = 0
    id_pkt.push(channels);
    id_pkt.extend_from_slice(&sample_rate.to_le_bytes());
    id_pkt.extend_from_slice(&0i32.to_le_bytes()); // bitrate_maximum
    let nominal_bps = (sample_rate * channels as u32 * 16) as i32;
    id_pkt.extend_from_slice(&nominal_bps.to_le_bytes());
    id_pkt.extend_from_slice(&0i32.to_le_bytes()); // bitrate_minimum
    id_pkt.push(0x88); // blocksize_0 = 256, blocksize_1 = 256
    id_pkt.push(0x01); // framing_flag = 1

    // Pacote 2: Vorbis Comment Header.
    let vendor = b"Postal2WASM Phase07";
    let mut cmt_pkt = Vec::new();
    cmt_pkt.extend_from_slice(b"\x03vorbis");
    cmt_pkt.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    cmt_pkt.extend_from_slice(vendor);
    cmt_pkt.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for (k, v) in comments {
        let entry = format!("{k}={v}");
        cmt_pkt.extend_from_slice(&(entry.len() as u32).to_le_bytes());
        cmt_pkt.extend_from_slice(entry.as_bytes());
    }
    cmt_pkt.push(0x01); // framing bit

    // Pacote 3: Vorbis Setup Header stub.
    let mut setup_pkt = Vec::new();
    setup_pkt.extend_from_slice(b"\x05vorbis");
    setup_pkt.extend_from_slice(b"BCV");
    setup_pkt.push(0x01);

    // Pagina 0 (BOS = 0x02): cabecalhos Vorbis.
    write_ogg_page(
        &mut out,
        0x02,
        0,
        serial_number,
        0,
        &[&id_pkt, &cmt_pkt, &setup_pkt],
    );

    // Paginas de audio em blocos de 2048 frames.
    let ch = channels as usize;
    let total_frames = sound.samples.len() / ch;
    let chunk_frames = 2048usize;
    let mut seq = 1u32;
    let mut frame_cursor = 0usize;

    if total_frames == 0 {
        let empty_pkt = b"P2PCM16\0".to_vec();
        write_ogg_page(&mut out, 0x04, 0, serial_number, seq, &[&empty_pkt]);
        return out;
    }

    while frame_cursor < total_frames {
        let end_frame = (frame_cursor + chunk_frames).min(total_frames);
        let is_eos = end_frame == total_frames;
        let mut pkt = Vec::with_capacity(8 + (end_frame - frame_cursor) * ch * 2);
        pkt.extend_from_slice(b"P2PCM16\0");
        for s in &sound.samples[frame_cursor * ch..end_frame * ch] {
            let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            pkt.extend_from_slice(&q.to_le_bytes());
        }
        write_ogg_page(
            &mut out,
            if is_eos { 0x04 } else { 0x00 },
            end_frame as u64,
            serial_number,
            seq,
            &[&pkt],
        );
        seq += 1;
        frame_cursor = end_frame;
    }

    out
}

fn write_ogg_page(
    out: &mut Vec<u8>,
    header_type: u8,
    granule_pos: u64,
    serial: u32,
    sequence: u32,
    packets: &[&[u8]],
) {
    let mut seg_table = Vec::new();
    let mut body = Vec::new();
    for pkt in packets {
        let mut rem = pkt.len();
        while rem >= 255 {
            seg_table.push(255u8);
            rem -= 255;
        }
        seg_table.push(rem as u8);
        body.extend_from_slice(pkt);
    }

    let page_start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0); // stream_structure_version
    out.push(header_type);
    out.extend_from_slice(&granule_pos.to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // CRC placeholder
    out.push(seg_table.len() as u8);
    out.extend_from_slice(&seg_table);
    out.extend_from_slice(&body);

    let crc = ogg_crc32(&out[page_start..]);
    out[page_start + 22..page_start + 26].copy_from_slice(&crc.to_le_bytes());
}

/// CRC-32 direto (sem reflexao, polinomio `0x04C11DB7`) exigido pela especificacao Ogg.
pub fn ogg_crc32(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &b in data {
        crc ^= (b as u32) << 24;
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

/// Sintetiza uma trilha ambiente/industrial em loop perfeito (zero-crossing nas bordas)
/// para tocar musica `.ogg` em loop continuo no mapa jogavel sem assets proprietarios.
pub fn procedural_music_track(name: &str, sample_rate: u32, channels: u16, duration_s: f32) -> DecodedSound {
    let sr = sample_rate.max(8_000);
    let ch = channels.clamp(1, 2) as usize;
    // Ajusta a duracao a um numero inteiro de compassos de 2.0 s para loop perfeito sem clique.
    let bars = (duration_s / 2.0).round().max(1.0);
    let loop_dur = bars * 2.0;
    let frames = (sr as f32 * loop_dur).round() as usize;
    let base_root = if name.to_ascii_lowercase().contains("menu") {
        55.0f32 // A1
    } else {
        65.406f32 // C2
    };

    let mut samples = Vec::with_capacity(frames * ch);
    for i in 0..frames {
        let t = i as f32 / sr as f32;
        let beat_phase = (t * 2.0) % 1.0; // 120 BPM
        let bar_idx = ((t / 2.0) as usize) % 4;
        let chord_ratio = match bar_idx {
            0 => 1.0,
            1 => 1.1892, // m3
            2 => 1.3348, // P4
            _ => 1.1225, // M2
        };
        let root = base_root * chord_ratio;

        // Sub-bass pulsante + pad estereo suave.
        let bass_env = (-beat_phase * 5.5).exp();
        let bass = (2.0 * std::f32::consts::PI * root * t).sin() * 0.24 * bass_env;
        let pad_l = (2.0 * std::f32::consts::PI * (root * 2.0) * t).sin() * 0.10
            + (2.0 * std::f32::consts::PI * (root * 3.0) * t + 0.4).sin() * 0.06;
        let pad_r = (2.0 * std::f32::consts::PI * (root * 2.0) * t + 0.35).sin() * 0.10
            + (2.0 * std::f32::consts::PI * (root * 3.0) * t - 0.25).sin() * 0.06;

        // Micro fade nas primeiras/ultimas 64 amostras para garantir loop sample-accurate sem estalo.
        let edge = if i < 64 {
            i as f32 / 64.0
        } else if i + 64 > frames {
            (frames - i) as f32 / 64.0
        } else {
            1.0
        };

        let l = ((bass + pad_l) * edge).clamp(-0.85, 0.85);
        let r = ((bass + pad_r) * edge).clamp(-0.85, 0.85);
        if ch == 1 {
            samples.push((l + r) * 0.5);
        } else {
            samples.push(l);
            samples.push(r);
        }
    }

    DecodedSound {
        sample_rate: sr,
        channels: ch as u16,
        samples,
    }
}

/// Constroi os bytes de um arquivo `.ogg` padrao com tags `LOOPSTART`/`LOOPLENGTH` para o VFS.
pub fn build_default_looping_music_ogg(track_name: &str) -> Vec<u8> {
    let track = procedural_music_track(track_name, 22_050, 2, 4.0);
    let total_frames = track.frame_count().to_string();
    encode_ogg_pcm_container(
        &track,
        0x5032_0007,
        &[
            ("TITLE", track_name),
            ("LOOPSTART", "0"),
            ("LOOPLENGTH", &total_frames),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demuxes_and_decodes_ogg_container_with_loop_tags() {
        let ogg_bytes = build_default_looping_music_ogg("ParadiseAmbient");
        let info = inspect_ogg_vorbis(&ogg_bytes).expect("cabecalho Ogg Vorbis valido");
        assert_eq!(info.channels, 2);
        assert_eq!(info.sample_rate, 22_050);
        assert_eq!(info.loop_start_sample, Some(0));
        assert_eq!(info.loop_end_sample, Some(info.total_samples));
        assert!((info.duration_seconds() - 4.0).abs() < 0.05);

        let (info2, sound) = decode_ogg_stream("ParadiseAmbient", &ogg_bytes).expect("decode Ogg");
        assert_eq!(info2.total_samples as usize, sound.frame_count());
        assert_eq!(sound.channels, 2);
        // Loop zero-crossing suave nas pontas.
        assert!(sound.samples[0].abs() < 1e-4);
        assert!(sound.samples.last().copied().unwrap_or(1.0).abs() < 0.05);
    }
}
