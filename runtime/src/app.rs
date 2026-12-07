//! Aplicacao (Fases 03-07): boot, gestos fullscreen/Pointer Lock, resize,
//! pausa por visibilidade, entrada completa (teclado + mouse + roda),
//! audio Web Audio, loop de jogo com passo fixo e o loop de frames que
//! alimenta o renderer WebGPU da Fase 06.
//!
//! Phase 07 resumida aqui:
//!
//! * **Input**: `keydown`/`keyup`/`mousedown`/`mouseup`/`wheel` são
//!   traduzidos para `EInputKey` (via `KeyboardEvent.code`, layout-
//!   independente) e acumulados num [`PlayerInputFrame`] por tick; WASD
//!   move o pawn, Espaco pula, Shift corre, Ctrl agacha, E usa, R
//!   recarrega, clique atira, roda troca de arma, Esc menu.
//! * **Audio**: no primeiro gesto o `AudioContext` e retomado, os sons da
//!   demo (sintetizados em Rust) sao decodificados, o reverb da zona e
//!   instalado e a trilha ambiente entra em loop; tiros/passos/pulo saem
//!   posicionais em 3D.
//! * **Loop**: a simulacao avanca em ticks fixos de `1/tick_hz`
//!   ([`FixedLoop`], padrao 60 Hz, `?tick=30`) e o render interpola a
//!   camera entre o estado anterior e o atual (`alpha`), sem
//!   dessincronia de tick; aba em segundo plano pausa tudo.
//!
//! Todo o estado vive em `Rc<RefCell<State>>` mantido vivo pelos proprios
//! closures de evento (ciclo intencional: o runtime dura enquanto a pagina).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Document, Event, EventTarget, HtmlCanvasElement, Window};

use crate::audio::web::WebAudio;
use crate::audio::{
    synth, AudioCategory, AudioMix, Listener, ReverbProfile, SoundRequest, SpatialParams,
};
use crate::gameloop::FixedLoop;
use crate::input::{self, EInputKey, KeyBindings, PlayerInputFrame};
use crate::launch::LaunchOptions;
use crate::metrics::{FrameMetrics, FrameReport};
use crate::pawn::{Pawn, PawnInput};
use crate::renderer::camera::Camera;
use crate::renderer::canvas2d::{Canvas, TextAlign};
use crate::renderer::gpu::{self, WgpuRenderer};
use crate::renderer::input::{CameraController, InputState};
use crate::renderer::math::{ray_aabb, vec3_add, vec3_lerp, vec3_scale, Vec3};
use crate::renderer::options::RenderOptions;
use crate::renderer::particles::EmitterParams;
use crate::renderer::scene::{MeshKind, Scene};
use crate::sizing;

type StateRc = Rc<RefCell<State>>;
/// O closure de `requestAnimationFrame` mora FORA do `State` para o proprio
/// closure poder emprestar o estado sem auto-referencia.
type FrameCbRc = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

/// Tentativas de reentrada do Pointer Lock apos perda (evita loop infinito
/// quando o navegador recusa a requisicao).
const MAX_POINTER_LOCK_RETRIES: u32 = 3;

/// Armas da demonstracao (roda troca; o nome aparece no HUD).
const WEAPONS: [&str; 5] = [
    "PISTOLA",
    "METRALHADORA",
    "ESCOPETA",
    "LANCA-CHAMAS",
    "BAZUCA",
];

/// Intervalo minimo entre tiros (s).
const FIRE_INTERVAL: f32 = 0.28;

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

    // Opcoes vem da query string (`?quality=low&fov=100&debug&tick=30&sens=64`);
    // a persistencia em INI/OPFS entra na Phase 09.
    let search = window
        .location()
        .search()
        .unwrap_or_default();
    let opts = RenderOptions::from_query(&search);
    let launch = LaunchOptions::from_query(&search);
    if debug {
        web_sys::console::log_1(
            &format!(
                "[Postal2WASM] opcoes: res={} fov={} vsync={} quality={} msaa={} bloom={} capture={} | tick={} sens={} inverty={} nosound={}",
                opts.internal_resolution_scale,
                opts.fov_deg,
                opts.vsync,
                opts.quality.name(),
                opts.msaa_samples,
                opts.bloom_enabled,
                opts.capture_frame,
                launch.tick_hz,
                launch.mouse_sensitivity,
                launch.invert_y,
                launch.no_sound,
            )
            .into(),
        );
    }

    match WgpuRenderer::init(canvas.clone(), &opts).await {
        Ok(renderer) => {
            let state = Rc::new(RefCell::new(State::new(
                window, document, canvas, renderer, debug, opts, launch,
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

/// Liga o audio no primeiro gesto do usuario (o `AudioContext` so roda
/// depois de um gesto): retoma o contexto, instala o limiter (worklet),
/// decodifica os sons sintetizados da demo, instala o reverb da zona e
/// starts the trilha ambiente em loop.
async fn boot_audio(state: &StateRc) {
    if !WebAudio::is_supported() {
        web_sys::console::warn_1(
            &"[Postal2WASM] AudioContext indisponivel neste navegador.".into(),
        );
        return;
    }
    let Some(web) = WebAudio::new() else {
        return;
    };
    web.resume().await;
    web.install_limiter().await;
    let mix = {
        let st = state.borrow();
        AudioMix::from_volumes(&st.launch.volumes, st.launch.mute || st.launch.no_sound)
    };
    web.set_mix(&mix);
    for (name, wav) in synth::demo_sounds() {
        web.decode_into_cache(name, &wav).await;
    }
    // Reverb da zona atual (indoor na sala demo).
    web.set_reverb(&ReverbProfile::indoor(), &synth::reverb_impulse(1.2, true))
        .await;
    // Trilha ambiente em loop no bus de Musica.
    let music_vol = state.borrow().launch.category_volume(AudioCategory::Music);
    web.play_music("music.ambient", music_vol);
    let mut st = state.borrow_mut();
    st.audio = Some(web);
    st.audio_booted = true;
    if st.debug {
        web_sys::console::log_1(
            &format!(
                "[Postal2WASM] audio ligado: state={} buffers={} worklet={} music={}",
                st.audio.as_ref().map(|a| a.state()).unwrap_or_default(),
                st.audio.as_ref().map(|a| a.cached_count()).unwrap_or(0),
                st.audio.as_ref().map(|a| a.worklet_ready()).unwrap_or(false),
                st.audio.as_ref().map(|a| a.music_playing()).unwrap_or(false),
            )
            .into(),
        );
    }
}

/// Keyboard Lock API (Chromium em fullscreen): prende Tab/F5/etc. Acesso
/// via `Reflect` para nao depender de feature do web-sys. Falhas sao
/// ignoradas (o lock e best-effort; ver docs/phase07.md).
fn try_keyboard_lock(window: &Window) {
    let nav_js: JsValue = window.navigator().into();
    let Ok(kb) = js_sys::Reflect::get(&nav_js, &JsValue::from_str("keyboard")) else {
        return;
    };
    if !kb.is_object() {
        return;
    }
    if let Ok(lock) = js_sys::Reflect::get(&kb, &JsValue::from_str("lock")) {
        if let Some(f) = lock.dyn_ref::<js_sys::Function>() {
            let _ = f.call0(&kb);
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
    /// Opcoes de lancamento da Phase 07 (loop/input/audio via query string).
    launch: LaunchOptions,

    metrics: FrameMetrics,
    last_time_ms: Option<f64>,
    paused: bool,
    frame_id: Option<i32>,

    pointer_lock_retries: u32,
    gamepad_was_pressed: bool,

    /// Camera UE2 (posicao + rotador) e controlador de mouse look.
    camera: Camera,
    controller: CameraController,
    /// Estado bruto das teclas (movimento do pawn).
    input: InputState,
    /// Binds (teclas fisicas -> acoes de jogo).
    bindings: KeyBindings,
    /// Frame de entrada acumulado para o tick (vai ao PlayerInput).
    frame_input: PlayerInputFrame,
    /// Loop de passo fixo (simulacao) + pawn do jogador.
    fixed: FixedLoop,
    pawn: Pawn,
    /// Ultimos eixos calculados (publicados em `__POSTAL2_INPUT__`).
    last_axes: crate::input::InputAxes,

    /// Backend de audio (ligado no primeiro gesto).
    audio: Option<WebAudio>,
    audio_booted: bool,
    /// Perfil de reverb da zona atual.
    zone: ReverbProfile,

    /// Arma atual (roda do mouse troca) + cooldown de tiro.
    weapon_index: usize,
    fire_cooldown: f32,
    /// Timer de passos enquanto anda.
    step_timer: f32,
    /// Instante (em `elapsed`) ate o qual o flash do tiro esta ativo.
    muzzle_until: f32,
    /// Quantidade de luzes da cena na criacao (para o flash nao acumular).
    base_light_count: usize,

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
        launch: LaunchOptions,
    ) -> Self {
        let scene = Scene::demo();
        let hud_base = scene.canvas.clone();
        let base_light_count = scene.lights.len();
        // Pawn no canto da sala demo (chao em z=0), olhando para o centro.
        let pawn = Pawn::new([300.0, 0.0, 0.0]);
        let spawn = pawn.position;
        let dir = [-spawn[0], -spawn[1], -spawn[2] + 100.0];
        let rotation = crate::vm::value::vector_to_rotator(dir[0], dir[1], dir[2]);
        let mut camera = Camera::new(pawn.eye_position(), rotation);
        camera.fov_deg = opts.fov_deg;
        let mut controller = CameraController::default();
        controller.mouse_sensitivity = launch.mouse_sensitivity;
        controller.invert_y = launch.invert_y;

        Self {
            window,
            document,
            canvas,
            renderer,
            debug,
            opts,
            launch,
            metrics: FrameMetrics::new(1.0),
            last_time_ms: None,
            paused: false,
            frame_id: None,
            pointer_lock_retries: 0,
            gamepad_was_pressed: false,
            camera,
            controller,
            input: InputState::default(),
            bindings: KeyBindings::standard(),
            frame_input: PlayerInputFrame::new(),
            fixed: FixedLoop::new(launch.tick_config()),
            pawn,
            last_axes: crate::input::InputAxes::default(),
            audio: None,
            audio_booted: false,
            zone: ReverbProfile::indoor(),
            weapon_index: 0,
            fire_cooldown: 0.0,
            step_timer: 0.0,
            muzzle_until: 0.0,
            base_light_count,
            scene,
            hud_base,
            rng: 0x1234_5678,
            elapsed: 0.0,
            hud_fps: 0.0,
            hud_ms: 0.0,
            listeners: Vec::new(),
            resize_observer: None,
            dpr_registrations: Vec::new(),
        }
    }

    /// Primeiro gesto (clique/tecla/botao de gamepad): entra em fullscreen
    /// e liga o audio. O Pointer Lock e pedido no `fullscreenchange`.
    fn on_gesture(&mut self) {
        if self.document.fullscreen_element().is_none() {
            if let Err(e) = self.canvas.request_fullscreen() {
                if self.debug {
                    web_sys::console::log_1(
                        &format!("[Postal2WASM] requestFullscreen recusado: {e:?}").into(),
                    );
                }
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

    /// `fullscreenchange`/`pointerlockchange`: (re)entra no Pointer Lock
    /// enquanto estiver em fullscreen e a aba visivel.
    fn on_pointer_lock_change(&mut self) {
        if self.document.pointer_lock_element().is_some() {
            self.pointer_lock_retries = 0;
            return;
        }
        // Perdeu o lock: solta as teclas para o jogador nao "andar sozinho".
        self.input.clear();
        self.frame_input.clear();
        if self.document.fullscreen_element().is_some() && !self.document.hidden() {
            self.request_pointer_lock();
        }
    }

    /// Tecla pressionada/solta: alimenta o [`PlayerInputFrame`] (EInputKey)
    /// e o estado bruto de movimento.
    fn on_key(&mut self, code: &str, pressed: bool) {
        if let Some(key) = input::code_to_input_key(code) {
            if pressed {
                self.frame_input.press(key);
            } else {
                self.frame_input.release(key);
            }
        }
        self.input.apply_key(code, pressed);
    }

    /// Botao do mouse pressionado/solto.
    fn on_mouse_button(&mut self, button: u16, pressed: bool) {
        if let Some(key) = input::mouse_button_to_input_key(button) {
            if pressed {
                self.frame_input.press(key);
            } else {
                self.frame_input.release(key);
            }
        }
        match button {
            0 => self.input.fire = pressed,
            2 => self.input.alt_fire = pressed,
            _ => {}
        }
        // Clique esquerdo com pointer lock = tiro imediato (semi-auto).
        if pressed && button == 0 && self.document.pointer_lock_element().is_some() {
            self.shoot();
        }
    }

    /// Roda do mouse: troca de arma (acumulada no frame de input).
    fn on_wheel(&mut self, delta_y: f64) {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return;
        }
        let step = if delta_y < 0.0 { 1 } else { -1 };
        self.frame_input.add_wheel(step);
        let key = if step > 0 {
            EInputKey::MouseWheelUp
        } else {
            EInputKey::MouseWheelDown
        };
        self.frame_input.press(key);
        self.frame_input.release(key);
    }

    /// Mouse look com o Pointer Lock ativo (movimento bruto movementX/Y).
    fn on_mouse_move(&mut self, movement_x: f64, movement_y: f64) {
        if self.document.pointer_lock_element().is_none() {
            return;
        }
        if !movement_x.is_finite() || !movement_y.is_finite() {
            return;
        }
        self.frame_input
            .add_mouse_delta(movement_x as f32, movement_y as f32);
        self.controller
            .mouse_look(&mut self.camera, movement_x as f32, movement_y as f32);
    }

    /// Listener de audio = camera do jogador.
    fn listener(&self) -> Listener {
        Listener {
            position: self.camera.position,
            forward: self.camera.forward(),
            up: self.camera.up(),
        }
    }

    /// Toca um SFX 3D posicional (se o audio estiver ligado).
    fn play_sfx(&self, name: &str, pos: Vec3, volume: f32, pitch: f32) {
        if let Some(a) = &self.audio {
            let mut req = SoundRequest::sfx_3d(name, pos);
            req.volume = volume;
            req.pitch = pitch;
            a.play(&req, &self.listener(), &SpatialParams::default(), &self.zone);
        }
    }

    /// Toca um som de UI (2D).
    fn play_ui(&self, name: &str) {
        if let Some(a) = &self.audio {
            let req = SoundRequest::ui(name);
            a.play(&req, &self.listener(), &SpatialParams::default(), &self.zone);
        }
    }

    /// Tiro: raio da camera, rajada de particulas no impacto, som de tiro +
    /// flash de luz. A arma atual so muda o nome no HUD (demo).
    fn shoot(&mut self) {
        if self.fire_cooldown > 0.0 {
            return;
        }
        let origin = self.camera.position;
        let dir = self.camera.forward();
        // Melhor alvo: menor distancia entre as AABBs das malhas (exceto
        // particulas).
        let mut best: Option<(f32, Vec3)> = None;
        for mesh in &self.scene.meshes {
            if mesh.kind == MeshKind::Particle {
                continue;
            }
            if let Some(t) = ray_aabb(origin, dir, mesh.bounds.min, mesh.bounds.max) {
                if best.map(|(bt, _)| t < bt).unwrap_or(true) {
                    best = Some((t, vec3_add(origin, vec3_scale(dir, t))));
                }
            }
        }
        let hit = match best {
            Some((_, p)) => p,
            None => vec3_add(origin, vec3_scale(dir, 2000.0)),
        };
        let right = self.camera.right();
        let up = self.camera.up();
        self.scene
            .spawn_burst(hit, EmitterParams::blood(), right, up);
        self.scene
            .spawn_burst(hit, EmitterParams::sparks(), right, up);
        let eye = self.pawn.eye_position();
        self.play_sfx("sfx.gunshot", eye, 1.0, 1.0);
        self.play_sfx("sfx.blood_hit", hit, 0.8, 0.9 + (self.rng % 40) as f32 / 100.0);
        self.muzzle_until = self.elapsed + 0.06;
        self.fire_cooldown = FIRE_INTERVAL;
    }

    /// Um tick da simulacao (passo fixo): fisica do pawn, sons de jogo e
    /// acoes de input; no fim, o frame de input e consumido.
    fn simulate_tick(&mut self, dt: f32) {
        // Direcao horizontal desejada relativa ao yaw da camera.
        let fwd = self.camera.forward();
        let right = self.camera.right();
        let f = (self.input.forward as i32 - self.input.back as i32) as f32;
        let r = (self.input.right as i32 - self.input.left as i32) as f32;
        let mut move: Vec3 = [
            fwd[0] * f + right[0] * r,
            fwd[1] * f + right[1] * r,
            0.0,
        ];
        let len = (move[0] * move[0] + move[1] * move[1]).sqrt();
        if len > 1e-6 {
            move = [move[0] / len, move[1] / len, 0.0];
        } else {
            move = [0.0, 0.0, 0.0];
        }

        let was_ground = self.pawn.on_ground;
        let inp = PawnInput {
            forward: f,
            strafe: r,
            jump: self.input.jump,
            sprint: self.input.sprint,
            crouch: self.input.crouch,
        };
        self.pawn.step(&inp, move, dt);

        // Passos enquanto anda no chao.
        if self.pawn.on_ground && self.pawn.horizontal_speed() > 60.0 {
            self.step_timer -= dt;
            if self.step_timer <= 0.0 {
                let speed = (self.pawn.horizontal_speed() / 420.0).clamp(0.4, 2.0);
                self.step_timer = 2.2 / speed;
                self.play_sfx("sfx.footstep", self.pawn.eye_position(), 0.6, 0.9);
            }
        } else {
            self.step_timer = 0.0;
        }
        // Pulo (borda) e aterrissagem.
        if self.frame_input.pressed.contains(&EInputKey::Space) && was_ground {
            self.play_sfx("sfx.jump", self.pawn.eye_position(), 0.7, 1.0);
        }
        if !was_ground && self.pawn.on_ground {
            self.play_sfx("sfx.land", self.pawn.eye_position(), 0.8, 1.0);
        }
        // Tiro automatico enquanto segura o botao.
        self.fire_cooldown -= dt;
        if self.input.fire && self.fire_cooldown <= 0.0 {
            self.shoot();
        }
        // Recarga (R) e usar (E): bordas deste tick.
        if self.frame_input.pressed.contains(&EInputKey::R) {
            self.play_ui("sfx.reload");
        }
        if self.frame_input.pressed.contains(&EInputKey::E) {
            self.play_ui("ui.click");
        }
        // Roda do mouse troca de arma.
        if self.frame_input.wheel != 0 {
            let n = WEAPONS.len() as i32;
            let w = self.weapon_index as i32 + self.frame_input.wheel;
            self.weapon_index = w.rem_euclid(n) as usize;
            self.play_ui("sfx.weapon_switch");
        }

        // Eixos estilo UE2 calculados para o PlayerInput (a injecao no VM
        // acontece no teste headless; aqui o frame fica pronto por tick).
        self.frame_input.refresh_actions(&self.bindings);
        let axes = self
            .frame_input
            .axes(self.launch.mouse_sensitivity, self.launch.invert_y);
        self.last_axes = axes;
        if let Some(a) = &self.audio {
            a.set_listener(&self.listener());
        }
        self.frame_input.finish_tick();
    }

    /// Pausa o loop (aba oculta): cancela o proximo `requestAnimationFrame`
    /// e suspende o audio.
    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.input.clear();
        self.frame_input.clear();
        if let Some(a) = &self.audio {
            let _ = a.context().suspend();
        }
        if let Some(id) = self.frame_id.take() {
            let _ = self.window.cancel_animation_frame(id);
        }
    }

    /// Retoma o loop (aba visivel): recalibra o tempo, o tamanho e o audio.
    /// Retorna `true` quando quem chamou precisa agendar um novo frame.
    fn resume(&mut self) -> bool {
        if !self.paused {
            return false;
        }
        self.paused = false;
        self.last_time_ms = None;
        self.metrics.reset();
        self.fixed.reset();
        if let Some(a) = &self.audio {
            let _ = a.context().resume();
        }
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

    /// Flash do tiro: uma luz extra na camera enquanto `muzzle_until`.
    fn update_muzzle_light(&mut self) {
        let active = self.elapsed < self.muzzle_until;
        if active && self.scene.lights.len() == self.base_light_count {
            self.scene.lights.push(crate::renderer::lightmap::DynamicLight::point(
                self.camera.position,
                [1.0, 0.8, 0.5],
                2500.0,
                1.5,
            ));
        } else if !active && self.scene.lights.len() > self.base_light_count {
            self.scene.lights.truncate(self.base_light_count);
        }
    }

    /// Atualiza o HUD do Canvas: arma + dicas (sempre) e linhas de debug
    /// (so com `?debug`) sobre o HUD base da cena.
    fn refresh_canvas(&mut self) {
        self.scene.canvas = self.hud_base.clone();
        let w = self.scene.canvas.virtual_w;
        let h = self.scene.canvas.virtual_h;
        // Arma atual (canto inferior direito).
        self.scene.canvas.draw_text(
            w - 12.0,
            h - 40.0,
            &format!("ARMA: {}", WEAPONS[self.weapon_index]),
            1.0,
            [1.0, 0.85, 0.3, 1.0],
            TextAlign::Right,
        );
        // Dicas de controle (canto inferior esquerdo).
        self.scene.canvas.draw_text(
            12.0,
            h - 40.0,
            "WASD mover | ESPACO pular | SHIFT correr | CTRL agachar",
            0.8,
            [0.8, 0.85, 0.9, 1.0],
            TextAlign::Left,
        );
        self.scene.canvas.draw_text(
            12.0,
            h - 24.0,
            "CLIQUE atirar | R recarregar | E usar | RODA arma | ESC menu",
            0.8,
            [0.8, 0.85, 0.9, 1.0],
            TextAlign::Left,
        );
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
        self.scene.canvas.draw_text(
            12.0,
            160.0,
            &format!(
                "TICK {:.0}Hz sim={:.2}s arma={}",
                self.fixed.config().hz,
                self.fixed.sim_time(),
                WEAPONS[self.weapon_index],
            ),
            1.0,
            [0.7, 1.0, 0.7, 1.0],
            TextAlign::Left,
        );
        if let Some(a) = &self.audio {
            self.scene.canvas.draw_text(
                12.0,
                180.0,
                &format!(
                    "AUDIO {} buffers={} fontes={}",
                    a.state(),
                    a.cached_count(),
                    a.sources_started(),
                ),
                1.0,
                [1.0, 0.8, 0.6, 1.0],
                TextAlign::Left,
            );
        }
    }

    fn on_frame(&mut self, now_ms: f64) {
        let dt = match self.last_time_ms {
            Some(prev) if now_ms > prev => (now_ms - prev) * 0.001,
            _ => 0.0,
        };
        self.last_time_ms = Some(now_ms);
        let dt_f = dt.min(0.1) as f32;
        self.elapsed += dt_f;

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

        // Loop de passo fixo: a simulacao roda em ticks de 1/tick_hz e o
        // render interpola a camera entre o estado anterior e o atual.
        let step = self.fixed.advance(dt_f);
        let prev_eye = self.pawn.eye_position();
        for _ in 0..step.ticks {
            self.simulate_tick(self.fixed.tick_dt());
        }
        let cur_eye = self.pawn.eye_position();
        self.camera.position = vec3_lerp(prev_eye, cur_eye, step.alpha);
        self.camera.fov_deg = self.opts.fov_deg;

        // Particulas: integra e re-bakeia billboards com os eixos da camera
        // (visual, usa o dt de render).
        let right = self.camera.right();
        let up = self.camera.up();
        let mut rng_state = self.rng;
        {
            let mut rng = || {
                rng_state = rng_state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (rng_state >> 8) as f32 / 16_777_216.0
            };
            self.scene
                .update_particles(dt_f, &mut rng, right, up);
        }
        self.rng = rng_state;

        self.update_muzzle_light();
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

        self.publish_input_state();
        self.publish_audio_state();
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

    /// Publica `globalThis.__POSTAL2_INPUT__` (Phase 07): teclas seguradas,
    /// deltas de mouse do ultimo frame, arma e eixos — usado pelos testes.
    fn publish_input_state(&self) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), value);
        };
        let held: Vec<JsValue> = self
            .frame_input
            .held
            .iter()
            .map(|k| JsValue::from_str(k.name()))
            .collect();
        set("held", &js_sys::Array::from_iter(held));
        set(
            "mouseDx",
            &JsValue::from_f64(self.frame_input.mouse_dx as f64),
        );
        set(
            "mouseDy",
            &JsValue::from_f64(self.frame_input.mouse_dy as f64),
        );
        set("weapon", &JsValue::from_str(WEAPONS[self.weapon_index]));
        set(
            "aForward",
            &JsValue::from_f64(self.last_axes.a_forward as f64),
        );
        set(
            "aStrafe",
            &JsValue::from_f64(self.last_axes.a_strafe as f64),
        );
        set("bFire", &JsValue::from_bool(self.last_axes.b_fire));
        set("bJump", &JsValue::from_bool(self.last_axes.b_jump));
        set(
            "pointerLock",
            &JsValue::from_bool(self.document.pointer_lock_element().is_some()),
        );
        set(
            "tickHz",
            &JsValue::from_f64(self.fixed.config().hz as f64),
        );
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_INPUT__"),
            &obj,
        );
    }

    /// Publica `globalThis.__POSTAL2_AUDIO__` (Phase 07): estado do contexto,
    /// buffers decodificados, fontes iniciadas, musica e worklet.
    fn publish_audio_state(&self) {
        let obj = js_sys::Object::new();
        let set = |key: &str, value: &JsValue| {
            let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(key), value);
        };
        set("supported", &JsValue::from_bool(WebAudio::is_supported()));
        match &self.audio {
            Some(a) => {
                set("state", &JsValue::from_str(&a.state()));
                set("buffers", &JsValue::from(a.cached_count() as u32));
                set("sources", &JsValue::from(a.sources_started()));
                set("musicPlaying", &JsValue::from_bool(a.music_playing()));
                set("worklet", &JsValue::from_bool(a.worklet_ready()));
            }
            None => {
                set("state", &JsValue::from_str("off"));
                set("buffers", &JsValue::from(0u32));
                set("sources", &JsValue::from(0u32));
                set("musicPlaying", &JsValue::from_bool(false));
                set("worklet", &JsValue::from_bool(false));
            }
        }
        let _ = js_sys::Reflect::set(
            &js_sys::global(),
            &JsValue::from_str("__POSTAL2_AUDIO__"),
            &obj,
        );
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
        // Phase 07: loop de passo fixo + audio.
        set("tickHz", &JsValue::from_f64(self.fixed.config().hz as f64));
        set("ticks", &JsValue::from(self.fixed.total_ticks() as u32));
        set("simTime", &JsValue::from_f64(self.fixed.sim_time() as f64));
        set("weapon", &JsValue::from_str(WEAPONS[self.weapon_index]));
        set(
            "audioState",
            &JsValue::from_str(
                self.audio.as_ref().map(|a| a.state()).unwrap_or_else(|| "off".to_string()).as_str(),
            ),
        );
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

    // Gesto de fullscreen: clique (tambem liga o audio no 1o gesto).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let mut g = s.borrow_mut();
            g.on_gesture();
            if !g.audio_booted && !g.launch.no_sound {
                g.audio_booted = true;
                let s2 = s.clone();
                wasm_bindgen_futures::spawn_local(boot_audio(&s2));
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "click",
            cb,
            &mut st.listeners,
        );
    }

    // Teclado: EInputKey + acoes de movimento + gesto de fullscreen na
    // primeira tecla (e audio no 1o gesto).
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
                if !g.audio_booted && !g.launch.no_sound {
                    g.audio_booted = true;
                    let s2 = s.clone();
                    wasm_bindgen_futures::spawn_local(boot_audio(&s2));
                }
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

    // Botoes do mouse (atirar / fogo alternativo).
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() {
                s.borrow_mut().on_mouse_button(mouse.button(), true);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "mousedown",
            cb,
            &mut st.listeners,
        );
    }
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() {
                s.borrow_mut().on_mouse_button(mouse.button(), false);
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "mouseup",
            cb,
            &mut st.listeners,
        );
    }

    // Roda do mouse: troca de arma.
    {
        let s = state.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if let Some(wheel) = event.dyn_ref::<web_sys::WheelEvent>() {
                event.prevent_default();
                s.borrow_mut().on_wheel(wheel.delta_y());
            }
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "wheel",
            cb,
            &mut st.listeners,
        );
    }

    // Botao direito nao abre menu de contexto durante o jogo.
    {
        let cb = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            event.prevent_default();
        });
        on_event(
            window.unchecked_ref::<EventTarget>(),
            "contextmenu",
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

    // Entrou em fullscreen -> Pointer Lock em seguida (e Keyboard Lock,
    // quando disponivel); transicao tambem dispara reavaliacao de tamanho.
    {
        let s = state.clone();
        let w = window.clone();
        let cb = Closure::<dyn FnMut(Event)>::new(move |_: Event| {
            let mut g = s.borrow_mut();
            if g.document.fullscreen_element().is_some() {
                g.request_pointer_lock();
                try_keyboard_lock(&w);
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
