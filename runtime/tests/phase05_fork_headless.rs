//! Testes de integracao da Phase 05 — Runtime de UnrealScript (VM).
//!
//! Cobre:
//! 1. Modelo de objetos (`UObject`/`UClass`/`UState`/`UFunction`/`UProperty`), GC, `defaultproperties`,
//!    heranca, `config` (`Postal2.ini` / `User.ini`) e `localized` (`.int`).
//! 2. Bytecode VM: chamadas, `state`/`goto`/`latent` (`Sleep`), `replication` (stub SP), `delegate`,
//!    `iterator` / `foreach`, `Spawn` / `Destroy`, `SetTimer` / `Timer` e `Tick`.
//! 3. Cobertura de 100% dos 467 metodos `native`/`intrinsic` declarados nos 2.325 arquivos `.uc` do fork
//!    (42 pacotes + `IpDrv`/`Window` stubs).
//! 4. `SaveGame` / `LoadGame` compativel com `UPackage` (`.usa`) em `ModsOpfs` + `ConsoleCommand()` / `exec`.
//! 5. Execucao de `Engine.TestInfo` (suite oficial UE2 de conformidade da VM) + boot headless completo
//!    com `Engine.GameInfo` e `Postal2Game.P2GameInfoSingle` + `P2Player` sem nenhuma excecao de script.

use std::path::PathBuf;

use postal2_runtime::package::{build_upackage, UPackage};
use postal2_runtime::vfs::{Vfs, VfsLayer};
use postal2_runtime::vm::savegame::check_save_game;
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
    let candidates = [
        manifest_dir.join("../p2script"),
        manifest_dir.join("p2script"),
        PathBuf::from("/tmp/p2script"),
    ];
    candidates
        .into_iter()
        .find(|c| c.join("Core/Classes/Object.uc").is_file())
}

fn build_synthetic_map_package() -> Vec<u8> {
    let names = [
        "None",         // 0
        "Engine",       // 1
        "Class",        // 2
        "LevelInfo",    // 3
        "LevelInfo0",   // 4
        "PlayerStart",  // 5
        "PlayerStart0", // 6
        "PathNode",     // 7
        "PathNode0",    // 8
    ];
    let imports = [
        (1, 2, 0, 3),
        (1, 2, 0, 5),
        (1, 2, 0, 7),
    ];
    let empty = [0u8];
    let exports = [
        (-1, 0, 0, 4, empty.as_slice()),
        (-2, 0, 0, 6, empty.as_slice()),
        (-3, 0, 0, 8, empty.as_slice()),
    ];
    build_upackage(&names, &imports, &exports)
}

#[test]
fn object_model_inheritance_gc_config_and_localized() {
    let mut vfs = Vfs::new();
    vfs.write_text(
        VfsLayer::SiteAssets,
        "System/Postal2.ini",
        "[TestPkg.ConfigBase]\nMaxQuota=42\n",
    );
    vfs.write_text(
        VfsLayer::SiteAssets,
        "System/TestPkg.int",
        "[ConfigChild]\nDisplayTitle=\"Localized Postal Dude\"\n",
    );

    let mut vm = VirtualMachine::new();
    vm.compile_and_register_uc(
        "Core",
        r#"
class Object native;
var name Name;
var class Class;
var Object Outer;
native function SaveConfig();
native static final function string Localize(string SectionName, string KeyName, string PackageName);
"#,
    )
    .unwrap();
    vm.compile_and_register_uc(
        "TestPkg",
        r#"
class ConfigBase extends Object config;
var config int MaxQuota;
var int BaseBonus;
var ConfigBase Peer;
function int ComputeTotal() {
    return MaxQuota + BaseBonus;
}
defaultproperties {
    MaxQuota=10
    BaseBonus=5
}
"#,
    )
    .unwrap();
    vm.compile_and_register_uc(
        "TestPkg",
        r#"
class ConfigChild extends ConfigBase config;
var localized string DisplayTitle;
function int ComputeTotal() {
    return Super.ComputeTotal() * 2;
}
function MutateAndSave(int NewQuota) {
    MaxQuota = NewQuota;
    SaveConfig();
}
defaultproperties {
    BaseBonus=8
    DisplayTitle="Fallback Title"
}
"#,
    )
    .unwrap();

    vm.post_initialize(&mut vfs).unwrap();

    // Verifica heranca + override de INI (`MaxQuota=42`) + override `.int` (`DisplayTitle`)
    let child_id = vm
        .new_object("ConfigChild", vm.level_info, Some("Child0"), 0)
        .unwrap();
    assert_eq!(
        vm.get_object_property(child_id, "MaxQuota"),
        Some(UValue::Int(42))
    );
    assert_eq!(
        vm.get_object_property(child_id, "DisplayTitle"),
        Some(UValue::String("Localized Postal Dude".to_string()))
    );

    let total = vm
        .call_function_with_vfs(&mut vfs, child_id, "ComputeTotal", &[])
        .unwrap();
    assert_eq!(total, UValue::Int((42 + 8) * 2));

    // Persistencia de `SaveConfig()` no VFS
    vm.call_function_with_vfs(&mut vfs, child_id, "MutateAndSave", &[UValue::Int(99)])
        .unwrap();
    let saved_ini = vfs.read_text("System/Postal2.ini").unwrap();
    assert!(saved_ini.contains("MaxQuota=99"), "INI salvo: {saved_ini}");

    // Grafo ciclico orfao deve ser coletado pelo GC enquanto objetos enraizados sobrevivem
    vm.set_object_property(vm.level_info, "KeepRef", UValue::Object(child_id));
    let orphan_a = vm
        .new_object("ConfigBase", ObjectId::NONE, None, 0)
        .unwrap();
    let orphan_b = vm
        .new_object("ConfigBase", ObjectId::NONE, None, 0)
        .unwrap();
    vm.set_object_property(orphan_a, "Peer", UValue::Object(orphan_b));
    vm.set_object_property(orphan_b, "Peer", UValue::Object(orphan_a));

    let gc = vm.collect_garbage();
    assert!(gc.collected >= 2);
    assert!(vm.heap.contains(child_id));
    assert!(!vm.heap.contains(orphan_a));
    assert!(!vm.heap.contains(orphan_b));
}

#[test]
fn bytecode_vm_states_latent_delegates_iterators_timers_and_replication_stub() {
    let mut vfs = Vfs::new();
    let mut vm = VirtualMachine::new();

    vm.compile_and_register_uc(
        "Core",
        r#"
class Object native;
var name Name;
var class Class;
var Object Outer;
native final function GotoState(optional name NewState, optional name Label);
native final function bool IsInState(name TestState);
native final function name GetStateName();
"#,
    )
    .unwrap();

    vm.compile_and_register_uc(
        "Engine",
        r#"
class Actor extends Object native;
var Actor Level;
var Actor XLevel;
var Actor Owner;
var vector Location;
var rotator Rotation;
var name Tag;
var name InitialState;
var float TimerRate;
var float TimerCounter;
var bool bTimerLoop;
var bool bDeleteMe;
var bool bStatic;
var bool bNoDelete;
var bool bScriptInitialized;
var byte Role;

replication {
    reliable if (Role == 4)
        Location, Rotation;
}

native final latent function Sleep(float Seconds);
native final function SetTimer(float NewTimerRate, bool bLoop);
native final function Actor Spawn(class<Actor> SpawnClass, optional Actor SpawnOwner, optional name SpawnTag, optional vector SpawnLocation, optional rotator SpawnRotation);
native final function bool Destroy();
native final iterator function AllActors(class<Actor> BaseClass, out Actor OutActor, optional name MatchTag);

event PreBeginPlay();
event BeginPlay();
event PostBeginPlay();
simulated event SetInitialState() {
    bScriptInitialized = true;
    if (InitialState != '')
        GotoState(InitialState);
    else
        GotoState('Auto');
}
event PostNetBeginPlay();
event Timer();
event Tick(float DeltaTime);
event Destroyed();
"#,
    )
    .unwrap();

    vm.compile_and_register_uc(
        "Engine",
        r#"
class LevelInfo extends Actor native;
var float TimeSeconds;
var float TimeDilation;
var bool bStartup;
var bool bBegunPlay;
var Actor Game;
"#,
    )
    .unwrap();

    vm.compile_and_register_uc(
        "TestGame",
        r#"
class Minion extends Actor;
var int PingCount;
function int DoubleVal(int X) {
    return X * 3;
}
"#,
    )
    .unwrap();

    vm.compile_and_register_uc(
        "TestGame",
        r#"
class Director extends Actor;
var int Stage;
var int TimerHits;
var int DelegateOut;
var int FoundMinions;
var Minion SpawnedRef;

delegate int OnTransform(int V) {
    return V + 1;
}

function PostBeginPlay() {
    local Minion M1, M2, IterM;
    M1 = Minion(Spawn(class'Minion', self, 'SquadA', vect(10, 20, 30)));
    M2 = Minion(Spawn(class'Minion', self, 'SquadA', vect(40, 50, 60)));
    SpawnedRef = M2;

    OnTransform = M1.DoubleVal;
    DelegateOut = OnTransform(7);

    foreach AllActors(class'Minion', IterM, 'SquadA') {
        IterM.PingCount += 1;
        FoundMinions++;
    }

    M2.Destroy();
    SetTimer(0.10, true);
}

function Timer() {
    TimerHits++;
    if (TimerHits >= 2) {
        SetTimer(0.0, false);
    }
}

auto state Booting {
Begin:
    Stage = 1;
    Sleep(0.20);
    Stage = 2;
    goto('PhaseTwo');
PhaseTwo:
    Stage = 3;
    GotoState('Active');
}

state Active {
Begin:
    Stage = 4;
    stop;
}
"#,
    )
    .unwrap();

    vm.post_initialize(&mut vfs).unwrap();
    vm.set_object_property(vm.level_info, "bBegunPlay", UValue::Bool(true));

    let dir_id = vm
        .spawn_actor(
            &mut vfs,
            "Director",
            ObjectId::NONE,
            None,
            (0.0, 0.0, 0.0),
            (0, 0, 0),
        )
        .unwrap();
    vm.step_state_thread(&mut vfs, dir_id).unwrap();

    // Apos `PostBeginPlay` + inicio de `Booting`, deve ter executado `Stage = 1` e pausado em `Sleep(0.20)`!
    assert_eq!(
        vm.get_object_property(dir_id, "DelegateOut"),
        Some(UValue::Int(21))
    );
    assert_eq!(
        vm.get_object_property(dir_id, "FoundMinions"),
        Some(UValue::Int(2))
    );
    assert_eq!(
        vm.get_object_property(dir_id, "Stage"),
        Some(UValue::Int(1))
    );

    // Tick 0.12s: dispara 1o Timer, `Sleep(0.20)` ainda pendente (faltam 0.08s)
    vm.tick(&mut vfs, 0.12).unwrap();
    assert_eq!(
        vm.get_object_property(dir_id, "TimerHits"),
        Some(UValue::Int(1))
    );
    assert_eq!(
        vm.get_object_property(dir_id, "Stage"),
        Some(UValue::Int(1))
    );

    // Tick 0.12s: conclui `Sleep`, salta `goto('PhaseTwo')`, entra em `Active` (`Stage = 4`) e 2o Timer!
    vm.tick(&mut vfs, 0.12).unwrap();
    vm.tick(&mut vfs, 0.02).unwrap();
    assert_eq!(
        vm.get_object_property(dir_id, "TimerHits"),
        Some(UValue::Int(2))
    );
    assert_eq!(
        vm.get_object_property(dir_id, "Stage"),
        Some(UValue::Int(4))
    );
    assert!(vm.is_in_state(dir_id, "Active"));

    // Coleta de lixo limpa referencia para `M2` destruido (`SpawnedRef` -> `None`)
    vm.collect_garbage();
    assert_eq!(
        vm.get_object_property(dir_id, "SpawnedRef"),
        Some(UValue::Object(ObjectId::NONE))
    );
    assert!(vm.script_errors.is_empty());
}

#[test]
fn usir_json_loader_compiles_and_runs_from_vfs() {
    let mut vfs = Vfs::new();
    let usir = r#"{
  "schema": "postal2-usir-v1",
  "package": "MiniPkg",
  "classes": [
    {
      "name": "Object",
      "source": "class Object native;\nvar name Name;\nvar class Class;\nvar Object Outer;\n"
    },
    {
      "name": "Adder",
      "source": "class Adder extends Object;\nfunction int Sum(int A, int B) { return A + B; }\n"
    }
  ]
}"#;
    vfs.write_text(VfsLayer::SiteScripts, "scripts/MiniPkg.abc123.usir.json", usir);

    let mut vm = VirtualMachine::new();
    let loaded = vm.load_usir_from_vfs(&vfs).expect("load usir");
    assert_eq!(loaded, 2);
    vm.post_initialize(&mut vfs).unwrap();

    let adder = vm.new_object("Adder", ObjectId::NONE, None, 0).unwrap();
    let res = vm
        .call_function_with_vfs(&mut vfs, adder, "Sum", &[UValue::Int(19), UValue::Int(23)])
        .unwrap();
    assert_eq!(res, UValue::Int(42));
}

#[test]
fn full_fork_compilation_100_percent_natives_testinfo_savegame_and_headless_boot() {
    let Some(fork_dir) = find_p2script_dir() else {
        panic!(
            "Diretorio p2script nao encontrado! Defina P2SCRIPT_DIR ou clone p2unrealscript em ../p2script ou /tmp/p2script."
        );
    };

    let mut vfs = Vfs::new();
    let mut vm = VirtualMachine::new();

    // 1. Compila todos os 2.325 arquivos `.uc` dos 42 pacotes reais do fork!
    let compiled_classes = vm
        .load_uc_tree(&fork_dir, &mut vfs)
        .expect("compilacao completa dos 42 pacotes do fork Postal 2");
    assert!(
        compiled_classes >= 2300,
        "esperava >= 2300 classes compiladas do fork, obteve {compiled_classes}"
    );

    // 2. Verifica 100.0% de cobertura de funcoes/operadores/iteradores `native`!
    let cov = vm.verify_native_coverage();
    assert!(
        cov.total_declared >= 467,
        "esperava >= 467 callables native declarados, obteve {}",
        cov.total_declared
    );
    assert!(
        cov.unimplemented.is_empty(),
        "Natives sem implementacao ({}): {:?}",
        cov.unimplemented.len(),
        cov.unimplemented
    );
    assert!((cov.coverage_percent - 100.0).abs() < 1e-9);

    // 3. Monta um mapa `.unr` sintetico no VFS e executa boot headless com `Engine.GameInfo` + `Engine.TestInfo`!
    vfs.mount(
        VfsLayer::SiteAssets,
        "Maps/BootArena.unr",
        build_synthetic_map_package(),
    );

    let engine_boot = vm
        .boot_map_headless(&mut vfs, "BootArena.unr", Some("Engine.GameInfo"))
        .expect("boot headless com Engine.GameInfo");
    assert!(engine_boot.level_info.is_some());
    assert!(engine_boot.game_info.is_some());
    assert!(engine_boot.player_controller.is_some());
    assert!(
        engine_boot.script_errors.is_empty(),
        "excecoes no boot Engine.GameInfo: {:?}",
        engine_boot.script_errors
    );

    // Spawna `Engine.TestInfo` (suite de conformidade UE2) e avanca um frame para rodar todas as `assert(...)`!
    let test_info = vm
        .spawn_actor(
            &mut vfs,
            "TestInfo",
            ObjectId::NONE,
            None,
            (100.0, 200.0, 64.0),
            (0, 0, 0),
        )
        .expect("spawn Engine.TestInfo");
    assert!(test_info.is_some());
    vm.tick(&mut vfs, 0.016)
        .expect("Tick de Engine.TestInfo sem falhas de assert");
    assert!(
        vm.logs.iter().any(|l| l.contains("All tests passed")),
        "Engine.TestInfo nao registrou 'All tests passed': {:?}",
        vm.logs
    );
    assert!(
        vm.script_errors.is_empty(),
        "erros apos Engine.TestInfo: {:?}",
        vm.script_errors
    );

    // 4. Boot headless completo do single-player real do Postal 2 (`Postal2Game.P2GameInfoSingle` + `P2Player`)!
    vfs.mount(
        VfsLayer::SiteAssets,
        "Maps/Monday.fuk",
        build_synthetic_map_package(),
    );
    let p2_boot = vm
        .boot_map_headless(
            &mut vfs,
            "Monday.fuk",
            Some("Postal2Game.P2GameInfoSingle"),
        )
        .expect("boot headless com Postal2Game.P2GameInfoSingle");

    assert!(p2_boot.level_info.is_some());
    assert!(p2_boot.game_info.is_some());
    assert!(p2_boot.player_controller.is_some());
    assert!(
        vm.class_is_child_of(
            &vm.heap.get(p2_boot.game_info).unwrap().class_name,
            "P2GameInfoSingle"
        ),
        "GameInfo instanciado deveria ser P2GameInfoSingle"
    );
    assert!(
        vm.class_is_child_of(
            &vm.heap.get(p2_boot.player_controller).unwrap().class_name,
            "P2Player"
        ),
        "PlayerController instanciado deveria ser P2Player"
    );
    assert!(
        p2_boot.script_errors.is_empty(),
        "excecoes de script no boot headless de P2GameInfoSingle: {:?}",
        p2_boot.script_errors
    );

    // Roda multiplos frames de `Tick` + `PlayerTick` sem excecoes de script
    for _ in 0..5 {
        vm.tick(&mut vfs, 0.016)
            .expect("Tick headless P2GameInfoSingle");
    }
    assert!(
        vm.script_errors.is_empty(),
        "excecoes de script durante Tick de P2GameInfoSingle: {:?}",
        vm.script_errors
    );

    // 5. ConsoleCommand, INIs (`Postal2.ini` / `User.ini`), `exec` e SaveGame/LoadGame (`.usa` UPackage)
    assert_eq!(vm.console_command(&mut vfs, "ISKEYBIND 87 MoveForward"), "1");
    vm.console_command(&mut vfs, "SET Postal2Game.P2GameInfo GoreLevel 3");
    assert_eq!(
        vm.console_command(&mut vfs, "GET Postal2Game.P2GameInfo GoreLevel"),
        "3"
    );
    assert!(vfs
        .read_text("System/Postal2.ini")
        .unwrap()
        .contains("GoreLevel=3"));

    // Executa comando `exec` real no `P2Player` / `PlayerController` (`FOV 95`)
    vm.console_command(&mut vfs, "FOV 95");

    // Salva no slot 3 via `ConsoleCommand("SaveGame 3")` (como `P2GameInfoSingle.uc` faz!)
    vm.set_object_property(p2_boot.player_controller, "Health", UValue::Int(137));
    assert_eq!(vm.console_command(&mut vfs, "SaveGame 3"), "1");
    assert_eq!(vm.console_command(&mut vfs, "CHECKSAVEGAME 3"), "1");
    assert!(check_save_game(&vfs, 3));

    // Valida que `Save/Save3.usa` e um pacote binario UE2 `UPackage` autentico
    let usa_bytes = vfs
        .read("Save/Save3.usa")
        .expect("Save/Save3.usa no VFS")
        .to_vec();
    let parsed_usa = UPackage::parse(usa_bytes).expect("UPackage::parse em Save3.usa");
    assert!(parsed_usa.exports.len() >= 2);

    // Altera o estado em memoria e carrega `LoadGame 3`
    vm.set_object_property(p2_boot.player_controller, "Health", UValue::Int(12));
    assert_eq!(vm.console_command(&mut vfs, "LoadGame 3"), "1");
    assert_eq!(
        vm.get_object_property(vm.local_player_controller, "Health"),
        Some(UValue::Int(137))
    );
    assert_eq!(
        vm.get_object_property(vm.game_info, "bLoadedSavedGame"),
        Some(UValue::Bool(true))
    );
    assert!(
        vm.script_errors.is_empty(),
        "excecoes de script apos SaveGame/LoadGame: {:?}",
        vm.script_errors
    );
}
