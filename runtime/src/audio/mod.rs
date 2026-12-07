//! Modelo de audio da Phase 07 — logica pura, testavel no host.
//!
//! A camada `wasm32` ([`web`]) implementa o mesmo modelo com Web Audio API
//! (`AudioContext`, `PannerNode`, `ConvolverNode`, `AudioWorklet`); este
//! modulo traz as decisoes de mixagem e espacializacao como funcoes puras:
//!
//! * **Categorias** ([`AudioCategory`]): SFX / Voz / Musica / UI sobre um
//!   master, cada uma com volume proprio (mixagem por categoria).
//! * **3D posicional** ([`spatial_gain`], [`stereo_pan`]): atenuacao por
//!   distancia (min/max + rolloff) e pan estereo relatif ao listener.
//! * **Reverb por zona** ([`ReverbProfile`]): cada zona do mapa manda uma
//!   quantidade de sinal para o convolver (`wet`).
//! * **Trilha** ([`SoundRequest`]): um som a tocar, com categoria, posicao,
//!   volume, pitch, loop e envio de reverb.
//!
//! A decodificacao de `.ogg`/`.uax` acontece no navegador
//! (`AudioContext.decodeAudioData` decodifica Ogg Vorbis nativamente); os
//! sons de demonstracao sao sintetizados em Rust ([`synth`]).

pub mod synth;
#[cfg(target_arch = "wasm32")]
pub mod web;

use crate::renderer::math::Vec3;

/// Categoria de mixagem (ordem = indice do volume em [`AudioMix`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioCategory {
    Master = 0,
    Sfx = 1,
    Voice = 2,
    Music = 3,
    Ui = 4,
}

impl AudioCategory {
    pub const ALL: [AudioCategory; 5] = [
        Self::Master,
        Self::Sfx,
        Self::Voice,
        Self::Music,
        Self::Ui,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Master => "Master",
            Self::Sfx => "SFX",
            Self::Voice => "Voice",
            Self::Music => "Music",
            Self::Ui => "UI",
        }
    }
}

/// Estado do mix (volumes por categoria + mute geral).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioMix {
    pub volumes: [f32; 5],
    pub muted: bool,
}

impl Default for AudioMix {
    fn default() -> Self {
        Self {
            volumes: [1.0, 0.9, 1.0, 0.7, 1.0],
            muted: false,
        }
    }
}

impl AudioMix {
    /// Cria o mix a partir de um vetor de volumes por categoria (ordem de
    /// [`AudioCategory`]) + mute geral — usado pelas opcoes de lancamento.
    pub fn from_volumes(volumes: &[f32; 5], muted: bool) -> Self {
        let mut m = Self::default();
        for (i, v) in volumes.iter().enumerate() {
            m.volumes[i] = if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 };
        }
        m.muted = muted;
        m
    }

    pub fn set_volume(&mut self, cat: AudioCategory, v: f32) {
        self.volumes[cat as usize] = if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 };
    }

    /// Ganho efetivo da categoria (mute geral zera; master e multiplicado).
    pub fn gain(&self, cat: AudioCategory) -> f32 {
        if self.muted {
            return 0.0;
        }
        if cat == AudioCategory::Master {
            return self.volumes[0];
        }
        self.volumes[cat as usize] * self.volumes[AudioCategory::Master as usize]
    }
}

/// Ouvinte (camera do jogador) no espaco UE2.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            forward: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
        }
    }
}

impl Listener {
    /// Eixo da direita do ouvinte (`forward x up`, normalizado).
    pub fn right(&self) -> Vec3 {
        crate::renderer::math::vec3_normalize(crate::renderer::math::vec3_cross(
            self.forward,
            self.up,
        ))
    }
}

/// Parametros de atenuacao 3D (estilo `Sound` do UE2: raio min/max + rolloff).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialParams {
    /// Distancia abaixo da qual o som esta em volume pleno.
    pub min_distance: f32,
    /// Distancia alem da qual o som some.
    pub max_distance: f32,
    /// Expoente da curva de rolloff (1.0 = linear).
    pub rolloff: f32,
}

impl Default for SpatialParams {
    fn default() -> Self {
        Self {
            min_distance: 100.0,
            max_distance: 4000.0,
            rolloff: 1.0,
        }
    }
}

/// Ganho de atenuacao por distancia (0..=1).
///
/// * `d <= min` -> 1; `d >= max` -> 0; no meio, curva de rolloff
///   `((max - d) / (max - min)) ^ rolloff`.
pub fn spatial_gain(distance: f32, params: &SpatialParams) -> f32 {
    if !distance.is_finite() || distance <= 0.0 {
        return 1.0;
    }
    let min = params.min_distance.max(0.0);
    let max = params.max_distance.max(min + 1.0);
    if distance <= min {
        return 1.0;
    }
    if distance >= max {
        return 0.0;
    }
    let rolloff = if params.rolloff.is_finite() && params.rolloff > 0.0 {
        params.rolloff
    } else {
        1.0
    };
    let t = (max - distance) / (max - min);
    t.clamp(0.0, 1.0).powf(rolloff)
}

/// Pan estereo (-1 = esquerda, +1 = direita) do fonte relatif ao listener.
///
/// Fontes na frente/atras ficam no centro; a projecao no eixo da direita do
/// listener define o lado. Retorna 0 para fontes colineares com o olhar.
pub fn stereo_pan(listener: &Listener, source: Vec3) -> f32 {
    let d = [
        source[0] - listener.position[0],
        source[1] - listener.position[1],
        source[2] - listener.position[2],
    ];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len < 1e-6 {
        return 0.0;
    }
    let right = listener.right();
    let proj = (d[0] * right[0] + d[1] * right[1] + d[2] * right[2]) / len;
    proj.clamp(-1.0, 1.0)
}

/// Perfil de reverb de uma zona do mapa (enviado ao `ConvolverNode`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbProfile {
    /// Nome da zona (`"Default"`, `"Cathedral"`, `"Sewer"`...).
    pub name: &'static str,
    /// Quanto do sinal vai para o reverb (0..=1).
    pub wet: f32,
    /// Decaimento do impulso (segundos).
    pub decay_s: f32,
}

impl ReverbProfile {
    pub fn indoor() -> Self {
        Self {
            name: "Indoor",
            wet: 0.25,
            decay_s: 1.2,
        }
    }

    pub fn cathedral() -> Self {
        Self {
            name: "Cathedral",
            wet: 0.6,
            decay_s: 4.5,
        }
    }

    pub fn sewer() -> Self {
        Self {
            name: "Sewer",
            wet: 0.45,
            decay_s: 2.5,
        }
    }
}

/// Um som pedindo para tocar.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundRequest {
    /// Nome do asset (`"Weapons.Shotgun"`) ou do som sintetizado.
    pub name: String,
    pub category: AudioCategory,
    /// `Some(pos)` = 3D posicional; `None` = 2D (UI, HUD).
    pub position: Option<Vec3>,
    /// Volume do som (0..=1, antes do ganho da categoria).
    pub volume: f32,
    /// Pitch (1.0 = normal; 0.5 = uma oitava abaixo).
    pub pitch: f32,
    /// Loop (musica de fundo).
    pub loop_: bool,
    /// Envio extra de reverb (0..=1) alem do padrao da zona.
    pub reverb_send: f32,
}

impl SoundRequest {
    /// Som 2D de UI.
    pub fn ui(name: &str) -> Self {
        Self {
            name: name.to_string(),
            category: AudioCategory::Ui,
            position: None,
            volume: 1.0,
            pitch: 1.0,
            loop_: false,
            reverb_send: 0.0,
        }
    }

    /// Som 3D posicional na categoria SFX.
    pub fn sfx_3d(name: &str, position: Vec3) -> Self {
        Self {
            name: name.to_string(),
            category: AudioCategory::Sfx,
            position: Some(position),
            volume: 1.0,
            pitch: 1.0,
            loop_: false,
            reverb_send: 0.0,
        }
    }

    /// Musica com loop.
    pub fn music(name: &str) -> Self {
        Self {
            name: name.to_string(),
            category: AudioCategory::Music,
            position: None,
            volume: 1.0,
            pitch: 1.0,
            loop_: true,
            reverb_send: 0.15,
        }
    }

    /// Ganho final do som: volume * categoria * espacial (se 3D).
    ///
    /// Retorna `(ganho, pan)` — pan so faz sentido para fontes 3D.
    pub fn resolve(&self, mix: &AudioMix, listener: &Listener, spatial: &SpatialParams) -> (f32, f32) {
        let cat_gain = mix.gain(self.category);
        let vol = if self.volume.is_finite() {
            self.volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let Some(pos) = self.position else {
            return (vol * cat_gain, 0.0);
        };
        let d = crate::renderer::math::vec3_distance(listener.position, pos);
        let g = vol * cat_gain * spatial_gain(d, spatial);
        (g, stereo_pan(listener, pos))
    }

    /// Pitch Efetivo (clamprazoavel).
    pub fn effective_pitch(&self) -> f32 {
        if self.pitch.is_finite() && self.pitch > 0.0 {
            self.pitch.clamp(0.05, 4.0)
        } else {
            1.0
        }
    }

    /// Envio total de reverb (do som + zona, limitado a 1).
    pub fn total_reverb_send(&self, zone: &ReverbProfile) -> f32 {
        let base = zone.wet + self.reverb_send;
        if base.is_finite() {
            base.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_gain_edges() {
        let p = SpatialParams::default();
        assert_eq!(spatial_gain(0.0, &p), 1.0);
        assert_eq!(spatial_gain(100.0, &p), 1.0);
        assert_eq!(spatial_gain(4000.0, &p), 0.0);
        assert_eq!(spatial_gain(99999.0, &p), 0.0);
        let mid = spatial_gain(2050.0, &p); // meio do intervalo
        assert!((mid - 0.5).abs() < 1e-3, "mid={mid}");
        // Rolloff 2 => curva quadratica.
        let p2 = SpatialParams {
            rolloff: 2.0,
            ..p
        };
        let mid2 = spatial_gain(2050.0, &p2);
        assert!((mid2 - 0.25).abs() < 1e-3);
        // Distancia invalida -> som pleno (fonte no listener).
        assert_eq!(spatial_gain(f32::NAN, &p), 1.0);
    }

    #[test]
    fn stereo_pan_left_right_center() {
        let l = Listener::default(); // olhando para +X, direita = -Y (UE2)
        // Fonte a esquerda do olhar (Y positivo = esquerda no UE2).
        let left = stereo_pan(&l, [100.0, 500.0, 0.0]);
        assert!(left < -0.9, "left={left}");
        // Fonte a direita (Y negativo).
        let right = stereo_pan(&l, [100.0, -500.0, 0.0]);
        assert!(right > 0.9, "right={right}");
        // Fonte bem na frente -> centro.
        let front = stereo_pan(&l, [500.0, 0.0, 0.0]);
        assert!(front.abs() < 1e-6);
        // Fonte no proprio listener -> centro.
        assert_eq!(stereo_pan(&l, l.position), 0.0);
    }

    #[test]
    fn mix_mute_and_master() {
        let mut m = AudioMix::default();
        assert!((m.gain(AudioCategory::Sfx) - 0.9).abs() < 1e-6);
        m.set_volume(AudioCategory::Master, 0.5);
        assert!((m.gain(AudioCategory::Sfx) - 0.45).abs() < 1e-6);
        m.muted = true;
        assert_eq!(m.gain(AudioCategory::Sfx), 0.0);
        assert_eq!(m.gain(AudioCategory::Master), 0.0);
        m.muted = false;
        m.set_volume(AudioCategory::Music, 99.0);
        assert_eq!(m.gain(AudioCategory::Music), 0.5, "clamp no master 0.5");
    }

    #[test]
    fn sound_request_resolve_2d_and_3d() {
        let mix = AudioMix::default();
        let listener = Listener::default();
        let spatial = SpatialParams::default();
        // 2D: volume * categoria, pan 0.
        let ui = SoundRequest::ui("ui.click");
        let (g, pan) = ui.resolve(&mix, &listener, &spatial);
        assert!((g - 1.0).abs() < 1e-6);
        assert_eq!(pan, 0.0);
        // 3D longe: atenua.
        let far = SoundRequest::sfx_3d("gun", [4000.0, 0.0, 0.0]);
        let (g_far, _) = far.resolve(&mix, &listener, &spatial);
        assert_eq!(g_far, 0.0);
        // 3D perto: volume pleno * categoria SFX (0.9).
        let near = SoundRequest::sfx_3d("gun", [50.0, 0.0, 0.0]);
        let (g_near, _) = near.resolve(&mix, &listener, &spatial);
        assert!((g_near - 0.9).abs() < 1e-6);
        // Volume do som escala.
        let mut quiet = SoundRequest::sfx_3d("gun", [50.0, 0.0, 0.0]);
        quiet.volume = 0.5;
        let (g_q, _) = quiet.resolve(&mix, &listener, &spatial);
        assert!((g_q - 0.45).abs() < 1e-6);
    }

    #[test]
    fn music_request_loops_on_music_category() {
        let m = SoundRequest::music("music.ambience");
        assert!(m.loop_);
        assert_eq!(m.category, AudioCategory::Music);
        assert!(m.position.is_none());
    }

    #[test]
    fn reverb_send_combines_zone_and_request() {
        let zone = ReverbProfile::cathedral();
        let req = SoundRequest::sfx_3d("gun", [0.0, 0.0, 0.0]);
        let send = req.total_reverb_send(&zone);
        assert!((send - 0.6).abs() < 1e-6);
        let mut loud = req.clone();
        loud.reverb_send = 0.8;
        assert_eq!(loud.total_reverb_send(&zone), 1.0, "clamp em 1");
    }

    #[test]
    fn pitch_is_clamped() {
        let mut r = SoundRequest::ui("x");
        r.pitch = 100.0;
        assert_eq!(r.effective_pitch(), 4.0);
        r.pitch = 0.0;
        assert_eq!(r.effective_pitch(), 1.0);
        r.pitch = 0.5;
        assert_eq!(r.effective_pitch(), 0.5);
    }
}
