//! Camada Web Audio (`wasm32`) do mixer da Fase 07.
//!
//! Grafo montado no `AudioContext`:
//!
//! ```text
//! AudioBufferSourceNode ─► GainNode ─► StereoPannerNode ─┐
//!                                                        ├─► bus por categoria ─► master ─► AudioWorkletNode ─► destination
//! (musica) ─► GainNode ─► ConvolverNode (reverb da zona) ┘                                     (limitador/dither)
//! ```
//!
//! * **Categorias** (SFX/Voz/Musica/UI) sao buses `GainNode` ligados ao
//!   master — o [`Mixer`] decide o ganho de cada voz e o volume por categoria.
//! * **3D posicional:** `StereoPannerNode` com o pan calculado por
//!   [`super::mixer::stereo_pan`] e atenuação por `SoundRadius`
//!   ([`super::mixer::distance_attenuation`]); opcionalmente usa `PannerNode`
//!   HRTF quando `bHrtf` esta ligado no INI.
//! * **Reverb por zona:** `ConvolverNode` alimentado por uma resposta ao
//!   impulso sintetizada no proprio runtime (decay do
//!   [`ReverbPreset`]) — sem asset externo.
//! * **AudioWorklet:** o modulo `audio_worklet.js` (servido pelo deploy) faz
//!   um limitador com clipping suave e medicao de pico (RMS) publicada em
//!   `globalThis.__POSTAL2_AUDIO__.peak`. Se o navegador nao suportar
//!   `AudioWorklet`, o master liga direto no destination.
//!
//! O contexto so nasce no **primeiro gesto** (autoplay policy): [`WebAudio`]
//! e criado no boot, mas `resume()` e chamado em `pointerdown`/`keydown`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioScheduledSourceNode,
    ConvolverNode, GainNode, StereoPannerNode,
};

use super::mixer::{AudioCategory, CategoryVolumes, MixCommand, Mixer, ReverbPreset};

/// Apelido para o resultado das chamadas `web-sys` (todas caem em `JsValue`).
type Wr<T> = Result<T, JsValue>;

/// Id reservado da voz de musica (o `Mixer` numera as vozes a partir de 1).
const MUSIC_VOICE_ID: u32 = 0;

/// Politica de espacializacao (INI `[Audio] bHrtf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanningMode {
    /// `StereoPannerNode` (barato, recomendado para 60 fps).
    Stereo,
    /// `PannerNode` com HRTF (mais caro, melhor localizacao vertical).
    Hrtf,
}

/// Configuracao do subsistema Web Audio.
#[derive(Debug, Clone, PartialEq)]
pub struct WebAudioConfig {
    pub volumes: CategoryVolumes,
    pub panning: PanningMode,
    /// Fator de atenuação (escala das distancias UE2 -> metros Web Audio).
    pub distance_scale: f32,
    /// Liga o limitador do `AudioWorklet` (fallback: sem worklet).
    pub use_worklet: bool,
    /// Caminho do modulo do worklet no site.
    pub worklet_url: String,
    /// Frequencia de amostragem pedida (`None` = do dispositivo).
    pub sample_rate: Option<f32>,
}

impl Default for WebAudioConfig {
    fn default() -> Self {
        Self {
            volumes: CategoryVolumes::default(),
            panning: PanningMode::Stereo,
            distance_scale: 0.01,
            use_worklet: true,
            worklet_url: "./audio_worklet.js".to_string(),
            sample_rate: None,
        }
    }
}

/// Uma voz tocando no grafo Web Audio.
struct LiveVoice {
    source: AudioBufferSourceNode,
    gain: GainNode,
    panner: StereoPannerNode,
    /// Ganho atual (evita escrever no `AudioParam` sem mudanca).
    gain_value: f32,
    pan_value: f32,
}

impl LiveVoice {
    fn stop(&self) {
        let _ = AudioScheduledSourceNode::stop(&self.source);
        // Desconecta tudo para o GC do navegador liberar os nos.
        let _ = self.gain.disconnect();
        let _ = self.panner.disconnect();
        let _ = self.source.disconnect();
    }
}

/// Subsystema de audio do navegador (dono do `AudioContext` e dos nos fixos).
pub struct WebAudio {
    ctx: AudioContext,
    master: GainNode,
    buses: BTreeMap<AudioCategory, GainNode>,
    /// Buffer de silencio de 1 amostra (fallback quando o asset nao decodificou).
    silent: Option<AudioBuffer>,
    /// Buffers decodificados por caminho (`Mixer` usa o caminho como chave).
    buffers: BTreeMap<String, AudioBuffer>,
    /// Bytes crus dos assets de audio achados no site (VFS), decodificados sob
    /// demanda pelo `decodeAudioData`.
    raw: BTreeMap<String, Vec<u8>>,
    voices: BTreeMap<u32, LiveVoice>,
    /// Convolver + ganho de envio de reverb.
    convolver: Option<ConvolverNode>,
    reverb_send: Option<GainNode>,
    /// Worklet do limitador (quando disponivel).
    worklet: Option<web_sys::AudioWorkletNode>,
    config: WebAudioConfig,
    /// `true` depois do primeiro `resume()` bem-sucedido (gesto do usuario).
    started: bool,
    /// `addModule` do worklet em andamento.
    worklet_loading: bool,
    /// `addModule` ja resolveu (o no pode ser criado).
    worklet_ready: bool,
    pub decode_failures: u64,
    pub decoded: u64,
}

impl WebAudio {
    /// Cria o `AudioContext` e o grafo fixo (buses, reverb, worklet).
    ///
    /// Pode falhar quando o navegador bloqueia a criacao do contexto (raro) —
    /// o runtime continua sem audio.
    pub fn new(config: WebAudioConfig) -> Wr<Self> {
        let ctx = AudioContext::new()?;
        let master = ctx.create_gain()?;
        master.gain().set_value(config.volumes.clamped().master);
        // Buses por categoria.
        let mut buses = BTreeMap::new();
        for cat in [
            AudioCategory::Sfx,
            AudioCategory::Voice,
            AudioCategory::Music,
            AudioCategory::UI,
        ] {
            let bus = ctx.create_gain()?;
            bus.gain().set_value(config.volumes.clamped().gain(cat));
            bus.connect_with_audio_node(&master)?;
            buses.insert(cat, bus);
        }
        // Reverb: convolver ligado a um ganho de envio e ao master.
        let convolver = ctx.create_convolver().ok();
        let reverb_send = ctx.create_gain().ok();
        if let (Some(conv), Some(send)) = (&convolver, &reverb_send) {
            let _ = conv.connect_with_audio_node(&master);
            let _ = send.connect_with_audio_node(conv);
            send.gain().set_value(0.0);
        }
        // Master -> (worklet) -> destination. O modulo do worklet e carregado
        // no primeiro gesto (`load_worklet`); enquanto isso o master vai
        // direto para o destination, entao o audio nunca fica mudo.
        let _ = master.connect_with_audio_node(&ctx.destination());
        let silent = ctx.create_buffer(1, 1, ctx.sample_rate()).ok();
        Ok(Self {
            ctx,
            master,
            buses,
            silent,
            buffers: BTreeMap::new(),
            raw: BTreeMap::new(),
            voices: BTreeMap::new(),
            convolver,
            reverb_send,
            worklet: None,
            config,
            started: false,
            worklet_loading: false,
            worklet_ready: false,
            decode_failures: 0,
            decoded: 0,
        })
    }

    pub fn sample_rate(&self) -> f32 {
        self.ctx.sample_rate()
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn state(&self) -> AudioContextState {
        self.ctx.state()
    }

    /// Retoma o contexto (precisa de gesto do usuario na maioria dos browsers).
    ///
    /// `handle` e o `Rc` do proprio grafo: o `addModule` do worklet e
    /// resolvido por uma tarefa assincrona que atualiza esse `Rc`.
    pub fn resume(&mut self, handle: std::rc::Rc<std::cell::RefCell<WebAudio>>) {
        if self.started && self.ctx.state() == AudioContextState::Running {
            return;
        }
        if let Ok(promise) = self.ctx.resume() {
            let _ = promise;
            self.started = true;
            self.load_worklet(handle);
        }
    }

    /// Suspende o audio (aba oculta/pausa do menu).
    pub fn suspend(&mut self) {
        let _ = self.ctx.suspend();
    }

    /// Carrega o modulo do `AudioWorklet` (limitador) e religa o master.
    ///
    /// Chamado no primeiro gesto (autoplay). O `addModule` e assincrono: o
    /// `Promise` e guardado no `Rc<RefCell<..>>` do grafo (nao do `State`), e
    /// [`WebAudio::tick_worklet`] cria o no quando ele resolver.
    pub fn load_worklet(&mut self, handle: std::rc::Rc<std::cell::RefCell<WebAudio>>) {
        if self.worklet.is_some() || self.worklet_loading {
            return;
        }
        if !self.config.use_worklet {
            return;
        }
        let Ok(worklet) = self.ctx.audio_worklet() else {
            return;
        };
        let Ok(promise) = worklet.add_module(&self.config.worklet_url) else {
            return;
        };
        self.worklet_loading = true;
        // Resolve fora do borrow do `State` (o grafo mora no `handle`).
        wasm_bindgen_futures::spawn_local(async move {
            let done = wasm_bindgen_futures::JsFuture::from(promise).await.is_ok();
            if let Ok(mut web) = handle.try_borrow_mut() {
                web.worklet_loading = false;
                web.worklet_ready = done;
            }
        });
    }

    /// Cria o no do limitador quando o modulo do worklet terminou de carregar.
    ///
    /// Chamado por frame; e idempotente e cai para o caminho direto
    /// (master -> destination) se o modulo nao existir.
    pub fn tick_worklet(&mut self) {
        if !self.worklet_ready || self.worklet.is_some() {
            return;
        }
        let Ok(node) = web_sys::AudioWorkletNode::new(&self.ctx, "p2-limiter") else {
            // Modulo recusado (ex.: navegador sem suporte): fica no direto.
            self.worklet_ready = false;
            return;
        };
        let was_connected = self.master.connect_with_audio_node(&node).is_ok()
            && node.connect_with_audio_node(&self.ctx.destination()).is_ok();
        if was_connected {
            // So desconecta o caminho direto depois de religar com sucesso.
            let _ = self.master.disconnect();
            self.worklet = Some(node);
        } else {
            let _ = self.master.connect_with_audio_node(&self.ctx.destination());
            self.worklet_ready = false;
        }
    }

    /// Aplica os volumes por categoria aos buses.
    pub fn set_volumes(&mut self, volumes: &CategoryVolumes) {
        self.config.volumes = volumes.clamped();
        let v = self.config.volumes;
        self.master.gain().set_value(if v.muted { 0.0 } else { v.master });
        for (cat, bus) in &self.buses {
            bus.gain().set_value(v.gain(*cat));
        }
    }

    /// Registra um asset de audio cru (vindo do site/VFS) para decodificar.
    pub fn register_raw(&mut self, path: &str, bytes: Vec<u8>) {
        self.raw.insert(normalize_asset(path), bytes);
    }

    /// Inicia o `decodeAudioData` de um asset (devolve o `Promise`).
    ///
    /// O chamador faz o `await` **fora** do borrow do estado do jogo: o
    /// `AudioContext` ja devolve o `Promise` de forma sincrona, entao o loop
    /// pode aguardar sem segurar o `RefCell`.
    pub fn begin_decode(&mut self, _path: &str, bytes: Vec<u8>) -> Option<js_sys::Promise> {
        let array = js_sys::Uint8Array::new_from_slice(&bytes);
        match self.ctx.decode_audio_data(&array.buffer()) {
            Ok(p) => Some(p),
            Err(_) => {
                self.decode_failures += 1;
                None
            }
        }
    }

    /// Conclui a decodificacao de um asset (chamado com o resultado do
    /// `Promise` de [`WebAudio::begin_decode`]). Devolve a duracao em segundos.
    pub fn finish_decode(&mut self, path: &str, value: Result<JsValue, JsValue>) -> Option<f32> {
        match value {
            Ok(value) => match value.dyn_into::<AudioBuffer>() {
                Ok(buffer) => {
                    let duration = buffer.duration() as f32;
                    self.buffers.insert(normalize_asset(path), buffer);
                    self.decoded += 1;
                    Some(duration)
                }
                Err(_) => {
                    self.decode_failures += 1;
                    None
                }
            },
            Err(_) => {
                self.decode_failures += 1;
                None
            }
        }
    }

    /// `true` quando o asset ja tem `AudioBuffer` decodificado.
    pub fn has_buffer(&self, path: &str) -> bool {
        self.buffers.contains_key(&normalize_asset(path))
    }

    pub fn buffer_count(&self) -> usize {
        self.buffers.len()
    }

    /// Duração de um buffer decodificado (0 se ausente).
    pub fn buffer_duration(&self, path: &str) -> f32 {
        self.buffers
            .get(&normalize_asset(path))
            .map(|b| b.duration() as f32)
            .unwrap_or(0.0)
    }

    /// Duracoes dos buffers decodificados (para o `GetSoundDuration`).
    pub fn durations(&self) -> Vec<(String, f32)> {
        self.buffers
            .iter()
            .map(|(k, b)| (k.clone(), b.duration() as f32))
            .collect()
    }

    /// Vozes vivas no grafo (HUD/smoke).
    pub fn live_voice_count(&self) -> usize {
        self.voices.len()
    }

    /// `true` quando o limitador do `AudioWorklet` esta ativo.
    pub fn has_worklet(&self) -> bool {
        self.worklet.is_some()
    }

    /// Toca um asset 2D/3D com ganho e pan ja calculados pelo [`Mixer`].
    pub fn play_buffer(
        &mut self,
        voice_id: u32,
        path: &str,
        category: AudioCategory,
        gain: f32,
        pan: f32,
        looping: bool,
        playback_rate: f32,
    ) -> Wr<bool> {
        let key = normalize_asset(path);
        let buffer = match self.buffers.get(&key).cloned() {
            Some(b) => b,
            None => match self.silent.clone() {
                Some(b) => b,
                None => return Ok(false),
            },
        };
        let source = self.ctx.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.set_loop(looping);
        // `SoundPitch`/64 vira `playbackRate` (0.25..4x para nao "chiar").
        let rate = if playback_rate.is_finite() {
            smooth_param(playback_rate).clamp(0.25, 4.0)
        } else {
            1.0
        };
        source.playback_rate().set_value(rate);
        let gain_node = self.ctx.create_gain()?;
        gain_node.gain().set_value(gain.max(0.0));
        let panner = self.ctx.create_stereo_panner()?;
        panner.pan().set_value(pan.clamp(-1.0, 1.0));
        source.connect_with_audio_node(&gain_node)?;
        gain_node.connect_with_audio_node(&panner)?;
        let bus = self
            .buses
            .get(&category)
            .ok_or_else(|| JsValue::from_str("bus de categoria ausente"))?;
        panner.connect_with_audio_node(bus)?;
        if let Some(send) = &self.reverb_send {
            let _ = panner.connect_with_audio_node(send);
        }
        AudioScheduledSourceNode::start(&source)?;
        // Uma nova voz com o mesmo id substitui a antiga (ex.: troca de
        // musica): para a anterior para nao deixar fonte orfa tocando.
        if self.voices.contains_key(&voice_id) {
            self.stop_voice(voice_id, 0.0);
        }
        self.voices.insert(
            voice_id,
            LiveVoice {
                source,
                gain: gain_node,
                panner,
                gain_value: gain,
                pan_value: pan,
            },
        );
        Ok(true)
    }

    /// Atualiza ganho/pan de uma voz viva (chamado a cada `tick`).
    ///
    /// O `Mixer` recalcula o ganho de varios atores por frame; o
    /// `AudioParam::set_value` agendado nao entra em pânico, mas e caro — por
    /// isso pulamos valores iguais (dentro de 1e-3).
    pub fn update_voice(&mut self, voice_id: u32, gain: f32, pan: f32) {
        let Some(v) = self.voices.get_mut(&voice_id) else {
            return;
        };
        let gain = smooth_param(gain.max(0.0));
        let pan = smooth_param(pan.clamp(-1.0, 1.0));
        if (v.gain_value - gain).abs() > 1e-3 {
            v.gain.gain().set_value(gain);
            v.gain_value = gain;
        }
        if (v.pan_value - pan).abs() > 1e-3 {
            v.panner.pan().set_value(pan);
            v.pan_value = pan;
        }
    }

    /// Para uma voz (com fade curto via `linearRampToValueAtTime`).
    pub fn stop_voice(&mut self, voice_id: u32, fade_out: f32) {
        if let Some(voice) = self.voices.remove(&voice_id) {
            let now = self.ctx.current_time();
            let fade = if fade_out.is_finite() && fade_out > 0.0 {
                fade_out.min(2.0)
            } else {
                0.0
            };
            if fade > 0.0 {
                let param = voice.gain.gain();
                let end = now + fade as f64;
                // `cancelScheduledValues(start_time)` + rampa linear ate 0:
                // a voz some sem "clique" e o no e parado no fim do fade.
                let _ = param.cancel_scheduled_values(now);
                let _ = param.set_value_at_time(voice.gain_value.max(0.0), now);
                let _ = param.linear_ramp_to_value_at_time(0.0, end);
                // O `source` se auto-desliga no fim da rampa; os nos ficam
                // ligados ao bus ate la (desconectar agora cortaria o fade).
                let _ = AudioScheduledSourceNode::stop_with_when(&voice.source, end);
            } else {
                voice.stop();
            }
        }
    }

    /// Troca o preset de reverb (gera a resposta ao impulso sintetica).
    pub fn set_reverb(&mut self, preset: ReverbPreset) {
        let Some(conv) = &self.convolver else {
            return;
        };
        let send_gain = preset.wet_gain();
        if let Some(send) = &self.reverb_send {
            send.gain().set_value(send_gain);
        }
        if let Some(ir) = synth_impulse_response(&self.ctx, preset) {
            conv.set_buffer(Some(&ir));
        }
        conv.set_normalize(true);
    }

    /// Executa os comandos do [`Mixer`] no grafo Web Audio.
    pub fn apply_commands(&mut self, commands: &[MixCommand]) {
        for cmd in commands {
            match cmd {
                MixCommand::Play {
                    voice_id,
                    asset,
                    category,
                    gain,
                    pan,
                    looping,
                    playback_rate,
                    ..
                } => {
                    // O ganho/pan ja vem corrigido pelo `Mixer` (categoria x
                    // atenuação); a categoria aqui escolhe o bus de mixagem.
                    let _ = self.play_buffer(
                        *voice_id,
                        asset,
                        *category,
                        *gain,
                        *pan,
                        *looping,
                        *playback_rate,
                    );
                }
                MixCommand::Update {
                    voice_id,
                    gain,
                    pan,
                } => self.update_voice(*voice_id, *gain, *pan),
                MixCommand::Stop {
                    voice_id,
                    fade_out,
                } => self.stop_voice(*voice_id, *fade_out),
                MixCommand::Reverb { preset } => self.set_reverb(*preset),
                MixCommand::Music {
                    asset,
                    gain,
                    looping,
                    fade_in,
                } => {
                    // Musica usa o mesmo caminho de voz (loop + bus de musica),
                    // com fade-in linear quando o INI/mapa pede.
                    let target = smooth_param((*gain).max(0.0));
                    let ok = self.play_buffer(
                        MUSIC_VOICE_ID,
                        asset,
                        AudioCategory::Music,
                        target,
                        0.0,
                        *looping,
                        1.0,
                    );
                    if ok.is_ok() && *fade_in > 0.0 && fade_in.is_finite() {
                        if let Some(voice) = self.voices.get(&MUSIC_VOICE_ID) {
                            let now = self.ctx.current_time();
                            let param = voice.gain.gain();
                            let _ = param.set_value_at_time(0.0, now);
                            let _ = param.linear_ramp_to_value_at_time(
                                target,
                                now + (*fade_in).min(10.0) as f64,
                            );
                        }
                    }
                }
                MixCommand::StopMusic { fade_out } => {
                    self.stop_voice(MUSIC_VOICE_ID, *fade_out)
                }
                MixCommand::Listener { .. } => {
                    // O `Mixer` ja resolve pan/atenuação em CPU; nada a fazer
                    // (com HRTF a posicao seria escrita no `listener`).
                }
            }
        }
    }

    /// Limpa vozes (troca de mapa/pausa).
    pub fn stop_all_voices(&mut self) {
        let ids: Vec<u32> = self.voices.keys().copied().collect();
        for id in ids {
            self.stop_voice(id, 0.0);
        }
    }

    /// Publica `globalThis.__POSTAL2_AUDIO__` (debug/smoke test).
    pub fn publish_status(&self, mixer: &Mixer) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), &value);
        };
        set("state", JsValue::from_str(state_name(self.ctx.state())));
        set("sampleRate", JsValue::from_f64(self.ctx.sample_rate() as f64));
        set("voices", JsValue::from(mixer.voices().len() as u32));
        set("buffers", JsValue::from(self.buffers.len() as u32));
        set("liveVoices", JsValue::from(self.voices.len() as u32));
        set("decoded", JsValue::from(self.decoded as u32));
        set("decodeFailures", JsValue::from(self.decode_failures as u32));
        set("worklet", JsValue::from_bool(self.worklet.is_some()));
        set("started", JsValue::from_bool(self.started));
        set(
            "music",
            mixer
                .music_asset()
                .map(JsValue::from_str)
                .unwrap_or(JsValue::NULL),
        );
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_AUDIO__"),
            &obj,
        );
    }

    /// Gancho de teste: desliga o contexto (fim de vida do runtime).
    pub fn close(&mut self) {
        self.stop_all_voices();
        let _ = self.ctx.close();
    }
}

/// Valor valido para um `AudioParam` (`set_value` ignora NaN/Inf).
fn smooth_param(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

fn state_name(state: AudioContextState) -> &'static str {
    match state {
        AudioContextState::Running => "running",
        AudioContextState::Suspended => "suspended",
        AudioContextState::Closed => "closed",
        _ => "unknown",
    }
}

fn normalize_asset(path: &str) -> String {
    path.trim().replace('\\', "/").to_ascii_lowercase()
}

/// Sintetiza uma resposta ao impulso (ruido com decay) para o `ConvolverNode`.
///
/// Nao precisa de asset externo: o decay e o "tamanho" do ambiente vem do
/// [`ReverbPreset`]; o ruido e determinístico para evitar variacao entre
/// boots (debug reproduzivel).
fn synth_impulse_response(ctx: &AudioContext, preset: ReverbPreset) -> Option<AudioBuffer> {
    let decay = preset.decay_seconds();
    if decay <= 0.0 {
        return None;
    }
    let sample_rate = ctx.sample_rate().max(8000.0);
    let frames = ((decay * sample_rate) as u32).clamp(64, 1 << 20);
    let buffer = ctx.create_buffer(2, frames, sample_rate).ok()?;
    let mut seed = 0x2545_F491u32;
    for ch in 0..2u32 {
        let mut data = Vec::with_capacity(frames as usize);
        for i in 0..frames {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0;
            let t = i as f32 / frames as f32;
            let env = (1.0 - t).powf(2.2);
            data.push(noise * env * 0.6);
        }
        let _ = buffer.copy_to_channel(&data, ch as i32);
    }
    Some(buffer)
}

thread_local! {
    /// Handle do grafo Web Audio **sem** o estado do jogo: guardar o
    /// `WebAudio` aqui (e nao no `Rc<RefCell<State>>`) deixa os `Promise` de
    /// `decodeAudioData` rodarem com o `State` solto.
    static ACTIVE: RefCell<Option<Rc<RefCell<WebAudio>>>> = const { RefCell::new(None) };
}

/// Instala o subsistema Web Audio no thread do runtime.
pub fn install(audio: WebAudio) -> std::rc::Rc<std::cell::RefCell<WebAudio>> {
    let rc = Rc::new(RefCell::new(audio));
    ACTIVE.with(|slot| *slot.borrow_mut() = Some(rc.clone()));
    rc
}

/// Handle instalado (clone do `Rc`), se houver.
pub fn handle() -> Option<std::rc::Rc<std::cell::RefCell<WebAudio>>> {
    ACTIVE.with(|slot| slot.borrow().clone())
}

/// Remove/limpa o subsistema (testes e desligamento).
pub fn uninstall() {
    ACTIVE.with(|slot| {
        if let Some(audio) = slot.borrow_mut().take() {
            if let Ok(mut a) = audio.try_borrow_mut() {
                a.close();
            }
        }
    });
}

/// Executa `f` com o subsistema, se instalado.
///
/// **Nunca** chame isto de dentro de um `await`: use [`handle`] para soltar o
/// `RefCell` antes de aguardar um `Promise`.
pub fn with_audio<R>(f: impl FnOnce(&mut WebAudio) -> R) -> Option<R> {
    let rc = handle()?;
    let mut guard = rc.try_borrow_mut().ok()?;
    Some(f(&mut guard))
}

/// `true` quando o audio esta instalado.
pub fn is_installed() -> bool {
    ACTIVE.with(|slot| slot.borrow().is_some())
}
