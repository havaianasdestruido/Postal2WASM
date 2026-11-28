//! Suporte a arquivos de localizacao `.int` do UE2 (`localized`, `Object.Localize`, `GetNextInt`).

use std::collections::BTreeMap;

use crate::vfs::Vfs;

use super::ini::{IniDocument, split_indexed_key};
use super::object::{PropType, UClass};
use super::value::{parse_property_literal, UValue};

/// Entrada `Object=(Name=...,Class=...,MetaClass=...,Description=...)` de `[Public]` em arquivos `.int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicIntEntry {
    pub name: String,
    pub class_name: String,
    pub meta_class: String,
    pub description: String,
}

/// Armazenamento de pacotes `.int` carregados do VFS.
#[derive(Debug, Default, Clone)]
pub struct LocalizationStore {
    packages: BTreeMap<String, IniDocument>,
    public_entries: Vec<PublicIntEntry>,
}

impl LocalizationStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Varre o VFS por arquivos `.int` (`System/*.int` e `*/Classes/*.int`) e os indexa.
    pub fn load_from_vfs(&mut self, vfs: &Vfs) {
        self.packages.clear();
        self.public_entries.clear();

        for path in vfs.list("") {
            if !path.ends_with(".int") {
                continue;
            }
            let Some(file_name) = path.rsplit('/').next() else {
                continue;
            };
            let Some(pkg) = file_name.strip_suffix(".int") else {
                continue;
            };
            let Some(text) = vfs.read_text(&path) else {
                continue;
            };
            let doc = IniDocument::parse(&text);
            if let Some(pub_sec) = doc.section("Public") {
                if let Some(objs) = pub_sec.get_all("Object") {
                    for (_, raw) in objs {
                        if let Some(entry) = parse_public_object(raw) {
                            self.public_entries.push(entry);
                        }
                    }
                }
            }
            self.packages.insert(pkg.to_ascii_lowercase(), doc);
        }
    }

    pub fn insert_int_text(&mut self, package_name: &str, text: &str) {
        let doc = IniDocument::parse(text);
        if let Some(pub_sec) = doc.section("Public") {
            if let Some(objs) = pub_sec.get_all("Object") {
                for (_, raw) in objs {
                    if let Some(entry) = parse_public_object(raw) {
                        self.public_entries.push(entry);
                    }
                }
            }
        }
        self.packages
            .insert(package_name.to_ascii_lowercase(), doc);
    }

    /// Implementacao de `Object.Localize(SectionName, KeyName, PackageName)`.
    pub fn localize(&self, section: &str, key: &str, package: &str) -> Option<String> {
        let doc = self.packages.get(&package.to_ascii_lowercase())?;
        let sec = doc.section(section)?;
        let (base_key, idx) = split_indexed_key(key);
        let vals = sec.get_all(base_key)?;
        let raw = if let Some(target_idx) = idx {
            vals.iter()
                .find(|(i, _)| *i == Some(target_idx))
                .map(|(_, v)| v.as_str())?
        } else {
            vals.last().map(|(_, v)| v.as_str())?
        };
        Some(unquote_int_value(raw))
    }

    /// Aplica propriedades `localized` de `<Package>.int` na secao `[<ClassName>]`.
    pub fn apply_to_class(&self, cls: &mut UClass) {
        let Some(doc) = self.packages.get(&cls.package.to_ascii_lowercase()) else {
            return;
        };
        let Some(sec) = doc.section(&cls.name) else {
            return;
        };

        for prop in &cls.properties {
            if !prop.flags.is_localized {
                continue;
            }
            let Some(entries) = sec.get_all(&prop.name) else {
                continue;
            };
            let pkey = prop.name.to_ascii_lowercase();
            match &prop.prop_type {
                PropType::DynamicArray(inner) | PropType::StaticArray(inner, _) => {
                    let mut arr = match cls.default_properties.get(&pkey).cloned() {
                        Some(UValue::Array(v)) => v,
                        _ => Vec::new(),
                    };
                    for (idx, raw) in entries {
                        let val = parse_localized_scalar(raw, inner);
                        if let Some(i) = idx {
                            if arr.len() <= *i {
                                arr.resize(*i + 1, UValue::None);
                            }
                            arr[*i] = val;
                        } else {
                            arr.push(val);
                        }
                    }
                    cls.default_properties.insert(pkey, UValue::Array(arr));
                }
                other => {
                    if let Some((_, raw)) = entries.last() {
                        let val = parse_localized_scalar(raw, other);
                        cls.default_properties.insert(pkey, val);
                    }
                }
            }
        }
    }

    pub fn get_next_int(&self, meta_class: &str, index: usize) -> Option<&PublicIntEntry> {
        let short_meta = meta_class.rsplit('.').next().unwrap_or(meta_class);
        self.public_entries
            .iter()
            .filter(|e| {
                e.meta_class.eq_ignore_ascii_case(meta_class)
                    || e.meta_class
                        .rsplit('.')
                        .next()
                        .unwrap_or(&e.meta_class)
                        .eq_ignore_ascii_case(short_meta)
            })
            .nth(index)
    }
}

fn unquote_int_value(raw: &str) -> String {
    let t = raw.trim();
    if let Some(s) = t.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        s.replace("\\\"", "\"").replace("\\n", "\n")
    } else {
        t.to_string()
    }
}

fn parse_localized_scalar(raw: &str, prop_type: &PropType) -> UValue {
    match prop_type {
        PropType::String => UValue::String(unquote_int_value(raw)),
        PropType::Bool => UValue::Bool(parse_property_literal(raw).as_bool()),
        PropType::Int => UValue::Int(parse_property_literal(raw).as_int()),
        PropType::Float => UValue::Float(parse_property_literal(raw).as_float()),
        PropType::Name => UValue::Name(unquote_int_value(raw)),
        _ => parse_property_literal(raw),
    }
}

fn parse_public_object(raw: &str) -> Option<PublicIntEntry> {
    if let UValue::Struct { fields, .. } = parse_property_literal(raw) {
        let name = fields.get("name")?.as_string();
        let class_name = fields
            .get("class")
            .map(UValue::as_string)
            .unwrap_or_else(|| "Class".to_string());
        let meta_class = fields
            .get("metaclass")
            .map(UValue::as_string)
            .unwrap_or_default();
        let description = fields
            .get("description")
            .map(UValue::as_string)
            .unwrap_or_default();
        Some(PublicIntEntry {
            name,
            class_name,
            meta_class,
            description,
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::VfsLayer;

    #[test]
    fn loads_int_localization_and_public_entries() {
        let mut vfs = Vfs::new();
        vfs.write_text(
            VfsLayer::SiteAssets,
            "System/Postal2Game.int",
            "[Public]\nObject=(Name=Postal2Game.P2GameInfoSingle,Class=Class,MetaClass=Engine.GameInfo,Description=\"Single Player\")\n\n[P2GameInfoSingle]\nGameName=\"Postal 2\"\n",
        );
        let mut loc = LocalizationStore::new();
        loc.load_from_vfs(&vfs);
        assert_eq!(
            loc.localize("P2GameInfoSingle", "GameName", "Postal2Game")
                .as_deref(),
            Some("Postal 2")
        );
        let pub_entry = loc.get_next_int("Engine.GameInfo", 0).unwrap();
        assert_eq!(pub_entry.name, "Postal2Game.P2GameInfoSingle");
        assert_eq!(pub_entry.description, "Single Player");
    }
}
