//! Serializacao `SaveGame` / `LoadGame` compativel com o formato `UPackage` (`.usa`) do Postal 2.

use std::collections::{BTreeMap, BTreeSet};

use crate::package::{build_upackage, write_fstring, BinaryReader, UPackage};
use crate::vfs::{Vfs, VfsLayer};

use super::object::{AnimChannelState, LatentAction, StateThread, UObject};
use super::value::{ObjectId, UValue};

const SAVE_BLOB_MAGIC: &[u8; 4] = b"P2SV";
const SAVE_BLOB_VERSION: u32 = 1;

/// Caminho canonico no VFS para um slot de save (`.usa`).
pub fn save_slot_vfs_path(slot: i32) -> String {
    format!("Save/Save{slot}.usa")
}

/// Snapshot completo de mundo serializado dentro do export `Postal2SaveState` do `.usa`.
#[derive(Debug, Clone)]
pub struct SavedWorldSnapshot {
    pub slot: i32,
    pub map_name: String,
    pub map_title: String,
    pub game_class: String,
    pub time_seconds: f32,
    pub level_info_id: ObjectId,
    pub game_info_id: ObjectId,
    pub local_player_controller_id: ObjectId,
    pub actors: Vec<ObjectId>,
    pub objects: Vec<SavedObjectRecord>,
}

#[derive(Debug, Clone)]
pub struct SavedObjectRecord {
    pub id: ObjectId,
    pub name: String,
    pub class_name: String,
    pub package_name: String,
    pub outer: ObjectId,
    pub flags: u32,
    pub active_state: Option<String>,
    pub state_pc: Option<(String, usize, bool, Option<LatentAction>)>,
    pub disabled_probes: Vec<String>,
    pub properties: BTreeMap<String, UValue>,
}

/// Verifica se `Save/Save<Slot>.usa` existe no VFS e e um `UPackage` UE2 valido.
pub fn check_save_game(vfs: &Vfs, slot: i32) -> bool {
    let path = save_slot_vfs_path(slot);
    let Some(bytes) = vfs.read(&path) else {
        return false;
    };
    UPackage::parse(bytes.to_vec()).is_ok()
}

/// Remove `Save/Save<Slot>.usa` da camada persistente (`ModsOpfs` + tombstone).
pub fn delete_save_game(vfs: &mut Vfs, slot: i32) -> bool {
    let path = save_slot_vfs_path(slot);
    vfs.delete(&path)
}

/// Empacota um `SavedWorldSnapshot` em um arquivo `.usa` (`UPackage` binario UE2) e grava em `ModsOpfs`.
pub fn write_save_package(vfs: &mut Vfs, snapshot: &SavedWorldSnapshot) -> Result<String, String> {
    let summary_bytes = encode_level_summary(snapshot);
    let world_bytes = encode_world_snapshot(snapshot);

    let names = [
        "None",              // 0
        "Core",              // 1
        "Engine",            // 2
        "Package",           // 3
        "Class",             // 4
        "Object",            // 5
        "LevelSummary",      // 6
        "LevelSummary0",     // 7
        "Postal2SaveState",  // 8
    ];
    // Imports (class_pkg, class_name, pkg_idx, obj_name):
    // index 0 -> -1: Class Engine.LevelSummary
    // index 1 -> -2: Class Core.Object
    let imports = [
        (1, 4, 0, 6),
        (1, 4, 0, 5),
    ];
    let exports = [
        (-1i32, 0i32, 0i32, 7i32, summary_bytes.as_slice()),
        (-2i32, 0i32, 0i32, 8i32, world_bytes.as_slice()),
    ];

    let pkg_bytes = build_upackage(&names, &imports, &exports);
    let path = save_slot_vfs_path(snapshot.slot);
    vfs.mount(VfsLayer::ModsOpfs, &path, pkg_bytes);
    Ok(path)
}

/// Le e desserializa um `SavedWorldSnapshot` a partir de `Save/Save<Slot>.usa` no VFS.
pub fn read_save_package(vfs: &Vfs, slot: i32) -> Result<SavedWorldSnapshot, String> {
    let path = save_slot_vfs_path(slot);
    let bytes = vfs
        .read(&path)
        .ok_or_else(|| format!("save slot {slot} nao encontrado em {path}"))?;
    let pkg = UPackage::parse(bytes.to_vec())
        .map_err(|e| format!("UPackage invalido em {path}: {e}"))?;

    for (idx, exp) in pkg.exports.iter().enumerate() {
        if pkg
            .resolve_name(exp.object_name_index)
            .is_some_and(|n| n.eq_ignore_ascii_case("postal2savestate"))
        {
            let payload = pkg
                .export_bytes(idx)
                .map_err(|e| format!("erro lendo export Postal2SaveState: {e}"))?;
            return decode_world_snapshot(payload);
        }
    }
    Err(format!("export Postal2SaveState ausente em {path}"))
}

fn encode_level_summary(snap: &SavedWorldSnapshot) -> Vec<u8> {
    let mut buf = Vec::new();
    // Cabecalho compacto + metadados legiveis por Phase 09 (MenuLoadSave)
    buf.extend_from_slice(&snap.slot.to_le_bytes());
    write_fstring(&mut buf, &snap.map_name);
    write_fstring(&mut buf, &snap.map_title);
    write_fstring(&mut buf, &snap.game_class);
    buf.extend_from_slice(&snap.time_seconds.to_le_bytes());
    buf
}

fn encode_world_snapshot(snap: &SavedWorldSnapshot) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SAVE_BLOB_MAGIC);
    out.extend_from_slice(&SAVE_BLOB_VERSION.to_le_bytes());
    out.extend_from_slice(&snap.slot.to_le_bytes());
    write_fstring(&mut out, &snap.map_name);
    write_fstring(&mut out, &snap.map_title);
    write_fstring(&mut out, &snap.game_class);
    out.extend_from_slice(&snap.time_seconds.to_le_bytes());
    out.extend_from_slice(&snap.level_info_id.0.to_le_bytes());
    out.extend_from_slice(&snap.game_info_id.0.to_le_bytes());
    out.extend_from_slice(&snap.local_player_controller_id.0.to_le_bytes());

    out.extend_from_slice(&(snap.actors.len() as u32).to_le_bytes());
    for a in &snap.actors {
        out.extend_from_slice(&a.0.to_le_bytes());
    }

    out.extend_from_slice(&(snap.objects.len() as u32).to_le_bytes());
    for obj in &snap.objects {
        out.extend_from_slice(&obj.id.0.to_le_bytes());
        write_fstring(&mut out, &obj.name);
        write_fstring(&mut out, &obj.class_name);
        write_fstring(&mut out, &obj.package_name);
        out.extend_from_slice(&obj.outer.0.to_le_bytes());
        out.extend_from_slice(&obj.flags.to_le_bytes());

        match &obj.active_state {
            Some(st) => {
                out.push(1);
                write_fstring(&mut out, st);
            }
            None => out.push(0),
        }

        match &obj.state_pc {
            Some((st_name, pc, stopped, latent)) => {
                out.push(1);
                write_fstring(&mut out, st_name);
                out.extend_from_slice(&(*pc as u32).to_le_bytes());
                out.push(u8::from(*stopped));
                encode_latent(&mut out, latent);
            }
            None => out.push(0),
        }

        out.extend_from_slice(&(obj.disabled_probes.len() as u32).to_le_bytes());
        for probe in &obj.disabled_probes {
            write_fstring(&mut out, probe);
        }

        out.extend_from_slice(&(obj.properties.len() as u32).to_le_bytes());
        for (k, v) in &obj.properties {
            write_fstring(&mut out, k);
            encode_uvalue(&mut out, v);
        }
    }

    out
}

fn decode_world_snapshot(bytes: &[u8]) -> Result<SavedWorldSnapshot, String> {
    let mut r = BinaryReader::new(bytes);
    let magic = r.read_bytes(4).map_err(|e| e.to_string())?;
    if magic != SAVE_BLOB_MAGIC {
        return Err("magic P2SV invalido em Postal2SaveState".to_string());
    }
    let ver = r.read_u32().map_err(|e| e.to_string())?;
    if ver != SAVE_BLOB_VERSION {
        return Err(format!("versao P2SV nao suportada: {ver}"));
    }
    let slot = r.read_i32().map_err(|e| e.to_string())?;
    let map_name = r.read_fstring().map_err(|e| e.to_string())?;
    let map_title = r.read_fstring().map_err(|e| e.to_string())?;
    let game_class = r.read_fstring().map_err(|e| e.to_string())?;
    let time_seconds = r.read_f32().map_err(|e| e.to_string())?;
    let level_info_id = ObjectId(r.read_u32().map_err(|e| e.to_string())?);
    let game_info_id = ObjectId(r.read_u32().map_err(|e| e.to_string())?);
    let local_player_controller_id = ObjectId(r.read_u32().map_err(|e| e.to_string())?);

    let actor_count = r.read_u32().map_err(|e| e.to_string())? as usize;
    let mut actors = Vec::with_capacity(actor_count);
    for _ in 0..actor_count {
        actors.push(ObjectId(r.read_u32().map_err(|e| e.to_string())?));
    }

    let obj_count = r.read_u32().map_err(|e| e.to_string())? as usize;
    let mut objects = Vec::with_capacity(obj_count);
    for _ in 0..obj_count {
        let id = ObjectId(r.read_u32().map_err(|e| e.to_string())?);
        let name = r.read_fstring().map_err(|e| e.to_string())?;
        let class_name = r.read_fstring().map_err(|e| e.to_string())?;
        let package_name = r.read_fstring().map_err(|e| e.to_string())?;
        let outer = ObjectId(r.read_u32().map_err(|e| e.to_string())?);
        let flags = r.read_u32().map_err(|e| e.to_string())?;

        let active_state = if r.read_u8().map_err(|e| e.to_string())? != 0 {
            Some(r.read_fstring().map_err(|e| e.to_string())?)
        } else {
            None
        };

        let state_pc = if r.read_u8().map_err(|e| e.to_string())? != 0 {
            let st_name = r.read_fstring().map_err(|e| e.to_string())?;
            let pc = r.read_u32().map_err(|e| e.to_string())? as usize;
            let stopped = r.read_u8().map_err(|e| e.to_string())? != 0;
            let latent = decode_latent(&mut r)?;
            Some((st_name, pc, stopped, latent))
        } else {
            None
        };

        let probe_count = r.read_u32().map_err(|e| e.to_string())? as usize;
        let mut disabled_probes = Vec::with_capacity(probe_count);
        for _ in 0..probe_count {
            disabled_probes.push(r.read_fstring().map_err(|e| e.to_string())?);
        }

        let prop_count = r.read_u32().map_err(|e| e.to_string())? as usize;
        let mut properties = BTreeMap::new();
        for _ in 0..prop_count {
            let k = r.read_fstring().map_err(|e| e.to_string())?;
            let v = decode_uvalue(&mut r)?;
            properties.insert(k, v);
        }

        objects.push(SavedObjectRecord {
            id,
            name,
            class_name,
            package_name,
            outer,
            flags,
            active_state,
            state_pc,
            disabled_probes,
            properties,
        });
    }

    Ok(SavedWorldSnapshot {
        slot,
        map_name,
        map_title,
        game_class,
        time_seconds,
        level_info_id,
        game_info_id,
        local_player_controller_id,
        actors,
        objects,
    })
}

fn encode_latent(out: &mut Vec<u8>, latent: &Option<LatentAction>) {
    match latent {
        None => out.push(0),
        Some(LatentAction::Sleep { remaining }) => {
            out.push(1);
            out.extend_from_slice(&remaining.to_le_bytes());
        }
        Some(LatentAction::FinishAnim { channel }) => {
            out.push(2);
            out.extend_from_slice(&channel.to_le_bytes());
        }
        Some(LatentAction::FinishInterpolation { remaining }) => {
            out.push(3);
            out.extend_from_slice(&remaining.to_le_bytes());
        }
        Some(LatentAction::MoveTo {
            destination,
            speed,
            action_num,
        }) => {
            out.push(4);
            out.extend_from_slice(&destination.0.to_le_bytes());
            out.extend_from_slice(&destination.1.to_le_bytes());
            out.extend_from_slice(&destination.2.to_le_bytes());
            out.extend_from_slice(&speed.to_le_bytes());
            out.extend_from_slice(&action_num.to_le_bytes());
        }
        Some(LatentAction::MoveToward {
            target,
            radius,
            speed,
            action_num,
        }) => {
            out.push(5);
            out.extend_from_slice(&target.0.to_le_bytes());
            out.extend_from_slice(&radius.to_le_bytes());
            out.extend_from_slice(&speed.to_le_bytes());
            out.extend_from_slice(&action_num.to_le_bytes());
        }
        Some(LatentAction::FinishRotation { remaining }) => {
            out.push(6);
            out.extend_from_slice(&remaining.to_le_bytes());
        }
        Some(LatentAction::WaitForLanding) => out.push(7),
        Some(LatentAction::WaitToSeeEnemy { remaining }) => {
            out.push(8);
            out.extend_from_slice(&remaining.to_le_bytes());
        }
    }
}

fn decode_latent(r: &mut BinaryReader<'_>) -> Result<Option<LatentAction>, String> {
    let tag = r.read_u8().map_err(|e| e.to_string())?;
    match tag {
        0 => Ok(None),
        1 => Ok(Some(LatentAction::Sleep {
            remaining: r.read_f32().map_err(|e| e.to_string())?,
        })),
        2 => Ok(Some(LatentAction::FinishAnim {
            channel: r.read_i32().map_err(|e| e.to_string())?,
        })),
        3 => Ok(Some(LatentAction::FinishInterpolation {
            remaining: r.read_f32().map_err(|e| e.to_string())?,
        })),
        4 => Ok(Some(LatentAction::MoveTo {
            destination: (
                r.read_f32().map_err(|e| e.to_string())?,
                r.read_f32().map_err(|e| e.to_string())?,
                r.read_f32().map_err(|e| e.to_string())?,
            ),
            speed: r.read_f32().map_err(|e| e.to_string())?,
            action_num: r.read_i32().map_err(|e| e.to_string())?,
        })),
        5 => Ok(Some(LatentAction::MoveToward {
            target: ObjectId(r.read_u32().map_err(|e| e.to_string())?),
            radius: r.read_f32().map_err(|e| e.to_string())?,
            speed: r.read_f32().map_err(|e| e.to_string())?,
            action_num: r.read_i32().map_err(|e| e.to_string())?,
        })),
        6 => Ok(Some(LatentAction::FinishRotation {
            remaining: r.read_f32().map_err(|e| e.to_string())?,
        })),
        7 => Ok(Some(LatentAction::WaitForLanding)),
        8 => Ok(Some(LatentAction::WaitToSeeEnemy {
            remaining: r.read_f32().map_err(|e| e.to_string())?,
        })),
        other => Err(format!("tag latent desconhecida: {other}")),
    }
}

fn encode_uvalue(out: &mut Vec<u8>, val: &UValue) {
    match val {
        UValue::None => out.push(0),
        UValue::Bool(b) => {
            out.push(1);
            out.push(u8::from(*b));
        }
        UValue::Byte(b) => {
            out.push(2);
            out.push(*b);
        }
        UValue::Int(i) => {
            out.push(3);
            out.extend_from_slice(&i.to_le_bytes());
        }
        UValue::Float(f) => {
            out.push(4);
            out.extend_from_slice(&f.to_le_bytes());
        }
        UValue::String(s) => {
            out.push(5);
            write_fstring(out, s);
        }
        UValue::Name(n) => {
            out.push(6);
            write_fstring(out, n);
        }
        UValue::Vector(x, y, z) => {
            out.push(7);
            out.extend_from_slice(&x.to_le_bytes());
            out.extend_from_slice(&y.to_le_bytes());
            out.extend_from_slice(&z.to_le_bytes());
        }
        UValue::Rotator(p, y, r) => {
            out.push(8);
            out.extend_from_slice(&p.to_le_bytes());
            out.extend_from_slice(&y.to_le_bytes());
            out.extend_from_slice(&r.to_le_bytes());
        }
        UValue::Color(r, g, b, a) => {
            out.push(9);
            out.extend_from_slice(&[*r, *g, *b, *a]);
        }
        UValue::Object(id) => {
            out.push(10);
            out.extend_from_slice(&id.0.to_le_bytes());
        }
        UValue::Class(c) => {
            out.push(11);
            write_fstring(out, c);
        }
        UValue::AssetRef { class_name, path } => {
            out.push(12);
            write_fstring(out, class_name);
            write_fstring(out, path);
        }
        UValue::Struct { type_name, fields } => {
            out.push(13);
            write_fstring(out, type_name);
            out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            for (fk, fv) in fields {
                write_fstring(out, fk);
                encode_uvalue(out, fv);
            }
        }
        UValue::Array(items) => {
            out.push(14);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                encode_uvalue(out, item);
            }
        }
        UValue::Delegate { object, func } => {
            out.push(15);
            out.extend_from_slice(&object.0.to_le_bytes());
            write_fstring(out, func);
        }
    }
}

fn decode_uvalue(r: &mut BinaryReader<'_>) -> Result<UValue, String> {
    let tag = r.read_u8().map_err(|e| e.to_string())?;
    match tag {
        0 => Ok(UValue::None),
        1 => Ok(UValue::Bool(r.read_u8().map_err(|e| e.to_string())? != 0)),
        2 => Ok(UValue::Byte(r.read_u8().map_err(|e| e.to_string())?)),
        3 => Ok(UValue::Int(r.read_i32().map_err(|e| e.to_string())?)),
        4 => Ok(UValue::Float(r.read_f32().map_err(|e| e.to_string())?)),
        5 => Ok(UValue::String(r.read_fstring().map_err(|e| e.to_string())?)),
        6 => Ok(UValue::Name(r.read_fstring().map_err(|e| e.to_string())?)),
        7 => Ok(UValue::Vector(
            r.read_f32().map_err(|e| e.to_string())?,
            r.read_f32().map_err(|e| e.to_string())?,
            r.read_f32().map_err(|e| e.to_string())?,
        )),
        8 => Ok(UValue::Rotator(
            r.read_i32().map_err(|e| e.to_string())?,
            r.read_i32().map_err(|e| e.to_string())?,
            r.read_i32().map_err(|e| e.to_string())?,
        )),
        9 => {
            let b = r.read_bytes(4).map_err(|e| e.to_string())?;
            Ok(UValue::Color(b[0], b[1], b[2], b[3]))
        }
        10 => Ok(UValue::Object(ObjectId(
            r.read_u32().map_err(|e| e.to_string())?,
        ))),
        11 => Ok(UValue::Class(r.read_fstring().map_err(|e| e.to_string())?)),
        12 => Ok(UValue::AssetRef {
            class_name: r.read_fstring().map_err(|e| e.to_string())?,
            path: r.read_fstring().map_err(|e| e.to_string())?,
        }),
        13 => {
            let type_name = r.read_fstring().map_err(|e| e.to_string())?;
            let count = r.read_u32().map_err(|e| e.to_string())? as usize;
            let mut fields = BTreeMap::new();
            for _ in 0..count {
                let fk = r.read_fstring().map_err(|e| e.to_string())?;
                let fv = decode_uvalue(r)?;
                fields.insert(fk, fv);
            }
            Ok(UValue::Struct { type_name, fields })
        }
        14 => {
            let count = r.read_u32().map_err(|e| e.to_string())? as usize;
            let mut items = Vec::with_capacity(count);
            for _ in 0..count {
                items.push(decode_uvalue(r)?);
            }
            Ok(UValue::Array(items))
        }
        15 => Ok(UValue::Delegate {
            object: ObjectId(r.read_u32().map_err(|e| e.to_string())?),
            func: r.read_fstring().map_err(|e| e.to_string())?,
        }),
        other => Err(format!("tag UValue desconhecida: {other}")),
    }
}

pub fn record_from_uobject(obj: &UObject) -> SavedObjectRecord {
    let state_pc = obj.state_thread.as_ref().map(|st| {
        (
            st.state_name.clone(),
            st.pc,
            st.stopped,
            st.latent.clone(),
        )
    });
    SavedObjectRecord {
        id: obj.id,
        name: obj.name.clone(),
        class_name: obj.class_name.clone(),
        package_name: obj.package_name.clone(),
        outer: obj.outer,
        flags: obj.flags,
        active_state: obj.active_state.clone(),
        state_pc,
        disabled_probes: obj.disabled_probes.iter().cloned().collect(),
        properties: obj.properties.clone(),
    }
}

pub fn uobject_from_record(
    rec: SavedObjectRecord,
    state_code_lookup: impl Fn(&str, &str) -> Option<std::rc::Rc<super::bytecode::BytecodeChunk>>,
) -> UObject {
    let state_thread = rec.state_pc.and_then(|(st_name, pc, stopped, latent)| {
        let code = state_code_lookup(&rec.class_name, &st_name)?;
        Some(StateThread {
            state_name: st_name,
            code,
            pc,
            latent,
            stopped,
        })
    });
    let disabled_probes: BTreeSet<String> = rec.disabled_probes.into_iter().collect();
    UObject {
        id: rec.id,
        name: rec.name,
        class_name: rec.class_name,
        package_name: rec.package_name,
        outer: rec.outer,
        flags: rec.flags,
        pending_kill: false,
        properties: rec.properties,
        active_state: rec.active_state,
        state_thread,
        disabled_probes,
        singular_active: BTreeSet::new(),
        anim_channels: BTreeMap::<i32, AnimChannelState>::new(),
        attached_actors: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usa_save_package_roundtrips_and_deletes_via_vfs() {
        let mut vfs = Vfs::new();
        let mut props = BTreeMap::new();
        props.insert("health".to_string(), UValue::Int(125));
        props.insert("day".to_string(), UValue::Int(3));

        let snap = SavedWorldSnapshot {
            slot: 1,
            map_name: "Monday.fuk".to_string(),
            map_title: "Monday".to_string(),
            game_class: "Postal2Game.P2GameInfoSingle".to_string(),
            time_seconds: 42.5,
            level_info_id: ObjectId(1),
            game_info_id: ObjectId(2),
            local_player_controller_id: ObjectId(3),
            actors: vec![ObjectId(1), ObjectId(2), ObjectId(3)],
            objects: vec![SavedObjectRecord {
                id: ObjectId(3),
                name: "P2Player0".to_string(),
                class_name: "P2Player".to_string(),
                package_name: "Postal2Game".to_string(),
                outer: ObjectId(1),
                flags: 0,
                active_state: Some("PlayerWalking".to_string()),
                state_pc: None,
                disabled_probes: Vec::new(),
                properties: props,
            }],
        };

        let path = write_save_package(&mut vfs, &snap).expect("write .usa");
        assert_eq!(path, "Save/Save1.usa");
        assert!(check_save_game(&vfs, 1));

        let restored = read_save_package(&vfs, 1).expect("read .usa");
        assert_eq!(restored.map_name, "Monday.fuk");
        assert_eq!(restored.objects.len(), 1);
        assert_eq!(
            restored.objects[0].properties.get("health"),
            Some(&UValue::Int(125))
        );

        assert!(delete_save_game(&mut vfs, 1));
        assert!(!check_save_game(&vfs, 1));
    }
}
