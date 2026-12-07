//! Aplicacao (Fases 03-06): boot, gestos fullscreen/Pointer Lock, resize,
//! pausa por visibilidade, entrada (mouse look + WASD), metricas e o loop
//! de frames que alimenta o renderer WebGPU da Fase 06.
//!
//! Todo o estado vive em `Rc<RefCell<State>>` mantido vivo pelos proprios
//! closures de evento (ciclo intencional: o runtime dura enquanto a pagina).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, HtmlCanvasElement, Window};

use crate::audio::webaudio::WebAudioBackend;
use crate::browser_input::{BrowserInput, InputDiagnostics};
use crate::input::{MouseConfig, PlayerInputFrame, UserBindings};
use crate::loop_timing::{FixedStep, GameClock};
use crate::metrics::{FrameMetrics, FrameReport};
use crate::player::{PawnPhysics, PlayerMotion, PlayerState};
use crate::renderer::camera::Camera;
use crate::renderer::canvas2d::{Canvas, TextAlign};
use crate::renderer::gpu::{self, WgpuRenderer};
use crate::renderer::input::{CameraController, InputState};
use crate::renderer::options::RenderOptions;
use crate::renderer::scene::Scene;
use crate::sizing;

type StateRc = Rc<RefCell<State>>;
/// O closure de `requestAnimationFrame` mora FORA do `State` para o proprio
/// closure poder emprestar o estado sem auto-referencia.
type FrameCbRc = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

/// Tentativas de reentrada do Pointer Lock apos perda (evita loop infinito
/// quando o navegador recusa a requisicao).
const MAX_POINTER_LOCK_RETRIES: u32 = 3;

thread_local! {
    static STARTED: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

/// Ponto de entrada chamado por `postal2_start` (glue wasm-bindgen).
pub fn start(debug: bool) {
    if STARTED.with(|started| started.replace(true)) {
        web_sys::console::log_1(
            &"[Postal2WASM] postal2_start ja foi chamado; ignorando.".into(),
        );
        return;
    }

    let Some(window) = web_sys::window() else {
        web_sys::console::log_1(&"[Postal2WASM] window indisponivel.".into());
        return;
    };
    let Some(document) = window.document() else {
        web_sys::console::log_1(&"[Postal2WASM] document indisponivel.".into());
        return;
    };
    let Some(canvas_element) = document.get_element_by_id("canvas") else {
        web_sys::console::log_1(
            &"[Postal2WASM] elemento #canvas nao encontrado.".into(),
        );
        return;
    };
    let Ok(canvas) = canvas_element.dyn_into::<HtmlCanvasElement>() else {
        web_sys::console::log_1(&"[Postal2WASM] #canvas nao e um <canvas>.".into());
        return;
    };

    wasm_bindgen_futures::spawn_local(boot(window, document, canvas, debug));
}

async fn boot(window: Window, document: Document, canvas: HtmlCanvasElement, debug: bool) {
    // Tamanho inicial do buffer ANTES de qualquer getContext(...).
    let (bw, bh) = sizing::compute_backing_size(
        canvas.client_width(),
        canvas.client_height(),
        window.device_pixel_ratio(),
    );
    canvas.set_width(bw);
    canvas.set_height(bh);

    // Opcoes vem da query string (`?quality=low&fov=100&debug`); a
    // persistencia em INI/localStorage entra na Phase 09.
    let search = window
        .location()
        .search()
        .unwrap_or_default();
    let opts = RenderOptions::from_query(&search);
    if debug {
        web_sys::console::log_1(
            &format!(
                "[Postal2WASM] opcoes: res={} fov={} vsync={} quality={} msaa={} bloom={} capture={}",
                opts.internal_resolution_scale,
                opts.fov_deg,
                opts.vsync,
                opts.quality.name(),
                opts.msaa_samples,
                opts.bloom_enabled,
                opts.capture_frame
            )
            .into(),
        );
    }

    match WgpuRenderer::init(canvas.clone(), &opts).await {
        Ok(renderer) => {
            let state = Rc::new(RefCell::new(State::new(
                window, document, canvas, renderer, debug, opts,
            )));
            // A surface nasce 1x1 no init; ajusta para o tamanho real ja.
            state.borrow_mut().resize_to_fit();

            let frame_cb: FrameCbRc = Rc::new(RefCell::new(None));
            install_listeners(&state, &frame_cb);
            start_frame_loop(&state, &frame_cb);
        }
        Err(message) => {
            web_sys::console::log_1(
                &format!("[Postal2WASM] WebGPU indisponivel: {message}").into(),
            );
            gpu::draw_error_screen(&canvas, &window, &message);
        }
    }
}

struct State {
    window: Window,
    document: Document,
    canvas: HtmlCanvasElement,
    renderer: WgpuRenderer,
    debug: bool,
    opts: RenderOptions,

    metrics: FrameMetrics,
    last_time_ms: Option<f64>,
    paused: bool,
    frame_id: Option<i32>,

    pointer_lock_retries: u32,
    gamepad_was_pressed: bool,

    /// Camera UE2 (posicao + rotador) e controlador de entrada.
    camera: Camera,
    controller: CameraController,
    input: InputState,
    /// Cena de demonstracao da Fase 06 (BSP + malhas + particulas + HUD).
    scene: Scene,
    /// HUD base (sem as linhas de debug), clonado por frame.
    hud_base: Canvas,
    /// Estado do RNG deterministico das particulas.
    rng: u32,
    /// Tempo acumulado para animacao.
    elapsed: f32,

    hud_fps: f32,
    hud_ms: f32,

    // ---- Fase 07: input, fisica do jogador, loop fixo e audio ----
    /// Bindings do `User.ini` (`[Engine.Input]`) + defaults da Phase 07.
    bindings: UserBindings,
    /// Sensibilidade/inversao do mouse (Pointer Lock + `movementX/Y`).
    mouse_config: MouseConfig,
    /// Captura de teclado/mouse do navegador (listeners + Keyboard Lock).
    browser_input: Option<BrowserInput>,
    /// Fonte de eventos (`RawInput`) compartilhada com os listeners.
    input_shared: Option<Rc<RefCell<crate::browser_input::InputShared>>>,
    /// Fonte do ultimo frame ja consumido por `translate_frame`.
    pending_shots: u32,
    /// Fisica do jogador (WASD + pulo + colisao).
    motion: PlayerMotion,
    /// Acumulador de ticks fixos (60 Hz) + interpolacao do render.
    fixed_step: FixedStep,
    /// Relogio de jogo com pausa (aba oculta).
    clock: GameClock,
    /// Backend Web Audio (ausente se o navegador bloquear o `AudioContext`).
    audio: Option<WebAudioBackend>,
    /// Mixer puro (vozes 3D, pools por categoria, reverb de zona).
    mixer: crate::audio::AudioEngine,
    /// Frame de entrada consumido pelo proximo `simulate`.
    pending_frame: PlayerInputFrame,
    /// Diagnostico de entrada exibido no HUD de debug.
    input_diag: InputDiagnostics,

    /// Closures de eventos — mantidos vivos aqui.
    listeners: Vec<Closure<dyn FnMut(Event)>>,
    /// Nunca lido: o valor existe so para manter vivo o `ResizeObserver` e o
    /// closure dele (derrubar o Closure invalidaria a chamada do navegador).
    #[allow(dead_code)]
    resize_observer: Option<(web_sys::ResizeObserver, Closure<dyn FnMut(js_sys::Array)>)>,
    /// Registracoes `matchMedia("(resolution: ...dppx)")`, uma por dpr visto;
    /// nunca sao removidas para o closure nao morrer com a lista viva
    /// (tambem e keep-alive: o navegador segura a referencia JS).
    #[allow(dead_code)]
    dpr_registrations: Vec<(web_sys::MediaQueryList, Closure<dyn FnMut(Event)>)>,
}

impl State {
    fn new(
        window: Window,
        document: Document,
        canvas: HtmlCanvasElement,
        renderer: WgpuRenderer,
        debug: bool,
        opts: RenderOptions,
    ) -> Self {
        let scene = Scene::demo();
        let hud_base = scene.canvas.clone();
        // Camera no ponto de vista da demo, olhando para o centro da sala.
        let spawn = crate::renderer::scene::demo_camera_position(0.0);
        let dir = [-spawn[0], -spawn[1], -spawn[2] + 100.0];
        let rotation = crate::vm::value::vector_to_rotator(dir[0], dir[1], dir[2]);
        let mut camera = Camera::new(spawn, rotation);
        camera.fov_deg = opts.fov_deg;

        // Bindings da Phase 07: `[Engine.Input]` do `User.ini` + defaults.
        let mut bindings = UserBindings::new();
        bindings.apply_phase07_defaults();
        let mouse_config = MouseConfig::default();

        // Fisica: chao da cena de demonstracao + spawn na camera.
        let physics = PawnPhysics::default();
        let mut motion = PlayerMotion::new(physics);
        motion.add_box(crate::player::CollisionBox::floor(0.0));
        let feet = [spawn[0], spawn[1], spawn[2] - physics.eye_height];
        motion.current = PlayerState::spawn(feet, rotation);
        motion.previous = motion.current;

        // Audio: criado no boot; se o navegador bloquear (autoplay), o jogo
        // segue mudo e o motivo aparece no HUD de debug.
        let audio = match WebAudioBackend::new(None) {
            Ok(backend) => {
                backend.apply_settings(&crate::audio::MixerSettings::default());
                if debug {
                    web_sys::console::log_1(
                        &format!(
                            "[Postal2WASM] audio: {} ({} Hz, worklet={})",
                            backend.state(),
                            backend.sample_rate(),
                            backend.worklet_ready()
                        )
                        .into(),
                    );
                }
                Some(backend)
            }
            Err(e) => {
                web_sys::console::log_1(&format!("[Postal2WASM] audio mudo: {e}").into());
                None
            }
        };

        Self {
            window,
            document,
            canvas,
            renderer,
            debug,
            opts,
            metrics: FrameMetrics::new(1.0),
            last_time_ms: None,
            paused: false,
            frame_id: None,
            pointer_lock_retries: 0,
            gamepad_was_pressed: false,
            camera,
            controller: CameraController::default(),
            input: InputState::default(),
            scene,
            hud_base,
            rng: 0x1234_5678,
            elapsed: 0.0,
            hud_fps: 0.0,
            hud_ms: 0.0,
            bindings,
            mouse_config,
            browser_input: None,
            input_shared: None,
            pending_shots: 0,
            motion,
            fixed_step: FixedStep::at_60hz(),
            clock: GameClock::new(),
            audio,
            input_diag: InputDiagnostics::default(),
            mixer: crate::audio::AudioEngine::new(),
            pending_frame: PlayerInputFrame::default(),
            listeners: Vec::new(),
            resize_observer: None,
            dpr_registrations: Vec::new(),
        }
    }

    /// Primeiro gesto (clique/tecla/botao de gamepad): entra em fullscreen.
    /// O Pointer Lock e pedido no `fullscreenchange` em seguida.
    fn on_gesture(&mut self) {
        // Politica de autoplay: o `AudioContext` so sai de "suspended" depois
        // de um gesto do usuario.
        if let Some(audio) = self.audio.as_mut() {
            audio.resume();
            audio.try_create_worklet_node();
        }
        if self.document.fullscreen_element().is_some() {
            return;
        }
        if let Err(e) = self.canvas.request_fullscreen() {
            if self.debug {
                web_sys::console::log_1(
                    &format!("[Postal2WASM] requestFullscreen recusado: {e:?}").into(),
                );
            }
        }
    }

    fn request_pointer_lock(&mut self) {
        if self.document.pointer_lock_element().is_some() {
            self.pointer_lock_retries = 0;
            return;
        }
        if self.pointer_lock_retries >= MAX_POINTER_LOCK_RETRIES {
            return;
        }
        self.pointer_lock_retries += 1;
        // Pede o lock com `unadjustedMovement` (movimento cru) quando o
        // navegador suporta; cai para a chamada classica automaticamente.
        match self.browser_input.as_mut() {
            Some(bi) => {
                let canvas = self.canvas.clone();
                bi.request_pointer_lock(&canvas);
                if self.document.fullscreen_element().is_some() {
                    bi.request_keyboard_lock();
                }
            }
            None => self.canvas.request_pointer_lock(),
        }
    }

    /// `fullscreenchange`/`pointerlockchange`: (re)entra no Pointer Lock
    /// enquanto estiver em fullscreen e a aba visivel.
    fn on_pointer_lock_change(&mut self) {
        if self.document.pointer_lock_element().is_some() {
            self.pointer_lock_retries = 0;
            return;
        }
        // Perdeu o lock: solta as teclas para o jogador nao "andar sozinho".
        self.input.clear();
        if self.document.fullscreen_element().is_some() && !self.document.hidden() {
            self.request_pointer_lock();
        }
    }

    /// Tecla pressionada/solta (movimento da camera).
    fn on_key(&mut self, code: &str, pressed: bool) {
        // Fase 07: as teclas do jogo vem do `BrowserInput` (Key codes), nao
        // daqui; este caminho so alimenta a camera de depuracao antiga e os
        // atalhos de desenvolvimento.
        if self.input.apply_key(code, pressed) {
            return;
        }
        if pressed && code == "KeyR" {
            // Recarrega a cena de demonstracao (util para depurar).
            self.scene = Scene::demo();
            self.hud_base = self.scene.canvas.clone();
            self.motion.reset_level(
                vec![crate::player::CollisionBox::floor(0.0)],
                self.motion.current,
            );
        }
        if pressed && code == "Escape" {
            // `Esc` sai do Pointer Lock e volta o mouse para o menu.
            self.document.exit_pointer_lock();
        }
    }

    /// Mouse look com o Pointer Lock ativo.
    fn on_mouse_move(&mut self, movement_x: f64, movement_y: f64) {
        if self.document.pointer_lock_element().is_none() {
            return;
        }
        if !movement_x.is_finite() || !movement_y.is_finite() {
            return;
        }
        self.controller
            .mouse_look(&mut self.camera, movement_x as f32, movement_y as f32);
    }

    /// Pausa o loop (aba oculta): cancela o proximo `requestAnimationFrame`.
    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.input.clear();
        if let Some(id) = self.frame_id.take() {
            let _ = self.window.cancel_animation_frame(id);
        }
    }

    /// Retoma o loop (aba visivel): recalibra o tempo e o tamanho.
    /// Retorna `true` quando quem chamou precisa agendar um novo frame.
    fn resume(&mut self) -> bool {
        if !self.paused {
            return false;
        }
        self.paused = false;
        self.last_time_ms = None;
        self.metrics.reset();
        self.resize_to_fit();
        true
    }

    /// Sincroniza backing store (css * dpr) e a surface do WebGPU.
    fn resize_to_fit(&mut self) {
        let (w, h) = sizing::compute_backing_size(
            self.canvas.client_width(),
            self.canvas.client_height(),
            self.window.device_pixel_ratio(),
        );
        if self.canvas.width() != w {
            self.canvas.set_width(w);
        }
        if self.canvas.height() != h {
            self.canvas.set_height(h);
        }
        self.renderer.resize(w, h);
    }

    /// Atualiza o HUD do Canvas: linhas de debug (so com `?debug`) sobre o
    /// HUD base da cena.
    fn refresh_canvas(&mut self) {
        self.scene.canvas = self.hud_base.clone();
        if !self.debug {
            return;
        }
        let pos = self.camera.position;
        self.scene.canvas.draw_text(
            12.0,
            100.0,
            &format!("FPS {:.0}", self.hud_fps),
            1.0,
            [0.4, 1.0, 0.4, 1.0],
            TextAlign::Left,
        );
        self.scene.canvas.draw_text(
            12.0,
            120.0,
            &format!("MS {:.2}", self.hud_ms),
            1.0,
            [0.4, 1.0, 0.4, 1.0],
            TextAlign::Left,
        );
        let view = self.motion.current.view;
        let speed = self.motion.current.speed_2d();
        self.scene.canvas.draw_text(
            12.0,
            160.0,
            &format!("TICK {} ALPHA {:.2}", self.fixed_step.steps(), self.fixed_step.alpha()),
            1.0,
            [0.9, 0.9, 0.6, 1.0],
            TextAlign::Left,
        );
        self.scene.canvas.draw_text(
            12.0,
            180.0,
            &format!(
                "YAW {} PITCH {} SPD {:.0} AIR {} SHOTS {}",
                view.1,
                if view.0 > 32768 { view.0 - 65536 } else { view.0 },
                speed,
                !self.motion.current.grounded,
                self.motion.shots
            ),
            1.0,
            [0.9, 0.9, 0.6, 1.0],
            TextAlign::Left,
        );
        self.scene.canvas.draw_text(
            12.0,
            200.0,
            &format!(
                "AUDIO {} voices={} voices_aud={} key={} raw={}",
                self.audio.as_ref().map(|a| a.state()).unwrap_or("off"),
                self.mixer.voices().len(),
                self.audio.as_ref().map(|a| a.ready_buffers()).unwrap_or(0),
                self.input_diag.last_key,
                self.input_diag.raw_mouse,
            ),
            1.0,
            [0.7, 0.85, 1.0, 1.0],
            TextAlign::Left,
        );
        self.scene.canvas.draw_text(
            12.0,
            140.0,
            &format!("POS {:.0} {:.0} {:.0}", pos[0], pos[1], pos[2]),
            1.0,
            [0.7, 0.9, 1.0, 1.0],
            TextAlign::Left,
        );
    }

    /// Consome os eventos acumulados desde o ultimo frame e traduz nos eixos
    /// do `PlayerInput` (`aBaseY`, `aStrafe`, `aMouseX/Y`) + execs de borda.
    fn take_input_frame(&mut self) -> PlayerInputFrame {
        let Some(shared) = self.input_shared.clone() else {
            return PlayerInputFrame::default();
        };
        let mut s = shared.borrow_mut();
        let frame = crate::input::translate_frame(&s.raw, &self.bindings, &self.mouse_config);
        // O mouse so conta com o Pointer Lock ativo: sem lock o `mousemove`
        // nao tem `movementX/Y` util e o jogador nao deve girar ao clicar no
        // menu.
        if self.document.pointer_lock_element().is_none() {
            // Mantem teclas/ações, zera so o olhar.
            let mut f = frame;
            f.mouse_x = 0.0;
            f.mouse_y = 0.0;
            s.raw.end_frame();
            return f;
        }
        s.raw.end_frame();
        frame
    }

    /// Passo fixo da simulacao (60 Hz): fisica do jogador + audio.
    ///
    /// `dt` e sempre `fixed_step.dt()` — nunca o delta do frame — o que
    /// garante que a simulacao nao dependa da taxa de quadros (sem
    /// dessincronia de tick).
    fn simulate(&mut self, dt: f32) {
        let frame = std::mem::take(&mut self.pending_frame);
        self.motion.step(dt, &frame);
        // Audio: uma passada de mixagem por tick, com o listener na camera.
        let listener = crate::audio::Listener::from_camera(
            self.motion.interpolated_eye(1.0),
            self.motion.current.view,
        );
        if let Some(audio) = self.audio.as_mut() {
            audio.set_listener(&listener);
        }
        // Disparos: uma voz de tiro por borda (prova o caminho de SFX 3D).
        for _ in 0..self.pending_shots.min(4) {
            self.play_test_shot();
        }
        self.pending_shots = 0;
    }

    /// Toca a voz de tiro (asset sintetico enquanto o mapa real nao carrega).
    ///
    /// Prova o caminho completo de SFX: `Voice` 3D -> mixer (prioridade,
    /// distancia, pan) -> snapshot -> `AudioParam`s do grafo Web Audio.
    fn play_test_shot(&mut self) {
        let listener = crate::audio::Listener::from_camera(
            self.motion.current.eye(&self.motion.physics),
            self.motion.current.view,
        );
        self.mixer.play(
            crate::audio::Voice::new(
                self.mixer.next_voice_hint(),
                "Weapons/Shotgun.uax",
                crate::audio::AudioCategory::Sfx,
            )
            .at(
                listener.position[0],
                listener.position[1],
                listener.position[2],
            )
            .with_radius(1500.0),
        );
    }

    fn on_frame(&mut self, now_ms: f64) {
        let dt = match self.last_time_ms {
            Some(prev) if now_ms > prev => (now_ms - prev) * 0.001,
            _ => 0.0,
        };
        self.last_time_ms = Some(now_ms);
        self.elapsed += dt.min(0.1) as f32;

        if dt > 0.0 {
            if let Some(report) = self.metrics.push(dt) {
                self.hud_fps = report.fps;
                self.hud_ms = report.frame_ms;
                self.publish_metrics(&report);
                if self.debug {
                    web_sys::console::log_1(
                        &format!(
                            "[Postal2WASM] fps={:.1} frame_ms={:.2} max_ms={:.2} frames={}",
                            report.fps, report.frame_ms, report.max_frame_ms, report.frames
                        )
                        .into(),
                    );
                }
            }
        }

        self.poll_gamepad_gesture();

        // --- Fase 07: entrada -> simulacao de passo fixo -> interpolacao ---
        self.pending_frame = self.take_input_frame();
        // Recuo por tiro (aplicado uma vez por borda, nao por tick).
        let shots = self
            .pending_frame
            .actions
            .iter()
            .filter(|a| {
                matches!(
                    a,
                    crate::input::Command::Fire | crate::input::Command::AltFire
                )
            })
            .count() as u32;
        self.pending_shots = shots;

        // Tempo de jogo: pausado nao avanca (aba oculta nao "pula" o mundo).
        let game_dt = self.clock.advance(dt);
        // O acumulador e separado do resto do estado para o closure poder
        // simular: `fixed_step` (mut) + `self` (mut) no mesmo `run`.
        let steps = self.fixed_step.advance(game_dt);
        let tick_dt = self.fixed_step.dt() as f32;
        for _ in 0..steps {
            self.simulate(tick_dt);
            self.fixed_step.commit_step();
        }

        // Render: interpola entre os dois ultimos ticks.
        let alpha = self.fixed_step.alpha();
        self.camera.fov_deg = self.opts.fov_deg;
        crate::player_camera::sync_camera(&mut self.camera, &self.motion, alpha);
        crate::player_camera::apply_bob(&mut self.camera, &self.motion);
        if shots > 0 {
            crate::player_camera::apply_recoil(&mut self.camera, (shots * 90) as i32);
        }

        // Audio: aplica o snapshot do mixer no grafo Web Audio.
        self.update_audio(dt_f32(dt));
        if let Some(bi) = self.browser_input.as_ref() {
            self.input_diag = bi.diagnostics();
        }

        // Particulas: integra e re-bakeia billboards com os eixos da camera.
        let right = self.camera.right();
        let up = self.camera.up();
        let mut rng_state = self.rng;
        {
            let mut rng = || {
                rng_state = rng_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (rng_state >> 8) as f32 / 16_777_216.0
            };
            self.scene
                .update_particles(dt_f32(dt), &mut rng, right, up);
        }
        self.rng = rng_state;

        self.refresh_canvas();

        if let Err(e) = self
            .renderer
            .render(&self.scene, &self.camera, self.elapsed)
        {
            web_sys::console::log_1(&format!("[Postal2WASM] render: {e}").into());
        }

        // `?capture=1`: publica o resumo dos pixels do frame composto.
        if let Some(stats) = self.renderer.poll_capture() {
            self.publish_capture(&stats);
        }
    }

    /// Aplica o resultado da mixagem (ganho/pan por voz, reverb, musica) no
    /// backend Web Audio. Sem backend (autoplay bloqueado) nada acontece.
    fn update_audio(&mut self, dt: f32) {
        let listener = crate::audio::Listener::from_camera(
            self.motion.current.eye(&self.motion.physics),
            self.motion.current.view,
        );
        let snapshot = self.mixer.mix_step(dt, &listener, &[]);
        if let Some(audio) = self.audio.as_mut() {
            audio.set_listener(&listener);
            audio.apply_snapshot(&snapshot, &self.mixer);
            audio.apply_music(&snapshot);
            audio.set_reverb(&snapshot.reverb);
            audio.apply_settings(&self.mixer.settings);
        }
    }

    /// Borda de descida do botao de gamepad conta como gesto de fullscreen.
    fn poll_gamepad_gesture(&mut self) {
        let pressed = gamepad_any_button_pressed(&self.window);
        if pressed && !self.gamepad_was_pressed {
            self.on_gesture();
        }
        self.gamepad_was_pressed = pressed;
    }

    /// Publica `globalThis.__POSTAL2_CAPTURE__` com o resumo do frame lido da
    /// GPU (`?capture=1`). Os testes de fumaca usam isso para provar que o
    /// renderer desenhou de verdade, e nao apenas que o loop roda.
    fn publish_capture(&self, stats: &crate::renderer::capture::PixelStats) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), value);
        };
        set("width", &JsValue::from(stats.width));
        set("height", &JsValue::from(stats.height));
        set("meanLuma", &JsValue::from(stats.mean_luma));
        set("distinctColors", &JsValue::from(stats.distinct_colors));
        set("litPercent", &JsValue::from(stats.lit_percent));
        set("samples", &JsValue::from(stats.samples));
        set(
            "rendered",
            &JsValue::from_bool(crate::renderer::capture::looks_rendered(stats)),
        );
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_CAPTURE__"),
            &obj,
        );
        if self.debug {
            web_sys::console::log_1(
                &format!(
                    "[Postal2WASM] captura: {}x{} luma={} cores={} acesos={}% renderizou={}",
                    stats.width,
                    stats.height,
                    stats.mean_luma,
                    stats.distinct_colors,
                    stats.lit_percent,
                    crate::renderer::capture::looks_rendered(stats),
                )
                .into(),
            );
        }
    }

    /// Publica `globalThis.__POSTAL2_METRICS__` (invisivel; util para debug
    /// e testes). O log no console so acontece com `?debug`.
    fn publish_metrics(&self, report: &FrameReport) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), value);
        };
        set("fps", &JsValue::from_f64(report.fps as f64));
        set("frameMs", &JsValue::from_f64(report.frame_ms as f64));
        set("maxFrameMs", &JsValue::from_f64(report.max_frame_ms as f64));
        set("frames", &JsValue::from(report.frames));
        let (w, h) = self.renderer.size();
        set("width", &JsValue::from(w));
        set("height", &JsValue::from(h));
        set("dpr", &JsValue::from_f64(self.window.device_pixel_ratio()));
        set(
            "fullscreen",
            &JsValue::from_bool(self.document.fullscreen_element().is_some()),
        );
        set(
            "pointerLock",
            &JsValue::from_bool(self.document.pointer_lock_element().is_some()),
        );
        set("paused", &JsValue::from_bool(self.paused));
        // Fase 07: prova instrumentada de input/loop/audio.
        set("tickHz", &JsValue::from_f64(1.0 / self.fixed_step.dt() as f64));
        set("ticks", &JsValue::from(self.fixed_step.steps()));
        set(
            "droppedSteps",
            &JsValue::from(self.fixed_step.dropped_steps() as u32),
        );
        set("alpha", &JsValue::from_f64(self.fixed_step.alpha() as f64));
        set("shots", &JsValue::from(self.motion.shots as u32));
        set("jumps", &JsValue::from(self.motion.jumps as u32));
        set(
            "moving",
            &JsValue::from_bool(self.motion.current.speed_2d() > 1.0),
        );
        set("grounded", &JsValue::from_bool(self.motion.current.grounded));
        set("voiceCount", &JsValue::from(self.mixer.voices().len() as u32));
        set(
            "audioState",
            &JsValue::from_str(self.audio.as_ref().map(|a| a.state()).unwrap_or("off")),
        );
        set(
            "worklet",
            &JsValue::from_bool(self.audio.as_ref().is_some_and(|a| a.worklet_ready())),
        );
        set("rawMouse", &JsValue::from_bool(self.input_diag.raw_mouse));
        set(
            "keyboardLock",
            &JsValue::from_bool(self.input_diag.keyboard_lock),
        );
        set("meshCount", &JsValue::from(self.scene.meshes.len() as u32));
        // Estado da leitura de pixels (`?capture=1`): off/requested/pending/
        // done/failed. O smoke test do CI usa isso para diagnosticar.
        set(
            "capture",
            &JsValue::from_str(self.renderer.capture_state().name()),
        );
        set(
            "camera",
            &js_sys::Array::of3(
                &JsValue::from_f64(self.camera.position[0] as f64),
                &JsValue::from_f64(self.camera.position[1] as f64),
                &JsValue::from_f64(self.camera.position[2] as f64),
            ),
        );
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_METRICS__"),
            &obj,
        );
    }
}

fn debug_logging(state: &State) -> bool {
    state.debug
}

/// Pede o Pointer Lock com movimento cru e, em fullscreen, a Keyboard Lock.
fn enter_game_input(state: &StateRc) {
    let mut st = state.borrow_mut();
    let canvas = st.canvas.clone();
    let fullscreen = st.document.fullscreen_element().is_some();
    match st.browser_input.as_mut() {
        Some(bi) => {
            bi.request_pointer_lock(&canvas);
            if fullscreen {
                bi.request_keyboard_lock();
            }
        }
        None => canvas.request_pointer_lock(),
    }
}

/// Delta de tempo do frame em `f32`, limitado a 100 ms.
fn dt_f32(dt: f64) -> f32 {
    if dt.is_finite() && dt > 0.0 {
        dt.min(0.1) as f32
    } else {
        0.0
    }
}

fn gamepad_any_button_pressed(window: &Window) -> bool {
    let Ok(pads) = window.navigator().get_gamepads() else {
        return false;
    };
    for pad in pads.iter() {
        let Ok(pad) = pad.dyn_into::<web_sys::Gamepad>() else {
            continue;
        };
        for button in pad.buttons().iter() {
            let Ok(button) = button.dyn_into::<web_sys::GamepadButton>() else {
                continue;
            };
            if button.pressed() {
                return true;
            }
        }
    }
    false
}

fn on_event(
    target: &EventTarget,
    name: &str,
    cb: Closure<dyn FnMut(Event)>,
    store: &mut Vec<Closure<dyn FnMut(Event)>>,
) {
    match target.add_event_listener_with_callback(name, cb.as_ref().unchecked_ref()) {
        Ok(()) => store.push(cb),
        Err(e) => web_sys::console::log_1(
            &format!("[Postal2WASM] falha ao registrar '{name}': {e:?}").into(),
        ),
    }
}

fn install_listeners(state: &StateRc, frame_cb: &FrameCbRc) {
    let mut st = state.borrow_mut();
    let window = st.window.clone();
    let document = st.document.clone();
    let canvas = st.canvas.clone();

    // Gesto de fullscreen: clique.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_gesture();
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "click",
            cb,
            &mut st.listeners,
        );
    }

    // Teclado: movimento da camera + gesto de fullscreen na primeira tecla.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let pressed = event
                .dyn_ref::<web_sys::KeyboardEvent>()
                .map(|e| !e.repeat())
                .unwrap_or(true);
            let code = event
                .dyn_ref::<web_sys::KeyboardEvent>()
                .map(|e| e.code())
                .unwrap_or_default();
            let mut g = s.borrow_mut();
            if pressed {
                g.on_gesture();
            }
            g.on_key(&code, pressed);
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "keydown",
            cb,
            &mut st.listeners,
        );
    }
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() {
                let code = key.code();
                s.borrow_mut().on_key(&code, false);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "keyup",
            cb,
            &mut st.listeners,
        );
    }

    // Mouse look (so com Pointer Lock ativo).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() {
                let (dx, dy) = (mouse.movement_x() as f64, mouse.movement_y() as f64);
                s.borrow_mut().on_mouse_move(dx, dy);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "mousemove",
            cb,
            &mut st.listeners,
        );
    }

    // Entrou em fullscreen -> Pointer Lock em seguida; transicao tambem
    // dispara reavaliacao de tamanho.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let mut g = s.borrow_mut();
            if g.document.fullscreen_element().is_some() {
                g.request_pointer_lock();
            }
            g.resize_to_fit();
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "fullscreenchange",
            cb,
            &mut st.listeners,
        );
    }

    // Perdeu o Pointer Lock com fullscreen ativo -> reentra (com limite).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().on_pointer_lock_change();
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "pointerlockchange",
            cb,
            &mut st.listeners,
        );
    }

    // Aba oculta -> pausa; aba visivel -> retoma (e reagendar o loop).
    {
        let s = state.clone();
        let s_resume = state.clone();
        let cb_holder = frame_cb.clone();
        let w = window.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let need_schedule = {
                let mut g = s.borrow_mut();
                if g.document.hidden() {
                    g.pause();
                    false
                } else {
                    g.resume()
                }
            };
            if need_schedule {
                schedule_frame(&w, &s_resume, &cb_holder);
            }
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "visibilitychange",
            cb,
            &mut st.listeners,
        );
    }

    // Janela redimensionada.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().resize_to_fit();
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "resize",
            cb,
            &mut st.listeners,
        );
    }

    // Qualquer mudanca de caixa do canvas (inclui fullscreen).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(js_sys::Array)>::new(move |_: js_sys::Array| {
            s.borrow_mut().resize_to_fit();
        });
        match web_sys::ResizeObserver::new(cb.as_ref().unchecked_ref()) {
            Ok(observer) => {
                observer.observe(&canvas);
                st.resize_observer = Some((observer, cb));
            }
            Err(e) => web_sys::console::log_1(
                &format!("[Postal2WASM] ResizeObserver indisponivel: {e:?}").into(),
            ),
        }
    }

    // Fase 07: captura de teclado/mouse do navegador (Key codes independentes
    // de layout, `movementX/Y` cru, `wheel`, blur e eventos de Pointer Lock).
    {
        let mouse_config = st.mouse_config;
        let browser_input = BrowserInput::install(&window, &document, mouse_config);
        st.input_shared = Some(browser_input.shared());
        if debug_logging(&st) {
            let d = browser_input.diagnostics();
            web_sys::console::log_1(
                &format!(
                    "[Postal2WASM] input: pointerLock={} keyboardLock={} (indisponivel={})",
                    d.pointer_locked, d.keyboard_lock, d.keyboard_lock_unavailable
                )
                .into(),
            );
            for line in crate::browser_input::NON_CAPTURABLE_KEYS {
                web_sys::console::log_1(
                    &format!("[Postal2WASM] tecla nao bloqueavel: {line}").into(),
                );
            }
        }
        st.browser_input = Some(browser_input);
    }
    // Keyboard Lock ao entrar em fullscreen (best effort: Firefox/Safari nao
    // implementam; sem ela o jogo continua funcionando, so `Tab` escapa).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let mut g = s.borrow_mut();
            if g.document.fullscreen_element().is_some() {
                if let Some(bi) = g.browser_input.as_mut() {
                    bi.request_keyboard_lock();
                }
            }
        });
        on_event(
            document.unchecked_ref::<EventTarget>(),
            "fullscreenchange",
            cb,
            &mut st.listeners,
        );
    }

    // devicePixelRatio (zoom/monitor diferente) — fora do borrow antes de
    // registrar, porque ele tambem faz borrow do state.
    drop(st);
    install_dpr_watch(state);
}

/// Observa mudanca de `devicePixelRatio` via `matchMedia`; ao disparar,
/// reaplica o resize e re-armena para o novo dpr.
fn install_dpr_watch(state: &StateRc) {
    let mql = {
        let st = state.borrow();
        let dpr = st.window.device_pixel_ratio();
        let query = format!("(resolution: {dpr}dppx)");
        match st.window.match_media(&query) {
            Ok(Some(mql)) => mql,
            _ => return,
        }
    };

    let s = state.clone();
    let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
        s.borrow_mut().resize_to_fit();
        install_dpr_watch(&s);
    });
    match mql.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref()) {
        Ok(()) => state.borrow_mut().dpr_registrations.push((mql, cb)),
        Err(e) => web_sys::console::log_1(
            &format!("[Postal2WASM] falha ao observar devicePixelRatio: {e:?}").into(),
        ),
    }
}

fn schedule_frame(window: &Window, state: &StateRc, frame_cb: &FrameCbRc) {
    let result = {
        let cb = frame_cb.borrow();
        match cb.as_ref() {
            Some(callback) => window.request_animation_frame(callback.as_ref().unchecked_ref()),
            None => return,
        }
    };
    match result {
        Ok(id) => {
            if let Ok(mut st) = state.try_borrow_mut() {
                st.frame_id = Some(id);
            }
        }
        Err(e) => web_sys::console::log_1(
            &format!("[Postal2WASM] requestAnimationFrame falhou: {e:?}").into(),
        ),
    }
}

fn start_frame_loop(state: &StateRc, frame_cb: &FrameCbRc) {
    let window = state.borrow().window.clone();
    let window_in_loop = window.clone();
    let s = state.clone();
    let cb_holder = frame_cb.clone();

    let closure = Closure::<dyn FnMut(f64)>::new(move |now_ms: f64| {
        let keep_going = {
            let mut st = match s.try_borrow_mut() {
                Ok(st) => st,
                Err(_) => return,
            };
            if st.paused {
                false
            } else {
                st.on_frame(now_ms);
                !st.paused
            }
        };
        if !keep_going {
            return;
        }
        let scheduled = {
            let cb = cb_holder.borrow();
            match cb.as_ref() {
                Some(callback) => {
                    window_in_loop
                        .request_animation_frame(callback.as_ref().unchecked_ref())
                        .ok()
                }
                None => None,
            }
        };
        if let Some(id) = scheduled {
            if let Ok(mut st) = s.try_borrow_mut() {
                st.frame_id = Some(id);
            }
        }
    });

    *frame_cb.borrow_mut() = Some(closure);
    schedule_frame(&window, state, frame_cb);
}
