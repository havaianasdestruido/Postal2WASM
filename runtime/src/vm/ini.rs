//! Leitura e escrita de arquivos `.ini` do UE2 (`Postal2.ini`, `User.ini`, `SavedGameInfo.ini`, etc.) no VFS.

use std::collections::BTreeMap;

use crate::vfs::{Vfs, VfsLayer};

use super::object::{PropType, UClass};
use super::value::{parse_property_literal, UValue};

pub const DEFAULT_POSTAL2_INI: &str = "\
[URL]
Protocol=postal2
ProtocolDescription=Postal 2 Protocol
Name=Dude
Map=Entry.unr
LocalMap=Entry.unr
Host=
Portal=
MapExt=unr
EXEName=Postal2.exe
SaveExt=usa
Port=7777
Class=BasePeople.Dude

[FirstRun]
FirstRun=2200

[Engine.Engine]
RenderDevice=D3DDrv.D3DRenderDevice
AudioDevice=ALAudio.ALAudioSubsystem
NetworkDevice=IpDrv.TcpNetDriver
DemoRecordingDevice=Engine.DemoRecDriver
Console=Engine.Console
Language=int
GameEngine=Engine.GameEngine
DefaultGame=Postal2Game.P2GameInfoSingle
DefaultServerGame=MultiGame.MpGameInfo
ViewportManager=WinDrv.WindowsClient

[Engine.ViewportManager]
StartupFullscreen=True
FullscreenWindowed=False
Brightness=0.500000

[Postal2Game.P2GameInfo]
GameDifficulty=1.000000
GoreLevel=0
GameSpeed=1.000000
MaxPlayers=1
bWidescreenStretch=False
BodiesSliderMax=15

[ALAudio.ALAudioSubsystem]
MusicVolume=0.550000
SoundVolume=0.850000
VoiceVolume=0.950000
Use3DSound=True
UseEAX=True
CompatibilityMode=False
ReverseStereo=False
";

pub const DEFAULT_USER_INI: &str = "\
[DefaultPlayer]
Name=Dude
Class=BasePeople.Dude
Team=255

[Engine.Input]
Aliases[0]=(Command=\"Button bFire | Fire\",Alias=\"Fire\")
Aliases[1]=(Command=\"Button bAltFire | AltFire\",Alias=\"AltFire\")
Aliases[2]=(Command=\"Axis aBaseY Speed=+300.0\",Alias=\"MoveForward\")
Aliases[3]=(Command=\"Axis aBaseY Speed=-300.0\",Alias=\"MoveBackward\")
Aliases[4]=(Command=\"Axis aStrafe Speed=-300.0\",Alias=\"StrafeLeft\")
Aliases[5]=(Command=\"Axis aStrafe Speed=+300.0\",Alias=\"StrafeRight\")
Aliases[6]=(Command=\"Jump | Axis aUp Speed=+300.0\",Alias=\"Jump\")
Aliases[7]=(Command=\"Button bDuck | Axis aUp Speed=-300.0\",Alias=\"Duck\")
Aliases[8]=(Command=\"Button bRun\",Alias=\"Walking\")
W=MoveForward
S=MoveBackward
A=StrafeLeft
D=StrafeRight
Space=Jump
Shift=Walking
Ctrl=Duck
C=Duck
LeftMouse=Fire
RightMouse=AltFire
MiddleMouse=Reload
MouseX=Count bXAxis | Axis aMouseX Speed=2.0
MouseY=Count bYAxis | Axis aMouseY Speed=2.0
MouseWheelUp=NextWeapon
MouseWheelDown=PrevWeapon
1=SwitchWeapon 1
2=SwitchWeapon 2
3=SwitchWeapon 3
E=Use
R=Reload
Q=DoKick
G=MiddleFinger
Y=GetDown
Tilde=ConsoleToggle
F6=QuickSave
F9=QuickLoad
Escape=ShowMenu

[Engine.PlayerInput]
MouseSensitivity=3.000000
bInvertMouse=False

[Engine.Controller]
Handedness=1.000000

[Engine.PlayerController]
DesiredFOV=85.000000
DefaultFOV=85.000000
";

/// Entrada de uma secao INI preservando valores escalares, indexados e repetidos (arrays dinamicos).
#[derive(Debug, Clone, Default)]
pub struct IniSection {
    pub title: String,
    /// Chave normalizada (lowercase) -> `(nome_original, lista_de_valores_em_ordem)`.
    pub entries: BTreeMap<String, (String, Vec<(Option<usize>, String)>)>,
}

impl IniSection {
    pub fn set_scalar(&mut self, key: &str, value: String) {
        let low = key.to_ascii_lowercase();
        self.entries
            .insert(low, (key.to_string(), vec![(None, value)]));
    }

    pub fn set_indexed(&mut self, key: &str, idx: usize, value: String) {
        let low = key.to_ascii_lowercase();
        let entry = self
            .entries
            .entry(low)
            .or_insert_with(|| (key.to_string(), Vec::new()));
        if let Some(existing) = entry.1.iter_mut().find(|(i, _)| *i == Some(idx)) {
            existing.1 = value;
        } else {
            entry.1.push((Some(idx), value));
        }
    }

    pub fn push_value(&mut self, key: &str, idx: Option<usize>, value: String) {
        let low = key.to_ascii_lowercase();
        let entry = self
            .entries
            .entry(low)
            .or_insert_with(|| (key.to_string(), Vec::new()));
        entry.1.push((idx, value));
    }

    pub fn get_first(&self, key: &str) -> Option<&str> {
        self.entries
            .get(&key.to_ascii_lowercase())
            .and_then(|(_, vals)| vals.last().map(|(_, v)| v.as_str()))
    }

    pub fn get_all(&self, key: &str) -> Option<&[(Option<usize>, String)]> {
        self.entries
            .get(&key.to_ascii_lowercase())
            .map(|(_, vals)| vals.as_slice())
    }
}

/// Documento INI em memoria.
#[derive(Debug, Clone, Default)]
pub struct IniDocument {
    pub sections: BTreeMap<String, IniSection>,
}

impl IniDocument {
    pub fn parse(text: &str) -> Self {
        let mut doc = Self::default();
        let mut current_sec: Option<String> = None;

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            if let Some(sec_inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                let title = sec_inner.trim().to_string();
                let key = title.to_ascii_lowercase();
                doc.sections.entry(key.clone()).or_insert_with(|| IniSection {
                    title,
                    entries: BTreeMap::new(),
                });
                current_sec = Some(key);
                continue;
            }
            let Some(sec_key) = &current_sec else {
                continue;
            };
            let Some(eq_pos) = line.find('=') else {
                continue;
            };
            let raw_lhs = line[..eq_pos].trim();
            let raw_rhs = line[eq_pos + 1..].trim().to_string();
            let (base_key, idx) = split_indexed_key(raw_lhs);
            if let Some(sec) = doc.sections.get_mut(sec_key) {
                sec.push_value(base_key, idx, raw_rhs);
            }
        }
        doc
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for sec in self.sections.values() {
            out.push('[');
            out.push_str(&sec.title);
            out.push_str("]\n");
            for (_, (orig_key, vals)) in &sec.entries {
                for (idx, val) in vals {
                    match idx {
                        Some(i) => {
                            out.push_str(&format!("{orig_key}[{i}]={val}\n"));
                        }
                        None => {
                            out.push_str(&format!("{orig_key}={val}\n"));
                        }
                    }
                }
            }
            out.push('\n');
        }
        out
    }

    pub fn section(&self, name: &str) -> Option<&IniSection> {
        self.sections.get(&name.to_ascii_lowercase())
    }

    pub fn section_mut(&mut self, name: &str) -> &mut IniSection {
        let key = name.to_ascii_lowercase();
        self.sections.entry(key).or_insert_with(|| IniSection {
            title: name.to_string(),
            entries: BTreeMap::new(),
        })
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.section(section)?.get_first(key)
    }

    pub fn set(&mut self, section: &str, key: &str, value: impl Into<String>) {
        self.section_mut(section).set_scalar(key, value.into());
    }
}

pub fn split_indexed_key(lhs: &str) -> (&str, Option<usize>) {
    let lhs = lhs.trim();
    for (open, close) in [('[', ']'), ('(', ')')] {
        if let Some(o) = lhs.find(open) {
            if let Some(c) = lhs.strip_suffix(close) {
                if let Ok(idx) = c[o + 1..].trim().parse::<usize>() {
                    return (lhs[..o].trim(), Some(idx));
                }
            }
        }
    }
    (lhs, None)
}

/// Gerenciador de INIs integrado ao `Vfs`.
#[derive(Debug, Default, Clone)]
pub struct IniConfigStore {
    docs: BTreeMap<String, IniDocument>,
}

impl IniConfigStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn vfs_path_for(stem: &str) -> String {
        let clean = stem.trim_end_matches(".ini").trim_end_matches(".INI");
        format!("System/{clean}.ini")
    }

    /// Garante que `Postal2.ini`, `Default.ini` e `User.ini` existam no VFS e os carrega.
    pub fn bootstrap_vfs(&mut self, vfs: &mut Vfs) {
        if !vfs.exists("System/Default.ini") {
            vfs.write_text(VfsLayer::SiteAssets, "System/Default.ini", DEFAULT_POSTAL2_INI);
        }
        if !vfs.exists("System/Postal2.ini") {
            let base = vfs
                .read_text("System/Default.ini")
                .unwrap_or_else(|| DEFAULT_POSTAL2_INI.to_string());
            vfs.write_text(VfsLayer::ModsOpfs, "System/Postal2.ini", &base);
        }
        if !vfs.exists("System/User.ini") {
            vfs.write_text(VfsLayer::ModsOpfs, "System/User.ini", DEFAULT_USER_INI);
        }

        // Recarrega todos os `.ini` presentes em `System/`.
        for path in vfs.list("system/") {
            if path.ends_with(".ini") {
                if let Some(stem) = path
                    .rsplit('/')
                    .next()
                    .and_then(|f| f.strip_suffix(".ini"))
                {
                    self.reload_stem(vfs, stem);
                }
            }
        }
    }

    pub fn reload_stem(&mut self, vfs: &Vfs, stem: &str) {
        let path = Self::vfs_path_for(stem);
        if let Some(text) = vfs.read_text(&path) {
            self.docs
                .insert(stem.to_ascii_lowercase(), IniDocument::parse(&text));
        }
    }

    pub fn doc(&self, stem: &str) -> Option<&IniDocument> {
        self.docs.get(&stem.to_ascii_lowercase())
    }

    pub fn doc_mut(&mut self, stem: &str) -> &mut IniDocument {
        self.docs.entry(stem.to_ascii_lowercase()).or_default()
    }

    pub fn flush_stem(&self, vfs: &mut Vfs, stem: &str) {
        if let Some(doc) = self.doc(stem) {
            let path = Self::vfs_path_for(stem);
            vfs.write_text(VfsLayer::ModsOpfs, &path, &doc.to_text());
        }
    }

    pub fn get_value(&self, stem: &str, section: &str, key: &str) -> Option<&str> {
        self.doc(stem)?.get(section, key)
    }

    pub fn set_and_flush(
        &mut self,
        vfs: &mut Vfs,
        stem: &str,
        section: &str,
        key: &str,
        value: impl Into<String>,
    ) {
        self.doc_mut(stem).set(section, key, value);
        self.flush_stem(vfs, stem);
    }

    /// Aplica valores `config`/`globalconfig` do INI sobre `default_properties` de uma `UClass`.
    pub fn apply_to_class(&self, cls: &mut UClass) {
        let stem = cls.ini_file_stem().to_string();
        let Some(doc) = self.doc(&stem) else {
            return;
        };
        let sec_full = format!("{}.{}", cls.package, cls.name);
        let section = doc.section(&sec_full).or_else(|| doc.section(&cls.name));
        let Some(sec) = section else {
            return;
        };

        for prop in &cls.properties {
            if !prop.flags.is_config && !prop.flags.is_globalconfig {
                continue;
            }
            let pkey = prop.name.to_ascii_lowercase();
            let Some(entries) = sec.get_all(&prop.name) else {
                continue;
            };
            match &prop.prop_type {
                PropType::DynamicArray(_) | PropType::StaticArray(_, _) => {
                    let mut arr = match cls.default_properties.get(&pkey).cloned() {
                        Some(UValue::Array(v)) => v,
                        _ => Vec::new(),
                    };
                    let mut unindexed = Vec::new();
                    let mut has_indexed = false;
                    for (idx, raw) in entries {
                        let parsed = coerce_ini_value(raw, &prop.prop_type);
                        if let Some(i) = idx {
                            has_indexed = true;
                            if arr.len() <= *i {
                                arr.resize(*i + 1, UValue::None);
                            }
                            arr[*i] = parsed;
                        } else {
                            unindexed.push(parsed);
                        }
                    }
                    if !unindexed.is_empty() && !has_indexed {
                        arr = unindexed;
                    } else {
                        arr.extend(unindexed);
                    }
                    cls.default_properties.insert(pkey, UValue::Array(arr));
                }
                _ => {
                    if let Some((_, raw)) = entries.last() {
                        let val = coerce_ini_value(raw, &prop.prop_type);
                        cls.default_properties.insert(pkey, val);
                    }
                }
            }
        }
    }

    /// Persiste propriedades `config`/`globalconfig` de uma classe/instancia para o arquivo INI correspondente no VFS.
    pub fn save_class_props(
        &mut self,
        vfs: &mut Vfs,
        cls: &UClass,
        all_props: &[(String, PropType, bool)],
        values: &BTreeMap<String, UValue>,
    ) {
        let stem = cls.ini_file_stem().to_string();
        let sec_name = format!("{}.{}", cls.package, cls.name);
        {
            let sec = self.doc_mut(&stem).section_mut(&sec_name);
            for (prop_name, prop_type, is_cfg) in all_props {
                if !*is_cfg {
                    continue;
                }
                let pkey = prop_name.to_ascii_lowercase();
                let Some(val) = values.get(&pkey) else {
                    continue;
                };
                match (prop_type, val) {
                    (PropType::DynamicArray(_), UValue::Array(items)) => {
                        let low = prop_name.to_ascii_lowercase();
                        let serialized: Vec<(Option<usize>, String)> = items
                            .iter()
                            .map(|v| (None, format_ini_value(v)))
                            .collect();
                        sec.entries
                            .insert(low, (prop_name.clone(), serialized));
                    }
                    (PropType::StaticArray(_, _), UValue::Array(items)) => {
                        let low = prop_name.to_ascii_lowercase();
                        let serialized: Vec<(Option<usize>, String)> = items
                            .iter()
                            .enumerate()
                            .map(|(i, v)| (Some(i), format_ini_value(v)))
                            .collect();
                        sec.entries
                            .insert(low, (prop_name.clone(), serialized));
                    }
                    _ => {
                        sec.set_scalar(prop_name, format_ini_value(val));
                    }
                }
            }
        }
        self.flush_stem(vfs, &stem);
    }
}

fn coerce_ini_value(raw: &str, prop_type: &PropType) -> UValue {
    let elem_ty = match prop_type {
        PropType::DynamicArray(inner) | PropType::StaticArray(inner, _) => inner.as_ref(),
        other => other,
    };
    match elem_ty {
        PropType::String => {
            let t = raw.trim();
            if let Some(s) = t.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                UValue::String(s.to_string())
            } else {
                UValue::String(t.to_string())
            }
        }
        PropType::Bool => UValue::Bool(parse_property_literal(raw).as_bool()),
        PropType::Int => UValue::Int(parse_property_literal(raw).as_int()),
        PropType::Byte | PropType::Enum(_) => UValue::Byte(parse_property_literal(raw).as_byte()),
        PropType::Float => UValue::Float(parse_property_literal(raw).as_float()),
        PropType::Name => UValue::Name(parse_property_literal(raw).as_name()),
        _ => parse_property_literal(raw),
    }
}

fn format_ini_value(val: &UValue) -> String {
    match val {
        UValue::String(s) => s.clone(),
        other => other.to_property_text(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_and_roundtrip_postal2_and_user_ini_in_vfs() {
        let mut vfs = Vfs::new();
        let mut store = IniConfigStore::new();
        store.bootstrap_vfs(&mut vfs);

        assert!(vfs.exists("System/Postal2.ini"));
        assert!(vfs.exists("System/User.ini"));
        assert_eq!(
            store.get_value("User", "Engine.Input", "W"),
            Some("MoveForward")
        );

        store.set_and_flush(&mut vfs, "Postal2", "Postal2Game.P2GameInfo", "GoreLevel", "2");
        let mut reloaded = IniConfigStore::new();
        reloaded.reload_stem(&vfs, "Postal2");
        assert_eq!(
            reloaded.get_value("Postal2", "Postal2Game.P2GameInfo", "GoreLevel"),
            Some("2")
        );
    }
}
