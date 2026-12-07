//! Sintese procedural de audio (Phase 07) — logica pura, testavel no host.
//!
//! Os assets `.ogg`/`.uax` do jogo sao decodificados pelo navegador
//! (`AudioContext.decodeAudioData`); enquanto os pacotes nao estao
//! embarcados, os sons da demonstracao (tiro, passos, pulo, recarga, UI,
//! musica ambiente e o impulso do reverb) sao **sintetizados aqui** como
//! WAV PCM 16-bit, que o proprio `decodeAudioData` tambem decodifica.
//!
//! Tudo e deterministico (LCG proprio), para os testes nao dependerem de
//! aleatoriedade externa.

/// Taxa de amostragem dos WAVs sintetizados.
pub const SAMPLE_RATE: u32 = 22050;

/// Gerador congruente linear deterministico (Numerical Recipes).
pub struct Lcg(u32);

impl Lcg {
    pub fn new(seed: u32) -> Self {
        Self(seed | 1)
    }

    /// `f32` uniforme em `[0, 1)`.
    pub fn next_f32(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / 16_777_216.0
    }

    /// Ruido branco em `[-1, 1]`.
    pub fn noise(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

/// Codifica amostras PCM 16-bit mono como WAV (RIFF) completo.
pub fn encode_wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // bloco fmt
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // bloco alinhado
    out.extend_from_slice(&16u16.to_le_bytes()); // bits por amostra
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Amostra `f32` -> `i16` com soft clip (evita clipping duro).
fn to_i16(v: f32) -> i16 {
    let c = v.tanh();
    (c * 32767.0).clamp(-32768.0, 32767.0) as i16
}

fn seconds(rate: u32, secs: f32) -> usize {
    ((secs * rate as f32).round() as usize).max(1)
}

/// Tiro de arma: explosao de ruido com decaimento + "corpo" grave (sine
/// caindo de 160 Hz para 45 Hz). ~0.35 s.
pub fn gunshot() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.35);
    let mut rng = Lcg::new(0xC0FFEE);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 22.0).exp();
        let body = (2.0 * std::f32::consts::PI * (160.0 - 115.0 * (t / 0.35)) * t).sin();
        let v = 0.85 * rng.noise() * env + 0.45 * body * (-t * 18.0).exp();
        out.push(to_i16(v));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Tiro distante ( eco ): mesmo tiro, mais suave e com decaimento longo.
pub fn distant_shot() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.6);
    let mut rng = Lcg::new(0xD15E17);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 6.0).exp();
        let v = 0.4 * rng.noise() * env;
        out.push(to_i16(v));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Passo: rajada curta de ruido filtrado (baixa frequencia). ~0.09 s.
pub fn footstep() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.09);
    let mut rng = Lcg::new(0xF007);
    let mut out = Vec::with_capacity(n);
    let mut lp = 0.0f32;
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 60.0).exp();
        lp += 0.25 * (rng.noise() - lp); // filtro passa-baixa simples
        out.push(to_i16(0.9 * lp * env));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Pulo: "whoosh" curto subindo de tom. ~0.18 s.
pub fn jump() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.18);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let k = t / 0.18;
        let f = 300.0 + 700.0 * k;
        let env = (k * std::f32::consts::PI).sin();
        out.push(to_i16(0.5 * (2.0 * std::f32::consts::PI * f * t).sin() * env));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Aterrissagem: baque seco. ~0.12 s.
pub fn land() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.12);
    let mut rng = Lcg::new(0x1A0D);
    let mut out = Vec::with_capacity(n);
    let mut lp = 0.0f32;
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 45.0).exp();
        lp += 0.4 * (rng.noise() - lp);
        let body = (2.0 * std::f32::consts::PI * 90.0 * t).sin();
        out.push(to_i16(0.8 * lp * env + 0.3 * body * env));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Recarga: dois "clicks" mecanicos. ~0.4 s.
pub fn reload() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.4);
    let mut rng = Lcg::new(0xBE10AD);
    let mut out = vec![0i16; n];
    let click = |out: &mut Vec<i16>, start_s: f32, dur_s: f32, amp: f32, rng: &mut Lcg| {
        let s0 = seconds(SAMPLE_RATE, start_s);
        let len = seconds(SAMPLE_RATE, dur_s);
        for j in 0..len {
            let idx = s0 + j;
            if idx >= out.len() {
                break;
            }
            let t = j as f32 / SAMPLE_RATE as f32;
            let env = (-t * 90.0).exp();
            out[idx] = to_i16(amp * (rng.noise() * 0.7 + (2.0 * std::f32::consts::PI * 1800.0 * t).sin()) * env);
        }
    };
    click(&mut out, 0.02, 0.05, 0.7, &mut rng);
    click(&mut out, 0.22, 0.06, 0.8, &mut rng);
    encode_wav(&out, SAMPLE_RATE)
}

/// Troca de arma: click curto. ~0.08 s.
pub fn weapon_switch() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.08);
    let mut rng = Lcg::new(0xA9E90);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 70.0).exp();
        out.push(to_i16(0.6 * rng.noise() * env));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Click de UI/menu. ~0.05 s.
pub fn ui_click() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.05);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 120.0).exp();
        out.push(to_i16(0.5 * (2.0 * std::f32::consts::PI * 2200.0 * t).sin() * env));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Impacto/sangue: "splat" curto de ruido molhado. ~0.15 s.
pub fn blood_hit() -> Vec<u8> {
    let n = seconds(SAMPLE_RATE, 0.15);
    let mut rng = Lcg::new(0xB100D & 0xFFFF | 1);
    let mut out = Vec::with_capacity(n);
    let mut lp = 0.0f32;
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-t * 30.0).exp();
        lp += 0.5 * (rng.noise() - lp);
        out.push(to_i16(0.7 * lp * env));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Trilha ambiente em loop: drone de dois senos desafinados + LFO lento.
/// `secs` define o tamanho do loop (ex.: 4 s); o loop fecha suave porque as
/// frequencias sao multiplos exatos do periodo.
pub fn ambient_loop(secs: f32) -> Vec<u8> {
    let secs = if secs.is_finite() && secs > 0.5 { secs } else { 4.0 };
    let n = seconds(SAMPLE_RATE, secs);
    let base = SAMPLE_RATE as f32 / n as f32; // frequencia fundamental = 1 ciclo no loop
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let k = i as f32 / n as f32;
        // 55 Hz (2 ciclos) + 55.3 Hz (desafinado) + 110 Hz (1 ciclo exato nao
        // fecha; usa 2 ciclos) -> loop sem click.
        let f1 = 2.0 * base;
        let f2 = 2.0 * base * 1.007;
        let f3 = 4.0 * base;
        let lfo = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * k).sin();
        let v = 0.25 * (2.0 * std::f32::consts::PI * f1 * t).sin()
            + 0.25 * (2.0 * std::f32::consts::PI * f2 * t).sin()
            + 0.12 * lfo * (2.0 * std::f32::consts::PI * f3 * t).sin();
        out.push(to_i16(v));
    }
    encode_wav(&out, SAMPLE_RATE)
}

/// Impulso de reverb (IR) para o `ConvolverNode`: ruido estereo com
/// decaimento exponencial. `decay_s` ~ perfil da zona; o ruido e
/// deterministico. O WAV e decodificado pelo `decodeAudioData`.
pub fn reverb_impulse(decay_s: f32, stereo: bool) -> Vec<u8> {
    let decay = if decay_s.is_finite() && decay_s > 0.1 {
        decay_s.min(8.0)
    } else {
        1.5
    };
    let n = seconds(SAMPLE_RATE, decay);
    let channels = if stereo { 2u16 } else { 1u16 };
    let mut rng = Lcg::new(0x1A11CE);
    let data_len = (n * channels as usize * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2 * channels as u32).to_le_bytes());
    out.extend_from_slice(&(2 * channels as u16).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let env = (-3.0 * t / decay).exp();
        let l = to_i16(0.7 * rng.noise() * env);
        out.extend_from_slice(&l.to_le_bytes());
        if stereo {
            let r = to_i16(0.7 * rng.noise() * env);
            out.extend_from_slice(&r.to_le_bytes());
        }
    }
    out
}

/// Catalogo de sons sintetizados da demonstracao (nome -> WAV).
pub fn demo_sounds() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("sfx.gunshot", gunshot()),
        ("sfx.distant_shot", distant_shot()),
        ("sfx.footstep", footstep()),
        ("sfx.jump", jump()),
        ("sfx.land", land()),
        ("sfx.reload", reload()),
        ("sfx.weapon_switch", weapon_switch()),
        ("sfx.blood_hit", blood_hit()),
        ("ui.click", ui_click()),
        ("music.ambient", ambient_loop(4.0)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_wav(bytes: &[u8]) -> (u32, u16, u32, u32, usize) {
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
        let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
        assert_eq!(&bytes[36..40], b"data");
        let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        assert_eq!(bits, 16);
        (rate, channels, 0, 0, data_len)
    }

    #[test]
    fn wav_header_is_valid() {
        let samples = [0i16, 1000, -1000, 32767, -32768];
        let wav = encode_wav(&samples, 22050);
        let (rate, ch, _, _, data_len) = parse_wav(&wav);
        assert_eq!(rate, 22050);
        assert_eq!(ch, 1);
        assert_eq!(data_len, samples.len() * 2);
        assert_eq!(wav.len(), 44 + data_len);
        // RIFF size = arquivo - 8.
        let riff = u32::from_le_bytes([wav[4], wav[5], wav[6], wav[7]]);
        assert_eq!(riff as usize, wav.len() - 8);
    }

    #[test]
    fn synth_is_deterministic() {
        assert_eq!(gunshot(), gunshot());
        assert_eq!(footstep(), footstep());
        assert_eq!(ambient_loop(4.0), ambient_loop(4.0));
        assert_eq!(reverb_impulse(2.0, true), reverb_impulse(2.0, true));
        // Sementes diferentes -> sons diferentes.
        assert_ne!(gunshot(), distant_shot());
    }

    #[test]
    fn all_demo_sounds_are_valid_wavs() {
        let sounds = demo_sounds();
        assert!(sounds.len() >= 9);
        for (name, wav) in &sounds {
            let (rate, ch, _, _, data_len) = parse_wav(wav);
            assert_eq!(rate, SAMPLE_RATE, "{name}");
            assert!(ch == 1 || *name == "", "{name} mono (IR e so stereo)");
            assert!(data_len > 0, "{name}");
        }
    }

    #[test]
    fn durations_are_sane() {
        // gunshot ~0.35 s mono 22050 Hz -> ~7717 amostras.
        let (_, _, _, _, data_len) = parse_wav(&gunshot());
        let samples = data_len / 2;
        assert!((samples as i32 - 7717).abs() < 200, "samples={samples}");
        // Loop ambiente de 4 s -> ~88200 amostras.
        let (_, _, _, _, data_len) = parse_wav(&ambient_loop(4.0));
        let samples = data_len / 2;
        assert!((samples as i32 - 88200).abs() < 100, "samples={samples}");
    }

    #[test]
    fn ambient_loop_has_no_click_at_the_seam() {
        // O primeiro e o ultimo sample devem ser proximos (loop suave).
        let wav = ambient_loop(4.0);
        let n = (wav.len() - 44) / 2;
        let first = i16::from_le_bytes([wav[44], wav[45]]);
        let last = i16::from_le_bytes([wav[44 + (n - 1) * 2], wav[45 + (n - 1) * 2]]);
        assert!(
            (first as i32 - last as i32).abs() < 3000,
            "first={first} last={last}"
        );
    }

    #[test]
    fn reverb_impulse_is_stereo_when_asked() {
        let ir = reverb_impulse(1.0, true);
        let (rate, ch, _, _, _) = parse_wav(&ir);
        assert_eq!(rate, SAMPLE_RATE);
        assert_eq!(ch, 2);
        let mono = reverb_impulse(1.0, false);
        assert_eq!(parse_wav(&mono).1, 1);
    }

    #[test]
    fn lcg_is_uniform_and_deterministic() {
        let mut a = Lcg::new(42);
        let mut b = Lcg::new(42);
        let mut sum = 0.0;
        for _ in 0..1000 {
            let x = a.next_f32();
            assert_eq!(x, b.next_f32());
            assert!((0.0..1.0).contains(&x));
            sum += x;
        }
        let mean = sum / 1000.0;
        assert!((mean - 0.5).abs() < 0.05, "mean={mean}");
    }
}
