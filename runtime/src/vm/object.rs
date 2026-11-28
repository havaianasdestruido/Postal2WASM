//! Modelo de objetos UnrealScript (`UObject`, `UClass`, `UState`, `UFunction`, `UProperty`) e GC Mark-and-Sweep.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::bytecode::BytecodeChunk;
use super::value::{ObjectId, UValue};

/// Flags de objeto UE2 (`EObjectFlags`).
pub mod object_flags {
    pub const RF_TRANSACTIONAL: u32 = 0x0000_0001;
    pub const RF_PUBLIC: u32 = 0x0000_0004;
    pub const RF_TRANSIENT: u32 = 0x0000_4000;
    pub const RF_ROOT_SET: u32 = 0x0008_0000;
    pub const RF_NOT_FOR_CLIENT: u32 = 0x0010_0000;
    pub const RF_NOT_FOR_SERVER: u32 = 0x0020_0000;
    pub const RF_NOT_FOR_EDIT: u32 = 0x0040_0000;
    pub const RF_PENDING_KILL: u32 = 0x0080_0000;
}

/// Flags de propriedade UE2 (`EPropertyFlags`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PropFlags {
    pub is_config: bool,
    pub is_globalconfig: bool,
    pub is_localized: bool,
    pub is_const: bool,
    pub is_transient: bool,
    pub is_travel: bool,
    pub is_native: bool,
    pub is_private: bool,
    pub is_protected: bool,
    pub is_out: bool,
    pub is_optional: bool,
    pub is_coerce: bool,
    pub is_skip: bool,
}

/// Tipo de `UProperty`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropType {
    Bool,
    Byte,
    Int,
    Float,
    String,
    Name,
    Vector,
    Rotator,
    Color,
    Object(Option<String>),
    Class(Option<String>),
    Struct(String),
    Enum(String),
    DynamicArray(Box<PropType>),
    StaticArray(Box<PropType>, usize),
    Delegate(String),
}

impl PropType {
    pub fn default_value(&self) -> UValue {
        match self {
            Self::Bool => UValue::Bool(false),
            Self::Byte | Self::Enum(_) => UValue::Byte(0),
            Self::Int => UValue::Int(0),
            Self::Float => UValue::Float(0.0),
            Self::String => UValue::String(String::new()),
            Self::Name => UValue::Name(String::new()),
            Self::Vector => UValue::Vector(0.0, 0.0, 0.0),
            Self::Rotator => UValue::Rotator(0, 0, 0),
            Self::Color => UValue::Color(0, 0, 0, 0),
            Self::Object(_) => UValue::Object(ObjectId::NONE),
            Self::Class(_) => UValue::Class(String::new()),
            Self::Struct(name) => match name.to_ascii_lowercase().as_str() {
                "vector" => UValue::Vector(0.0, 0.0, 0.0),
                "rotator" => UValue::Rotator(0, 0, 0),
                "color" => UValue::Color(0, 0, 0, 0),
                _ => UValue::Struct {
                    type_name: name.clone(),
                    fields: BTreeMap::new(),
                },
            },
            Self::DynamicArray(_) => UValue::Array(Vec::new()),
            Self::StaticArray(elem, len) => {
                let dv = elem.default_value();
                UValue::Array(vec![dv; *len])
            }
            Self::Delegate(_) => UValue::Delegate {
                object: ObjectId::NONE,
                func: String::new(),
            },
        }
    }
}

/// Descritor de propriedade (`UProperty`).
#[derive(Debug, Clone)]
pub struct UProperty {
    pub name: String,
    pub prop_type: PropType,
    pub flags: PropFlags,
    pub category: Option<String>,
}

/// Definicao de `struct` UnrealScript (`UStruct`).
#[derive(Debug, Clone)]
pub struct UStruct {
    pub name: String,
    pub parent: Option<String>,
    pub is_native: bool,
    pub fields: Vec<UProperty>,
}

/// Definicao de `enum` UnrealScript (`UEnum`).
#[derive(Debug, Clone)]
pub struct UEnum {
    pub name: String,
    pub variants: Vec<String>,
}

/// Regra declarativa de `replication` (mantida como stub de single-player).
#[derive(Debug, Clone)]
pub struct ReplicationRule {
    pub reliable: bool,
    pub condition: String,
    pub symbols: Vec<String>,
}

/// Subobjeto inline declarado em `defaultproperties` (`Begin Object Class=... Name=... End Object`).
#[derive(Debug, Clone)]
pub struct SubobjectTemplate {
    pub name: String,
    pub class_name: String,
    pub properties: Vec<(String, Option<usize>, String)>,
}

/// Categoria de `UFunction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionKind {
    Function,
    Event,
    Operator(u8),
    PreOperator,
    PostOperator,
    Iterator,
    Delegate,
}

/// Descritor de funcao/evento/operador/iterador/delegate (`UFunction`).
#[derive(Debug, Clone)]
pub struct UFunction {
    pub name: String,
    pub owner_class: String,
    pub owner_package: String,
    pub state_name: Option<String>,
    pub kind: FunctionKind,
    pub is_native: bool,
    pub native_index: Option<u16>,
    pub is_static: bool,
    pub is_final: bool,
    pub is_simulated: bool,
    pub is_exec: bool,
    pub is_latent: bool,
    pub is_singular: bool,
    pub is_iterator: bool,
    pub params: Vec<UProperty>,
    pub locals: Vec<UProperty>,
    pub return_type: Option<PropType>,
    pub code: Rc<BytecodeChunk>,
}

/// Estado de classe (`UState`).
#[derive(Debug, Clone)]
pub struct UState {
    pub name: String,
    pub parent_state: Option<String>,
    pub is_auto: bool,
    pub is_simulated: bool,
    pub ignores: BTreeSet<String>,
    pub functions: BTreeMap<String, Rc<UFunction>>,
    pub code: Rc<BytecodeChunk>,
}

/// Operacao de `defaultproperties` antes da resolucao de heranca/constantes.
#[derive(Debug, Clone)]
pub enum DefaultPropEntry {
    Assign {
        key: String,
        index: Option<usize>,
        raw_value: String,
    },
    ArrayAdd {
        key: String,
        raw_value: String,
    },
    ArrayEmpty {
        key: String,
    },
}

/// Descritor de classe (`UClass`).
#[derive(Debug, Clone)]
pub struct UClass {
    pub package: String,
    pub name: String,
    pub parent: Option<String>,
    pub within_class: Option<String>,
    /// Nome do INI associado (`config(User)` -> `"User"`, `config` -> `"Postal2"`).
    pub config_name: Option<String>,
    pub is_native: bool,
    pub is_nativereplication: bool,
    pub is_noexport: bool,
    pub is_abstract: bool,
    pub is_transient: bool,
    pub is_perobjectconfig: bool,
    pub is_placeable: bool,

    pub consts: BTreeMap<String, UValue>,
    pub enums: BTreeMap<String, UEnum>,
    pub structs: BTreeMap<String, UStruct>,
    pub properties: Vec<UProperty>,
    pub prop_index: BTreeMap<String, usize>,
    pub functions: BTreeMap<String, Rc<UFunction>>,
    pub operators: Vec<Rc<UFunction>>,
    pub states: BTreeMap<String, UState>,
    pub replications: Vec<ReplicationRule>,
    pub subobjects: BTreeMap<String, SubobjectTemplate>,
    pub default_entries: Vec<DefaultPropEntry>,
    pub default_properties: BTreeMap<String, UValue>,
}

impl UClass {
    pub fn new(package: impl Into<String>, name: impl Into<String>, parent: Option<String>) -> Self {
        Self {
            package: package.into(),
            name: name.into(),
            parent,
            within_class: None,
            config_name: None,
            is_native: false,
            is_nativereplication: false,
            is_noexport: false,
            is_abstract: false,
            is_transient: false,
            is_perobjectconfig: false,
            is_placeable: false,
            consts: BTreeMap::new(),
            enums: BTreeMap::new(),
            structs: BTreeMap::new(),
            properties: Vec::new(),
            prop_index: BTreeMap::new(),
            functions: BTreeMap::new(),
            operators: Vec::new(),
            states: BTreeMap::new(),
            replications: Vec::new(),
            subobjects: BTreeMap::new(),
            default_entries: Vec::new(),
            default_properties: BTreeMap::new(),
        }
    }

    pub fn add_property(&mut self, prop: UProperty) {
        let key = prop.name.to_ascii_lowercase();
        if let Some(&idx) = self.prop_index.get(&key) {
            self.properties[idx] = prop;
        } else {
            let idx = self.properties.len();
            self.prop_index.insert(key, idx);
            self.properties.push(prop);
        }
    }

    pub fn ini_file_stem(&self) -> &str {
        match self.config_name.as_deref() {
            Some(c) if c.eq_ignore_ascii_case("user") => "User",
            Some(c)
                if c.is_empty()
                    || c.eq_ignore_ascii_case("system")
                    || c.eq_ignore_ascii_case("game")
                    || c.eq_ignore_ascii_case("engine") =>
            {
                "Postal2"
            }
            Some(custom) => custom,
            None => "Postal2",
        }
    }
}

/// Acao latente ativa numa thread de estado de `Actor`/`Controller`.
#[derive(Debug, Clone)]
pub enum LatentAction {
    Sleep {
        remaining: f32,
    },
    FinishAnim {
        channel: i32,
    },
    FinishInterpolation {
        remaining: f32,
    },
    MoveTo {
        destination: (f32, f32, f32),
        speed: f32,
        action_num: i32,
    },
    MoveToward {
        target: ObjectId,
        radius: f32,
        speed: f32,
        action_num: i32,
    },
    FinishRotation {
        remaining: f32,
    },
    WaitForLanding,
    WaitToSeeEnemy {
        remaining: f32,
    },
}

impl LatentAction {
    pub fn action_number(&self) -> i32 {
        match self {
            Self::Sleep { .. } => 256,
            Self::FinishAnim { .. } => 261,
            Self::FinishInterpolation { .. } => 301,
            Self::MoveTo { action_num, .. } => *action_num,
            Self::MoveToward { action_num, .. } => *action_num,
            Self::FinishRotation { .. } => 508,
            Self::WaitToSeeEnemy { .. } => 510,
            Self::WaitForLanding => 527,
        }
    }
}

/// Execucao de codigo de rotulo (`Begin:`) de um `UState` em um `UObject`.
#[derive(Debug, Clone)]
pub struct StateThread {
    pub state_name: String,
    pub code: Rc<BytecodeChunk>,
    pub pc: usize,
    pub latent: Option<LatentAction>,
    pub stopped: bool,
}

/// Estado headless de canal de animacao de `Actor`.
#[derive(Debug, Clone, Default)]
pub struct AnimChannelState {
    pub sequence: String,
    pub frame: f32,
    pub rate: f32,
    pub looping: bool,
    pub tween_remaining: f32,
    pub playing: bool,
}

/// Instancia viva de `UObject` no heap.
#[derive(Debug, Clone)]
pub struct UObject {
    pub id: ObjectId,
    pub name: String,
    pub class_name: String,
    pub package_name: String,
    pub outer: ObjectId,
    pub flags: u32,
    pub pending_kill: bool,
    pub properties: BTreeMap<String, UValue>,
    pub active_state: Option<String>,
    pub state_thread: Option<StateThread>,
    pub disabled_probes: BTreeSet<String>,
    pub singular_active: BTreeSet<String>,
    pub anim_channels: BTreeMap<i32, AnimChannelState>,
    pub attached_actors: Vec<ObjectId>,
}

impl UObject {
    pub fn get_prop(&self, name: &str) -> Option<&UValue> {
        self.properties.get(&name.to_ascii_lowercase())
    }

    pub fn set_prop(&mut self, name: &str, val: UValue) {
        self.properties.insert(name.to_ascii_lowercase(), val);
    }

    pub fn is_probe_enabled(&self, func_name: &str) -> bool {
        !self.disabled_probes.contains(&func_name.to_ascii_lowercase())
    }
}

/// Estatisticas retornadas pelo coletor de lixo (`collect_garbage`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GcStats {
    pub live_before: usize,
    pub marked: usize,
    pub collected: usize,
    pub live_after: usize,
}

/// Heap gerenciado de `UObject` com coletor Mark-and-Sweep.
#[derive(Debug, Default)]
pub struct ObjectHeap {
    next_id: u32,
    name_counters: BTreeMap<String, u32>,
    objects: BTreeMap<ObjectId, UObject>,
}

impl ObjectHeap {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            name_counters: BTreeMap::new(),
            objects: BTreeMap::new(),
        }
    }

    pub fn alloc(
        &mut self,
        class_name: &str,
        package_name: &str,
        explicit_name: Option<&str>,
        outer: ObjectId,
        flags: u32,
        mut initial_props: BTreeMap<String, UValue>,
    ) -> ObjectId {
        let id = ObjectId(self.next_id);
        self.next_id += 1;

        let obj_name = match explicit_name.filter(|s| !s.is_empty()) {
            Some(n) => n.to_string(),
            None => {
                let counter = self
                    .name_counters
                    .entry(class_name.to_ascii_lowercase())
                    .or_insert(0);
                let formatted = format!("{class_name}{counter}");
                *counter += 1;
                formatted
            }
        };

        initial_props.insert("name".to_string(), UValue::Name(obj_name.clone()));
        initial_props.insert("class".to_string(), UValue::Class(class_name.to_string()));
        initial_props.insert("outer".to_string(), UValue::Object(outer));
        initial_props.insert("objectflags".to_string(), UValue::Int(flags as i32));

        let obj = UObject {
            id,
            name: obj_name,
            class_name: class_name.to_string(),
            package_name: package_name.to_string(),
            outer,
            flags,
            pending_kill: false,
            properties: initial_props,
            active_state: None,
            state_thread: None,
            disabled_probes: BTreeSet::new(),
            singular_active: BTreeSet::new(),
            anim_channels: BTreeMap::new(),
            attached_actors: Vec::new(),
        };
        self.objects.insert(id, obj);
        id
    }

    pub fn insert_restored(&mut self, obj: UObject) {
        if obj.id.0 >= self.next_id {
            self.next_id = obj.id.0 + 1;
        }
        self.objects.insert(obj.id, obj);
    }

    pub fn get(&self, id: ObjectId) -> Option<&UObject> {
        self.objects.get(&id)
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut UObject> {
        self.objects.get_mut(&id)
    }

    pub fn contains(&self, id: ObjectId) -> bool {
        self.objects.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&ObjectId, &UObject)> {
        self.objects.iter()
    }

    pub fn ids(&self) -> Vec<ObjectId> {
        self.objects.keys().copied().collect()
    }

    pub fn clear(&mut self) {
        self.objects.clear();
        self.name_counters.clear();
        self.next_id = 1;
    }

    /// Coleta de lixo Mark-and-Sweep.
    ///
    /// - Raizes: objetos com `RF_ROOT_SET` (e nao `pending_kill`) + `extra_roots`.
    /// - Objetos marcados com `pending_kill` (`bDeleteMe` apos `Destroy()`) nao sao
    ///   retidos pelo grafo e referencias restantes para eles sao limpas para `None`
    ///   (semantica de ponteiro fraco de `Actor` destruido no UE2).
    pub fn collect_garbage(&mut self, extra_roots: &[ObjectId]) -> GcStats {
        let live_before = self.objects.len();
        let mut marked = BTreeSet::new();
        let mut worklist = Vec::new();

        for (&id, obj) in &self.objects {
            if !obj.pending_kill && (obj.flags & object_flags::RF_ROOT_SET) != 0 {
                if marked.insert(id) {
                    worklist.push(id);
                }
            }
        }
        for &root in extra_roots {
            if let Some(obj) = self.objects.get(&root) {
                if !obj.pending_kill && marked.insert(root) {
                    worklist.push(root);
                }
            }
        }

        while let Some(id) = worklist.pop() {
            let Some(obj) = self.objects.get(&id) else {
                continue;
            };
            if obj.outer.is_some() {
                if let Some(outer_obj) = self.objects.get(&obj.outer) {
                    if !outer_obj.pending_kill && marked.insert(obj.outer) {
                        worklist.push(obj.outer);
                    }
                }
            }
            for &att in &obj.attached_actors {
                if let Some(att_obj) = self.objects.get(&att) {
                    if !att_obj.pending_kill && marked.insert(att) {
                        worklist.push(att);
                    }
                }
            }
            if let Some(st) = &obj.state_thread {
                if let Some(LatentAction::MoveToward { target, .. }) = &st.latent {
                    if let Some(t_obj) = self.objects.get(target) {
                        if !t_obj.pending_kill && marked.insert(*target) {
                            worklist.push(*target);
                        }
                    }
                }
            }
            let mut refs = Vec::new();
            for val in obj.properties.values() {
                collect_value_refs(val, &mut refs);
            }
            for r in refs {
                if let Some(target_obj) = self.objects.get(&r) {
                    if !target_obj.pending_kill && marked.insert(r) {
                        worklist.push(r);
                    }
                }
            }
        }

        self.objects.retain(|id, _| marked.contains(id));

        // Limpa referencias pendentes para objetos coletados/`pending_kill`.
        let surviving: BTreeSet<ObjectId> = self.objects.keys().copied().collect();
        for obj in self.objects.values_mut() {
            if obj.outer.is_some() && !surviving.contains(&obj.outer) {
                obj.outer = ObjectId::NONE;
            }
            obj.attached_actors.retain(|id| surviving.contains(id));
            for val in obj.properties.values_mut() {
                scrub_dead_refs(val, &surviving);
            }
        }

        let live_after = self.objects.len();
        GcStats {
            live_before,
            marked: marked.len(),
            collected: live_before.saturating_sub(live_after),
            live_after,
        }
    }
}

pub fn collect_value_refs(val: &UValue, out: &mut Vec<ObjectId>) {
    match val {
        UValue::Object(id) if id.is_some() => out.push(*id),
        UValue::Delegate { object, .. } if object.is_some() => out.push(*object),
        UValue::Array(items) => {
            for item in items {
                collect_value_refs(item, out);
            }
        }
        UValue::Struct { fields, .. } => {
            for v in fields.values() {
                collect_value_refs(v, out);
            }
        }
        _ => {}
    }
}

fn scrub_dead_refs(val: &mut UValue, live: &BTreeSet<ObjectId>) {
    match val {
        UValue::Object(id) if id.is_some() && !live.contains(id) => {
            *id = ObjectId::NONE;
        }
        UValue::Delegate { object, func } if object.is_some() && !live.contains(object) => {
            *object = ObjectId::NONE;
            func.clear();
        }
        UValue::Array(items) => {
            for item in items {
                scrub_dead_refs(item, live);
            }
        }
        UValue::Struct { fields, .. } => {
            for v in fields.values_mut() {
                scrub_dead_refs(v, live);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_and_sweep_collects_cycles_and_preserves_roots() {
        let mut heap = ObjectHeap::new();
        let root = heap.alloc(
            "LevelInfo",
            "Engine",
            None,
            ObjectId::NONE,
            object_flags::RF_ROOT_SET,
            BTreeMap::new(),
        );
        let child = heap.alloc(
            "PlayerController",
            "Engine",
            None,
            root,
            0,
            BTreeMap::new(),
        );
        heap.get_mut(root)
            .unwrap()
            .set_prop("LocalPlayer", UValue::Object(child));

        // Ciclo isolado A <-> B sem raiz
        let cycle_a = heap.alloc("TestObj", "Engine", None, ObjectId::NONE, 0, BTreeMap::new());
        let cycle_b = heap.alloc("TestObj", "Engine", None, ObjectId::NONE, 0, BTreeMap::new());
        heap.get_mut(cycle_a)
            .unwrap()
            .set_prop("Peer", UValue::Object(cycle_b));
        heap.get_mut(cycle_b)
            .unwrap()
            .set_prop("Peer", UValue::Object(cycle_a));

        let stats = heap.collect_garbage(&[]);
        assert_eq!(stats.live_before, 4);
        assert_eq!(stats.collected, 2);
        assert_eq!(stats.live_after, 2);
        assert!(heap.contains(root));
        assert!(heap.contains(child));
        assert!(!heap.contains(cycle_a));
        assert!(!heap.contains(cycle_b));
    }
}
