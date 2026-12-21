//! Aplicacao (Fases 03-07): boot, gestos fullscreen/Pointer Lock, resize,
//! pausa por visibilidade, entrada, audio e o **loop de tick fixo** que
//! alimenta a simulacao (Fase 07) e o renderer WebGPU (Fase 06).
//!
//! ```text
//! requestAnimationFrame ──► GameClock::advance(dt_parede)
//!        │                        │ steps (30/60 Hz)
//!        │                        ├─► InputSource::begin_tick/process
//!        │                        ├─► PlayerSession::tick (fisica/tiro)
//!        │                        └─► AudioDriver::frame
//!        └──► render (alpha de interpolacao) ──► WgpuRenderer
//! ```
//!
//! Todo o estado vive em `Rc<RefCell<State>>` mantido vivo pelos proprios
//! closures de evento (ciclo intencional: o runtime dura enquanto a pagina).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, HtmlCanvasElement, Window};

use crate::audio::browser::WebAudioConfig;
use crate::audio::driver::AudioDriver;
use crate::game_loop::{FrameSteps, GameClock, SUPPORTED_TICK_RATES};
use crate::input::browser::{decide_key_capture, should_lock_keyboard, InputEvent, MouseButton};
use crate::input::inject::{inject_into_vm, ExecRequest, InputSource};
use crate::metrics::{FrameMetrics, FrameReport};
use crate::player::movement::SimpleWorld;
use crate::player::session::{weapon_for_class, PlayerSession, SessionConfig};
use crate::renderer::camera::Camera;
use crate::renderer::canvas2d::{Canvas, TextAlign};
use crate::renderer::gpu::{self, WgpuRenderer};
use crate::renderer::input::CameraController;
use crate::renderer::options::RenderOptions;
use crate::renderer::scene::Scene;
use crate::sizing;
use crate::vm::value::UValue;
use crate::vm::VirtualMachine;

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
pub fn start(debug: bool, assets: Vec<(String, Vec<u8>)>) {
    if STARTED.with(|started| started.replace(true)) {
        web_sys::console::log_1(&"[Postal2WASM] postal2_start ja foi chamado; ignorando.".into());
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
        web_sys::console::log_1(&"[Postal2WASM] elemento #canvas nao encontrado.".into());
        return;
    };
    let Ok(canvas) = canvas_element.dyn_into::<HtmlCanvasElement>() else {
        web_sys::console::log_1(&"[Postal2WASM] #canvas nao e um <canvas>.".into());
        return;
    };

    wasm_bindgen_futures::spawn_local(boot(window, document, canvas, debug, assets));
}

async fn boot(
    window: Window,
    document: Document,
    canvas: HtmlCanvasElement,
    debug: bool,
    assets: Vec<(String, Vec<u8>)>,
) {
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
    let search = window.location().search().unwrap_or_default();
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
                window, document, canvas, renderer, debug, opts, assets,
            )));
            // A surface nasce 1x1 no init; ajusta para o tamanho real ja.
            state.borrow_mut().resize_to_fit();

            let frame_cb: FrameCbRc = Rc::new(RefCell::new(None));
            install_listeners(&state, &frame_cb);
            // Fase 07: decodifica os assets de audio do VFS antes de liberar o
            // loop. O `await` roda com o `State` **solto** (o grafo Web Audio
            // mora em `Rc` proprio), entao os eventos do DOM nao colidem com o
            // `RefCell` do app.
            prime_audio(&state, &frame_cb).await;
            // Fase 07: VM opcional (scripts do site + mapa) — a demo segue
            // funcionando quando o bundle nao traz scripts/mapa.
            boot_game_vm(&state);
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
    /// `navigator.keyboard.lock()` ja pedido neste fullscreen.
    keyboard_locked: bool,

    /// Camera UE2 (posicao + rotador) e controlador de entrada da Fase 06.
    camera: Camera,
    controller: CameraController,
    /// Cena de demonstracao da Fase 06 (BSP + malhas + particulas + HUD).
    scene: Scene,
    /// HUD base (sem as linhas de debug), clonado por frame.
    hud_base: Canvas,
    /// Estado do RNG deterministico das particulas.
    rng: u32,
    /// Tempo acumulado para animacao.
    elapsed: f32,

    // ---- Fase 07: tick fixo, entrada de jogo, jogador e audio ----
    /// Relogio de passos fixos (30/60 Hz) + `alpha` de interpolacao.
    clock: GameClock,
    /// Entrada do jogo: binds `[Engine.Input]`, mouse look e fila de eventos.
    input_source: InputSource,
    /// Sessao do jogador (fisica do `Pawn`, armas, mira, camera).
    session: PlayerSession,
    /// Colisor do mapa de demonstracao (`SimpleWorld`); o BSP real da Fase 08
    /// substitui sem mudar a assinatura.
    sim_world: SimpleWorld,
    /// Audio: Web Audio (`AudioContext` + `AudioWorklet`) + mixer.
    audio: AudioDriver,
    /// VM do jogo (Fase 05). Sem mapa carregado ela fica `None`; quando
    /// presente, a entrada e injetada no `PlayerController` a cada tick.
    vm: Option<VirtualMachine>,
    /// VFS em camadas (`ModsOpfs` -> `SiteAssets` -> `SiteScripts`), dono dos
    /// pacotes que a VM/audio leem.
    vfs: crate::vfs::Vfs,
    /// Ultimo `TickReport` (HUD de debug/testes).
    last_tick: Option<crate::player::session::TickReport>,
    /// `true` depois do primeiro passo de simulacao (o render interpola).
    simulated_once: bool,
    hud_fps: f32,
    hud_ms: f32,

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
        assets: Vec<(String, Vec<u8>)>,
    ) -> Self {
        let scene = Scene::demo();
        let hud_base = scene.canvas.clone();
        // Camera no ponto de vista da demo, olhando para o centro da sala.
        let spawn = crate::renderer::scene::demo_camera_position(0.0);
        let dir = [-spawn[0], -spawn[1], -spawn[2] + 100.0];
        let rotation = crate::vm::value::vector_to_rotator(dir[0], dir[1], dir[2]);
        let mut camera = Camera::new(spawn, rotation);
        camera.fov_deg = opts.fov_deg;

        // ---- Fase 07: relogio fixo, entrada, jogador e audio ----
        // A taxa de tick vem de `?tick=30|60` (default 60 Hz).
        let clock = GameClock::new(tick_rate_from_query(&window));
        let mut input_source = InputSource::new();
        input_source.desired_fov = opts.fov_deg;
        let mut session = PlayerSession::new(SessionConfig::default());
        // Spawn no ponto de vista da cena demo, olhando para o centro da sala.
        let ground = [spawn[0], spawn[1], 0.0];
        session.spawn(ground, rotation);
        session.set_weapon(weapon_for_class("Pistol"));
        // Alvos do mundo de demonstracao: a caixa central (nao danificavel)
        // e um "dude" ficticio para provar o raycast/auto-aim no smoke test.
        session.targets.push(crate::player::session::target_box(
            "Crate",
            [200.0, 0.0, 50.0],
            50.0,
            false,
        ));
        session.targets.push(crate::player::session::target_box(
            "Dude",
            [-200.0, 0.0, 90.0],
            40.0,
            true,
        ));
        let sim_world = SimpleWorld::room();
        let audio = AudioDriver::new(&document, WebAudioConfig::default(), debug);
        if debug {
            web_sys::console::log_1(
                &format!(
                    "[Postal2WASM] tick={}Hz audio={} keyboardLock={}",
                    clock.tick_hz(),
                    audio.is_available(),
                    should_lock_keyboard(false, false)
                )
                .into(),
            );
        }

        let mut vfs = crate::vfs::Vfs::new();
        for (path, bytes) in assets {
            let layer = if path.to_ascii_lowercase().starts_with("scripts/") {
                crate::vfs::VfsLayer::SiteScripts
            } else {
                crate::vfs::VfsLayer::SiteAssets
            };
            vfs.mount(layer, &path, bytes);
        }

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
            keyboard_locked: false,
            camera,
            controller: CameraController::default(),
            scene,
            hud_base,
            rng: 0x1234_5678,
            elapsed: 0.0,
            clock,
            input_source,
            session,
            sim_world,
            audio,
            vm: None,
            vfs,
            last_tick: None,
            simulated_once: false,
            hud_fps: 0.0,
            hud_ms: 0.0,
            listeners: Vec::new(),
            resize_observer: None,
            dpr_registrations: Vec::new(),
        }
    }

    /// Primeiro gesto (clique/tecla/botao de gamepad): entra em fullscreen.
    /// O Pointer Lock e pedido no `fullscreenchange` em seguida.
    fn on_gesture(&mut self) {
        // Primeiro gesto do usuario: libera o autoplay do Web Audio.
        if !self.audio.is_unlocked() {
            self.audio.unlock();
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
        self.canvas.request_pointer_lock();
    }

    /// Pede a `Keyboard Lock API` (`navigator.keyboard.lock()`) quando
    /// disponivel e em fullscreen.
    ///
    /// Sem a API (Firefox/Safari) nada acontece: o fallback documentado e que
    /// `Tab`, `F5`, `Ctrl+W`/`Ctrl+T`/`Ctrl+R` continuam sendo do navegador.
    /// Com a API, `Esc`/`Tab`/teclas de sistema passam a chegar no jogo.
    fn request_keyboard_lock(&mut self) {
        if self.keyboard_locked || !should_lock_keyboard(true, self.keyboard_locked) {
            return;
        }
        let navigator = self.window.navigator();
        let Ok(keyboard) = js_sys::Reflect::get(navigator.as_ref(), &JsValue::from_str("keyboard"))
        else {
            return;
        };
        if keyboard.is_undefined() || keyboard.is_null() {
            return;
        }
        let Ok(lock) = js_sys::Reflect::get(&keyboard, &JsValue::from_str("lock")) else {
            return;
        };
        let Some(lock) = lock.dyn_ref::<js_sys::Function>() else {
            return;
        };
        let codes = js_sys::Array::new();
        for code in crate::input::browser::KEYBOARD_LOCK_KEYS {
            codes.push(&JsValue::from_str(code));
        }
        if lock.call1(&keyboard, &codes).is_ok() {
            self.keyboard_locked = true;
            if self.debug {
                web_sys::console::log_1(
                    &format!(
                        "[Postal2WASM] Keyboard Lock ativa ({} teclas)",
                        codes.length()
                    )
                    .into(),
                );
            }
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
        self.input_source.release_all();
        if self.document.fullscreen_element().is_some() && !self.document.hidden() {
            self.request_pointer_lock();
        }
    }

    /// Tecla pressionada/solta: vai para o `InputSource` (Fase 07), que a
    /// traduz em `EInputKey` -> `GameAction` no proximo tick.
    ///
    /// Teclas reservadas do navegador (`Tab`/`F5`/`Ctrl+W`/...) nao sao
    /// bloqueaveis: o `decide_key_capture` documenta o comportamento e so
    /// chamamos `preventDefault` quando o Pointer Lock esta ativo.
    fn on_key(
        &mut self,
        code: &str,
        pressed: bool,
        repeat: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
    ) {
        let pointer_locked = self.document.pointer_lock_element().is_some();
        let capture = decide_key_capture(code, ctrl, alt, meta, pointer_locked, false);
        if capture.send_to_game {
            if repeat {
                // Repeticao do navegador nao re-dispara bordas.
            } else {
                self.input_source.push_key_code(code, pressed);
            }
        }
        // `Esc` com menu aberto/fullscreen: sai do fullscreen (o handler do
        // navegador ja faz isso; aqui apenas paramos o movimento).
        if pressed && !repeat && code == "Escape" && !pointer_locked {
            self.input_source.release_all();
        }
    }

    /// Mouse look com o Pointer Lock ativo (`movementX/Y` crus).
    fn on_mouse_move(&mut self, movement_x: f64, movement_y: f64) {
        if self.document.pointer_lock_element().is_none() {
            return;
        }
        if !movement_x.is_finite() || !movement_y.is_finite() {
            return;
        }
        self.input_source.add_look(movement_x, movement_y);
        // A camera da Fase 06 (voo livre) continua acompanhando para o HUD e
        // para o `?debug`; o jogo usa a camera da `PlayerSession`.
        self.controller
            .mouse_look(&mut self.camera, movement_x as f32, movement_y as f32);
    }

    /// Botao do mouse (fire/altfire/use) para a fila do `InputSource`.
    fn on_mouse_button(&mut self, button: u16, pressed: bool) {
        if self.document.pointer_lock_element().is_none() {
            return;
        }
        if let Some(button) = MouseButton::from_dom(button) {
            self.input_source
                .push(InputEvent::Mouse { button, pressed });
        }
    }

    /// Roda do mouse: troca de arma (`NextWeapon`/`PrevWeapon`).
    fn on_wheel(&mut self, delta_y: f64, delta_mode: u32) {
        if self.document.pointer_lock_element().is_none() {
            return;
        }
        if !delta_y.is_finite() || delta_y == 0.0 {
            return;
        }
        // Normaliza `deltaMode` para "notches": 0 = pixels, 1 = linhas,
        // 2 = paginas. Um notch de mouse tipico vale ~100 px, 1 linha ou
        // 1 pagina; o `MouseLook` conta 1 notch como 1 passo de arma.
        let notches = match delta_mode {
            0 => (delta_y / 100.0) as f32,
            2 => (delta_y * 3.0) as f32,
            _ => delta_y as f32,
        };
        // Um mouse de verdade so troca de arma por notch inteiro; trackpads
        // emitem valores fracionarios e o acumulador do `MouseLook` fecha o
        // passo quando passar de 0.5.
        self.input_source.add_wheel(notches);
    }

    /// Executa uma acao `exec` no `PlayerController` (Jump/Fire/Reload/...).
    ///
    /// Sem VM carregada (demo da Fase 07) a acao e resolvida no
    /// `PlayerSession`; com VM, a funcao real do `.uc` roda e a fisica do
    /// motor continua sendo a do Rust.
    fn run_exec(&mut self, exec: &ExecRequest, jump: &mut bool) {
        let name = match exec {
            ExecRequest::Call(name) => name.clone(),
            ExecRequest::Console(_command) => {
                // Comandos de console da Fase 05 entram no `console_command`.
                if let Some(vm) = &mut self.vm {
                    // Sem `Vfs` mutavel aqui: os comandos de console que
                    // precisam dele rodam no `boot`/save game da Fase 08.
                    let _ = vm;
                }
                return;
            }
        };
        // Efeitos locais imediatos (nao dependem da VM).
        match name.as_str() {
            "Jump" => *jump = true,
            "Reload" => {
                self.session.reload();
            }
            _ => {}
        }
        // Funcao real do `.uc` (o `PlayerController.Fire/Jump/Use/...`), quando
        // ha mapa carregado. A fisica do motor continua sendo a do Rust
        // (`PlayerSession`), entao a VM so reage (animacao/som/estado).
        let Some(vm) = &mut self.vm else {
            return;
        };
        if self.session.controller.is_none() {
            return;
        }
        let has_args = matches!(name.as_str(), "Jump" | "Fire" | "AltFire");
        let args: &[UValue] = if has_args { &[UValue::Float(0.0)] } else { &[] };
        if let Err(e) =
            vm.call_function_with_vfs(&mut self.vfs, self.session.controller, &name, args)
        {
            if self.debug {
                web_sys::console::log_1(&format!("[Postal2WASM] exec '{name}' falhou: {e}").into());
            }
        }
    }

    /// Pausa o loop (aba oculta): cancela o proximo `requestAnimationFrame`.
    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.input_source.release_all();
        self.clock.pause();
        self.audio.stop_all();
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
        self.clock.resume();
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
        self.scene.canvas.draw_text(
            12.0,
            140.0,
            &format!("POS {:.0} {:.0} {:.0}", pos[0], pos[1], pos[2]),
            1.0,
            [0.7, 0.9, 1.0, 1.0],
            TextAlign::Left,
        );
        // ---- Fase 07: tick fixo, jogador, arma e audio ----
        let mut y = 160.0;
        let tick_line = format!(
            "TICK {:.0}Hz s{} alpha {:.2} drop {:.2}",
            self.clock.tick_hz(),
            self.clock.total_steps(),
            self.clock.pending_alpha(),
            self.clock.dropped_seconds()
        );
        self.scene.canvas.draw_text(
            12.0,
            y,
            &tick_line,
            1.0,
            [1.0, 0.9, 0.4, 1.0],
            TextAlign::Left,
        );
        y += 20.0;
        for line in self.session.hud_lines() {
            self.scene
                .canvas
                .draw_text(12.0, y, &line, 1.0, [0.9, 0.9, 1.0, 1.0], TextAlign::Left);
            y += 20.0;
        }
        self.scene.canvas.draw_text(
            12.0,
            y,
            &self.audio.hud_line(),
            1.0,
            [0.6, 1.0, 0.8, 1.0],
            TextAlign::Left,
        );
        y += 20.0;
        if let Some(report) = &self.last_tick {
            self.scene.canvas.draw_text(
                12.0,
                y,
                &format!(
                    "SHOTS {} HITS {} {}",
                    report.shots,
                    report.hits.len(),
                    if report.jumped { "JUMP" } else { "" }
                ),
                1.0,
                [1.0, 0.7, 0.7, 1.0],
                TextAlign::Left,
            );
        }
    }

    /// Publica `__POSTAL2_PHASE07__` (tick fixo + audio + arma) para o smoke
    /// test do CI conferir que a fase 07 roda de verdade dentro do loop.
    fn publish_phase07(&self, _steps: &FrameSteps, alpha: f32) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), value);
        };
        set("tickHz", &JsValue::from_f64(self.clock.tick_hz() as f64));
        set(
            "totalSteps",
            &JsValue::from_f64(self.clock.total_steps() as f64),
        );
        set("alpha", &JsValue::from_f64(alpha as f64));
        set(
            "droppedSeconds",
            &JsValue::from_f64(self.clock.dropped_seconds()),
        );
        set("paused", &JsValue::from_bool(self.clock.is_paused()));
        set("shots", &JsValue::from_f64(self.session.shots_fired as f64));
        set(
            "weapon",
            &JsValue::from_str(&self.session.weapon.class_name),
        );
        set(
            "ammo",
            &JsValue::from_f64(self.session.weapon.mag_ammo as f64),
        );
        set(
            "camera",
            &js_sys::Array::of3(
                &JsValue::from_f64(self.session.camera.position[0] as f64),
                &JsValue::from_f64(self.session.camera.position[1] as f64),
                &JsValue::from_f64(self.session.camera.position[2] as f64),
            ),
        );
        set("audioRunning", &JsValue::from_bool(self.audio.is_running()));
        set(
            "keys",
            &JsValue::from_f64(self.input_source.held_key_count() as f64),
        );
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_PHASE07__"),
            &obj,
        );
    }

    /// Um frame de render: converte o delta de parede em passos **fixos**
    /// (30/60 Hz), simula cada passo e desenha com o `alpha` de interpolacao.
    ///
    /// Nada de `dt` variavel na simulacao: a fisica, o tiro e o audio andam em
    /// passos iguais, entao o jogo nao "desincroniza" com o FPS. A aba em
    /// segundo plano para via `visibilitychange` (`GameClock::pause`) e, ao
    /// voltar, o tempo parado e descartado (sem "fast forward").
    fn on_frame(&mut self, now_ms: f64) {
        let dt_wall = match self.last_time_ms {
            Some(prev) if now_ms > prev => (now_ms - prev) * 0.001,
            _ => 0.0,
        };
        self.last_time_ms = Some(now_ms);

        if dt_wall > 0.0 {
            if let Some(report) = self.metrics.push(dt_wall) {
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

        // ---- Simulacao em passos fixos ----
        let steps = self.clock.advance(dt_wall);
        if steps.steps > 0 {
            let dt_tick = self.clock.tick_seconds() as f32;
            for _ in 0..steps.steps {
                self.step_fixed(dt_tick);
            }
            self.simulated_once = true;
        }

        // ---- Audio com a camera interpolada (posicao do ouvinte) ----
        let alpha = if self.simulated_once {
            self.clock.pending_alpha()
        } else {
            1.0
        };
        let cam = self.session.render_camera(alpha);
        let listener = cam.eye();
        self.audio.frame(
            dt_wall as f32,
            listener,
            cam.rotation.1,
            &self.session.zone_name,
        );
        self.elapsed = self.session.elapsed;

        // ---- Render com interpolacao ----
        let render_camera = self.camera_for_render(&cam, alpha);
        self.scene_animation(dt_wall as f32);
        self.refresh_canvas();
        if let Err(e) = self
            .renderer
            .render(&self.scene, &render_camera, self.elapsed)
        {
            web_sys::console::log_1(&format!("[Postal2WASM] render: {e}").into());
        }
        if let Some(stats) = self.renderer.poll_capture() {
            self.publish_capture(&stats);
        }
        self.publish_phase07(&steps, alpha);
    }

    /// Um passo fixo de simulacao (chamado 30/60 vezes por segundo).
    fn step_fixed(&mut self, dt: f32) {
        // 1. Entrada: drena a fila, resolve execs e processa o `PlayerInput`.
        let mut jump = false;
        for exec in self.input_source.begin_tick() {
            self.run_exec(&exec, &mut jump);
        }
        // O pulo tambem pode vir do `bPressedJump` injetado (VM/console).
        if crate::input::inject::take_jump_edge(&mut self.input_source) {
            jump = true;
        }
        let processed = self.input_source.process(dt);

        // 2. Injeta no `PlayerController`/`PlayerInput` da VM (quando ha mapa)
        //    e roda o `Tick` da VM com o mesmo `dt` fixo do motor.
        if self.vm.is_some() && !self.session.controller.is_none() {
            if let Some(vm) = &mut self.vm {
                let _ = inject_into_vm(vm, self.session.controller, &self.input_source, processed);
                if let Err(e) = vm.tick(&mut self.vfs, dt) {
                    if self.debug {
                        web_sys::console::log_1(&format!("[Postal2WASM] tick da VM: {e}").into());
                    }
                }
            }
        }

        // 3. Fisica + tiro + audio do jogador. A ponte de audio e um
        //    `Rc<RefCell<..>>`: emprestamos so durante o tick (o mix e
        //    drenado depois, no `AudioDriver::frame`).
        // `Fire` segurado = arma automatica; a borda separa o clique unico.
        let firing = self.input_source.held(&crate::input::GameAction::Fire);
        let fire_pressed = self
            .input_source
            .pressed_this_tick(&crate::input::GameAction::Fire);
        let mut bridge_guard = self.audio.bridge().try_borrow_mut().ok();
        let report = self.session.tick(
            &processed,
            jump,
            &self.sim_world,
            bridge_guard.as_deref_mut(),
            fire_pressed,
            firing,
            dt,
        );
        drop(bridge_guard);
        // O `bPressedJump` ja foi consumido neste passo.
        self.last_tick = Some(report);

        // 4. Execs que o tiro gerou (recarga automatica ao esvaziar o pente).
        if self.session.weapon.mag_empty() && !self.session.weapon.reloading() {
            self.session.reload();
        }
    }

    /// Camera do renderer (Fase 06) a partir da camera interpolada do jogo.
    fn camera_for_render(&self, cam: &crate::player::session::GameCamera, alpha: f32) -> Camera {
        let _ = alpha;
        let mut camera = Camera::new(cam.eye(), cam.rotation);
        camera.fov_deg = self.opts.fov_deg;
        camera
    }

    /// Animacao das particulas/hud da cena de demonstracao (Fase 06).
    fn scene_animation(&mut self, dt: f32) {
        let render = self.camera_for_render(&self.session.camera, 1.0);
        let right = render.right();
        let up = render.up();
        let mut rng_state = self.rng;
        {
            let mut rng = || {
                rng_state = rng_state
                    .wrapping_mul(1_664_525)
                    .wrapping_add(1_013_904_223);
                (rng_state >> 8) as f32 / 16_777_216.0
            };
            self.scene.update_particles(dt, &mut rng, right, up);
        }
        self.rng = rng_state;
        // Mantem a camera da Fase 06 alinhada com o jogo (HUD/`?debug`).
        self.camera = render;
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
                &JsValue::from_f64(self.session.camera.position[0] as f64),
                &JsValue::from_f64(self.session.camera.position[1] as f64),
                &JsValue::from_f64(self.session.camera.position[2] as f64),
            ),
        );
        // Fase 07: relogio fixo, audio e arma no mesmo objeto de metricas.
        set("tickHz", &JsValue::from_f64(self.clock.tick_hz() as f64));
        set(
            "simSteps",
            &JsValue::from_f64(self.clock.total_steps() as f64),
        );
        set("shots", &JsValue::from_f64(self.session.shots_fired as f64));
        set("audio", &JsValue::from_bool(self.audio.is_running()));
        set("keyboardLock", &JsValue::from_bool(self.keyboard_locked));
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_METRICS__"),
            &obj,
        );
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

/// Assets de audio do boot (sons da arma/zona que o script vai pedir logo).
const BOOT_AUDIO_ASSETS: &[&str] = &[
    "WeaponSounds.pistol_fire",
    "WeaponSounds.bullet_hitwall",
    "WeaponSounds.bullet_hitflesh1",
    "WeaponSounds.sniper_fire",
];

/// Decodifica o audio inicial e so entao agenda o primeiro frame.
///
/// Tambem publica `__POSTAL2_AUDIO__`/`__POSTAL2_PHASE07__` uma vez, para o
/// smoke test saber que o subsistema subiu mesmo antes do primeiro som.
async fn prime_audio(state: &StateRc, frame_cb: &FrameCbRc) {
    // 1. Le os assets do VFS (sincrono, sob borrow curto).
    let requests = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        // Inclui os sons que o `PlayerSession` vai pedir (arma inicial e
        // impactos) — o script pode nem ter rodado ainda (sem mapa).
        let mut list = st.audio.collect_requests(BOOT_AUDIO_ASSETS);
        let weapon = st.session.weapon.clone();
        let vfs = std::mem::take(&mut st.vfs);
        for asset in [weapon.fire_sound.as_str(), weapon.reload_sound.as_str()] {
            if !asset.trim().is_empty() && !list.iter().any(|a| a == asset) {
                list.push(asset.to_string());
            }
        }
        for asset in &list {
            // Le o VFS sem `await`; o borrow do `State` e curto.
            st.audio.load_asset(&vfs, asset);
        }
        st.vfs = vfs;
        st.audio.publish();
        st.audio.begin_decodes()
    };

    // 2. Aguarda os `Promise` com o `State` solto.
    let mut decoded: Vec<(String, Result<JsValue, JsValue>)> = Vec::new();
    for (path, promise) in requests {
        let result = wasm_bindgen_futures::JsFuture::from(promise).await;
        decoded.push((path, result));
    }

    // 3. Registra os buffers (duracao do `GetSoundDuration`) e libera o loop.
    if !decoded.is_empty() {
        if let Ok(mut st) = state.try_borrow_mut() {
            for (path, value) in decoded {
                st.audio.finish_decode(&path, value);
            }
            st.audio.publish();
        }
    }

    start_frame_loop(state, frame_cb);
}

/// Carrega a VM do jogo a partir dos scripts do site (`scripts/*.usir.json`)
/// e de um mapa, quando existirem no VFS.
///
/// A Fase 07 precisa da VM **opcionalmente**: a demo de jogabilidade (andar /
/// pular / mirar / atirar) roda sem mapa; quando o deploy traz o mapa e os
/// scripts, a entrada e injetada no `PlayerController` real e o `PlayerTick`
/// da VM roda por tick.
///
/// Falhas aqui nunca quebram o boot: sem scripts o runtime segue na demo.
fn boot_game_vm(state: &StateRc) {
    let Ok(mut st) = state.try_borrow_mut() else {
        return;
    };
    let debug = st.debug;

    // 1. Scripts compilados (`uscc` -> `*.usir.json`) no VFS do site.
    let mut vm = VirtualMachine::new();
    let compiled = match vm.load_usir_from_vfs(&st.vfs) {
        Ok(count) if count > 0 => count,
        _ => 0,
    };
    if debug {
        web_sys::console::log_1(&format!("[Postal2WASM] VM: {compiled} classe(s) do site").into());
    }
    // 2. O mapa local de entrada do jogo (`?map=` pode escolher outro).
    let map = map_from_query(&st.window).unwrap_or_else(|| "Entry.fuk".to_string());
    let candidates = [
        map.clone(),
        format!("Maps/{map}"),
        format!("Maps/{map}.fuk"),
        format!("Maps/{map}.unr"),
    ];
    let has_map = candidates.iter().any(|c| st.vfs.exists(c));
    if !has_map {
        // Sem mapa: a sessao continua na demo (`SimpleWorld`), mas a entrada
        // ainda pode ser injetada se algum script definiu um controller.
        st.vm = Some(vm);
        return;
    }
    let boot = vm.boot_map_headless(&mut st.vfs, &map, None);
    match boot {
        Ok(report) => {
            st.session.controller = report.player_controller;
            st.session.pawn = report.pawn;
            // Alvos do mundo real (raycast das balas/auto-aim).
            st.session
                .refresh_targets_from_vm(&vm, report.player_controller);
            // Arma inicial do `Pawn` (`Weapon`/`Pawn.Weapon.Class`).
            // A arma vem do `Pawn.Weapon` (objeto) ou `DefaultWeapon` (classe).
            let weapon_class = vm
                .get_object_property(report.pawn, "Weapon")
                .map(|v| v.as_object())
                .filter(|id| !id.is_none())
                .and_then(|id| vm.heap.get(id).map(|o| o.class_name.clone()));
            if let Some(weapon_class) = weapon_class {
                st.session
                    .set_weapon(crate::player::session::weapon_for_class(&weapon_class));
            }
            // Spawn do jogador onde o `PlayerStart` colocou o `Pawn`.
            let loc = vm
                .get_object_property(report.pawn, "Location")
                .map(|v| v.as_vector())
                .map(|v| [v.0, v.1, v.2])
                .unwrap_or([0.0, 0.0, 64.0]);
            let rotation = vm
                .get_object_property(report.pawn, "Rotation")
                .map(|v| v.as_rotator())
                .unwrap_or((0, 0, 0));
            st.session.spawn(loc, rotation);
            if debug {
                web_sys::console::log_1(
                    &format!(
                        "[Postal2WASM] mapa '{}' com {} ator(es), {} alvo(s)",
                        report.map_url,
                        report.actor_count,
                        st.session.targets.len()
                    )
                    .into(),
                );
            }
            st.vm = Some(vm);
        }
        Err(e) => {
            web_sys::console::log_1(
                &format!("[Postal2WASM] boot do mapa '{map}' falhou: {e}").into(),
            );
            st.vm = Some(vm);
        }
    }
}

/// `?map=` da URL (nome do mapa, sem path).
fn map_from_query(window: &Window) -> Option<String> {
    let search = window.location().search().ok()?;
    for pair in search.trim_start_matches('?').split('&') {
        let (key, value) = pair.split_once('=')?;
        if key.eq_ignore_ascii_case("map") && !value.trim().is_empty() {
            return Some(value.trim().to_string());
        }
    }
    None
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
            let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>() else {
                return;
            };
            let code = key.code();
            let repeat = key.repeat();
            let (ctrl, alt, meta) = (key.ctrl_key(), key.alt_key(), key.meta_key());
            // `preventDefault` so quando o jogo vai consumir a tecla (Tab,
            // ScrollLock, setas...); as reservadas do navegador ficam como
            // estao (nao sao bloqueaveis — ver `input::browser` docs).
            let pointer_locked = s.borrow().document.pointer_lock_element().is_some();
            let capture = decide_key_capture(&code, ctrl, alt, meta, pointer_locked, false);
            if capture.prevent_default {
                event.prevent_default();
            }
            let mut g = s.borrow_mut();
            if !repeat {
                g.on_gesture();
            }
            g.on_key(&code, true, repeat, ctrl, alt, meta);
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
                s.borrow_mut()
                    .on_key(&code, false, false, false, false, false);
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

    // Botoes do mouse (`Fire`/`AltFire`/`Use`) — so com Pointer Lock.
    for (name, pressed) in [("mousedown", true), ("mouseup", false)] {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() {
                // `button` 0=esquerdo, 1=meio, 2=direito, 3/4=extras.
                // `MouseEvent::button()` e `i16` no web-sys; o
                // `MouseButton::from_dom` usa `u16`.
                let button = mouse.button();
                let button = u16::try_from(button).unwrap_or(u16::MAX);
                s.borrow_mut().on_mouse_button(button, pressed);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            name,
            cb,
            &mut st.listeners,
        );
    }

    // Roda do mouse: `NextWeapon`/`PrevWeapon` (UE2 usa as teclas 236/237).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(wheel) = event.dyn_ref::<web_sys::WheelEvent>() {
                let _ = event.prevent_default();
                s.borrow_mut().on_wheel(wheel.delta_y(), wheel.delta_mode());
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "wheel",
            cb,
            &mut st.listeners,
        );
    }

    // Perda de foco da janela: solta tudo (`InputEvent::FocusLost`).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            s.borrow_mut().input_source.push(InputEvent::FocusLost);
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "blur",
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
            let fullscreen = g.document.fullscreen_element().is_some();
            if fullscreen {
                g.request_pointer_lock();
                g.request_keyboard_lock();
            } else {
                g.keyboard_locked = false;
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
        service_pending_audio(&s);
        let scheduled = {
            let cb = cb_holder.borrow();
            match cb.as_ref() {
                Some(callback) => window_in_loop
                    .request_animation_frame(callback.as_ref().unchecked_ref())
                    .ok(),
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

/// Sons requis depois do boot VM/mapa (por exemplo `PlaySound` de um ator)
/// entram no mesmo decoder do navegador sem segurar o `State` durante await.
fn service_pending_audio(state: &StateRc) {
    let requests = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        let wanted = st.audio.collect_requests(&[]);
        if wanted.is_empty() {
            return;
        }
        let vfs = std::mem::take(&mut st.vfs);
        for asset in wanted {
            st.audio.load_asset(&vfs, &asset);
        }
        st.vfs = vfs;
        st.audio.publish();
        st.audio.begin_decodes()
    };
    if requests.is_empty() {
        return;
    }
    let state = state.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let mut decoded = Vec::with_capacity(requests.len());
        for (path, promise) in requests {
            decoded.push((path, wasm_bindgen_futures::JsFuture::from(promise).await));
        }
        if let Ok(mut st) = state.try_borrow_mut() {
            for (path, result) in decoded {
                st.audio.finish_decode(&path, result);
            }
            st.audio.publish();
        }
    });
}

/// Taxa de tick fixa vinda da query string (`?tick=30`/`?tick=60`).
///
/// A Fase 07 so aceita 30 e 60 Hz (`SUPPORTED_TICK_RATES`); qualquer outro
/// valor cai para 60.
fn tick_rate_from_query(window: &Window) -> f32 {
    let search = window.location().search().unwrap_or_default();
    for pair in search.trim_start_matches('?').split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key.eq_ignore_ascii_case("tick") {
            if let Ok(hz) = value.parse::<f32>() {
                if SUPPORTED_TICK_RATES.iter().any(|&r| (r - hz).abs() < 0.5) {
                    return hz;
                }
            }
        }
    }
    SUPPORTED_TICK_RATES[1]
}
