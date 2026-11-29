//! Opcoes de renderizacao (Fase 06) — logica pura.
//!
//! Resolucao interna, FOV, VSync e qualidade (a persistencia em
//! `Postal2.ini`/`User.ini` e consumida na Phase 09; aqui ficam o modelo,
//! a validacao e a serializacao INI).
//!
//! O formato INI e a secao `[Renderer]` do `Postal2.ini`:
//!
//! ```ini
//! [Renderer]
//! InternalResolutionScale=1.0
//! FOV=90
//! VSync=True
//! Quality=High
//! MSAA=4
//! Bloom=True
//! ```

/// Qualidade grafica (presets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Low,
    Medium,
    High,
    Ultra,
}

impl Quality {
    pub fn from_ue_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "ultra" => Some(Self::Ultra),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Ultra => "Ultra",
        }
    }
}

/// Opcoes de renderizacao.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    /// Escala da resolucao interna (0.5 .. 2.0; 1.0 = nativa).
    pub internal_resolution_scale: f32,
    /// Campo de visao vertical em graus (60 .. 120).
    pub fov_deg: f32,
    /// VSync (present mode do WebGPU).
    pub vsync: bool,
    pub quality: Quality,
    /// Amostras MSAA. O WebGPU garante apenas 1 e 4 amostras, entao outros
    /// valores sao normalizados por [`RenderOptions::clamped`].
    pub msaa_samples: u32,
    pub bloom_enabled: bool,
    /// Luzes dinamicas maximas por frame (0 .. 8).
    pub max_dynamic_lights: usize,
    /// Densidade de particulas (0.25 .. 2.0).
    pub particle_density: f32,
    /// Renderiza sem swapchain (`?offscreen=1`): a composicao vai para uma
    /// textura propria, lida de volta para a CPU. Serve para testes de fumaca
    /// e capturas em navegadores headless (onde apresentar no canvas pode
    /// derrubar o device). Implica `capture_frame`.
    pub offscreen: bool,
    /// Le o frame composto de volta para a CPU (`?capture=1`) e publica o
    /// resumo em `globalThis.__POSTAL2_CAPTURE__`. Fica desligado por padrao
    /// (custa uma copia GPU->CPU por frame); usado pelos testes de fumaca.
    pub capture_frame: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self::default_game()
    }
}

impl RenderOptions {
    /// Opcoes padrao do jogo: 1080p nativo, FOV 90, VSync, High, MSAA 4x.
    pub fn default_game() -> Self {
        Self {
            internal_resolution_scale: 1.0,
            fov_deg: 90.0,
            vsync: true,
            quality: Quality::High,
            msaa_samples: 4,
            bloom_enabled: true,
            max_dynamic_lights: 8,
            particle_density: 1.0,
            offscreen: false,
            capture_frame: false,
        }
    }

    /// Aplica o preset de qualidade (MSAA/bloom/resolucao).
    pub fn apply_quality(&mut self) {
        match self.quality {
            Quality::Low => {
                self.msaa_samples = 1;
                self.bloom_enabled = false;
                self.internal_resolution_scale = 0.75;
                self.max_dynamic_lights = 2;
            }
            Quality::Medium => {
                self.msaa_samples = 1;
                self.bloom_enabled = true;
                self.internal_resolution_scale = 1.0;
                self.max_dynamic_lights = 4;
            }
            Quality::High => {
                self.msaa_samples = 4;
                self.bloom_enabled = true;
                self.internal_resolution_scale = 1.0;
                self.max_dynamic_lights = 8;
            }
            Quality::Ultra => {
                self.msaa_samples = 4;
                self.bloom_enabled = true;
                self.internal_resolution_scale = 1.25;
                self.max_dynamic_lights = 8;
            }
        }
    }

    /// Versao validada (valores fora do intervalo sao limitados).
    pub fn clamped(&self) -> Self {
        let mut out = self.clone();
        out.internal_resolution_scale = out
            .internal_resolution_scale
            .clamp(0.5, 2.0);
        out.fov_deg = out.fov_deg.clamp(60.0, 120.0);
        // O WebGPU garante apenas 1 e 4 amostras (2/8 podem nao existir).
        out.msaa_samples = if out.msaa_samples >= 4 { 4 } else { 1 };
        out.max_dynamic_lights = out.max_dynamic_lights.min(8);
        out.particle_density = out.particle_density.clamp(0.25, 2.0);
        out
    }

    /// Tamanho interno (pixels de dispositivo) para a tela dada.
    pub fn internal_size(&self, screen_w: u32, screen_h: u32) -> (u32, u32) {
        let scale = self.clamped().internal_resolution_scale;
        let w = ((screen_w as f32 * scale).round() as u32).max(1);
        let h = ((screen_h as f32 * scale).round() as u32).max(1);
        (w, h)
    }

    /// Le as opcoes de uma query string de URL (`?quality=low&fov=100`).
    ///
    /// Chaves aceitas (case-insensitive): `res`/`internal_resolution_scale`,
    /// `fov`, `vsync`, `quality`, `msaa`, `bloom`, `lights`, `particles`,
    /// `capture` e `offscreen`.
    /// Chaves desconhecidas sao ignoradas; o resultado sai validado por
    /// [`RenderOptions::clamped`].
    pub fn from_query(query: &str) -> Self {
        let mut out = Self::default_game();
        let mut quality_set = false;
        for pair in query.trim_start_matches('?').split('&') {
            let pair = pair.trim();
            if pair.is_empty() {
                continue;
            }
            let (raw_key, raw_value) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            // Remove percent-encoding trivial (`%20` etc.) dos valores.
            let key = percent_decode(raw_key).to_ascii_lowercase();
            let value = percent_decode(raw_value);
            match key.as_str() {
                "res" | "internal_resolution_scale" | "resolution" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.internal_resolution_scale = v;
                    }
                }
                "fov" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.fov_deg = v;
                    }
                }
                "vsync" => out.vsync = parse_bool(&value),
                "quality" | "preset" => {
                    if let Some(q) = Quality::from_ue_name(&value) {
                        out.quality = q;
                        quality_set = true;
                    }
                }
                "msaa" | "antialias" => {
                    if let Ok(v) = value.parse::<u32>() {
                        out.msaa_samples = v;
                    }
                }
                "bloom" => out.bloom_enabled = parse_bool(&value),
                "lights" | "max_dynamic_lights" => {
                    if let Ok(v) = value.parse::<usize>() {
                        out.max_dynamic_lights = v;
                    }
                }
                "particles" | "particle_density" => {
                    if let Ok(v) = value.parse::<f32>() {
                        out.particle_density = v;
                    }
                }
                "offscreen" | "headless" => {
                    out.offscreen = value.is_empty() || parse_bool(&value);
                }
                "capture" | "capture_frame" | "screenshot" => {
                    // Chave sem valor (`?capture`) liga a captura.
                    out.capture_frame = value.is_empty() || parse_bool(&value);
                }
                _ => {}
            }
        }
        if quality_set {
            // Preset aplica primeiro; as chaves explicitas acima vencem.
            let mut preset = out.clone();
            preset.apply_quality();
            if !query_mentions(query, &["msaa", "antialias", "bloom", "res", "internal_resolution_scale", "resolution", "lights"]) {
                out = preset;
            }
        }
        if out.offscreen {
            // Offscreen so serve para ler pixels: implica captura.
            out.capture_frame = true;
        }
        out.clamped()
    }

    /// Serializa para a secao `[Renderer]` do INI.
    pub fn to_ini(&self) -> String {
        let o = self.clamped();
        format!(
            "[Renderer]\nInternalResolutionScale={}\nFOV={}\nVSync={}\nQuality={}\nMSAA={}\nBloom={}\nMaxDynamicLights={}\nParticleDensity={}\n",
            format_ue_float(o.internal_resolution_scale),
            format_ue_float(o.fov_deg),
            if o.vsync { "True" } else { "False" },
            o.quality.name(),
            o.msaa_samples,
            if o.bloom_enabled { "True" } else { "False" },
            o.max_dynamic_lights,
            format_ue_float(o.particle_density),
        )
    }

    /// Le da secao `[Renderer]` de um texto INI (valores invalidos caem
    /// para o padrao).
    pub fn from_ini(text: &str) -> Self {
        let mut out = Self::default_game();
        let mut in_section = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_section = line.eq_ignore_ascii_case("[Renderer]");
                continue;
            }
            if !in_section {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if key.eq_ignore_ascii_case("InternalResolutionScale") {
                if let Ok(v) = value.parse::<f32>() {
                    out.internal_resolution_scale = v;
                }
            } else if key.eq_ignore_ascii_case("FOV") {
                if let Ok(v) = value.parse::<f32>() {
                    out.fov_deg = v;
                }
            } else if key.eq_ignore_ascii_case("VSync") {
                out.vsync = parse_bool(value);
            } else if key.eq_ignore_ascii_case("Quality") {
                if let Some(q) = Quality::from_ue_name(value) {
                    out.quality = q;
                }
            } else if key.eq_ignore_ascii_case("MSAA") {
                if let Ok(v) = value.parse::<u32>() {
                    out.msaa_samples = v;
                }
            } else if key.eq_ignore_ascii_case("Bloom") {
                out.bloom_enabled = parse_bool(value);
            } else if key.eq_ignore_ascii_case("MaxDynamicLights") {
                if let Ok(v) = value.parse::<usize>() {
                    out.max_dynamic_lights = v;
                }
            } else if key.eq_ignore_ascii_case("ParticleDensity") {
                if let Ok(v) = value.parse::<f32>() {
                    out.particle_density = v;
                }
            }
        }
        out.clamped()
    }
}

/// Decodifica `%XX` (suficiente para query strings de opcoes).
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte as char);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(' ');
        } else {
            out.push(bytes[i] as char);
        }
        i += 1;
    }
    out
}

/// `true` quando a query menciona alguma das chaves dadas.
fn query_mentions(query: &str, keys: &[&str]) -> bool {
    query
        .trim_start_matches('?')
        .split('&')
        .filter_map(|pair| pair.split_once('=').map(|(k, _)| k).or(Some(pair)))
        .any(|k| {
            let k = percent_decode(k).to_ascii_lowercase();
            keys.iter().any(|key| *key == k)
        })
}

fn parse_bool(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "true" | "1" | "yes")
}

/// Formata float no estilo UE (sem notacao cientifica desnecessaria).
fn format_ue_float(v: f32) -> String {
    if v.fract() == 0.0 && v.abs() < 1e7 {
        format!("{}", v as i32)
    } else {
        format!("{v}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_game_is_1080p_ready() {
        let opts = RenderOptions::default_game();
        assert_eq!(opts.internal_resolution_scale, 1.0);
        assert_eq!(opts.fov_deg, 90.0);
        assert!(opts.vsync);
        assert_eq!(opts.msaa_samples, 4);
        assert!(opts.bloom_enabled);
        assert_eq!(opts.internal_size(1920, 1080), (1920, 1080));
    }

    #[test]
    fn query_string_overrides_options() {
        let o = RenderOptions::from_query("?quality=low&fov=100&msaa=4&bloom=0&res=0.75");
        assert_eq!(o.quality, Quality::Low);
        assert!((o.fov_deg - 100.0).abs() < 1e-6);
        assert_eq!(o.msaa_samples, 4);
        assert!(!o.bloom_enabled);
        assert!((o.internal_resolution_scale - 0.75).abs() < 1e-6);
    }

    #[test]
    fn query_string_is_validated() {
        // Valores fora do intervalo sao limitados.
        let o = RenderOptions::from_query("fov=400&res=9&particles=9");
        assert!((o.fov_deg - 120.0).abs() < 1e-6);
        assert!((o.internal_resolution_scale - 2.0).abs() < 1e-6);
        assert!((o.particle_density - 2.0).abs() < 1e-6);
        assert_eq!(o.max_dynamic_lights, 8);
    }

    #[test]
    fn query_string_preset_only_aplica_sem_chaves_explicitas() {
        let o = RenderOptions::from_query("?quality=low");
        assert_eq!(o.quality, Quality::Low);
        assert_eq!(o.msaa_samples, 1);
        assert!(!o.bloom_enabled);
        assert!((o.internal_resolution_scale - 0.75).abs() < 1e-6);
        // Chave explicita vence o preset.
        let o2 = RenderOptions::from_query("?quality=low&msaa=4&bloom=1");
        assert_eq!(o2.msaa_samples, 4);
        assert!(o2.bloom_enabled);
    }

    #[test]
    fn offscreen_implies_capture() {
        let o = RenderOptions::from_query("?offscreen=1");
        assert!(o.offscreen);
        assert!(o.capture_frame, "offscreen precisa ler os pixels");
        assert!(!RenderOptions::from_query("").offscreen);
        assert!(!RenderOptions::from_query("?offscreen=0").offscreen);
        let o2 = RenderOptions::from_query("?headless");
        assert!(o2.offscreen && o2.capture_frame);
    }

    #[test]
    fn capture_flag_is_opt_in() {
        assert!(!RenderOptions::from_query("").capture_frame);
        assert!(!RenderOptions::default_game().capture_frame);
        assert!(RenderOptions::from_query("?capture=1").capture_frame);
        assert!(RenderOptions::from_query("?debug&capture").capture_frame);
        assert!(!RenderOptions::from_query("?capture=0").capture_frame);
        // Nao entra no INI: e instrumentacao, nao preferencia do jogador.
        assert!(!RenderOptions::from_query("?capture=1").to_ini().contains("apture"));
    }

    #[test]
    fn empty_query_keeps_defaults() {
        assert_eq!(RenderOptions::from_query(""), RenderOptions::default_game());
        assert_eq!(RenderOptions::from_query("?"), RenderOptions::default_game());
        assert_eq!(
            RenderOptions::from_query("?foo=bar"),
            RenderOptions::default_game()
        );
    }

    #[test]
    fn msaa_only_allows_the_guaranteed_counts() {
        // WebGPU garante 1 e 4 amostras; 2, 8 e 0 sao normalizados.
        for (input, expected) in [(2u32, 1u32), (8, 4), (0, 1), (3, 1), (4, 4), (1, 1)] {
            let o = RenderOptions {
                msaa_samples: input,
                ..RenderOptions::default_game()
            }
            .clamped();
            assert_eq!(o.msaa_samples, expected, "msaa {input}");
        }
        // Presets usam apenas 1 ou 4.
        for quality in [Quality::Low, Quality::Medium, Quality::High, Quality::Ultra] {
            let mut o = RenderOptions::default_game();
            o.quality = quality;
            o.apply_quality();
            assert!(matches!(o.msaa_samples, 1 | 4), "{quality:?}");
        }
    }

    #[test]
    fn quality_presets_apply() {
        let mut opts = RenderOptions::default_game();
        opts.quality = Quality::Low;
        opts.apply_quality();
        assert_eq!(opts.msaa_samples, 1);
        assert!(!opts.bloom_enabled);
        assert!((opts.internal_resolution_scale - 0.75).abs() < 1e-6);
        opts.quality = Quality::Ultra;
        opts.apply_quality();
        // 4 e o maximo garantido pelo WebGPU.
        assert_eq!(opts.msaa_samples, 4);
        assert!((opts.internal_resolution_scale - 1.25).abs() < 1e-6);
    }

    #[test]
    fn clamped_limits_values() {
        let opts = RenderOptions {
            internal_resolution_scale: 10.0,
            fov_deg: 200.0,
            msaa_samples: 3,
            max_dynamic_lights: 99,
            particle_density: 0.0,
            ..RenderOptions::default_game()
        };
        let c = opts.clamped();
        assert_eq!(c.internal_resolution_scale, 2.0);
        assert_eq!(c.fov_deg, 120.0);
        // 3 amostras nao existem no WebGPU: cai para 1.
        assert_eq!(c.msaa_samples, 1);
        assert_eq!(c.max_dynamic_lights, 8);
        assert_eq!(c.particle_density, 0.25);
    }

    #[test]
    fn internal_size_scales() {
        let opts = RenderOptions {
            internal_resolution_scale: 0.5,
            ..RenderOptions::default_game()
        };
        assert_eq!(opts.internal_size(1920, 1080), (960, 540));
        assert_eq!(opts.internal_size(1, 1), (1, 1));
    }

    #[test]
    fn ini_roundtrip() {
        let opts = RenderOptions {
            internal_resolution_scale: 1.5,
            fov_deg: 100.0,
            vsync: false,
            quality: Quality::Medium,
            msaa_samples: 2,
            bloom_enabled: false,
            max_dynamic_lights: 4,
            particle_density: 0.5,
            offscreen: false,
            capture_frame: false,
        };
        let text = opts.to_ini();
        assert!(text.starts_with("[Renderer]"));
        let back = RenderOptions::from_ini(&text);
        assert_eq!(back, opts.clamped());
    }

    #[test]
    fn from_ini_ignores_other_sections_and_bad_values() {
        let text = "[Other]\nFOV=10\n[Renderer]\nFOV=notanumber\nMSAA=4\nVSync=yes\n";
        let opts = RenderOptions::from_ini(text);
        // FOV invalido mantem o padrao (90); MSAA/VSync aplicados.
        assert_eq!(opts.fov_deg, 90.0);
        assert_eq!(opts.msaa_samples, 4);
        assert!(opts.vsync);
    }

    #[test]
    fn quality_names() {
        assert_eq!(Quality::from_ue_name("high"), Some(Quality::High));
        assert_eq!(Quality::from_ue_name("ULTRA"), Some(Quality::Ultra));
        assert_eq!(Quality::from_ue_name("nope"), None);
        assert_eq!(Quality::Ultra.name(), "Ultra");
    }
}
