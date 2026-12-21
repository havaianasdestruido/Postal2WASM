//! Driver de audio do navegador (Fase 07, `wasm32`).
//!
//! Junta a [`AudioBridge`] (logica pura: banco de sons, mixer, espacializacao)
//! com o [`WebAudio`] (grafo `AudioContext`/`AudioWorklet`) num unico objeto
//! que o `app.rs` cicla por frame:
//!
//! ```text
//! assets do VFS (.uax/.ogg) ──► decode_object_for_browser ──► AudioBridge
//!                                                              │ mixer.tick
//! grafo Web Audio ◄── MixCommand ◄──────────────────────────────┘
//!        │
//!        └──► publica __POSTAL2_AUDIO__ (smoke test do CI)
//! ```
//!
//! **Ownership:** o grafo vive num `thread_local`
//! ([`crate::audio::browser::install`]) e o driver guarda apenas o `Rc` do
//! mixer. Assim um `await` de `decodeAudioData` nao precisa manter o
//! `Rc<RefCell<State>>` do `app.rs` emprestado (o que geraria `panic` no
//! proximo evento do DOM).

use std::rc::Rc;

use wasm_bindgen::JsValue;
use web_sys::Document;

use crate::audio::bridge::{self, AudioBridge};
use crate::audio::browser::{self as web_audio, WebAudio, WebAudioConfig};
use crate::audio::mixer::CategoryVolumes;
use crate::vfs::Vfs;

/// Driver de audio do runtime no navegador.
pub struct AudioDriver {
    /// Ponte/mixer em Rust puro (compartilhada com os handlers nativos).
    bridge: Rc<std::cell::RefCell<AudioBridge>>,
    /// Handle do grafo Web Audio (thread-local), quando suportado.
    web: Option<Rc<std::cell::RefCell<WebAudio>>>,
    /// Assets ja tentados (evita reabrir o VFS/decoder todo frame).
    attempted: std::collections::BTreeSet<String>,
    unlocked: bool,
    pub debug: bool,
    pub failures: u32,
}

impl AudioDriver {
    /// Cria o driver tentando abrir o `AudioContext` (pode faltar suporte).
    pub fn new(document: &Document, mut config: WebAudioConfig, debug: bool) -> Self {
        if let Some(url) = worklet_url_from_document(document) {
            config.worklet_url = url;
        }
        let web = match WebAudio::new(config) {
            Ok(audio) => Some(web_audio::install(audio)),
            Err(e) => {
                web_sys::console::log_1(
                    &format!("[Postal2WASM] Web Audio indisponivel: {e:?}").into(),
                );
                None
            }
        };
        // Os handlers nativos procuram a ponte no thread-local deles.
        let bridge = Rc::new(std::cell::RefCell::new(AudioBridge::new()));
        bridge::install_shared(bridge.clone());
        Self {
            bridge,
            web,
            attempted: std::collections::BTreeSet::new(),
            unlocked: false,
            debug,
            failures: 0,
        }
    }

    /// `true` quando o `AudioContext` existe.
    pub fn is_available(&self) -> bool {
        self.web.is_some()
    }

    /// Ponte/mixer compartilhado (a `PlayerSession` toca sons por ele).
    pub fn bridge(&self) -> &Rc<std::cell::RefCell<AudioBridge>> {
        &self.bridge
    }

    /// Empresta a ponte mutavelmente (curto prazo; **nao** atravesse `await`).
    pub fn with_bridge<R>(&self, f: impl FnOnce(&mut AudioBridge) -> R) -> Option<R> {
        self.bridge.try_borrow_mut().ok().map(|mut b| f(&mut b))
    }

    /// Retoma o contexto no primeiro gesto (autoplay policy) e carrega o
    /// `AudioWorklet` (limitador).
    pub fn unlock(&mut self) {
        if let Some(web) = &self.web {
            if let Ok(mut guard) = web.try_borrow_mut() {
                guard.resume(web.clone());
            }
            self.unlocked = true;
            if self.debug {
                web_sys::console::log_1(&"[Postal2WASM] audio desbloqueado".into());
            }
        }
    }

    pub fn is_unlocked(&self) -> bool {
        self.unlocked
    }

    /// Lista de assets que o script ja pediu (`PlaySound`/`PlayMusic`) mais os
    /// extras do boot, pronta para [`AudioDriver::load_assets`].
    pub fn collect_requests(&mut self, extra: &[&str]) -> Vec<String> {
        let mut wanted: Vec<String> = bridge::take_pending();
        wanted.extend(extra.iter().map(|s| s.to_string()));
        wanted.sort();
        wanted.dedup();
        wanted.retain(|asset| self.attempted.insert(asset.clone()));
        wanted
    }

    /// Le um asset do VFS e guarda o payload/PCM na ponte.
    ///
    /// **Sincrono** de proposito: pode rodar enquanto o `State` do app esta
    /// emprestado (ex.: no boot, antes do loop).
    pub fn load_asset(&mut self, vfs: &Vfs, asset: &str) {
        if let Ok(mut bridge) = self.bridge.try_borrow_mut() {
            if bridge::decode_object_for_browser(&mut bridge, vfs, asset).is_err() {
                self.failures += 1;
            }
        }
    }

    /// Registra os bytes crus pendentes no grafo Web Audio e devolve os
    /// `(asset, Promise)` que o chamador deve aguardar **fora** de qualquer
    /// borrow do estado do jogo.
    pub fn begin_decodes(&self) -> Vec<(String, js_sys::Promise)> {
        let Some(web) = &self.web else {
            return Vec::new();
        };
        let Ok(raw) = self.bridge.try_borrow().map(|b| b.all_raw_assets()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Ok(mut web) = web.try_borrow_mut() {
            for (path, bytes) in raw {
                if web.has_buffer(&path) {
                    continue;
                }
                if let Some(promise) = web.begin_decode(&path, bytes) {
                    out.push((path, promise));
                }
            }
        }
        out
    }

    /// Conclui um `decodeAudioData`: registra o buffer e corrige a duracao
    /// no banco (`GetSoundDuration`).
    pub fn finish_decode(&mut self, path: &str, value: Result<JsValue, JsValue>) {
        let Some(web) = &self.web else {
            return;
        };
        let duration = web
            .try_borrow_mut()
            .ok()
            .and_then(|mut web| web.finish_decode(path, value));
        if let Some(duration) = duration {
            if let Ok(mut bridge) = self.bridge.try_borrow_mut() {
                bridge.set_browser_duration(path, duration);
            }
        } else {
            self.failures = self.failures.saturating_add(1);
        }
    }

    /// Volumes por categoria (INI `[Audio]`/menu).
    pub fn set_volumes(&mut self, volumes: CategoryVolumes) {
        let clamped = volumes.clamped();
        if let Ok(mut bridge) = self.bridge.try_borrow_mut() {
            bridge.mixer.volumes = clamped;
        }
        if let Some(web) = &self.web {
            if let Ok(mut web) = web.try_borrow_mut() {
                web.set_volumes(&clamped);
            }
        }
    }

    /// Um frame: avanca o mixer (ouvinte = camera) e executa os comandos no
    /// grafo Web Audio.
    pub fn frame(&mut self, dt: f32, listener: [f32; 3], yaw: i32, zone: &str) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let Some(web) = &self.web else {
            return;
        };
        let Ok(mut bridge) = self.bridge.try_borrow_mut() else {
            return;
        };
        bridge.update_space(zone, listener, yaw);
        let commands = bridge.tick(dt);
        if let Ok(mut web) = web.try_borrow_mut() {
            web.apply_commands(&commands);
            web.tick_worklet();
            web.publish_status(&bridge.mixer);
        }
    }

    /// Para todas as vozes (pausa/troca de mapa).
    pub fn stop_all(&mut self) {
        if let Ok(mut bridge) = self.bridge.try_borrow_mut() {
            bridge.mixer.stop_all();
        }
        if let Some(web) = &self.web {
            if let Ok(mut web) = web.try_borrow_mut() {
                web.stop_all_voices();
            }
        }
    }

    /// `true` quando o `AudioContext` esta em `running`.
    pub fn is_running(&self) -> bool {
        self.web
            .as_ref()
            .and_then(|web| web.try_borrow().ok().map(|w| w.state()))
            .map(|state| state == web_sys::AudioContextState::Running)
            .unwrap_or(false)
    }

    /// Resumo para o HUD de debug (`?debug`).
    pub fn hud_line(&self) -> String {
        match &self.web {
            Some(web) => {
                let (bufs, live, worklet) = web
                    .try_borrow()
                    .map(|w| (w.buffer_count(), w.live_voice_count(), w.has_worklet()))
                    .unwrap_or((0, 0, false));
                let voices = self
                    .with_bridge(|b| b.mixer.voices().len())
                    .unwrap_or(0);
                format!(
                    "AUDIO {} bufs={bufs} voices={voices} live={live} failed={} worklet={}",
                    if self.unlocked { "ON" } else { "LOCK" },
                    self.failures,
                    if worklet { "yes" } else { "no" }
                )
            }
            None => "AUDIO off".to_string(),
        }
    }

    /// Publica `__POSTAL2_AUDIO__` mesmo antes do primeiro som.
    pub fn publish(&self) {
        let Some(web) = &self.web else {
            let obj = js_sys::Object::new();
            let _ = js_sys::Reflect::set(
                &obj,
                &JsValue::from_str("state"),
                &JsValue::from_str("unsupported"),
            );
            let _ = js_sys::Reflect::set(
                &js_sys::global(),
                &JsValue::from_str("__POSTAL2_AUDIO__"),
                &obj,
            );
            return;
        };
        if let (Ok(web), Ok(bridge)) = (web.try_borrow(), self.bridge.try_borrow()) {
            web.publish_status(&bridge.mixer);
        }
    }

    /// Desliga o contexto (fim de vida do runtime).
    pub fn shutdown(&mut self) {
        web_audio::uninstall();
        bridge::uninstall();
        self.web = None;
    }
}

impl Drop for AudioDriver {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Le `<meta name="p2-audio-worklet" content="./audio_worklet.<hash>.js">`.
///
/// O `build_site.py` reescreve a URL com hash; sem a meta (build antigo) o
/// `WebAudio` usa o caminho padrao `./audio_worklet.js`.
pub fn worklet_url_from_document(document: &Document) -> Option<String> {
    let node = document.query_selector("meta[name='p2-audio-worklet']").ok()??;
    let content = node.get_attribute("content")?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
