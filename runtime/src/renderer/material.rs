//! Materiais UE2 traduzidos para o renderer WebGPU (Fase 06) — logica pura.
//!
//! O UE2 usa um grafo de materiais em arvore (`Material` -> `TexModifier` ->
//! `Texture`, `Combiner`, `Shader`, `FinalBlend`, ...). Este modulo modela
//! esse grafo, avalia as transformacoes de UV animadas (`TexPanner`,
//! `TexRotator`, `TexScaler`, `TexOscillator`) no tempo e compila o grafo
//! para um [`CompiledMaterial`] consumido pelo shader WGSL
//! (`fs_opaque` em `renderer/gpu.rs`).
//!
//! A traducao do fixed-function UE2 para WGSL e:
//!
//! * `Texture` -> amostragem do atlas de texturas (`albedo`);
//! * `Combiner` -> operacao aritmetica no fragment shader (`A*B`, `A+B`,
//!   `A-B`, `Lerp(A,B,C)`, ...);
//! * `Shader` -> difuso + especular (Blinn-Phong) + auto-iluminacao;
//! * `FinalBlend` -> modo de blend final (aditivo, alfa, ...);
//! * `ColorModifier` -> multiplicacao de cor no fragment shader;
//! * `Cubemap` -> amostragem planar do ceu (ver `renderer/sky.rs`);
//! * `ProjectorMaterial` -> projetor de decal (sangue/marca) com blend.

/// Operacao de um `Combiner` UE2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombinerOp {
    Multiply,
    Add,
    Subtract,
    Lerp,
    Max,
    Min,
    Average,
}

impl CombinerOp {
    pub fn from_ue_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "multiply" => Some(Self::Multiply),
            "add" => Some(Self::Add),
            "subtract" => Some(Self::Subtract),
            "lerp" => Some(Self::Lerp),
            "max" => Some(Self::Max),
            "min" => Some(Self::Min),
            "average" => Some(Self::Average),
            _ => None,
        }
    }

    /// Aplica a operacao a tres cores (C so e usado por `Lerp`/`Average`).
    pub fn apply(self, a: [f32; 4], b: [f32; 4], c: [f32; 4]) -> [f32; 4] {
        match self {
            Self::Multiply => [
                a[0] * b[0],
                a[1] * b[1],
                a[2] * b[2],
                a[3] * b[3],
            ],
            Self::Add => [
                (a[0] + b[0]).min(1.0),
                (a[1] + b[1]).min(1.0),
                (a[2] + b[2]).min(1.0),
                (a[3] + b[3]).min(1.0),
            ],
            Self::Subtract => [
                (a[0] - b[0]).max(0.0),
                (a[1] - b[1]).max(0.0),
                (a[2] - b[2]).max(0.0),
                (a[3] - b[3]).max(0.0),
            ],
            Self::Lerp => [
                a[0] + (b[0] - a[0]) * c[3],
                a[1] + (b[1] - a[1]) * c[3],
                a[2] + (b[2] - a[2]) * c[3],
                a[3] + (b[3] - a[3]) * c[3],
            ],
            Self::Max => [
                a[0].max(b[0]),
                a[1].max(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ],
            Self::Min => [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].min(b[2]),
                a[3].min(b[3]),
            ],
            Self::Average => [
                (a[0] + b[0]) * 0.5,
                (a[1] + b[1]) * 0.5,
                (a[2] + b[2]) * 0.5,
                (a[3] + b[3]) * 0.5,
            ],
        }
    }
}

/// Modo de blend final (equivalente ao `FinalBlend` UE2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Opaque,
    AlphaBlend,
    Additive,
    Modulate,
    AlphaModulate,
}

impl BlendMode {
    pub fn from_ue_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "opaque" => Some(Self::Opaque),
            "alphablend" => Some(Self::AlphaBlend),
            "additive" => Some(Self::Additive),
            "modulate" => Some(Self::Modulate),
            "alphamodulate" => Some(Self::AlphaModulate),
            _ => None,
        }
    }
}

/// Transformacao de UV avaliada no tempo (cadeia de `TexModifier`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UvTransform {
    /// Deslocamento (panner).
    pub offset: [f32; 2],
    /// Escala (scaler).
    pub scale: [f32; 2],
    /// Rotacao em radianos (rotator).
    pub rotation: f32,
    /// Pivo da rotacao em UV.
    pub pivot: [f32; 2],
}

impl Default for UvTransform {
    fn default() -> Self {
        Self {
            offset: [0.0, 0.0],
            scale: [1.0, 1.0],
            rotation: 0.0,
            pivot: [0.5, 0.5],
        }
    }
}

impl UvTransform {
    /// Aplica a transformacao a um UV (escala -> rotacao -> deslocamento).
    pub fn apply(self, uv: [f32; 2]) -> [f32; 2] {
        let scaled = [
            (uv[0] - self.pivot[0]) * self.scale[0] + self.pivot[0],
            (uv[1] - self.pivot[1]) * self.scale[1] + self.pivot[1],
        ];
        let (sin, cos) = self.rotation.sin_cos();
        let centered = [scaled[0] - self.pivot[0], scaled[1] - self.pivot[1]];
        let rotated = [
            centered[0] * cos - centered[1] * sin + self.pivot[0],
            centered[0] * sin + centered[1] * cos + self.pivot[1],
        ];
        [rotated[0] + self.offset[0], rotated[1] + self.offset[1]]
    }
}

/// Grafo de material UE2 (arvore).
#[derive(Debug, Clone, PartialEq)]
pub enum Material {
    /// Textura do pacote (`texture_ref` = referencia de objeto UE2).
    Texture {
        texture_ref: i32,
        uv: Option<Box<Material>>,
    },
    /// Combinacao de dois/tres materiais.
    Combiner {
        op: CombinerOp,
        a: Box<Material>,
        b: Box<Material>,
        c: Option<Box<Material>>,
    },
    /// Difuso + especular + auto-iluminacao.
    Shader {
        diffuse: Box<Material>,
        specular: Box<Material>,
        self_illum: Option<Box<Material>>,
        specular_power: f32,
    },
    /// Blend final sobre o material interno.
    FinalBlend {
        material: Box<Material>,
        blend: BlendMode,
        alpha: f32,
    },
    /// Desloca o UV com o tempo.
    TexPanner {
        material: Box<Material>,
        pan_rate: [f32; 2],
    },
    /// Rotaciona o UV com o tempo.
    TexRotator {
        material: Box<Material>,
        rotation_rate: f32,
        pivot: [f32; 2],
    },
    /// Escala o UV.
    TexScaler {
        material: Box<Material>,
        scale: [f32; 2],
    },
    /// Oscila o UV com o tempo.
    TexOscillator {
        material: Box<Material>,
        amplitude: [f32; 2],
        frequency: f32,
        phase: f32,
    },
    /// Multiplica por uma cor.
    ColorModifier {
        material: Box<Material>,
        color: [f32; 4],
    },
    /// Cubemap (ceu) — amostrado de forma planar no shader.
    Cubemap { texture_ref: i32 },
    /// Material projetor (decal de sangue/marca).
    ProjectorMaterial {
        material: Box<Material>,
        projector_ref: i32,
    },
    /// Cor constante.
    ConstantColor { color: [f32; 4] },
    /// Material constante (cor + opacidade).
    ConstantMaterial { color: [f32; 4] },
}

impl Material {
    /// Avalia a transformacao de UV da cadeia de modificadores no tempo.
    pub fn uv_transform_at(&self, time_s: f32) -> UvTransform {
        let mut t = UvTransform::default();
        self.accumulate_uv(time_s, &mut t);
        t
    }

    fn accumulate_uv(&self, time_s: f32, t: &mut UvTransform) {
        match self {
            Self::Texture { uv, .. } => {
                if let Some(inner) = uv {
                    inner.accumulate_uv(time_s, t);
                }
            }
            Self::Combiner { a, b, c, .. } => {
                a.accumulate_uv(time_s, t);
                b.accumulate_uv(time_s, t);
                if let Some(c) = c {
                    c.accumulate_uv(time_s, t);
                }
            }
            Self::Shader {
                diffuse,
                specular,
                self_illum,
                ..
            } => {
                diffuse.accumulate_uv(time_s, t);
                specular.accumulate_uv(time_s, t);
                if let Some(s) = self_illum {
                    s.accumulate_uv(time_s, t);
                }
            }
            Self::FinalBlend { material, .. }
            | Self::ColorModifier { material, .. }
            | Self::ProjectorMaterial { material, .. } => {
                material.accumulate_uv(time_s, t);
            }
            Self::TexPanner { material, pan_rate } => {
                material.accumulate_uv(time_s, t);
                t.offset[0] += pan_rate[0] * time_s;
                t.offset[1] += pan_rate[1] * time_s;
            }
            Self::TexRotator {
                material,
                rotation_rate,
                pivot,
            } => {
                material.accumulate_uv(time_s, t);
                t.rotation += rotation_rate * time_s;
                t.pivot = *pivot;
            }
            Self::TexScaler { material, scale } => {
                material.accumulate_uv(time_s, t);
                t.scale[0] *= scale[0];
                t.scale[1] *= scale[1];
            }
            Self::TexOscillator {
                material,
                amplitude,
                frequency,
                phase,
            } => {
                material.accumulate_uv(time_s, t);
                let w = frequency * time_s + phase;
                t.offset[0] += amplitude[0] * w.sin();
                t.offset[1] += amplitude[1] * w.cos();
            }
            Self::Cubemap { .. } | Self::ConstantColor { .. } | Self::ConstantMaterial { .. } => {}
        }
    }

    /// Compila o grafo para o formato consumido pelo WGSL.
    pub fn compile(&self) -> CompiledMaterial {
        let mut out = CompiledMaterial::default();
        self.compile_into(&mut out);
        // Sem textura de albedo e sem modo especial: cor constante (unlit).
        if out.albedo_ref < 0
            && matches!(out.mode, MaterialMode::Lit)
            && out.combiner_op.is_none()
        {
            out.mode = MaterialMode::Unlit;
        }
        out
    }

    fn compile_into(&self, out: &mut CompiledMaterial) {
        match self {
            Self::Texture { texture_ref, uv } => {
                if out.albedo_ref < 0 {
                    out.albedo_ref = *texture_ref;
                }
                if let Some(inner) = uv {
                    inner.compile_into(out);
                }
            }
            Self::Combiner { op, a, b, c } => {
                out.combiner_op = Some(*op);
                a.compile_into(out);
                b.compile_into(out);
                if let Some(c) = c {
                    c.compile_into(out);
                }
            }
            Self::Shader {
                diffuse,
                specular,
                self_illum,
                specular_power,
            } => {
                out.mode = MaterialMode::Specular;
                out.specular_power = *specular_power;
                diffuse.compile_into(out);
                specular.compile_into(out);
                if let Some(s) = self_illum {
                    s.compile_into(out);
                }
            }
            Self::FinalBlend {
                material,
                blend,
                alpha,
            } => {
                out.blend = *blend;
                out.opacity = *alpha;
                material.compile_into(out);
            }
            Self::TexPanner { material, .. }
            | Self::TexRotator { material, .. }
            | Self::TexScaler { material, .. }
            | Self::TexOscillator { material, .. } => {
                material.compile_into(out);
            }
            Self::ColorModifier { material, color } => {
                out.color = [
                    out.color[0] * color[0],
                    out.color[1] * color[1],
                    out.color[2] * color[2],
                    out.color[3] * color[3],
                ];
                material.compile_into(out);
            }
            Self::Cubemap { texture_ref } => {
                out.mode = MaterialMode::Cubemap;
                out.albedo_ref = *texture_ref;
            }
            Self::ProjectorMaterial {
                material,
                projector_ref,
            } => {
                out.mode = MaterialMode::Projector;
                out.projector_ref = *projector_ref;
                material.compile_into(out);
            }
            Self::ConstantColor { color } | Self::ConstantMaterial { color } => {
                out.color = *color;
            }
        }
    }
}

/// Modo de sombreamento compilado (uniform `mode` no WGSL).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialMode {
    /// Sem textura, cor constante (unlit).
    Unlit = 0,
    /// Difuso com luzes dinamicas.
    Lit = 1,
    /// Difuso + lightmap (BSP).
    Lightmapped = 2,
    /// Difuso + especular.
    Specular = 3,
    /// Aditivo (particulas, corona).
    Additive = 4,
    /// Blend de alfa.
    AlphaBlend = 5,
    /// Cubemap planar (ceu).
    Cubemap = 6,
    /// Projetor (decal).
    Projector = 7,
    /// Terreno (4 camadas em atlas, blend por altura/inclinacao).
    Terrain = 8,
}

impl MaterialMode {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Lit,
            2 => Self::Lightmapped,
            3 => Self::Specular,
            4 => Self::Additive,
            5 => Self::AlphaBlend,
            6 => Self::Cubemap,
            7 => Self::Projector,
            8 => Self::Terrain,
            _ => Self::Unlit,
        }
    }
}

/// Material compilado: pronto para os uniforms do WGSL.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledMaterial {
    pub mode: MaterialMode,
    /// Referencia da textura de albedo (`-1` = nenhuma).
    pub albedo_ref: i32,
    /// Referencia da textura de lightmap (`-1` = nenhuma).
    pub lightmap_ref: i32,
    /// Referencia da textura especular (`-1` = nenhuma).
    pub specular_ref: i32,
    /// Referencia do projetor (`-1` = nenhum).
    pub projector_ref: i32,
    /// Cor multiplicativa (RGBA).
    pub color: [f32; 4],
    pub specular_power: f32,
    pub opacity: f32,
    pub two_sided: bool,
    pub blend: BlendMode,
    /// Operacao de combiner (`None` = sem combiner).
    pub combiner_op: Option<CombinerOp>,
    /// Transformacao de UV base (a animacao e avaliada por frame).
    pub uv_base: UvTransform,
}

impl Default for CompiledMaterial {
    fn default() -> Self {
        Self {
            mode: MaterialMode::Lit,
            albedo_ref: -1,
            lightmap_ref: -1,
            specular_ref: -1,
            projector_ref: -1,
            color: [1.0, 1.0, 1.0, 1.0],
            specular_power: 32.0,
            opacity: 1.0,
            two_sided: false,
            blend: BlendMode::Opaque,
            combiner_op: None,
            uv_base: UvTransform::default(),
        }
    }
}

impl CompiledMaterial {
    /// Material de albedo texturizado simples (malhas estaticas).
    pub fn textured(texture_ref: i32) -> Self {
        Self {
            mode: MaterialMode::Lit,
            albedo_ref: texture_ref,
            ..Self::default()
        }
    }

    /// Material de superficie BSP com lightmap.
    pub fn lightmapped(albedo_ref: i32, lightmap_ref: i32) -> Self {
        Self {
            mode: MaterialMode::Lightmapped,
            albedo_ref,
            lightmap_ref,
            ..Self::default()
        }
    }

    /// Material aditivo (particulas, corona, brilhos).
    pub fn additive(texture_ref: i32, color: [f32; 4]) -> Self {
        Self {
            mode: MaterialMode::Additive,
            albedo_ref: texture_ref,
            color,
            blend: BlendMode::Additive,
            ..Self::default()
        }
    }

    /// Material de blend de alfa (decals, vidro, sangue).
    pub fn alpha_blend(texture_ref: i32, color: [f32; 4]) -> Self {
        Self {
            mode: MaterialMode::AlphaBlend,
            albedo_ref: texture_ref,
            color,
            blend: BlendMode::AlphaBlend,
            ..Self::default()
        }
    }

    /// Material de terreno (4 camadas num atlas).
    pub fn terrain(atlas_ref: i32) -> Self {
        Self {
            mode: MaterialMode::Terrain,
            albedo_ref: atlas_ref,
            ..Self::default()
        }
    }

    /// `true` se o item e transparente (ordem de desenho separada).
    pub fn is_transparent(&self) -> bool {
        matches!(
            self.mode,
            MaterialMode::Additive | MaterialMode::AlphaBlend | MaterialMode::Projector
        ) || self.blend != BlendMode::Opaque
            || self.opacity < 0.999
    }
}

/// Tamanho (em floats) dos uniforms de material no WGSL.
///
/// Layout:
/// * `0..4`   = cor (RGBA)
/// * `4`      = modo / `5` = blend / `6` = opacidade / `7` = especular_power
/// * `8..12`  = offset UV + escala UV (x, y)
/// * `12`     = rotacao UV / `13` = two_sided / `14` = has_albedo / `15` = has_lightmap
/// * `16..20` = pivo UV + (reservado)
/// * `20`     = combiner_op (`-1` = nenhum) / `21..24` = (reservado)
/// * `24..28` = altura base do terreno / `28..32` = (reservado)
pub const MATERIAL_UNIFORM_FLOATS: usize = 32;

/// Gera os uniforms de material para upload.
pub fn material_uniforms(m: &CompiledMaterial, uv: UvTransform) -> [f32; MATERIAL_UNIFORM_FLOATS] {
    let mut out = [0.0f32; MATERIAL_UNIFORM_FLOATS];
    out[0..4].copy_from_slice(&m.color);
    out[4] = m.mode as u32 as f32;
    out[5] = match m.blend {
        BlendMode::Opaque => 0.0,
        BlendMode::AlphaBlend => 1.0,
        BlendMode::Additive => 2.0,
        BlendMode::Modulate => 3.0,
        BlendMode::AlphaModulate => 4.0,
    };
    out[6] = m.opacity;
    out[7] = m.specular_power;
    out[8] = uv.offset[0];
    out[9] = uv.offset[1];
    out[10] = uv.scale[0];
    out[11] = uv.scale[1];
    out[12] = uv.rotation;
    out[13] = if m.two_sided { 1.0 } else { 0.0 };
    out[14] = if m.albedo_ref >= 0 { 1.0 } else { 0.0 };
    out[15] = if m.lightmap_ref >= 0 { 1.0 } else { 0.0 };
    out[16] = uv.pivot[0];
    out[17] = uv.pivot[1];
    out[20] = match m.combiner_op {
        None => -1.0,
        Some(CombinerOp::Multiply) => 0.0,
        Some(CombinerOp::Add) => 1.0,
        Some(CombinerOp::Subtract) => 2.0,
        Some(CombinerOp::Lerp) => 3.0,
        Some(CombinerOp::Max) => 4.0,
        Some(CombinerOp::Min) => 5.0,
        Some(CombinerOp::Average) => 6.0,
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combiner_ops_from_names() {
        assert_eq!(CombinerOp::from_ue_name("Multiply"), Some(CombinerOp::Multiply));
        assert_eq!(CombinerOp::from_ue_name("lerp"), Some(CombinerOp::Lerp));
        assert_eq!(CombinerOp::from_ue_name("unknown"), None);
        assert_eq!(BlendMode::from_ue_name("Additive"), Some(BlendMode::Additive));
        assert_eq!(BlendMode::from_ue_name("AlphaBlend"), Some(BlendMode::AlphaBlend));
    }

    #[test]
    fn combiner_apply_multiply_add_lerp() {
        let a = [0.5, 0.5, 0.5, 1.0];
        let b = [0.5, 0.25, 1.0, 0.5];
        assert_eq!(CombinerOp::Multiply.apply(a, b, a), [0.25, 0.125, 0.5, 0.5]);
        assert_eq!(CombinerOp::Add.apply(a, b, a), [1.0, 0.75, 1.0, 1.0]);
        // Lerp usa o alfa de C como fator.
        let c = [0.0, 0.0, 0.0, 0.5];
        assert_eq!(CombinerOp::Lerp.apply(a, b, c), [0.5, 0.375, 0.75, 0.75]);
    }

    #[test]
    fn uv_panner_accumulates_with_time() {
        let m = Material::TexPanner {
            material: Box::new(Material::Texture {
                texture_ref: 5,
                uv: None,
            }),
            pan_rate: [0.1, -0.2],
        };
        let t = m.uv_transform_at(10.0);
        assert!((t.offset[0] - 1.0).abs() < 1e-6);
        assert!((t.offset[1] + 2.0).abs() < 1e-6);
        // UV aplicado: desloca.
        let uv = t.apply([0.0, 0.0]);
        assert!((uv[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn uv_rotator_and_scaler_compose() {
        let m = Material::TexRotator {
            material: Box::new(Material::TexScaler {
                material: Box::new(Material::Texture {
                    texture_ref: 1,
                    uv: None,
                }),
                scale: [2.0, 2.0],
            }),
            rotation_rate: 0.0,
            pivot: [0.5, 0.5],
        };
        let t = m.uv_transform_at(0.0);
        assert_eq!(t.scale, [2.0, 2.0]);
        // Centro do pivo nao se move com escala.
        let center = t.apply([0.5, 0.5]);
        assert!((center[0] - 0.5).abs() < 1e-6 && (center[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn uv_oscillator_uses_sin_cos() {
        let m = Material::TexOscillator {
            material: Box::new(Material::ConstantColor {
                color: [1.0, 1.0, 1.0, 1.0],
            }),
            amplitude: [0.5, 0.25],
            frequency: 1.0,
            phase: 0.0,
        };
        // t=0: sin(0)=0, cos(0)=1 => offset (0, 0.25).
        let t = m.uv_transform_at(0.0);
        assert!(t.offset[0].abs() < 1e-6);
        assert!((t.offset[1] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn compile_texture_and_color_modifier() {
        let m = Material::ColorModifier {
            material: Box::new(Material::Texture {
                texture_ref: 42,
                uv: None,
            }),
            color: [0.5, 0.5, 0.5, 1.0],
        };
        let c = m.compile();
        assert_eq!(c.albedo_ref, 42);
        assert_eq!(c.color, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(c.mode, MaterialMode::Lit);
    }

    #[test]
    fn compile_shader_sets_specular_mode() {
        let m = Material::Shader {
            diffuse: Box::new(Material::Texture {
                texture_ref: 1,
                uv: None,
            }),
            specular: Box::new(Material::Texture {
                texture_ref: 2,
                uv: None,
            }),
            self_illum: None,
            specular_power: 64.0,
        };
        let c = m.compile();
        assert_eq!(c.mode, MaterialMode::Specular);
        assert_eq!(c.specular_power, 64.0);
    }

    #[test]
    fn compile_final_blend_sets_blend() {
        let m = Material::FinalBlend {
            material: Box::new(Material::ConstantColor {
                color: [1.0, 0.0, 0.0, 1.0],
            }),
            blend: BlendMode::Additive,
            alpha: 0.5,
        };
        let c = m.compile();
        assert_eq!(c.blend, BlendMode::Additive);
        assert!((c.opacity - 0.5).abs() < 1e-6);
        assert!(c.is_transparent());
    }

    #[test]
    fn compile_cubemap_and_projector() {
        let cube = Material::Cubemap { texture_ref: 7 }.compile();
        assert_eq!(cube.mode, MaterialMode::Cubemap);
        let proj = Material::ProjectorMaterial {
            material: Box::new(Material::Texture {
                texture_ref: 3,
                uv: None,
            }),
            projector_ref: 9,
        }
        .compile();
        assert_eq!(proj.mode, MaterialMode::Projector);
        assert_eq!(proj.projector_ref, 9);
    }

    #[test]
    fn material_uniforms_layout() {
        let m = CompiledMaterial::textured(5);
        let u = material_uniforms(&m, UvTransform::default());
        assert_eq!(u.len(), MATERIAL_UNIFORM_FLOATS);
        assert_eq!(&u[0..4], &[1.0, 1.0, 1.0, 1.0]);
        assert!((u[4] - 1.0).abs() < 1e-6); // Lit
        assert!((u[14] - 1.0).abs() < 1e-6); // has_albedo
        assert!((u[15]).abs() < 1e-6); // sem lightmap
        assert!((u[20] + 1.0).abs() < 1e-6); // sem combiner
    }

    #[test]
    fn transparency_classification() {
        assert!(!CompiledMaterial::textured(1).is_transparent());
        assert!(CompiledMaterial::additive(1, [1.0, 1.0, 1.0, 1.0]).is_transparent());
        assert!(CompiledMaterial::alpha_blend(1, [1.0, 1.0, 1.0, 0.5]).is_transparent());
        let mut semi = CompiledMaterial::textured(1);
        semi.opacity = 0.5;
        assert!(semi.is_transparent());
    }

    #[test]
    fn mode_from_u32_roundtrip() {
        for mode in [
            MaterialMode::Unlit,
            MaterialMode::Lit,
            MaterialMode::Lightmapped,
            MaterialMode::Specular,
            MaterialMode::Additive,
            MaterialMode::AlphaBlend,
            MaterialMode::Cubemap,
            MaterialMode::Projector,
            MaterialMode::Terrain,
        ] {
            assert_eq!(MaterialMode::from_u32(mode as u32), mode);
        }
        assert_eq!(MaterialMode::from_u32(99), MaterialMode::Unlit);
    }
}
