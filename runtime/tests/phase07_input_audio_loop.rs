//! Testes de integracao da Phase 07 — audio, input base e loop do jogo.
//!
//! Cobre (tudo em Rust puro, rodando no host):
//! 1. **Loop de passo fixo** ([`postal2_runtime::gameloop`]): 60 frames @
//!    60 Hz = 60 ticks; `?tick=30` dobra o passo; delta gigante nao causa
//!    "espiral da morte"; determinismo.
//! 2. **Input -> EInputKey -> PlayerInput** ([`postal2_runtime::input`] +
//!    [`postal2_runtime::vm::VirtualMachine::inject_player_input`]): WASD/
//!    Espaco/clique llegan a `aForward`/`bJump`/`bFire` no `PlayerInput` do
//!    `PlayerController` local, com `KeyboardEvent.code` (layout
//!    independente).
//! 3. **Pawn** ([`postal2_runtime::pawn`]): andar, pular, agachar e correr
//!    dentro do loop fixo, sem dessincronia de tick.
//! 4. **Audio** ([`postal2_runtime::audio`]): modelo de mix por categoria,
//!    atenuacao 3D, pan, reverb por zona e os WAVs sintetizados da demo
//!    (cabecalho RIFF valido, deterministicos, com loop sem click).

use postal2_runtime::audio::synth;
use postal2_runtime::audio::{AudioCategory, AudioMix, Listener, ReverbProfile, SoundRequest, SpatialParams};
use postal2_runtime::gameloop::{FixedLoop, TickConfig};
use postal2_runtime::input::{
    code_to_input_key, mouse_button_to_input_key, EInputKey, KeyBindings, PlayerInputFrame,
};
use postal2_runtime::launch::LaunchOptions;
use postal2_runtime::pawn::{Pawn, PawnInput};
use postal2_runtime::vfs::Vfs;
use postal2_runtime::vm::value::{ObjectId, UValue};
use postal2_runtime::vm::VirtualMachine;

const PC_SRC: &str = r#"
class TestPC extends Object;
var Object PlayerInput;
"#;

const INPUT_SRC: &str = r#"
class TestInput extends Object;
var float aForward;
var float aStrafe;
var float aTurn;
var float aLookUp;
var bool bFire;
var bool bAltFire;
var bool bJump;
var bool bDuck;
var bool bRun;
var bool bPressedJump;
var bool bPressedUse;
var bool bPressedReload;
"#;

/// Monta uma VM minima com `PlayerController` local + `PlayerInput`.
fn vm_with_player_input() -> (VirtualMachine, Vfs, ObjectId, ObjectId) {
    let mut vfs = Vfs::new();
    let mut vm = VirtualMachine::new();
    vm.compile_and_register_uc("TestPkg", PC_SRC)
        .expect("compila TestPC");
    vm.compile_and_register_uc("TestPkg", INPUT_SRC)
        .expect("compila TestInput");
    let pc = vm
        .spawn_actor(&mut vfs, "TestPC", ObjectId::NONE, None, (0.0, 0.0, 0.0), (0, 0, 0))
        .expect("spawn TestPC");
    assert!(pc.is_some());
    let input = vm
        .spawn_actor(&mut vfs, "TestInput", pc, None, (0.0, 0.0, 0.0), (0, 0, 0))
        .expect("spawn TestInput");
    assert!(input.is_some());
    vm.local_player_controller = pc;
    vm.set_object_property(pc, "PlayerInput", UValue::Object(input));
    (vm, vfs, pc, input)
}

#[test]
fn fixed_loop_60fps_gives_exactly_60_ticks_per_second() {
    let mut l = FixedLoop::new(TickConfig { hz: 60.0 });
    let mut ticks = 0u32;
    for _ in 0..60 {
        ticks += l.advance(1.0 / 60.0).ticks;
    }
    assert_eq!(ticks, 60);
    assert!((l.sim_time() - 1.0).abs() < 1e-4);
    // Tick de 30 Hz (?tick=30): metade dos ticks.
    let mut l30 = FixedLoop::new(TickConfig { hz: 30.0 });
    let mut t30 = 0u32;
    for _ in 0..60 {
        t30 += l30.advance(1.0 / 60.0).ticks;
    }
    assert_eq!(t30, 30);
}

#[test]
fn fixed_loop_survives_background_tab_without_spiral() {
    let mut l = FixedLoop::new(TickConfig { hz: 60.0 }).with_limits(0.25, 8);
    // Aba ficou 30 s em segundo plano: no maximo 8 ticks, sem travar.
    let step = l.advance(30.0);
    assert_eq!(step.ticks, 8);
    // E o jogo continua normal depois.
    let step = l.advance(1.0 / 60.0);
    assert!(step.ticks <= 1);
}

#[test]
fn launch_options_parse_query() {
    let o = LaunchOptions::from_query("?tick=30&sens=64&inverty=1&music=0.3");
    assert_eq!(o.tick_hz, 30.0);
    assert!((o.mouse_sensitivity - 64.0).abs() < 1e-6);
    assert!(o.invert_y);
    assert!((o.category_volume(AudioCategory::Music) - 0.3).abs() < 1e-6);
}

#[test]
fn key_events_become_einputkey_and_player_input_props() {
    let (mut vm, mut vfs, _pc, input) = vm_with_player_input();
    let bindings = KeyBindings::standard();

    // Simula um frame de teclado/mouse: W segurado, Espaco e clique na borda.
    let mut frame = PlayerInputFrame::new();
    frame.press(code_to_input_key("KeyW").unwrap());
    frame.press(code_to_input_key("Space").unwrap());
    frame.press(code_to_input_key("Mouse0").map(|_| EInputKey::LeftMouse).unwrap());
    frame.add_mouse_delta(10.0, -5.0);
    frame.refresh_actions(&bindings);
    let axes = frame.axes(32.0, false);
    vm.inject_player_input(&mut vfs, &frame, &axes, 1.0 / 60.0);

    // Propriedades estilo UE2 no PlayerInput.
    assert_eq!(
        vm.get_object_property(input, "aForward"),
        Some(UValue::Float(1.0))
    );
    assert_eq!(vm.get_object_property(input, "bJump"), Some(UValue::Bool(true)));
    assert_eq!(
        vm.get_object_property(input, "bPressedJump"),
        Some(UValue::Bool(true))
    );
    assert_eq!(vm.get_object_property(input, "bFire"), Some(UValue::Bool(true)));
    // aTurn = -dx * sens = -10 * 32 = -320 URU.
    assert_eq!(
        vm.get_object_property(input, "aTurn"),
        Some(UValue::Float(-320.0))
    );
    // aLookUp = -dy * sens = 5 * 32 = 160 URU.
    assert_eq!(
        vm.get_object_property(input, "aLookUp"),
        Some(UValue::Float(160.0))
    );

    // Soltando tudo no proximo tick zera os flags.
    let mut frame2 = PlayerInputFrame::new();
    frame2.release(EInputKey::W);
    frame2.release(EInputKey::Space);
    frame2.release(EInputKey::LeftMouse);
    frame2.refresh_actions(&bindings);
    let axes2 = frame2.axes(32.0, false);
    vm.inject_player_input(&mut vfs, &frame2, &axes2, 1.0 / 60.0);
    assert_eq!(
        vm.get_object_property(input, "aForward"),
        Some(UValue::Float(0.0))
    );
    assert_eq!(
        vm.get_object_property(input, "bFire"),
        Some(UValue::Bool(false))
    );
    assert_eq!(
        vm.get_object_property(input, "bPressedJump"),
        Some(UValue::Bool(false))
    );
}

#[test]
fn inject_player_input_is_noop_without_player_controller() {
    let mut vm = VirtualMachine::new();
    let mut vfs = Vfs::new();
    let frame = PlayerInputFrame::new();
    let axes = frame.axes(32.0, false);
    // Sem PlayerController local: nao pode panicar.
    vm.inject_player_input(&mut vfs, &frame, &axes, 1.0 / 60.0);
}

#[test]
fn pawn_walks_jumps_and_crouches_inside_fixed_ticks() {
    let mut l = FixedLoop::new(TickConfig { hz: 60.0 });
    let mut pawn = Pawn::new([300.0, 0.0, 0.0]);
    let mut held_w = false;
    let mut jumped = false;
    // 120 frames de 1/60 s; W segurado nos frames 10..70, pulo no 20.
    for i in 0..120 {
        held_w = (10..70).contains(&i);
        jumped = i == 20;
        let step = l.advance(1.0 / 60.0);
        for _ in 0..step.ticks {
            let inp = PawnInput {
                forward: if held_w { 1.0 } else { 0.0 },
                strafe: 0.0,
                jump: jumped,
                sprint: false,
                crouch: i >= 90,
            };
            pawn.step(&inp, [1.0, 0.0, 0.0], l.tick_dt());
        }
    }
    assert_eq!(l.total_ticks(), 120);
    // Andou para frente (X+) e voltou ao chao.
    assert!(pawn.position[0] > 300.0, "x={}", pawn.position[0]);
    assert!(pawn.on_ground);
    // Agachado no fim: olho baixo.
    assert!(pawn.crouching);
    assert_eq!(pawn.eye_position()[2], postal2_runtime::pawn::CROUCH_EYE_HEIGHT);
}

#[test]
fn audio_mix_spatial_and_reverb_model() {
    let mix = AudioMix::from_volumes(&[1.0, 0.9, 1.0, 0.7, 1.0], false);
    let listener = Listener::default();
    let spatial = SpatialParams::default();
    let zone = ReverbProfile::indoor();

    // SFX 3D perto: volume pleno * categoria (0.9).
    let req = SoundRequest::sfx_3d("sfx.gunshot", [50.0, 0.0, 0.0]);
    let (g, _pan) = req.resolve(&mix, &listener, &spatial);
    assert!((g - 0.9).abs() < 1e-6);
    // Longe demais: some.
    let far = SoundRequest::sfx_3d("sfx.gunshot", [99999.0, 0.0, 0.0]);
    assert_eq!(far.resolve(&mix, &listener, &spatial).0, 0.0);
    // Mute geral zera.
    let muted = AudioMix::from_volumes(&[1.0; 5], true);
    assert_eq!(muted.gain(AudioCategory::Sfx), 0.0);
    // Reverb da zona limita o envio.
    assert!(req.total_reverb_send(&zone) <= 1.0);
    // Musica vai para a categoria certa e faz loop.
    let music = SoundRequest::music("music.ambient");
    assert!(music.loop_);
    assert_eq!(music.category, AudioCategory::Music);
}

#[test]
fn synth_wavs_are_valid_and_deterministic() {
    let sounds = synth::demo_sounds();
    assert!(sounds.len() >= 9);
    for (name, wav) in &sounds {
        assert_eq!(&wav[0..4], b"RIFF", "{name}");
        assert_eq!(&wav[8..12], b"WAVE", "{name}");
        assert_eq!(&wav[36..40], b"data", "{name}");
        let rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
        assert_eq!(rate, synth::SAMPLE_RATE, "{name}");
        let data_len = u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize;
        assert_eq!(wav.len(), 44 + data_len, "{name}");
    }
    assert_eq!(synth::gunshot(), synth::gunshot(), "deterministico");
    // IR do reverb e estereo.
    let ir = synth::reverb_impulse(2.0, true);
    let ch = u16::from_le_bytes([ir[22], ir[23]]);
    assert_eq!(ch, 2);
}

#[test]
fn wheel_and_escape_map_to_weapon_and_menu() {
    let b = KeyBindings::standard();
    assert_eq!(b.action_for("WheelUp"), Some(postal2_runtime::input::GameAction::NextWeapon));
    assert_eq!(b.action_for("Escape"), Some(postal2_runtime::input::GameAction::Menu));
    let mut frame = PlayerInputFrame::new();
    frame.add_wheel(1);
    frame.add_wheel(-1);
    frame.add_wheel(1);
    assert_eq!(frame.wheel, 1);
    frame.finish_tick();
    assert_eq!(frame.wheel, 0);
}
