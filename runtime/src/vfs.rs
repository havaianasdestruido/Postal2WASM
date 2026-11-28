//! VFS em camadas do Postal2WASM.
//!
//! Ordem de precedencia (maior -> menor):
//! 1. `ModsOpfs` (mods, saves e INIs gravaveis do usuario em OPFS)
//! 2. `SiteAssets` (assets originais embarcados no deploy do site)
//! 3. `SiteScripts` (scripts compilados/IR do site)

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VfsLayer {
    ModsOpfs = 0,
    SiteAssets = 1,
    SiteScripts = 2,
}

impl VfsLayer {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::ModsOpfs),
            1 => Some(Self::SiteAssets),
            2 => Some(Self::SiteScripts),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Vfs {
    layers: [BTreeMap<String, Vec<u8>>; 3],
    deleted: BTreeSet<String>,
}

impl Vfs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Normaliza caminhos UE2 (case-insensitive, `/` como separador, sem `./` inicial).
    pub fn normalize_path(path: &str) -> String {
        let replaced = path.replace('\\', "/");
        let trimmed = replaced.trim_start_matches("./").trim_start_matches('/');
        trimmed.to_ascii_lowercase()
    }

    pub fn mount(&mut self, layer: VfsLayer, path: &str, data: Vec<u8>) {
        let key = Self::normalize_path(path);
        if layer == VfsLayer::ModsOpfs {
            self.deleted.remove(&key);
        }
        self.layers[layer as usize].insert(key, data);
    }

    pub fn remove(&mut self, layer: VfsLayer, path: &str) -> Option<Vec<u8>> {
        let key = Self::normalize_path(path);
        self.layers[layer as usize].remove(&key)
    }

    /// Remove um arquivo visivel no VFS (apaga de `ModsOpfs` e oculta camadas inferiores se existirem).
    pub fn delete(&mut self, path: &str) -> bool {
        let key = Self::normalize_path(path);
        let existed = self.exists_normalized(&key);
        self.layers[VfsLayer::ModsOpfs as usize].remove(&key);
        if self.layers[VfsLayer::SiteAssets as usize].contains_key(&key)
            || self.layers[VfsLayer::SiteScripts as usize].contains_key(&key)
        {
            self.deleted.insert(key);
        }
        existed
    }

    fn exists_normalized(&self, key: &str) -> bool {
        if self.deleted.contains(key) && !self.layers[VfsLayer::ModsOpfs as usize].contains_key(key)
        {
            return false;
        }
        self.layers.iter().any(|l| l.contains_key(key))
    }

    pub fn read(&self, path: &str) -> Option<&[u8]> {
        self.resolve_with_layer(path).map(|(_, bytes)| bytes)
    }

    pub fn resolve_with_layer(&self, path: &str) -> Option<(VfsLayer, &[u8])> {
        let key = Self::normalize_path(path);
        if let Some(bytes) = self.layers[VfsLayer::ModsOpfs as usize].get(&key) {
            return Some((VfsLayer::ModsOpfs, bytes.as_slice()));
        }
        if self.deleted.contains(&key) {
            return None;
        }
        for idx in 1..self.layers.len() {
            if let Some(bytes) = self.layers[idx].get(&key) {
                return Some((VfsLayer::from_u8(idx as u8)?, bytes.as_slice()));
            }
        }
        None
    }

    pub fn read_text(&self, path: &str) -> Option<String> {
        let bytes = self.read(path)?;
        Some(decode_text_bytes(bytes))
    }

    pub fn write_text(&mut self, layer: VfsLayer, path: &str, text: &str) {
        self.mount(layer, path, text.as_bytes().to_vec());
    }

    pub fn exists(&self, path: &str) -> bool {
        let key = Self::normalize_path(path);
        self.exists_normalized(&key)
    }

    pub fn list(&self, prefix: &str) -> Vec<String> {
        let norm_prefix = Self::normalize_path(prefix);
        let mut out = BTreeMap::new();
        for (idx, layer) in self.layers.iter().enumerate() {
            for k in layer.keys() {
                if idx > 0
                    && self.deleted.contains(k)
                    && !self.layers[VfsLayer::ModsOpfs as usize].contains_key(k)
                {
                    continue;
                }
                if k.starts_with(&norm_prefix) {
                    out.entry(k.clone()).or_insert(());
                }
            }
        }
        out.into_keys().collect()
    }
}

/// Decodifica texto UE2 (UTF-8 com/sem BOM, UTF-16LE/BE com BOM, fallback Latin-1).
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return s.to_string();
        }
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layered_resolution_prefers_mods_then_assets_then_scripts() {
        let mut vfs = Vfs::new();
        vfs.mount(VfsLayer::SiteScripts, "System/Postal2.ir", b"script".to_vec());
        vfs.mount(VfsLayer::SiteAssets, "Maps/Entry.unr", b"site_map".to_vec());
        vfs.mount(VfsLayer::ModsOpfs, "maps\\ENTRY.UNR", b"mod_map".to_vec());

        let (layer, data) = vfs.resolve_with_layer("./Maps/Entry.unr").unwrap();
        assert_eq!(layer, VfsLayer::ModsOpfs);
        assert_eq!(data, b"mod_map");

        let (layer2, data2) = vfs.resolve_with_layer("system/postal2.ir").unwrap();
        assert_eq!(layer2, VfsLayer::SiteScripts);
        assert_eq!(data2, b"script");

        assert!(vfs.exists("MAPS/entry.unr"));
        assert!(!vfs.exists("maps/missing.unr"));
        assert_eq!(vfs.list("maps/"), vec!["maps/entry.unr".to_string()]);
    }

    #[test]
    fn delete_and_remount_text_roundtrip() {
        let mut vfs = Vfs::new();
        vfs.write_text(VfsLayer::SiteAssets, "Save/Save0.usa", "preset");
        assert!(vfs.exists("Save/Save0.usa"));
        assert!(vfs.delete("save\\save0.usa"));
        assert!(!vfs.exists("Save/Save0.usa"));
        assert!(vfs.list("save/").is_empty());

        vfs.write_text(VfsLayer::ModsOpfs, "Save/Save0.usa", "new_save");
        assert_eq!(vfs.read_text("Save/Save0.usa").as_deref(), Some("new_save"));
    }
}
