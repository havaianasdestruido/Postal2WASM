//! VFS em camadas do Postal2WASM.
//!
//! Ordem de precedencia (maior -> menor):
//! 1. `ModsOpfs` (mods do usuario em OPFS)
//! 2. `SiteAssets` (assets originais embarcados no deploy do site)
//! 3. `SiteScripts` (scripts compilados/IR do site)

use std::collections::BTreeMap;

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

#[derive(Debug, Default)]
pub struct Vfs {
    layers: [BTreeMap<String, Vec<u8>>; 3],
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
        self.layers[layer as usize].insert(key, data);
    }

    pub fn read(&self, path: &str) -> Option<&[u8]> {
        let key = Self::normalize_path(path);
        for layer in &self.layers {
            if let Some(bytes) = layer.get(&key) {
                return Some(bytes.as_slice());
            }
        }
        None
    }

    pub fn resolve_with_layer(&self, path: &str) -> Option<(VfsLayer, &[u8])> {
        let key = Self::normalize_path(path);
        for (idx, layer) in self.layers.iter().enumerate() {
            if let Some(bytes) = layer.get(&key) {
                return Some((VfsLayer::from_u8(idx as u8)?, bytes.as_slice()));
            }
        }
        None
    }

    pub fn exists(&self, path: &str) -> bool {
        self.read(path).is_some()
    }

    pub fn list(&self, prefix: &str) -> Vec<String> {
        let norm_prefix = Self::normalize_path(prefix);
        let mut out = BTreeMap::new();
        for layer in &self.layers {
            for k in layer.keys() {
                if k.starts_with(&norm_prefix) {
                    out.entry(k.clone()).or_insert(());
                }
            }
        }
        out.into_keys().collect()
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
}
