//! Parser de pacotes Unreal Engine 2 (`UPackage`: `.u`, `.utx`, `.usx`, `.uax`, `.ukx`, `.unr`).
//!
//! Implementado em Rust puro, sem dependencias externas, para rodar tanto no host
//! (`cargo test`) quanto em `wasm32-unknown-unknown`.

pub mod objects;

use std::fmt;

/// Magic number padrao de pacotes Unreal Engine (`0x9E2A83C1`).
pub const UPACKAGE_MAGIC: u32 = 0x9E2A_83C1;

/// Flags de pacote UE2 relevantes.
pub mod package_flags {
    pub const PKG_ALLOW_DOWNLOAD: u32 = 0x0001;
    pub const PKG_CLIENT_OPTIONAL: u32 = 0x0002;
    pub const PKG_SERVER_SIDE_ONLY: u32 = 0x0004;
    pub const PKG_BROKEN_LINKS: u32 = 0x0008;
    pub const PKG_UNSECURE: u32 = 0x0010;
    pub const PKG_NEED: u32 = 0x8000;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionMethod {
    None,
    Zlib,
    Lzo,
    Lzx,
    Unknown(u32),
}

impl From<u32> for CompressionMethod {
    fn from(v: u32) -> Self {
        match v {
            0 => Self::None,
            1 => Self::Zlib,
            2 => Self::Lzo,
            4 => Self::Lzx,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    UnexpectedEof { needed: usize, available: usize },
    InvalidMagic(u32),
    InvalidOffset { table: &'static str, offset: usize },
    InvalidCompactIndex,
    InvalidUtf8,
    UnsupportedCompression(CompressionMethod),
    InvalidExportIndex(usize),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof { needed, available } => {
                write!(f, "EOF inesperado: precisava de {needed} bytes, disponivel {available}")
            }
            Self::InvalidMagic(m) => write!(f, "Magic invalido de UPackage: 0x{m:08X}"),
            Self::InvalidOffset { table, offset } => {
                write!(f, "Offset invalido para tabela {table}: {offset}")
            }
            Self::InvalidCompactIndex => write!(f, "FCompactIndex invalido"),
            Self::InvalidUtf8 => write!(f, "String invalida (UTF-8/ASCII)"),
            Self::UnsupportedCompression(m) => write!(f, "Compressao nao suportada: {m:?}"),
            Self::InvalidExportIndex(i) => write!(f, "Indice de export invalido: {i}"),
        }
    }
}

impl std::error::Error for PackageError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationInfo {
    pub export_count: u32,
    pub name_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageHeader {
    pub version: u16,
    pub licensee_version: u16,
    pub package_flags: u32,
    pub name_count: u32,
    pub name_offset: u32,
    pub export_count: u32,
    pub export_offset: u32,
    pub import_count: u32,
    pub import_offset: u32,
    pub guid: [u8; 16],
    pub generations: Vec<GenerationInfo>,
    pub compression: CompressionMethod,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameEntry {
    pub name: String,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportEntry {
    pub class_package_index: i32,
    pub class_name_index: i32,
    pub package_index: i32,
    pub object_name_index: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportEntry {
    pub class_index: i32,
    pub super_index: i32,
    pub package_index: i32,
    pub object_name_index: i32,
    pub object_flags: u32,
    pub serial_size: i32,
    pub serial_offset: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectSummary {
    pub index: usize,
    pub name: String,
    pub class_name: String,
    pub serial_size: i32,
    pub serial_offset: i32,
}

/// Leitor binario little-endian para estruturas UE2.
pub struct BinaryReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinaryReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn seek(&mut self, pos: usize) -> Result<(), PackageError> {
        if pos > self.data.len() {
            return Err(PackageError::UnexpectedEof {
                needed: pos,
                available: self.data.len(),
            });
        }
        self.pos = pos;
        Ok(())
    }

    pub fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], PackageError> {
        if self.remaining() < len {
            return Err(PackageError::UnexpectedEof {
                needed: len,
                available: self.remaining(),
            });
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    pub fn read_u8(&mut self) -> Result<u8, PackageError> {
        Ok(self.read_bytes(1)?[0])
    }

    pub fn read_u16(&mut self) -> Result<u16, PackageError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn read_i16(&mut self) -> Result<i16, PackageError> {
        let b = self.read_bytes(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    pub fn read_u32(&mut self) -> Result<u32, PackageError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_i32(&mut self) -> Result<i32, PackageError> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_f32(&mut self) -> Result<f32, PackageError> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Decodifica `FCompactIndex` do UE2.
    pub fn read_compact_index(&mut self) -> Result<i32, PackageError> {
        let b0 = self.read_u8()?;
        let negative = (b0 & 0x80) != 0;
        let mut value: i32 = (b0 & 0x3F) as i32;

        if (b0 & 0x40) != 0 {
            let mut shift = 6;
            loop {
                if shift > 27 {
                    return Err(PackageError::InvalidCompactIndex);
                }
                let b = self.read_u8()?;
                value |= ((b & 0x7F) as i32) << shift;
                if (b & 0x80) == 0 {
                    break;
                }
                shift += 7;
            }
        }

        Ok(if negative { -value } else { value })
    }

    /// Decodifica `FString` do UE2 (compact index de tamanho; negativo = UTF-16LE).
    pub fn read_fstring(&mut self) -> Result<String, PackageError> {
        let len = self.read_compact_index()?;
        if len == 0 {
            return Ok(String::new());
        }
        if len > 0 {
            let bytes = self.read_bytes(len as usize)?;
            let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
            return String::from_utf8(trimmed.to_vec())
                .map_err(|_| PackageError::InvalidUtf8);
        }
        // UTF-16LE
        let char_count = (-len) as usize;
        let raw = self.read_bytes(char_count * 2)?;
        let mut u16s = Vec::with_capacity(char_count);
        for chunk in raw.chunks_exact(2) {
            u16s.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        if u16s.last() == Some(&0) {
            u16s.pop();
        }
        String::from_utf16(&u16s).map_err(|_| PackageError::InvalidUtf8)
    }
}

/// Pacote UE2 carregado em memoria.
#[derive(Debug, Clone)]
pub struct UPackage {
    pub header: PackageHeader,
    pub names: Vec<NameEntry>,
    pub imports: Vec<ImportEntry>,
    pub exports: Vec<ExportEntry>,
    raw: Vec<u8>,
}

impl UPackage {
    /// Faz o parse completo do header e das tabelas Name/Import/Export.
    pub fn parse(data: Vec<u8>) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(&data);
        let magic = r.read_u32()?;
        if magic != UPACKAGE_MAGIC {
            return Err(PackageError::InvalidMagic(magic));
        }

        let version = r.read_u16()?;
        let licensee_version = r.read_u16()?;
        let package_flags = r.read_u32()?;

        let name_count = r.read_u32()?;
        let name_offset = r.read_u32()?;
        let export_count = r.read_u32()?;
        let export_offset = r.read_u32()?;
        let import_count = r.read_u32()?;
        let import_offset = r.read_u32()?;

        let mut guid = [0u8; 16];
        guid.copy_from_slice(r.read_bytes(16)?);

        let gen_count = r.read_u32()?;
        let mut generations = Vec::with_capacity(gen_count.min(64) as usize);
        for _ in 0..gen_count {
            let g_exp = r.read_u32()?;
            let g_name = r.read_u32()?;
            generations.push(GenerationInfo {
                export_count: g_exp,
                name_count: g_name,
            });
        }

        let header = PackageHeader {
            version,
            licensee_version,
            package_flags,
            name_count,
            name_offset,
            export_count,
            export_offset,
            import_count,
            import_offset,
            guid,
            generations,
            compression: CompressionMethod::None,
        };

        // Name table
        r.seek(name_offset as usize).map_err(|_| PackageError::InvalidOffset {
            table: "NameTable",
            offset: name_offset as usize,
        })?;
        let mut names = Vec::with_capacity(name_count.min(65536) as usize);
        for _ in 0..name_count {
            let name = r.read_fstring()?;
            let flags = r.read_u32()?;
            names.push(NameEntry { name, flags });
        }

        // Import table
        r.seek(import_offset as usize).map_err(|_| PackageError::InvalidOffset {
            table: "ImportTable",
            offset: import_offset as usize,
        })?;
        let mut imports = Vec::with_capacity(import_count.min(65536) as usize);
        for _ in 0..import_count {
            let class_package_index = r.read_compact_index()?;
            let class_name_index = r.read_compact_index()?;
            let package_index = r.read_i32()?;
            let object_name_index = r.read_compact_index()?;
            imports.push(ImportEntry {
                class_package_index,
                class_name_index,
                package_index,
                object_name_index,
            });
        }

        // Export table
        r.seek(export_offset as usize).map_err(|_| PackageError::InvalidOffset {
            table: "ExportTable",
            offset: export_offset as usize,
        })?;
        let mut exports = Vec::with_capacity(export_count.min(65536) as usize);
        for _ in 0..export_count {
            let class_index = r.read_compact_index()?;
            let super_index = r.read_compact_index()?;
            let package_index = r.read_i32()?;
            let object_name_index = r.read_compact_index()?;
            let object_flags = r.read_u32()?;
            let serial_size = r.read_compact_index()?;
            let serial_offset = if serial_size > 0 {
                r.read_compact_index()?
            } else {
                0
            };
            exports.push(ExportEntry {
                class_index,
                super_index,
                package_index,
                object_name_index,
                object_flags,
                serial_size,
                serial_offset,
            });
        }

        Ok(Self {
            header,
            names,
            imports,
            exports,
            raw: data,
        })
    }

    pub fn resolve_name(&self, index: i32) -> Option<&str> {
        if index < 0 {
            return None;
        }
        self.names.get(index as usize).map(|n| n.name.as_str())
    }

    /// Resolve referencia de objeto UE2 (>0 = Export 1-based, <0 = Import 1-based, 0 = None/Class).
    pub fn resolve_object_name(&self, obj_ref: i32) -> &str {
        if obj_ref > 0 {
            if let Some(exp) = self.exports.get((obj_ref - 1) as usize) {
                return self.resolve_name(exp.object_name_index).unwrap_or("Unknown");
            }
        } else if obj_ref < 0 {
            if let Some(imp) = self.imports.get((-obj_ref - 1) as usize) {
                return self.resolve_name(imp.object_name_index).unwrap_or("Unknown");
            }
        }
        "Class"
    }

    pub fn list_objects(&self) -> Vec<ObjectSummary> {
        self.exports
            .iter()
            .enumerate()
            .map(|(index, exp)| ObjectSummary {
                index,
                name: self
                    .resolve_name(exp.object_name_index)
                    .unwrap_or("Unknown")
                    .to_string(),
                class_name: self.resolve_object_name(exp.class_index).to_string(),
                serial_size: exp.serial_size,
                serial_offset: exp.serial_offset,
            })
            .collect()
    }

    pub fn export_bytes(&self, export_index: usize) -> Result<&[u8], PackageError> {
        let exp = self
            .exports
            .get(export_index)
            .ok_or(PackageError::InvalidExportIndex(export_index))?;
        if exp.serial_size <= 0 {
            return Ok(&[]);
        }
        let start = exp.serial_offset as usize;
        let end = start.saturating_add(exp.serial_size as usize);
        if end > self.raw.len() {
            return Err(PackageError::UnexpectedEof {
                needed: end,
                available: self.raw.len(),
            });
        }
        Ok(&self.raw[start..end])
    }
}

#[cfg(test)]
pub(crate) mod test_helpers {
    pub fn write_compact_index(buf: &mut Vec<u8>, val: i32) {
        let neg = val < 0;
        let mut v = val.unsigned_abs();
        let mut b0 = (v & 0x3F) as u8;
        if neg {
            b0 |= 0x80;
        }
        v >>= 6;
        if v > 0 {
            b0 |= 0x40;
        }
        buf.push(b0);
        while v > 0 {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v > 0 {
                b |= 0x80;
            }
            buf.push(b);
        }
    }

    pub fn write_fstring(buf: &mut Vec<u8>, s: &str) {
        if s.is_empty() {
            write_compact_index(buf, 0);
            return;
        }
        let len = (s.len() + 1) as i32;
        write_compact_index(buf, len);
        buf.extend_from_slice(s.as_bytes());
        buf.push(0);
    }

    pub fn build_minimal_package(
        names: &[&str],
        imports: &[(i32, i32, i32, i32)],
        exports: &[(i32, i32, i32, i32, &[u8])],
    ) -> Vec<u8> {
        let mut buf = vec![0u8; 64]; // header placeholder + 1 generation (8 bytes)
        buf.resize(72, 0);

        // Payload first so we know serial offsets
        let mut export_offsets = Vec::new();
        for &(_, _, _, _, payload) in exports {
            let off = buf.len() as i32;
            buf.extend_from_slice(payload);
            export_offsets.push((off, payload.len() as i32));
        }

        let name_offset = buf.len() as u32;
        for name in names {
            write_fstring(&mut buf, name);
            buf.extend_from_slice(&0u32.to_le_bytes());
        }

        let import_offset = buf.len() as u32;
        for &(cp, cn, pkg, obj) in imports {
            write_compact_index(&mut buf, cp);
            write_compact_index(&mut buf, cn);
            buf.extend_from_slice(&pkg.to_le_bytes());
            write_compact_index(&mut buf, obj);
        }

        let export_offset = buf.len() as u32;
        for (i, &(cls, sup, pkg, obj, _)) in exports.iter().enumerate() {
            write_compact_index(&mut buf, cls);
            write_compact_index(&mut buf, sup);
            buf.extend_from_slice(&pkg.to_le_bytes());
            write_compact_index(&mut buf, obj);
            buf.extend_from_slice(&0u32.to_le_bytes()); // object_flags
            let (off, sz) = export_offsets[i];
            write_compact_index(&mut buf, sz);
            if sz > 0 {
                write_compact_index(&mut buf, off);
            }
        }

        // Write header at 0
        let mut hdr = Vec::with_capacity(72);
        hdr.extend_from_slice(&super::UPACKAGE_MAGIC.to_le_bytes());
        hdr.extend_from_slice(&128u16.to_le_bytes()); // version
        hdr.extend_from_slice(&28u16.to_le_bytes()); // licensee_version (Postal 2)
        hdr.extend_from_slice(&1u32.to_le_bytes()); // package_flags
        hdr.extend_from_slice(&(names.len() as u32).to_le_bytes());
        hdr.extend_from_slice(&name_offset.to_le_bytes());
        hdr.extend_from_slice(&(exports.len() as u32).to_le_bytes());
        hdr.extend_from_slice(&export_offset.to_le_bytes());
        hdr.extend_from_slice(&(imports.len() as u32).to_le_bytes());
        hdr.extend_from_slice(&import_offset.to_le_bytes());
        hdr.extend_from_slice(&[0xAAu8; 16]); // GUID
        hdr.extend_from_slice(&1u32.to_le_bytes()); // gen_count
        hdr.extend_from_slice(&(exports.len() as u32).to_le_bytes());
        hdr.extend_from_slice(&(names.len() as u32).to_le_bytes());

        buf[..72].copy_from_slice(&hdr);
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::*;
    use super::*;

    #[test]
    fn parses_header_tables_and_lists_objects() {
        let raw = build_minimal_package(
            &["None", "Core", "Engine", "Level", "MyLevel", "Texture", "WallTex"],
            &[(1, 2, 0, 3), (2, 3, -1, 5)],
            &[
                (-1, 0, 0, 4, b"LEVEL_DATA"),
                (-2, 0, 0, 6, b"TEX_DATA"),
            ],
        );

        let pkg = UPackage::parse(raw).expect("valid package");
        assert_eq!(pkg.header.version, 128);
        assert_eq!(pkg.header.licensee_version, 28);
        assert_eq!(pkg.names.len(), 7);
        assert_eq!(pkg.imports.len(), 2);
        assert_eq!(pkg.exports.len(), 2);

        let objs = pkg.list_objects();
        assert_eq!(objs[0].name, "MyLevel");
        assert_eq!(objs[0].class_name, "Level");
        assert_eq!(pkg.export_bytes(0).unwrap(), b"LEVEL_DATA");

        assert_eq!(objs[1].name, "WallTex");
        assert_eq!(objs[1].class_name, "Texture");
        assert_eq!(pkg.export_bytes(1).unwrap(), b"TEX_DATA");
    }

    #[test]
    fn rejects_invalid_magic() {
        let err = UPackage::parse(vec![0, 1, 2, 3, 4, 5, 6, 7]).unwrap_err();
        assert!(matches!(err, PackageError::InvalidMagic(_)));
    }
}
