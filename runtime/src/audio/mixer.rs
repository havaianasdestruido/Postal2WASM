//! Mixer de audio (Fase 07) — logica pura, sem dependencia de DOM.
//!
//! Modela o subsistema de audio do UE2 (`ALAudioSubsystem`) que o
//! `PlaySound`/`PlayMusic` dos scripts espera:
//!
//! * **Categorias** SFX / Voz / Musica com volumes independentes
//!   (`[Audio]` do INI) e um master;
//! * **3D posicional:** atenuacao por distancia (`SoundRadius`), pan por
//!   azimute e oclusao suave; o mixer entrega a posicao/ganho que a camada
//!   Web Audio (PannerNode) aplica;
//! * **Reverb por zona:** cada zona BSP pode ter um `ZoneEffect` (tamanho do
//!   ambiente) → tempo de decay/preset de reverb;
//! * **Musica com loop** (`Music`/`Song` do `LevelInfo`) com fade in/out;
//! * **Prioridade/roubo de voz** (limite de vozes simultaneas, como o
//!   `MaxChannels` do UE2) e cache de decodificacao.
//!
//! O mixer **nao** toca audio: ele decide *o que* tocar (comando
//! [`MixCommand`]) e o `wasm32` (`audio::browser`) executa via Web Audio. Isso
//! permite testar mixagem, espacializacao e fades no host.

use std::collections::BTreeMap;

use crate::renderer::math::{vec3, Vec3};

/// Categoria de mixagem (volumes independentes no INI `[Audio]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AudioCategory {
    /// Efeitos (`SFX`).
    Sfx,
    /// Vozes/dialogos (`Voice`).
    Voice,
    /// Musica (`Music`).
    Music,
    /// Interface/UI (cliques, notificacoes).
    UI,
}

impl AudioCategory {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sfx => "SFX",
            Self::Voice => "Voice",
            Self::Music => "Music",
            Self::UI => "UI",
        }
    }
}

/// Presets de reverb por zona (mapeados para `I3DL2Listener`/ConvolverNode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReverbPreset {
    /// Sem reverb (exterior/ar livre).
    Off,
    /// Sala pequena (banheiro, corredor).
    SmallRoom,
    /// Sala media (loja, sala de estar).
    Room,
    /// Sala grande (galpao, prefeitura).
    Hall,
    /// Eco aberto (tunel, esgoto).
    Cave,
    /// Auditorio/praca.
    Outdoor,
}

impl ReverbPreset {
    /// Tempo de decay aproximado (segundos) para a convolucao.
    pub fn decay_seconds(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::SmallRoom => 0.35,
            Self::Room => 0.8,
            Self::Hall => 1.6,
            Self::Cave => 2.2,
            Self::Outdoor => 1.0,
        }
    }

    /// Ganho do sinal seco (0..1): ambientes fechados ficam mais "molhados".
    pub fn wet_gain(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::SmallRoom => 0.18,
            Self::Room => 0.26,
            Self::Hall => 0.34,
            Self::Cave => 0.42,
            Self::Outdoor => 0.12,
        }
    }

    /// Estima o preset a partir do nome da zona (`ZoneInfo`, `ZoneEffect`).
    pub fn from_zone_name(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        if lower.contains("sky") || lower.contains("outdoor") || lower.contains("outside") {
            Self::Outdoor
        } else if lower.contains("tunnel") || lower.contains("sewer") || lower.contains("cave") {
            Self::Cave
        } else if lower.contains("hal") || lower.contains("warehouse") || lower.contains("gym") {
            Self::Hall
        } else if lower.contains("bath") || lower.contains("corridor") || lower.contains("closet") {
            Self::SmallRoom
        } else if lower.is_empty() {
            Self::Off
        } else {
            Self::Room
        }
    }
}

/// Volume de uma categoria (0..1), com conversao para ganho linear.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CategoryVolumes {
    pub master: f32,
    pub sfx: f32,
    pub voice: f32,
    pub music: f32,
    pub ui: f32,
    /// Mudo global.
    pub muted: bool,
}

impl Default for CategoryVolumes {
    fn default() -> Self {
        Self {
            master: 1.0,
            sfx: 1.0,
            voice: 1.0,
            music: 0.8,
            ui: 0.9,
            muted: false,
        }
    }
}

impl CategoryVolumes {
    /// Volumes validados (0..1, NaNs viram 1.0).
    pub fn clamped(&self) -> Self {
        let c = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                1.0
            }
        };
        Self {
            master: c(self.master),
            sfx: c(self.sfx),
            voice: c(self.voice),
            music: c(self.music),
            ui: c(self.ui),
            muted: self.muted,
        }
    }

    /// Ganho linear efetivo de uma categoria (0..1).
    pub fn gain(&self, category: AudioCategory) -> f32 {
        if self.muted {
            return 0.0;
        }
        let v = self.clamped();
        let cat = match category {
            AudioCategory::Sfx => v.sfx,
            AudioCategory::Voice => v.voice,
            AudioCategory::Music => v.music,
            AudioCategory::UI => v.ui,
        };
        v.master * cat
    }

    /// Ganho em decibeis (para exibir no menu/console).
    pub fn gain_db(&self, category: AudioCategory) -> f32 {
        let g = self.gain(category);
        if g <= 1e-6 {
            -96.0
        } else {
            20.0 * g.log10()
        }
    }

    /// Aplica uma secao `[Audio]` de INI (chaves `MasterVolume`,
    /// `SFXVolume`, `VoiceVolume`, `MusicVolume`, `bMute`).
    pub fn apply_ini<'a, I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        for (key, value) in entries {
            let parsed: Option<f32> = value
                .trim()
                .parse::<f32>()
                .ok()
                .map(|v| if v > 1.0 { v / 100.0 } else { v });
            match key.to_ascii_lowercase().as_str() {
                "mastervolume" | "master" => {
                    if let Some(v) = parsed {
                        self.master = v;
                    }
                }
                "sfxvolume" | "effectsvolume" | "soundvolume" => {
                    if let Some(v) = parsed {
                        self.sfx = v;
                    }
                }
                "voicevolume" | "speechvolume" => {
                    if let Some(v) = parsed {
                        self.voice = v;
                    }
                }
                "musicvolume" | "songvolume" => {
                    if let Some(v) = parsed {
                        self.music = v;
                    }
                }
                "uivolume" | "interfacevolume" => {
                    if let Some(v) = parsed {
                        self.ui = v;
                    }
                }
                "bmute" | "mute" => {
                    self.muted = value.trim().eq_ignore_ascii_case("true")
                        || value.trim() == "1";
                }
                _ => {}
            }
        }
        *self = self.clamped();
    }
}

/// Como o som deve ser espacializado.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpatialMode {
    /// 2D (musica, UI, vozes do jogador): sem panner.
    Flat,
    /// 3D com atenuação por distancia e pan por azimute.
    Positional {
        position: Vec3,
        /// `SoundRadius` (unidades UE2): onde o som chega a 0.
        radius: f32,
        /// Volume maximo (0..1..; `SoundVolume`/255).
        volume: f32,
        /// `SoundPitch`/64 (1.0 = normal).
        pitch: f32,
        /// `bNoOcclusion` invertido: som atravessa parede? (ate a Fase 08
        /// usamos apenas a atenuação, sem raycast de oclusão).
        occluded: bool,
    },
}

/// Um som registrado no mixer (voz ativa).
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub id: u32,
    /// Nome do asset (`PlaySound(Sound'Footsteps.Walk1')`).
    pub asset: String,
    pub category: AudioCategory,
    pub spatial: SpatialMode,
    /// Tempo de inicio (relogio do mixer).
    pub start_time: f32,
    /// Duracao (s); `None` = desconhecida (loop ate `stop`).
    pub duration: Option<f32>,
    /// `true` para loops (`AmbientSound`, musica).
    pub looping: bool,
    /// Ganho de fade aplicado (0..1).
    pub fade: f32,
    /// Prioridade (maior vence o roubo de voz).
    pub priority: u8,
    /// Volume inicial solicitado (0..1) antes de atenuação.
    pub requested_volume: f32,
}

impl Voice {
    /// `true` quando a voz ja terminou (nao-loop com tempo esgotado).
    pub fn finished(&self, now: f32) -> bool {
        if self.looping {
            return false;
        }
        match self.duration {
            Some(d) => now - self.start_time >= d,
            None => false,
        }
    }

    /// Ganho final para o frame: categoria × atenuação × fade.
    pub fn final_gain(&self, volumes: &CategoryVolumes, listener: Vec3) -> f32 {
        let cat = volumes.gain(self.category);
        let spatial = match &self.spatial {
            SpatialMode::Flat => self.requested_volume,
            SpatialMode::Positional {
                position,
                radius,
                volume,
                occluded,
                ..
            } => {
                let dist = distance(listener, *position);
                let att = distance_attenuation(dist, (*radius).max(1.0));
                let occlusion = if *occluded { 0.65 } else { 1.0 };
                *volume * att * occlusion
            }
        };
        (cat * spatial * self.fade).clamp(0.0, 4.0)
    }
}

/// Distancia euclidiana entre dois pontos UE2.
pub fn distance(a: Vec3, b: Vec3) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Atenuacao por distancia no estilo UE2 (`SoundRadius` linear + rolloff
/// suave a partir de 20%):
///
/// * `d <= radius * 0.2` → 1.0;
/// * `d >= radius` → 0.0;
/// * entre os dois, curva linear ao quadrado (rolloff do UE2).
pub fn distance_attenuation(distance: f32, radius: f32) -> f32 {
    if !distance.is_finite() || distance <= 0.0 {
        return 1.0;
    }
    let r = if radius.is_finite() && radius > 0.0 {
        radius
    } else {
        1.0
    };
    let near = r * 0.2;
    if distance <= near {
        return 1.0;
    }
    if distance >= r {
        return 0.0;
    }
    let t = (distance - near) / (r - near);
    (1.0 - t) * (1.0 - t)
}

/// Pan estereo (-1 = esquerda, +1 = direita) pela posicao relativa ao ouvinte
/// e a direcao de olhar (`yaw` em URU).
pub fn stereo_pan(listener: Vec3, yaw: i32, source: Vec3) -> f32 {
    let dx = source[0] - listener[0];
    let dy = source[1] - listener[1];
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 1e-3 {
        return 0.0;
    }
    // Eixo de direita do UE2 = -Y do yaw.
    let (yaw_rad, _) = (
        yaw.rem_euclid(65536) as f32 / 65536.0 * std::f32::consts::TAU,
        0.0f32,
    );
    let right = vec3(-yaw_rad.sin(), -yaw_rad.cos(), 0.0);
    let forward = vec3(yaw_rad.cos(), -yaw_rad.sin(), 0.0);
    let rx = dx / dist;
    let ry = dy / dist;
    let right_amount = rx * right[0] + ry * right[1];
    let forward_amount = rx * forward[0] + ry * forward[1];
    // Sons atras do ouvinte ficam mais "centrais" (efetivamente mono).
    let rear_softening = (forward_amount * 0.5 + 0.5).clamp(0.5, 1.0);
    (right_amount * rear_softening).clamp(-1.0, 1.0)
}

/// Comando gerado pelo mixer para a camada Web Audio executar.
#[derive(Debug, Clone, PartialEq)]
pub enum MixCommand {
    /// Inicia uma voz (`asset`, quando, ganho, pan, loop, taxa).
    Play {
        voice_id: u32,
        asset: String,
        /// Categoria (bus de mixagem) da voz.
        category: AudioCategory,
        when: f32,
        gain: f32,
        pan: f32,
        looping: bool,
        playback_rate: f32,
    },
    /// Ajusta o ganho/pan de uma voz viva.
    Update {
        voice_id: u32,
        gain: f32,
        pan: f32,
    },
    /// Para uma voz (com fade curto, se `fade_out > 0`).
    Stop { voice_id: u32, fade_out: f32 },
    /// Troca o preset de reverb da zona atual.
    Reverb { preset: ReverbPreset },
    /// Musica (stream) com loop e fade.
    Music {
        asset: String,
        gain: f32,
        looping: bool,
        fade_in: f32,
    },
    /// Para a musica.
    StopMusic { fade_out: f32 },
    /// Atualiza o ouvinte 3D (posicao + orientacao).
    Listener {
        position: Vec3,
        forward: Vec3,
        up: Vec3,
    },
}

/// Estado do mixer (vozes, musica, reverb e relogio).
#[derive(Debug, Clone)]
pub struct Mixer {
    pub volumes: CategoryVolumes,
    /// Relogio interno do mixer (segundos).
    now: f32,
    voices: Vec<Voice>,
    next_id: u32,
    /// Maximo de vozes simultaneas (`MaxChannels` do UE2; 32 padrao).
    max_voices: usize,
    pub reverb: ReverbPreset,
    /// Musica tocando (`asset`, ganho alvo, loop).
    music: Option<MusicState>,
    /// Comandos gerados desde o ultimo `drain`.
    commands: Vec<MixCommand>,
    /// Posicao/orientacao do ouvinte (atualizada pelo loop do jogo).
    listener: ListenerState,
    /// Estatisticas.
    pub stolen_voices: u64,
    pub played_voices: u64,
}

#[derive(Debug, Clone, PartialEq)]
struct MusicState {
    asset: String,
    gain: f32,
    looping: bool,
    started_at: f32,
    fade_in: f32,
    fade_out_to: Option<f32>,
}

/// Posicao/orientacao do ouvinte (camera).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListenerState {
    pub position: Vec3,
    pub yaw: i32,
}

impl Default for ListenerState {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            yaw: 0,
        }
    }
}

impl Default for Mixer {
    fn default() -> Self {
        Self::new()
    }
}

impl Mixer {
    pub fn new() -> Self {
        Self {
            volumes: CategoryVolumes::default(),
            now: 0.0,
            voices: Vec::new(),
            next_id: 1,
            max_voices: 32,
            reverb: ReverbPreset::Off,
            music: None,
            commands: Vec::new(),
            listener: ListenerState::default(),
            stolen_voices: 0,
            played_voices: 0,
        }
    }

    pub fn max_voices(&self) -> usize {
        self.max_voices
    }

    pub fn set_max_voices(&mut self, max: usize) {
        self.max_voices = max.clamp(1, 256);
    }

    pub fn now(&self) -> f32 {
        self.now
    }

    pub fn listener(&self) -> ListenerState {
        self.listener
    }

    pub fn voices(&self) -> &[Voice] {
        &self.voices
    }

    pub fn music_asset(&self) -> Option<&str> {
        self.music.as_ref().map(|m| m.asset.as_str())
    }

    /// Toca um som. `asset` e o caminho UE2 (`Footsteps.Walk1`); som 2D usa
    /// [`SpatialMode::Flat`]. Devolve o id da voz.
    pub fn play(&mut self, asset: impl Into<String>, category: AudioCategory, spatial: SpatialMode) -> u32 {
        let asset = asset.into();
        let requested_volume = match &spatial {
            SpatialMode::Flat => 1.0,
            SpatialMode::Positional { volume, .. } => *volume,
        };
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let voice = Voice {
            id,
            asset,
            category,
            spatial,
            start_time: self.now,
            duration: None,
            looping: false,
            fade: 1.0,
            priority: 128,
            requested_volume: requested_volume.clamp(0.0, 1.0),
        };
        self.push_voice(voice);
        id
    }

    /// Toca um loop (`AmbientSound`, motor, fogo).
    pub fn play_looping(
        &mut self,
        asset: impl Into<String>,
        category: AudioCategory,
        spatial: SpatialMode,
    ) -> u32 {
        let id = self.play(asset, category, spatial);
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.looping = true;
            v.priority = 60;
        }
        id
    }

    /// Ajusta a prioridade de uma voz (o `ESoundSlot` define o valor inicial).
    pub fn set_voice_priority(&mut self, id: u32, priority: u8) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.priority = priority;
        }
    }

    /// Troca o asset associado a uma voz (usado no modo debug para o beep).
    pub fn set_voice_asset(&mut self, id: u32, asset: String) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.asset = asset;
        }
    }

    /// Define duracao de uma voz (o `GetSoundDuration` do UE2 ou o decode
    /// assincrono do navegador preenche depois).
    pub fn set_voice_duration(&mut self, id: u32, duration: f32) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            if duration.is_finite() && duration >= 0.0 {
                v.duration = Some(duration);
            }
        }
    }

    /// Para uma voz com fade (segundos).
    pub fn stop(&mut self, id: u32, fade_out: f32) {
        let fade = if fade_out.is_finite() { fade_out.max(0.0) } else { 0.0 };
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            if fade > 0.0 {
                v.fade = 0.0;
                v.duration = Some(v.start_time.max(self.now) + fade);
                v.looping = false;
            }
        }
        self.commands.push(MixCommand::Stop {
            voice_id: id,
            fade_out: fade,
        });
        if fade <= 0.0 {
            self.voices.retain(|v| v.id != id);
        }
    }

    /// Para todas as vozes (troca de mapa/pausa).
    pub fn stop_all(&mut self) {
        for v in self.voices.drain(..) {
            self.commands.push(MixCommand::Stop {
                voice_id: v.id,
                fade_out: 0.0,
            });
        }
    }

    /// Inicia/ troca a musica de fundo (`Song` do `LevelInfo`), com loop.
    pub fn play_music(&mut self, asset: impl Into<String>, looping: bool, fade_in: f32) {
        let asset = asset.into();
        let fade = if fade_in.is_finite() { fade_in.max(0.0) } else { 0.0 };
        if let Some(cur) = &self.music {
            if cur.asset.eq_ignore_ascii_case(&asset) && cur.looping == looping {
                return;
            }
        }
        if self.music.is_some() {
            self.stop_music(0.25);
        }
        self.commands.push(MixCommand::Music {
            asset: asset.clone(),
            gain: self.volumes.gain(AudioCategory::Music),
            looping,
            fade_in: fade,
        });
        self.music = Some(MusicState {
            asset,
            gain: 1.0,
            looping,
            started_at: self.now,
            fade_in: fade,
            fade_out_to: None,
        });
    }

    /// Para a musica com fade.
    pub fn stop_music(&mut self, fade_out: f32) {
        if self.music.take().is_some() {
            let fade = if fade_out.is_finite() { fade_out.max(0.0) } else { 0.0 };
            self.commands.push(MixCommand::StopMusic { fade_out: fade });
        }
    }

    /// Atualiza o ouvinte (posicao da camera + yaw).
    pub fn set_listener(&mut self, position: Vec3, yaw: i32) {
        if self.listener.position == position && self.listener.yaw == yaw {
            return;
        }
        self.listener = ListenerState { position, yaw };
        let yaw_rad = yaw.rem_euclid(65536) as f32 / 65536.0 * std::f32::consts::TAU;
        let forward = vec3(yaw_rad.cos(), -yaw_rad.sin(), 0.0);
        self.commands.push(MixCommand::Listener {
            position,
            forward,
            up: vec3(0.0, 0.0, 1.0),
        });
    }

    /// Troca o reverb (entrada/saida de zona).
    pub fn set_reverb(&mut self, preset: ReverbPreset) {
        if self.reverb != preset {
            self.reverb = preset;
            self.commands.push(MixCommand::Reverb { preset });
        }
    }

    /// Avanca o relogio do mixer, remove vozes terminadas e gera os comandos
    /// de atualizacao (ganho/pan por frame).
    pub fn tick(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.now += dt;
        let listener = self.listener;
        // Calcula comandos para as vozes vivas.
        let mut updates = Vec::new();
        let mut finished = Vec::new();
        for v in &mut self.voices {
            if v.finished(self.now) {
                finished.push(v.id);
                continue;
            }
            // Fade-out em andamento (stop com fade).
            if v.fade < 1.0 && v.duration.is_some() && !v.looping {
                // ja coberto por `finished`; mantem fade atual
            }
            let gain = v.final_gain(&self.volumes, listener.position);
            let pan = match &v.spatial {
                SpatialMode::Flat => 0.0,
                SpatialMode::Positional { position, .. } => {
                    stereo_pan(listener.position, listener.yaw, *position)
                }
            };
            updates.push(MixCommand::Update {
                voice_id: v.id,
                gain,
                pan,
            });
        }
        for id in finished {
            self.commands.push(MixCommand::Stop {
                voice_id: id,
                fade_out: 0.0,
            });
        }
        self.voices.retain(|v| !v.finished(self.now));
        self.commands.extend(updates);

        // Fade-in da musica + volume de categoria.
        if let Some(music) = &mut self.music {
            let elapsed = self.now - music.started_at;
            let target = self.volumes.gain(AudioCategory::Music);
            if music.fade_in > 0.0 && elapsed < music.fade_in {
                // A camada de audio faz o ramp; aqui so registramos o alvo.
            }
            music.gain = target;
        }
    }

    /// Consome os comandos gerados (a camada Web Audio executa).
    pub fn drain(&mut self) -> Vec<MixCommand> {
        std::mem::take(&mut self.commands)
    }

    /// Comandos pendentes (sem consumir).
    pub fn pending_commands(&self) -> &[MixCommand] {
        &self.commands
    }

    fn push_voice(&mut self, mut voice: Voice) {
        // Roubo de voz: se cheio, remove a de menor prioridade (mais antiga).
        if self.voices.len() >= self.max_voices {
            if let Some((idx, _)) = self
                .voices
                .iter()
                .enumerate()
                .min_by_key(|(i, v)| (v.priority, std::cmp::Reverse(*i)))
            {
                let stolen = self.voices.remove(idx);
                self.stolen_voices += 1;
                self.commands.push(MixCommand::Stop {
                    voice_id: stolen.id,
                    fade_out: 0.01,
                });
            }
            if self.voices.len() >= self.max_voices {
                // Ainda cheio: descarta a nova voz (nunca estoura o limite).
                return;
            }
        }
        let gain = voice.final_gain(&self.volumes, self.listener.position);
        let pan = match &voice.spatial {
            SpatialMode::Flat => 0.0,
            SpatialMode::Positional { position, .. } => {
                stereo_pan(self.listener.position, self.listener.yaw, *position)
            }
        };
        let playback_rate = match &voice.spatial {
            SpatialMode::Positional { pitch, .. } => {
                if pitch.is_finite() && *pitch > 0.0 {
                    *pitch
                } else {
                    1.0
                }
            }
            SpatialMode::Flat => 1.0,
        };
        self.commands.push(MixCommand::Play {
            voice_id: voice.id,
            asset: voice.asset.clone(),
            category: voice.category,
            when: self.now,
            gain,
            pan,
            looping: voice.looping,
            playback_rate,
        });
        self.played_voices += 1;
        voice.fade = 1.0;
        self.voices.push(voice);
    }

    /// Snapshot do estado (publicado em `globalThis.__POSTAL2_AUDIO__`).
    pub fn status(&self) -> MixerStatus {
        MixerStatus {
            voices: self.voices.len(),
            played: self.played_voices,
            stolen: self.stolen_voices,
            music: self.music.as_ref().map(|m| m.asset.clone()),
            reverb: self.reverb,
            master_gain: self.volumes.gain(AudioCategory::Sfx),
            muted: self.volumes.muted,
        }
    }
}

/// Resumo publicado para debug/testes de fumaca.
#[derive(Debug, Clone, PartialEq)]
pub struct MixerStatus {
    pub voices: usize,
    pub played: u64,
    pub stolen: u64,
    pub music: Option<String>,
    pub reverb: ReverbPreset,
    pub master_gain: f32,
    pub muted: bool,
}

/// Banco de sons decodificados (cache por caminho de asset).
#[derive(Debug, Clone, Default)]
pub struct SoundBank {
    entries: BTreeMap<String, SoundEntry>,
}

/// Entrada do banco: metadados + PCM opcional (o navegador guarda o
/// `AudioBuffer`; o host guarda `PcmBuffer` para testes).
#[derive(Debug, Clone, PartialEq)]
pub struct SoundEntry {
    pub path: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration: f32,
    /// `true` quando o payload precisa do `decodeAudioData` (Vorbis).
    pub needs_browser_decode: bool,
}

impl SoundBank {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, entry: SoundEntry) {
        let key = Self::key(&entry.path);
        self.entries.insert(key, entry);
    }

    /// Chave canonica de um asset: o `.uc` fala `Footsteps.Walk1`, o VFS diz
    /// `sounds/footstep.wav` e o UE2 troca `.` por `/`; tudo cai no mesmo
    /// namespace (`footsteps/walk1`).
    fn key(path: &str) -> String {
        path.trim()
            .replace('\\', "/")
            .replace('.', "/")
            .to_ascii_lowercase()
    }

    pub fn get(&self, path: &str) -> Option<&SoundEntry> {
        self.entries.get(&Self::key(path))
    }

    /// Versao mutavel (o navegador corrige a duracao apos o `decodeAudioData`).
    pub fn get_mut(&mut self, path: &str) -> Option<&mut SoundEntry> {
        self.entries.get_mut(&Self::key(path))
    }

    /// Caminhos ainda pendentes de `decodeAudioData` (Vorbis).
    pub fn pending_browser_decode(&self) -> Vec<String> {
        self.entries
            .values()
            .filter(|e| e.needs_browser_decode)
            .map(|e| e.path.clone())
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Duracao total carregada (segundos), para o HUD de debug.
    pub fn total_duration(&self) -> f32 {
        self.entries.values().map(|e| e.duration).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_gains_multiply_master() {
        let mut vols = CategoryVolumes::default();
        vols.master = 0.5;
        vols.sfx = 0.5;
        assert!((vols.gain(AudioCategory::Sfx) - 0.25).abs() < 1e-6);
        vols.muted = true;
        assert_eq!(vols.gain(AudioCategory::Sfx), 0.0);
        assert_eq!(vols.gain_db(AudioCategory::Music), -96.0);
    }

    #[test]
    fn ini_section_applies_percent_or_fraction() {
        let mut vols = CategoryVolumes::default();
        vols.apply_ini([
            ("MasterVolume", "50"),
            ("SFXVolume", "0.4"),
            ("MusicVolume", "0.25"),
            ("bMute", "True"),
        ]);
        assert!((vols.master - 0.5).abs() < 1e-6);
        assert!((vols.sfx - 0.4).abs() < 1e-6);
        assert!((vols.music - 0.25).abs() < 1e-6);
        assert!(vols.muted);
        vols.muted = false;
        assert!((vols.gain(AudioCategory::Sfx) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn distance_attenuation_matches_ue_falloff() {
        assert_eq!(distance_attenuation(0.0, 100.0), 1.0);
        assert_eq!(distance_attenuation(10.0, 100.0), 1.0); // dentro do near
        assert_eq!(distance_attenuation(100.0, 100.0), 0.0);
        assert_eq!(distance_attenuation(200.0, 100.0), 0.0);
        let mid = distance_attenuation(60.0, 100.0);
        assert!(mid > 0.0 && mid < 1.0);
        // Monotonica.
        let a = distance_attenuation(40.0, 100.0);
        let b = distance_attenuation(80.0, 100.0);
        assert!(a > b);
        // Radius invalido nao gera NaN.
        assert!(distance_attenuation(5.0, f32::NAN).is_finite());
    }

    #[test]
    fn stereo_pan_points_to_the_right_side() {
        let listener = [0.0, 0.0, 0.0];
        // yaw 0 olha +X; direita = -Y.
        let right = stereo_pan(listener, 0, [100.0, -100.0, 0.0]);
        let left = stereo_pan(listener, 0, [100.0, 100.0, 0.0]);
        assert!(right > 0.2, "right={right}");
        assert!(left < -0.2, "left={left}");
        // Em cima do ouvinte: centro.
        assert_eq!(stereo_pan(listener, 0, [0.0, 0.0, 0.0]), 0.0);
        // Atras do ouvinte: pan reduzido.
        let behind = stereo_pan(listener, 0, [-100.0, -100.0, 0.0]);
        assert!(behind.abs() <= right.abs());
    }

    #[test]
    fn reverb_presets_have_decay_and_zone_names() {
        assert_eq!(ReverbPreset::Off.decay_seconds(), 0.0);
        assert!(ReverbPreset::Hall.decay_seconds() > ReverbPreset::Room.decay_seconds());
        assert_eq!(ReverbPreset::from_zone_name("SkyZoneInfo"), ReverbPreset::Outdoor);
        assert_eq!(ReverbPreset::from_zone_name("SewerTunnel"), ReverbPreset::Cave);
        assert_eq!(ReverbPreset::from_zone_name("Bathroom"), ReverbPreset::SmallRoom);
        assert_eq!(ReverbPreset::from_zone_name(""), ReverbPreset::Off);
        assert_eq!(ReverbPreset::from_zone_name("LivingRoom"), ReverbPreset::Room);
    }

    #[test]
    fn play_emits_command_and_counts() {
        let mut mixer = Mixer::new();
        let id = mixer.play(
            "Footsteps.Walk1",
            AudioCategory::Sfx,
            SpatialMode::Positional {
                position: [100.0, 0.0, 0.0],
                radius: 500.0,
                volume: 1.0,
                pitch: 1.0,
                occluded: false,
            },
        );
        assert!(id > 0);
        let cmds = mixer.drain();
        assert_eq!(cmds.len(), 1);
        match &cmds[0] {
            MixCommand::Play { asset, gain, .. } => {
                assert_eq!(asset, "Footsteps.Walk1");
                assert!(*gain > 0.0);
            }
            other => panic!("esperava Play, veio {other:?}"),
        }
        let status = mixer.status();
        assert_eq!(status.voices, 1);
        assert_eq!(status.played, 1);
    }

    #[test]
    fn non_looping_voices_end_and_emit_stop() {
        let mut mixer = Mixer::new();
        let id = mixer.play("Shot", AudioCategory::Sfx, SpatialMode::Flat);
        mixer.set_voice_duration(id, 0.2);
        mixer.drain();
        mixer.tick(0.1);
        assert_eq!(mixer.voices().len(), 1);
        mixer.tick(0.2);
        assert!(mixer.voices().is_empty(), "deveria ter terminado");
        assert!(mixer
            .drain()
            .iter()
            .any(|c| matches!(c, MixCommand::Stop { .. })));
    }

    #[test]
    fn looping_voices_persist() {
        let mut mixer = Mixer::new();
        mixer.play_looping(
            "Ambient.Hum",
            AudioCategory::Sfx,
            SpatialMode::Positional {
                position: [0.0, 0.0, 0.0],
                radius: 200.0,
                volume: 0.5,
                pitch: 1.0,
                occluded: false,
            },
        );
        for _ in 0..100 {
            mixer.tick(0.1);
        }
        assert_eq!(mixer.voices().len(), 1);
    }

    #[test]
    fn voice_limit_steals_lowest_priority() {
        let mut mixer = Mixer::new();
        mixer.set_max_voices(3);
        for i in 0..3 {
            mixer.play(format!("S{i}"), AudioCategory::Sfx, SpatialMode::Flat);
        }
        assert_eq!(mixer.voices().len(), 3);
        mixer.drain();
        mixer.play("S3", AudioCategory::Sfx, SpatialMode::Flat);
        assert_eq!(mixer.voices().len(), 3, "nunca passa do limite");
        assert_eq!(mixer.stolen_voices, 1);
        assert!(mixer
            .drain()
            .iter()
            .any(|c| matches!(c, MixCommand::Stop { .. })));
    }

    #[test]
    fn music_plays_loops_and_stops_with_fade() {
        let mut mixer = Mixer::new();
        mixer.play_music("Music.Monday", true, 0.5);
        assert_eq!(mixer.music_asset(), Some("Music.Monday"));
        let cmds = mixer.drain();
        assert!(matches!(cmds[0], MixCommand::Music { looping: true, .. }));
        // Mesma musica nao reinicia.
        mixer.play_music("Music.Monday", true, 0.5);
        assert!(mixer.drain().is_empty());
        mixer.stop_music(1.0);
        assert_eq!(mixer.music_asset(), None);
        assert!(matches!(
            mixer.drain()[0],
            MixCommand::StopMusic { fade_out: 1.0 }
        ));
    }

    #[test]
    fn listener_updates_and_positional_gain_tracks_distance() {
        let mut mixer = Mixer::new();
        mixer.set_listener([0.0, 0.0, 0.0], 0);
        let near = mixer.play(
            "Near",
            AudioCategory::Sfx,
            SpatialMode::Positional {
                position: [50.0, 0.0, 0.0],
                radius: 500.0,
                volume: 1.0,
                pitch: 1.0,
                occluded: false,
            },
        );
        let far = mixer.play(
            "Far",
            AudioCategory::Sfx,
            SpatialMode::Positional {
                position: [400.0, 0.0, 0.0],
                radius: 500.0,
                volume: 1.0,
                pitch: 1.0,
                occluded: false,
            },
        );
        let listener = mixer.listener().position;
        let vn = mixer.voices().iter().find(|v| v.id == near).unwrap();
        let vf = mixer.voices().iter().find(|v| v.id == far).unwrap();
        assert!(
            vn.final_gain(&mixer.volumes, listener) > vf.final_gain(&mixer.volumes, listener)
        );
        // Mover o ouvinte atualiza o pan.
        mixer.set_listener([0.0, 0.0, 0.0], 16384);
        mixer.drain();
        mixer.tick(0.016);
        assert!(mixer
            .drain()
            .iter()
            .any(|c| matches!(c, MixCommand::Update { .. })));
    }

    #[test]
    fn reverb_change_emits_command_only_once() {
        let mut mixer = Mixer::new();
        mixer.set_reverb(ReverbPreset::Hall);
        let cmds = mixer.drain();
        assert_eq!(cmds, vec![MixCommand::Reverb { preset: ReverbPreset::Hall }]);
        mixer.set_reverb(ReverbPreset::Hall);
        assert!(mixer.drain().is_empty());
    }

    #[test]
    fn sound_bank_is_case_insensitive() {
        let mut bank = SoundBank::new();
        bank.insert(SoundEntry {
            path: "Sounds/Footstep1.wav".to_string(),
            sample_rate: 22050,
            channels: 1,
            duration: 0.4,
            needs_browser_decode: false,
        });
        assert!(bank.get("sounds/footstep1.wav").is_some());
        assert!(bank.get("SOUNDS/FOOTSTEP1.WAV").is_some());
        assert_eq!(bank.len(), 1);
        assert!((bank.total_duration() - 0.4).abs() < 1e-6);
    }

    #[test]
    fn zero_dt_tick_is_noop() {
        let mut mixer = Mixer::new();
        mixer.play("A", AudioCategory::Sfx, SpatialMode::Flat);
        mixer.drain();
        mixer.tick(0.0);
        mixer.tick(f32::NAN);
        assert!(mixer.drain().is_empty());
        assert_eq!(mixer.voices().len(), 1);
    }
}
