//! Backend Web Audio da Phase 07 (`wasm32` only).
//!
//! Implementa o modelo de [`super`] com Web Audio API:
//!
//! ```text
//! source -> [panner 3D] -> gain -> categoria -> master -> [limiter worklet] -> destination
//!    |                                                    ^
//!    +--> wet gain --> convolver (reverb da zona) --------+
//! ```
//!
//! * **Decodificacao**: `AudioContext.decodeAudioData` decodifica nativamente
//!   Ogg Vorbis (`.ogg`) e WAV — os sons `.uax` do jogo chegam aqui como bytes
//!   extraidos do pacote; os da demo vem do [`super::synth`].
//! * **3D posicional**: `PannerNode` (HRTF + modelo inverso de distancia).
//! * **Reverb por zona**: `ConvolverNode` com impulso sintetizado
//!   ([`super::synth::reverb_impulse`]) — o `wet` troca com a zona do mapa.
//! * **Mix por categoria**: um `GainNode` por categoria (SFX/Voz/Musica/UI)
//!   sobre o master.
//! * **AudioWorklet**: limiter (soft clip) num worklet carregado de um Blob
//!   URL; se o navegador recusar, o master liga direto no destino.
//! * **Musica**: source com `loop=true` no bus de Musica.
//!
//! O `AudioContext` so roda depois de um gesto do usuario — o app chama
//! [`WebAudio::resume`] no primeiro clique/tecla.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioWorkletNode, Blob, BlobPropertyBag,
    ConvolverNode, DistanceModel, GainNode, PannerNode, PanningModel, Url, Window,
};

use super::{AudioCategory, AudioMix, Listener, ReverbProfile, SoundRequest, SpatialParams};

/// Codigo do worklet limiter (soft clip no master).
const LIMITER_WORKLET_JS: &str = r#"
class P2Limiter extends AudioWorkletProcessor {
  process(inputs, outputs) {
    const input = inputs[0];
    const output = outputs[0];
    for (let ch = 0; ch < output.length; ch++) {
      const inCh = input && input.length > ch ? input[ch] : (input && input[0]) || null;
      const outCh = output[ch];
      for (let i = 0; i < outCh.length; i++) {
        const x = inCh ? inCh[i] : 0;
        outCh[i] = Math.tanh(x * 1.2);
      }
    }
    return true;
  }
}
registerProcessor('p2-limiter', P2Limiter);
"#;

/// Backend de audio Web Audio.
pub struct WebAudio {
    ctx: AudioContext,
    master: GainNode,
    categories: Vec<GainNode>,
    convolver: ConvolverNode,
    reverb_gain: GainNode,
    limiter: RefCell<Option<AudioWorkletNode>>,
    buffers: RefCell<HashMap<String, AudioBuffer>>,
    music_source: RefCell<Option<AudioBufferSourceNode>>,
    sources_started: Cell<u32>,
    worklet_ready: Cell<bool>,
}

impl WebAudio {
    /// `true` se o navegador tem `AudioContext`.
    pub fn is_supported() -> bool {
        let global = js_sys::global();
        js_sys::Reflect::get(&global, &JsValue::from_str("AudioContext"))
            .map(|v| v.is_function())
            .unwrap_or(false)
    }

    /// Cria o contexto e o grafo de mixagem. Retorna `None` se nao suportar.
    pub fn new() -> Option<Self> {
        if !Self::is_supported() {
            return None;
        }
        let ctx = AudioContext::new().ok()?;
        let master = ctx.create_gain().ok()?;
        master.gain().set_value(1.0);
        // Master vai direto no destino por padrao; o worklet entra depois.
        let _ = master.connect_with_audio_node(ctx.destination().unchecked_ref());

        let mut categories = Vec::with_capacity(AudioCategory::ALL.len());
        for cat in AudioCategory::ALL {
            let g = ctx.create_gain().ok()?;
            g.gain().set_value(1.0);
            let _ = g.connect_with_audio_node(master.unchecked_ref());
            categories.push(g);
        }

        // Reverb: convolver alimentado por um bus proprio.
        let convolver = ctx.create_convolver().ok()?;
        let reverb_gain = ctx.create_gain().ok()?;
        reverb_gain.gain().set_value(0.5);
        let _ = convolver.connect_with_audio_node(reverb_gain.unchecked_ref());
        let _ = reverb_gain.connect_with_audio_node(master.unchecked_ref());

        Some(Self {
            ctx,
            master,
            categories,
            convolver,
            reverb_gain,
            limiter: RefCell::new(None),
            buffers: RefCell::new(HashMap::new()),
            music_source: RefCell::new(None),
            sources_started: Cell::new(0),
            worklet_ready: Cell::new(false),
        })
    }

    pub fn context(&self) -> &AudioContext {
        &self.ctx
    }

    /// Estado do contexto como texto (`Running`, `Suspended`...).
    pub fn state(&self) -> String {
        format!("{:?}", self.ctx.state())
    }

    /// Retoma o contexto (precisa de gesto do usuario).
    pub async fn resume(&self) -> bool {
        match wasm_bindgen_futures::JsFuture::from(self.ctx.resume()).await {
            Ok(_) => true,
            Err(e) => {
                web_sys::console::warn_1(&format!("[Postal2WASM] audio resume: {e:?}").into());
                false
            }
        }
    }

    /// Instala o worklet limiter entre master e destino (best effort).
    pub async fn install_limiter(&self) {
        let seq = js_sys::Array::new();
        seq.push(&JsValue::from_str(LIMITER_WORKLET_JS));
        let mut opts = BlobPropertyBag::new();
        opts.type_("application/javascript");
        let blob = match Blob::new_with_str_sequence_and_options(&seq, &opts) {
            Ok(b) => b,
            Err(_) => return,
        };
        let url = match Url::create_object_url_with_blob(&blob) {
            Ok(u) => u,
            Err(_) => return,
        };
        let worklet = self.ctx.audio_worklet();
        let added = wasm_bindgen_futures::JsFuture::from(worklet.add_module(&url)).await;
        let _ = Url::revoke_object_url(&url);
        if added.is_err() {
            return;
        }
        if let Ok(node) = AudioWorkletNode::new(&self.ctx, "p2-limiter") {
            // Re-liga: master -> limiter -> destination.
            let _ = self.master.disconnect();
            let _ = self.master.connect_with_audio_node(node.unchecked_ref());
            let _ = node.connect_with_audio_node(self.ctx.destination().unchecked_ref());
            *self.limiter.borrow_mut() = Some(node);
            self.worklet_ready.set(true);
        }
    }

    pub fn worklet_ready(&self) -> bool {
        self.worklet_ready.get()
    }

    /// Aplica o mix (volumes por categoria + mute).
    pub fn set_mix(&self, mix: &AudioMix) {
        self.master.gain().set_value(mix.gain(AudioCategory::Master));
        for cat in AudioCategory::ALL {
            if cat == AudioCategory::Master {
                continue;
            }
            if let Some(g) = self.categories.get(cat as usize) {
                g.gain().set_value(mix.gain(cat));
            }
        }
    }

    /// Atualiza o listener (posicao/orientacao da camera).
    pub fn set_listener(&self, listener: &Listener) {
        let l = self.ctx.listener();
        l.set_position(
            listener.position[0],
            listener.position[1],
            listener.position[2],
        );
        l.set_orientation(
            listener.forward[0],
            listener.forward[1],
            listener.forward[2],
            listener.up[0],
            listener.up[1],
            listener.up[2],
        );
    }

    /// Decodifica bytes (`.ogg`/`.wav`) em `AudioBuffer` via navegador.
    pub async fn decode(&self, bytes: &[u8]) -> Option<AudioBuffer> {
        let arr = js_sys::Uint8Array::from(bytes);
        let promise = self.ctx.decode_audio_data(&arr.buffer());
        match wasm_bindgen_futures::JsFuture::from(promise).await {
            Ok(v) => v.dyn_into::<AudioBuffer>().ok(),
            Err(e) => {
                web_sys::console::warn_1(
                    &format!("[Postal2WASM] decodeAudioData falhou: {e:?}").into(),
                );
                None
            }
        }
    }

    /// Decodifica e cacheia um som pelo nome.
    pub async fn decode_into_cache(&self, name: &str, bytes: &[u8]) -> bool {
        if let Some(buf) = self.decode(bytes).await {
            self.buffers.borrow_mut().insert(name.to_string(), buf);
            true
        } else {
            false
        }
    }

    /// Baixa um asset de audio do proprio site (`.ogg`/`.wav`) e decodifica.
    pub async fn load_url(&self, window: &Window, url: &str, cache_name: &str) -> bool {
        let promise = window.fetch_with_str(url);
        let Ok(resp) = wasm_bindgen_futures::JsFuture::from(promise).await else {
            return false;
        };
        let Ok(resp) = resp.dyn_into::<web_sys::Response>() else {
            return false;
        };
        if !resp.ok() {
            return false;
        }
        let Ok(buf) = wasm_bindgen_futures::JsFuture::from(resp.array_buffer()).await else {
            return false;
        };
        let Ok(buf) = buf.dyn_into::<js_sys::ArrayBuffer>() else {
            return false;
        };
        let bytes = js_sys::Uint8Array::new(&buf).to_vec();
        self.decode_into_cache(cache_name, &bytes).await
    }

    pub fn get_buffer(&self, name: &str) -> Option<AudioBuffer> {
        self.buffers.borrow().get(name).cloned()
    }

    pub fn has_buffer(&self, name: &str) -> bool {
        self.buffers.borrow().contains_key(name)
    }

    pub fn cached_count(&self) -> usize {
        self.buffers.borrow().len()
    }

    /// Quantidade de fontes iniciadas (metrica).
    pub fn sources_started(&self) -> u32 {
        self.sources_started.get()
    }

    /// Troca o impulso do convolver pela zona (reverb por zona).
    pub async fn set_reverb(&self, profile: &ReverbProfile, impulse_wav: &[u8]) -> bool {
        let Some(ir) = self.decode(impulse_wav).await else {
            return false;
        };
        self.convolver.set_buffer(Some(&ir));
        self.reverb_gain.gain().set_value(profile.wet);
        true
    }

    fn category_node(&self, cat: AudioCategory) -> Option<&GainNode> {
        if cat == AudioCategory::Master {
            Some(&self.master)
        } else {
            self.categories.get(cat as usize)
        }
    }

    /// Toca um [`SoundRequest`]. Retorna `false` se o buffer nao esta em cache.
    ///
    /// O volume por categoria vive no no do bus (ver [`WebAudio::set_mix`]);
    /// aqui o ganho do som e volume * atenuacao 3D.
    pub fn play(
        &self,
        req: &SoundRequest,
        listener: &Listener,
        spatial: &SpatialParams,
        zone: &ReverbProfile,
    ) -> bool {
        let Some(buffer) = self.get_buffer(&req.name) else {
            return false;
        };
        let mix = AudioMix::default();
        let (gain, _pan) = req.resolve(&mix, listener, spatial);
        if gain <= 0.0 {
            return false;
        }
        let Ok(source) = self.ctx.create_buffer_source() else {
            return false;
        };
        source.set_buffer(Some(&buffer));
        source.set_loop(req.loop_);
        source.playback_rate().set_value(req.effective_pitch());

        let Ok(gain_node) = self.ctx.create_gain() else {
            return false;
        };
        gain_node.gain().set_value(gain);

        if let Some(pos) = req.position {
            // 3D posicional: panner HRTF entre a fonte e o ganho.
            match self.ctx.create_panner() {
                Ok(panner) => {
                    panner.set_panning_model(PanningModel::Hrtf);
                    panner.set_distance_model(DistanceModel::Inverse);
                    panner.set_ref_distance(spatial.min_distance as f64);
                    panner.set_max_distance(spatial.max_distance as f64);
                    panner.set_rolloff_factor(spatial.rolloff as f64);
                    panner.set_position(pos[0], pos[1], pos[2]);
                    let _ = source.connect_with_audio_node(panner.unchecked_ref());
                    let _ = panner.connect_with_audio_node(gain_node.unchecked_ref());
                }
                Err(_) => {
                    let _ = source.connect_with_audio_node(gain_node.unchecked_ref());
                }
            }
        } else {
            let _ = source.connect_with_audio_node(gain_node.unchecked_ref());
        }

        // Seco -> bus da categoria.
        if let Some(cat_node) = self.category_node(req.category) {
            let _ = gain_node.connect_with_audio_node(cat_node.unchecked_ref());
        }
        // Molhado -> convolver (reverb da zona; sai depois do ganho, entao
        // fontes longe tambem mandam menos reverb).
        let wet = req.total_reverb_send(zone);
        if wet > 0.0 {
            if let Ok(wet_gain) = self.ctx.create_gain() {
                wet_gain.gain().set_value(wet * gain);
                let _ = gain_node.connect_with_audio_node(wet_gain.unchecked_ref());
                let _ = wet_gain.connect_with_audio_node(self.convolver.unchecked_ref());
            }
        }

        if source.start().is_ok() {
            self.sources_started.set(self.sources_started.get() + 1);
            true
        } else {
            false
        }
    }

    /// Toca musica em loop no bus de Musica (substitui a anterior).
    pub fn play_music(&self, name: &str, volume: f32) -> bool {
        self.stop_music();
        let Some(buffer) = self.get_buffer(name) else {
            return false;
        };
        let Ok(source) = self.ctx.create_buffer_source() else {
            return false;
        };
        source.set_buffer(Some(&buffer));
        source.set_loop(true);
        let Ok(gain_node) = self.ctx.create_gain() else {
            return false;
        };
        gain_node.gain().set_value(volume.clamp(0.0, 1.0));
        let _ = source.connect_with_audio_node(gain_node.unchecked_ref());
        if let Some(cat_node) = self.category_node(AudioCategory::Music) {
            let _ = gain_node.connect_with_audio_node(cat_node.unchecked_ref());
        }
        // Musica manda um pouco no reverb da zona.
        if let Ok(wet_gain) = self.ctx.create_gain() {
            wet_gain.gain().set_value(0.15 * volume);
            let _ = source.connect_with_audio_node(wet_gain.unchecked_ref());
            let _ = wet_gain.connect_with_audio_node(self.convolver.unchecked_ref());
        }
        if source.start().is_ok() {
            self.sources_started.set(self.sources_started.get() + 1);
            *self.music_source.borrow_mut() = Some(source);
            true
        } else {
            false
        }
    }

    pub fn stop_music(&self) {
        if let Some(src) = self.music_source.borrow_mut().take() {
            let _ = src.stop();
            let _ = src.disconnect();
        }
    }

    pub fn music_playing(&self) -> bool {
        self.music_source.borrow().is_some()
    }
}
