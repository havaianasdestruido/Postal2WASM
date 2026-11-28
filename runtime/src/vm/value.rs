//! Valores em tempo de execucao da VM de UnrealScript (`UValue`, `ObjectId`, matematica UE2 e texto de propriedades).

use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::fmt;

/// Identificador de instancia `UObject` no heap (`0` = `None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ObjectId(pub u32);

impl ObjectId {
    pub const NONE: Self = Self(0);

    #[inline]
    pub fn is_none(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub fn is_some(self) -> bool {
        self.0 != 0
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 == 0 {
            write!(f, "None")
        } else {
            write!(f, "Object#{}", self.0)
        }
    }
}

/// Valor dinamico do modelo de objetos e da pilha de bytecode UnrealScript.
#[derive(Debug, Clone)]
pub enum UValue {
    None,
    Bool(bool),
    Byte(u8),
    Int(i32),
    Float(f32),
    String(String),
    Name(String),
    Object(ObjectId),
    Class(String),
    AssetRef {
        class_name: String,
        path: String,
    },
    Vector(f32, f32, f32),
    Rotator(i32, i32, i32),
    Color(u8, u8, u8, u8),
    Struct {
        type_name: String,
        fields: BTreeMap<String, UValue>,
    },
    Array(Vec<UValue>),
    Delegate {
        object: ObjectId,
        func: String,
    },
}

impl Default for UValue {
    fn default() -> Self {
        Self::None
    }
}

impl PartialEq for UValue {
    fn eq(&self, other: &Self) -> bool {
        self.ue_eq(other)
    }
}

impl UValue {
    pub fn zero_vector() -> Self {
        Self::Vector(0.0, 0.0, 0.0)
    }

    pub fn zero_rotator() -> Self {
        Self::Rotator(0, 0, 0)
    }

    pub fn is_none_like(&self) -> bool {
        match self {
            Self::None => true,
            Self::Object(id) => id.is_none(),
            Self::Class(c) => c.is_empty() || c.eq_ignore_ascii_case("none"),
            Self::Name(n) => n.is_empty() || n.eq_ignore_ascii_case("none"),
            Self::Delegate { object, func } => object.is_none() && func.is_empty(),
            _ => false,
        }
    }

    /// Igualdade semantica do UnrealScript (`==`).
    pub fn ue_eq(&self, other: &Self) -> bool {
        if self.is_none_like() && other.is_none_like() {
            return true;
        }
        match (self, other) {
            (Self::None, Self::Bool(b)) | (Self::Bool(b), Self::None) => !*b,
            (Self::None, Self::Byte(b)) | (Self::Byte(b), Self::None) => *b == 0,
            (Self::None, Self::Int(i)) | (Self::Int(i), Self::None) => *i == 0,
            (Self::None, Self::Float(f)) | (Self::Float(f), Self::None) => *f == 0.0,
            (Self::None, Self::String(s)) | (Self::String(s), Self::None) => s.is_empty(),
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Byte(a), Self::Byte(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Byte(a), Self::Int(b)) => (*a as i32) == *b,
            (Self::Int(a), Self::Byte(b)) => *a == (*b as i32),
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::Int(a), Self::Float(b)) => (*a as f32) == *b,
            (Self::Float(a), Self::Int(b)) => *a == (*b as f32),
            (Self::Byte(a), Self::Float(b)) => (*a as f32) == *b,
            (Self::Float(a), Self::Byte(b)) => *a == (*b as f32),
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Name(a), Self::Name(b)) => {
                let an = if a.eq_ignore_ascii_case("none") { "" } else { a.as_str() };
                let bn = if b.eq_ignore_ascii_case("none") { "" } else { b.as_str() };
                an.eq_ignore_ascii_case(bn)
            }
            (Self::Name(a), Self::String(b)) | (Self::String(b), Self::Name(a)) => {
                a.eq_ignore_ascii_case(b)
            }
            (Self::Object(a), Self::Object(b)) => a == b,
            (Self::Class(a), Self::Class(b)) => {
                short_class_name(a).eq_ignore_ascii_case(short_class_name(b))
            }
            (
                Self::AssetRef { path: a, .. },
                Self::AssetRef { path: b, .. },
            ) => a.eq_ignore_ascii_case(b),
            (Self::Vector(ax, ay, az), Self::Vector(bx, by, bz)) => {
                (ax - bx).abs() <= 1e-4 && (ay - by).abs() <= 1e-4 && (az - bz).abs() <= 1e-4
            }
            (Self::Rotator(ap, ay, ar), Self::Rotator(bp, by, br)) => {
                ap == bp && ay == by && ar == br
            }
            (Self::Color(ar, ag, ab, aa), Self::Color(br, bg, bb, ba)) => {
                ar == br && ag == bg && ab == bb && aa == ba
            }
            (Self::Struct { fields: af, .. }, Self::Struct { fields: bf, .. }) => af == bf,
            (Self::Array(a), Self::Array(b)) => a == b,
            (
                Self::Delegate {
                    object: oa,
                    func: fa,
                },
                Self::Delegate {
                    object: ob,
                    func: fb,
                },
            ) => oa == ob && fa.eq_ignore_ascii_case(fb),
            _ => false,
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Self::None => false,
            Self::Bool(b) => *b,
            Self::Byte(b) => *b != 0,
            Self::Int(i) => *i != 0,
            Self::Float(f) => *f != 0.0,
            Self::String(s) => {
                let t = s.trim();
                t.eq_ignore_ascii_case("true")
                    || t == "1"
                    || t.parse::<i32>().map(|n| n != 0).unwrap_or(false)
            }
            Self::Name(n) => !n.is_empty() && !n.eq_ignore_ascii_case("none"),
            Self::Object(id) => id.is_some(),
            Self::Class(c) => !c.is_empty() && !c.eq_ignore_ascii_case("none"),
            Self::AssetRef { path, .. } => !path.is_empty(),
            Self::Vector(x, y, z) => *x != 0.0 || *y != 0.0 || *z != 0.0,
            Self::Rotator(p, y, r) => *p != 0 || *y != 0 || *r != 0,
            Self::Color(r, g, b, a) => *r != 0 || *g != 0 || *b != 0 || *a != 0,
            Self::Struct { fields, .. } => !fields.is_empty(),
            Self::Array(v) => !v.is_empty(),
            Self::Delegate { object, func } => object.is_some() || !func.is_empty(),
        }
    }

    pub fn as_int(&self) -> i32 {
        match self {
            Self::None => 0,
            Self::Bool(b) => i32::from(*b),
            Self::Byte(b) => *b as i32,
            Self::Int(i) => *i,
            Self::Float(f) => *f as i32,
            Self::String(s) => {
                let t = s.trim();
                if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                    i32::from_str_radix(hex, 16).unwrap_or(0)
                } else if let Ok(v) = t.parse::<i32>() {
                    v
                } else if let Ok(f) = t.parse::<f32>() {
                    f as i32
                } else {
                    0
                }
            }
            Self::Object(id) => id.0 as i32,
            _ => 0,
        }
    }

    pub fn as_byte(&self) -> u8 {
        (self.as_int() & 0xFF) as u8
    }

    pub fn as_float(&self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Bool(b) => if *b { 1.0 } else { 0.0 },
            Self::Byte(b) => *b as f32,
            Self::Int(i) => *i as f32,
            Self::Float(f) => *f,
            Self::String(s) => s.trim().parse::<f32>().unwrap_or(0.0),
            _ => 0.0,
        }
    }

    pub fn as_string(&self) -> String {
        match self {
            Self::None => "None".to_string(),
            Self::Bool(b) => if *b { "True" } else { "False" }.to_string(),
            Self::Byte(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
            Self::Float(f) => format_ue_float(*f),
            Self::String(s) => s.clone(),
            Self::Name(n) => {
                if n.is_empty() {
                    "None".to_string()
                } else {
                    n.clone()
                }
            }
            Self::Object(id) => {
                if id.is_none() {
                    "None".to_string()
                } else {
                    format!("Object{}", id.0)
                }
            }
            Self::Class(c) => {
                if c.is_empty() {
                    "None".to_string()
                } else {
                    c.clone()
                }
            }
            Self::AssetRef { path, .. } => path.clone(),
            Self::Vector(x, y, z) => {
                format!("{:.2},{:.2},{:.2}", x, y, z)
            }
            Self::Rotator(p, y, r) => format!("{},{},{}", p, y, r),
            Self::Color(r, g, b, a) => format!("(R={r},G={g},B={b},A={a})"),
            Self::Struct { fields, .. } => format_struct_fields(fields),
            Self::Array(items) => format!("[{}]", items.len()),
            Self::Delegate { object, func } => format!("{}:{}", object.0, func),
        }
    }

    pub fn as_name(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Name(n) => {
                if n.eq_ignore_ascii_case("none") {
                    String::new()
                } else {
                    n.clone()
                }
            }
            Self::String(s) => {
                if s.eq_ignore_ascii_case("none") {
                    String::new()
                } else {
                    s.clone()
                }
            }
            Self::Class(c) => short_class_name(c).to_string(),
            other => other.as_string(),
        }
    }

    pub fn as_vector(&self) -> (f32, f32, f32) {
        match self {
            Self::Vector(x, y, z) => (*x, *y, *z),
            Self::Rotator(p, y, r) => rotator_to_vector(*p, *y, *r),
            Self::Struct { fields, .. } => (
                fields.get("x").map(Self::as_float).unwrap_or(0.0),
                fields.get("y").map(Self::as_float).unwrap_or(0.0),
                fields.get("z").map(Self::as_float).unwrap_or(0.0),
            ),
            Self::String(s) => parse_csv_vector(s),
            _ => (0.0, 0.0, 0.0),
        }
    }

    pub fn as_rotator(&self) -> (i32, i32, i32) {
        match self {
            Self::Rotator(p, y, r) => (*p, *y, *r),
            Self::Vector(x, y, z) => vector_to_rotator(*x, *y, *z),
            Self::Struct { fields, .. } => (
                fields.get("pitch").map(Self::as_int).unwrap_or(0),
                fields.get("yaw").map(Self::as_int).unwrap_or(0),
                fields.get("roll").map(Self::as_int).unwrap_or(0),
            ),
            Self::String(s) => parse_csv_rotator(s),
            _ => (0, 0, 0),
        }
    }

    pub fn as_color(&self) -> (u8, u8, u8, u8) {
        match self {
            Self::Color(r, g, b, a) => (*r, *g, *b, *a),
            Self::Struct { fields, .. } => (
                fields.get("r").map(Self::as_byte).unwrap_or(0),
                fields.get("g").map(Self::as_byte).unwrap_or(0),
                fields.get("b").map(Self::as_byte).unwrap_or(0),
                fields.get("a").map(Self::as_byte).unwrap_or(0),
            ),
            _ => (0, 0, 0, 0),
        }
    }

    pub fn as_object_id(&self) -> ObjectId {
        match self {
            Self::Object(id) => *id,
            _ => ObjectId::NONE,
        }
    }

    #[inline]
    pub fn as_object(&self) -> ObjectId {
        self.as_object_id()
    }

    pub fn as_class_name(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Class(c) => {
                if c.eq_ignore_ascii_case("none") {
                    String::new()
                } else {
                    c.clone()
                }
            }
            Self::Name(n) => {
                if n.eq_ignore_ascii_case("none") {
                    String::new()
                } else {
                    n.clone()
                }
            }
            Self::String(s) => {
                let t = s.trim();
                if t.is_empty() || t.eq_ignore_ascii_case("none") {
                    return String::new();
                }
                if let Some(q1) = t.find('\'') {
                    let prefix = t[..q1].trim();
                    if prefix.eq_ignore_ascii_case("class") {
                        let rest = &t[q1 + 1..];
                        return rest.trim_end_matches('\'').trim().to_string();
                    }
                }
                t.to_string()
            }
            _ => String::new(),
        }
    }

    /// Exporta para texto no formato UE2 (`GetPropertyText` / `SaveConfig`).
    pub fn to_property_text(&self) -> String {
        match self {
            Self::None => "None".to_string(),
            Self::Bool(b) => if *b { "True" } else { "False" }.to_string(),
            Self::Byte(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
            Self::Float(f) => format_ue_float(*f),
            Self::String(s) => s.clone(),
            Self::Name(n) => {
                if n.is_empty() {
                    "None".to_string()
                } else {
                    n.clone()
                }
            }
            Self::Object(id) => {
                if id.is_none() {
                    "None".to_string()
                } else {
                    format!("Object#{}", id.0)
                }
            }
            Self::Class(c) => {
                if c.is_empty() {
                    "None".to_string()
                } else {
                    format!("Class'{c}'")
                }
            }
            Self::AssetRef { class_name, path } => format!("{class_name}'{path}'"),
            Self::Vector(x, y, z) => {
                format!(
                    "(X={},Y={},Z={})",
                    format_ue_float(*x),
                    format_ue_float(*y),
                    format_ue_float(*z)
                )
            }
            Self::Rotator(p, y, r) => format!("(Pitch={p},Yaw={y},Roll={r})"),
            Self::Color(r, g, b, a) => format!("(R={r},G={g},B={b},A={a})"),
            Self::Struct { fields, .. } => format_struct_fields(fields),
            Self::Array(items) => {
                let inner: Vec<String> = items.iter().map(Self::to_property_text).collect();
                format!("({})", inner.join(","))
            }
            Self::Delegate { func, .. } => func.clone(),
        }
    }
}

pub fn short_class_name(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

pub fn format_ue_float(v: f32) -> String {
    if v == 0.0 {
        return "0.000000".to_string();
    }
    let s = format!("{v:.6}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_struct_fields(fields: &BTreeMap<String, UValue>) -> String {
    let parts: Vec<String> = fields
        .iter()
        .map(|(k, v)| {
            let val = match v {
                UValue::String(s) => format!("\"{}\"", s.replace('"', "\\\"")),
                other => other.to_property_text(),
            };
            format!("{k}={val}")
        })
        .collect();
    format!("({})", parts.join(","))
}

fn parse_csv_vector(s: &str) -> (f32, f32, f32) {
    if s.trim_start().starts_with('(') {
        if let UValue::Struct { fields, .. } = parse_property_literal(s) {
            return (
                fields.get("x").map(UValue::as_float).unwrap_or(0.0),
                fields.get("y").map(UValue::as_float).unwrap_or(0.0),
                fields.get("z").map(UValue::as_float).unwrap_or(0.0),
            );
        }
    }
    let mut it = s.split(',').map(|p| p.trim().parse::<f32>().unwrap_or(0.0));
    (
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
    )
}

fn parse_csv_rotator(s: &str) -> (i32, i32, i32) {
    if s.trim_start().starts_with('(') {
        if let UValue::Struct { fields, .. } = parse_property_literal(s) {
            return (
                fields.get("pitch").map(UValue::as_int).unwrap_or(0),
                fields.get("yaw").map(UValue::as_int).unwrap_or(0),
                fields.get("roll").map(UValue::as_int).unwrap_or(0),
            );
        }
    }
    let mut it = s.split(',').map(|p| p.trim().parse::<i32>().unwrap_or(0));
    (
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
        it.next().unwrap_or(0),
    )
}

/// Conversao de unidades de rotacao Unreal (`65536 = 2*PI`).
pub fn uru_to_rad(u: i32) -> f32 {
    (u as f32) * (2.0 * PI / 65536.0)
}

pub fn rad_to_uru(rad: f32) -> i32 {
    ((rad * (65536.0 / (2.0 * PI))).round() as i64 & 0xFFFF) as i32
}

pub fn normalize_uru_component(v: i32) -> i32 {
    let wrapped = v & 0xFFFF;
    if wrapped > 32767 {
        wrapped - 65536
    } else {
        wrapped
    }
}

/// Calcula os eixos ortonormais `(X, Y, Z)` de um `Rotator` UE2 (`GetAxes`).
pub fn rotator_axes(pitch: i32, yaw: i32, roll: i32) -> ((f32, f32, f32), (f32, f32, f32), (f32, f32, f32)) {
    let (sp, cp) = uru_to_rad(pitch).sin_cos();
    let (sy, cy) = uru_to_rad(yaw).sin_cos();
    let (sr, cr) = uru_to_rad(roll).sin_cos();

    let x = (cp * cy, cp * sy, sp);
    let y = (sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, -sr * cp);
    let z = (-(cr * sp * cy + sr * sy), cy * sr - cr * sp * sy, cr * cp);
    (x, y, z)
}

pub fn rotator_to_vector(pitch: i32, yaw: i32, _roll: i32) -> (f32, f32, f32) {
    let (sp, cp) = uru_to_rad(pitch).sin_cos();
    let (sy, cy) = uru_to_rad(yaw).sin_cos();
    (cp * cy, cp * sy, sp)
}

pub fn vector_to_rotator(x: f32, y: f32, z: f32) -> (i32, i32, i32) {
    let yaw = if x == 0.0 && y == 0.0 {
        0
    } else {
        rad_to_uru(y.atan2(x))
    };
    let horiz = (x * x + y * y).sqrt();
    let pitch = if horiz == 0.0 && z == 0.0 {
        0
    } else {
        rad_to_uru(z.atan2(horiz))
    };
    (pitch, yaw, 0)
}

/// Transforma `v` para o espaco local de `rot` (`<<` no UnrealScript).
pub fn vector_transform_by_rotator(v: (f32, f32, f32), rot: (i32, i32, i32)) -> (f32, f32, f32) {
    let (x, y, z) = rotator_axes(rot.0, rot.1, rot.2);
    (
        v.0 * x.0 + v.1 * x.1 + v.2 * x.2,
        v.0 * y.0 + v.1 * y.1 + v.2 * y.2,
        v.0 * z.0 + v.1 * z.1 + v.2 * z.2,
    )
}

/// Transforma `v` do espaco local de `rot` para espaco global (`>>` no UnrealScript).
pub fn vector_untransform_by_rotator(v: (f32, f32, f32), rot: (i32, i32, i32)) -> (f32, f32, f32) {
    let (x, y, z) = rotator_axes(rot.0, rot.1, rot.2);
    (
        v.0 * x.0 + v.1 * y.0 + v.2 * z.0,
        v.0 * x.1 + v.1 * y.1 + v.2 * z.1,
        v.0 * x.2 + v.1 * y.2 + v.2 * z.2,
    )
}

#[inline]
pub fn fclamp(v: f32, a: f32, b: f32) -> f32 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    v.clamp(lo, hi)
}

#[inline]
pub fn flerp(alpha: f32, a: f32, b: f32) -> f32 {
    a + alpha * (b - a)
}

#[inline]
pub fn fsmerp(alpha: f32, a: f32, b: f32) -> f32 {
    let t = alpha.clamp(0.0, 1.0);
    let smooth = -2.0 * t * t * t + 3.0 * t * t;
    flerp(smooth, a, b)
}

#[inline]
pub fn vector_dot(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
    a.0 * b.0 + a.1 * b.1 + a.2 * b.2
}

#[inline]
pub fn vector_cross(a: (f32, f32, f32), b: (f32, f32, f32)) -> (f32, f32, f32) {
    (
        a.1 * b.2 - a.2 * b.1,
        a.2 * b.0 - a.0 * b.2,
        a.0 * b.1 - a.1 * b.0,
    )
}

#[inline]
pub fn vector_size(v: (f32, f32, f32)) -> f32 {
    (v.0 * v.0 + v.1 * v.1 + v.2 * v.2).sqrt()
}

#[inline]
pub fn vector_normal(v: (f32, f32, f32)) -> (f32, f32, f32) {
    let len = vector_size(v);
    if len <= 1e-8 {
        (0.0, 0.0, 0.0)
    } else {
        (v.0 / len, v.1 / len, v.2 / len)
    }
}

#[inline]
pub fn mirror_vector_by_normal(v: (f32, f32, f32), normal: (f32, f32, f32)) -> (f32, f32, f32) {
    let n = vector_normal(normal);
    let two_dot = 2.0 * vector_dot(v, n);
    (v.0 - two_dot * n.0, v.1 - two_dot * n.1, v.2 - two_dot * n.2)
}

#[inline]
pub fn vlerp(alpha: f32, a: (f32, f32, f32), b: (f32, f32, f32)) -> (f32, f32, f32) {
    (
        flerp(alpha, a.0, b.0),
        flerp(alpha, a.1, b.1),
        flerp(alpha, a.2, b.2),
    )
}

#[inline]
pub fn get_axes(rot: (i32, i32, i32)) -> ((f32, f32, f32), (f32, f32, f32), (f32, f32, f32)) {
    rotator_axes(rot.0, rot.1, rot.2)
}

#[inline]
pub fn get_unaxes(rot: (i32, i32, i32)) -> ((f32, f32, f32), (f32, f32, f32), (f32, f32, f32)) {
    let (x, y, z) = rotator_axes(rot.0, rot.1, rot.2);
    (
        (x.0, y.0, z.0),
        (x.1, y.1, z.1),
        (x.2, y.2, z.2),
    )
}

#[inline]
pub fn normalize_rotator(rot: (i32, i32, i32)) -> (i32, i32, i32) {
    (
        normalize_uru_component(rot.0),
        normalize_uru_component(rot.1),
        normalize_uru_component(rot.2),
    )
}

pub fn ortho_rotation(
    x: (f32, f32, f32),
    y: (f32, f32, f32),
    z: (f32, f32, f32),
) -> (i32, i32, i32) {
    let (pitch, yaw, _) = vector_to_rotator(x.0, x.1, x.2);
    let (_, sy, cy) = {
        let (s, c) = uru_to_rad(yaw).sin_cos();
        (0.0_f32, s, c)
    };
    // Projeta eixo lateral/vertical para estimar Roll no espaco UE2.
    let right_flat = (-sy, cy, 0.0_f32);
    let sin_roll = -(y.0 * z.0 * 0.0 + vector_dot(z, right_flat));
    let cos_roll = vector_dot(y, right_flat);
    let roll = if sin_roll == 0.0 && cos_roll == 0.0 {
        0
    } else {
        rad_to_uru(sin_roll.atan2(cos_roll))
    };
    (pitch, yaw, roll)
}

#[inline]
pub fn clockwise_from(a: i32, b: i32) -> bool {
    ((a.wrapping_sub(b)) & 0xFFFF) <= 32768
}

pub fn rlerp(
    alpha: f32,
    a: (i32, i32, i32),
    b: (i32, i32, i32),
    shortest: bool,
) -> (i32, i32, i32) {
    if shortest {
        let dp = normalize_uru_component(b.0.wrapping_sub(a.0));
        let dy = normalize_uru_component(b.1.wrapping_sub(a.1));
        let dr = normalize_uru_component(b.2.wrapping_sub(a.2));
        (
            (a.0 + (dp as f32 * alpha).round() as i32) & 0xFFFF,
            (a.1 + (dy as f32 * alpha).round() as i32) & 0xFFFF,
            (a.2 + (dr as f32 * alpha).round() as i32) & 0xFFFF,
        )
    } else {
        (
            flerp(alpha, a.0 as f32, b.0 as f32).round() as i32,
            flerp(alpha, a.1 as f32, b.1 as f32).round() as i32,
            flerp(alpha, a.2 as f32, b.2 as f32).round() as i32,
        )
    }
}

/// Faz o parse tolerante de literais `defaultproperties` / INI / `SetPropertyText`.
///
/// Trata inclusive parenteses extras/ausentes no fim da linha (presentes em
/// alguns `.uc` reais do Postal 2, como `GasCanPickup.uc` e `P2InventorySelector.uc`).
pub fn parse_property_literal(raw: &str) -> UValue {
    let trimmed = raw.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return UValue::None;
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return UValue::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return UValue::Bool(false);
    }
    if let Some(stripped) = trimmed.strip_prefix('"') {
        let inner = stripped.strip_suffix('"').unwrap_or(stripped);
        return UValue::String(unescape_ue_string(inner));
    }
    if let Some(stripped) = trimmed.strip_prefix('\'') {
        let inner = stripped.strip_suffix('\'').unwrap_or(stripped);
        return UValue::Name(inner.to_string());
    }
    // Type'Path.Name' (ex.: class'Foo', Texture'Pkg.Tex', Sound'A.B')
    if let Some(q1) = trimmed.find('\'') {
        let prefix = trimmed[..q1].trim();
        if !prefix.is_empty()
            && prefix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            let rest = &trimmed[q1 + 1..];
            let inner = rest
                .rfind('\'')
                .map(|q2| &rest[..q2])
                .unwrap_or(rest)
                .trim();
            if prefix.eq_ignore_ascii_case("class") {
                return UValue::Class(inner.to_string());
            }
            return UValue::AssetRef {
                class_name: prefix.to_string(),
                path: inner.to_string(),
            };
        }
    }
    if trimmed.starts_with('(') {
        return parse_struct_or_tuple_literal(trimmed);
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if let Ok(v) = i64::from_str_radix(hex, 16) {
            return UValue::Int(v as i32);
        }
    }
    let num_candidate = trimmed.strip_suffix('f').or_else(|| trimmed.strip_suffix('F')).unwrap_or(trimmed);
    if !num_candidate.contains('.') && !num_candidate.contains('e') && !num_candidate.contains('E') {
        if let Ok(i) = num_candidate.parse::<i32>() {
            return UValue::Int(i);
        }
    }
    if let Ok(f) = num_candidate.parse::<f32>() {
        return UValue::Float(f);
    }
    // Identificador de enum/const ou nome sem aspas
    UValue::Name(trimmed.to_string())
}

fn unescape_ue_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_struct_or_tuple_literal(s: &str) -> UValue {
    let mut inner = s.trim();
    if let Some(rest) = inner.strip_prefix('(') {
        inner = rest;
    }
    // Remove excesso de `)` finais se desbalanceado (ex.: `Rotation=(Pitch=48000))`).
    let open_count = inner.chars().filter(|&c| c == '(').count();
    let mut close_count = inner.chars().filter(|&c| c == ')').count();
    while close_count > open_count && inner.ends_with(')') {
        inner = &inner[..inner.len() - 1];
        close_count -= 1;
    }

    let parts = split_top_level_commas(inner);
    let mut fields = BTreeMap::new();
    let mut items = Vec::new();
    let mut has_kv = false;

    for part in parts {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(eq_idx) = find_top_level_eq(p) {
            has_kv = true;
            let k = p[..eq_idx].trim().to_ascii_lowercase();
            let v = parse_property_literal(&p[eq_idx + 1..]);
            fields.insert(k, v);
        } else {
            items.push(parse_property_literal(p));
        }
    }

    if !has_kv && !items.is_empty() {
        return UValue::Array(items);
    }

    // Promove automaticamente literais conhecidos de Vector / Rotator / Color.
    if !fields.is_empty() && fields.keys().all(|k| matches!(k.as_str(), "x" | "y" | "z")) {
        return UValue::Vector(
            fields.get("x").map(UValue::as_float).unwrap_or(0.0),
            fields.get("y").map(UValue::as_float).unwrap_or(0.0),
            fields.get("z").map(UValue::as_float).unwrap_or(0.0),
        );
    }
    if !fields.is_empty()
        && fields
            .keys()
            .all(|k| matches!(k.as_str(), "pitch" | "yaw" | "roll"))
    {
        return UValue::Rotator(
            fields.get("pitch").map(UValue::as_int).unwrap_or(0),
            fields.get("yaw").map(UValue::as_int).unwrap_or(0),
            fields.get("roll").map(UValue::as_int).unwrap_or(0),
        );
    }
    if !fields.is_empty() && fields.keys().all(|k| matches!(k.as_str(), "r" | "g" | "b" | "a")) {
        return UValue::Color(
            fields.get("r").map(UValue::as_byte).unwrap_or(0),
            fields.get("g").map(UValue::as_byte).unwrap_or(0),
            fields.get("b").map(UValue::as_byte).unwrap_or(0),
            fields.get("a").map(UValue::as_byte).unwrap_or(0),
        );
    }

    UValue::Struct {
        type_name: String::new(),
        fields,
    }
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut in_quote: Option<char> = None;
    let mut start = 0usize;
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if let Some(q) = in_quote {
            if ch == '\\' && q == '"' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if ch == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&s[start..]);
    out
}

fn find_top_level_eq(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_quote: Option<char> = None;
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if let Some(q) = in_quote {
            if ch == '\\' && q == '"' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if ch == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0),
            '=' if depth == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_malformed_and_nested_defaultproperty_literals() {
        assert_eq!(
            parse_property_literal("Rotation=(Pitch=48000))".trim_start_matches("Rotation=")),
            UValue::Rotator(48000, 0, 0)
        );
        let nested = parse_property_literal("(Pos=(X=0.15,Y=0.85),Scale=(X=0.7,Y=0.05)");
        if let UValue::Struct { fields, .. } = nested {
            assert_eq!(fields.get("pos"), Some(&UValue::Vector(0.15, 0.85, 0.0)));
            assert_eq!(fields.get("scale"), Some(&UValue::Vector(0.7, 0.05, 0.0)));
        } else {
            panic!("expected struct");
        }
        assert_eq!(
            parse_property_literal("class'GasCanWeapon'"),
            UValue::Class("GasCanWeapon".into())
        );
    }
}
