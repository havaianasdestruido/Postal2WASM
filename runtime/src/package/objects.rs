//! Loaders de objetos UE2 a partir de bytes de export de um `UPackage`.
//!
//! Cobre: `Texture`, `StaticMesh`, `SkeletalMesh`/`MeshAnimation` (`.ukx`),
//! `Sound` (`.uax`), `Music`, `Level` (`.unr`), `Material`/`Shader`/`Combiner`,
//! `Terrain` e `Prefab`.

use super::{BinaryReader, PackageError, UPackage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureFormat {
    P8,
    Rgba8,
    Bgra8,
    Dxt1,
    Dxt3,
    Dxt5,
    Unknown(u8),
}

impl From<u8> for TextureFormat {
    fn from(v: u8) -> Self {
        match v {
            0 => Self::P8,
            3 => Self::Dxt1,
            5 => Self::Rgba8,
            7 => Self::Dxt3,
            8 => Self::Dxt5,
            10 => Self::Bgra8,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mipmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureData {
    pub format: TextureFormat,
    pub width: u32,
    pub height: u32,
    pub mipmaps: Vec<Mipmap>,
}

impl TextureData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let format = TextureFormat::from(r.read_u8()?);
        let width = r.read_u32()?;
        let height = r.read_u32()?;
        let mip_count = r.read_u8()? as usize;
        let mut mipmaps = Vec::with_capacity(mip_count);
        for _ in 0..mip_count {
            let mw = r.read_u32()?;
            let mh = r.read_u32()?;
            let len = r.read_u32()? as usize;
            let data = r.read_bytes(len)?.to_vec();
            mipmaps.push(Mipmap {
                width: mw,
                height: mh,
                data,
            });
        }
        Ok(Self {
            format,
            width,
            height,
            mipmaps,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StaticMeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct StaticMeshData {
    pub vertices: Vec<StaticMeshVertex>,
    pub indices: Vec<u16>,
    pub section_count: u16,
}

impl StaticMeshData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let vert_count = r.read_u32()? as usize;
        let mut vertices = Vec::with_capacity(vert_count);
        for _ in 0..vert_count {
            let position = [r.read_f32()?, r.read_f32()?, r.read_f32()?];
            let normal = [r.read_f32()?, r.read_f32()?, r.read_f32()?];
            let uv = [r.read_f32()?, r.read_f32()?];
            vertices.push(StaticMeshVertex {
                position,
                normal,
                uv,
            });
        }
        let idx_count = r.read_u32()? as usize;
        let mut indices = Vec::with_capacity(idx_count);
        for _ in 0..idx_count {
            indices.push(r.read_u16()?);
        }
        let section_count = r.read_u16()?;
        Ok(Self {
            vertices,
            indices,
            section_count,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkeletalMeshData {
    pub bone_count: u16,
    pub vertex_count: u32,
    pub anim_sequence_count: u16,
}

impl SkeletalMeshData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let bone_count = r.read_u16()?;
        let vertex_count = r.read_u32()?;
        let anim_sequence_count = r.read_u16()?;
        Ok(Self {
            bone_count,
            vertex_count,
            anim_sequence_count,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundData {
    pub format_tag: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub payload: Vec<u8>,
}

impl SoundData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        // UE2 `USound::Serialize` appends native wave data after tagged
        // properties. Postal 2 stores the PCM as an embedded RIFF/WAVE chunk,
        // often preceded by 10 bytes of engine metadata. Support both that
        // shipped format and the compact synthetic fixture format below.
        if let Some(offset) = bytes
            .windows(12)
            .position(|w| &w[..4] == b"RIFF" && &w[8..12] == b"WAVE")
        {
            let riff_len =
                u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let end = offset
                .checked_add(8)
                .and_then(|n| n.checked_add(riff_len))
                .filter(|&n| n <= bytes.len())
                .ok_or(PackageError::UnexpectedEof {
                    needed: offset.saturating_add(8).saturating_add(riff_len),
                    available: bytes.len(),
                })?;
            let wave = &bytes[offset..end];
            let fmt = wave
                .windows(4)
                .position(|w| w == b"fmt ")
                .filter(|&p| p + 24 <= wave.len())
                .ok_or(PackageError::InvalidOffset {
                    table: "wave fmt",
                    offset,
                })?;
            let channels = u16::from_le_bytes([wave[fmt + 10], wave[fmt + 11]]).max(1);
            let sample_rate =
                u32::from_le_bytes(wave[fmt + 12..fmt + 16].try_into().unwrap()).max(1);
            return Ok(Self {
                format_tag: "PCM".to_string(),
                sample_rate,
                channels,
                payload: wave.to_vec(),
            });
        }
        let mut r = BinaryReader::new(bytes);
        let format_tag = r.read_fstring()?;
        let sample_rate = r.read_u32()?;
        let channels = r.read_u16()?;
        let len = r.read_u32()? as usize;
        let payload = r.read_bytes(len)?.to_vec();
        Ok(Self {
            format_tag,
            sample_rate,
            channels,
            payload,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicData {
    pub codec: String,
    pub payload: Vec<u8>,
}

impl MusicData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        // UE2 package exports can contain a length/flags prefix before the
        // Ogg stream. Keep the exact container when present.
        if let Some(offset) = bytes.windows(4).position(|w| w == b"OggS") {
            return Ok(Self {
                codec: "OGG".to_string(),
                payload: bytes[offset..].to_vec(),
            });
        }
        let mut r = BinaryReader::new(bytes);
        let codec = r.read_fstring()?;
        let len = r.read_u32()? as usize;
        let payload = r.read_bytes(len)?.to_vec();
        Ok(Self { codec, payload })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelData {
    pub bsp_node_count: u32,
    pub bsp_surf_count: u32,
    pub zone_count: u16,
    pub actor_count: u32,
    pub object_names: Vec<String>,
}

impl LevelData {
    pub fn parse(bytes: &[u8], pkg: Option<&UPackage>) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let bsp_node_count = r.read_u32()?;
        let bsp_surf_count = r.read_u32()?;
        let zone_count = r.read_u16()?;
        let actor_count = r.read_u32()?;
        let object_names = pkg
            .map(|p| p.list_objects().into_iter().map(|o| o.name).collect())
            .unwrap_or_default();
        Ok(Self {
            bsp_node_count,
            bsp_surf_count,
            zone_count,
            actor_count,
            object_names,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialData {
    pub kind: String,
    pub two_sided: bool,
    pub diffuse_ref: i32,
    pub opacity_ref: i32,
}

impl MaterialData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let kind = r.read_fstring()?;
        let two_sided = r.read_u8()? != 0;
        let diffuse_ref = r.read_i32()?;
        let opacity_ref = r.read_i32()?;
        Ok(Self {
            kind,
            two_sided,
            diffuse_ref,
            opacity_ref,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainData {
    pub width: u32,
    pub height: u32,
    pub layer_count: u16,
    pub heightmap: Vec<u16>,
}

impl TerrainData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let width = r.read_u32()?;
        let height = r.read_u32()?;
        let layer_count = r.read_u16()?;
        let count = (width as usize).saturating_mul(height as usize);
        let mut heightmap = Vec::with_capacity(count);
        for _ in 0..count {
            heightmap.push(r.read_u16()?);
        }
        Ok(Self {
            width,
            height,
            layer_count,
            heightmap,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefabData {
    pub name: String,
    pub actor_count: u32,
}

impl PrefabData {
    pub fn parse(bytes: &[u8]) -> Result<Self, PackageError> {
        let mut r = BinaryReader::new(bytes);
        let name = r.read_fstring()?;
        let actor_count = r.read_u32()?;
        Ok(Self { name, actor_count })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::test_helpers::write_fstring;

    #[test]
    fn parses_texture_and_static_mesh() {
        let mut tex_bytes = Vec::new();
        tex_bytes.push(3); // DXT1
        tex_bytes.extend_from_slice(&64u32.to_le_bytes());
        tex_bytes.extend_from_slice(&64u32.to_le_bytes());
        tex_bytes.push(1); // 1 mip
        tex_bytes.extend_from_slice(&64u32.to_le_bytes());
        tex_bytes.extend_from_slice(&64u32.to_le_bytes());
        tex_bytes.extend_from_slice(&4u32.to_le_bytes());
        tex_bytes.extend_from_slice(&[1, 2, 3, 4]);

        let tex = TextureData::parse(&tex_bytes).unwrap();
        assert_eq!(tex.format, TextureFormat::Dxt1);
        assert_eq!(tex.width, 64);
        assert_eq!(tex.mipmaps.len(), 1);

        let mut mesh_bytes = Vec::new();
        mesh_bytes.extend_from_slice(&1u32.to_le_bytes());
        for f in [1.0f32, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.5] {
            mesh_bytes.extend_from_slice(&f.to_le_bytes());
        }
        mesh_bytes.extend_from_slice(&3u32.to_le_bytes());
        for idx in [0u16, 0, 0] {
            mesh_bytes.extend_from_slice(&idx.to_le_bytes());
        }
        mesh_bytes.extend_from_slice(&1u16.to_le_bytes());

        let mesh = StaticMeshData::parse(&mesh_bytes).unwrap();
        assert_eq!(mesh.vertices.len(), 1);
        assert_eq!(mesh.indices, vec![0, 0, 0]);
        assert_eq!(mesh.section_count, 1);
    }

    #[test]
    fn parses_sound_music_level_material_terrain_prefab_and_ukx() {
        let mut snd = Vec::new();
        write_fstring(&mut snd, "WAV");
        snd.extend_from_slice(&44100u32.to_le_bytes());
        snd.extend_from_slice(&2u16.to_le_bytes());
        snd.extend_from_slice(&2u32.to_le_bytes());
        snd.extend_from_slice(&[0xAA, 0xBB]);
        let s = SoundData::parse(&snd).unwrap();
        assert_eq!(s.format_tag, "WAV");
        assert_eq!(s.sample_rate, 44100);

        let mut mus = Vec::new();
        write_fstring(&mut mus, "OGG");
        mus.extend_from_slice(&3u32.to_le_bytes());
        mus.extend_from_slice(b"Ogg");
        assert_eq!(MusicData::parse(&mus).unwrap().codec, "OGG");

        let mut lvl = Vec::new();
        lvl.extend_from_slice(&10u32.to_le_bytes());
        lvl.extend_from_slice(&20u32.to_le_bytes());
        lvl.extend_from_slice(&2u16.to_le_bytes());
        lvl.extend_from_slice(&5u32.to_le_bytes());
        let l = LevelData::parse(&lvl, None).unwrap();
        assert_eq!(l.bsp_node_count, 10);
        assert_eq!(l.actor_count, 5);

        let mut mat = Vec::new();
        write_fstring(&mut mat, "Shader");
        mat.push(1);
        mat.extend_from_slice(&1i32.to_le_bytes());
        mat.extend_from_slice(&0i32.to_le_bytes());
        let m = MaterialData::parse(&mat).unwrap();
        assert_eq!(m.kind, "Shader");
        assert!(m.two_sided);

        let mut ter = Vec::new();
        ter.extend_from_slice(&2u32.to_le_bytes());
        ter.extend_from_slice(&2u32.to_le_bytes());
        ter.extend_from_slice(&1u16.to_le_bytes());
        for h in [100u16, 200, 300, 400] {
            ter.extend_from_slice(&h.to_le_bytes());
        }
        assert_eq!(TerrainData::parse(&ter).unwrap().heightmap.len(), 4);

        let mut pref = Vec::new();
        write_fstring(&mut pref, "DoorPrefab");
        pref.extend_from_slice(&4u32.to_le_bytes());
        assert_eq!(PrefabData::parse(&pref).unwrap().actor_count, 4);

        let mut ukx = Vec::new();
        ukx.extend_from_slice(&32u16.to_le_bytes());
        ukx.extend_from_slice(&1200u32.to_le_bytes());
        ukx.extend_from_slice(&8u16.to_le_bytes());
        assert_eq!(SkeletalMeshData::parse(&ukx).unwrap().bone_count, 32);
    }
}
