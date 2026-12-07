//! Opcoes de lancamento da Phase 07 (loop, input e audio) — logica pura.
//!
//! Vem da query string (`?tick=30&sens=64&inverty=1&mute=1&nosound=1`),
//! espelhando o padrao de `renderer::options::RenderOptions`. A persistencia
//! em `User.ini`/`Postal2.ini` no OPFS fica para a Phase 09.

use crate::audio::AudioCategory;
use crate::gameloop::TickConfig;

/// Opcoes de lancamento (loop + input + audio).
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchOptions {
    /// Tick da simulacao (Hz).
    pub tick_hz: f32,
    /// Sensibilidade do mouse em URU por pixel.
    pub mouse_sensitivity: f32,
    /// Inverte o eixo Y do mouse.
    pub invert_y: bool,
    /// Desliga todo o audio (`?nosound=1`).
    pub no_sound: bool,
    /// Mudo geral (`?mute=1`).
    pub mute: bool,
    /// Volume por categoria (0..=1): Master, Sfx, Voice, Music, Ui.
    pub volumes: [f32; 5],
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            tick_hz: 60.0,
            mouse_sensitivity: 32.0,
            invert_y: false,
            no_sound: false,
            mute: false,
            volumes: [1.0, 0.9, 1.0, 0.7, 1.0],
        }
    }
}

impl LaunchOptions {
    pub fn tick_config(&self) -> TickConfig {
        TickConfig { hz: self.tick_hz }
    }

    /// Volume efetivo de uma categoria (mute geral zera tudo).
    pub fn category_volume(&self, cat: AudioCategory) -> f32 {
        if self.mute || self.no_sound {
            return 0.0;
        }
        let idx = cat as usize;
        let master = self.volumes[AudioCategory::Master as usize];
        (self.volumes[idx] * master).clamp(0.0, 1.0)
    }

    /// Le as opcoes da query string (`?tick=30&sens=64&inverty=1`).
    ///
    /// Chaves: `tick`, `sens`/`mouse_sensitivity`, `inverty`/`invert_y`,
    /// `nosound`/`no_sound`, `mute`, `volume`, `sfx`, `voice`, `music`, `ui`.
    pub fn from_query(query: &str) -> Self {
        let mut out = Self::default();
        for pair in query.trim_start_matches('?').split('&') {
            let pair = pair.trim();
            if pair.is_empty() {
                continue;
            }
            let (raw_key, raw_value) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            let key = raw_key.to_ascii_lowercase();
            let value = raw_value;
            match key.as_str() {
                "tick" | "tickhz" | "tick_hz" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.tick_hz = v;
                    }
                }
                "sens" | "mouse_sensitivity" | "sensitivity" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.mouse_sensitivity = v;
                    }
                }
                "inverty" | "invert_y" | "invert" => {
                    out.invert_y = value.is_empty() || parse_bool(value);
                }
                "nosound" | "no_sound" | "muteall" => {
                    out.no_sound = value.is_empty() || parse_bool(value);
                }
                "mute" | "muted" => {
                    out.mute = value.is_empty() || parse_bool(value);
                }
                "volume" | "master" | "mastervolume" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.volumes[AudioCategory::Master as usize] = v.clamp(0.0, 1.0);
                    }
                }
                "sfx" | "sfxvolume" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.volumes[AudioCategory::Sfx as usize] = v.clamp(0.0, 1.0);
                    }
                }
                "voice" | "voicevolume" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.volumes[AudioCategory::Voice as usize] = v.clamp(0.0, 1.0);
                    }
                }
                "music" | "musicvolume" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.volumes[AudioCategory::Music as usize] = v.clamp(0.0, 1.0);
                    }
                }
                "ui" | "uivolume" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.volumes[AudioCategory::Ui as usize] = v.clamp(0.0, 1.0);
                    }
                }
                _ => {}
            }
        }
        // Normaliza.
        if !out.tick_hz.is_finite() || out.tick_hz < 10.0 {
            out.tick_hz = 60.0;
        }
        out.tick_hz = out.tick_hz.min(240.0);
        if !out.mouse_sensitivity.is_finite() || out.mouse_sensitivity <= 0.0 {
            out.mouse_sensitivity = 32.0;
        }
        out
    }
}

fn parse_bool(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_60hz_wasd_sound_on() {
        let o = LaunchOptions::default();
        assert_eq!(o.tick_hz, 60.0);
        assert!((o.mouse_sensitivity - 32.0).abs() < 1e-6);
        assert!(!o.invert_y);
        assert!(!o.no_sound && !o.mute);
        assert_eq!(o.tick_config().hz, 60.0);
    }

    #[test]
    fn query_overrides() {
        let o = LaunchOptions::from_query("?tick=30&sens=64&inverty&music=0.4&mute=0");
        assert_eq!(o.tick_hz, 30.0);
        assert!((o.mouse_sensitivity - 64.0).abs() < 1e-6);
        assert!(o.invert_y);
        assert!((o.volumes[AudioCategory::Music as usize] - 0.4).abs() < 1e-6);
        assert!(!o.mute);
    }

    #[test]
    fn invalid_values_fall_back() {
        let o = LaunchOptions::from_query("?tick=abc&sens=-5&tick=99999");
        // tick=abc ignorado; tick=99999 -> clamp 240; sens invalido -> padrao.
        assert_eq!(o.tick_hz, 240.0);
        assert!((o.mouse_sensitivity - 32.0).abs() < 1e-6);
        let o2 = LaunchOptions::from_query("?tick=0");
        assert_eq!(o2.tick_hz, 60.0);
    }

    #[test]
    fn mute_and_nosound_zero_everything() {
        let o = LaunchOptions::from_query("?mute=1");
        for cat in [
            AudioCategory::Master,
            AudioCategory::Sfx,
            AudioCategory::Voice,
            AudioCategory::Music,
            AudioCategory::Ui,
        ] {
            assert_eq!(o.category_volume(cat), 0.0);
        }
        let o2 = LaunchOptions::from_query("?nosound");
        assert_eq!(o2.category_volume(AudioCategory::Sfx), 0.0);
        // Sem mute, volume da categoria vem da tabela (Sfx padrao 0.9 * master 1.0).
        let o3 = LaunchOptions::default();
        assert!((o3.category_volume(AudioCategory::Sfx) - 0.9).abs() < 1e-6);
        assert!((o3.category_volume(AudioCategory::Music) - 0.7).abs() < 1e-6);
    }

    #[test]
    fn empty_query_keeps_defaults() {
        assert_eq!(LaunchOptions::from_query(""), LaunchOptions::default());
        assert_eq!(LaunchOptions::from_query("?foo=bar"), LaunchOptions::default());
    }
}
