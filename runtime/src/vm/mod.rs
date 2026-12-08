//! Phase 05 — Runtime de UnrealScript (VM) para Postal 2 WebAssembly.
//!
//! Implementa o modelo completo de objetos (`UObject`/`UClass`/`UState`/`UFunction`/`UProperty`),
//! coletor de lixo Mark-and-Sweep, compilador/loader de `.uc` e `.usir.json`, interpretador de
//! bytecode com suporte a estados/latentes/iteradores/delegates/timers, 100% dos metodos nativos
//! single-player, serializacao `.usa` (`SaveGame`/`LoadGame`) e console/INIs no VFS.

pub mod bytecode;
pub mod compiler;
pub mod console;
pub mod exec;
pub mod ini;
pub mod int_loc;
pub mod lexer;
pub mod natives;
pub mod object;
pub mod savegame;
pub mod value;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use crate::audio::{
    AudioEngine, AudioMixConfig, PlaySoundParams, SoundCategory, SoundOcclusionMode,
};
use crate::package::UPackage;
use crate::renderer::bsp::BspLevel;
use crate::vfs::{decode_text_bytes, Vfs};

use self::bytecode::BytecodeChunk;
use self::compiler::{
    apply_default_entry_raw, builtin_stub_sources, compile_uc_class, extract_usir_classes,
};
use self::console::execute_console_command;
use self::ini::IniConfigStore;
use self::int_loc::LocalizationStore;
use self::natives::{NativeCoverageReport, NativeRegistry};
use self::object::{
    object_flags, GcStats, LatentAction, ObjectHeap, PropType, StateThread, SubobjectTemplate,
    UClass, UFunction, UState, UStruct,
};
use self::savegame::{
    read_save_package, record_from_uobject, uobject_from_record, write_save_package,
    SavedWorldSnapshot,
};
use self::value::{parse_property_literal, vector_size, ObjectId, UValue};

/// Relatorio retornado apos o boot headless de um mapa.
#[derive(Debug, Clone)]
pub struct HeadlessBootReport {
    pub map_url: String,
    pub level_info: ObjectId,
    pub game_info: ObjectId,
    pub player_controller: ObjectId,
    pub pawn: ObjectId,
    pub actor_count: usize,
    pub script_errors: Vec<String>,
}

/// Evento de audio emitido pelas funcoes nativas de `Actor` (`PlaySound`, `PlayMusic`, etc.)
/// para consumo pelo `AudioEngine` / `WebAudioBackend` da Fase 07.
#[derive(Debug, Clone)]
pub enum VmAudioEvent {
    PlaySound {
        actor_id: u32,
        sound_name: String,
        slot: u8,
        volume: f32,
        no_override: bool,
        radius: f32,
        pitch: f32,
        attenuate: bool,
        positional_3d: bool,
        location: [f32; 3],
        category: SoundCategory,
    },
    PlayFlashbang {
        actor_id: u32,
        sound_name: String,
        volume: f32,
        radius: f32,
        pitch: f32,
        location: [f32; 3],
    },
    PlayMusic {
        song: String,
        fade_in_time: f32,
        attenuate: bool,
        actor_id: u32,
        location: [f32; 3],
        volume: f32,
        radius: f32,
    },
    StopMusic {
        handle: i32,
        fade_out_time: f32,
    },
    StopAllMusic {
        fade_out_time: f32,
    },
}

/// Maquina virtual UnrealScript 2.x (single-threaded conforme ADR-007, `wasm32`-ready).
pub struct VirtualMachine {
    pub classes: BTreeMap<String, UClass>,
    pub global_consts: BTreeMap<String, UValue>,
    pub enum_names: BTreeSet<String>,
    pub natives: NativeRegistry,
    pub heap: ObjectHeap,
    pub ini: IniConfigStore,
    pub loc: LocalizationStore,

    pub level_info: ObjectId,
    pub game_info: ObjectId,
    pub local_player_controller: ObjectId,
    pub local_player_viewport: ObjectId,
    pub actors: Vec<ObjectId>,

    pub current_map_url: String,
    pub pending_travel_url: Option<String>,
    pub pending_spawn_props: Vec<(String, String)>,

    pub rng_state: u64,
    pub logs: Vec<String>,
    pub warnings: Vec<String>,
    pub script_errors: Vec<String>,

    pub steam_achievements: BTreeSet<String>,
    pub steam_stats_int: BTreeMap<String, i32>,
    pub steam_stats_float: BTreeMap<String, f32>,
    pub open_file_logs: BTreeMap<ObjectId, (String, String)>,
    pub clipboard: String,
    pub screen_width: i32,
    pub screen_height: i32,
    pub is_fullscreen: bool,
    pub audio_events: Vec<VmAudioEvent>,
    pub next_music_handle: i32,
    pub audio_config_dirty: bool,
    pub(crate) call_depth: usize,
}

impl Default for VirtualMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualMachine {
    pub fn new() -> Self {
        let mut vm = Self {
            classes: BTreeMap::new(),
            global_consts: BTreeMap::new(),
            enum_names: BTreeSet::new(),
            natives: NativeRegistry::new(),
            heap: ObjectHeap::new(),
            ini: IniConfigStore::new(),
            loc: LocalizationStore::new(),
            level_info: ObjectId::NONE,
            game_info: ObjectId::NONE,
            local_player_controller: ObjectId::NONE,
            local_player_viewport: ObjectId::NONE,
            actors: Vec::new(),
            current_map_url: "Entry.fuk".to_string(),
            pending_travel_url: None,
            pending_spawn_props: Vec::new(),
            rng_state: 0x9E37_79B9_7F4A_7C15,
            logs: Vec::new(),
            warnings: Vec::new(),
            script_errors: Vec::new(),
            steam_achievements: BTreeSet::new(),
            steam_stats_int: BTreeMap::new(),
            steam_stats_float: BTreeMap::new(),
            open_file_logs: BTreeMap::new(),
            clipboard: String::new(),
            screen_width: 1280,
            screen_height: 720,
            is_fullscreen: false,
            audio_events: Vec::new(),
            next_music_handle: 1,
            audio_config_dirty: true,
            call_depth: 0,
        };
        vm.load_builtin_stubs();
        vm
    }

    /// Extrai `AudioMixConfig` a partir de `[ALAudio.ALAudioSubsystem]` em `Postal2.ini`.
    pub fn read_audio_mix_config(&self) -> AudioMixConfig {
        let mut cfg = AudioMixConfig::default();
        let sec = "ALAudio.ALAudioSubsystem";
        if let Some(v) = self.ini.get_value("Postal2", sec, "SoundVolume") {
            if let Ok(f) = v.trim().parse::<f32>() {
                cfg.sfx_volume = f.clamp(0.0, 2.0);
            }
        }
        if let Some(v) = self.ini.get_value("Postal2", sec, "VoiceVolume") {
            if let Ok(f) = v.trim().parse::<f32>() {
                cfg.voice_volume = f.clamp(0.0, 2.0);
            }
        }
        if let Some(v) = self.ini.get_value("Postal2", sec, "MusicVolume") {
            if let Ok(f) = v.trim().parse::<f32>() {
                cfg.music_volume = f.clamp(0.0, 2.0);
            }
        }
        if let Some(v) = self.ini.get_value("Postal2", sec, "Use3DSound") {
            cfg.use_3d_sound = v.trim().eq_ignore_ascii_case("true") || v.trim() == "1";
        }
        if let Some(v) = self.ini.get_value("Postal2", sec, "UseEAX") {
            cfg.use_eax_reverb = v.trim().eq_ignore_ascii_case("true") || v.trim() == "1";
        }
        if let Some(v) = self.ini.get_value("Postal2", sec, "ReverseStereo") {
            cfg.reverse_stereo = v.trim().eq_ignore_ascii_case("true") || v.trim() == "1";
        }
        cfg
    }

    /// Drena todos os eventos de audio emitidos pela VM neste passo e os encaminha ao `AudioEngine`.
    pub fn flush_audio_events_to_engine(
        &mut self,
        vfs: Option<&Vfs>,
        audio: &mut AudioEngine,
        bsp: Option<&BspLevel>,
    ) {
        if self.audio_config_dirty {
            audio.set_mix_config(self.read_audio_mix_config());
            self.audio_config_dirty = false;
        }
        let events = std::mem::take(&mut self.audio_events);
        for ev in events {
            match ev {
                VmAudioEvent::PlaySound {
                    actor_id,
                    sound_name,
                    slot,
                    volume,
                    no_override,
                    radius,
                    pitch,
                    attenuate,
                    positional_3d,
                    location,
                    category,
                } => {
                    let _ = audio.play_sound(
                        vfs,
                        bsp,
                        PlaySoundParams {
                            sound_name,
                            owner_actor_id: actor_id,
                            slot,
                            category,
                            volume,
                            pitch,
                            radius,
                            attenuate: attenuate && positional_3d,
                            no_override,
                            looping: false,
                            position: location,
                            occlusion: if positional_3d {
                                SoundOcclusionMode::Bsp
                            } else {
                                SoundOcclusionMode::None
                            },
                        },
                    );
                }
                VmAudioEvent::PlayFlashbang {
                    actor_id: _,
                    sound_name,
                    volume: _,
                    radius: _,
                    pitch: _,
                    location: _,
                } => {
                    let _ = audio.play_flashbang(vfs, &sound_name, 2.5);
                }
                VmAudioEvent::PlayMusic {
                    song,
                    fade_in_time,
                    attenuate,
                    actor_id: _,
                    location,
                    volume,
                    radius,
                } => {
                    let spatial = attenuate.then_some((location, radius));
                    let _ = audio.play_music(vfs, &song, fade_in_time, volume, spatial);
                }
                VmAudioEvent::StopMusic {
                    handle,
                    fade_out_time,
                } => {
                    audio.stop_music(handle, fade_out_time);
                }
                VmAudioEvent::StopAllMusic { fade_out_time } => {
                    audio.stop_all_music(fade_out_time);
                }
            }
        }
    }

    pub fn next_random_u32(&mut self) -> u32 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D)) >> 32) as u32
    }

    pub fn load_builtin_stubs(&mut self) {
        for (pkg, src) in builtin_stub_sources() {
            if let Ok(cls) = compile_uc_class(pkg, src) {
                self.register_class(cls);
            }
        }
    }

    pub fn register_class(&mut self, cls: UClass) {
        for (ck, cv) in &cls.consts {
            self.global_consts.insert(ck.clone(), cv.clone());
        }
        for ek in cls.enums.keys() {
            self.enum_names.insert(ek.clone());
        }
        self.classes.insert(cls.name.to_ascii_lowercase(), cls);
    }

    pub fn compile_and_register_uc(&mut self, package: &str, source: &str) -> Result<String, String> {
        let cls = compile_uc_class(package, source)?;
        let name = cls.name.clone();
        self.register_class(cls);
        Ok(name)
    }

    /// Carrega recursivamente todos os pacotes `<Package>/Classes/*.uc` e `*/System/*.int` de uma arvore no disco.
    pub fn load_uc_tree(&mut self, root_dir: &Path, vfs: &mut Vfs) -> Result<usize, String> {
        let mut uc_files = Vec::new();
        let mut int_files = Vec::new();
        collect_script_files(root_dir, &mut uc_files, &mut int_files)?;
        uc_files.sort();
        int_files.sort();

        for int_path in int_files {
            if let Ok(bytes) = std::fs::read(&int_path) {
                let text = decode_text_bytes(&bytes);
                if let Some(fname) = int_path.file_name().and_then(|s| s.to_str()) {
                    vfs.write_text(crate::vfs::VfsLayer::SiteAssets, &format!("System/{fname}"), &text);
                }
            }
        }

        let mut count = 0usize;
        let mut errors = Vec::new();
        for uc_path in uc_files {
            let pkg_name = infer_package_from_path(root_dir, &uc_path);
            let bytes = std::fs::read(&uc_path)
                .map_err(|e| format!("falha ao ler {}: {e}", uc_path.display()))?;
            let text = decode_text_bytes(&bytes);
            match compile_uc_class(&pkg_name, &text) {
                Ok(cls) => {
                    self.register_class(cls);
                    count += 1;
                }
                Err(e) => errors.push(format!("{}: {e}", uc_path.display())),
            }
        }
        if !errors.is_empty() {
            return Err(format!(
                "{} falhas de compilacao:\n{}",
                errors.len(),
                errors.join("\n")
            ));
        }
        Ok(count)
    }

    /// Carrega todos os pacotes `.usir.json` montados no VFS (`scripts/*.usir.json`).
    pub fn load_usir_from_vfs(&mut self, vfs: &Vfs) -> Result<usize, String> {
        let mut count = 0usize;
        for path in vfs.list("scripts/") {
            if !path.ends_with(".usir.json") {
                continue;
            }
            let Some(json_text) = vfs.read_text(&path) else {
                continue;
            };
            let (pkg, classes) = extract_usir_classes(&json_text)?;
            for (_, src) in classes {
                if !src.trim().is_empty() {
                    let cls = compile_uc_class(&pkg, &src)?;
                    self.register_class(cls);
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    /// Resolve heranca de `defaultproperties`, structs, localizacao `.int` e INIs (`Postal2.ini`, `User.ini`).
    pub fn link_classes(&mut self, vfs: &mut Vfs) {
        self.ini.bootstrap_vfs(vfs);
        self.loc.load_from_vfs(vfs);

        // Atualiza `global_consts` e `enum_names`
        for cls in self.classes.values() {
            for (ck, cv) in &cls.consts {
                self.global_consts.insert(ck.clone(), cv.clone());
            }
            for ek in cls.enums.keys() {
                self.enum_names.insert(ek.clone());
            }
        }

        let order = self.topological_class_order();
        for cls_key in order {
            let Some(cls_snapshot) = self.classes.get(&cls_key).cloned() else {
                continue;
            };
            let mut merged_props = if let Some(parent_raw) = &cls_snapshot.parent {
                let pshort = parent_raw
                    .rsplit('.')
                    .next()
                    .unwrap_or(parent_raw)
                    .to_ascii_lowercase();
                self.classes
                    .get(&pshort)
                    .map(|p| p.default_properties.clone())
                    .unwrap_or_default()
            } else {
                BTreeMap::new()
            };

            let mut merged_consts = self.global_consts.clone();
            for (k, v) in &cls_snapshot.consts {
                merged_consts.insert(k.clone(), v.clone());
            }
            let mut merged_subobjects: BTreeMap<String, SubobjectTemplate> = BTreeMap::new();
            for (k, v) in &cls_snapshot.subobjects {
                merged_subobjects.insert(k.clone(), v.clone());
            }

            // Garante valor default tipado para cada propriedade declarada na classe
            for prop in &cls_snapshot.properties {
                let pkey = prop.name.to_ascii_lowercase();
                let def_val = self.default_value_with_structs(&cls_snapshot.name, &prop.prop_type);
                merged_props.entry(pkey).or_insert(def_val);
            }

            // Aplica `defaultproperties` da propria classe sobre a base herdada
            for entry in cls_snapshot.default_entries.clone() {
                apply_default_entry_raw(
                    &mut merged_props,
                    &merged_consts,
                    &merged_subobjects,
                    entry,
                );
            }

            if let Some(cls_mut) = self.classes.get_mut(&cls_key) {
                cls_mut.default_properties = merged_props;
                self.loc.apply_to_class(cls_mut);
                self.ini.apply_to_class(cls_mut);
            }
        }
    }

    pub(crate) fn default_value_with_structs(&self, owner_class: &str, pt: &PropType) -> UValue {
        self.default_value_with_structs_depth(owner_class, pt, 0)
    }

    fn default_value_with_structs_depth(
        &self,
        owner_class: &str,
        pt: &PropType,
        depth: usize,
    ) -> UValue {
        if depth > 8 {
            return pt.default_value();
        }
        match pt {
            PropType::Struct(sname) => {
                let base = pt.default_value();
                if let UValue::Struct {
                    type_name,
                    mut fields,
                } = base
                {
                    if let Some(st) = self.find_struct(owner_class, sname) {
                        for f in &st.fields {
                            fields.insert(
                                f.name.to_ascii_lowercase(),
                                self.default_value_with_structs_depth(
                                    owner_class,
                                    &f.prop_type,
                                    depth + 1,
                                ),
                            );
                        }
                    }
                    UValue::Struct { type_name, fields }
                } else {
                    base
                }
            }
            PropType::StaticArray(inner, len) => {
                let dv = self.default_value_with_structs_depth(owner_class, inner, depth + 1);
                UValue::Array(vec![dv; (*len).min(4096)])
            }
            _ => pt.default_value(),
        }
    }

    fn topological_class_order(&self) -> Vec<String> {
        let mut visited = BTreeSet::new();
        let mut order = Vec::with_capacity(self.classes.len());

        fn visit(
            key: &str,
            classes: &BTreeMap<String, UClass>,
            visited: &mut BTreeSet<String>,
            order: &mut Vec<String>,
        ) {
            if !visited.insert(key.to_string()) {
                return;
            }
            if let Some(cls) = classes.get(key) {
                if let Some(parent) = &cls.parent {
                    let pkey = parent
                        .rsplit('.')
                        .next()
                        .unwrap_or(parent)
                        .to_ascii_lowercase();
                    if classes.contains_key(&pkey) {
                        visit(&pkey, classes, visited, order);
                    }
                }
                order.push(key.to_string());
            }
        }

        for key in self.classes.keys() {
            visit(key, &self.classes, &mut visited, &mut order);
        }
        order
    }

    pub fn verify_native_coverage(&self) -> NativeCoverageReport {
        self.natives.verify_coverage(&self.classes)
    }

    // =========================================================================
    // Consultas de hierarquia de classes, propriedades, funcoes e estados
    // =========================================================================

    pub fn class_is_child_of(&self, class_name: &str, target_base: &str) -> bool {
        let target = target_base.rsplit('.').next().unwrap_or(target_base);
        let mut cur = Some(class_name.rsplit('.').next().unwrap_or(class_name));
        let mut depth = 0usize;
        while let Some(c) = cur {
            if c.eq_ignore_ascii_case(target) {
                return true;
            }
            cur = self
                .classes
                .get(&c.to_ascii_lowercase())
                .and_then(|cls| cls.parent.as_deref())
                .map(|p| p.rsplit('.').next().unwrap_or(p));
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        false
    }

    pub fn class_uses_within(&self, class_name: &str) -> bool {
        let mut cur = Some(class_name.rsplit('.').next().unwrap_or(class_name));
        let mut depth = 0usize;
        while let Some(c) = cur {
            let Some(cls) = self.classes.get(&c.to_ascii_lowercase()) else {
                break;
            };
            if cls.within_class.is_some() {
                return true;
            }
            cur = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p));
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        false
    }

    pub fn is_known_enum(&self, name: &str) -> bool {
        let short = name.rsplit('.').next().unwrap_or(name).to_ascii_lowercase();
        self.enum_names.contains(&short)
    }

    pub fn find_enum_variant(&self, enum_name: &str, index: usize) -> Option<String> {
        let short = enum_name
            .rsplit('.')
            .next()
            .unwrap_or(enum_name)
            .to_ascii_lowercase();
        for cls in self.classes.values() {
            if let Some(en) = cls.enums.get(&short) {
                return en.variants.get(index).cloned();
            }
        }
        None
    }

    pub fn find_struct(&self, start_class: &str, struct_name: &str) -> Option<&UStruct> {
        let skey = struct_name
            .rsplit('.')
            .next()
            .unwrap_or(struct_name)
            .to_ascii_lowercase();
        let mut cur = Some(start_class.rsplit('.').next().unwrap_or(start_class));
        let mut depth = 0usize;
        while let Some(c) = cur {
            if let Some(cls) = self.classes.get(&c.to_ascii_lowercase()) {
                if let Some(st) = cls.structs.get(&skey) {
                    return Some(st);
                }
                cur = cls
                    .parent
                    .as_deref()
                    .map(|p| p.rsplit('.').next().unwrap_or(p));
            } else {
                break;
            }
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        for cls in self.classes.values() {
            if let Some(st) = cls.structs.get(&skey) {
                return Some(st);
            }
        }
        None
    }

    pub fn lookup_const(&self, start_class: &str, const_key_lower: &str) -> Option<UValue> {
        let mut cur = Some(start_class.rsplit('.').next().unwrap_or(start_class));
        let mut depth = 0usize;
        while let Some(c) = cur {
            if let Some(cls) = self.classes.get(&c.to_ascii_lowercase()) {
                if let Some(v) = cls.consts.get(const_key_lower) {
                    return Some(v.clone());
                }
                cur = cls
                    .parent
                    .as_deref()
                    .map(|p| p.rsplit('.').next().unwrap_or(p));
            } else {
                break;
            }
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        self.global_consts.get(const_key_lower).cloned()
    }

    pub fn find_property_type(&self, start_class: &str, prop_name: &str) -> Option<PropType> {
        let pkey = prop_name.to_ascii_lowercase();
        let mut cur = Some(start_class.rsplit('.').next().unwrap_or(start_class));
        let mut depth = 0usize;
        while let Some(c) = cur {
            let cls = self.classes.get(&c.to_ascii_lowercase())?;
            if let Some(&idx) = cls.prop_index.get(&pkey) {
                return Some(cls.properties[idx].prop_type.clone());
            }
            cur = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p));
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    pub fn object_declares_property(&self, id: ObjectId, prop_name: &str) -> bool {
        let Some(cls_name) = self.heap.get(id).map(|o| o.class_name.as_str()) else {
            return false;
        };
        if matches!(
            prop_name.to_ascii_lowercase().as_str(),
            "name" | "class" | "outer" | "objectflags"
        ) {
            return true;
        }
        self.find_property_type(cls_name, prop_name).is_some()
    }

    pub fn guess_property_default(&self, prop_name: &str) -> Option<UValue> {
        let pkey = prop_name.to_ascii_lowercase();
        for cls in self.classes.values() {
            if let Some(&idx) = cls.prop_index.get(&pkey) {
                return Some(cls.properties[idx].prop_type.default_value());
            }
        }
        None
    }

    pub fn guess_function_return_default(&self, fn_name: &str) -> Option<UValue> {
        let fkey = fn_name.to_ascii_lowercase();
        for cls in self.classes.values() {
            if let Some(func) = cls.functions.get(&fkey) {
                return func.return_type.as_ref().map(PropType::default_value);
            }
        }
        None
    }

    pub fn get_class_default(&self, class_name: &str, prop_name: &str) -> Option<UValue> {
        let short = class_name
            .rsplit('.')
            .next()
            .unwrap_or(class_name)
            .to_ascii_lowercase();
        let pkey = prop_name.to_ascii_lowercase();
        let mut cur = Some(short);
        let mut depth = 0usize;
        while let Some(ck) = cur {
            let cls = self.classes.get(&ck)?;
            if let Some(v) = cls.default_properties.get(&pkey) {
                return Some(v.clone());
            }
            cur = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p).to_ascii_lowercase());
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    pub fn set_class_default_only(&mut self, class_name: &str, prop_name: &str, val: UValue) {
        let short = class_name
            .rsplit('.')
            .next()
            .unwrap_or(class_name)
            .to_ascii_lowercase();
        if let Some(cls) = self.classes.get_mut(&short) {
            cls.default_properties
                .insert(prop_name.to_ascii_lowercase(), val);
        }
    }

    pub fn set_class_default_and_live(&mut self, class_name: &str, prop_name: &str, val: UValue) {
        self.set_class_default_only(class_name, prop_name, val.clone());
        let matching_ids: Vec<ObjectId> = self
            .heap
            .iter()
            .filter(|(_, o)| self.class_is_child_of(&o.class_name, class_name))
            .map(|(&id, _)| id)
            .collect();
        for id in matching_ids {
            self.set_object_property(id, prop_name, val.clone());
        }
    }

    pub fn get_object_property(&self, id: ObjectId, prop_name: &str) -> Option<UValue> {
        let obj = self.heap.get(id)?;
        if let Some(v) = obj.get_prop(prop_name) {
            return Some(v.clone());
        }
        if self.object_declares_property(id, prop_name) {
            return self
                .get_class_default(&obj.class_name, prop_name)
                .or_else(|| self.find_property_type(&obj.class_name, prop_name).map(|t| t.default_value()));
        }
        None
    }

    pub fn set_object_property(&mut self, id: ObjectId, prop_name: &str, val: UValue) {
        if let Some(obj) = self.heap.get_mut(id) {
            obj.set_prop(prop_name, val);
        }
    }

    pub fn find_class_function_from(&self, start_class: &str, fn_name: &str) -> Option<Rc<UFunction>> {
        let fkey = fn_name.to_ascii_lowercase();
        let mut cur = Some(start_class.rsplit('.').next().unwrap_or(start_class));
        let mut depth = 0usize;
        while let Some(c) = cur {
            let cls = self.classes.get(&c.to_ascii_lowercase())?;
            if let Some(func) = cls.functions.get(&fkey) {
                return Some(Rc::clone(func));
            }
            cur = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p));
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    pub fn find_state_in_hierarchy(&self, start_class: &str, state_name: &str) -> Option<(String, UState)> {
        let skey = state_name.to_ascii_lowercase();
        let mut cur = Some(start_class.rsplit('.').next().unwrap_or(start_class));
        let mut depth = 0usize;
        while let Some(c) = cur {
            let cls = self.classes.get(&c.to_ascii_lowercase())?;
            if let Some(st) = cls.states.get(&skey) {
                return Some((cls.name.clone(), st.clone()));
            }
            cur = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p));
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    pub fn find_auto_state_name(&self, start_class: &str) -> Option<String> {
        let mut cur = Some(start_class.rsplit('.').next().unwrap_or(start_class));
        let mut depth = 0usize;
        while let Some(c) = cur {
            let cls = self.classes.get(&c.to_ascii_lowercase())?;
            for st in cls.states.values() {
                if st.is_auto {
                    return Some(st.name.clone());
                }
            }
            cur = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p));
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    /// Resolve uma funcao virtual respeitando `Disable(...)`, `ignores` do estado ativo, overrides de `state` e heranca de `class`.
    pub fn resolve_virtual_function(&self, id: ObjectId, fn_name: &str) -> Option<Rc<UFunction>> {
        let obj = self.heap.get(id)?;
        let fkey = fn_name.to_ascii_lowercase();
        if obj.disabled_probes.contains(&fkey) {
            return None;
        }
        if let Some(active_st) = &obj.active_state {
            if self.state_ignores(&obj.class_name, active_st, &fkey) {
                return None;
            }
            if let Some(st_fn) = self.find_state_function(&obj.class_name, active_st, &fkey) {
                return Some(st_fn);
            }
        }
        self.find_class_function_from(&obj.class_name, fn_name)
    }

    fn state_ignores(&self, start_class: &str, state_name: &str, fkey: &str) -> bool {
        let mut cur_state = Some(state_name.to_string());
        let mut guard = 0usize;
        while let Some(sn) = cur_state {
            let Some((_, st)) = self.find_state_in_hierarchy(start_class, &sn) else {
                break;
            };
            if st.ignores.contains(fkey) {
                return true;
            }
            cur_state = st.parent_state.clone();
            guard += 1;
            if guard > 32 {
                break;
            }
        }
        false
    }

    fn find_state_function(
        &self,
        start_class: &str,
        state_name: &str,
        fkey: &str,
    ) -> Option<Rc<UFunction>> {
        let mut cur_cls = Some(start_class.rsplit('.').next().unwrap_or(start_class).to_string());
        let mut depth = 0usize;
        while let Some(cname) = cur_cls {
            let cls = self.classes.get(&cname.to_ascii_lowercase())?;
            let mut st_cursor = Some(state_name.to_ascii_lowercase());
            let mut sdepth = 0usize;
            while let Some(sk) = st_cursor {
                if let Some(st) = cls.states.get(&sk) {
                    if let Some(f) = st.functions.get(fkey) {
                        return Some(Rc::clone(f));
                    }
                    st_cursor = st.parent_state.as_ref().map(|p| p.to_ascii_lowercase());
                } else {
                    break;
                }
                sdepth += 1;
                if sdepth > 32 {
                    break;
                }
            }
            cur_cls = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p).to_string());
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    pub(crate) fn resolve_super_function(
        &self,
        caller_class: &str,
        caller_state: Option<&str>,
        explicit_super: Option<&str>,
        fn_name: &str,
    ) -> Option<Rc<UFunction>> {
        let fkey = fn_name.to_ascii_lowercase();
        let caller_short = caller_class.rsplit('.').next().unwrap_or(caller_class);

        if let Some(sc_raw) = explicit_super {
            let sc_short = sc_raw.rsplit('.').next().unwrap_or(sc_raw);
            if let Some(cst) = caller_state {
                if !sc_short.eq_ignore_ascii_case(caller_short) {
                    if let Some(f) = self.find_state_function(sc_short, cst, &fkey) {
                        return Some(f);
                    }
                }
                return self.find_class_function_from(sc_short, fn_name);
            }
            if sc_short.eq_ignore_ascii_case(caller_short) {
                let parent_cls = self
                    .classes
                    .get(&caller_short.to_ascii_lowercase())
                    .and_then(|c| c.parent.as_deref())
                    .map(|p| p.rsplit('.').next().unwrap_or(p))?;
                return self.find_class_function_from(parent_cls, fn_name);
            }
            return self.find_class_function_from(sc_short, fn_name);
        }

        if let Some(cst) = caller_state {
            if let Some(st) = self
                .classes
                .get(&caller_short.to_ascii_lowercase())
                .and_then(|c| c.states.get(&cst.to_ascii_lowercase()))
            {
                if let Some(parent_st) = &st.parent_state {
                    if !parent_st.eq_ignore_ascii_case(cst) {
                        if let Some(f) = self.find_state_function(caller_short, parent_st, &fkey) {
                            return Some(f);
                        }
                    }
                }
            }
            if let Some(parent_cls) = self
                .classes
                .get(&caller_short.to_ascii_lowercase())
                .and_then(|c| c.parent.as_deref())
                .map(|p| p.rsplit('.').next().unwrap_or(p))
            {
                if let Some(f) = self.find_state_function(parent_cls, cst, &fkey) {
                    return Some(f);
                }
            }
            return self.find_class_function_from(caller_short, fn_name);
        }

        let parent_cls = self
            .classes
            .get(&caller_short.to_ascii_lowercase())
            .and_then(|c| c.parent.as_deref())
            .map(|p| p.rsplit('.').next().unwrap_or(p))?;
        self.find_class_function_from(parent_cls, fn_name)
    }

    pub(crate) fn find_state_label_in_hierarchy(
        &self,
        id: ObjectId,
        label_lower: &str,
    ) -> Option<(Rc<BytecodeChunk>, usize)> {
        let obj = self.heap.get(id)?;
        let active_st = obj.active_state.as_deref()?;
        let mut cur_cls = Some(obj.class_name.clone());
        let mut depth = 0usize;
        while let Some(cname) = cur_cls {
            let cls = self.classes.get(&cname.to_ascii_lowercase())?;
            let mut st_name = Some(active_st.to_ascii_lowercase());
            let mut sdepth = 0usize;
            while let Some(sk) = st_name {
                if let Some(st) = cls.states.get(&sk) {
                    if let Some(&pc) = st.code.labels.get(label_lower) {
                        return Some((Rc::clone(&st.code), pc));
                    }
                    st_name = st.parent_state.as_ref().map(|s| s.to_ascii_lowercase());
                } else {
                    break;
                }
                sdepth += 1;
                if sdepth > 32 {
                    break;
                }
            }
            cur_cls = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p).to_string());
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    pub fn has_callable_or_delegate(&self, self_id: ObjectId, owner_cls: &str, name: &str) -> bool {
        if self_id.is_some() {
            if self.resolve_virtual_function(self_id, name).is_some() {
                return true;
            }
            if matches!(
                self.get_object_property(self_id, name),
                Some(UValue::Delegate { .. })
            ) {
                return true;
            }
            if let Some(outer) = self.heap.get(self_id).map(|o| o.outer).filter(|id| id.is_some()) {
                if self.class_uses_within(owner_cls)
                    && self.resolve_virtual_function(outer, name).is_some()
                {
                    return true;
                }
            }
        }
        self.find_class_function_from(owner_cls, name).is_some()
    }

    pub fn find_exec_method(&self, id: ObjectId, fn_name: &str) -> Option<Rc<UFunction>> {
        let func = self.resolve_virtual_function(id, fn_name)?;
        if func.is_exec {
            Some(func)
        } else {
            None
        }
    }

    // =========================================================================
    // Transicao de estado (`GotoState` / `IsInState`)
    // =========================================================================

    pub fn is_in_state(&self, id: ObjectId, wanted: &str) -> bool {
        let Some(obj) = self.heap.get(id) else {
            return false;
        };
        let Some(active) = &obj.active_state else {
            return wanted.is_empty() || wanted.eq_ignore_ascii_case("none");
        };
        let mut cur = Some(active.clone());
        let mut guard = 0usize;
        while let Some(st_name) = cur {
            if st_name.eq_ignore_ascii_case(wanted) {
                return true;
            }
            cur = self
                .find_state_in_hierarchy(&obj.class_name, &st_name)
                .and_then(|(_, st)| st.parent_state);
            guard += 1;
            if guard > 32 {
                break;
            }
        }
        false
    }

    pub fn goto_state(
        &mut self,
        vfs: &mut Vfs,
        id: ObjectId,
        requested_state: &str,
        label: &str,
    ) -> Result<(), String> {
        let Some(cls_name) = self.heap.get(id).map(|o| o.class_name.clone()) else {
            return Ok(());
        };

        let resolved_target = if requested_state.eq_ignore_ascii_case("auto") {
            self.find_auto_state_name(&cls_name)
        } else if requested_state.is_empty() || requested_state.eq_ignore_ascii_case("none") {
            None
        } else if let Some((_, st)) = self.find_state_in_hierarchy(&cls_name, requested_state) {
            Some(st.name)
        } else {
            // Estado nao existe na hierarquia -> mantem sem estado
            None
        };

        let prev_state = self.heap.get(id).and_then(|o| o.active_state.clone());
        let state_changed = match (&prev_state, &resolved_target) {
            (Some(a), Some(b)) => !a.eq_ignore_ascii_case(b),
            (None, None) => false,
            _ => true,
        };

        if state_changed && prev_state.is_some() {
            let _ = self.invoke_optional_event(vfs, id, "EndState", &[]);
        }

        if let Some(obj) = self.heap.get_mut(id) {
            obj.active_state = resolved_target.clone();
            obj.state_thread = None;
        }

        if let Some(target_st_name) = resolved_target {
            if state_changed {
                let _ = self.invoke_optional_event(vfs, id, "BeginState", &[]);
            }
            let still_in_target = self
                .heap
                .get(id)
                .and_then(|o| o.active_state.as_deref())
                .is_some_and(|cur| cur.eq_ignore_ascii_case(&target_st_name));
            if still_in_target {
                let target_lbl = if label.is_empty() || label.eq_ignore_ascii_case("none") {
                    "begin".to_string()
                } else {
                    label.to_ascii_lowercase()
                };
                if let Some((code, start_pc)) = self.find_state_label_in_hierarchy(id, &target_lbl)
                {
                    if let Some(obj) = self.heap.get_mut(id) {
                        obj.state_thread = Some(StateThread {
                            state_name: target_st_name,
                            code,
                            pc: start_pc,
                            latent: None,
                            stopped: false,
                        });
                    }
                }
            }
        }
        Ok(())
    }

    // =========================================================================
    // Alocacao de `UObject`, `Spawn`, `Destroy`, Config e DynamicLoadObject
    // =========================================================================

    pub fn new_object(
        &mut self,
        class_name: &str,
        outer: ObjectId,
        explicit_name: Option<&str>,
        flags: u32,
    ) -> Result<ObjectId, String> {
        let short = class_name.rsplit('.').next().unwrap_or(class_name);
        let Some((real_cls, pkg, mut props)) = self
            .classes
            .get(&short.to_ascii_lowercase())
            .map(|c| (c.name.clone(), c.package.clone(), c.default_properties.clone()))
        else {
            return Err(format!("UClass '{class_name}' nao registrada"));
        };

        if self.level_info.is_some() && self.class_is_child_of(&real_cls, "Actor") {
            props.insert("level".to_string(), UValue::Object(self.level_info));
            props.insert("xlevel".to_string(), UValue::Object(self.level_info));
        }

        let id = self
            .heap
            .alloc(&real_cls, &pkg, explicit_name, outer, flags, props);

        // Objetos nao-Actor ja entram no seu `auto state` imediatamente
        if !self.class_is_child_of(&real_cls, "Actor") {
            if let Some(auto_st) = self.find_auto_state_name(&real_cls) {
                if let Some(obj) = self.heap.get_mut(id) {
                    obj.active_state = Some(auto_st);
                }
            }
        }
        Ok(id)
    }

    pub fn spawn_actor(
        &mut self,
        vfs: &mut Vfs,
        class_name: &str,
        owner: ObjectId,
        tag: Option<&str>,
        location: (f32, f32, f32),
        rotation: (i32, i32, i32),
    ) -> Result<ObjectId, String> {
        let short = class_name.rsplit('.').next().unwrap_or(class_name);
        if !self.classes.contains_key(&short.to_ascii_lowercase()) {
            self.pending_spawn_props.clear();
            return Ok(ObjectId::NONE);
        }

        let id = self.new_object(short, self.level_info, None, 0)?;
        self.set_object_property(
            id,
            "Location",
            UValue::Vector(location.0, location.1, location.2),
        );
        self.set_object_property(
            id,
            "Rotation",
            UValue::Rotator(rotation.0, rotation.1, rotation.2),
        );
        self.set_object_property(id, "Level", UValue::Object(self.level_info));
        self.set_object_property(id, "XLevel", UValue::Object(self.level_info));
        self.set_object_property(id, "Role", UValue::Byte(4)); // ROLE_Authority

        if let Some(t) = tag.filter(|s| !s.is_empty()) {
            self.set_object_property(id, "Tag", UValue::Name(t.to_string()));
        } else if let Some(cls_n) = self.heap.get(id).map(|o| o.class_name.clone()) {
            let cur_tag = self
                .get_object_property(id, "Tag").as_ref()
                .map(UValue::as_name)
                .unwrap_or_default();
            if cur_tag.is_empty() {
                self.set_object_property(id, "Tag", UValue::Name(cls_n));
            }
        }

        // Aplica propriedades enfileiradas por `AddSpawnProperty`
        let queued = std::mem::take(&mut self.pending_spawn_props);
        for (pk, pv) in queued {
            self.set_object_property(id, &pk, parse_property_literal(&pv));
        }

        self.actors.push(id);

        if owner.is_some() {
            self.set_object_property(id, "Owner", UValue::Object(owner));
            let _ = self.invoke_optional_event(vfs, owner, "GainedChild", &[UValue::Object(id)]);
        }

        let _ = self.invoke_optional_event(vfs, id, "Spawned", &[]);

        // Se o nivel ja iniciou (`bBegunPlay` ou fora do batch inicial), roda o ciclo completo de Actor!
        let begun = self
            .get_object_property(self.level_info, "bBegunPlay").as_ref()
            .is_some_and(UValue::as_bool);
        if begun {
            self.run_actor_begin_play_sequence(vfs, id)?;
        }

        Ok(id)
    }

    pub fn run_actor_begin_play_sequence(
        &mut self,
        vfs: &mut Vfs,
        actor_id: ObjectId,
    ) -> Result<(), String> {
        if self.is_actor_deleted(actor_id) {
            return Ok(());
        }
        self.invoke_optional_event(vfs, actor_id, "PreBeginPlay", &[])?;
        if self.is_actor_deleted(actor_id) {
            return Ok(());
        }
        self.invoke_optional_event(vfs, actor_id, "BeginPlay", &[])?;
        if self.is_actor_deleted(actor_id) {
            return Ok(());
        }
        self.invoke_optional_event(vfs, actor_id, "PostBeginPlay", &[])?;
        if self.is_actor_deleted(actor_id) {
            return Ok(());
        }
        if self
            .resolve_virtual_function(actor_id, "SetInitialState")
            .is_some()
        {
            self.invoke_optional_event(vfs, actor_id, "SetInitialState", &[])?;
        } else {
            self.set_object_property(actor_id, "bScriptInitialized", UValue::Bool(true));
            let init_st = self
                .get_object_property(actor_id, "InitialState").as_ref()
                .map(UValue::as_name)
                .unwrap_or_default();
            if !init_st.is_empty() {
                self.goto_state(vfs, actor_id, &init_st, "")?;
            } else {
                self.goto_state(vfs, actor_id, "Auto", "")?;
            }
        }
        if self.is_actor_deleted(actor_id) {
            return Ok(());
        }
        self.invoke_optional_event(vfs, actor_id, "PostNetBeginPlay", &[])?;
        Ok(())
    }

    pub fn is_actor_deleted(&self, id: ObjectId) -> bool {
        let Some(obj) = self.heap.get(id) else {
            return true;
        };
        obj.pending_kill
            || obj
                .get_prop("bDeleteMe")
                .is_some_and(UValue::as_bool)
    }

    pub fn destroy_actor(&mut self, vfs: &mut Vfs, id: ObjectId) -> Result<bool, String> {
        if id.is_none() || id == self.level_info {
            return Ok(false);
        }
        if let Some(obj) = self.heap.get(id) {
            if obj.pending_kill
                || obj.get_prop("bStatic").is_some_and(UValue::as_bool)
                || obj.get_prop("bNoDelete").is_some_and(UValue::as_bool)
            {
                return Ok(false);
            }
        } else {
            return Ok(false);
        }

        let _ = self.invoke_optional_event(vfs, id, "Destroyed", &[]);

        let owner = self
            .get_object_property(id, "Owner").as_ref()
            .map(UValue::as_object)
            .unwrap_or(ObjectId::NONE);
        if owner.is_some() {
            let _ = self.invoke_optional_event(vfs, owner, "LostChild", &[UValue::Object(id)]);
        }

        if let Some(obj) = self.heap.get_mut(id) {
            obj.pending_kill = true;
            obj.flags |= object_flags::RF_PENDING_KILL;
            obj.set_prop("bDeleteMe", UValue::Bool(true));
            obj.state_thread = None;
        }
        self.actors.retain(|&a| a != id);
        Ok(true)
    }

    pub fn dynamic_load_object(&self, obj_name: &str, obj_class: &str) -> UValue {
        let short_cls = obj_class.rsplit('.').next().unwrap_or(obj_class);
        if short_cls.eq_ignore_ascii_case("class") || obj_class.is_empty() {
            let target_cls = obj_name.rsplit('.').next().unwrap_or(obj_name);
            if let Some(cls) = self.classes.get(&target_cls.to_ascii_lowercase()) {
                return UValue::Class(cls.name.clone());
            }
        }
        let found = self.find_object(obj_name, obj_class);
        if !matches!(found, UValue::None | UValue::Object(ObjectId(0))) {
            return found;
        }
        if !obj_name.is_empty() && !short_cls.eq_ignore_ascii_case("class") {
            return UValue::AssetRef {
                class_name: if short_cls.is_empty() {
                    "Object".to_string()
                } else {
                    short_cls.to_string()
                },
                path: obj_name.to_string(),
            };
        }
        UValue::None
    }

    pub fn find_object(&self, obj_name: &str, obj_class: &str) -> UValue {
        let short_cls = obj_class.rsplit('.').next().unwrap_or(obj_class);
        let short_name = obj_name.rsplit('.').next().unwrap_or(obj_name);
        if short_cls.eq_ignore_ascii_case("class") {
            if let Some(cls) = self.classes.get(&short_name.to_ascii_lowercase()) {
                return UValue::Class(cls.name.clone());
            }
        }
        for (&id, obj) in self.heap.iter() {
            if !obj.pending_kill
                && obj.name.eq_ignore_ascii_case(short_name)
                && (short_cls.is_empty() || self.class_is_child_of(&obj.class_name, short_cls))
            {
                return UValue::Object(id);
            }
        }
        UValue::Object(ObjectId::NONE)
    }

    pub fn save_object_config(&mut self, vfs: &mut Vfs, id: ObjectId) {
        let Some((cls_name, values)) = self
            .heap
            .get(id)
            .map(|o| (o.class_name.clone(), o.properties.clone()))
        else {
            return;
        };
        let props = self.collect_config_props(&cls_name);
        if let Some(cls) = self.classes.get(&cls_name.to_ascii_lowercase()).cloned() {
            self.ini.save_class_props(vfs, &cls, &props, &values);
        }
    }

    pub fn save_static_class_config(&mut self, vfs: &mut Vfs, class_name: &str) {
        let short = class_name.rsplit('.').next().unwrap_or(class_name);
        let props = self.collect_config_props(short);
        if let Some(cls) = self.classes.get(&short.to_ascii_lowercase()).cloned() {
            self.ini
                .save_class_props(vfs, &cls, &props, &cls.default_properties);
        }
    }

    pub fn reset_class_config(&mut self, vfs: &mut Vfs, class_name: &str) {
        self.ini.reload_stem(vfs, "Default");
        let short = class_name.rsplit('.').next().unwrap_or(class_name);
        if let Some(cls) = self.classes.get_mut(&short.to_ascii_lowercase()) {
            self.ini.apply_to_class(cls);
        }
    }

    fn collect_config_props(&self, class_name: &str) -> Vec<(String, PropType, bool)> {
        let mut out = Vec::new();
        let mut cur = Some(class_name.rsplit('.').next().unwrap_or(class_name));
        let mut depth = 0usize;
        while let Some(c) = cur {
            let Some(cls) = self.classes.get(&c.to_ascii_lowercase()) else {
                break;
            };
            for p in &cls.properties {
                out.push((
                    p.name.clone(),
                    p.prop_type.clone(),
                    p.flags.is_config || p.flags.is_globalconfig,
                ));
            }
            cur = cls
                .parent
                .as_deref()
                .map(|p| p.rsplit('.').next().unwrap_or(p));
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        out
    }

    pub fn rebuild_navigation_list(&mut self) {
        if self.level_info.is_none() {
            return;
        }
        let nav_ids: Vec<ObjectId> = self
            .actors
            .iter()
            .copied()
            .filter(|&id| {
                !self.is_actor_deleted(id)
                    && self
                        .heap
                        .get(id)
                        .is_some_and(|o| self.class_is_child_of(&o.class_name, "NavigationPoint"))
            })
            .collect();

        let mut head = ObjectId::NONE;
        for &nid in nav_ids.iter().rev() {
            self.set_object_property(nid, "nextNavigationPoint", UValue::Object(head));
            head = nid;
        }
        self.set_object_property(
            self.level_info,
            "NavigationPointList",
            UValue::Object(head),
        );
    }

    pub fn raycast_actors(
        &self,
        ignore_id: ObjectId,
        start: (f32, f32, f32),
        end: (f32, f32, f32),
    ) -> Option<(ObjectId, (f32, f32, f32), (f32, f32, f32))> {
        let seg = (end.0 - start.0, end.1 - start.1, end.2 - start.2);
        let len_sq = seg.0 * seg.0 + seg.1 * seg.1 + seg.2 * seg.2;
        if len_sq <= 1e-6 {
            return None;
        }
        let mut best: Option<(f32, ObjectId, (f32, f32, f32))> = None;
        for &aid in &self.actors {
            if aid == ignore_id || self.is_actor_deleted(aid) {
                continue;
            }
            let Some(obj) = self.heap.get(aid) else {
                continue;
            };
            if !obj.get_prop("bCollideActors").is_some_and(UValue::as_bool) {
                continue;
            }
            let loc = obj
                .get_prop("Location")
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            let rad = obj
                .get_prop("CollisionRadius")
                .map(UValue::as_float)
                .unwrap_or(32.0);
            let t = (((loc.0 - start.0) * seg.0
                + (loc.1 - start.1) * seg.1
                + (loc.2 - start.2) * seg.2)
                / len_sq)
                .clamp(0.0, 1.0);
            let proj = (start.0 + seg.0 * t, start.1 + seg.1 * t, start.2 + seg.2 * t);
            if vector_size((loc.0 - proj.0, loc.1 - proj.1, loc.2 - proj.2)) <= rad
                && best.is_none_or(|(bt, _, _)| t < bt)
            {
                best = Some((t, aid, proj));
            }
        }
        best.map(|(_, id, hit)| (id, hit, (0.0, 0.0, 1.0)))
    }

    pub fn hurt_radius(
        &mut self,
        vfs: &mut Vfs,
        instigator_actor: ObjectId,
        damage_amount: f32,
        damage_radius: f32,
        damage_type: UValue,
        momentum: f32,
        hit_loc: (f32, f32, f32),
    ) -> i32 {
        if damage_radius <= 0.0 {
            return 0;
        }
        let instigator_pawn = self
            .get_object_property(instigator_actor, "Instigator").as_ref()
            .map(UValue::as_object)
            .unwrap_or(ObjectId::NONE);
        let snapshot = self.actors.clone();
        let mut count = 0i32;

        for aid in snapshot {
            if aid == instigator_actor || self.is_actor_deleted(aid) {
                continue;
            }
            let Some((b_collide, loc)) = self.heap.get(aid).map(|o| {
                (
                    o.get_prop("bCollideActors").is_some_and(UValue::as_bool),
                    o.get_prop("Location")
                        .map(UValue::as_vector)
                        .unwrap_or((0.0, 0.0, 0.0)),
                )
            }) else {
                continue;
            };
            if !b_collide {
                continue;
            }
            let diff = (loc.0 - hit_loc.0, loc.1 - hit_loc.1, loc.2 - hit_loc.2);
            let dist = vector_size(diff);
            if dist <= damage_radius {
                let scale = (1.0 - dist / damage_radius).clamp(0.0, 1.0);
                let dir = if dist > 1e-4 {
                    (diff.0 / dist, diff.1 / dist, diff.2 / dist)
                } else {
                    (0.0, 0.0, 1.0)
                };
                let _ = self.invoke_optional_event(
                    vfs,
                    aid,
                    "TakeDamage",
                    &[
                        UValue::Int((damage_amount * scale) as i32),
                        UValue::Object(instigator_pawn),
                        UValue::Vector(loc.0, loc.1, loc.2),
                        UValue::Vector(
                            dir.0 * momentum * scale,
                            dir.1 * momentum * scale,
                            dir.2 * momentum * scale,
                        ),
                        damage_type.clone(),
                    ],
                );
                count += 1;
            }
        }
        count
    }

    // =========================================================================
    // API publica de chamadas, console, GC, PostInitialize, Boot Headless e Tick
    // =========================================================================

    pub fn call_function_with_vfs(
        &mut self,
        vfs: &mut Vfs,
        target: ObjectId,
        fn_name: &str,
        args: &[UValue],
    ) -> Result<UValue, String> {
        let Some(func) = self.resolve_virtual_function(target, fn_name) else {
            return Err(format!("funcao '{fn_name}' nao encontrada em {target:?}"));
        };
        let mut out_slots = Vec::new();
        let (ret, _) = self.invoke_ufunction(vfs, target, func, args, &mut out_slots)?;
        Ok(ret)
    }

    pub fn invoke_optional_event(
        &mut self,
        vfs: &mut Vfs,
        target: ObjectId,
        fn_name: &str,
        args: &[UValue],
    ) -> Result<Option<UValue>, String> {
        let Some(func) = self.resolve_virtual_function(target, fn_name) else {
            return Ok(None);
        };
        let mut out_slots = Vec::new();
        let (ret, _) = self.invoke_ufunction(vfs, target, func, args, &mut out_slots)?;
        Ok(Some(ret))
    }

    pub fn console_command(&mut self, vfs: &mut Vfs, command: &str) -> String {
        execute_console_command(self, vfs, self.local_player_controller, command)
    }

    pub fn collect_garbage(&mut self) -> GcStats {
        let mut roots = Vec::new();
        if self.level_info.is_some() {
            roots.push(self.level_info);
        }
        if self.game_info.is_some() {
            roots.push(self.game_info);
        }
        if self.local_player_controller.is_some() {
            roots.push(self.local_player_controller);
        }
        if self.local_player_viewport.is_some() {
            roots.push(self.local_player_viewport);
        }
        for &a in &self.actors {
            if !self.is_actor_deleted(a) {
                roots.push(a);
            }
        }
        let stats = self.heap.collect_garbage(&roots);
        self.actors.retain(|&a| self.heap.contains(a));
        stats
    }

    pub fn time_seconds(&self) -> f32 {
        self.get_object_property(self.level_info, "TimeSeconds").as_ref()
            .map(UValue::as_float)
            .unwrap_or(0.0)
    }

    /// `PostInitialize`: linka classes, carrega INIs/localizacao e instancia `LevelInfo` + `Player` viewport.
    pub fn post_initialize(&mut self, vfs: &mut Vfs) -> Result<ObjectId, String> {
        self.link_classes(vfs);
        self.heap.clear();
        self.actors.clear();
        self.script_errors.clear();

        // Aloca `LevelInfo` raiz
        let lvl_cls = if self.classes.contains_key("levelinfo") {
            "LevelInfo"
        } else {
            "Object"
        };
        let lvl = self.new_object(lvl_cls, ObjectId::NONE, Some("LevelInfo0"), object_flags::RF_ROOT_SET)?;
        self.level_info = lvl;
        self.actors.push(lvl);

        self.set_object_property(lvl, "Level", UValue::Object(lvl));
        self.set_object_property(lvl, "XLevel", UValue::Object(lvl));
        self.set_object_property(lvl, "NetMode", UValue::Byte(0)); // NM_Standalone
        self.set_object_property(lvl, "TimeDilation", UValue::Float(1.0));
        self.set_object_property(lvl, "TimeSeconds", UValue::Float(0.0));
        self.set_object_property(lvl, "bStartup", UValue::Bool(true));
        self.set_object_property(lvl, "bBegunPlay", UValue::Bool(false));
        self.set_object_property(lvl, "WorldGravityZ", UValue::Float(-950.0));
        self.set_object_property(lvl, "DefaultGravity", UValue::Float(-950.0));

        // Aloca `Player` local + `InteractionMaster` + `Console` quando disponiveis
        if self.classes.contains_key("player") {
            let vp = self.new_object("Player", ObjectId::NONE, Some("Viewport0"), object_flags::RF_ROOT_SET)?;
            self.local_player_viewport = vp;

            if self.classes.contains_key("interactionmaster") {
                let im = self.new_object("InteractionMaster", vp, Some("InteractionMaster0"), 0)?;
                self.set_object_property(im, "Client", UValue::Object(vp));
                self.set_object_property(vp, "InteractionMaster", UValue::Object(im));

                let console_cls = self
                    .ini
                    .get_value("Postal2", "Engine.Engine", "Console")
                    .map(|s| s.rsplit('.').next().unwrap_or(s).to_string())
                    .filter(|c| self.classes.contains_key(&c.to_ascii_lowercase()))
                    .or_else(|| self.classes.contains_key("console").then(|| "Console".to_string()));

                if let Some(ccls) = console_cls {
                    if let Ok(con_id) = self.new_object(&ccls, im, Some("Console0"), 0) {
                        self.set_object_property(con_id, "ViewportOwner", UValue::Object(vp));
                        self.set_object_property(con_id, "Master", UValue::Object(im));
                        self.set_object_property(vp, "Console", UValue::Object(con_id));
                        self.set_object_property(im, "Console", UValue::Object(con_id));
                        let _ = self.invoke_optional_event(vfs, con_id, "Initialized", &[]);
                    }
                }
            }
        }

        Ok(lvl)
    }

    /// Executa o boot headless completo de um mapa (`.unr`/`.fuk` no VFS ou nivel sintetico):
    /// `PostInitialize` -> parse de atores do mapa -> `GameInfo.InitGame` -> `BeginPlay` -> `Login` -> `PostLogin`.
    pub fn boot_map_headless(
        &mut self,
        vfs: &mut Vfs,
        map_url: &str,
        game_class_override: Option<&str>,
    ) -> Result<HeadlessBootReport, String> {
        self.current_map_url = map_url.to_string();
        let (map_file, options_str) = match map_url.split_once('?') {
            Some((m, opts)) => (m, format!("?{opts}")),
            None => (map_url, String::new()),
        };

        self.post_initialize(vfs)?;

        // Se o mapa existir no VFS, carrega os atores exportados do `UPackage`
        let map_vfs_candidates = [
            map_file.to_string(),
            format!("Maps/{map_file}"),
            format!("Maps/{map_file}.fuk"),
            format!("Maps/{map_file}.unr"),
        ];
        for cand in &map_vfs_candidates {
            if let Some(bytes) = vfs.read(cand).map(|b| b.to_vec()) {
                if let Ok(pkg) = UPackage::parse(bytes) {
                    for exp in pkg.list_objects() {
                        if exp.class_name.eq_ignore_ascii_case("levelinfo")
                            || exp.class_name.eq_ignore_ascii_case("package")
                            || exp.class_name.eq_ignore_ascii_case("class")
                        {
                            continue;
                        }
                        if self.classes.contains_key(&exp.class_name.to_ascii_lowercase()) {
                            let _ = self.spawn_actor(
                                vfs,
                                &exp.class_name,
                                ObjectId::NONE,
                                None,
                                (0.0, 0.0, 0.0),
                                (0, 0, 0),
                            );
                        }
                    }
                }
                break;
            }
        }

        // Garante ao menos um `PlayerStart` para que `GameInfo.FindPlayerStart` encontre ponto de spawn!
        let has_player_start = self.actors.iter().any(|&id| {
            self.heap
                .get(id)
                .is_some_and(|o| self.class_is_child_of(&o.class_name, "PlayerStart"))
        });
        if !has_player_start && self.classes.contains_key("playerstart") {
            let ps = self.spawn_actor(
                vfs,
                "PlayerStart",
                ObjectId::NONE,
                None,
                (0.0, 0.0, 64.0),
                (0, 0, 0),
            )?;
            self.set_object_property(ps, "bEnabled", UValue::Bool(true));
            self.set_object_property(ps, "bSinglePlayerStart", UValue::Bool(true));
            self.set_object_property(ps, "bPrimaryStart", UValue::Bool(true));
        }
        self.rebuild_navigation_list();

        // Determina a classe `GameInfo`
        let game_cls = extract_url_option(&options_str, "Game")
            .or_else(|| game_class_override.map(|s| s.to_string()))
            .or_else(|| {
                self.ini
                    .get_value("Postal2", "Engine.Engine", "DefaultGame")
                    .map(|s| s.to_string())
                    .filter(|s| {
                        let sh = s.rsplit('.').next().unwrap_or(s);
                        self.classes.contains_key(&sh.to_ascii_lowercase())
                    })
            })
            .unwrap_or_else(|| "Engine.GameInfo".to_string());

        let gi = self.spawn_actor(
            vfs,
            &game_cls,
            ObjectId::NONE,
            None,
            (0.0, 0.0, 0.0),
            (0, 0, 0),
        )?;
        self.game_info = gi;
        self.set_object_property(self.level_info, "Game", UValue::Object(gi));

        // 1. `GameInfo.InitGame(Options, Error)`
        if let Some(init_fn) = self.resolve_virtual_function(gi, "InitGame") {
            let mut out_slots = Vec::new();
            let _ = self.invoke_ufunction(
                vfs,
                gi,
                init_fn,
                &[
                    UValue::String(options_str.clone()),
                    UValue::String(String::new()),
                ],
                &mut out_slots,
            )?;
            if let Some((_, err_val)) = out_slots.iter().find(|(idx, _)| *idx == 1) {
                let err_str = err_val.as_string();
                if !err_str.is_empty() {
                    self.script_errors
                        .push(format!("InitGame retornou erro: {err_str}"));
                }
            }
        }

        // 2. Ciclo de inicializacao de todos os atores iniciais do nivel
        let startup_actors = self.actors.clone();
        for &aid in &startup_actors {
            if !self.is_actor_deleted(aid) {
                self.invoke_optional_event(vfs, aid, "PreBeginPlay", &[])?;
            }
        }
        let startup_actors = self.actors.clone();
        for &aid in &startup_actors {
            if !self.is_actor_deleted(aid) {
                self.invoke_optional_event(vfs, aid, "BeginPlay", &[])?;
            }
        }
        let startup_actors = self.actors.clone();
        for &aid in &startup_actors {
            if !self.is_actor_deleted(aid) {
                self.invoke_optional_event(vfs, aid, "PostBeginPlay", &[])?;
            }
        }
        let startup_actors = self.actors.clone();
        for &aid in &startup_actors {
            if !self.is_actor_deleted(aid) {
                if self
                    .resolve_virtual_function(aid, "SetInitialState")
                    .is_some()
                {
                    self.invoke_optional_event(vfs, aid, "SetInitialState", &[])?;
                } else {
                    self.set_object_property(aid, "bScriptInitialized", UValue::Bool(true));
                    self.goto_state(vfs, aid, "Auto", "")?;
                }
            }
        }
        let startup_actors = self.actors.clone();
        for &aid in &startup_actors {
            if !self.is_actor_deleted(aid) {
                self.invoke_optional_event(vfs, aid, "PostNetBeginPlay", &[])?;
            }
        }

        self.set_object_property(self.level_info, "bStartup", UValue::Bool(false));
        self.set_object_property(self.level_info, "bBegunPlay", UValue::Bool(true));

        // 3. `GameInfo.Login(Portal, Options, Error)` -> cria `PlayerController`
        let default_name = self
            .ini
            .get_value("User", "DefaultPlayer", "Name")
            .unwrap_or("Dude");
        let default_pclass = self
            .ini
            .get_value("User", "DefaultPlayer", "Class")
            .unwrap_or("BasePeople.Dude");
        let login_opts = if options_str.is_empty() {
            format!("?Name={default_name}?Class={default_pclass}")
        } else {
            format!("{options_str}?Name={default_name}?Class={default_pclass}")
        };

        let mut pc_id = ObjectId::NONE;
        if let Some(login_fn) = self.resolve_virtual_function(gi, "Login") {
            let mut out_slots = Vec::new();
            let (ret, _) = self.invoke_ufunction(
                vfs,
                gi,
                login_fn,
                &[
                    UValue::String(String::new()),
                    UValue::String(login_opts),
                    UValue::String(String::new()),
                ],
                &mut out_slots,
            )?;
            pc_id = ret.as_object();
        }
        if pc_id.is_none() && self.classes.contains_key("playercontroller") {
            pc_id = self.spawn_actor(
                vfs,
                "PlayerController",
                ObjectId::NONE,
                None,
                (0.0, 0.0, 64.0),
                (0, 0, 0),
            )?;
        }

        self.local_player_controller = pc_id;
        if pc_id.is_some() {
            if self.local_player_viewport.is_some() {
                self.set_object_property(
                    pc_id,
                    "Player",
                    UValue::Object(self.local_player_viewport),
                );
                self.set_object_property(
                    self.local_player_viewport,
                    "Actor",
                    UValue::Object(pc_id),
                );
            }
            self.invoke_optional_event(vfs, pc_id, "InitInputSystem", &[])?;
            if gi.is_some() {
                self.invoke_optional_event(vfs, gi, "PostLogin", &[UValue::Object(pc_id)])?;
            }
        }

        // 4. Roda o primeiro passo de rotulos (`Begin:`) das threads de estado inicializadas
        let active_actors = self.actors.clone();
        for aid in active_actors {
            if !self.is_actor_deleted(aid) {
                self.step_state_thread(vfs, aid)?;
            }
        }

        let pawn_id = if pc_id.is_some() {
            self.get_object_property(pc_id, "Pawn").as_ref()
                .map(UValue::as_object)
                .unwrap_or(ObjectId::NONE)
        } else {
            ObjectId::NONE
        };

        Ok(HeadlessBootReport {
            map_url: self.current_map_url.clone(),
            level_info: self.level_info,
            game_info: self.game_info,
            player_controller: pc_id,
            pawn: pawn_id,
            actor_count: self.actors.len(),
            script_errors: self.script_errors.clone(),
        })
    }

    /// Avanca um frame da VM: relogio do `LevelInfo`, canais de animacao, acoes latentes, timers e `Tick`/`PlayerTick`.
    pub fn tick(&mut self, vfs: &mut Vfs, delta_time: f32) -> Result<(), String> {
        let dt = delta_time.max(0.0);
        let dilation = self
            .get_object_property(self.level_info, "TimeDilation").as_ref()
            .map(UValue::as_float)
            .filter(|&d| d > 0.0)
            .unwrap_or(1.0);
        let scaled_dt = dt * dilation;

        let new_time = self.time_seconds() + scaled_dt;
        if self.level_info.is_some() {
            self.set_object_property(self.level_info, "TimeSeconds", UValue::Float(new_time));
        }

        let snapshot = self.actors.clone();
        for aid in snapshot {
            if self.is_actor_deleted(aid) {
                continue;
            }

            // 1. Avanca canais de animacao e dispara `AnimEnd` quando concluido
            let mut finished_channels = Vec::new();
            if let Some(obj) = self.heap.get_mut(aid) {
                for (&ch_idx, ch) in &mut obj.anim_channels {
                    if !ch.playing {
                        continue;
                    }
                    if ch.tween_remaining > 0.0 {
                        ch.tween_remaining = (ch.tween_remaining - scaled_dt).max(0.0);
                    } else {
                        ch.frame += ch.rate * scaled_dt;
                        if ch.frame >= 1.0 {
                            if ch.looping {
                                ch.frame %= 1.0;
                            } else {
                                ch.frame = 1.0;
                                ch.playing = false;
                                finished_channels.push(ch_idx);
                            }
                        }
                    }
                }
            }
            for ch_idx in finished_channels {
                let _ = self.invoke_optional_event(vfs, aid, "AnimEnd", &[UValue::Int(ch_idx)])?;
            }

            // 2. Atualiza acoes latentes e avanca thread de estado se desbloqueada
            self.advance_latent_state(aid, scaled_dt);
            self.step_state_thread(vfs, aid)?;

            if self.is_actor_deleted(aid) {
                continue;
            }

            // 3. Timers (`SetTimer(Rate, bLoop)`)
            let timer_rate = self
                .get_object_property(aid, "TimerRate").as_ref()
                .map(UValue::as_float)
                .unwrap_or(0.0);
            if timer_rate > 0.0 {
                let mut counter = self
                    .get_object_property(aid, "TimerCounter").as_ref()
                    .map(UValue::as_float)
                    .unwrap_or(0.0)
                    + scaled_dt;
                let b_loop = self
                    .get_object_property(aid, "bTimerLoop").as_ref()
                    .is_some_and(UValue::as_bool);

                let mut fires = 0usize;
                while counter >= timer_rate && fires < 8 {
                    fires += 1;
                    if b_loop {
                        counter -= timer_rate;
                        self.set_object_property(aid, "TimerCounter", UValue::Float(counter));
                    } else {
                        counter = 0.0;
                        self.set_object_property(aid, "TimerRate", UValue::Float(0.0));
                        self.set_object_property(aid, "TimerCounter", UValue::Float(0.0));
                    }
                    self.invoke_optional_event(vfs, aid, "Timer", &[])?;
                    if !b_loop || self.is_actor_deleted(aid) {
                        break;
                    }
                    let updated_rate = self
                        .get_object_property(aid, "TimerRate").as_ref()
                        .map(UValue::as_float)
                        .unwrap_or(0.0);
                    if updated_rate <= 0.0 {
                        break;
                    }
                }
                if timer_rate > 0.0
                    && self
                        .get_object_property(aid, "TimerRate").as_ref()
                        .map(UValue::as_float)
                        .unwrap_or(0.0)
                        > 0.0
                {
                    self.set_object_property(aid, "TimerCounter", UValue::Float(counter));
                }
            }

            if self.is_actor_deleted(aid) {
                continue;
            }

            // 4. `Tick(DeltaTime)` e `PlayerTick(DeltaTime)` para o `PlayerController` local
            let is_static = self
                .get_object_property(aid, "bStatic").as_ref()
                .is_some_and(UValue::as_bool);
            if !is_static {
                self.invoke_optional_event(vfs, aid, "Tick", &[UValue::Float(scaled_dt)])?;
                if aid == self.local_player_controller && !self.is_actor_deleted(aid) {
                    self.invoke_optional_event(
                        vfs,
                        aid,
                        "PlayerTick",
                        &[UValue::Float(scaled_dt)],
                    )?;
                }
            }
        }

        let heap = &self.heap;
        self.actors.retain(|&a| {
            heap.get(a).is_some_and(|o| {
                !o.pending_kill && !o.get_prop("bDeleteMe").is_some_and(UValue::as_bool)
            })
        });
        Ok(())
    }

    fn advance_latent_state(&mut self, actor_id: ObjectId, dt: f32) {
        let Some(lat) = self
            .heap
            .get(actor_id)
            .and_then(|o| o.state_thread.as_ref())
            .and_then(|st| st.latent.clone())
        else {
            return;
        };

        let mut completed = false;
        let mut updated_lat = lat;

        match &mut updated_lat {
            LatentAction::Sleep { remaining }
            | LatentAction::FinishInterpolation { remaining }
            | LatentAction::FinishRotation { remaining }
            | LatentAction::WaitToSeeEnemy { remaining } => {
                *remaining -= dt;
                if *remaining <= 0.0 {
                    completed = true;
                }
            }
            LatentAction::FinishAnim { channel } => {
                let still_playing = self
                    .heap
                    .get(actor_id)
                    .and_then(|o| o.anim_channels.get(channel))
                    .is_some_and(|ch| ch.playing && !ch.looping);
                if !still_playing {
                    completed = true;
                }
            }
            LatentAction::WaitForLanding => {
                let phys = self
                    .get_object_property(actor_id, "Physics").as_ref()
                    .map(UValue::as_byte)
                    .unwrap_or(1);
                // `PHYS_Falling == 2`; qualquer outro estado fisico conclui o pouso
                if phys != 2 {
                    completed = true;
                }
            }
            LatentAction::MoveTo {
                destination, speed, ..
            } => {
                let pawn_id = self
                    .get_object_property(actor_id, "Pawn").as_ref()
                    .map(UValue::as_object)
                    .filter(|id| id.is_some())
                    .unwrap_or(actor_id);
                let cur = self
                    .get_object_property(pawn_id, "Location").as_ref()
                    .map(UValue::as_vector)
                    .unwrap_or((0.0, 0.0, 0.0));
                let step = (*speed).max(1.0) * 400.0 * dt;
                let diff = (
                    destination.0 - cur.0,
                    destination.1 - cur.1,
                    destination.2 - cur.2,
                );
                let dist = vector_size(diff);
                if dist <= step.max(16.0) {
                    self.set_object_property(
                        pawn_id,
                        "Location",
                        UValue::Vector(destination.0, destination.1, destination.2),
                    );
                    completed = true;
                } else {
                    let k = step / dist;
                    self.set_object_property(
                        pawn_id,
                        "Location",
                        UValue::Vector(cur.0 + diff.0 * k, cur.1 + diff.1 * k, cur.2 + diff.2 * k),
                    );
                }
            }
            LatentAction::MoveToward {
                target,
                radius,
                speed,
                ..
            } => {
                if target.is_none() || self.is_actor_deleted(*target) {
                    completed = true;
                } else {
                    let dst = self
                        .get_object_property(*target, "Location").as_ref()
                        .map(UValue::as_vector)
                        .unwrap_or((0.0, 0.0, 0.0));
                    let pawn_id = self
                        .get_object_property(actor_id, "Pawn").as_ref()
                        .map(UValue::as_object)
                        .filter(|id| id.is_some())
                        .unwrap_or(actor_id);
                    let cur = self
                        .get_object_property(pawn_id, "Location").as_ref()
                        .map(UValue::as_vector)
                        .unwrap_or((0.0, 0.0, 0.0));
                    let diff = (dst.0 - cur.0, dst.1 - cur.1, dst.2 - cur.2);
                    let dist = vector_size(diff);
                    let step = (*speed).max(1.0) * 400.0 * dt;
                    if dist <= (*radius).max(step) {
                        completed = true;
                    } else {
                        let k = step / dist;
                        self.set_object_property(
                            pawn_id,
                            "Location",
                            UValue::Vector(
                                cur.0 + diff.0 * k,
                                cur.1 + diff.1 * k,
                                cur.2 + diff.2 * k,
                            ),
                        );
                    }
                }
            }
        }

        if let Some(obj) = self.heap.get_mut(actor_id) {
            if let Some(st) = &mut obj.state_thread {
                st.latent = if completed { None } else { Some(updated_lat) };
            }
        }
    }

    // =========================================================================
    // SaveGame / LoadGame (`.usa` em `VfsLayer::ModsOpfs`)
    // =========================================================================

    pub fn save_game(&mut self, vfs: &mut Vfs, slot: i32) -> Result<String, String> {
        if self.game_info.is_some() {
            let _ = self.invoke_optional_event(vfs, self.game_info, "PreSaveGame", &[])?;
        }

        let map_title = self
            .get_object_property(self.level_info, "Title").as_ref()
            .map(UValue::as_string)
            .unwrap_or_default();
        let game_class = self
            .heap
            .get(self.game_info)
            .map(|o| format!("{}.{}", o.package_name, o.class_name))
            .unwrap_or_default();

        let objects = self
            .heap
            .iter()
            .filter(|(_, o)| !o.pending_kill)
            .map(|(_, o)| record_from_uobject(o))
            .collect();

        let snapshot = SavedWorldSnapshot {
            slot,
            map_name: self.current_map_url.clone(),
            map_title,
            game_class,
            time_seconds: self.time_seconds(),
            level_info_id: self.level_info,
            game_info_id: self.game_info,
            local_player_controller_id: self.local_player_controller,
            actors: self.actors.clone(),
            objects,
        };

        let saved_path = write_save_package(vfs, &snapshot)?;

        if self.game_info.is_some() {
            let _ = self.invoke_optional_event(vfs, self.game_info, "PostSaveGame", &[])?;
        }
        Ok(saved_path)
    }

    pub fn load_game(&mut self, vfs: &mut Vfs, slot: i32) -> Result<(), String> {
        let snapshot = read_save_package(vfs, slot)?;

        if self.game_info.is_some() {
            let _ = self.invoke_optional_event(vfs, self.game_info, "PreLoadGame", &[])?;
        }

        self.heap.clear();
        self.current_map_url = snapshot.map_name;
        self.level_info = snapshot.level_info_id;
        self.game_info = snapshot.game_info_id;
        self.local_player_controller = snapshot.local_player_controller_id;
        self.actors = snapshot.actors;

        for rec in snapshot.objects {
            let obj = uobject_from_record(rec, |cls_name, st_name| {
                self.find_state_in_hierarchy(cls_name, st_name)
                    .map(|(_, st)| st.code)
            });
            self.heap.insert_restored(obj);
        }

        // Re-localiza o `Player` viewport restaurado se presente
        self.local_player_viewport = self
            .get_object_property(self.local_player_controller, "Player").as_ref()
            .map(UValue::as_object)
            .unwrap_or(ObjectId::NONE);

        if self.game_info.is_some() {
            self.set_object_property(self.game_info, "bLoadedSavedGame", UValue::Bool(true));
            let _ = self.invoke_optional_event(vfs, self.game_info, "PostLoadGame", &[])?;
        }
        Ok(())
    }
}

fn collect_script_files(
    dir: &Path,
    uc_out: &mut Vec<std::path::PathBuf>,
    int_out: &mut Vec<std::path::PathBuf>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("falha ao listar diretorio {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        if path.is_dir() {
            collect_script_files(&path, uc_out, int_out)?;
        } else if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            if ext.eq_ignore_ascii_case("uc") {
                uc_out.push(path);
            } else if ext.eq_ignore_ascii_case("int") {
                int_out.push(path);
            }
        }
    }
    Ok(())
}

fn infer_package_from_path(root: &Path, uc_path: &Path) -> String {
    if let Ok(rel) = uc_path.strip_prefix(root) {
        if let Some(first) = rel.components().next() {
            let s = first.as_os_str().to_string_lossy();
            if !s.ends_with(".uc") {
                return s.into_owned();
            }
        }
    }
    uc_path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Core".to_string())
}

fn extract_url_option(options: &str, wanted_key: &str) -> Option<String> {
    for part in options.split('?') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case(wanted_key) {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}
