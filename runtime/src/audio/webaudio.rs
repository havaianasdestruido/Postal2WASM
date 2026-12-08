//! Backend Web Audio API + `AudioWorklet` para `wasm32` (ADR-007: sem `SharedArrayBuffer`,
//! comunicacao via `MessagePort.postMessage`).
//!
//! Arquitetura em duas camadas complementares:
//! 1. **Caminho primario (`AudioWorkletNode`):** registra um `AudioWorkletProcessor` via `Blob` URL
//!    (`audio_ctx.audio_worklet()?.add_module(&blob_url)`). O processador roda no thread dedicado de
//!    audio da Web Audio API com 0 inputs e 1 output estereo (`outputChannelCount: [2]`), executando
//!    mixagem posicional 3D UE2, low-pass de oclusao/distancia, reverb Schroeder de zona, musica em
//!    loop com crossfade e ganhos de categoria (`SFX` / `Voice` / `Music`).
//! 2. **Fallback transparente de nos nativos Web Audio + decoder `.ogg` Vorbis comprimido:**
//!    Enquanto `addModule(...)` resolve (ou caso o navegador bloqueie `blob:` em `AudioWorklet`),
//!    usa `AudioBufferSourceNode` + `PannerNode` + `ConvolverNode` + barramentos `GainNode` por
//!    categoria. Alem disso, quando um `.ogg` Vorbis comprimido real e carregado, chama
//!    `BaseAudioContext::decode_audio_data` e transfere o PCM decodificado para o `AudioWorklet`!

#![allow(deprecated)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioNode,
    AudioWorkletNode, AudioWorkletNodeOptions, BaseAudioContext, Blob, BlobPropertyBag,
    ConvolverNode, DistanceModelType, GainNode, MessagePort, PannerNode, PanningModelType, Url,
};

use super::mixer::{AudioMixConfig, BackendAudioCmd, SoundCategory};
use super::spatial::{ListenerPose, ZoneReverbPreset};
use super::uax::DecodedSound;

/// Codigo-fonte JS do `AudioWorkletProcessor` (registrado via `Blob` `application/javascript`).
/// Segue exatamente a mesma matematica UE2 de `audio/spatial.rs` e `audio/mixer.rs`.
pub const WORKLET_PROCESSOR_JS: &str = r#"
class Postal2MixerProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.bank = new Map();
    this.voices = [];
    this.music = [];
    this.listener = { pos: [0, 0, 64], fwd: [1, 0, 0], right: [0, -1, 0], up: [0, 0, 1] };
    this.cfg = { master: 1.0, sfx: 0.85, voice: 0.95, music: 0.55, use3d: true, eax: true, revStereo: false, muted: false };
    this.reverb = this._makeReverb(sampleRate);
    this.port.onmessage = (ev) => this._onMsg(ev.data);
  }

  _makeComb(len) {
    return { buf: new Float32Array(Math.max(16, len | 0)), idx: 0, fb: 0.76, damp: 0.28, store: 0.0 };
  }
  _makeAp(len) {
    return { buf: new Float32Array(Math.max(8, len | 0)), idx: 0, fb: 0.5 };
  }
  _makeReverb(sr) {
    const s = Math.max(8000, sr) / 44100.0;
    return {
      wet: 0.28,
      cl: [this._makeComb(1116 * s), this._makeComb(1188 * s), this._makeComb(1277 * s), this._makeComb(1356 * s)],
      cr: [this._makeComb((1116 + 23) * s), this._makeComb((1188 + 23) * s), this._makeComb((1277 + 23) * s), this._makeComb((1356 + 23) * s)],
      al: [this._makeAp(556 * s), this._makeAp(441 * s)],
      ar: [this._makeAp((556 + 23) * s), this._makeAp((441 + 23) * s)],
    };
  }
  _stepComb(c, x) {
    const out = c.buf[c.idx];
    c.store = out * (1.0 - c.damp) + c.store * c.damp;
    c.buf[c.idx] = x + c.store * c.fb;
    c.idx = (c.idx + 1) % c.buf.length;
    return out;
  }
  _stepAp(a, x) {
    const bo = a.buf[a.idx];
    const out = -x + bo;
    a.buf[a.idx] = x + bo * a.fb;
    a.idx = (a.idx + 1) % a.buf.length;
    return out;
  }

  _onMsg(m) {
    if (!m || !m.t) return;
    switch (m.t) {
      case 'bank': {
        this.bank.set(m.key, { sr: m.sr || sampleRate, ch: m.ch || 1, l: m.l, r: m.r || m.l });
        break;
      }
      case 'voice': {
        if (this.voices.length >= 32) this.voices.shift();
        this.voices.push({
          h: m.h, key: m.key, cat: m.cat, vol: m.vol, pitch: m.pitch,
          rad: m.rad, att: m.att, loop: m.loop, pos: m.pos, occ: m.occ,
          cur: 0.0, lpl: 0.0, lpr: 0.0
        });
        break;
      }
      case 'stop_voice': {
        this.voices = this.voices.filter((v) => v.h !== m.h);
        break;
      }
      case 'music': {
        this.music.push({
          h: m.h, key: m.key, vol: m.vol, cur: 0.0,
          fade: m.fadeIn > 0.001 ? 0.0 : 1.0,
          target: 1.0,
          rate: m.fadeIn > 0.001 ? 1.0 / m.fadeIn : 1000.0,
          ls: m.ls || 0, le: m.le || 0, stop: false
        });
        break;
      }
      case 'stop_music': {
        if (m.fadeOut <= 0.001) {
          this.music = this.music.filter((x) => x.h !== m.h);
        } else {
          for (const x of this.music) {
            if (x.h === m.h) { x.target = 0.0; x.rate = 1.0 / m.fadeOut; x.stop = true; }
          }
        }
        break;
      }
      case 'stop_all_music': {
        if (m.fadeOut <= 0.001) {
          this.music.length = 0;
        } else {
          const r = 1.0 / m.fadeOut;
          for (const x of this.music) { x.target = 0.0; x.rate = r; x.stop = true; }
        }
        break;
      }
      case 'listener': {
        this.listener.pos = m.pos;
        this.listener.fwd = m.fwd;
        this.listener.right = m.right;
        this.listener.up = m.up;
        break;
      }
      case 'cfg': {
        this.cfg = m.cfg;
        break;
      }
      case 'reverb': {
        const fb = Math.min(0.91, Math.max(0.35, 0.45 + (m.decay / 4.5) * 0.45));
        const damp = Math.min(0.75, Math.max(0.12, 1.0 - Math.min(1.0, Math.max(0.2, m.hfRatio)) * 0.75));
        for (const c of this.reverb.cl) { c.fb = fb; c.damp = damp; }
        for (const c of this.reverb.cr) { c.fb = fb; c.damp = damp; }
        this.reverb.wet = Math.min(0.85, Math.max(0.0, m.wet));
        break;
      }
    }
  }

  _spatial(pos, maxDist, occ) {
    const md = Math.max(64.0, maxDist);
    const refD = Math.min(256.0, Math.max(48.0, md * 0.12));
    const dx = pos[0] - this.listener.pos[0];
    const dy = pos[1] - this.listener.pos[1];
    const dz = pos[2] - this.listener.pos[2];
    const dist = Math.hypot(dx, dy, dz);
    let att = 1.0;
    if (dist >= md) att = 0.0;
    else if (dist > refD) {
      const n = (dist - refD) / (md - refD);
      att = (1.0 - n) * (1.0 - n);
    }
    let pan = 0.0, fdot = 1.0;
    if (dist > 1e-3) {
      const inv = 1.0 / dist;
      const rx = dx * inv, ry = dy * inv, rz = dz * inv;
      const r = this.listener.right, f = this.listener.fwd;
      pan = Math.max(-1.0, Math.min(1.0, rx * r[0] + ry * r[1] + rz * r[2]));
      fdot = Math.max(-1.0, Math.min(1.0, rx * f[0] + ry * f[1] + rz * f[2]));
    }
    if (this.cfg.revStereo) pan = -pan;
    const ang = (pan + 1.0) * 0.25 * Math.PI;
    const net = att * (occ ? 0.42 : 1.0) * (fdot < 0.0 ? 1.0 + 0.22 * fdot : 1.0);
    const lp = Math.max(0.12, Math.min(1.0,
      (1.0 - 0.35 * Math.min(1.0, dist / md)) *
      (fdot < 0.0 ? 1.0 + 0.30 * fdot : 1.0) *
      (occ ? 0.35 : 1.0)
    ));
    const rev = Math.min(1.0, (0.25 + 0.55 * Math.min(1.0, dist / md)) * Math.sqrt(att));
    return { lg: Math.cos(ang) * net, rg: Math.sin(ang) * net, lp, rev };
  }

  process(_inputs, outputs) {
    const out = outputs[0];
    if (!out || out.length === 0) return true;
    const outL = out[0];
    const outR = out.length > 1 ? out[1] : out[0];
    const nFrames = outL.length;
    if (this.cfg.muted) {
      outL.fill(0.0);
      if (outR !== outL) outR.fill(0.0);
      return true;
    }

    const invSr = 1.0 / sampleRate;
    const sfxGain = this.cfg.master * this.cfg.sfx;
    const voiceGain = this.cfg.master * this.cfg.voice;
    const musicGain = this.cfg.master * this.cfg.music;

    for (let i = 0; i < nFrames; i++) {
      let dl = 0.0, dr = 0.0, rsend = 0.0;

      for (let vi = 0; vi < this.voices.length; vi++) {
        const v = this.voices[vi];
        const b = this.bank.get(v.key);
        if (!b || !b.l || b.l.length === 0) continue;
        const len = b.l.length;
        if (v.cur >= len) {
          if (v.loop) v.cur %= len;
          else continue;
        }
        const i0 = Math.min(len - 1, v.cur | 0);
        const i1 = Math.min(len - 1, i0 + 1);
        const fr = v.cur - i0;
        const sl = b.l[i0] + (b.l[i1] - b.l[i0]) * fr;
        const sr = b.r[i0] + (b.r[i1] - b.r[i0]) * fr;
        v.cur += v.pitch * (b.sr / sampleRate);

        const cg = v.cat === 'voice' ? voiceGain : (v.cat === 'music' ? musicGain : sfxGain);
        const bg = v.vol * cg;
        if (v.att && this.cfg.use3d) {
          const mono = (sl + sr) * 0.5;
          const sp = this._spatial(v.pos, v.rad, v.occ);
          v.lpl += sp.lp * (mono * bg * sp.lg - v.lpl);
          v.lpr += sp.lp * (mono * bg * sp.rg - v.lpr);
          dl += v.lpl;
          dr += v.lpr;
          rsend += mono * bg * sp.rev;
        } else {
          dl += (this.cfg.revStereo ? sr : sl) * bg;
          dr += (this.cfg.revStereo ? sl : sr) * bg;
        }
      }

      for (let mi = 0; mi < this.music.length; mi++) {
        const m = this.music[mi];
        if (Math.abs(m.fade - m.target) > 1e-5) {
          const st = m.rate * invSr;
          m.fade = m.fade < m.target ? Math.min(m.target, m.fade + st) : Math.max(m.target, m.fade - st);
        }
        const b = this.bank.get(m.key);
        if (!b || !b.l || b.l.length === 0) continue;
        const len = b.l.length;
        const le = m.le > 0 ? Math.min(len, Math.round(m.le * b.sr)) : len;
        const ls = Math.min(Math.max(0, Math.round(m.ls * b.sr)), Math.max(0, le - 1));
        if (m.cur >= le) {
          const span = Math.max(1, le - ls);
          m.cur = ls + ((m.cur - ls) % span);
        }
        const i0 = Math.min(len - 1, m.cur | 0);
        const i1 = Math.min(len - 1, i0 + 1);
        const fr = m.cur - i0;
        const ml = b.l[i0] + (b.l[i1] - b.l[i0]) * fr;
        const mr = b.r[i0] + (b.r[i1] - b.r[i0]) * fr;
        m.cur += b.sr / sampleRate;
        const mg = m.vol * m.fade * musicGain;
        dl += (this.cfg.revStereo ? mr : ml) * mg;
        dr += (this.cfg.revStereo ? ml : mr) * mg;
      }

      if (this.cfg.eax && this.reverb.wet > 1e-4) {
        const inp = rsend * 0.035;
        let wl = 0.0, wr = 0.0;
        for (let c = 0; c < 4; c++) {
          wl += this._stepComb(this.reverb.cl[c], inp);
          wr += this._stepComb(this.reverb.cr[c], inp);
        }
        wl = this._stepAp(this.reverb.al[1], this._stepAp(this.reverb.al[0], wl));
        wr = this._stepAp(this.reverb.ar[1], this._stepAp(this.reverb.ar[0], wr));
        dl += wl * this.reverb.wet;
        dr += wr * this.reverb.wet;
      }

      outL[i] = Math.abs(dl) <= 0.85 ? dl : Math.tanh(dl);
      if (outR !== outL) outR[i] = Math.abs(dr) <= 0.85 ? dr : Math.tanh(dr);
    }

    this.voices = this.voices.filter((v) => {
      const b = this.bank.get(v.key);
      return v.loop || (b && v.cur < b.l.length);
    });
    this.music = this.music.filter((m) => !(m.stop && m.fade <= 1e-4));
    return true;
  }
}
registerProcessor('postal2-mixer-processor', Postal2MixerProcessor);
"#;

struct FallbackMusicNode {
    source: AudioBufferSourceNode,
    gain: GainNode,
}

struct WebAudioInner {
    ctx: AudioContext,
    worklet_node: Option<AudioWorkletNode>,
    worklet_port: Option<MessagePort>,
    worklet_ready: bool,
    queued_for_worklet: Vec<JsValue>,

    // Grafo nativo de fallback (usado ate o AudioWorklet ficar pronto ou se o ambiente recusar Worklets).
    master_gain: GainNode,
    sfx_gain: GainNode,
    voice_gain: GainNode,
    music_gain: GainNode,
    reverb_convolver: ConvolverNode,
    reverb_wet_gain: GainNode,
    audio_buffers: HashMap<String, AudioBuffer>,
    fallback_voices: HashMap<u32, AudioBufferSourceNode>,
    fallback_music: HashMap<i32, FallbackMusicNode>,
    mix_cfg: AudioMixConfig,
    /// Mantem closures JS assincronos vivos (`addModule`, `decodeAudioData`).
    keep_alive: Vec<Closure<dyn FnMut(JsValue)>>,
}

/// Controlador Web Audio API / `AudioWorklet` compartilhado com o loop principal (`app.rs`).
#[derive(Clone)]
pub struct WebAudioBackend {
    inner: Rc<RefCell<Option<WebAudioInner>>>,
    pending_cmds: Rc<RefCell<Vec<BackendAudioCmd>>>,
}

impl Default for WebAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WebAudioBackend {
    pub fn new() -> Self {
        Self {
            inner: Rc::new(RefCell::new(None)),
            pending_cmds: Rc::new(RefCell::new(Vec::new())),
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.inner.borrow().is_some()
    }

    pub fn is_worklet_active(&self) -> bool {
        self.inner
            .borrow()
            .as_ref()
            .is_some_and(|i| i.worklet_ready)
    }

    /// Chamado em qualquer gesto do usuario (`click`, `keydown`, `mousedown`): cria o `AudioContext`
    /// sob demanda (respeitando a politica de autoplay dos navegadores), da `resume()` se suspenso
    /// e registra o `AudioWorkletProcessor`.
    pub fn unlock_on_user_gesture(&self) {
        if self.inner.borrow().is_none() {
            if let Err(_e) = self.try_init_context() {
                return;
            }
        }
        if let Some(inner) = self.inner.borrow().as_ref() {
            let base: &BaseAudioContext = inner.ctx.as_ref();
            if base.state() == AudioContextState::Suspended {
                let _ = base.resume();
            }
        }
        self.flush_pending();
    }

    /// Pausa/retoma o `AudioContext` quando a aba entra ou sai de segundo plano (`visibilitychange`).
    pub fn set_suspended(&self, suspended: bool) {
        let Some(inner) = self.inner.borrow().as_ref().map(|i| i.ctx.clone()) else {
            return;
        };
        if suspended {
            let _ = inner.suspend();
        } else {
            let base: &BaseAudioContext = inner.as_ref();
            let _ = base.resume();
        }
    }

    /// Enfileira e aplica comandos emitidos pelo `AudioEngine`.
    pub fn submit_commands(&self, cmds: Vec<BackendAudioCmd>) {
        if cmds.is_empty() {
            return;
        }
        {
            let mut pending = self.pending_cmds.borrow_mut();
            pending.extend(cmds);
            // Enquanto o usuario ainda nao clicou/teclou p/ destravar o `AudioContext`,
            // preserva todas as cargas de banco/musica, mas limita atualizacoes continuas
            // (`UpdateListener`, etc.) para nao crescer memoria sem limite.
            if self.inner.borrow().is_none() && pending.len() > 256 {
                pending.retain(|c| {
                    matches!(
                        c,
                        BackendAudioCmd::RegisterBankSound { .. }
                            | BackendAudioCmd::StartMusic { .. }
                            | BackendAudioCmd::UpdateMixConfig { .. }
                            | BackendAudioCmd::UpdateZoneReverb { .. }
                    )
                });
            }
        }
        if self.inner.borrow().is_some() {
            self.flush_pending();
        }
    }

    fn try_init_context(&self) -> Result<(), JsValue> {
        let ctx = AudioContext::new()?;
        let base: &BaseAudioContext = ctx.as_ref();
        let dest = base.destination();

        let master_gain = base.create_gain()?;
        let sfx_gain = base.create_gain()?;
        let voice_gain = base.create_gain()?;
        let music_gain = base.create_gain()?;
        let reverb_convolver = base.create_convolver()?;
        let reverb_wet_gain = base.create_gain()?;

        let cfg = AudioMixConfig::default();
        master_gain.gain().set_value(cfg.master_volume);
        sfx_gain.gain().set_value(cfg.sfx_volume);
        voice_gain.gain().set_value(cfg.voice_volume);
        music_gain.gain().set_value(cfg.music_volume);
        reverb_wet_gain.gain().set_value(0.28);

        let master_node: &AudioNode = master_gain.as_ref();
        let dest_node: &AudioNode = dest.as_ref();
        master_node.connect_with_audio_node(dest_node)?;

        for bus in [&sfx_gain, &voice_gain, &music_gain, &reverb_wet_gain] {
            let bnode: &AudioNode = bus.as_ref();
            bnode.connect_with_audio_node(master_node)?;
        }
        let conv_node: &AudioNode = reverb_convolver.as_ref();
        let wet_node: &AudioNode = reverb_wet_gain.as_ref();
        conv_node.connect_with_audio_node(wet_node)?;

        // Inicializa o IR default da sala no `ConvolverNode`.
        if let Ok(ir_buf) = preset_to_audio_buffer(base, &ZoneReverbPreset::room_default()) {
            reverb_convolver.set_buffer(Some(&ir_buf));
        }

        let inner = WebAudioInner {
            ctx: ctx.clone(),
            worklet_node: None,
            worklet_port: None,
            worklet_ready: false,
            queued_for_worklet: Vec::new(),
            master_gain,
            sfx_gain,
            voice_gain,
            music_gain,
            reverb_convolver,
            reverb_wet_gain,
            audio_buffers: HashMap::new(),
            fallback_voices: HashMap::new(),
            fallback_music: HashMap::new(),
            mix_cfg: cfg,
            keep_alive: Vec::new(),
        };
        *self.inner.borrow_mut() = Some(inner);

        self.install_worklet_module(&ctx);
        Ok(())
    }

    fn install_worklet_module(&self, ctx: &AudioContext) {
        let base: &BaseAudioContext = ctx.as_ref();
        let Ok(worklet) = base.audio_worklet() else {
            return;
        };

        let parts = js_sys::Array::of1(&JsValue::from_str(WORKLET_PROCESSOR_JS));
        let bag = BlobPropertyBag::new();
        bag.set_type("application/javascript");
        let Ok(blob) = Blob::new_with_str_sequence_and_options(&parts, &bag) else {
            return;
        };
        let Ok(blob_url) = Url::create_object_url_with_blob(&blob) else {
            return;
        };

        let Ok(promise) = worklet.add_module(&blob_url) else {
            let _ = Url::revoke_object_url(&blob_url);
            return;
        };

        let inner_rc = self.inner.clone();
        let url_for_ok = blob_url.clone();
        let url_for_err = blob_url;

        let on_ok = Closure::<dyn FnMut(JsValue)>::new(move |_: JsValue| {
            let _ = Url::revoke_object_url(&url_for_ok);
            let mut guard = inner_rc.borrow_mut();
            let Some(st) = guard.as_mut() else {
                return;
            };
            let base: &BaseAudioContext = st.ctx.as_ref();
            let opts = AudioWorkletNodeOptions::new();
            opts.set_number_of_inputs(0);
            opts.set_number_of_outputs(1);
            let ch_arr = js_sys::Array::of1(&JsValue::from(2u32));
            opts.set_output_channel_count(&ch_arr);

            if let Ok(node) = AudioWorkletNode::new_with_options(
                base,
                "postal2-mixer-processor",
                &opts,
            ) {
                let dest = base.destination();
                let anode: &AudioNode = node.as_ref();
                let dnode: &AudioNode = dest.as_ref();
                if anode.connect_with_audio_node(dnode).is_ok() {
                    if let Ok(port) = node.port() {
                        // Para quaisquer fontes fallback em loop antes de assumir no AudioWorklet.
                        for (_, fm) in st.fallback_music.drain() {
                            let _ = fm.source.stop();
                        }
                        for msg in st.queued_for_worklet.drain(..) {
                            let _ = port.post_message(&msg);
                        }
                        st.worklet_port = Some(port);
                        st.worklet_node = Some(node);
                        st.worklet_ready = true;
                    }
                }
            }
        });

        let on_err = Closure::<dyn FnMut(JsValue)>::new(move |_err: JsValue| {
            let _ = Url::revoke_object_url(&url_for_err);
        });

        let _ = promise.then2(&on_ok, &on_err);
        if let Some(st) = self.inner.borrow_mut().as_mut() {
            st.keep_alive.push(on_ok);
            st.keep_alive.push(on_err);
        }
    }

    fn flush_pending(&self) {
        let cmds: Vec<BackendAudioCmd> = std::mem::take(&mut *self.pending_cmds.borrow_mut());
        if cmds.is_empty() {
            return;
        }
        let mut guard = self.inner.borrow_mut();
        let Some(st) = guard.as_mut() else {
            self.pending_cmds.borrow_mut().extend(cmds);
            return;
        };

        for cmd in cmds {
            match cmd {
                BackendAudioCmd::RegisterBankSound {
                    key,
                    sound,
                    raw_ogg_bytes,
                } => {
                    let ctx_clone = st.ctx.clone();
                    let base: &BaseAudioContext = ctx_clone.as_ref();
                    if let Ok(abuf) = decoded_to_audio_buffer(base, &sound) {
                        st.audio_buffers.insert(key.clone(), abuf);
                    }
                    let bank_msg = make_bank_msg(&key, &sound);
                    send_or_queue_worklet(st, bank_msg);

                    // Se houver bytes `.ogg` Vorbis comprimidos reais (nao apenas `P2PCM16`),
                    // dispara `decodeAudioData` do browser para substituir pelo Vorbis nativo!
                    if let Some(ogg) = raw_ogg_bytes {
                        if !ogg.windows(8).any(|w| w == b"P2PCM16\0") {
                            schedule_native_ogg_decode(&self.inner, base, key, &ogg);
                        }
                    }
                }
                BackendAudioCmd::StartVoice {
                    handle,
                    key,
                    category,
                    volume,
                    pitch,
                    radius,
                    attenuate,
                    looping,
                    position,
                    occluded,
                } => {
                    let msg = make_voice_msg(
                        handle, &key, category, volume, pitch, radius, attenuate, looping,
                        position, occluded,
                    );
                    if st.worklet_ready {
                        send_or_queue_worklet(st, msg);
                    } else {
                        st.queued_for_worklet.push(msg);
                        start_fallback_voice(
                            st, handle, &key, category, volume, pitch, radius, attenuate, looping,
                            position, occluded,
                        );
                    }
                }
                BackendAudioCmd::StopVoice { handle } => {
                    let obj = js_sys::Object::new();
                    set_prop(&obj, "t", &JsValue::from_str("stop_voice"));
                    set_prop(&obj, "h", &JsValue::from(handle));
                    send_or_queue_worklet(st, obj.into());
                    if let Some(src) = st.fallback_voices.remove(&handle) {
                        let _ = src.stop();
                    }
                }
                BackendAudioCmd::StartMusic {
                    handle,
                    key,
                    volume,
                    fade_in_s,
                    loop_start_s,
                    loop_end_s,
                } => {
                    let obj = js_sys::Object::new();
                    set_prop(&obj, "t", &JsValue::from_str("music"));
                    set_prop(&obj, "h", &JsValue::from(handle));
                    set_prop(&obj, "key", &JsValue::from_str(&key));
                    set_prop(&obj, "vol", &JsValue::from_f64(volume as f64));
                    set_prop(&obj, "fadeIn", &JsValue::from_f64(fade_in_s as f64));
                    set_prop(&obj, "ls", &JsValue::from_f64(loop_start_s as f64));
                    set_prop(
                        &obj,
                        "le",
                        &JsValue::from_f64(loop_end_s.unwrap_or(0.0) as f64),
                    );
                    let msg: JsValue = obj.into();
                    if st.worklet_ready {
                        send_or_queue_worklet(st, msg);
                    } else {
                        st.queued_for_worklet.push(msg);
                        start_fallback_music(
                            st,
                            handle,
                            &key,
                            volume,
                            fade_in_s,
                            loop_start_s,
                            loop_end_s,
                        );
                    }
                }
                BackendAudioCmd::StopMusic { handle, fade_out_s } => {
                    let obj = js_sys::Object::new();
                    set_prop(&obj, "t", &JsValue::from_str("stop_music"));
                    set_prop(&obj, "h", &JsValue::from(handle));
                    set_prop(&obj, "fadeOut", &JsValue::from_f64(fade_out_s as f64));
                    send_or_queue_worklet(st, obj.into());
                    if let Some(fm) = st.fallback_music.remove(&handle) {
                        stop_fallback_music_node(&st.ctx, fm, fade_out_s);
                    }
                }
                BackendAudioCmd::StopAllMusic { fade_out_s } => {
                    let obj = js_sys::Object::new();
                    set_prop(&obj, "t", &JsValue::from_str("stop_all_music"));
                    set_prop(&obj, "fadeOut", &JsValue::from_f64(fade_out_s as f64));
                    send_or_queue_worklet(st, obj.into());
                    for (_, fm) in st.fallback_music.drain() {
                        stop_fallback_music_node(&st.ctx, fm, fade_out_s);
                    }
                }
                BackendAudioCmd::UpdateListener { pose } => {
                    let (fwd, right, up) = pose.basis();
                    let obj = js_sys::Object::new();
                    set_prop(&obj, "t", &JsValue::from_str("listener"));
                    set_prop(&obj, "pos", &vec3_js(pose.position));
                    set_prop(&obj, "fwd", &vec3_js(fwd));
                    set_prop(&obj, "right", &vec3_js(right));
                    set_prop(&obj, "up", &vec3_js(up));
                    send_or_queue_worklet(st, obj.into());

                    // Sincroniza tambem o `AudioListener` nativo p/ o grafo fallback.
                    let base: &BaseAudioContext = st.ctx.as_ref();
                    let listener = base.listener();
                    let mpos = ListenerPose::ue_to_webaudio_meters(pose.position);
                    let mfwd = [-fwd[1], fwd[2], -fwd[0]];
                    let mup = [-up[1], up[2], -up[0]];
                    listener.set_position(mpos[0] as f64, mpos[1] as f64, mpos[2] as f64);
                    listener.set_orientation(
                        mfwd[0] as f64,
                        mfwd[1] as f64,
                        mfwd[2] as f64,
                        mup[0] as f64,
                        mup[1] as f64,
                        mup[2] as f64,
                    );
                }
                BackendAudioCmd::UpdateMixConfig { config } => {
                    st.mix_cfg = config.clone();
                    st.master_gain
                        .gain()
                        .set_value(if config.muted { 0.0 } else { config.master_volume });
                    st.sfx_gain.gain().set_value(config.sfx_volume);
                    st.voice_gain.gain().set_value(config.voice_volume);
                    st.music_gain.gain().set_value(config.music_volume);
                    if !config.use_eax_reverb {
                        st.reverb_wet_gain.gain().set_value(0.0);
                    }

                    let cfg_obj = js_sys::Object::new();
                    set_prop(&cfg_obj, "master", &JsValue::from_f64(config.master_volume as f64));
                    set_prop(&cfg_obj, "sfx", &JsValue::from_f64(config.sfx_volume as f64));
                    set_prop(&cfg_obj, "voice", &JsValue::from_f64(config.voice_volume as f64));
                    set_prop(&cfg_obj, "music", &JsValue::from_f64(config.music_volume as f64));
                    set_prop(&cfg_obj, "use3d", &JsValue::from_bool(config.use_3d_sound));
                    set_prop(&cfg_obj, "eax", &JsValue::from_bool(config.use_eax_reverb));
                    set_prop(&cfg_obj, "revStereo", &JsValue::from_bool(config.reverse_stereo));
                    set_prop(&cfg_obj, "muted", &JsValue::from_bool(config.muted));

                    let msg = js_sys::Object::new();
                    set_prop(&msg, "t", &JsValue::from_str("cfg"));
                    set_prop(&msg, "cfg", &cfg_obj);
                    send_or_queue_worklet(st, msg.into());
                }
                BackendAudioCmd::UpdateZoneReverb { preset, .. } => {
                    let base: &BaseAudioContext = st.ctx.as_ref();
                    if let Ok(ir_buf) = preset_to_audio_buffer(base, &preset) {
                        st.reverb_convolver.set_buffer(Some(&ir_buf));
                    }
                    st.reverb_wet_gain.gain().set_value(if st.mix_cfg.use_eax_reverb {
                        preset.wet_level
                    } else {
                        0.0
                    });

                    let obj = js_sys::Object::new();
                    set_prop(&obj, "t", &JsValue::from_str("reverb"));
                    set_prop(&obj, "decay", &JsValue::from_f64(preset.decay_time_s as f64));
                    set_prop(
                        &obj,
                        "hfRatio",
                        &JsValue::from_f64(preset.decay_hf_ratio as f64),
                    );
                    set_prop(&obj, "wet", &JsValue::from_f64(preset.wet_level as f64));
                    send_or_queue_worklet(st, obj.into());
                }
            }
        }
    }
}

fn send_or_queue_worklet(st: &mut WebAudioInner, msg: JsValue) {
    if let Some(port) = st.worklet_port.as_ref() {
        let _ = port.post_message(&msg);
    } else {
        st.queued_for_worklet.push(msg);
    }
}

fn set_prop(obj: &js_sys::Object, key: &str, val: &JsValue) {
    let _ = js_sys::Reflect::set(obj, &JsValue::from_str(key), val);
}

fn vec3_js(v: [f32; 3]) -> JsValue {
    js_sys::Array::of3(
        &JsValue::from_f64(v[0] as f64),
        &JsValue::from_f64(v[1] as f64),
        &JsValue::from_f64(v[2] as f64),
    )
    .into()
}

fn make_bank_msg(key: &str, sound: &DecodedSound) -> JsValue {
    let planar = sound.planar_channels();
    let left_arr = js_sys::Float32Array::from(planar[0].as_slice());
    let right_arr = if planar.len() > 1 {
        js_sys::Float32Array::from(planar[1].as_slice())
    } else {
        left_arr.clone()
    };
    let obj = js_sys::Object::new();
    set_prop(&obj, "t", &JsValue::from_str("bank"));
    set_prop(&obj, "key", &JsValue::from_str(key));
    set_prop(&obj, "sr", &JsValue::from(sound.sample_rate));
    set_prop(&obj, "ch", &JsValue::from(sound.channels as u32));
    set_prop(&obj, "l", &left_arr);
    set_prop(&obj, "r", &right_arr);
    obj.into()
}

#[allow(clippy::too_many_arguments)]
fn make_voice_msg(
    handle: u32,
    key: &str,
    category: SoundCategory,
    volume: f32,
    pitch: f32,
    radius: f32,
    attenuate: bool,
    looping: bool,
    position: [f32; 3],
    occluded: bool,
) -> JsValue {
    let obj = js_sys::Object::new();
    set_prop(&obj, "t", &JsValue::from_str("voice"));
    set_prop(&obj, "h", &JsValue::from(handle));
    set_prop(&obj, "key", &JsValue::from_str(key));
    set_prop(&obj, "cat", &JsValue::from_str(category.as_str()));
    set_prop(&obj, "vol", &JsValue::from_f64(volume as f64));
    set_prop(&obj, "pitch", &JsValue::from_f64(pitch as f64));
    set_prop(&obj, "rad", &JsValue::from_f64(radius as f64));
    set_prop(&obj, "att", &JsValue::from_bool(attenuate));
    set_prop(&obj, "loop", &JsValue::from_bool(looping));
    set_prop(&obj, "pos", &vec3_js(position));
    set_prop(&obj, "occ", &JsValue::from_bool(occluded));
    obj.into()
}

fn decoded_to_audio_buffer(base: &BaseAudioContext, sound: &DecodedSound) -> Result<AudioBuffer, JsValue> {
    let planar = sound.planar_channels();
    let ch = planar.len().max(1) as u32;
    let frames = planar.first().map(Vec::len).unwrap_or(0).max(1) as u32;
    let buf = base.create_buffer(ch, frames, sound.sample_rate.max(8_000) as f32)?;
    for (idx, chan) in planar.iter().enumerate() {
        if !chan.is_empty() {
            let _ = buf.copy_to_channel(chan, idx as i32);
        }
    }
    Ok(buf)
}

fn preset_to_audio_buffer(base: &BaseAudioContext, preset: &ZoneReverbPreset) -> Result<AudioBuffer, JsValue> {
    let sr = base.sample_rate().max(8_000.0) as u32;
    let (ir_l, ir_r) = preset.build_impulse_response(sr);
    let buf = base.create_buffer(2, ir_l.len().max(1) as u32, sr as f32)?;
    let _ = buf.copy_to_channel(&ir_l, 0);
    let _ = buf.copy_to_channel(&ir_r, 1);
    Ok(buf)
}

#[allow(clippy::too_many_arguments)]
fn start_fallback_voice(
    st: &mut WebAudioInner,
    handle: u32,
    key: &str,
    category: SoundCategory,
    volume: f32,
    pitch: f32,
    radius: f32,
    attenuate: bool,
    looping: bool,
    position: [f32; 3],
    occluded: bool,
) {
    let Some(abuf) = st.audio_buffers.get(key).cloned() else {
        return;
    };
    let base: &BaseAudioContext = st.ctx.as_ref();
    let Ok(src) = base.create_buffer_source() else {
        return;
    };
    src.set_buffer(Some(&abuf));
    src.set_loop(looping);
    src.playback_rate().set_value(pitch);

    let Ok(vgain) = base.create_gain() else {
        return;
    };
    let eff_vol = volume * if occluded { 0.42 } else { 1.0 };
    vgain.gain().set_value(eff_vol);

    let bus: &GainNode = match category {
        SoundCategory::Sfx => &st.sfx_gain,
        SoundCategory::Voice => &st.voice_gain,
        SoundCategory::Music => &st.music_gain,
    };

    let src_node: &AudioNode = src.as_ref();
    let vgain_node: &AudioNode = vgain.as_ref();
    let bus_node: &AudioNode = bus.as_ref();

    if attenuate && st.mix_cfg.use_3d_sound {
        if let Ok(panner) = PannerNode::new(base) {
            panner.set_panning_model(PanningModelType::Equalpower);
            panner.set_distance_model(DistanceModelType::Inverse);
            let max_m = (radius / 52.5).max(2.0) as f64;
            panner.set_ref_distance((max_m * 0.15).max(1.0));
            panner.set_max_distance(max_m);
            let mpos = ListenerPose::ue_to_webaudio_meters(position);
            panner.set_position(mpos[0] as f64, mpos[1] as f64, mpos[2] as f64);

            let panner_node: &AudioNode = panner.as_ref();
            let _ = src_node.connect_with_audio_node(panner_node);
            let _ = panner_node.connect_with_audio_node(vgain_node);
        } else {
            let _ = src_node.connect_with_audio_node(vgain_node);
        }
        let conv_node: &AudioNode = st.reverb_convolver.as_ref();
        let _ = vgain_node.connect_with_audio_node(conv_node);
    } else {
        let _ = src_node.connect_with_audio_node(vgain_node);
    }
    let _ = vgain_node.connect_with_audio_node(bus_node);
    let _ = src.start();
    st.fallback_voices.insert(handle, src);
}

fn start_fallback_music(
    st: &mut WebAudioInner,
    handle: i32,
    key: &str,
    volume: f32,
    fade_in_s: f32,
    loop_start_s: f32,
    loop_end_s: Option<f32>,
) {
    let Some(abuf) = st.audio_buffers.get(key).cloned() else {
        return;
    };
    let base: &BaseAudioContext = st.ctx.as_ref();
    let Ok(src) = base.create_buffer_source() else {
        return;
    };
    src.set_buffer(Some(&abuf));
    src.set_loop(true);
    if loop_start_s > 0.0 {
        src.set_loop_start(loop_start_s as f64);
    }
    if let Some(le) = loop_end_s {
        if le > loop_start_s {
            src.set_loop_end(le as f64);
        }
    }
    let Ok(mgain) = base.create_gain() else {
        return;
    };
    let now = base.current_time();
    if fade_in_s > 0.01 {
        let _ = mgain.gain().set_value_at_time(0.0, now);
        let _ = mgain
            .gain()
            .linear_ramp_to_value_at_time(volume, now + fade_in_s as f64);
    } else {
        mgain.gain().set_value(volume);
    }

    let src_node: &AudioNode = src.as_ref();
    let mgain_node: &AudioNode = mgain.as_ref();
    let music_bus: &AudioNode = st.music_gain.as_ref();
    let _ = src_node.connect_with_audio_node(mgain_node);
    let _ = mgain_node.connect_with_audio_node(music_bus);
    let _ = src.start();

    st.fallback_music.insert(
        handle,
        FallbackMusicNode {
            source: src,
            gain: mgain,
        },
    );
}

fn stop_fallback_music_node(ctx: &AudioContext, fm: FallbackMusicNode, fade_out_s: f32) {
    let base: &BaseAudioContext = ctx.as_ref();
    if fade_out_s <= 0.01 {
        let _ = fm.source.stop();
    } else {
        let now = base.current_time();
        let _ = fm
            .gain
            .gain()
            .linear_ramp_to_value_at_time(0.0, now + fade_out_s as f64);
        let _ = fm.source.stop_with_when(now + fade_out_s as f64 + 0.02);
    }
}

fn schedule_native_ogg_decode(
    inner_rc: &Rc<RefCell<Option<WebAudioInner>>>,
    base: &BaseAudioContext,
    key: String,
    ogg_bytes: &[u8],
) {
    let u8_arr = js_sys::Uint8Array::from(ogg_bytes);
    let ab = u8_arr.buffer();
    let weak_inner = Rc::downgrade(inner_rc);
    let key_clone = key.clone();

    let on_decoded = Closure::<dyn FnMut(JsValue)>::new(move |val: JsValue| {
        let Ok(audio_buf) = val.dyn_into::<AudioBuffer>() else {
            return;
        };
        let Some(rc) = weak_inner.upgrade() else {
            return;
        };
        let mut guard = rc.borrow_mut();
        let Some(st) = guard.as_mut() else {
            return;
        };
        if let Ok(ch0) = audio_buf.get_channel_data(0) {
            let ch1 = if audio_buf.number_of_channels() > 1 {
                audio_buf.get_channel_data(1).unwrap_or_else(|_| ch0.clone())
            } else {
                ch0.clone()
            };
            let l_js = js_sys::Float32Array::from(ch0.as_slice());
            let r_js = js_sys::Float32Array::from(ch1.as_slice());
            let obj = js_sys::Object::new();
            set_prop(&obj, "t", &JsValue::from_str("bank"));
            set_prop(&obj, "key", &JsValue::from_str(&key_clone));
            set_prop(&obj, "sr", &JsValue::from(audio_buf.sample_rate() as u32));
            set_prop(&obj, "ch", &JsValue::from(audio_buf.number_of_channels()));
            set_prop(&obj, "l", &l_js);
            set_prop(&obj, "r", &r_js);
            send_or_queue_worklet(st, obj.into());
        }
        st.audio_buffers.insert(key_clone.clone(), audio_buf);
    });

    if base
        .decode_audio_data_with_success_callback(&ab, on_decoded.as_ref().unchecked_ref())
        .is_ok()
    {
        if let Some(st) = inner_rc.borrow_mut().as_mut() {
            st.keep_alive.push(on_decoded);
        }
    }
}
