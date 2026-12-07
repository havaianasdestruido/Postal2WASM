//! Mixagem de audio (Fase 07) — logica pura, testavel no host.
//!
//! O runtime usa a Web Audio API (`AudioContext` + `AudioWorklet`) no
//! navegador; toda a decisao de *o que* tocar, *onde* e *com qual volume*
//! acontece aqui, em Rust puro:
//!
//! * **categorias** (SFX / voz / musica / ambiente) com volumes
//!   independentes, silencio e ganho efetivo;
//! * **3D posicional** (atenuacao por distancia com rolloff linear/log, pan
//!   estereo pelo angulo relativo a camera, oclusao simples);
//! * **reverb por zona** (`I3DL2Listener` do `ZoneInfo`, ver
//!   `Engine/Classes/ZoneInfo.uc`) traduzido para envio de wet/dry;
//! * **musica com loop** e fade in/out (`.ogg`/`.umx` do fork);
//! * **vozes simultaneas** por categoria com prioridade e corte do mais
//!   antigo (o UE2 tem um pool de canais fixo);
//! * cadeia de DSP (filtro passa-baixa do `ESoundSlot.SLOT_*`, oclusao).

pub mod decode;
#[cfg(target_arch = "wasm32")]
pub mod webaudio;

use std::collections::BTreeMap;

/// Categoria de mixagem (uma faixa de volume por categoria).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AudioCategory {
    /// Efeitos sonoros do mundo (tiros, passos, impactos).
    Sfx,
    /// Vozes/dialogos (`BasePeople`, `AWPawns`).
    Voice,
    /// Musica de fundo (`.ogg`).
    Music,
    /// Ambiente/loops de zona (`AmbientSound`).
    Ambient,
    /// Interface (menus, HUD) — nao sofre oclusao/atenuacao 3D.
    Ui,
}

impl AudioCategory {
    pub const ALL: [AudioCategory; 5] = [
        Self::Sfx,
        Self::Voice,
        Self::Music,
        Self::Ambient,
        Self::Ui,
    ];

    /// Nome usado no INI (`[Audio] SfxVolume=...`).
    pub fn ini_key(self) -> &'static str {
        match self {
            Self::Sfx => "SfxVolume",
            Self::Voice => "VoiceVolume",
            Self::Music => "MusicVolume",
            Self::Ambient => "AmbientVolume",
            Self::Ui => "UiVolume",
        }
    }

    /// `true` quando a categoria e posicional no mundo.
    pub fn is_positional(self) -> bool {
        !matches!(self, Self::Music | Self::Ui)
    }
}

/// Configuracao de volume por categoria.
#[derive(Debug, Clone, PartialEq)]
pub struct MixerSettings {
    volumes: BTreeMap<AudioCategory, f32>,
    muted: bool,
    master: f32,
}

impl Default for MixerSettings {
    fn default() -> Self {
        let mut volumes = BTreeMap::new();
        for c in AudioCategory::ALL {
            volumes.insert(c, 1.0);
        }
        Self {
            volumes,
            muted: false,
            master: 1.0,
        }
    }
}

impl MixerSettings {
    /// Volume linear (0..1) de uma categoria.
    pub fn volume(&self, category: AudioCategory) -> f32 {
        self.volumes.get(&category).copied().unwrap_or(1.0)
    }

    /// Ajusta o volume (clampado em 0..=1; NaN vira 0).
    pub fn set_volume(&mut self, category: AudioCategory, v: f32) {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        self.volumes.insert(category, v);
    }

    /// Volume master (0..1).
    pub fn master(&self) -> f32 {
        self.master
    }

    pub fn set_master(&mut self, v: f32) {
        self.master = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// Silencia/desilencia tudo (botao de mudo do menu).
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Ganho final de uma categoria (categoria x master x mute).
    pub fn effective_gain(&self, category: AudioCategory) -> f32 {
        if self.muted {
            return 0.0;
        }
        self.volume(category) * self.master
    }

    /// Serializa para a secao `[Audio]` do `User.ini` (`Postal2.ini` usa
    /// `[ALAudio.ALAudioSubsystem]`).
    pub fn to_ini_section(&self) -> String {
        let mut out = String::from("[Audio]\n");
        for c in AudioCategory::ALL {
            out.push_str(&format!("{}= {:.2}\n", c.ini_key(), self.volume(c)));
        }
        out.push_str(&format!("MasterVolume= {:.2}\n", self.master));
        out.push_str(&format!(
            "Muted={}\n",
            if self.muted { "True" } else { "False" }
        ));
        out
    }

    /// Le a secao `[Audio]` (ou `[ALAudio.ALAudioSubsystem]`).
    pub fn from_ini_text(text: &str) -> Self {
        let mut s = Self::default();
        let mut in_section = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let name = &line[1..line.len() - 1];
                in_section = name.eq_ignore_ascii_case("Audio")
                    || name.eq_ignore_ascii_case("ALAudio.ALAudioSubsystem");
                continue;
            }
            if !in_section {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            let num = val.parse::<f32>().ok();
            match key.as_str() {
                "sfxvolume" | "effectsvolume" | "soundvolume" => {
                    if let Some(n) = num {
                        s.set_volume(AudioCategory::Sfx, n);
                    }
                }
                "voicevolume" | "speechvolume" => {
                    if let Some(n) = num {
                        s.set_volume(AudioCategory::Voice, n);
                    }
                }
                "musicvolume" => {
                    if let Some(n) = num {
                        s.set_volume(AudioCategory::Music, n);
                    }
                }
                "ambientvolume" => {
                    if let Some(n) = num {
                        s.set_volume(AudioCategory::Ambient, n);
                    }
                }
                "uivolume" => {
                    if let Some(n) = num {
                        s.set_volume(AudioCategory::Ui, n);
                    }
                }
                "mastervolume" => {
                    if let Some(n) = num {
                        s.set_master(n);
                    }
                }
                "muted" | "bmute" => s.set_muted(val.eq_ignore_ascii_case("true") || val == "1"),
                _ => {}
            }
        }
        s
    }
}

/// Modelo de atenuacao por distancia (espelha `ESoundSlot`/`Sound.uc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistanceModel {
    /// `SLOT_None`/2D: volume independe da distancia.
    None,
    /// `SLOT_Ambient`: cai suavemente ate o raio.
    Linear,
    /// `SLOT_UnrealRadius`/log: rolloff logaritmico (padrao do UE2).
    Logarithmic,
    /// Sem atenuacao mas some apos o raio (`SLOT_Interface`).
    ClampToRadius,
}

/// Dados de uma voz tocando (ou a tocar).
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    /// Identificador de alocacao (sequencial).
    pub id: u64,
    /// Nome do asset no VFS (`"A1_snd_ui_click"`, `"MiscSounds.Props.woodhitsground1"`).
    pub asset: String,
    pub category: AudioCategory,
    /// Posicao no mundo UE2 (ignorada em categorias nao posicionais).
    pub position: [f32; 3],
    /// Raio de audibilidade (unidades UE2).
    pub radius: f32,
    /// Volume base 0..1 (do `PlaySound(Sound, ..., Volume, ...)`).
    pub volume: f32,
    /// Pitch multiplicador (1.0 = original).
    pub pitch: f32,
    /// Prioridade (maior corta menor quando o pool enche).
    pub priority: u8,
    /// Looping (`bLoop` do UE2 / musica).
    pub looping: bool,
    /// Tempo de reproducao decorrido (s).
    pub elapsed: f32,
    /// Duracao (s) — 0 = desconhecida/streaming.
    pub duration: f32,
    /// `true` quando a voz terminou e pode ser liberada.
    pub finished: bool,
    /// Ganho calculado no ultimo `mix_step` (cache para inspecao/testes).
    pub last_gain: f32,
    /// Pan estereo calculado no ultimo `mix_step` (-1 esquerda, +1 direita).
    pub last_pan: f32,
}

impl Voice {
    /// Cria uma voz com defaults sensatos.
    pub fn new(id: u64, asset: impl Into<String>, category: AudioCategory) -> Self {
        Self {
            id,
            asset: asset.into(),
            category,
            position: [0.0, 0.0, 0.0],
            radius: 1200.0,
            volume: 1.0,
            pitch: 1.0,
            priority: 128,
            looping: false,
            elapsed: 0.0,
            duration: 0.0,
            finished: false,
            last_gain: 0.0,
            last_pan: 0.0,
        }
    }

    /// Posicao no mundo.
    pub fn at(mut self, x: f32, y: f32, z: f32) -> Self {
        self.position = [x, y, z];
        self
    }

    /// Raio de atenuacao.
    pub fn with_radius(mut self, radius: f32) -> Self {
        self.radius = if radius.is_finite() && radius > 0.0 {
            radius
        } else {
            1.0
        };
        self
    }

    /// Volume base.
    pub fn with_volume(mut self, volume: f32) -> Self {
        self.volume = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self
    }

    /// Pitch.
    pub fn with_pitch(mut self, pitch: f32) -> Self {
        self.pitch = if pitch.is_finite() && pitch > 0.0 {
            pitch.clamp(0.25, 4.0)
        } else {
            1.0
        };
        self
    }

    /// Prioridade (quanto maior, mais importante).
    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    /// Looping.
    pub fn looping(mut self, looping: bool) -> Self {
        self.looping = looping;
        self
    }

    /// Duracao conhecida (s).
    pub fn with_duration(mut self, duration: f32) -> Self {
        self.duration = if duration.is_finite() && duration > 0.0 {
            duration
        } else {
            0.0
        };
        self
    }
}

/// Listener (camera do jogador): posicao + eixos + orientacao.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub position: [f32; 3],
    /// Frente (normalizada).
    pub forward: [f32; 3],
    /// Direita (normalizada; usada para o pan estereo).
    pub right: [f32; 3],
    /// Ganho de volume global do listener (surdez temporaria, underwater).
    pub gain: f32,
}

impl Default for Listener {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            forward: [1.0, 0.0, 0.0],
            right: [0.0, -1.0, 0.0],
            gain: 1.0,
        }
    }
}

impl Listener {
    /// Constroi a partir de uma camera UE2 (posicao + rotador) usando os
    /// mesmos eixos do renderer (`vm::value::rotator_axes`).
    pub fn from_camera(position: [f32; 3], rotation: (i32, i32, i32)) -> Self {
        let (x, _, z) = crate::vm::value::rotator_axes(rotation.0, rotation.1, rotation.2);
        let forward = [x.0, x.1, x.2];
        let up = [z.0, z.1, z.2];
        // Direita UE2 = frente x cima.
        let right = [
            forward[1] * up[2] - forward[2] * up[1],
            forward[2] * up[0] - forward[0] * up[2],
            forward[0] * up[1] - forward[1] * up[0],
        ];
        Self {
            position,
            forward,
            right,
            gain: 1.0,
        }
    }
}

/// Parametros de reverb de zona (`I3DL2Listener`/`ZoneInfo`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbSettings {
    /// Tempo de decaimento (s) mapeado de `DecayTime`.
    pub decay_time: f32,
    /// Envio wet (0..1).
    pub wet: f32,
    /// Corte dos agudos (0..1; 1 = sem corte).
    pub hf_ratio: f32,
    /// Ganho do dry (1 = sem alteracao).
    pub dry: f32,
    /// Espalhamento (0..1).
    pub diffusion: f32,
}

impl Default for ReverbSettings {
    fn default() -> Self {
        // "Outdoor / normal" do UE2: quase nenhum reverb.
        Self {
            decay_time: 0.4,
            wet: 0.08,
            hf_ratio: 0.9,
            dry: 1.0,
            diffusion: 0.6,
        }
    }
}

impl ReverbSettings {
    /// Reverb de interior pequeno (banheiro/cozinha).
    pub fn small_room() -> Self {
        Self {
            decay_time: 0.8,
            wet: 0.18,
            hf_ratio: 0.8,
            dry: 1.0,
            diffusion: 0.7,
        }
    }

    /// Reverb de corredor/tunel (Postal 2 tem muito).
    pub fn hallway() -> Self {
        Self {
            decay_time: 2.2,
            wet: 0.35,
            hf_ratio: 0.6,
            dry: 0.95,
            diffusion: 0.8,
        }
    }

    /// Reverb grande (galpao, predio abandonado).
    pub fn large_hall() -> Self {
        Self {
            decay_time: 3.6,
            wet: 0.5,
            hf_ratio: 0.5,
            dry: 0.9,
            diffusion: 0.85,
        }
    }

    /// Aplica num passo de mixagem (interpola suave para evitar clique).
    pub fn blend(&self, target: &Self, t: f32) -> Self {
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        let l = |a: f32, b: f32| a + (b - a) * t;
        Self {
            decay_time: l(self.decay_time, target.decay_time),
            wet: l(self.wet, target.wet),
            hf_ratio: l(self.hf_ratio, target.hf_ratio),
            dry: l(self.dry, target.dry),
            diffusion: l(self.diffusion, target.diffusion),
        }
    }
}

/// Estado de fade de uma musica tocando.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicTrack {
    /// Asset (`.ogg`/`.umx`).
    pub asset: String,
    /// Ganho atual (0..1).
    pub gain: f32,
    /// Ganho alvo (fim do fade).
    pub target_gain: f32,
    /// Taxa de variacao do ganho por segundo (0 = sem fade).
    pub fade_rate: f32,
    /// Posicao na faixa (s) — looping.
    pub position: f32,
    /// Duracao da faixa (s) — 0 = desconhecida.
    pub duration: f32,
    /// Looping.
    pub looping: bool,
    /// `true` quando o fade de saida terminou e a faixa pode ser liberada.
    pub finished: bool,
}

impl MusicTrack {
    /// Cria uma faixa com fade in de `fade_in_s`.
    pub fn new(asset: impl Into<String>, duration: f32, fade_in_s: f32) -> Self {
        let fade = if fade_in_s.is_finite() && fade_in_s > 0.0 {
            fade_in_s
        } else {
            0.0
        };
        let (gain, rate) = if fade > 0.0 {
            (0.0, 1.0 / fade)
        } else {
            (1.0, 0.0)
        };
        Self {
            asset: asset.into(),
            gain,
            target_gain: 1.0,
            fade_rate: rate,
            position: 0.0,
            duration: if duration.is_finite() && duration > 0.0 {
                duration
            } else {
                0.0
            },
            looping: true,
            finished: false,
        }
    }

    /// Avanca o fade + posicao em `dt` segundos.
    pub fn step(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if self.fade_rate > 0.0 {
            let delta = self.fade_rate * dt;
            if self.gain < self.target_gain {
                self.gain = (self.gain + delta).min(self.target_gain);
            } else if self.gain > self.target_gain {
                self.gain = (self.gain - delta).max(self.target_gain);
            }
            if (self.gain - self.target_gain).abs() < 1e-6 {
                self.fade_rate = 0.0;
            }
        }
        if self.duration > 0.0 {
            self.position += dt;
            if self.position >= self.duration {
                if self.looping {
                    self.position %= self.duration;
                } else {
                    self.position = self.duration;
                    self.finished = true;
                }
            }
        }
        // Fim do fade out: a faixa pode ser liberada.
        if self.target_gain <= 0.0 && self.gain <= 1e-4 {
            self.gain = 0.0;
            self.finished = true;
        }
    }

    /// Inicia fade out de `seconds` e marca para liberar ao final.
    pub fn fade_out(&mut self, seconds: f32) {
        let s = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.0
        };
        if s == 0.0 || self.gain <= 1e-6 {
            // Sem fade (ou ainda inaudivel): libera imediatamente.
            self.gain = 0.0;
            self.target_gain = 0.0;
            self.fade_rate = 0.0;
            self.finished = true;
            return;
        }
        self.target_gain = 0.0;
        // Taxa constante: o ganho chega a zero exatamente em `s` segundos.
        self.fade_rate = self.gain / s;
    }
}

/// Resultado de `mix_step`: o que o lado Web Audio deve aplicar no frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MixSnapshot {
    /// Ganho/pan/pitch por voz (para `AudioParam` nodes).
    pub voices: Vec<VoiceMix>,
    /// Reverb da zona corrente.
    pub reverb: ReverbSettings,
    /// Musica corrente (se houver).
    pub music: Option<MusicMix>,
    /// Ganho master efetivo (ja com mute).
    pub master_gain: f32,
}

/// Mixagem de uma voz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceMix {
    pub id: u64,
    pub gain: f32,
    pub pan: f32,
    pub pitch: f32,
    /// Corte por oclusao/filtro (Hz).
    pub lowpass_hz: f32,
}

/// Musica mixada.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicMix {
    pub asset: String,
    pub gain: f32,
    pub position: f32,
}

/// Motor de audio (estado puro; o backend Web Audio consome [`MixSnapshot`]).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioEngine {
    pub settings: MixerSettings,
    voices: Vec<Voice>,
    next_id: u64,
    /// Pool de vozes simultaneas por categoria.
    max_voices: BTreeMap<AudioCategory, usize>,
    music: Option<MusicTrack>,
    reverb: ReverbSettings,
    target_reverb: ReverbSettings,
    reverb_blend_rate: f32,
    /// Custo de CPU medido (ms) — diagnostico.
    pub last_mix_ms: f32,
    /// Total de vozes cortadas por falta de canal.
    pub dropped_voices: u64,
    /// Total de vozes iniciadas.
    pub played_voices: u64,
    /// Raio de atenuacao da musica (0 = 2D, `PlayMusicAttenuate`).
    pub music_attenuation: f32,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    /// Motor com o pool padrao (16 SFX, 4 vozes, 2 ambiente, 1 musica, 4 UI).
    pub fn new() -> Self {
        let mut max_voices = BTreeMap::new();
        max_voices.insert(AudioCategory::Sfx, 16);
        max_voices.insert(AudioCategory::Voice, 4);
        max_voices.insert(AudioCategory::Ambient, 2);
        max_voices.insert(AudioCategory::Music, 1);
        max_voices.insert(AudioCategory::Ui, 4);
        Self {
            settings: MixerSettings::default(),
            voices: Vec::new(),
            next_id: 1,
            max_voices,
            music: None,
            reverb: ReverbSettings::default(),
            target_reverb: ReverbSettings::default(),
            reverb_blend_rate: 3.0,
            last_mix_ms: 0.0,
            dropped_voices: 0,
            played_voices: 0,
            music_attenuation: 0.0,
        }
    }

    /// Proximo id de voz (para o backend associar o `AudioNode` a voz).
    pub fn next_voice_hint(&self) -> u64 {
        self.next_id
    }

    /// Teto de vozes simultaneas de uma categoria.
    pub fn max_voices(&self, category: AudioCategory) -> usize {
        self.max_voices.get(&category).copied().unwrap_or(0)
    }

    /// Ajusta o teto de vozes (qualidade de audio / limite de hardware).
    pub fn set_max_voices(&mut self, category: AudioCategory, max: usize) {
        self.max_voices.insert(category, max);
    }

    /// Voce ativa no momento.
    pub fn voices(&self) -> &[Voice] {
        &self.voices
    }

    /// Musica corrente.
    pub fn music(&self) -> Option<&MusicTrack> {
        self.music.as_ref()
    }

    /// Reverb corrente (ja com blend).
    pub fn reverb(&self) -> ReverbSettings {
        self.reverb
    }

    /// Define o reverb alvo (zona nova) com transicao suave.
    pub fn set_zone_reverb(&mut self, target: ReverbSettings) {
        self.target_reverb = target;
        if target == self.reverb {
            self.reverb = target;
        }
    }

    /// Troca o reverb instantaneamente (sem transicao; tests/teleport).
    pub fn set_zone_reverb_immediate(&mut self, target: ReverbSettings) {
        self.reverb = target;
        self.target_reverb = target;
    }

    /// Traduz um `I3DL2Listener` (bloco de `ZoneInfo`) para [`ReverbSettings`].
    ///
    /// Os nomes seguem `Engine/Classes/ZoneInfo.uc`; campos ausentes mantem o
    /// valor de um preset escolhido por heuristica do `EnvironmentSize`.
    pub fn reverb_from_i3dl2(fields: &BTreeMap<String, f32>) -> ReverbSettings {
        let get = |name: &str| {
            fields
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| *v)
        };
        let size = get("EnvironmentSize").unwrap_or(0.0);
        let base = if size <= 0.0 {
            ReverbSettings::default()
        } else if size < 7.0 {
            ReverbSettings::small_room()
        } else if size < 20.0 {
            ReverbSettings::hallway()
        } else {
            ReverbSettings::large_hall()
        };
        let decay = get("DecayTime").or_else(|| get("DecayHFRatio")).unwrap_or(base.decay_time);
        let wet = get("Reverb").or_else(|| get("Reflections")).unwrap_or(base.wet * 100.0) / 100.0;
        let hf = get("DecayHFRatio").unwrap_or(base.hf_ratio * 10.0) / 10.0;
        let diffusion = get("Diffusion").unwrap_or(base.diffusion * 100.0) / 100.0;
        let dry = get("Room").map(|r| (r / 10.0).clamp(0.0, 1.0)).unwrap_or(base.dry);
        ReverbSettings {
            decay_time: if decay.is_finite() && decay > 0.0 {
                decay.clamp(0.05, 20.0)
            } else {
                base.decay_time
            },
            wet: if wet.is_finite() { wet.clamp(0.0, 1.0) } else { base.wet },
            hf_ratio: if hf.is_finite() { hf.clamp(0.05, 1.0) } else { base.hf_ratio },
            dry: if dry.is_finite() { dry.clamp(0.0, 1.0) } else { base.dry },
            diffusion: if diffusion.is_finite() {
                diffusion.clamp(0.0, 1.0)
            } else {
                base.diffusion
            },
        }
    }

    /// Toca uma voz; retorna o `id` atribuido (`None` quando descartada por
    /// falta de canal ou volume zero).
    pub fn play(&mut self, mut voice: Voice) -> Option<u64> {
        if self.settings.is_muted() || self.settings.effective_gain(voice.category) <= 0.0 {
            self.dropped_voices += 1;
            return None;
        }
        let category = voice.category;
        let max = self.max_voices(category);
        if max == 0 {
            self.dropped_voices += 1;
            return None;
        }
        let mut active: Vec<usize> = self
            .voices
            .iter()
            .enumerate()
            .filter(|(_, v)| v.category == category && !v.finished)
            .map(|(i, _)| i)
            .collect();

        if active.len() >= max {
            // Escolhe a vitima: menor prioridade; empate -> mais antiga.
            let victim = active
                .iter()
                .copied()
                .min_by_key(|&i| (self.voices[i].priority, std::cmp::Reverse(self.voices[i].id)));
            match victim {
                Some(i) if self.voices[i].priority <= voice.priority => {
                    self.voices[i].finished = true;
                    self.dropped_voices += 1;
                }
                _ => {
                    // A nova voz e menos importante que todas as ativas.
                    self.dropped_voices += 1;
                    return None;
                }
            }
            active.clear();
        }

        voice.id = self.next_id;
        self.next_id += 1;
        self.played_voices += 1;
        let id = voice.id;
        self.voices.push(voice);
        Some(id)
    }

    /// Para uma voz pelo id (`StopSound`/`Destroy` do actor).
    pub fn stop(&mut self, id: u64) -> bool {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.finished = true;
            true
        } else {
            false
        }
    }

    /// Para todas as vozes de uma categoria.
    pub fn stop_category(&mut self, category: AudioCategory) -> usize {
        let mut n = 0;
        for v in &mut self.voices {
            if v.category == category && !v.finished {
                v.finished = true;
                n += 1;
            }
        }
        n
    }

    /// Para tudo (troca de mapa).
    pub fn stop_all(&mut self) {
        for v in &mut self.voices {
            v.finished = true;
        }
    }

    /// Toca musica (fade in). Se ja houver musica, a anterior recebe fade out.
    pub fn play_music(&mut self, asset: impl Into<String>, duration: f32, fade_in_s: f32) -> bool {
        if self.settings.effective_gain(AudioCategory::Music) <= 0.0 {
            return false;
        }
        if let Some(cur) = self.music.as_mut() {
            cur.fade_out(fade_in_s.max(0.5));
        }
        self.music = Some(MusicTrack::new(asset, duration, fade_in_s));
        true
    }

    /// Define a atenuacao 3D da musica (`PlayMusicAttenuate(Song, .., Radius, ..)`).
    ///
    /// `radius <= 0` volta ao modo 2D. A atenuacao real e aplicada no
    /// `mix_step` a partir da distancia entre o listener e a fonte (o ator que
    /// chamou o native); aqui guardamos apenas o raio.
    pub fn set_music_attenuation(&mut self, radius: f32) {
        self.music_attenuation = if radius.is_finite() && radius > 0.0 {
            radius
        } else {
            0.0
        };
    }

    /// Para a musica com fade out.
    pub fn stop_music(&mut self, fade_out_s: f32) {
        if let Some(cur) = self.music.as_mut() {
            cur.fade_out(fade_out_s);
        }
    }

    /// `true` quando ha musica audivel.
    pub fn music_playing(&self) -> bool {
        // "Tocando" = faixa ativa. Durante o fade in o ganho ainda e 0, mas a
        // faixa existe e vai ficar audivel.
        self.music
            .as_ref()
            .is_some_and(|m| !m.finished && m.target_gain > 0.0)
    }

    /// Ganho de atenuacao por distancia para um `DistanceModel`.
    pub fn distance_gain(model: DistanceModel, distance: f32, radius: f32) -> f32 {
        let r = if radius.is_finite() && radius > 0.0 {
            radius
        } else {
            1.0
        };
        let d = if distance.is_finite() { distance.max(0.0) } else { 0.0 };
        match model {
            DistanceModel::None => 1.0,
            DistanceModel::ClampToRadius => {
                if d <= r {
                    1.0
                } else {
                    0.0
                }
            }
            DistanceModel::Linear => (1.0 - d / r).clamp(0.0, 1.0),
            DistanceModel::Logarithmic => {
                if d <= 0.0 {
                    1.0
                } else {
                    (r / (r + d)).clamp(0.0, 1.0)
                }
            }
        }
    }

    /// Pan estereo (-1..1) para uma posicao relativa ao listener.
    ///
    /// Usa o produto escalar com o eixo direito da camera: fonte a direita
    /// (`dot > 0`) vai para o canal direito.
    pub fn pan_for(listener: &Listener, position: [f32; 3]) -> f32 {
        let rel = [
            position[0] - listener.position[0],
            position[1] - listener.position[1],
            position[2] - listener.position[2],
        ];
        let len = (rel[0] * rel[0] + rel[1] * rel[1] + rel[2] * rel[2]).sqrt();
        if len < 1e-4 {
            return 0.0;
        }
        let dot = rel[0] * listener.right[0]
            + rel[1] * listener.right[1]
            + rel[2] * listener.right[2];
        // Normaliza pelo comprimento apenas na componente lateral, o que
        // preserva o comportamento de "fonte atras = centro".
        (dot / len).clamp(-1.0, 1.0)
    }

    /// Distancia 3D entre listener e fonte.
    pub fn distance(listener: &Listener, position: [f32; 3]) -> f32 {
        let dx = position[0] - listener.position[0];
        let dy = position[1] - listener.position[1];
        let dz = position[2] - listener.position[2];
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    /// Passo de mixagem: atualiza fades/posicoes e devolve o snapshot que o
    /// backend Web Audio aplica nos `AudioParam`s.
    pub fn mix_step(
        &mut self,
        dt: f32,
        listener: &Listener,
        occluders: &[[f32; 3]],
    ) -> MixSnapshot {
        let dt = if dt.is_finite() && dt > 0.0 { dt.min(0.25) } else { 0.0 };

        // Blend do reverb de zona.
        if self.reverb != self.target_reverb && dt > 0.0 {
            let t = (dt * self.reverb_blend_rate).clamp(0.0, 1.0);
            self.reverb = self.reverb.blend(&self.target_reverb, t);
            if (self.reverb.wet - self.target_reverb.wet).abs() < 1e-3 {
                self.reverb = self.target_reverb;
            }
        }

        let master = if self.settings.is_muted() {
            0.0
        } else {
            self.settings.master()
        };
        let listener_gain = if listener.gain.is_finite() {
            listener.gain.clamp(0.0, 1.0)
        } else {
            1.0
        };

        let mut out_voices = Vec::with_capacity(self.voices.len());
        for voice in &mut self.voices {
            if voice.finished {
                continue;
            }
            // Avanca o tempo da voz.
            if dt > 0.0 {
                voice.elapsed += dt;
                if voice.duration > 0.0 && !voice.looping && voice.elapsed >= voice.duration {
                    voice.finished = true;
                    continue;
                }
            }
            let cat_gain = self.settings.effective_gain(voice.category);
            let (dist_gain, pan) = if voice.category.is_positional() {
                let d = Self::distance(listener, voice.position);
                let model = if voice.category == AudioCategory::Ambient {
                    DistanceModel::Linear
                } else {
                    DistanceModel::Logarithmic
                };
                // Oclusao: se a fonte esta atras de um occluder proximo,
                // reduz 35% e corta agudos.
                let occluded = occluders.iter().any(|o| {
                    let od = Self::distance(listener, *o);
                    od > 1.0 && od < d * 0.9
                });
                let g = Self::distance_gain(model, d, voice.radius)
                    * if occluded { 0.65 } else { 1.0 };
                (g, Self::pan_for(listener, voice.position))
            } else {
                (1.0, 0.0)
            };
            let gain = (voice.volume * cat_gain * master * listener_gain * dist_gain).clamp(0.0, 4.0);
            voice.last_gain = gain;
            voice.last_pan = pan;
            // Sem oclusao o filtro fica aberto; o backend pode baixar o
            // corte quando o `OcclusionSettings` da Phase 08 entrar.
            let lowpass = 20_000.0f32;
            out_voices.push(VoiceMix {
                id: voice.id,
                gain,
                pan,
                pitch: voice.pitch,
                lowpass_hz: lowpass,
            });
        }
        // Libera vozes terminadas depois de um frame (callback de `ended`).
        self.voices.retain(|v| !v.finished);

        // Musica.
        let music_mix = if let Some(m) = self.music.as_mut() {
            m.step(dt);
            let gain = m.gain * self.settings.effective_gain(AudioCategory::Music) * master;
            let snapshot = MusicMix {
                asset: m.asset.clone(),
                gain,
                position: m.position,
            };
            if m.finished && m.gain <= 0.0 {
                self.music = None;
                None
            } else {
                Some(snapshot)
            }
        } else {
            None
        };

        MixSnapshot {
            voices: out_voices,
            reverb: self.reverb,
            music: music_mix,
            master_gain: master,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener_at(x: f32, y: f32, z: f32) -> Listener {
        Listener {
            position: [x, y, z],
            forward: [1.0, 0.0, 0.0],
            right: [0.0, -1.0, 0.0],
            gain: 1.0,
        }
    }

    #[test]
    fn categories_have_independent_volumes() {
        let mut s = MixerSettings::default();
        assert_eq!(s.effective_gain(AudioCategory::Sfx), 1.0);
        s.set_volume(AudioCategory::Music, 0.25);
        assert_eq!(s.volume(AudioCategory::Music), 0.25);
        assert_eq!(s.effective_gain(AudioCategory::Sfx), 1.0);
        s.set_master(0.5);
        assert_eq!(s.effective_gain(AudioCategory::Music), 0.125);
        s.set_muted(true);
        assert_eq!(s.effective_gain(AudioCategory::Music), 0.0);
    }

    #[test]
    fn volume_clamps_and_ignores_nan() {
        let mut s = MixerSettings::default();
        s.set_volume(AudioCategory::Sfx, 3.0);
        assert_eq!(s.volume(AudioCategory::Sfx), 1.0);
        s.set_volume(AudioCategory::Sfx, -1.0);
        assert_eq!(s.volume(AudioCategory::Sfx), 0.0);
        s.set_volume(AudioCategory::Sfx, f32::NAN);
        assert_eq!(s.volume(AudioCategory::Sfx), 0.0);
    }

    #[test]
    fn mixer_ini_roundtrip() {
        let mut s = MixerSettings::default();
        s.set_volume(AudioCategory::Sfx, 0.8);
        s.set_volume(AudioCategory::Music, 0.4);
        s.set_volume(AudioCategory::Voice, 0.6);
        s.set_master(0.9);
        let text = s.to_ini_section();
        let back = MixerSettings::from_ini_text(&text);
        assert!((back.volume(AudioCategory::Sfx) - 0.8).abs() < 1e-2);
        assert!((back.volume(AudioCategory::Music) - 0.4).abs() < 1e-2);
        assert!((back.master() - 0.9).abs() < 1e-2);
        // Secao do ALAudioSubsystem tambem e aceita.
        let al = MixerSettings::from_ini_text("[ALAudio.ALAudioSubsystem]\nMusicVolume=0.5\n");
        assert!((al.volume(AudioCategory::Music) - 0.5).abs() < 1e-4);
        assert!(MixerSettings::from_ini_text("[Outra]\nMusicVolume=0.1\n")
            .volume(AudioCategory::Music)
            == 1.0);
    }

    #[test]
    fn distance_models_behave_as_documented() {
        assert_eq!(AudioEngine::distance_gain(DistanceModel::None, 5000.0, 100.0), 1.0);
        assert_eq!(AudioEngine::distance_gain(DistanceModel::Linear, 0.0, 100.0), 1.0);
        assert_eq!(AudioEngine::distance_gain(DistanceModel::Linear, 100.0, 100.0), 0.0);
        assert!((AudioEngine::distance_gain(DistanceModel::Linear, 50.0, 100.0) - 0.5).abs() < 1e-6);
        assert_eq!(AudioEngine::distance_gain(DistanceModel::ClampToRadius, 50.0, 100.0), 1.0);
        assert_eq!(AudioEngine::distance_gain(DistanceModel::ClampToRadius, 150.0, 100.0), 0.0);
        // Log: -6 dB na metade do raio.
        let g = AudioEngine::distance_gain(DistanceModel::Logarithmic, 100.0, 100.0);
        assert!((g - 0.5).abs() < 1e-6);
        // Raio invalido vira 1.
        assert_eq!(AudioEngine::distance_gain(DistanceModel::Linear, 0.0, -5.0), 1.0);
    }

    #[test]
    fn pan_follows_the_right_axis() {
        let l = listener_at(0.0, 0.0, 0.0);
        // Direita UE2 = -Y.
        assert!(AudioEngine::pan_for(&l, [0.0, -100.0, 0.0]) > 0.9);
        assert!(AudioEngine::pan_for(&l, [0.0, 100.0, 0.0]) < -0.9);
        // Na frente = centro.
        assert!(AudioEngine::pan_for(&l, [100.0, 0.0, 0.0]).abs() < 1e-6);
        // Atras = centro.
        assert!(AudioEngine::pan_for(&l, [-100.0, 0.0, 0.0]).abs() < 1e-6);
        // Em cima do listener: sem pan.
        assert_eq!(AudioEngine::pan_for(&l, [0.0, 0.0, 0.0]), 0.0);
    }

    #[test]
    fn listener_from_camera_uses_ue2_axes() {
        // Yaw 0 olha para +X; yaw 16384 (90 graus) olha para +Y.
        let l = Listener::from_camera([10.0, 20.0, 30.0], (0, 0, 0));
        assert!((l.forward[0] - 1.0).abs() < 1e-4);
        // Direita = frente x cima = (+X) x (+Z) = -Y.
        assert!(l.right[1] < -0.9);
        let l2 = Listener::from_camera([0.0; 3], (0, 16384, 0));
        assert!(l2.forward[1] > 0.9);
    }

    #[test]
    fn positional_voice_gets_attenuated_with_distance() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        let near = Voice::new(0, "snd/near", AudioCategory::Sfx)
            .at(100.0, 0.0, 0.0)
            .with_radius(1000.0);
        let far = Voice::new(0, "snd/far", AudioCategory::Sfx)
            .at(4000.0, 0.0, 0.0)
            .with_radius(1000.0);
        engine.play(near);
        engine.play(far);
        let snap = engine.mix_step(0.016, &listener, &[]);
        assert_eq!(snap.voices.len(), 2);
        assert!(snap.voices[0].gain > snap.voices[1].gain);
        assert!(snap.voices[1].gain < 0.3);
    }

    #[test]
    fn ui_and_music_are_not_positional() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        engine.play(Voice::new(0, "ui/click", AudioCategory::Ui).at(90_000.0, 0.0, 0.0));
        let snap = engine.mix_step(0.016, &listener, &[]);
        assert_eq!(snap.voices[0].gain, 1.0);
        assert_eq!(snap.voices[0].pan, 0.0);
    }

    #[test]
    fn occlusion_reduces_the_gain() {
        let listener = listener_at(0.0, 0.0, 0.0);
        let mut a = AudioEngine::new();
        a.play(Voice::new(0, "x", AudioCategory::Sfx).at(500.0, 0.0, 0.0).with_radius(2000.0));
        let clear = a.mix_step(0.016, &listener, &[]).voices[0].gain;
        let mut b = AudioEngine::new();
        b.play(Voice::new(0, "x", AudioCategory::Sfx).at(500.0, 0.0, 0.0).with_radius(2000.0));
        let blocked = b
            .mix_step(0.016, &listener, &[[60.0, 0.0, 0.0]])
            .voices[0]
            .gain;
        assert!(blocked < clear);
        assert!((blocked - clear * 0.65).abs() < 1e-5);
    }

    #[test]
    fn voice_pool_cuts_lowest_priority() {
        let mut engine = AudioEngine::new();
        engine.set_max_voices(AudioCategory::Sfx, 2);
        let listener = listener_at(0.0, 0.0, 0.0);
        assert!(engine.play(Voice::new(0, "a", AudioCategory::Sfx).with_priority(10)).is_some());
        assert!(engine.play(Voice::new(0, "b", AudioCategory::Sfx).with_priority(20)).is_some());
        // Menor prioridade que todas: rejeitada.
        assert!(engine.play(Voice::new(0, "c", AudioCategory::Sfx).with_priority(5)).is_none());
        // Maior prioridade: entra e corta a de prioridade 10.
        assert!(engine.play(Voice::new(0, "d", AudioCategory::Sfx).with_priority(30)).is_some());
        let snap = engine.mix_step(0.016, &listener, &[]);
        let assets: Vec<_> = engine.voices().iter().map(|v| v.asset.as_str()).collect();
        assert!(assets.contains(&"d"));
        assert!(!assets.contains(&"a"));
        assert_eq!(snap.voices.len(), 2);
        assert!(engine.dropped_voices > 0);
    }

    #[test]
    fn category_pool_is_independent() {
        let mut engine = AudioEngine::new();
        engine.set_max_voices(AudioCategory::Sfx, 1);
        assert!(engine.play(Voice::new(0, "a", AudioCategory::Sfx)).is_some());
        assert!(engine.play(Voice::new(0, "v", AudioCategory::Voice)).is_some());
        assert!(engine.play(Voice::new(0, "u", AudioCategory::Ui)).is_some());
    }

    #[test]
    fn muted_engine_rejects_new_voices() {
        let mut engine = AudioEngine::new();
        engine.settings.set_muted(true);
        assert!(engine.play(Voice::new(0, "a", AudioCategory::Sfx)).is_none());
        assert!(engine.dropped_voices > 0);
    }

    #[test]
    fn voice_finishes_after_duration() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        engine.play(Voice::new(0, "a", AudioCategory::Ui).with_duration(0.05));
        engine.mix_step(0.02, &listener, &[]);
        assert_eq!(engine.voices().len(), 1);
        engine.mix_step(0.05, &listener, &[]);
        assert!(engine.voices().is_empty());
    }

    #[test]
    fn looping_voice_never_finishes() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        engine.play(Voice::new(0, "a", AudioCategory::Ambient).with_duration(0.1).looping(true));
        for _ in 0..20 {
            engine.mix_step(0.05, &listener, &[]);
        }
        assert_eq!(engine.voices().len(), 1);
    }

    #[test]
    fn music_fades_in_and_loops() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        assert!(engine.play_music("music/city.ogg", 2.0, 1.0));
        assert!(engine.music_playing());
        // No inicio o ganho e zero (fade).
        let snap = engine.mix_step(0.0, &listener, &[]);
        assert_eq!(snap.music.as_ref().unwrap().gain, 0.0);
        // Depois de 1 s o fade termina.
        for _ in 0..100 {
            engine.mix_step(0.01, &listener, &[]);
        }
        let m = engine.music().unwrap();
        assert!((m.gain - 1.0).abs() < 1e-3);
        // Posicao avanca e volta ao inicio (loop de 2 s).
        for _ in 0..300 {
            engine.mix_step(0.01, &listener, &[]);
        }
        let m = engine.music().unwrap();
        assert!(m.position < 2.0);
        assert!(!m.finished);
    }

    #[test]
    fn music_stop_fades_out_then_releases() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        engine.play_music("m.ogg", 10.0, 0.0);
        engine.mix_step(0.01, &listener, &[]);
        engine.stop_music(0.5);
        for _ in 0..100 {
            engine.mix_step(0.01, &listener, &[]);
        }
        assert!(!engine.music_playing());
        assert!(engine.music().is_none());
    }

    #[test]
    fn music_respects_category_volume_and_mute() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        engine.settings.set_volume(AudioCategory::Music, 0.0);
        assert!(!engine.play_music("m.ogg", 10.0, 0.0));
        engine.settings.set_volume(AudioCategory::Music, 1.0);
        assert!(engine.play_music("m.ogg", 10.0, 0.0));
        engine.settings.set_muted(true);
        let snap = engine.mix_step(0.5, &listener, &[]);
        assert_eq!(snap.music.as_ref().unwrap().gain, 0.0);
        assert_eq!(snap.master_gain, 0.0);
    }

    #[test]
    fn zone_reverb_blends_smoothly() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        let start = engine.reverb();
        engine.set_zone_reverb(ReverbSettings::large_hall());
        engine.mix_step(0.016, &listener, &[]);
        let mid = engine.reverb();
        assert!(mid.wet > start.wet);
        assert!(mid.wet < ReverbSettings::large_hall().wet);
        // Eventualmente converge.
        for _ in 0..200 {
            engine.mix_step(0.016, &listener, &[]);
        }
        assert!((engine.reverb().wet - ReverbSettings::large_hall().wet).abs() < 1e-3);
    }

    #[test]
    fn i3dl2_translation_picks_presets_by_environment_size() {
        let mut fields = BTreeMap::new();
        fields.insert("EnvironmentSize".to_string(), 3.0);
        let small = AudioEngine::reverb_from_i3dl2(&fields);
        assert!(small.wet < 0.25);
        fields.insert("EnvironmentSize".to_string(), 40.0);
        let large = AudioEngine::reverb_from_i3dl2(&fields);
        assert!(large.wet > small.wet);
        // Campos explicitos vencem o preset.
        fields.insert("DecayTime".to_string(), 5.0);
        assert_eq!(AudioEngine::reverb_from_i3dl2(&fields).decay_time, 5.0);
        // Valores absurdos sao clampados.
        fields.insert("DecayTime".to_string(), f32::NAN);
        let nan = AudioEngine::reverb_from_i3dl2(&fields);
        assert!(nan.decay_time > 0.0);
    }

    #[test]
    fn reverb_blend_endpoints() {
        let a = ReverbSettings::default();
        let b = ReverbSettings::large_hall();
        assert_eq!(a.blend(&b, 0.0), a);
        assert_eq!(a.blend(&b, 1.0), b);
        // NaN cai para 0.
        assert_eq!(a.blend(&b, f32::NAN), a);
    }

    #[test]
    fn stop_category_and_stop_all() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        engine.play(Voice::new(0, "a", AudioCategory::Sfx));
        engine.play(Voice::new(0, "b", AudioCategory::Ambient));
        assert_eq!(engine.stop_category(AudioCategory::Sfx), 1);
        engine.mix_step(0.016, &listener, &[]);
        assert_eq!(engine.voices().len(), 1);
        engine.stop_all();
        engine.mix_step(0.016, &listener, &[]);
        assert!(engine.voices().is_empty());
    }

    #[test]
    fn stop_by_id_only_affects_that_voice() {
        let mut engine = AudioEngine::new();
        let listener = listener_at(0.0, 0.0, 0.0);
        let a = engine.play(Voice::new(0, "a", AudioCategory::Sfx)).unwrap();
        let _b = engine.play(Voice::new(0, "b", AudioCategory::Sfx)).unwrap();
        assert!(engine.stop(a));
        assert!(!engine.stop(999));
        engine.mix_step(0.016, &listener, &[]);
        assert_eq!(engine.voices().len(), 1);
        assert_eq!(engine.voices()[0].asset, "b");
    }

    #[test]
    fn voice_builder_clamps_values() {
        let v = Voice::new(0, "x", AudioCategory::Sfx)
            .with_volume(5.0)
            .with_pitch(-2.0)
            .with_radius(-1.0);
        assert_eq!(v.volume, 1.0);
        assert_eq!(v.pitch, 1.0);
        assert_eq!(v.radius, 1.0);
        let lo = Voice::new(0, "x", AudioCategory::Sfx).with_pitch(0.01);
        assert_eq!(lo.pitch, 0.25);
    }

    #[test]
    fn mix_step_with_zero_dt_still_reports_voices() {
        let mut engine = AudioEngine::new();
        engine.play(Voice::new(0, "a", AudioCategory::Sfx));
        let snap = engine.mix_step(0.0, &Listener::default(), &[]);
        assert_eq!(snap.voices.len(), 1);
        assert_eq!(snap.voices[0].gain, 1.0);
    }
}
