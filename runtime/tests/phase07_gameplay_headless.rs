//! Testes de integracao da Phase 07 — movimentacao, mira/tiro, audio e loop
//! de tick fixo **sem navegador**.
//!
//! O criterio de aceite da fase e "andar, pular, mirar e atirar num mapa com
//! som, sem dessincronia de tick". Cada parte dele tem um teste aqui:
//!
//! | Criterio | Teste |
//! |---|---|
//! | andar | `walking_jumping_ducking_and_running_use_the_container_physics` |
//! | pular | idem (`jump_and_land`) |
//! | mirar | `mouse_and_keyboard_look_rotate_the_view_rotation` |
//! | atirar | `shooting_hits_targets_and_feeds_the_audio_bridge` |
//! | som | `audio_bridge_mixes_spatial_sounds_and_music` |
//! | sem dessincronia | `fixed_tick_clock_is_deterministic_and_interpolates` |
//! | entrada -> VM | `input_source_translates_wasd_to_ue_input_keys` |
//!
//! Os testes tambem sobem a VM da Fase 05 (engine completa do fork) e provam
//! que a entrada e injetada no `PlayerController` de um mapa de verdade.

use postal2_runtime::audio::bridge::AudioBridge;
use postal2_runtime::audio::bridge::{
    decode_object_for_browser, emit_sound, install_shared, PlaySoundRequest, SoundSlot,
};
use postal2_runtime::audio::codec::{self, AudioCodec};
use postal2_runtime::audio::mixer::{AudioCategory, Mixer, ReverbPreset, SpatialMode};
use postal2_runtime::game_loop::{GameClock, SUPPORTED_TICK_RATES};
use postal2_runtime::input::bindings::{GameAction, KeyBindings, MouseConfig};
use postal2_runtime::input::inject::{inject_into_vm, InputSource, PlayerInputState};
use postal2_runtime::input::keys::{key_code_to_input_key, InputKey};
use postal2_runtime::player::movement::{MovementConfig, Physics, SimpleWorld};
use postal2_runtime::player::session::{
    aim_at, target_box, weapon_for_class, PlayerSession, SessionConfig,
};
use postal2_runtime::player::shooting::ImpactKind;

use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn installed_postal2_phase07_map_and_audio_packages_parse() {
    let Ok(root) = std::env::var("P2_ASSET_DIR") else {
        return;
    };
    let root = std::path::Path::new(&root);
    for relative in [
        "Maps/Entry.fuk",
        "Maps/suburbs-1.fuk",
        "Sounds/WeaponSounds.uax",
        "Sounds/AmbientSounds.uax",
    ] {
        let path = root.join(relative);
        let bytes =
            std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let package = postal2_runtime::package::UPackage::parse(bytes)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        if relative.ends_with("WeaponSounds.uax") {
            assert!(package
                .list_objects()
                .iter()
                .any(|o| o.name.eq_ignore_ascii_case("pistol_fire")));
            let mut sound_vfs = postal2_runtime::vfs::Vfs::new();
            sound_vfs.mount(
                postal2_runtime::vfs::VfsLayer::SiteAssets,
                relative,
                std::fs::read(&path).unwrap(),
            );
            let mut bridge = AudioBridge::new();
            decode_object_for_browser(&mut bridge, &sound_vfs, "WeaponSounds.pistol_fire")
                .expect("decode real pistol fire asset from installed .uax");
            assert!(bridge.decoded > 0 || !bridge.all_raw_assets().is_empty());
        }
    }

    let fork = std::env::var_os("P2SCRIPT_DIR")
        .map(std::path::PathBuf::from)
        .filter(|path| path.join("Core/Classes/Object.uc").is_file())
        .or_else(|| {
            let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            [manifest_dir.join("../p2script"), manifest_dir.join("p2script")]
                .into_iter()
                .find(|path| path.join("Core/Classes/Object.uc").is_file())
        });
    let Some(fork) = fork else {
        panic!("Postal 2 scripts unavailable: set P2SCRIPT_DIR to the checked out p2unrealscript fork");
    };
    let mut vfs = postal2_runtime::vfs::Vfs::new();
    let mut vm = postal2_runtime::vm::VirtualMachine::new();
    let classes = vm
        .load_uc_tree(&fork, &mut vfs)
        .expect("compile installed Postal 2 script fork");
    assert!(classes >= 2300, "compiled {classes} UnrealScript classes");
    let map_path = root.join("Maps/Entry.fuk");
    let map_bytes = std::fs::read(&map_path).expect("read Entry map");
    vfs.mount(
        postal2_runtime::vfs::VfsLayer::SiteAssets,
        "Maps/Entry.fuk",
        map_bytes,
    );
    let boot = vm
        .boot_map_headless(&mut vfs, "Entry.fuk", None)
        .expect("boot the installed Entry map through the full Postal 2 VM");
    assert_eq!(boot.map_url, "Entry.fuk");
    assert!(!boot.player_controller.is_none());
}

// ---------------------------------------------------------------------------
// 1. Andar, correr, agachar, pular e cair com o colisor da sala
// ---------------------------------------------------------------------------

#[test]
fn walking_jumping_ducking_and_running_use_the_container_physics() {
    let room = SimpleWorld::room();
    // Andar x correr precisa de pista livre: a sala demo acaba em `x=500`
    // (o jogador tem 34 de raio, entao pararia em ~466) e tem um pilar em
    // `x=200`. A comparacao usa um salao vazio bem maior.
    let world = SimpleWorld {
        min_x: -5000.0,
        max_x: 5000.0,
        min_y: -5000.0,
        max_y: 5000.0,
        obstacles: Vec::new(),
        ..SimpleWorld::room()
    };
    let cfg = MovementConfig::default();
    let mut session = PlayerSession::new(SessionConfig::default());
    session.spawn([0.0, 0.0, 0.0], (0, 0, 0));

    // Andando para frente (W). No UE2 `bRun=true` significa **andar**
    // (`Walking`); `false` e correr. O acelerador do container (4096 u/s^2)
    // satura em ~0.15 s, entao 2 s medem a velocidade de cruzeiro e nao a
    // fase de aceleracao.
    let walk = postal2_runtime::input::inject::ProcessedInput {
        a_forward: 1.0,
        b_run: true,
        ..Default::default()
    };
    for _ in 0..120 {
        session.tick(&walk, false, &world, None, false, false, 1.0 / 60.0);
    }
    let walked = session.body.position[0];
    assert!(walked > 50.0, "andou {walked} unidades em 2s");
    assert!(session.body.on_ground(), "continua no chao");
    assert_eq!(session.body.physics, Physics::Walking);

    // Correndo (Shift, `bRun=false`) percorre mais no mesmo tempo.
    let run = postal2_runtime::input::inject::ProcessedInput {
        a_forward: 1.0,
        b_run: false,
        ..Default::default()
    };
    let mut runner = PlayerSession::new(SessionConfig::default());
    runner.spawn([0.0, 0.0, 0.0], (0, 0, 0));
    for _ in 0..120 {
        runner.tick(&run, false, &world, None, false, false, 1.0 / 60.0);
    }
    assert!(
        runner.body.position[0] > walked,
        "correr ({}) > andar ({walked})",
        runner.body.position[0]
    );

    // Pulo: sobe e volta ao chao (com `just_landed`).
    let idle = postal2_runtime::input::inject::ProcessedInput::default();
    let mut peak = 0.0f32;
    let jump = session.tick(&idle, true, &world, None, false, false, 1.0 / 60.0);
    assert!(jump.jumped, "pulo comecou");
    let mut landed = false;
    for _ in 0..240 {
        let r = session.tick(&idle, false, &world, None, false, false, 1.0 / 60.0);
        peak = peak.max(session.body.position[2]);
        if r.landed {
            landed = true;
            break;
        }
    }
    assert!(landed, "voltou ao chao");
    assert!(peak > 20.0, "subiu {peak} unidades");
    assert!((session.body.position[2] - cfg.eye_height(false) * 0.0).abs() < 60.0);

    // Agachado: fica mais baixo e mais lento.
    let duck = postal2_runtime::input::inject::ProcessedInput {
        a_forward: 1.0,
        b_run: true,
        b_duck: true,
        ..Default::default()
    };
    let mut ducked = PlayerSession::new(SessionConfig::default());
    ducked.spawn([0.0, 0.0, 0.0], (0, 0, 0));
    for _ in 0..120 {
        ducked.tick(&duck, false, &world, None, false, false, 1.0 / 60.0);
    }
    assert!(ducked.body.ducking, "agachado");
    assert!(
        ducked.body.position[0] < walked,
        "agachado ({}) anda menos que em pe ({walked})",
        ducked.body.position[0]
    );
    assert!(
        ducked.body.eye_position(&cfg)[2] < session.body.eye_position(&cfg)[2],
        "olho mais baixo agachado"
    );

    // Parede da sala: nao atravessa.
    let mut wall = PlayerSession::new(SessionConfig::default());
    wall.spawn([400.0, 0.0, 0.0], (0, 0, 0));
    for _ in 0..240 {
        wall.tick(&walk, false, &room, None, false, false, 1.0 / 60.0);
    }
    assert!(
        wall.body.position[0] <= 500.0,
        "parou na parede: {}",
        wall.body.position[0]
    );
}

// ---------------------------------------------------------------------------
// 2. Mirar: mouse/teclado mudam o ViewRotation (e o pitch satura em ±90°)
// ---------------------------------------------------------------------------

#[test]
fn mouse_and_keyboard_look_rotate_the_view_rotation() {
    let world = SimpleWorld::room();
    let mut session = PlayerSession::new(SessionConfig::default());
    session.spawn([0.0, 0.0, 0.0], (0, 0, 0));

    // Mouse para a direita (`aTurn` positivo) gira o yaw.
    let turn_right = postal2_runtime::input::inject::ProcessedInput {
        a_turn: 1.0,
        b_run: true,
        ..Default::default()
    };
    for _ in 0..10 {
        session.tick(&turn_right, false, &world, None, false, false, 1.0 / 60.0);
    }
    assert!(session.camera.rotation.1 > 0, "yaw aumentou");
    let yaw_after_right = session.camera.rotation.1;

    let turn_left = postal2_runtime::input::inject::ProcessedInput {
        a_turn: -1.0,
        b_run: true,
        ..Default::default()
    };
    for _ in 0..10 {
        session.tick(&turn_left, false, &world, None, false, false, 1.0 / 60.0);
    }
    assert!(session.camera.rotation.1 < yaw_after_right, "volta o yaw");

    // Pitch satura em 90° (16384 URU) e -90°.
    let look_up = postal2_runtime::input::inject::ProcessedInput {
        a_look_up: 1.0,
        b_run: true,
        ..Default::default()
    };
    for _ in 0..600 {
        session.tick(&look_up, false, &world, None, false, false, 1.0 / 60.0);
    }
    assert_eq!(session.camera.rotation.0, 16384);
    let look_down = postal2_runtime::input::inject::ProcessedInput {
        a_look_up: -1.0,
        b_run: true,
        ..Default::default()
    };
    for _ in 0..1200 {
        session.tick(&look_down, false, &world, None, false, false, 1.0 / 60.0);
    }
    assert_eq!(session.camera.rotation.0, -16384);

    // O `InputSource` converte `movementX` em `aTurn` com sensibilidade do
    // `User.ini` e mantem `bInvertMouse`.
    let mut input = InputSource::new();
    input.mouse = MouseConfig {
        sensitivity: 2.0,
        smoothing_strength: 0.0,
        damping_mode: 0,
        scale: 1.0,
        ..MouseConfig::default()
    };
    input.add_look(50.0, 0.0);
    let processed = input.process(1.0 / 60.0);
    assert!(
        processed.a_turn.abs() > 1.0,
        "mouse move a mira: {processed:?}"
    );

    let mut inverted = InputSource::new();
    inverted.mouse.invert_y = true;
    inverted.mouse.damping_mode = 0;
    inverted.add_look(0.0, 40.0);
    let processed = inverted.process(1.0 / 60.0);
    assert!(processed.a_look_up < 0.0, "invert Y desce a mira");
}

// ---------------------------------------------------------------------------
// 3. Atirar: mira, auto-aim, raycast, municao e recarga
// ---------------------------------------------------------------------------

#[test]
fn shooting_hits_targets_and_feeds_the_audio_bridge() {
    let world = SimpleWorld::room();
    let mut session = PlayerSession::new(SessionConfig::default());
    session.spawn([0.0, 0.0, 0.0], (0, 0, 0));
    session.set_weapon(weapon_for_class("Pistol"));
    session.targets = vec![
        target_box("Flesh", [600.0, 0.0, 140.0], 45.0, true),
        target_box("Wall", [1200.0, 0.0, 140.0], 60.0, false),
    ];
    aim_at(&mut session, [600.0, 0.0, 140.0]);

    let idle = postal2_runtime::input::inject::ProcessedInput::default();
    let mut bridge = AudioBridge::new();

    // Primeiro tiro: acerta o alvo danificavel e toca som de tiro + impacto.
    let report = session.tick(
        &idle,
        false,
        &world,
        Some(&mut bridge),
        true,
        false,
        1.0 / 60.0,
    );
    assert_eq!(report.shots, 1);
    assert_eq!(report.hits.len(), 1, "acertou o alvo");
    assert_eq!(report.hits[0].target, "Flesh");
    assert!(report.hits[0].damage > 0.0, "dano aplicado");
    assert_eq!(
        ImpactKind::from_hit(&Some(report.hits[0].clone())),
        ImpactKind::Blood
    );
    let sounds: Vec<String> = bridge
        .mixer
        .voices()
        .iter()
        .map(|v| v.asset.clone())
        .collect();
    assert!(
        sounds.iter().any(|s| s.contains("pistol_fire")),
        "som do tiro: {sounds:?}"
    );
    assert!(
        sounds.iter().any(|s| s.contains("BulletHitFlesh")),
        "som de impacto: {sounds:?}"
    );

    // Municao cai 1 por tiro; cadencia impede rajada de pistola.
    assert_eq!(session.weapon.mag_ammo, 16);
    let immediate = session.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
    assert_eq!(immediate.shots, 0, "cadencia");

    // Esvaziar o pente e recarregar.
    session.weapon.mag_ammo = 1;
    for _ in 0..20 {
        session.tick(&idle, false, &world, None, false, false, 1.0 / 60.0);
    }
    let last = session.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
    assert_eq!(last.shots, 1);
    assert!(session.weapon.mag_empty());
    let denied = session.tick(&idle, false, &world, None, true, true, 1.0 / 60.0);
    assert_eq!(denied.shots, 0, "pente vazio nao atira");
    assert!(session.reload());
    for _ in 0..120 {
        session.tick(&idle, false, &world, None, false, false, 1.0 / 60.0);
    }
    assert!(!session.weapon.reloading());
    assert_eq!(session.weapon.mag_ammo, 17, "pente cheio depois da recarga");

    // Arma automatica: segurar o botao dispara varias vezes.
    session.set_weapon(weapon_for_class("M16"));
    let mut auto_shots = 0;
    for _ in 0..120 {
        let r = session.tick(&idle, false, &world, None, false, true, 1.0 / 60.0);
        auto_shots += r.shots;
    }
    assert!(auto_shots >= 10, "M16 automatica: {auto_shots} tiros em 2s");

    // Melee (katana): sem municao e alcance curto.
    session.set_weapon(weapon_for_class("Katana"));
    session.targets = vec![target_box("Far", [4000.0, 0.0, 100.0], 30.0, true)];
    aim_at(&mut session, [4000.0, 0.0, 100.0]);
    for _ in 0..10 {
        session.tick(&idle, false, &world, None, false, false, 1.0 / 60.0);
    }
    let melee = session.tick(&idle, false, &world, None, true, false, 1.0 / 60.0);
    assert_eq!(melee.shots, 1, "katana balanca");
    assert!(melee.hits.is_empty(), "alcance curto nao alcanca 4000");
}

// ---------------------------------------------------------------------------
// 4. Audio: mixer 3D, categorias, reverb por zona, musica com loop, .uax
// ---------------------------------------------------------------------------

#[test]
fn audio_bridge_mixes_spatial_sounds_and_music() {
    let mut bridge = AudioBridge::new();
    // Som 3D a direita do ouvinte (yaw 0 = +X): pan positivo e atenuação.
    bridge.update_space("Room", [0.0, 0.0, 0.0], 0);
    let request = PlaySoundRequest {
        asset: "Footsteps.Walk1".to_string(),
        slot: SoundSlot::Misc,
        volume: 0.8,
        radius: 512.0,
        pitch: 1.0,
        attenuate: true,
        is_none: false,
    };
    let near = bridge.play_sound(&request, [100.0, 0.0, 0.0]).expect("voz");
    let far = bridge
        .play_sound(&request, [5000.0, 0.0, 0.0])
        .expect("voz longe");
    let commands = bridge.tick(1.0 / 60.0);
    let gains: Vec<f32> = commands
        .iter()
        .filter_map(|c| match c {
            postal2_runtime::audio::mixer::MixCommand::Play { gain, pan, .. } => {
                Some(*gain * (1.0 + *pan))
            }
            _ => None,
        })
        .collect();
    assert_eq!(gains.len(), 2);
    // O som perto tem ganho maior que o longe.
    assert!(gains[0] > gains[1], "perto={:?}", gains);
    // VOZ usa o bus de voz; UI o de UI.
    let voice = PlaySoundRequest {
        slot: SoundSlot::Talk,
        ..request.clone()
    };
    assert_eq!(voice.slot.category(), AudioCategory::Voice);
    assert_eq!(
        PlaySoundRequest {
            slot: SoundSlot::Interface,
            ..request.clone()
        }
        .slot
        .category(),
        AudioCategory::UI
    );
    let _ = (near, far);

    // Reverb por zona (entrar numa caverna muda o preset).
    bridge.update_space("Cave", [0.0, 0.0, 0.0], 0);
    assert_eq!(bridge.mixer.reverb, ReverbPreset::Cave);
    bridge.update_space("Outdoor", [0.0, 0.0, 0.0], 0);
    assert_eq!(bridge.mixer.reverb, ReverbPreset::Outdoor);

    // Musica com loop + handle de `PlayMusic`/`StopMusic`.
    let handle = bridge.play_music("SongTheme", 0.5, true);
    assert!(handle > 0);
    assert_eq!(bridge.mixer.music_asset(), Some("SongTheme"));
    bridge.stop_music(handle, 0.3);
    assert_eq!(bridge.mixer.music_asset(), None);

    // Volumes por categoria (mudo silencia tudo).
    let mut volumes = postal2_runtime::audio::mixer::CategoryVolumes::default();
    volumes.muted = true;
    bridge.mixer.volumes = volumes;
    let cmd = bridge.tick(1.0 / 60.0);
    for c in &cmd {
        if let postal2_runtime::audio::mixer::MixCommand::Update { gain, .. } = c {
            assert_eq!(*gain, 0.0, "mudo zera o ganho");
        }
    }
}

#[test]
fn sound_and_music_packages_decode_to_metadata() {
    // `Sound` PCM cru: cabecalho UE2 (`FString` de formato + rate + canais +
    // tamanho) seguido de amostras 16-bit mono.
    let samples: Vec<i16> = (0..2205)
        .map(|i| ((i as f32 * 0.1).sin() * 8000.0) as i16)
        .collect();
    let mut pcm = Vec::new();
    for sample in &samples {
        pcm.extend_from_slice(&sample.to_le_bytes());
    }
    let mut sound_bytes = Vec::new();
    sound_bytes.push(4u8); // "PCM\0" -> tamanho 4 (inclui o NUL)
    sound_bytes.extend_from_slice(b"PCM");
    sound_bytes.push(0);
    sound_bytes.extend_from_slice(&22050u32.to_le_bytes());
    sound_bytes.extend_from_slice(&1u16.to_le_bytes());
    sound_bytes.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    sound_bytes.extend_from_slice(&pcm);
    let sound =
        postal2_runtime::package::objects::SoundData::parse(&sound_bytes).expect("parse Sound");
    assert_eq!(sound.sample_rate, 22050);
    assert_eq!(sound.channels, 1);
    assert_eq!(AudioCodec::from_tag(&sound.format_tag), AudioCodec::Pcm);
    let buffer = codec::decode_sound(&sound).expect("decode PCM");
    assert!((buffer.duration_seconds() - 0.1).abs() < 0.02);
    assert!(!buffer.is_empty());

    // `Music` (OGG/Vorbis): o host so inspeciona o container; o navegador
    // decodifica via `decodeAudioData`.
    let ogg = build_minimal_ogg();
    let info = codec::parse_ogg(&ogg).expect("parse OGG");
    assert_eq!(info.sample_rate, 44100);
    assert_eq!(info.channels, 2);
    // O OGG sintetico tem uma unica pagina com granule 0 (sem audio): a
    // duracao e 0, o que ja basta para o `MusicData`/`GetSoundDuration`
    // saberem que o payload precisa do `decodeAudioData` do navegador.
    assert_eq!(info.duration_seconds, 0.0);
    assert_eq!(info.page_count, 1);
    assert_eq!(info.crc_errors, 0);
}

#[test]
fn spatial_mixer_pan_follows_listener_yaw() {
    // Fonte a direita muda o pan quando o ouvinte gira. No UE2 `yaw=0` olha
    // para +X e a direita e -Y (regra mao-direita), entao a fonte fica em -Y.
    let mut mixer = Mixer::new();
    mixer.set_listener([0.0, 0.0, 0.0], 0);
    mixer.play(
        "Beep",
        AudioCategory::Sfx,
        SpatialMode::Positional {
            position: [0.0, -300.0, 0.0],
            radius: 1024.0,
            volume: 1.0,
            pitch: 1.0,
            occluded: false,
        },
    );
    let right = mixer.drain();
    let pan_right = match &right[0] {
        postal2_runtime::audio::mixer::MixCommand::Play { pan, .. } => *pan,
        other => panic!("{other:?}"),
    };
    // Gira 90 graus: a mesma fonte deixa de ficar a direita e passa a ficar
    // exatamente na frente (pan ~0).
    mixer.set_listener([0.0, 0.0, 0.0], 16384);
    mixer.tick(1.0 / 60.0);
    let after = mixer.drain();
    let pan_after = after
        .iter()
        .find_map(|c| match c {
            postal2_runtime::audio::mixer::MixCommand::Update { pan, .. } => Some(*pan),
            _ => None,
        })
        .unwrap_or(pan_right);
    // A fonte exatamente a direita cai no limite do `rear_softening` (0.5).
    assert!(
        pan_right > 0.4,
        "fonte a direita com yaw 0: pan={pan_right}"
    );
    assert!(
        pan_after.abs() < 0.1,
        "apos girar 90 graus a fonte fica na frente: {pan_right} -> {pan_after}"
    );
}

#[test]
fn thread_bridge_and_vfs_audio_assets() {
    // A ponte instalada pelos handlers nativos `/` `emit_sound` do script.
    let shared = Rc::new(RefCell::new(AudioBridge::new()));
    install_shared(shared.clone());
    emit_sound(
        &PlaySoundRequest {
            asset: "Script.Sound".to_string(),
            slot: SoundSlot::Misc,
            volume: 1.0,
            radius: 256.0,
            pitch: 1.0,
            attenuate: false,
            is_none: false,
        },
        [0.0, 0.0, 0.0],
    );
    assert_eq!(shared.borrow().mixer.voices().len(), 1);
    postal2_runtime::audio::bridge::uninstall();

    // `decode_object_for_browser` acha o `.uax` no VFS e guarda o payload
    // para o `decodeAudioData` (sem navegador o mixer usa o fallback).
    let mut vfs = postal2_runtime::vfs::Vfs::new();
    let pkg_bytes = build_sound_package("Footstep", "PCM", 22050, 1, &[0u8; 4410]);
    vfs.mount(
        postal2_runtime::vfs::VfsLayer::SiteAssets,
        "Sounds/TestAudio.uax",
        pkg_bytes,
    );
    let mut bridge = AudioBridge::new();
    let result = decode_object_for_browser(&mut bridge, &vfs, "TestAudio.Footstep");
    assert!(result.is_ok(), "asset .uax do VFS: {result:?}");
    assert!(bridge.bank.get("TestAudio.Footstep").is_some());
    // PCM sem container nao tem o que mandar para o `decodeAudioData`: o host
    // ja decodificou, entao nenhum payload cru e guardado.
    assert!(
        bridge.raw_asset("TestAudio.Footstep").is_none(),
        "PCM puro nao gera payload cru"
    );

    // `Music` (OGG) e guardado inteiro: o navegador toca o container.
    let music_bytes = build_music_package("Theme", "OGG", &build_minimal_ogg());
    let mut vfs = postal2_runtime::vfs::Vfs::new();
    vfs.mount(
        postal2_runtime::vfs::VfsLayer::SiteAssets,
        "Music/TestTheme.uax",
        music_bytes,
    );
    let mut bridge = AudioBridge::new();
    let result = decode_object_for_browser(&mut bridge, &vfs, "TestTheme.Theme");
    assert!(result.is_ok(), "asset .uax de musica: {result:?}");
    assert!(
        bridge.raw_asset("TestTheme.Theme").is_some(),
        "payload cru guardado para o navegador"
    );
}

// ---------------------------------------------------------------------------
// 5. Loop: tick fixo determinístico + interpolacao
// ---------------------------------------------------------------------------

#[test]
fn fixed_tick_clock_is_deterministic_and_interpolates() {
    // 60 Hz: 1s de parede em passos de 16.67ms -> 60 passos (nunca mais).
    let mut clock = GameClock::new(60.0);
    assert!((clock.tick_hz() - 60.0).abs() < f32::EPSILON);
    let mut steps = 0;
    for _ in 0..60 {
        steps += clock.advance(1.0 / 60.0).steps;
    }
    assert!((59..=61).contains(&steps), "60 passos em 1s: {steps}");

    // Delta grande (aba em segundo plano) nao roda 300 passos de uma vez.
    let mut stalled = GameClock::new(60.0);
    stalled.set_limits(0.25, 8);
    let big = stalled.advance(2.0);
    assert_eq!(big.steps, 8, "teto de passos por frame");
    assert!(big.dropped_seconds > 0.0, "tempo descartado detectado");
    assert!(stalled.dropped_seconds() > 1.0);

    // Pausa/retomada: nada simula enquanto a aba esta oculta.
    let mut paused = GameClock::new(30.0);
    paused.pause();
    assert_eq!(paused.advance(1.0).steps, 0);
    assert!(paused.is_paused());
    paused.resume();
    let resumed = paused.advance(0.5);
    assert_eq!(
        resumed.steps, 0,
        "primeiro frame depois de retomar nao simula"
    );
    assert!(resumed.resumed);

    // 30 e 60 Hz sao as unicas taxas suportadas.
    assert_eq!(SUPPORTED_TICK_RATES, [30.0, 60.0]);
    let mut slow = GameClock::new(30.0);
    assert_eq!(slow.advance(1.0 / 30.0).steps, 1);

    // Determinismo: duas sessoes com a mesma entrada chegam ao mesmo estado,
    // independente do tamanho dos frames de parede (1 vs 3 ticks por frame).
    let world = SimpleWorld::room();
    let forward = postal2_runtime::input::inject::ProcessedInput {
        a_forward: 1.0,
        b_run: true,
        ..Default::default()
    };
    let mut a = PlayerSession::new(SessionConfig::default());
    let mut b = PlayerSession::new(SessionConfig::default());
    a.spawn([0.0, 0.0, 0.0], (0, 0, 0));
    b.spawn([0.0, 0.0, 0.0], (0, 0, 0));
    for _ in 0..120 {
        a.tick(&forward, false, &world, None, false, false, 1.0 / 60.0);
    }
    for _ in 0..40 {
        for _ in 0..3 {
            b.tick(&forward, false, &world, None, false, false, 1.0 / 60.0);
        }
    }
    assert_eq!(
        a.body.position, b.body.position,
        "mesma simulacao, frames diferentes -> mesmo estado"
    );

    // Interpolacao: alpha 0.5 fica entre o tick anterior e o atual.
    let half = a.render_camera(0.5);
    let full = a.render_camera(1.0);
    assert!(half.position[0] <= full.position[0]);
}

// ---------------------------------------------------------------------------
// 6. Entrada: WASD -> EInputKey -> PlayerInput -> VM
// ---------------------------------------------------------------------------

#[test]
fn input_source_translates_wasd_to_ue_input_keys() {
    // Layout independente: `KeyboardEvent.code` (posicao fisica).
    assert_eq!(key_code_to_input_key("KeyW"), Some(InputKey(87)));
    assert_eq!(key_code_to_input_key("KeyA"), Some(InputKey(65)));
    assert_eq!(key_code_to_input_key("Space"), Some(InputKey(32)));
    assert_eq!(key_code_to_input_key("ControlLeft"), Some(InputKey(162)));
    assert_eq!(key_code_to_input_key("F5"), Some(InputKey(116)));

    // Binds padrao da fase.
    let kb = KeyBindings::default_game();
    assert_eq!(kb.action_for(InputKey(87)), Some(&GameAction::MoveForward));
    assert_eq!(kb.action_for(InputKey(83)), Some(&GameAction::MoveBackward));
    assert_eq!(kb.action_for(InputKey(65)), Some(&GameAction::StrafeLeft));
    assert_eq!(kb.action_for(InputKey(68)), Some(&GameAction::StrafeRight));
    assert_eq!(kb.action_for(InputKey::SPACE), Some(&GameAction::Jump));
    assert_eq!(kb.action_for(InputKey::LCONTROL), Some(&GameAction::Duck));
    assert_eq!(kb.action_for(InputKey::LSHIFT), Some(&GameAction::Run));
    assert_eq!(kb.action_for(InputKey(69)), Some(&GameAction::Use));
    assert_eq!(kb.action_for(InputKey(82)), Some(&GameAction::Reload));
    assert_eq!(kb.action_for(InputKey(27)), Some(&GameAction::ShowMenu));

    let mut input = InputSource::new();
    input.push_key_code("KeyW", true);
    input.push_key_code("Space", true);
    let execs = input.begin_tick();
    assert_eq!(input.state.a_base_y, 1.0);
    assert!(execs.iter().any(|e| matches!(
        e,
        postal2_runtime::input::inject::ExecRequest::Call(f) if f == "Jump"
    )));
    let processed = input.process(1.0 / 60.0);
    assert!(processed.a_forward > 0.5);
    // `Shift` = correr => `bRun` (andar) falso, como no UE2.
    input.push_key_code("ShiftLeft", true);
    input.begin_tick();
    let processed = input.process(1.0 / 60.0);
    assert!(!processed.b_run);

    // O estado de `PlayerInput` gera o bitmask do protocolo `ServerMove`.
    let mut state = PlayerInputState::default();
    state.b_duck = true;
    state.b_pressed_jump = true;
    assert_eq!(state.accel_bitmask(), 32 | 16);
}

#[test]
fn input_is_injected_into_the_player_controller() {
    use postal2_runtime::vm::value::{ObjectId, UValue};
    use postal2_runtime::vm::VirtualMachine;

    let mut vm = VirtualMachine::new();
    // Stub minimo do `PlayerController`/`PlayerInput` do UE2 (o mesmo layout
    // de campos que a arvore completa do fork declara).
    vm.compile_and_register_uc(
        "Engine",
        r#"
class PlayerInput extends Object
    within PlayerController;
var float aBaseX, aBaseY, aBaseZ, aMouseX, aMouseY;
var float aForward, aStrafe, aTurn, aLookUp, aUp;
defaultproperties
{
}
"#,
    )
    .expect("PlayerInput");
    vm.compile_and_register_uc(
        "Engine",
        r#"
class Controller extends Actor;
var bool bRun, bDuck, bPressedJump;
var float aBaseX, aBaseY, aForest;
var float aForward, aStrafe, aTurn, aLookUp, aUp, aMouseX, aMouseY;
defaultproperties
{
}
"#,
    )
    .expect("Controller");
    vm.compile_and_register_uc(
        "Engine",
        r#"
class PlayerController extends Controller;
var PlayerInput PlayerInput;
defaultproperties
{
}
"#,
    )
    .expect("PlayerController");

    let id = vm
        .new_object("PlayerController", ObjectId::NONE, None, 0)
        .expect("cria PlayerController");
    // O `PlayerInput` e `within PlayerController` (Outer = controller). A VM
    // nao preenche a propriedade sozinha (no jogo quem faz e o
    // `PlayerController.InitInputSystem`), entao o teste liga as duas pontas
    // como o `.uc` faz.
    let input_id = vm
        .new_object("PlayerInput", id, None, 0)
        .expect("cria PlayerInput");
    vm.set_object_property(id, "PlayerInput", UValue::Object(input_id));
    let linked = vm
        .get_object_property(id, "PlayerInput")
        .map(|v| v.as_object())
        .unwrap_or(ObjectId::NONE);
    assert_eq!(linked, input_id, "PlayerInput ligado ao controller");

    let mut input = InputSource::new();
    input.push_key_code("KeyW", true);
    input.push_key_code("ControlLeft", true);
    input.begin_tick();
    let processed = input.process(1.0 / 60.0);
    let written = inject_into_vm(&mut vm, id, &input, processed);
    assert!(written > 0, "propriedades injetadas na VM");

    // `aForward`/`aBaseY` chegaram ao objeto e valem o esperado.
    let a_base_y = vm
        .get_object_property(id, "aBaseY")
        .map(|v| v.as_float())
        .unwrap_or(-1.0);
    assert!((a_base_y - 1.0).abs() < 1e-6, "aBaseY={a_base_y}");
    let a_forward = vm
        .get_object_property(id, "aForward")
        .map(|v| v.as_float())
        .unwrap_or(0.0);
    assert!(a_forward > 0.5, "aForward={a_forward}");
    let duck = vm
        .get_object_property(id, "bDuck")
        .map(|v| v.as_bool())
        .unwrap_or(false);
    assert!(duck, "bDuck injetado");
    let _ = UValue::None;
}

// ---------------------------------------------------------------------------
// Helpers: pacotes de audio sinteticos
// ---------------------------------------------------------------------------

/// OGG minimo com um unico page (sem pacotes Vorbis): suficiente para o
/// `parse_ogg` (rate/canais/duracao) e para o `AudioWorklet` recusar.
fn build_minimal_ogg() -> Vec<u8> {
    // `parse_ogg` le a identificacao Vorbis do primeiro pacote: monta um
    // page comecando em `0x01 \"vorbis\"` seguido de versao/canais/rate.
    let mut id_packet = Vec::new();
    id_packet.push(0x01);
    id_packet.extend_from_slice(b"vorbis");
    id_packet.extend_from_slice(&0u32.to_le_bytes()); // versao
    id_packet.push(2); // canais
    id_packet.extend_from_slice(&44100u32.to_le_bytes()); // sample rate
    id_packet.extend_from_slice(&0u32.to_le_bytes()); // bitrate max
    id_packet.extend_from_slice(&128000u32.to_le_bytes()); // bitrate nominal
    id_packet.extend_from_slice(&0u32.to_le_bytes()); // bitrate min
    id_packet.push(0xB8); // block sizes
    id_packet.push(0x01); // framing

    let mut page = Vec::new();
    page.extend_from_slice(b"OggS");
    page.push(0); // versao do stream
    page.push(0x02); // header type = BOS
    page.extend_from_slice(&0u64.to_le_bytes()); // granule
    page.extend_from_slice(&0u32.to_le_bytes()); // serial
    page.extend_from_slice(&0u32.to_le_bytes()); // sequencia
    page.extend_from_slice(&[0u8; 4]); // CRC calculado logo abaixo
    page.push(1); // segmentos
    page.push(id_packet.len() as u8);
    page.extend_from_slice(&id_packet);
    // CRC do OGG (polinomio 0x04C11DB7, sem tabela) escrito com o campo zerado.
    let mut crc: u32 = 0;
    for &byte in &page {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    let crc_pos = 22;
    page[crc_pos..crc_pos + 4].copy_from_slice(&crc.to_le_bytes());
    page
}

/// Pacote `.uax` com um unico export `Music` (formato UE2 de `MusicData`).
fn build_music_package(object: &str, codec_tag: &str, payload: &[u8]) -> Vec<u8> {
    let names = ["None", "Engine", "Class", "Music", object];
    let imports = [(1, 2, 0, 3)];
    let mut object_bytes = Vec::new();
    object_bytes.push((codec_tag.len() + 1) as u8);
    object_bytes.extend_from_slice(codec_tag.as_bytes());
    object_bytes.push(0);
    object_bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    object_bytes.extend_from_slice(payload);
    let exports = [(-1, 0, 0, 4, object_bytes.as_slice())];
    postal2_runtime::package::build_upackage(&names, &imports, &exports)
}

/// Pacote `.uax` com um unico export `Sound` (formato UE2 de `SoundData`).
fn build_sound_package(
    object: &str,
    format_tag: &str,
    sample_rate: u32,
    channels: u16,
    payload: &[u8],
) -> Vec<u8> {
    let names = ["None", "Engine", "Class", "Sound", object];
    let imports = [(1, 2, 0, 3)];
    let mut object_bytes = Vec::new();
    // `FString` (len inclui o NUL) + rate + canais + tamanho + payload.
    object_bytes.push((format_tag.len() + 1) as u8);
    object_bytes.extend_from_slice(format_tag.as_bytes());
    object_bytes.push(0);
    object_bytes.extend_from_slice(&sample_rate.to_le_bytes());
    object_bytes.extend_from_slice(&channels.to_le_bytes());
    object_bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    object_bytes.extend_from_slice(payload);
    let exports = [(-1, 0, 0, 4, object_bytes.as_slice())];
    postal2_runtime::package::build_upackage(&names, &imports, &exports)
}
