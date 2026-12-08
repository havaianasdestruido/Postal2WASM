//! Espacializacao 3D UE2 e reverb de zona (`I3DL2Listener` / EAX).
//!
//! Convencoes de coordenadas UE2 (identicas a `vm::value::rotator_axes` e `renderer::camera`):
//! - `X` = frente (`Forward`), `Y` = esquerda (`Left`), `Z` = cima (`Up`).
//! - Logo, o eixo da DIREITA do ouvinte e `-Y` local (`forward x up`).
//! - Em UE2 (`Actor.uc`), `SoundRadius` padrao = `64`, e a distancia maxima audivel em unidades
//!   Unreal vale `SoundRadius * 25.0` (ou `Radius` explicito passado a `PlaySound` quando ja em UU).

use crate::renderer::bsp::BspLevel;
use crate::vm::value::rotator_axes;

/// Pose 3D do ouvinte (normalmente a camera / cabeca do `Pawn` local).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListenerPose {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    /// Rotador UE2 `(pitch, yaw, roll)` em URU (`65536 = 2*PI`).
    pub rotation: (i32, i32, i32),
    pub zone_index: usize,
}

impl Default for ListenerPose {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 64.0],
            velocity: [0.0, 0.0, 0.0],
            rotation: (0, 0, 0),
            zone_index: 0,
        }
    }
}

impl ListenerPose {
    /// Vetores ortonormais `(forward, right, up)` do ouvinte no espaco UE2.
    pub fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let (x, _y, z) = rotator_axes(self.rotation.0, self.rotation.1, self.rotation.2);
        let fwd = [x.0, x.1, x.2];
        let up = [z.0, z.1, z.2];
        // `forward x up` aponta para a DIREITA no sistema UE2 (X frente, Y esquerda, Z cima).
        let right = [
            fwd[1] * up[2] - fwd[2] * up[1],
            fwd[2] * up[0] - fwd[0] * up[2],
            fwd[0] * up[1] - fwd[1] * up[0],
        ];
        (fwd, right, up)
    }

    /// Converte uma posicao UE2 `(x, y, z)` para espaco Web Audio (`+X` direita, `+Y` cima, `-Z` frente).
    /// Escala padrao: `1 metro = 52.5 unidades Unreal` (~1 UU = 1.9 cm).
    pub fn ue_to_webaudio_meters(pos: [f32; 3]) -> [f32; 3] {
        const SCALE: f32 = 1.0 / 52.5;
        [-pos[1] * SCALE, pos[2] * SCALE, -pos[0] * SCALE]
    }
}

/// Modo de oclusao `ESoundOcclusion` de `Actor.uc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoundOcclusionMode {
    #[default]
    Default,
    None,
    Bsp,
    StaticMeshes,
    All,
}

impl SoundOcclusionMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::None,
            2 => Self::Bsp,
            3 => Self::StaticMeshes,
            4 => Self::All,
            _ => Self::Default,
        }
    }
}

/// Resultado do calculo espacial 3D para uma voz ativa.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialGain {
    pub distance: f32,
    /// Ganho escalar de distancia (`0.0 ..= 1.0`).
    pub attenuation: f32,
    /// Pan estereo (`-1.0` esquerda total, `0.0` centro, `+1.0` direita total).
    pub pan: f32,
    /// Ganhos equal-power `(left, right)` ja multiplicados por atenuacao e oclusao.
    pub left_gain: f32,
    pub right_gain: f32,
    /// Fator de corte low-pass (`0.15 ..= 1.0`) causado por distancia + oclusao BSP + fonte atras do ouvinte.
    pub lowpass_factor: f32,
    /// Nivel de envio (send) para o barramento de reverb da zona (`0.0 ..= 1.0`).
    pub reverb_send: f32,
}

/// Converte o `Radius` do UE2 para unidades de mundo (UU).
/// Em `Actor.uc`: `SoundRadius=64` equivale a ~1600 UU; chamadas `PlaySound(..., Radius=1200)`
/// muitas vezes ja passam valores grandes em UU. Valores `<= 0` usam o padrao `1600.0`.
pub fn normalize_ue_sound_radius(raw_radius: f32) -> f32 {
    if !raw_radius.is_finite() || raw_radius <= 0.0 {
        1600.0
    } else if raw_radius <= 160.0 {
        raw_radius * 25.0
    } else {
        raw_radius
    }
}

/// Calcula pan equal-power, atenuacao por distancia UE2, filtragem traseira/oclusao e reverb send.
pub fn compute_spatial_gain(
    listener: &ListenerPose,
    source_pos: [f32; 3],
    max_distance_uu: f32,
    occluded: bool,
    reverse_stereo: bool,
) -> SpatialGain {
    let max_dist = normalize_ue_sound_radius(max_distance_uu).max(64.0);
    let ref_dist = (max_dist * 0.12).clamp(48.0, 256.0);

    let dx = source_pos[0] - listener.position[0];
    let dy = source_pos[1] - listener.position[1];
    let dz = source_pos[2] - listener.position[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();

    let attenuation = if dist <= ref_dist {
        1.0
    } else if dist >= max_dist {
        0.0
    } else {
        let norm = (dist - ref_dist) / (max_dist - ref_dist);
        // Curva quadratica suave identica ao rolloff de ALAudio/UE2.
        (1.0 - norm) * (1.0 - norm)
    };

    let (fwd, right, _up) = listener.basis();
    let (mut pan, front_dot) = if dist > 1e-3 {
        let inv = 1.0 / dist;
        let dir = [dx * inv, dy * inv, dz * inv];
        let r_dot = (dir[0] * right[0] + dir[1] * right[1] + dir[2] * right[2]).clamp(-1.0, 1.0);
        let f_dot = (dir[0] * fwd[0] + dir[1] * fwd[1] + dir[2] * fwd[2]).clamp(-1.0, 1.0);
        (r_dot, f_dot)
    } else {
        (0.0, 1.0)
    };

    if reverse_stereo {
        pan = -pan;
    }

    // Lei de pan equal-power (`sin`/`cos` em `[0, PI/2]`).
    let angle = (pan + 1.0) * 0.25 * std::f32::consts::PI;
    let (sin_a, cos_a) = angle.sin_cos();

    let occlusion_gain = if occluded { 0.42 } else { 1.0 };
    // Sombra acustica leve quando a fonte esta atras da cabeca (`front_dot < 0`).
    let rear_shadow = if front_dot < 0.0 {
        1.0 + 0.22 * front_dot
    } else {
        1.0
    };
    let net = attenuation * occlusion_gain * rear_shadow;

    let dist_hf = 1.0 - 0.35 * (dist / max_dist).clamp(0.0, 1.0);
    let rear_hf = if front_dot < 0.0 {
        1.0 + 0.30 * front_dot
    } else {
        1.0
    };
    let occ_hf = if occluded { 0.35 } else { 1.0 };
    let lowpass_factor = (dist_hf * rear_hf * occ_hf).clamp(0.12, 1.0);

    // Fontes mais distantes alimentam proporcionalmente mais a cauda reverberante da sala.
    let wet_curve = (0.25 + 0.55 * (dist / max_dist).clamp(0.0, 1.0)) * attenuation.sqrt();

    SpatialGain {
        distance: dist,
        attenuation,
        pan,
        left_gain: cos_a * net,
        right_gain: sin_a * net,
        lowpass_factor,
        reverb_send: wet_curve.clamp(0.0, 1.0),
    }
}

/// Verifica se o segmento entre a fonte e o ouvinte cruza uma parede opaca do `BspLevel`
/// ou fica em zonas desconectadas.
pub fn is_occluded_by_bsp(
    level: &BspLevel,
    listener_pos: [f32; 3],
    source_pos: [f32; 3],
    mode: SoundOcclusionMode,
) -> bool {
    if matches!(mode, SoundOcclusionMode::None) {
        return false;
    }
    let lz = level.zone_at(listener_pos);
    let sz = level.zone_at(source_pos);
    if lz != sz {
        let reachable = level.visible_zones(lz);
        if !reachable.get(sz).copied().unwrap_or(false) {
            return true;
        }
    }
    for surf in &level.surfaces {
        if let Some(zone) = level.zones.get(surf.zone_index) {
            if zone.is_sky {
                continue;
            }
        }
        let p = surf.plane;
        let d0 = p[0] * listener_pos[0] + p[1] * listener_pos[1] + p[2] * listener_pos[2] + p[3];
        let d1 = p[0] * source_pos[0] + p[1] * source_pos[1] + p[2] * source_pos[2] + p[3];
        // Se os pontos estao em lados estritamente opostos de uma superficie BSP solida, ha oclusao.
        if (d0 > 2.0 && d1 < -2.0) || (d0 < -2.0 && d1 > 2.0) {
            return true;
        }
    }
    false
}

// ============================================================================
// Reverb de Zona (`I3DL2Listener` / presets EAX do UE2)
// ============================================================================

/// Parametros de reverb de zona baseados em `Engine/Classes/I3DL2Listener.uc`.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneReverbPreset {
    pub name: String,
    /// Atenuacao da sala em millibels (`-10000 .. 0`, padrao `-1000`).
    pub room_mb: i32,
    /// Atenuacao de altas frequencias em millibels (`-10000 .. 0`, padrao `-100`).
    pub room_hf_mb: i32,
    /// Tempo de decaimento RT60 em segundos (`0.1 .. 20.0`, padrao `1.49`).
    pub decay_time_s: f32,
    /// Razao de decaimento HF/LF (`0.1 .. 2.0`, padrao `0.83`).
    pub decay_hf_ratio: f32,
    /// Ganho das primeiras reflexoes em millibels (padrao `-2602`).
    pub reflections_mb: i32,
    /// Atraso das primeiras reflexoes em segundos (padrao `0.007`).
    pub reflections_delay_s: f32,
    /// Ganho da cauda tardia em millibels (padrao `200`).
    pub reverb_mb: i32,
    /// Atraso da cauda tardia em segundos (padrao `0.011`).
    pub reverb_delay_s: f32,
    /// Difusao (`0.0 .. 1.0`, padrao `1.0`).
    pub diffusion: f32,
    /// Nivel wet escalar resultante (`0.0 .. 1.0`) para o barramento de reverb.
    pub wet_level: f32,
}

impl Default for ZoneReverbPreset {
    fn default() -> Self {
        Self::room_default()
    }
}

impl ZoneReverbPreset {
    /// Valores `defaultproperties` exatos de `I3DL2Listener.uc` (sala media).
    pub fn room_default() -> Self {
        Self {
            name: "Room".to_string(),
            room_mb: -1000,
            room_hf_mb: -100,
            decay_time_s: 1.49,
            decay_hf_ratio: 0.83,
            reflections_mb: -2602,
            reflections_delay_s: 0.007,
            reverb_mb: 200,
            reverb_delay_s: 0.011,
            diffusion: 1.0,
            wet_level: 0.28,
        }
    }

    /// Zona aberta / ceu (`is_sky` ou exterior): quase sem reflexoes tardias.
    pub fn outdoor() -> Self {
        Self {
            name: "Outdoor".to_string(),
            room_mb: -2800,
            room_hf_mb: -900,
            decay_time_s: 0.35,
            decay_hf_ratio: 0.45,
            reflections_mb: -3200,
            reflections_delay_s: 0.020,
            reverb_mb: -1600,
            reverb_delay_s: 0.035,
            diffusion: 0.65,
            wet_level: 0.06,
        }
    }

    /// Corredor / esgoto / galpao grande (cauda longa e reflexiva).
    pub fn hall() -> Self {
        Self {
            name: "Hall".to_string(),
            room_mb: -600,
            room_hf_mb: -250,
            decay_time_s: 2.35,
            decay_hf_ratio: 0.72,
            reflections_mb: -1400,
            reflections_delay_s: 0.012,
            reverb_mb: 350,
            reverb_delay_s: 0.022,
            diffusion: 1.0,
            wet_level: 0.44,
        }
    }

    /// Escolhe automaticamente o preset de reverb para uma zona do `BspLevel`.
    pub fn for_zone(level: &BspLevel, zone_index: usize) -> Self {
        let Some(zone) = level.zones.get(zone_index) else {
            return Self::room_default();
        };
        if zone.is_sky {
            return Self::outdoor();
        }
        let low = zone.name.to_ascii_lowercase();
        if low.contains("sky") || low.contains("out") || low.contains("street") {
            Self::outdoor()
        } else if low.contains("hall") || low.contains("sewer") || low.contains("cave") || low.contains("mall") {
            Self::hall()
        } else {
            let mut p = Self::room_default();
            p.name = zone.name.clone();
            p
        }
    }

    /// Sintetiza uma resposta ao impulso (IR) estereo deterministica para `ConvolverNode`
    /// a partir dos parametros I3DL2 (`decay_time_s`, `reflections_delay_s`, `reverb_delay_s`, `room_hf_mb`).
    pub fn build_impulse_response(&self, sample_rate: u32) -> (Vec<f32>, Vec<f32>) {
        let sr = sample_rate.max(8_000);
        let decay = self.decay_time_s.clamp(0.12, 4.0);
        let frames = ((sr as f32 * decay).round() as usize).clamp(256, (sr * 4) as usize);
        let mut left = vec![0.0f32; frames];
        let mut right = vec![0.0f32; frames];

        let early_idx = ((self.reflections_delay_s.max(0.001) * sr as f32) as usize).min(frames - 1);
        let late_idx = ((self.reverb_delay_s.max(0.003) * sr as f32) as usize).min(frames - 1);
        let hf_damp = (1.0 - (self.room_hf_mb.abs() as f32 / 4000.0).clamp(0.0, 0.85))
            * self.decay_hf_ratio.clamp(0.2, 1.2);

        // Primeiras reflexoes discretas descorrelacionadas L/R.
        let taps = [
            (early_idx, 0.55f32, 0.40f32),
            ((early_idx + sr as usize / 95).min(frames - 1), -0.38, 0.48),
            ((early_idx + sr as usize / 53).min(frames - 1), 0.31, -0.34),
            ((early_idx + sr as usize / 37).min(frames - 1), -0.22, 0.26),
        ];
        for (idx, gl, gr) in taps {
            left[idx] += gl;
            right[idx] += gr;
        }

        // Cauda difusa exponencial (-60 dB em `decay_time_s`) com amortecimento HF.
        let mut seed_l = 0x13D1_2001u32;
        let mut seed_r = 0x13D1_2002u32;
        let mut lp_l = 0.0f32;
        let mut lp_r = 0.0f32;
        let alpha = hf_damp.clamp(0.15, 0.95);

        for i in late_idx..frames {
            let t = (i - late_idx) as f32 / sr as f32;
            // exp(-6.907755 * t / RT60) = 10^(-3 * t / RT60) (-60 dB).
            let env = (-6.907_755 * t / decay).exp() * self.diffusion.clamp(0.2, 1.0);
            seed_l = seed_l.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed_r = seed_r.wrapping_mul(2_269_5477).wrapping_add(1);
            let nl = (((seed_l >> 8) as f32 / 8_388_608.0) - 1.0) * env * 0.35;
            let nr = (((seed_r >> 8) as f32 / 8_388_608.0) - 1.0) * env * 0.35;
            lp_l += alpha * (nl - lp_l);
            lp_r += alpha * (nr - lp_r);
            left[i] = (left[i] + lp_l).clamp(-1.0, 1.0);
            right[i] = (right[i] + lp_r).clamp(-1.0, 1.0);
        }

        (left, right)
    }
}

/// Reverb Schroeder em tempo real (4 filtros comb paralelos + 2 all-pass em serie por canal)
/// usado pelo mixer host-side e replicado no `AudioWorkletProcessor`.
#[derive(Debug, Clone)]
pub struct SchroederReverb {
    comb_l: [CombLine; 4],
    comb_r: [CombLine; 4],
    allpass_l: [AllpassLine; 2],
    allpass_r: [AllpassLine; 2],
    pub wet_level: f32,
}

#[derive(Debug, Clone)]
struct CombLine {
    buf: Vec<f32>,
    idx: usize,
    feedback: f32,
    damp: f32,
    filter_store: f32,
}

impl CombLine {
    fn new(len: usize, feedback: f32, damp: f32) -> Self {
        Self {
            buf: vec![0.0; len.max(16)],
            idx: 0,
            feedback,
            damp,
            filter_store: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * (1.0 - self.damp) + self.filter_store * self.damp;
        self.buf[self.idx] = input + self.filter_store * self.feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

#[derive(Debug, Clone)]
struct AllpassLine {
    buf: Vec<f32>,
    idx: usize,
    feedback: f32,
}

impl AllpassLine {
    fn new(len: usize, feedback: f32) -> Self {
        Self {
            buf: vec![0.0; len.max(8)],
            idx: 0,
            feedback,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = -input + buf_out;
        self.buf[self.idx] = input + buf_out * self.feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

impl SchroederReverb {
    pub fn new(sample_rate: u32, preset: &ZoneReverbPreset) -> Self {
        let scale = sample_rate.max(8_000) as f32 / 44_100.0;
        let mut r = Self {
            comb_l: [
                CombLine::new((1116.0 * scale) as usize, 0.78, 0.25),
                CombLine::new((1188.0 * scale) as usize, 0.78, 0.25),
                CombLine::new((1277.0 * scale) as usize, 0.78, 0.25),
                CombLine::new((1356.0 * scale) as usize, 0.78, 0.25),
            ],
            comb_r: [
                CombLine::new(((1116.0 + 23.0) * scale) as usize, 0.78, 0.25),
                CombLine::new(((1188.0 + 23.0) * scale) as usize, 0.78, 0.25),
                CombLine::new(((1277.0 + 23.0) * scale) as usize, 0.78, 0.25),
                CombLine::new(((1356.0 + 23.0) * scale) as usize, 0.78, 0.25),
            ],
            allpass_l: [
                AllpassLine::new((556.0 * scale) as usize, 0.5),
                AllpassLine::new((441.0 * scale) as usize, 0.5),
            ],
            allpass_r: [
                AllpassLine::new(((556.0 + 23.0) * scale) as usize, 0.5),
                AllpassLine::new(((441.0 + 23.0) * scale) as usize, 0.5),
            ],
            wet_level: preset.wet_level,
        };
        r.apply_preset(preset);
        r
    }

    pub fn apply_preset(&mut self, preset: &ZoneReverbPreset) {
        let fb = (0.45 + (preset.decay_time_s / 4.5) * 0.45).clamp(0.35, 0.91);
        let damp = (1.0 - preset.decay_hf_ratio.clamp(0.2, 1.0) * 0.75).clamp(0.12, 0.75);
        for c in &mut self.comb_l {
            c.feedback = fb;
            c.damp = damp;
        }
        for c in &mut self.comb_r {
            c.feedback = fb;
            c.damp = damp;
        }
        self.wet_level = preset.wet_level.clamp(0.0, 0.85);
    }

    #[inline]
    pub fn process_stereo(&mut self, send_mono: f32) -> (f32, f32) {
        if self.wet_level <= 1e-4 {
            return (0.0, 0.0);
        }
        let inp = send_mono * 0.035;
        let mut l = 0.0f32;
        let mut r = 0.0f32;
        for c in &mut self.comb_l {
            l += c.process(inp);
        }
        for c in &mut self.comb_r {
            r += c.process(inp);
        }
        for a in &mut self.allpass_l {
            l = a.process(l);
        }
        for a in &mut self.allpass_r {
            r = a.process(r);
        }
        (l * self.wet_level, r * self.wet_level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listener_right_and_pan_follow_ue2_left_handed_rotator() {
        // Ouvinte na origem olhando para +X (`yaw = 0`): Y+ e ESQUERDA, Y- e DIREITA.
        let listener = ListenerPose::default();
        let right_src = compute_spatial_gain(&listener, [0.0, -300.0, 64.0], 1600.0, false, false);
        let left_src = compute_spatial_gain(&listener, [0.0, 300.0, 64.0], 1600.0, false, false);
        assert!(right_src.pan > 0.9, "Y- deve estar a direita: pan={}", right_src.pan);
        assert!(right_src.right_gain > right_src.left_gain);
        assert!(left_src.pan < -0.9, "Y+ deve estar a esquerda: pan={}", left_src.pan);
        assert!(left_src.left_gain > left_src.right_gain);

        // ReverseStereo inverte L/R.
        let rev = compute_spatial_gain(&listener, [0.0, -300.0, 64.0], 1600.0, false, true);
        assert!(rev.left_gain > rev.right_gain);
    }

    #[test]
    fn distance_attenuation_and_bsp_occlusion_work() {
        let listener = ListenerPose::default();
        let near = compute_spatial_gain(&listener, [50.0, 0.0, 64.0], 1600.0, false, false);
        let mid = compute_spatial_gain(&listener, [800.0, 0.0, 64.0], 1600.0, false, false);
        let far = compute_spatial_gain(&listener, [2000.0, 0.0, 64.0], 1600.0, false, false);
        assert!((near.attenuation - 1.0).abs() < 1e-5);
        assert!(mid.attenuation > 0.0 && mid.attenuation < 1.0);
        assert_eq!(far.attenuation, 0.0);

        let level = BspLevel::demo();
        // Dentro da sala [-500..500]: sem oclusao.
        assert!(!is_occluded_by_bsp(
            &level,
            [0.0, 0.0, 100.0],
            [200.0, 100.0, 100.0],
            SoundOcclusionMode::Default
        ));
        // Atraves da parede norte (`y = +500`): ocluido.
        assert!(is_occluded_by_bsp(
            &level,
            [0.0, 0.0, 100.0],
            [0.0, 750.0, 100.0],
            SoundOcclusionMode::Default
        ));
    }

    #[test]
    fn zone_reverb_presets_and_impulse_response_are_valid() {
        let level = BspLevel::demo();
        let room = ZoneReverbPreset::for_zone(&level, 0);
        let sky = ZoneReverbPreset::for_zone(&level, 1);
        assert!(room.wet_level > sky.wet_level);

        let (ir_l, ir_r) = room.build_impulse_response(44_100);
        assert_eq!(ir_l.len(), ir_r.len());
        assert!(ir_l.iter().any(|v| v.abs() > 0.1));

        let mut rev = SchroederReverb::new(44_100, &room);
        let _ = rev.process_stereo(1.0);
        let mut energy = 0.0f32;
        for _ in 0..4000 {
            let (l, r) = rev.process_stereo(0.0);
            energy += l.abs() + r.abs();
        }
        assert!(energy > 0.01, "cauda Schroeder deve reverberar apos impulso");
    }
}
