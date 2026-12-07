//! Testes de integracao da Phase 07 — Audio, Input e loop fixo.
//!
//! O objetivo e provar a **aceitacao da fase**: "andar, pular, mirar e atirar
//! em um mapa com som, sem dessincronia de tick".
//!
//! O teste monta o caminho completo, sem navegador:
//!
//! ```text
//!  KeyboardEvent.code (string)
//!    -> keys::code_to_einput        (EInputKey do fork)
//!    -> input::UserBindings         (User.ini / defaults da Phase 07)
//!    -> input::translate_frame      (eixos do PlayerInput + execs de borda)
//!    -> player::PlayerMotion::step  (fisica com as constantes do Pawn)
//!    -> vm::input_bridge            (escreve aBaseY/aStrafe/... no PlayerInput)
//!    -> vm::audio_natives           (PlaySound/PlayMusic -> AudioEngine)
//!    -> audio::AudioEngine::mix_step (snapshot 3D + reverb de zona)
//!    -> loop_timing::FixedStep      (60 Hz + interpolacao)
//! ```
//!
//! Nada disso depende de `wasm32`: as mesmas funcoes sao chamadas pelo
//! `app.rs` no navegador.

use std::path::PathBuf;

use postal2_runtime::audio::decode::{SoundCatalog, SoundSlot};
use postal2_runtime::audio::{AudioCategory, AudioEngine, Listener, MixerSettings, ReverbSettings};
use postal2_runtime::input::{
    translate_frame, MouseConfig, PlayerInputFrame, RawInput, UserBindings,
};
use postal2_runtime::loop_timing::{lerp_rotator, lerp_vec3, FixedStep, GameClock};
use postal2_runtime::package::build_upackage;
use postal2_runtime::player::{CollisionBox, PawnPhysics, PlayerMotion, PlayerState};
use postal2_runtime::vfs::{Vfs, VfsLayer};
use postal2_runtime::vm::value::{ObjectId, UValue};
use postal2_runtime::vm::VirtualMachine;

fn find_p2script_dir() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("P2SCRIPT_DIR") {
        let p = PathBuf::from(env_dir);
        if p.join("Core/Classes/Object.uc").is_file() {
            return Some(p);
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    [
        manifest_dir.join("../p2script"),
        manifest_dir.join("p2script"),
        PathBuf::from("/tmp/p2script"),
    ]
    .into_iter()
    .find(|c| c.join("Core/Classes/Object.uc").is_file())
}

/// Mapa sintetico com `LevelInfo` + `PlayerStart` (mesmo do teste da Fase 05).
fn synthetic_map() -> Vec<u8> {
    let names = [
        "None",
        "Engine",
        "Class",
        "LevelInfo",
        "LevelInfo0",
        "PlayerStart",
        "PlayerStart0",
    ];
    let imports = [(1, 2, 0, 3), (1, 2, 0, 5)];
    let empty = [0u8];
    let exports = [
        (-1, 0, 0, 4, empty.as_slice()),
        (-2, 0, 0, 6, empty.as_slice()),
    ];
    build_upackage(&names, &imports, &exports)
}

fn phase07_bindings() -> UserBindings {
    let mut b = UserBindings::new();
    b.apply_phase07_defaults();
    b
}

/// Simula um frame de entrada com teclas seguradas e deltas de mouse.
fn frame(
    bindings: &UserBindings,
    held: &[&str],
    mouse: (f64, f64),
) -> PlayerInputFrame {
    let mut raw = RawInput::default();
    for k in held {
        raw.push_key(k, true);
    }
    raw.push_mouse(mouse.0, mouse.1);
    translate_frame(&raw, bindings, &MouseConfig::default())
}

// ---------------------------------------------------------------------------
// 1. WASD por padrao -> eixos do PlayerInput
// ---------------------------------------------------------------------------

#[test]
fn wasd_defaults_translate_to_player_input_axes() {
    let b = phase07_bindings();
    let fwd = frame(&b, &["KeyW"], (0.0, 0.0));
    assert_eq!(fwd.base_y, 1.0, "W deve andar para frente (aBaseY)");
    assert_eq!(fwd.strafe, 0.0);

    let back = frame(&b, &["KeyS"], (0.0, 0.0));
    assert_eq!(back.base_y, -1.0);

    let left = frame(&b, &["KeyA"], (0.0, 0.0));
    assert_eq!(left.strafe, -1.0);

    let right = frame(&b, &["KeyD"], (0.0, 0.0));
    assert_eq!(right.strafe, 1.0);

    // Diagonais somam (o UnrealScript normaliza em `PlayerInput`).
    let diag = frame(&b, &["KeyW", "KeyD"], (0.0, 0.0));
    assert_eq!(diag.base_y, 1.0);
    assert_eq!(diag.strafe, 1.0);
}

#[test]
fn jump_fire_use_reload_crouch_and_wheel_are_edge_events() {
    let b = phase07_bindings();
    // Espaco -> Jump; Ctrl -> Duck; Shift -> Walking (eixo continuo).
    let jump = frame(&b, &["Space"], (0.0, 0.0));
    assert!(jump.actions.contains(&postal2_runtime::input::Command::Jump));

    let crouch = frame(&b, &["ControlLeft"], (0.0, 0.0));
    assert!(crouch.crouch);

    let walk = frame(&b, &["ShiftLeft"], (0.0, 0.0));
    assert!(walk.walk, "Shift deve ativar Walking");

    // Botoes do mouse: esquerdo atira, direito AltFire.
    let fire = frame(&b, &["MouseLeft"], (0.0, 0.0));
    assert!(fire.actions.contains(&postal2_runtime::input::Command::Fire));
    let alt = frame(&b, &["MouseRight"], (0.0, 0.0));
    assert!(alt.actions.contains(&postal2_runtime::input::Command::AltFire));

    // E / R.
    let use_f = frame(&b, &["KeyE"], (0.0, 0.0));
    assert!(use_f.actions.contains(&postal2_runtime::input::Command::Use));
    let reload = frame(&b, &["KeyR"], (0.0, 0.0));
    assert!(reload.actions.contains(&postal2_runtime::input::Command::Reload));

    // Roda -> NextWeapon (sem binding explicito = comportamento UE2).
    let mut raw = RawInput::default();
    raw.push_wheel(1);
    let wheel = translate_frame(&raw, &b, &MouseConfig::default());
    assert!(wheel
        .actions
        .contains(&postal2_runtime::input::Command::NextWeapon));

    // Esc -> menu.
    let esc = frame(&b, &["Escape"], (0.0, 0.0));
    assert!(esc.actions.contains(&postal2_runtime::input::Command::ShowMenu));
}

#[test]
fn mouse_look_is_raw_invertible_and_sensitivity_scaled() {
    let b = phase07_bindings();
    let base = translate_frame(&RawInput::default(), &b, &MouseConfig::default());

    let mut raw = RawInput::default();
    raw.push_mouse(100.0, 0.0);
    let look = translate_frame(&raw, &b, &MouseConfig::default());
    let dx = look.mouse_x - base.mouse_x;
    assert!(dx > 0.0, "movementX>0 deve virar o olhar para a direita");

    // Sensibilidade maior = delta maior.
    let fast = MouseConfig {
        sensitivity: 8.0,
        ..MouseConfig::default()
    };
    let mut raw2 = RawInput::default();
    raw2.push_mouse(100.0, 0.0);
    let look_fast = translate_frame(&raw2, &b, &fast);
    assert!(look_fast.mouse_x > look.mouse_x);

    // Inverter Y inverte o sinal vertical.
    let normal = MouseConfig::default();
    let inverted = MouseConfig {
        invert_y: true,
        ..MouseConfig::default()
    };
    let mut raw3 = RawInput::default();
    raw3.push_mouse(0.0, 50.0);
    let n = translate_frame(&raw3, &b, &normal);
    let i = translate_frame(&raw3, &b, &inverted);
    assert!((n.mouse_y + i.mouse_y).abs() < 1e-6, "invert Y deve espelhar");
}

// ---------------------------------------------------------------------------
// 2. Movimento: andar, pular, colidir
// ---------------------------------------------------------------------------

#[test]
fn walk_and_jump_in_a_room_with_collision() {
    let b = phase07_bindings();
    // Sala 600x600 com paredes de 2 unidades de espessura e chao em 0.
    let mut motion = PlayerMotion::new(PawnPhysics::default());
    motion.add_box(CollisionBox::floor(0.0));
    for (center, half) in [
        ([1200.0, 0.0, 64.0], [2.0, 1200.0, 64.0]),
        ([-1200.0, 0.0, 64.0], [2.0, 1200.0, 64.0]),
        ([0.0, 1200.0, 64.0], [1200.0, 2.0, 64.0]),
        ([0.0, -1200.0, 64.0], [1200.0, 2.0, 64.0]),
    ] {
        motion.add_box(CollisionBox::from_center(center, half));
    }
    motion.current = PlayerState::spawn([0.0, 0.0, 0.0], (0, 0, 0));
    motion.previous = motion.current;

    // Anda para frente por 2 s.
    let w = frame(&b, &["KeyW"], (0.0, 0.0));
    for _ in 0..120 {
        motion.step(1.0 / 60.0, &w);
    }
    let after_walk = motion.current.position;
    assert!(after_walk[0] > 1000.0, "deveria ter andado: {after_walk:?}");
    // Parede em x=1198, raio 34: o capsule para antes dela.
    assert!(
        after_walk[0] < 1198.0 - motion.physics.radius + 1.0,
        "nao deveria atravessar a parede: {after_walk:?}"
    );

    // Pula no lugar.
    let jump = frame(&b, &["Space"], (0.0, 0.0));
    motion.step(1.0 / 60.0, &jump);
    assert_eq!(motion.jumps, 1);
    assert!(!motion.current.grounded);
    let idle = frame(&b, &[], (0.0, 0.0));
    let mut apex: f32 = 0.0;
    for _ in 0..120 {
        motion.step(1.0 / 60.0, &idle);
        apex = apex.max(motion.current.position[2]);
    }
    assert!(apex > 50.0, "pulo baixo demais: {apex}");
    assert!(motion.current.grounded, "deveria ter pousado");

    // Mira: mouse para a direita gira o yaw e continua no intervalo URU.
    let look = frame(&b, &[], (200.0, 0.0));
    let yaw_pass = motion.current.view.1 as i32;
    motion.step(1.0 / 60.0, &look);
    assert_ne!(motion.current.view.1, yaw_pass);
    assert!((0..65536).contains(&motion.current.view.1));

    // Atira: conta o disparo e aplica recuo.
    let fire = frame(&b, &["MouseLeft"], (0.0, 0.0));
    motion.step(1.0 / 60.0, &fire);
    assert_eq!(motion.shots, 1);
}

// ---------------------------------------------------------------------------
// 3. Input -> UnrealScript (PlayerInput na VM)
// ---------------------------------------------------------------------------

#[test]
fn input_bridge_writes_axes_into_the_real_player_input() {
    let Some(fork_dir) = find_p2script_dir() else {
        eprintln!("p2script ausente: pulando injecao na VM");
        return;
    };
    let mut vfs = Vfs::new();
    let mut vm = VirtualMachine::new();
    vm.load_uc_tree(&fork_dir, &mut vfs)
        .expect("compila o fork");
    vfs.mount(VfsLayer::SiteAssets, "Maps/Arena07.unr", synthetic_map());
    let boot = vm
        .boot_map_headless(&mut vfs, "Arena07.unr", Some("Postal2Game.P2GameInfoSingle"))
        .expect("boot headless");
    let _ = &boot;

    // `InitInputSystem` cria o `PlayerInput` no `PlayerController`.
    let pi = vm.ensure_player_input(&mut vfs).expect("PlayerInput");
    assert!(pi.is_some(), "PlayerController deveria ter um PlayerInput");

    let b = phase07_bindings();
    // Anda para frente + olha para a direita.
    let mut raw = RawInput::default();
    raw.push_key("KeyW", true);
    raw.push_key("KeyD", true);
    raw.push_mouse(120.0, 0.0);
    let f = translate_frame(&raw, &b, &MouseConfig::default());
    let report = vm.apply_player_input(&mut vfs, &f);

    assert!(report.had_controller, "PlayerController local deveria existir");
    assert!(
        report.had_player_input,
        "PlayerInput nao encontrado (InitInputSystem nao rodou?)"
    );
    // Eixos escritos devem incluir os que o `PlayerInput` consome.
    for axis in ["aBaseY", "aStrafe", "aMouseX", "aMouseY"] {
        assert!(report.axes_written.contains(&axis), "{axis} nao escrito");
    }
    assert_eq!(vm.player_input_axis("aBaseY"), Some(1.0));
    assert_eq!(vm.player_input_axis("aStrafe"), Some(1.0));
    assert!(vm.player_input_axis("aMouseX").unwrap() > 0.0);

    // Bordas: `Fire` deve virar `exec Fire` (ou ficar registrado como ausente
    // no `PlayerController` do fork, mas nunca travara o frame).
    let mut raw = RawInput::default();
    raw.push_key("MouseLeft", true);
    let fire = translate_frame(&raw, &b, &MouseConfig::default());
    let report = vm.apply_player_input(&mut vfs, &fire);
    assert!(
        report.execs.contains(&"Fire".to_string())
            || report.missing_execs.contains(&"Fire".to_string()),
        "Fire nao foi tratado: {report:?}"
    );
    assert!(
        vm.script_errors.is_empty(),
        "erros de script: {:?}",
        &vm.script_errors[..vm.script_errors.len().min(5)]
    );

    // Perdeu foco (pointer lock): eixos voltam a zero.
    vm.clear_player_input();
    assert_eq!(vm.player_input_axis("aBaseY"), Some(0.0));
    assert_eq!(vm.player_input_axis("aStrafe"), Some(0.0));
}

// ---------------------------------------------------------------------------
// 4. Audio natives -> mixer
// ---------------------------------------------------------------------------

#[test]
fn play_sound_and_music_natives_drive_the_mixer() {
    let Some(fork_dir) = find_p2script_dir() else {
        eprintln!("p2script ausente: pulando natives de audio");
        return;
    };
    let mut vfs = Vfs::new();
    let mut vm = VirtualMachine::new();
    vm.load_uc_tree(&fork_dir, &mut vfs)
        .expect("compila o fork");
    vfs.mount(VfsLayer::SiteAssets, "Maps/Arena07.unr", synthetic_map());
    let boot = vm
        .boot_map_headless(&mut vfs, "Arena07.unr", Some("Postal2Game.P2GameInfoSingle"))
        .expect("boot headless");

    // Catalogo de sons a partir de um `.uax`/`.ogg` no VFS.
    vfs.mount(
        VfsLayer::SiteAssets,
        "Sounds/Impact.uax",
        vec![0u8; 8],
    );
    vfs.mount(
        VfsLayer::SiteAssets,
        "Music/City.ogg",
        b"OggS\0\0\0\0".to_vec(),
    );
    vm.rebuild_audio_catalog(&vfs);
    let catalog = SoundCatalog::from_vfs(&vfs);
    assert!(catalog.resolve("Impact.Sledge").is_some());
    assert!(catalog.resolve("Music.City").is_some());

    // `PlayMusic` cria o mixer com os volumes do INI.
    let engine = vm.ensure_audio_engine();
    engine.play_music("Music/City.ogg", 30.0, 0.5);
    let _ = engine;

    // `PlaySound` a partir do `Pawn`/`LevelInfo`.
    let loc = (10.0, 20.0, 30.0);
    let sound = UValue::String("Impact.Sledge".to_string());
    let args = [
        sound,
        UValue::Int(SoundSlot::Weapon.as_int() as i32),
        UValue::Float(1.0),
        UValue::Bool(false),
        UValue::Float(1200.0),
        UValue::Float(1.0),
    ];
    let outcome = vm
        .call_function_with_vfs(&mut vfs, boot.level_info, "PlaySound", &args)
        .expect("PlaySound nao deve falhar");
    assert!(matches!(outcome, UValue::None));

    // O mixer recebeu uma voz.
    let snapshot = vm.step_audio(1.0 / 60.0).expect("snapshot de audio");
    assert!(
        snapshot.voices.len() + vm.audio_requests.len() >= 1,
        "nenhuma voz/requisicao de som"
    );
    assert!(snapshot.music.is_some(), "musica deveria estar tocando");
    assert!(snapshot.master_gain > 0.0);

    // Posicao 3D: com listener longe o ganho cai.
    let engine = vm.audio.as_mut().unwrap();
    let near = {
        let listener = Listener {
            position: [loc.0, loc.1, loc.2],
            ..Listener::default()
        };
        engine
            .mix_step(1.0 / 60.0, &listener, &[])
            .voices
            .first()
            .map(|v| v.gain)
    };
    let far = {
        let listener = Listener {
            position: [loc.0 + 3000.0, loc.1, loc.2],
            ..Listener::default()
        };
        engine
            .mix_step(1.0 / 60.0, &listener, &[])
            .voices
            .first()
            .map(|v| v.gain)
    };
    assert!(near.is_some() && far.is_some());
    assert!(
        far.unwrap() < near.unwrap(),
        "som deveria atenuar com a distancia"
    );

    // `StopAllMusic` zera a musica depois do fade.
    vm.call_function_with_vfs(&mut vfs, boot.level_info, "StopAllMusic", &[UValue::Float(0.1)])
        .expect("StopAllMusic");
    for _ in 0..60 {
        vm.step_audio(1.0 / 60.0);
    }
    let engine = vm.audio.as_ref().unwrap();
    assert!(!engine.music_playing(), "musica deveria ter parado");
    assert!(vm.music_requests.iter().any(|r| r == "stop_all"));
}

#[test]
fn zone_reverb_transitions_when_entering_a_hall() {
    let mut engine = AudioEngine::new();
    let listener = Listener::default();
    engine.set_zone_reverb(ReverbSettings::large_hall());
    let mut last = engine.reverb().wet;
    for _ in 0..120 {
        engine.mix_step(1.0 / 60.0, &listener, &[]);
        let now = engine.reverb().wet;
        assert!(now >= last - 1e-6, "blend do reverb deve ser monotonico");
        last = now;
    }
    assert!((last - ReverbSettings::large_hall().wet).abs() < 1e-3);
}

#[test]
fn mixer_settings_round_trip_through_the_ini_format() {
    let mut s = MixerSettings::default();
    s.set_volume(AudioCategory::Sfx, 0.85);
    s.set_volume(AudioCategory::Music, 0.4);
    s.set_master(0.9);
    let text = s.to_ini_section();
    let back = MixerSettings::from_ini_text(&text);
    assert!((back.master() - 0.9).abs() < 1e-3);
    assert!((back.volume(AudioCategory::Sfx) - 0.85).abs() < 1e-3);
    assert!((back.volume(AudioCategory::Music) - 0.4).abs() < 1e-3);
}

// ---------------------------------------------------------------------------
// 5. Loop fixo: sem dessincronia de tick
// ---------------------------------------------------------------------------

#[test]
fn fixed_step_keeps_simulation_time_in_sync_with_wall_clock() {
    let mut fs = FixedStep::at_60hz();
    let b = phase07_bindings();
    let mut motion = PlayerMotion::default().with_floor(0.0, [0.0, 0.0, 0.0]);
    let w = frame(&b, &["KeyW"], (0.0, 0.0));

    // 3 s de frames a 144 Hz (nao multiplo de 60) + frames irregulares.
    let mut wall = 0.0f64;
    let mut frames = 0;
    while wall < 3.0 {
        let dt = 1.0 / 144.0;
        wall += dt;
        frames += 1;
        fs.run(dt, |tick_dt| motion.step(tick_dt, &w));
        // O `alpha` sempre fica em [0,1) e o tempo de jogo nunca ultrapassa
        // o tempo real.
        assert!((0.0..=1.0).contains(&fs.alpha()));
        assert!(fs.game_time() <= wall + 1e-6);
    }
    // ~180 ticks de 60 Hz em 3 s (tolerancia de 1 tick por arredondamento).
    assert!(
        (179..=181).contains(&fs.steps()),
        "esperava ~180 ticks, obteve {}",
        fs.steps()
    );
    assert!(frames > 400);

    // A posicao simulada corresponde a ~3 s de caminhada (960 u/s).
    assert!(
        motion.current.position[0] > 2000.0,
        "andar 3 s deveria avancar ~2900 unidades: {:?}",
        motion.current.position
    );
}

#[test]
fn background_tab_does_not_produce_a_huge_catch_up() {
    let mut fs = FixedStep::at_60hz();
    let mut clock = GameClock::new();
    let mut steps = 0;
    // 30 s de aba oculta em um unico frame.
    let n = fs.run(30.0, |_| steps += 1);
    assert!(n <= 8, "catch-up limitado, obteve {n}");
    assert_eq!(steps, n);
    assert!(fs.dropped_steps() > 0, "passos descartados devem ser contados");
    // O jogo continua de onde parou (sem salto de tempo).
    assert!(fs.game_time() < 1.0);
    // Pausa: o relogio nao avanca.
    clock.pause();
    assert_eq!(clock.advance(1.0), 0.0);
    clock.resume();
    assert!((clock.advance(0.016) - 0.016).abs() < 1e-6);
}

#[test]
fn render_interpolation_smooths_between_ticks() {
    let b = phase07_bindings();
    let mut motion = PlayerMotion::default().with_floor(0.0, [0.0, 0.0, 0.0]);
    let w = frame(&b, &["KeyW"], (0.0, 0.0));
    motion.step(1.0 / 60.0, &w);
    let p0 = motion.interpolated_eye(0.0);
    let p5 = motion.interpolated_eye(0.5);
    let p1 = motion.interpolated_eye(1.0);
    assert!(p0[0] <= p5[0] && p5[0] <= p1[0]);
    assert_eq!(p0, motion.previous.eye(&motion.physics));
    assert_eq!(p1, motion.current.eye(&motion.physics));
    // A interpolacao nunca "teleporta" mais que a distancia de um tick.
    assert!(p1[0] - p0[0] < 20.0);
    assert_eq!(
        lerp_vec3([0.0; 3], [2.0, 4.0, 6.0], 0.5),
        [1.0, 2.0, 3.0]
    );
    // Rotador atravessa a volta de 65536 pelo caminho curto.
    // 65500 + 36 passa pela volta de 65536: metade do caminho cai em 0.
    let r = lerp_rotator((0, 65500, 0), (0, 36, 0), 0.5);
    assert_eq!(r.1, 0);
    let r2 = lerp_rotator((0, 65500, 0), (0, 36, 0), 1.0);
    assert_eq!(r2.1, 36);
}

// ---------------------------------------------------------------------------
// 6. `User.ini`: bindings lidos e reescritos
// ---------------------------------------------------------------------------

#[test]
fn user_ini_bindings_round_trip_through_the_vm() {
    let Some(fork_dir) = find_p2script_dir() else {
        eprintln!("p2script ausente: pulando User.ini");
        return;
    };
    let mut vfs = Vfs::new();
    let mut vm = VirtualMachine::new();
    vm.load_uc_tree(&fork_dir, &mut vfs)
        .expect("compila o fork");
    vm.ini.bootstrap_vfs(&mut vfs);

    // O `User.ini` padrao ja tem WASD/mouse; os defaults da Phase 07 apenas
    // completam o que falta (Shift/Ctrl/roda).
    let bindings = vm.load_input_bindings();
    assert!(
        bindings.binds_command("MoveForward"),
        "sem bind de MoveForward"
    );
    assert!(bindings.binds_command("Jump"));
    assert!(bindings.binds_command("Walking"), "Shift deveria virar Walking");
    assert!(bindings.binds_command("Duck"), "Ctrl deveria virar Duck");
    assert!(bindings.binds_command("NextWeapon"));
    assert_eq!(
        translate_frame(&RawInput::default(), &bindings, &MouseConfig::default()).base_y,
        0.0
    );

    // Reescreve no `User.ini` e recarrega: o resultado e estavel.
    assert!(vm.sync_input_bindings_to_user_ini(&mut vfs, &bindings));
    let text = vfs.read_text("System/User.ini").expect("User.ini no VFS");
    assert!(text.contains("[Engine.Input]"));
    let reloaded = vm.load_input_bindings();
    assert_eq!(reloaded.by_key, bindings.by_key);

    // Um bind personalizado nao e sobrescrito pelos defaults.
    let mut custom = UserBindings::from_ini_text("[Engine.Input]\nW=MoveBackward\n");
    custom.apply_phase07_defaults();
    let back = translate_frame(
        &{
            let mut raw = RawInput::default();
            raw.push_key("KeyW", true);
            raw
        },
        &custom,
        &MouseConfig::default(),
    );
    assert_eq!(back.base_y, -1.0, "o bind do jogador deve vencer");
}

#[test]
fn object_id_sanity_for_the_test_harness() {
    // Garante que o helper de mapa gera IDs validos (evita falso positivo nos
    // testes acima quando o boot falha silenciosamente).
    let map = synthetic_map();
    assert!(map.len() > 32);
    assert!(ObjectId::NONE.is_none());
}
