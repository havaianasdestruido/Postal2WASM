//! Backend Web Audio API + `AudioWorklet` (Fase 07, `wasm32`).
//!
//! Este modulo e a unica parte do audio que fala com o navegador:
//!
//! ```text
//!  AudioContext
//!   ├── masterGain ─┬─ musicGain  ← MusicTrack (loop, fade)
//!   │               ├─ sfxGain    ┐
//!   │               ├─ voiceGain  ├─ panner + gain por voz; SFX/voz/ambiente
//!   │               ├─ ambientGain┘  tambem enviam para o convolver da zona
//!   │               └─ uiGain
//!   └── AudioWorkletNode("postal2-mixer")  ← medidor de pico (paralelo)
//! ```
//!
//! O `AudioWorklet` roda o processor JS registrado em [`WORKLET_SOURCE`]: ele
//! apenas mede o pico de cada bloco e publica em `globalThis.__POSTAL2_AUDIO__`
//! (custo zero quando nao ha `?debug`). Toda a decisao de mixagem vem do
//! [`crate::audio::AudioEngine`] (Rust puro, testado no host).
//!
//! Nada aqui e obrigatorio para o jogo rodar: sem `AudioContext` (navegador
//! antigo, autoplay bloqueado) o runtime continua mudo e registra o motivo.

#![cfg(target_arch = "wasm32")]
// `AudioBufferSourceNode::stop` e marcado como deprecated no web-sys mas nao
// tem substituto equivalente no 0.3.107.
#![allow(deprecated)]

use std::collections::HashMap;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioNode, ConvolverNode, GainNode,
    PannerNode,
};

use crate::audio::decode::DecodedAudio;
use crate::audio::{AudioCategory, AudioEngine, MixSnapshot};

/// Codigo do `AudioWorkletProcessor` registrado em `audioWorklet.addModule`.
///
/// Ele nao processa o audio (o grafo principal faz isso); mede o pico de cada
/// bloco de entrada e publica em `globalThis.__POSTAL2_AUDIO__` a cada ~10
/// blocos, o que permite ao teste de fumaca provar que ha sinal nao nulo.
pub const WORKLET_SOURCE: &str = r#"
class Postal2MixerProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.frames = 0;
    this.peak = 0;
    this.port.onmessage = (e) => {
      if (e.data && e.data.type === 'reset') { this.peak = 0; this.frames = 0; }
    };
  }
  process(inputs) {
    const input = inputs[0] || [];
    let peak = 0;
    for (let ch = 0; ch < input.length; ch++) {
      const data = input[ch];
      for (let i = 0; i < data.length; i++) {
        const v = data[i] < 0 ? -data[i] : data[i];
        if (v > peak) peak = v;
      }
    }
    if (peak > this.peak) this.peak = peak;
    this.frames++;
    if (this.frames >= 10) {
      globalThis.__POSTAL2_AUDIO__ = {
        peak: this.peak,
        frames: this.frames,
        sampleRate: sampleRate,
      };
      this.frames = 0;
      this.peak = 0;
    }
    return true;
  }
}
registerProcessor('postal2-mixer', Postal2MixerProcessor);
"#;

struct ActiveVoice {
    source: Option<AudioBufferSourceNode>,
    gain: GainNode,
    panner: PannerNode,
}

struct ActiveMusic {
    asset: String,
    source: Option<AudioBufferSourceNode>,
    gain: GainNode,
}

/// Estado do backend Web Audio.
pub struct WebAudioBackend {
    ctx: AudioContext,
    master: GainNode,
    category_gains: HashMap<AudioCategory, GainNode>,
    reverb: GainNode,
    convolver: ConvolverNode,
    voices: HashMap<u64, ActiveVoice>,
    /// Buffers prontos por asset (o mesmo som pode tocar varias vezes).
    buffers: HashMap<String, AudioBuffer>,
    /// Payloads crus aguardando `decodeAudioData`.
    pending: HashMap<String, Vec<u8>>,
    music: Option<ActiveMusic>,
    /// Assets que falharam ao decodificar (nao tentamos de novo).
    failed: HashMap<String, String>,
    /// Diagnostico legivel (`"ok"`, `"audio-worklet-indisponivel"`, ...).
    pub status: String,
    worklet_ready: bool,
    pub decoded_count: u64,
    pub played_count: u64,
    reverb_decay: f32,
}

impl WebAudioBackend {
    /// Cria o `AudioContext` e o grafo de mixagem.
    ///
    /// `Err(msg)` = Web Audio indisponivel ou autoplay bloqueado; o app segue
    /// sem som (o jogo nunca depende do audio para funcionar).
    pub fn new(sample_rate: Option<f32>) -> Result<Self, String> {
        let ctx = match sample_rate {
            Some(rate) if rate.is_finite() && rate > 8000.0 => {
                let opts = web_sys::AudioContextOptions::new();
                opts.set_sample_rate(rate);
                AudioContext::new_with_context_options(&opts)
            }
            _ => AudioContext::new(),
        }
        .map_err(|e| format!("AudioContext indisponivel: {e:?}"))?;

        let master = ctx
            .create_gain()
            .map_err(|e| format!("createGain(master): {e:?}"))?;
        master.gain().set_value(1.0);
        master
            .connect_with_audio_node(&ctx.destination())
            .map_err(|e| format!("connect destination: {e:?}"))?;

        let convolver = ctx
            .create_convolver()
            .map_err(|e| format!("createConvolver: {e:?}"))?;
        let reverb = ctx
            .create_gain()
            .map_err(|e| format!("createGain(reverb): {e:?}"))?;
        reverb.gain().set_value(0.08);
        reverb
            .connect_with_audio_node(&convolver)
            .map_err(|e| format!("connect reverb: {e:?}"))?;
        convolver
            .connect_with_audio_node(&master)
            .map_err(|e| format!("connect convolver: {e:?}"))?;

        let mut category_gains = HashMap::new();
        for cat in AudioCategory::ALL {
            let g = ctx
                .create_gain()
                .map_err(|e| format!("createGain({cat:?}): {e:?}"))?;
            g.gain().set_value(1.0);
            g.connect_with_audio_node(&master)
                .map_err(|e| format!("connect {cat:?}: {e:?}"))?;
            category_gains.insert(cat, g);
        }

        let mut backend = Self {
            ctx,
            master,
            category_gains,
            reverb,
            convolver,
            voices: HashMap::new(),
            buffers: HashMap::new(),
            pending: HashMap::new(),
            music: None,
            failed: HashMap::new(),
            status: "ok".to_string(),
            worklet_ready: false,
            decoded_count: 0,
            played_count: 0,
            reverb_decay: 0.0,
        };
        backend.setup_worklet();
        backend.set_reverb(&crate::audio::ReverbSettings::default());
        Ok(backend)
    }

    /// Contexto subjacente (para `resume()` no primeiro gesto).
    pub fn context(&self) -> &AudioContext {
        &self.ctx
    }

    /// Taxa de amostragem efetiva do dispositivo.
    pub fn sample_rate(&self) -> f32 {
        self.ctx.sample_rate()
    }

    /// Estado do `AudioContext` (`"running"`, `"suspended"`, `"closed"`).
    pub fn state(&self) -> &'static str {
        let state = self.ctx.state();
        if state == web_sys::AudioContextState::Running {
            "running"
        } else if state == web_sys::AudioContextState::Suspended {
            "suspended"
        } else {
            "closed"
        }
    }

    /// `true` quando o contexto esta rodando e produz som.
    pub fn is_running(&self) -> bool {
        self.state() == "running"
    }

    /// Registra o `AudioWorklet` a partir de um Blob (assincrono; falha nao e
    /// fatal).
    fn setup_worklet(&mut self) {
        let Ok(worklet) = self.ctx.audio_worklet() else {
            self.status = "audio-worklet-indisponivel".to_string();
            return;
        };
        let parts = js_sys::Array::new();
        parts.push(&JsValue::from_str(WORKLET_SOURCE));
        let Ok(blob) = web_sys::Blob::new_with_str_sequence(parts.as_ref()) else {
            self.status = "blob-falhou".to_string();
            return;
        };
        let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
            self.status = "blob-url-falhou".to_string();
            return;
        };
        // `AudioWorklet::addModule` nao e exposto pelo `web-sys` 0.3.107;
        // chamamos o metodo via `Reflect` (o objeto existe e o metodo e
        // padrao da API desde 2020).
        let Some(add_module) = js_sys::Reflect::get(
            worklet.as_ref(),
            &JsValue::from_str("addModule"),
        )
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        else {
            self.status = "audio-worklet-sem-addmodule".to_string();
            let _ = web_sys::Url::revoke_object_url(&url);
            return;
        };
        let result = add_module.call1(worklet.as_ref(), &JsValue::from_str(&url));
        let url_cleanup = url.clone();
        let on_ok = Closure::<dyn FnMut(JsValue)>::new(move |_: JsValue| {
            let _ = web_sys::Url::revoke_object_url(&url_cleanup);
        });
        let on_err = Closure::<dyn FnMut(JsValue)>::new(|e: JsValue| {
            web_sys::console::warn_1(&JsValue::from_str(&format!(
                "postal2: AudioWorklet.addModule falhou: {e:?} (audio segue sem medidor)"
            )));
        });
        if let Ok(promise) = result {
            if let Ok(promise) = promise.dyn_into::<js_sys::Promise>() {
                let _ = promise.then2(&on_ok, &on_err);
            }
        }
        on_ok.forget();
        on_err.forget();
    }

    /// Cria o `AudioWorkletNode` do medidor (idempotente).
    pub fn try_create_worklet_node(&mut self) -> bool {
        if self.worklet_ready {
            return true;
        }
        // O no so existe se `addModule` tiver sido concluido; a chamada e
        // sincrona aqui porque o modulo e registrado no boot.
        match web_sys::AudioWorkletNode::new(&self.ctx, "postal2-mixer") {
            Ok(node) => {
                // Tap do master para um somatorio com ganho zero no destino:
                // o worklet "processa" sem alterar o audio audivel.
                let _ = self.master.connect_with_audio_node(&node);
                if let Ok(sink) = self.ctx.create_gain() {
                    sink.gain().set_value(0.0);
                    let _ = node.connect_with_audio_node(&sink);
                    let _ = sink.connect_with_audio_node(&self.ctx.destination());
                }
                self.worklet_ready = true;
                true
            }
            Err(e) => {
                self.status = format!("worklet-node: {e:?}");
                false
            }
        }
    }

    /// Aplica volumes por categoria (chamado apos mudanca de opcoes).
    pub fn apply_settings(&self, settings: &crate::audio::MixerSettings) {
        for cat in AudioCategory::ALL {
            if let Some(g) = self.category_gains.get(&cat) {
                g.gain()
                    .set_value(settings.effective_gain(cat).clamp(0.0, 1.0));
            }
        }
        self.master.gain().set_value(settings.master());
    }

    /// Atualiza o convolver para o reverb da zona.
    ///
    /// Gera um impulso sintetico (ruido com decaimento exponencial) do tamanho
    /// do `decay_time`; trocar o buffer do convolver e caro, entao so acontece
    /// quando o decay muda perceptivelmente.
    pub fn set_reverb(&mut self, reverb: &crate::audio::ReverbSettings) {
        self.reverb.gain().set_value(reverb.wet.clamp(0.0, 1.0));
        let decay = reverb.decay_time.clamp(0.05, 8.0);
        if (decay - self.reverb_decay).abs() < 0.05 && self.reverb_decay > 0.0 {
            return;
        }
        self.reverb_decay = decay;
        let rate = self.ctx.sample_rate().max(8000.0);
        let frames = (decay * rate) as u32;
        let Ok(buffer) = self.ctx.create_buffer(2, frames, rate) else {
            return;
        };
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / 8_388_608.0 - 1.0
        };
        for ch in 0..2 {
            let mut data = vec![0.0f32; frames as usize];
            for (i, s) in data.iter_mut().enumerate() {
                let t = i as f32 / frames.max(1) as f32;
                *s = next() * (1.0 - t).powf(2.5) * 0.4;
            }
            let _ = buffer.copy_to_channel(&mut data, ch as i32);
        }
        self.convolver.set_buffer(Some(&buffer));
        self.convolver.set_normalize(true);
    }

    /// Registra um buffer decodificado para um asset.
    pub fn store_buffer(&mut self, asset: &str, buffer: AudioBuffer) {
        self.decoded_count += 1;
        self.buffers.insert(asset.to_string(), buffer);
    }

    /// Guarda o payload comprimido para `decodeAudioData` (feito pelo app,
    /// que tem o loop assincrono) ou converte PCM direto.
    pub fn load_decoded(&mut self, asset: &str, decoded: &DecodedAudio) -> bool {
        match decoded {
            DecodedAudio::Encoded { bytes, .. } => {
                self.pending.insert(asset.to_string(), bytes.clone());
                false
            }
            DecodedAudio::Pcm { .. } => match self.pcm_buffer(decoded) {
                Ok(buffer) => {
                    self.store_buffer(asset, buffer);
                    true
                }
                Err(e) => {
                    self.fail(asset, e);
                    false
                }
            },
        }
    }

    /// Cria um `AudioBuffer` a partir de PCM intercalado.
    pub fn pcm_buffer(&self, decoded: &DecodedAudio) -> Result<AudioBuffer, String> {
        let DecodedAudio::Pcm {
            sample_rate,
            channels,
            samples,
        } = decoded
        else {
            return Err("nao e PCM".to_string());
        };
        let ch = (*channels).max(1) as u32;
        let frames = samples.len() / ch as usize;
        if frames == 0 {
            return Err("PCM vazio".to_string());
        }
        let buffer = self
            .ctx
            .create_buffer(ch, frames as u32, *sample_rate as f32)
            .map_err(|e| format!("create_buffer: {e:?}"))?;
        let mut plane = vec![0.0f32; frames];
        for c in 0..ch {
            for (i, slot) in plane.iter_mut().enumerate() {
                *slot = samples[i * ch as usize + c as usize];
            }
            buffer
                .copy_to_channel(&mut plane, c as i32)
                .map_err(|e| format!("copy_to_channel: {e:?}"))?;
        }
        Ok(buffer)
    }

    /// Cria a cadeia de uma voz: `source -> gain -> panner -> categoria(+reverb)`.
    ///
    /// A voz tambem e registrada no [`AudioEngine`] (que decide ganho/pan no
    /// `mix_step`); se o buffer ainda nao estiver pronto ela fica registrada e
    /// toca quando o asset terminar de decodificar.
    pub fn play_voice(
        &mut self,
        engine: &mut AudioEngine,
        voice: crate::audio::Voice,
    ) -> Option<u64> {
        let category = voice.category;
        let asset = voice.asset.clone();
        let id = engine.play(voice.clone())?;
        self.played_count += 1;

        let Some(buffer) = self.buffers.get(&asset).cloned() else {
            // Asset ainda nao decodificado (ou 2D sem buffer): o `mix_step`
            // continua reportando a voz como "solicitada" e tentamos tocar no
            // proximo frame.
            return Some(id);
        };

        let Ok(source) = self.ctx.create_buffer_source() else {
            return Some(id);
        };
        source.set_buffer(Some(&buffer));
        if voice.looping {
            source.set_loop(true);
        }
        let Ok(gain) = self.ctx.create_gain() else {
            return Some(id);
        };
        gain.gain().set_value(0.0);
        let Ok(panner) = self.panner_for(&voice) else {
            return Some(id);
        };
        let _ = source.connect_with_audio_node(&gain);
        let _ = gain.connect_with_audio_node(&panner);
        if let Some(cat) = self.category_gains.get(&category) {
            let _ = panner.connect_with_audio_node(cat);
            if category.is_positional() {
                let _ = panner.connect_with_audio_node(&self.reverb);
            }
        }
        let _ = source.start();
        self.voices.insert(
            id,
            ActiveVoice {
                source: Some(source),
                gain,
                panner,
            },
        );
        Some(id)
    }

    fn panner_for(&self, voice: &crate::audio::Voice) -> Result<PannerNode, JsValue> {
        let panner = self.ctx.create_panner()?;
        panner.set_panning_model(web_sys::PanningModelType::Hrtf);
        // O UE2 usa atenuacao logaritmica; `inverse` e a equivalente 1/r.
        panner.set_distance_model(web_sys::DistanceModelType::Inverse);
        panner.set_ref_distance((voice.radius.max(1.0) * 0.25) as f64);
        panner.set_max_distance((voice.radius.max(1.0) * 4.0) as f64);
        panner.set_rolloff_factor(1.0);
        panner.set_position(
            voice.position[0] as f64,
            voice.position[1] as f64,
            voice.position[2] as f64,
        );
        Ok(panner)
    }

    /// Atualiza posicao/orientacao do listener (camera).
    pub fn set_listener(&self, listener: &crate::audio::Listener) {
        let l = self.ctx.listener();
        l.set_position(
            listener.position[0] as f64,
            listener.position[1] as f64,
            listener.position[2] as f64,
        );
        l.set_orientation(
            listener.forward[0] as f64,
            listener.forward[1] as f64,
            listener.forward[2] as f64,
            0.0,
            0.0,
            1.0,
        );
    }

    /// Aplica o snapshot do [`AudioEngine`] nos `AudioParam`s.
    ///
    /// `set_target_at_time` suaviza a transicao (evita clique quando uma voz
    /// termina ou o volume muda).
    pub fn apply_snapshot(&mut self, snapshot: &MixSnapshot, engine: &AudioEngine) {
        let now = self.ctx.current_time();
        for vm in &snapshot.voices {
            if let Some(v) = self.voices.get(&vm.id) {
                v.gain.gain().set_target_at_time(vm.gain, now, 0.02);
                // A posicao 3D ja foi definida em `panner_for`; o ganho do panner e
        // controlado pelo grafo (nao por `AudioParam`) para evitar dopppler.
        let _ = &v.panner;
            }
        }
        // Remove vozes que o engine ja liberou.
        let live: std::collections::HashSet<u64> =
            engine.voices().iter().map(|v| v.id).collect();
        let dead: Vec<u64> = self
            .voices
            .keys()
            .copied()
            .filter(|id| !live.contains(id))
            .collect();
        for id in dead {
            if let Some(v) = self.voices.remove(&id) {
                if let Some(src) = v.source {
                    let _ = src.stop();
                }
                let _ = v.gain.disconnect();
                let _ = v.panner.disconnect();
            }
        }
        self.apply_settings(&engine.settings);
    }

    /// Toca/atualiza a musica (`Music`/`.ogg`) conforme o snapshot.
    pub fn apply_music(&mut self, snapshot: &MixSnapshot) {
        match &snapshot.music {
            Some(mix) => {
                let needs_new = self
                    .music
                    .as_ref()
                    .map(|m| m.asset != mix.asset)
                    .unwrap_or(true);
                if needs_new {
                    if let Some(mut old) = self.music.take() {
                        if let Some(src) = old.source.take() {
                            let _ = src.stop();
                        }
                        let _ = old.gain.disconnect();
                    }
                    let (Ok(source), Ok(gain)) =
                        (self.ctx.create_buffer_source(), self.ctx.create_gain())
                    else {
                        return;
                    };
                    if let Some(buffer) = self.buffers.get(&mix.asset) {
                        source.set_buffer(Some(buffer));
                    }
                    source.set_loop(true);
                    gain.gain().set_value(0.0);
                    let _ = source.connect_with_audio_node(&gain);
                    let _ = gain.connect_with_audio_node(&self.master);
                    let _ = source.start();
                    self.music = Some(ActiveMusic {
                        asset: mix.asset.clone(),
                        source: Some(source),
                        gain,
                    });
                }
                if let Some(m) = &self.music {
                    let now = self.ctx.current_time();
                    m.gain
                        .gain()
                        .set_target_at_time(mix.gain.clamp(0.0, 1.0), now, 0.05);
                }
            }
            None => {
                if let Some(mut old) = self.music.take() {
                    if let Some(src) = old.source.take() {
                        let _ = src.stop();
                    }
                    let _ = old.gain.disconnect();
                }
            }
        }
    }

    /// Retoma o contexto (chamado no primeiro gesto; autoplay policy).
    pub fn resume(&self) {
        if self.state() == "suspended" {
            let _ = self.ctx.resume();
        }
    }

    /// Pausa o contexto (aba oculta).
    pub fn suspend(&self) {
        let _ = self.ctx.suspend();
    }

    /// Marca um payload comprimido como decodificado.
    pub fn finish_decode(&mut self, asset: &str, buffer: AudioBuffer) {
        self.pending.remove(asset);
        self.store_buffer(asset, buffer);
    }

    /// Marca um asset como falho (payload corrompido).
    pub fn fail(&mut self, asset: &str, reason: impl Into<String>) -> String {
        let r = reason.into();
        self.failed.insert(asset.to_string(), r.clone());
        r
    }

    /// `true` quando o asset ja falhou antes (nao tentamos de novo).
    pub fn has_failed(&self, asset: &str) -> bool {
        self.failed.contains_key(asset)
    }

    /// Numero de buffers prontos.
    pub fn ready_buffers(&self) -> usize {
        self.buffers.len()
    }

    /// Assets aguardando `decodeAudioData` (o app drena essa fila).
    pub fn pending_assets(&self) -> Vec<String> {
        self.pending.keys().cloned().collect()
    }

    /// Payload de um asset pendente (para `decodeAudioData`).
    pub fn take_pending(&mut self, asset: &str) -> Option<Vec<u8>> {
        self.pending.remove(asset)
    }

    /// `true` quando o `AudioWorklet` foi criado (medidor de pico ativo).
    pub fn worklet_ready(&self) -> bool {
        self.worklet_ready
    }

    /// Desliga tudo (troca de mapa / saida).
    pub fn shutdown(&mut self) {
        for (_, mut v) in self.voices.drain() {
            if let Some(src) = v.source.take() {
                let _ = src.stop();
            }
            let _ = v.gain.disconnect();
            let _ = v.panner.disconnect();
        }
        if let Some(mut m) = self.music.take() {
            if let Some(src) = m.source.take() {
                let _ = src.stop();
            }
            let _ = m.gain.disconnect();
        }
        self.pending.clear();
        self.buffers.clear();
        let _ = self.ctx.close();
    }
}

/// Converte um `AudioNode` generico (util para inspecao em testes).
pub fn as_audio_node(node: &GainNode) -> &AudioNode {
    node.as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worklet_source_registers_the_expected_processor() {
        assert!(WORKLET_SOURCE.contains("registerProcessor('postal2-mixer'"));
        assert!(WORKLET_SOURCE.contains("__POSTAL2_AUDIO__"));
        assert!(WORKLET_SOURCE.contains("extends AudioWorkletProcessor"));
        assert!(WORKLET_SOURCE.contains("return true"));
    }

    #[test]
    fn pending_mime_uses_the_file_extension() {
        assert_eq!(WebAudioBackend::pending_mime("a.ogg"), "audio/ogg");
        assert_eq!(WebAudioBackend::pending_mime("b.mp3"), "audio/mpeg");
        assert_eq!(
            WebAudioBackend::pending_mime("c.wav"),
            "application/octet-stream"
        );
    }
}

impl WebAudioBackend {
    /// MIME sugerido para um asset pendente.
    pub fn pending_mime(asset: &str) -> &'static str {
        if asset.ends_with(".ogg") {
            "audio/ogg"
        } else if asset.ends_with(".mp3") {
            "audio/mpeg"
        } else {
            "application/octet-stream"
        }
    }
}
