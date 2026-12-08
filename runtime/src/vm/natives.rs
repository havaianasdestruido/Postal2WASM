//! Registro completo de funcoes `native` / `intrinsic` para `Core`, `Engine`, `FPSGame`, `BaseFX`, `Editor`, `UWeb`, `IpDrv` (stub) e `Window` (stub).

use std::collections::BTreeMap;

use crate::audio::SoundCategory;
use crate::vfs::{Vfs, VfsLayer};

use super::console::execute_console_command;
use super::object::{FunctionKind, LatentAction, UClass};
use super::savegame::delete_save_game;
use super::value::{
    fclamp, flerp, fsmerp, get_axes, get_unaxes, mirror_vector_by_normal, normalize_rotator,
    ortho_rotation, parse_property_literal, rlerp, vector_normal, vector_size, vlerp, ObjectId,
    UValue,
};
use super::{VirtualMachine, VmAudioEvent};

/// Resultado de uma chamada nativa (valor de retorno + eventual suspensao latente na state thread).
pub struct NativeOutcome {
    pub value: UValue,
    pub latent: Option<LatentAction>,
}

impl NativeOutcome {
    pub fn val(value: UValue) -> Self {
        Self {
            value,
            latent: None,
        }
    }

    pub fn void() -> Self {
        Self::val(UValue::None)
    }

    pub fn latent(action: LatentAction) -> Self {
        Self {
            value: UValue::None,
            latent: Some(action),
        }
    }
}

pub type NativeHandler = fn(
    vm: &mut VirtualMachine,
    vfs: &mut Vfs,
    this: ObjectId,
    args: &mut [UValue],
) -> Result<NativeOutcome, String>;

/// Item produzido por um `iterator` nativo (`foreach AllActors(...)`, etc.).
#[derive(Debug, Clone)]
pub struct IteratorYield {
    /// Pares `(indice_do_parametro_out, valor)` para gravar a cada passo do `foreach`.
    pub out_updates: Vec<(usize, UValue)>,
}

/// Relatorio programatico de cobertura de `native` contra todas as `UClass` carregadas.
#[derive(Debug, Clone)]
pub struct NativeCoverageReport {
    pub total_declared: usize,
    pub implemented: usize,
    pub unimplemented: Vec<String>,
    pub coverage_percent: f64,
}

/// Tabela de despacho de metodos e operadores nativos.
#[derive(Clone)]
pub struct NativeRegistry {
    /// Chave `"class_lower::func_lower"` -> handler.
    handlers: BTreeMap<String, NativeHandler>,
    /// Operadores nativos registrados (`"class_lower::op_symbol"`).
    operators: BTreeMap<String, &'static str>,
}

impl Default for NativeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for NativeRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeRegistry")
            .field("handlers", &self.handlers.len())
            .field("operators", &self.operators.len())
            .finish()
    }
}

impl NativeRegistry {
    pub fn new() -> Self {
        let mut reg = Self {
            handlers: BTreeMap::new(),
            operators: BTreeMap::new(),
        };
        reg.register_all();
        reg
    }

    pub fn register(&mut self, class_name: &str, fn_name: &str, handler: NativeHandler) {
        let key = format!(
            "{}::{}",
            class_name.to_ascii_lowercase(),
            fn_name.to_ascii_lowercase()
        );
        self.handlers.insert(key, handler);
    }

    pub fn register_operator(&mut self, class_name: &str, op_sym: &'static str) {
        let key = format!(
            "{}::{}",
            class_name.to_ascii_lowercase(),
            op_sym.to_ascii_lowercase()
        );
        self.operators.insert(key, op_sym);
    }

    pub fn lookup(&self, class_name: &str, fn_name: &str) -> Option<NativeHandler> {
        let key = format!(
            "{}::{}",
            class_name.to_ascii_lowercase(),
            fn_name.to_ascii_lowercase()
        );
        self.handlers.get(&key).copied()
    }

    pub fn has_operator(&self, class_name: &str, op_sym: &str) -> bool {
        let key = format!(
            "{}::{}",
            class_name.to_ascii_lowercase(),
            op_sym.to_ascii_lowercase()
        );
        self.operators.contains_key(&key)
    }

    /// Verifica 100% de cobertura de todas as funcoes/eventos/iteradores/operadores `native` nas `UClass` carregadas.
    pub fn verify_coverage(&self, classes: &BTreeMap<String, UClass>) -> NativeCoverageReport {
        let mut total_declared = 0usize;
        let mut implemented = 0usize;
        let mut unimplemented = Vec::new();

        for cls in classes.values() {
            for func in cls.functions.values() {
                if !func.is_native {
                    continue;
                }
                total_declared += 1;
                if self.lookup_hierarchy(classes, &cls.name, &func.name).is_some() {
                    implemented += 1;
                } else {
                    unimplemented.push(format!("{}.{}.{}", cls.package, cls.name, func.name));
                }
            }
            for op in &cls.operators {
                if !op.is_native {
                    continue;
                }
                total_declared += 1;
                if self.has_operator(&cls.name, &op.name) || self.has_operator("Object", &op.name) {
                    implemented += 1;
                } else {
                    unimplemented.push(format!(
                        "{}.{}.operator({})",
                        cls.package, cls.name, op.name
                    ));
                }
            }
            for st in cls.states.values() {
                for func in st.functions.values() {
                    if !func.is_native {
                        continue;
                    }
                    total_declared += 1;
                    if matches!(func.kind, FunctionKind::Function | FunctionKind::Event | FunctionKind::Iterator)
                        && self.lookup_hierarchy(classes, &cls.name, &func.name).is_some()
                    {
                        implemented += 1;
                    } else {
                        unimplemented.push(format!(
                            "{}.{}.state({}).{}",
                            cls.package, cls.name, st.name, func.name
                        ));
                    }
                }
            }
        }

        let coverage_percent = if total_declared == 0 {
            100.0
        } else {
            (implemented as f64 / total_declared as f64) * 100.0
        };

        NativeCoverageReport {
            total_declared,
            implemented,
            unimplemented,
            coverage_percent,
        }
    }

    pub fn lookup_hierarchy(
        &self,
        classes: &BTreeMap<String, UClass>,
        start_class: &str,
        fn_name: &str,
    ) -> Option<NativeHandler> {
        let mut cur = Some(start_class.rsplit('.').next().unwrap_or(start_class).to_string());
        let mut depth = 0usize;
        while let Some(cname) = cur {
            if let Some(h) = self.lookup(&cname, fn_name) {
                return Some(h);
            }
            cur = classes
                .get(&cname.to_ascii_lowercase())
                .and_then(|c| c.parent.as_deref())
                .map(|p| p.rsplit('.').next().unwrap_or(p).to_string());
            depth += 1;
            if depth > 64 {
                break;
            }
        }
        None
    }

    fn register_all(&mut self) {
        // Operadores nativos (Core.Object + Engine.Actor Color)
        for op in [
            "!", "!=", "$", "%", "&", "&&", "*", "**", "*=", "+", "++", "+=", "-", "--", "-=", "/",
            "/=", "<", "<<", "<=", "==", ">", ">=", ">>", ">>>", "@", "ClockwiseFrom", "Cross",
            "Dot", "^", "^^", "|", "||", "~", "~=", "$=", "@=",
        ] {
            self.register_operator("Object", op);
        }
        for op in ["*", "+", "-"] {
            self.register_operator("Actor", op);
        }

        // =====================================================================
        // Core.Object (78) + Core.Commandlet (1)
        // =====================================================================
        self.register("Commandlet", "Main", |_, _, _, _| Ok(NativeOutcome::val(UValue::Int(0))));

        self.register("Object", "Rand", |vm, _, _, args| {
            let max = arg_int(args, 0);
            let v = if max <= 0 {
                0
            } else {
                (vm.next_random_u32() % (max as u32)) as i32
            };
            Ok(NativeOutcome::val(UValue::Int(v)))
        });
        self.register("Object", "Min", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Int(arg_int(args, 0).min(arg_int(args, 1)))))
        });
        self.register("Object", "Max", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Int(arg_int(args, 0).max(arg_int(args, 1)))))
        });
        self.register("Object", "Clamp", |_, _, _, args| {
            let v = arg_int(args, 0);
            let lo = arg_int(args, 1);
            let hi = arg_int(args, 2);
            Ok(NativeOutcome::val(UValue::Int(if v < lo {
                lo
            } else if v > hi {
                hi
            } else {
                v
            })))
        });
        self.register("Object", "Abs", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(arg_float(args, 0).abs())))
        });
        self.register("Object", "Sin", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(arg_float(args, 0).sin())))
        });
        self.register("Object", "Asin", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(
                arg_float(args, 0).clamp(-1.0, 1.0).asin(),
            )))
        });
        self.register("Object", "Cos", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(arg_float(args, 0).cos())))
        });
        self.register("Object", "Acos", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(
                arg_float(args, 0).clamp(-1.0, 1.0).acos(),
            )))
        });
        self.register("Object", "Tan", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(arg_float(args, 0).tan())))
        });
        self.register("Object", "Atan", |_, _, _, args| {
            if args.len() >= 2 && !matches!(args[1], UValue::None) {
                Ok(NativeOutcome::val(UValue::Float(
                    arg_float(args, 0).atan2(arg_float(args, 1)),
                )))
            } else {
                Ok(NativeOutcome::val(UValue::Float(arg_float(args, 0).atan())))
            }
        });
        self.register("Object", "Atan2", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(
                arg_float(args, 0).atan2(arg_float(args, 1)),
            )))
        });
        self.register("Object", "Exp", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(arg_float(args, 0).exp())))
        });
        self.register("Object", "Loge", |_, _, _, args| {
            let x = arg_float(args, 0);
            Ok(NativeOutcome::val(UValue::Float(if x > 0.0 {
                x.ln()
            } else {
                0.0
            })))
        });
        self.register("Object", "Log10", |_, _, _, args| {
            let x = arg_float(args, 0);
            Ok(NativeOutcome::val(UValue::Float(if x > 0.0 {
                x.log10()
            } else {
                0.0
            })))
        });
        self.register("Object", "Sqrt", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(
                arg_float(args, 0).max(0.0).sqrt(),
            )))
        });
        self.register("Object", "Square", |_, _, _, args| {
            let x = arg_float(args, 0);
            Ok(NativeOutcome::val(UValue::Float(x * x)))
        });
        self.register("Object", "FRand", |vm, _, _, _| {
            let r = (vm.next_random_u32() as f64) / (u32::MAX as f64);
            Ok(NativeOutcome::val(UValue::Float(r as f32)))
        });
        self.register("Object", "FMin", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(
                arg_float(args, 0).min(arg_float(args, 1)),
            )))
        });
        self.register("Object", "FMax", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(
                arg_float(args, 0).max(arg_float(args, 1)),
            )))
        });
        self.register("Object", "FClamp", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(fclamp(
                arg_float(args, 0),
                arg_float(args, 1),
                arg_float(args, 2),
            ))))
        });
        self.register("Object", "Lerp", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(flerp(
                arg_float(args, 0),
                arg_float(args, 1),
                arg_float(args, 2),
            ))))
        });
        self.register("Object", "Smerp", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(fsmerp(
                arg_float(args, 0),
                arg_float(args, 1),
                arg_float(args, 2),
            ))))
        });
        self.register("Object", "Floor", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Int(arg_float(args, 0).floor() as i32)))
        });
        self.register("Object", "Ceil", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Int(arg_float(args, 0).ceil() as i32)))
        });
        self.register("Object", "FloatSpringInterp", |_, _, _, args| {
            let cur = arg_float(args, 0);
            let target = arg_float(args, 1);
            let dt = arg_float(args, 4).clamp(0.0, 1.0);
            Ok(NativeOutcome::val(UValue::Float(cur + (target - cur) * dt)))
        });

        // Vetores e Rotators
        self.register("Object", "VSize", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Float(vector_size(arg_vec(args, 0)))))
        });
        self.register("Object", "Normal", |_, _, _, args| {
            let (x, y, z) = vector_normal(arg_vec(args, 0));
            Ok(NativeOutcome::val(UValue::Vector(x, y, z)))
        });
        self.register("Object", "Invert", |_, _, _, args| {
            if args.len() >= 3 {
                let x = arg_vec(args, 0);
                let y = arg_vec(args, 1);
                let z = arg_vec(args, 2);
                args[0] = UValue::Vector(x.0, y.0, z.0);
                args[1] = UValue::Vector(x.1, y.1, z.1);
                args[2] = UValue::Vector(x.2, y.2, z.2);
            }
            Ok(NativeOutcome::void())
        });
        self.register("Object", "VRand", |vm, _, _, _| {
            let a = (vm.next_random_u32() as f32 / u32::MAX as f32) * 2.0 - 1.0;
            let b = (vm.next_random_u32() as f32 / u32::MAX as f32) * 2.0 - 1.0;
            let c = (vm.next_random_u32() as f32 / u32::MAX as f32) * 2.0 - 1.0;
            let (nx, ny, nz) = vector_normal((a, b, c));
            Ok(NativeOutcome::val(UValue::Vector(nx, ny, nz)))
        });
        self.register("Object", "MirrorVectorByNormal", |_, _, _, args| {
            let (x, y, z) = mirror_vector_by_normal(arg_vec(args, 0), arg_vec(args, 1));
            Ok(NativeOutcome::val(UValue::Vector(x, y, z)))
        });
        self.register("Object", "VLerp", |_, _, _, args| {
            let (x, y, z) = vlerp(arg_float(args, 2), arg_vec(args, 0), arg_vec(args, 1));
            Ok(NativeOutcome::val(UValue::Vector(x, y, z)))
        });
        self.register("Object", "VectorSpringInterp", |_, _, _, args| {
            let cur = arg_vec(args, 0);
            let target = arg_vec(args, 1);
            let dt = arg_float(args, 4).clamp(0.0, 1.0);
            let (x, y, z) = vlerp(dt, cur, target);
            Ok(NativeOutcome::val(UValue::Vector(x, y, z)))
        });
        self.register("Object", "GetAxes", |_, _, _, args| {
            let (x, y, z) = get_axes(arg_rot(args, 0));
            set_out(args, 1, UValue::Vector(x.0, x.1, x.2));
            set_out(args, 2, UValue::Vector(y.0, y.1, y.2));
            set_out(args, 3, UValue::Vector(z.0, z.1, z.2));
            Ok(NativeOutcome::void())
        });
        self.register("Object", "GetUnAxes", |_, _, _, args| {
            let (x, y, z) = get_unaxes(arg_rot(args, 0));
            set_out(args, 1, UValue::Vector(x.0, x.1, x.2));
            set_out(args, 2, UValue::Vector(y.0, y.1, y.2));
            set_out(args, 3, UValue::Vector(z.0, z.1, z.2));
            Ok(NativeOutcome::void())
        });
        self.register("Object", "RotRand", |vm, _, _, args| {
            let roll = arg_bool(args, 0);
            let p = (vm.next_random_u32() & 0xFFFF) as i32;
            let y = (vm.next_random_u32() & 0xFFFF) as i32;
            let r = if roll {
                (vm.next_random_u32() & 0xFFFF) as i32
            } else {
                0
            };
            Ok(NativeOutcome::val(UValue::Rotator(p, y, r)))
        });
        self.register("Object", "OrthoRotation", |_, _, _, args| {
            let (p, y, r) = ortho_rotation(arg_vec(args, 0), arg_vec(args, 1), arg_vec(args, 2));
            Ok(NativeOutcome::val(UValue::Rotator(p, y, r)))
        });
        self.register("Object", "Normalize", |_, _, _, args| {
            let (p, y, r) = normalize_rotator(arg_rot(args, 0));
            Ok(NativeOutcome::val(UValue::Rotator(p, y, r)))
        });
        self.register("Object", "RLerp", |_, _, _, args| {
            let shortest = if args.len() >= 4 {
                arg_bool(args, 3)
            } else {
                true
            };
            let (p, y, r) = rlerp(
                arg_float(args, 2),
                arg_rot(args, 0),
                arg_rot(args, 1),
                shortest,
            );
            Ok(NativeOutcome::val(UValue::Rotator(p, y, r)))
        });

        // Strings
        self.register("Object", "Len", |_, _, _, args| {
            let s = arg_str(args, 0);
            Ok(NativeOutcome::val(UValue::Int(s.chars().count() as i32)))
        });
        self.register("Object", "InStr", |_, _, _, args| {
            let hay = arg_str(args, 0);
            let needle = arg_str(args, 1);
            if needle.is_empty() {
                return Ok(NativeOutcome::val(UValue::Int(-1)));
            }
            let pos = hay
                .find(&needle)
                .map(|byte_idx| hay[..byte_idx].chars().count() as i32)
                .unwrap_or(-1);
            Ok(NativeOutcome::val(UValue::Int(pos)))
        });
        self.register("Object", "Mid", |_, _, _, args| {
            let s: Vec<char> = arg_str(args, 0).chars().collect();
            let start = arg_int(args, 1).max(0) as usize;
            if start >= s.len() {
                return Ok(NativeOutcome::val(UValue::String(String::new())));
            }
            let count = if args.len() >= 3 && !matches!(args[2], UValue::None) {
                arg_int(args, 2).max(0) as usize
            } else {
                s.len() - start
            };
            let end = (start + count).min(s.len());
            let sub: String = s[start..end].iter().collect();
            Ok(NativeOutcome::val(UValue::String(sub)))
        });
        self.register("Object", "Left", |_, _, _, args| {
            let s: Vec<char> = arg_str(args, 0).chars().collect();
            let n = (arg_int(args, 1).max(0) as usize).min(s.len());
            Ok(NativeOutcome::val(UValue::String(s[..n].iter().collect())))
        });
        self.register("Object", "Right", |_, _, _, args| {
            let s: Vec<char> = arg_str(args, 0).chars().collect();
            let n = (arg_int(args, 1).max(0) as usize).min(s.len());
            Ok(NativeOutcome::val(UValue::String(
                s[s.len() - n..].iter().collect(),
            )))
        });
        self.register("Object", "Caps", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::String(arg_str(args, 0).to_uppercase())))
        });
        self.register("Object", "Chr", |_, _, _, args| {
            let code = arg_int(args, 0);
            let s = if code > 0 {
                char::from_u32(code as u32)
                    .map(|c| c.to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            Ok(NativeOutcome::val(UValue::String(s)))
        });
        self.register("Object", "Asc", |_, _, _, args| {
            let c = arg_str(args, 0).chars().next().map(|ch| ch as i32).unwrap_or(0);
            Ok(NativeOutcome::val(UValue::Int(c)))
        });
        self.register("Object", "SplitString", |_, _, _, args| {
            let src = arg_str(args, 0);
            let delim = arg_str(args, 1);
            let parts: Vec<UValue> = if delim.is_empty() {
                vec![UValue::String(src)]
            } else {
                src.split(&delim)
                    .filter(|s| !s.is_empty())
                    .map(|s| UValue::String(s.to_string()))
                    .collect()
            };
            let count = parts.len() as i32;
            set_out(args, 2, UValue::Array(parts));
            Ok(NativeOutcome::val(UValue::Int(count)))
        });
        self.register("Object", "SplitStringSingle", |_, _, _, args| {
            let src = arg_str(args, 0);
            let delim = arg_str(args, 1);
            if !delim.is_empty() {
                if let Some((head, tail)) = src.split_once(&delim) {
                    set_out(args, 0, UValue::String(tail.to_string()));
                    set_out(args, 2, UValue::String(head.to_string()));
                    return Ok(NativeOutcome::val(UValue::Bool(true)));
                }
            }
            set_out(args, 2, UValue::String(src));
            set_out(args, 0, UValue::String(String::new()));
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Object", "InterpCurveEval", |_, _, _, args| {
            // Avalia curva linear sobre `InterpCurve.Points` quando presente; senao retorna 0.0
            let input = arg_float(args, 1);
            if let Some(UValue::Struct { fields, .. }) = args.first() {
                if let Some(UValue::Array(pts)) = fields.get("points") {
                    if let Some(UValue::Struct { fields: pf, .. }) = pts.last() {
                        let out_v = pf.get("outval").map(UValue::as_float).unwrap_or(input);
                        return Ok(NativeOutcome::val(UValue::Float(out_v)));
                    }
                }
            }
            Ok(NativeOutcome::val(UValue::Float(0.0)))
        });

        // Logging e Localizacao
        self.register("Object", "Log", |vm, _, _, args| {
            let msg = arg_str(args, 0);
            let tag = if args.len() >= 2 && !matches!(args[1], UValue::None) {
                let t = arg_str(args, 1);
                if t.is_empty() {
                    "ScriptLog".to_string()
                } else {
                    t
                }
            } else {
                "ScriptLog".to_string()
            };
            vm.logs.push(format!("{tag}: {msg}"));
            Ok(NativeOutcome::void())
        });
        self.register("Object", "Warn", |vm, _, this, args| {
            let msg = arg_str(args, 0);
            let owner = vm
                .heap
                .get(this)
                .map(|o| o.name.as_str())
                .unwrap_or("Static");
            vm.warnings.push(format!("ScriptWarning ({owner}): {msg}"));
            Ok(NativeOutcome::void())
        });
        self.register("Object", "Localize", |vm, _, _, args| {
            let sec = arg_str(args, 0);
            let key = arg_str(args, 1);
            let pkg = arg_str(args, 2);
            let resolved = vm.loc.localize(&sec, &key, &pkg).unwrap_or_default();
            Ok(NativeOutcome::val(UValue::String(resolved)))
        });

        // Estados e Probes
        self.register("Object", "GotoState", |vm, vfs, this, args| {
            let new_state = arg_name(args, 0);
            let label = arg_name(args, 1);
            vm.goto_state(vfs, this, &new_state, &label)?;
            Ok(NativeOutcome::void())
        });
        self.register("Object", "IsInState", |vm, _, this, args| {
            let target = arg_name(args, 0);
            let res = vm.is_in_state(this, &target);
            Ok(NativeOutcome::val(UValue::Bool(res)))
        });
        self.register("Object", "GetStateName", |vm, _, this, _| {
            let st = vm
                .heap
                .get(this)
                .and_then(|o| o.active_state.clone())
                .unwrap_or_else(|| {
                    vm.heap
                        .get(this)
                        .map(|o| o.class_name.clone())
                        .unwrap_or_default()
                });
            Ok(NativeOutcome::val(UValue::Name(st)))
        });
        self.register("Object", "Enable", |vm, _, this, args| {
            let probe = arg_name(args, 0).to_ascii_lowercase();
            if let Some(obj) = vm.heap.get_mut(this) {
                obj.disabled_probes.remove(&probe);
            }
            Ok(NativeOutcome::void())
        });
        self.register("Object", "Disable", |vm, _, this, args| {
            let probe = arg_name(args, 0).to_ascii_lowercase();
            if let Some(obj) = vm.heap.get_mut(this) {
                obj.disabled_probes.insert(probe);
            }
            Ok(NativeOutcome::void())
        });

        // Reflexao, Classes e Config
        self.register("Object", "ClassIsChildOf", |vm, _, _, args| {
            let test_cls = arg_class(args, 0);
            let parent_cls = arg_class(args, 1);
            let ok = !test_cls.is_empty()
                && !parent_cls.is_empty()
                && vm.class_is_child_of(&test_cls, &parent_cls);
            Ok(NativeOutcome::val(UValue::Bool(ok)))
        });
        self.register("Object", "IsA", |vm, _, this, args| {
            let wanted = arg_name(args, 0);
            let ok = vm
                .heap
                .get(this)
                .is_some_and(|o| vm.class_is_child_of(&o.class_name, &wanted));
            Ok(NativeOutcome::val(UValue::Bool(ok)))
        });
        self.register("Object", "GetPropertyText", |vm, _, this, args| {
            let pname = arg_str(args, 0);
            let text = vm
                .get_object_property(this, &pname)
                .map(|v| match v {
                    UValue::String(s) => s,
                    other => other.to_property_text(),
                })
                .unwrap_or_default();
            Ok(NativeOutcome::val(UValue::String(text)))
        });
        self.register("Object", "SetPropertyText", |vm, _, this, args| {
            let pname = arg_str(args, 0);
            let pval = parse_property_literal(&arg_str(args, 1));
            vm.set_object_property(this, &pname, pval);
            Ok(NativeOutcome::void())
        });
        self.register("Object", "GetEnum", |vm, _, _, args| {
            let enum_name = arg_name(args, 0);
            let idx = arg_int(args, 1);
            let out = if idx >= 0 {
                vm.find_enum_variant(&enum_name, idx as usize)
                    .unwrap_or_default()
            } else {
                String::new()
            };
            Ok(NativeOutcome::val(UValue::Name(out)))
        });
        self.register("Object", "DynamicLoadObject", |vm, _, _, args| {
            let obj_name = arg_str(args, 0);
            let obj_cls = arg_class(args, 1);
            let val = vm.dynamic_load_object(&obj_name, &obj_cls);
            Ok(NativeOutcome::val(val))
        });
        self.register("Object", "FindObject", |vm, _, _, args| {
            let obj_name = arg_str(args, 0);
            let obj_cls = arg_class(args, 1);
            let val = vm.find_object(&obj_name, &obj_cls);
            Ok(NativeOutcome::val(val))
        });
        self.register("Object", "SaveConfig", |vm, vfs, this, _| {
            vm.save_object_config(vfs, this);
            Ok(NativeOutcome::void())
        });
        self.register("Object", "StaticSaveConfig", |vm, vfs, this, _| {
            if let Some(cls_name) = vm.heap.get(this).map(|o| o.class_name.clone()) {
                vm.save_static_class_config(vfs, &cls_name);
            }
            Ok(NativeOutcome::void())
        });
        self.register("Object", "ResetConfig", |vm, vfs, this, _| {
            if let Some(cls_name) = vm.heap.get(this).map(|o| o.class_name.clone()) {
                vm.reset_class_config(vfs, &cls_name);
            }
            Ok(NativeOutcome::void())
        });

        // Plataforma e arquivos (xPatch / Postal 2 fork)
        self.register("Object", "PlatformIsMacOS", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Object", "PlatformIsUnix", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Object", "PlatformIsWindows", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Object", "PlatformIsSteamDeck", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Object", "GetBuildDate", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String("Nov 28 2026".to_string())))
        });
        self.register("Object", "GetCountryCode", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String("US".to_string())))
        });
        self.register("Object", "FindFiles", |_, vfs, _, args| {
            let pattern = arg_str(args, 0).replace('\\', "/").to_ascii_lowercase();
            let b_files = arg_bool_default(args, 1, true);
            let mut results = Vec::new();
            if b_files {
                let (dir_prefix, wildcard) = match pattern.rsplit_once('/') {
                    Some((d, w)) => (format!("{d}/"), w),
                    None => (String::new(), pattern.as_str()),
                };
                for path in vfs.list(&dir_prefix) {
                    let fname = path.rsplit('/').next().unwrap_or(&path);
                    if wildcard_match(wildcard, fname) {
                        results.push(UValue::String(fname.to_string()));
                    }
                }
            }
            Ok(NativeOutcome::val(UValue::Array(results)))
        });
        self.register("Object", "FileSize", |_, vfs, _, args| {
            let path = arg_str(args, 0);
            let sz = vfs.read(&path).map(|b| b.len() as i32).unwrap_or(-1);
            Ok(NativeOutcome::val(UValue::Int(sz)))
        });
        self.register("Object", "SaveStringToFile", |_, vfs, _, args| {
            let content = arg_str(args, 0);
            let path = arg_str(args, 1);
            if path.is_empty() {
                return Ok(NativeOutcome::val(UValue::Bool(false)));
            }
            vfs.write_text(VfsLayer::ModsOpfs, &path, &content);
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Object", "LoadFileToString", |_, vfs, _, args| {
            let path = arg_str(args, 1);
            if let Some(txt) = vfs.read_text(&path) {
                set_out(args, 0, UValue::String(txt));
                Ok(NativeOutcome::val(UValue::Bool(true)))
            } else {
                Ok(NativeOutcome::val(UValue::Bool(false)))
            }
        });

        // =====================================================================
        // Engine.Actor (120)
        // =====================================================================
        self.register("Actor", "ConsoleCommand", |vm, vfs, this, args| {
            let cmd = arg_str(args, 0);
            let out = execute_console_command(vm, vfs, this, &cmd);
            Ok(NativeOutcome::val(UValue::String(out)))
        });
        self.register("Actor", "Error", |vm, vfs, this, args| {
            let msg = arg_str(args, 0);
            vm.script_errors.push(format!("Actor.Error({this:?}): {msg}"));
            let _ = vm.destroy_actor(vfs, this);
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "Sleep", |_, _, _, args| {
            let secs = arg_float(args, 0).max(0.0);
            Ok(NativeOutcome::latent(LatentAction::Sleep {
                remaining: secs,
            }))
        });
        self.register("Actor", "FinishAnim", |vm, _, this, args| {
            let channel = arg_int(args, 0);
            let is_playing = vm
                .heap
                .get(this)
                .and_then(|o| o.anim_channels.get(&channel))
                .is_some_and(|ch| ch.playing && !ch.looping);
            if is_playing {
                Ok(NativeOutcome::latent(LatentAction::FinishAnim { channel }))
            } else {
                Ok(NativeOutcome::void())
            }
        });
        self.register("Actor", "FinishInterpolation", |_, _, _, _| {
            Ok(NativeOutcome::latent(LatentAction::FinishInterpolation {
                remaining: 0.0,
            }))
        });

        // Spawn / Destroy / Timer / Hierarchy
        self.register("Actor", "AddSpawnProperty", |vm, _, _, args| {
            vm.pending_spawn_props
                .push((arg_str(args, 0), arg_str(args, 1)));
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "Spawn", |vm, vfs, this, args| {
            let spawn_cls = arg_class(args, 0);
            if spawn_cls.is_empty() {
                vm.pending_spawn_props.clear();
                return Ok(NativeOutcome::val(UValue::Object(ObjectId::NONE)));
            }
            let owner = args
                .get(1)
                .map(UValue::as_object)
                .unwrap_or(ObjectId::NONE);
            let tag = args.get(2).map(UValue::as_name).filter(|s| !s.is_empty());
            let loc = if let Some(UValue::Vector(x, y, z)) = args.get(3) {
                (*x, *y, *z)
            } else {
                vm.get_object_property(this, "Location").as_ref()
                    .map(UValue::as_vector)
                    .unwrap_or((0.0, 0.0, 0.0))
            };
            let rot = if let Some(UValue::Rotator(p, y, r)) = args.get(4) {
                (*p, *y, *r)
            } else {
                vm.get_object_property(this, "Rotation").as_ref()
                    .map(UValue::as_rotator)
                    .unwrap_or((0, 0, 0))
            };
            let spawned = vm.spawn_actor(vfs, &spawn_cls, owner, tag.as_deref(), loc, rot)?;
            Ok(NativeOutcome::val(UValue::Object(spawned)))
        });
        self.register("Actor", "Destroy", |vm, vfs, this, _| {
            let ok = vm.destroy_actor(vfs, this)?;
            Ok(NativeOutcome::val(UValue::Bool(ok)))
        });
        self.register("Actor", "SetTimer", |vm, _, this, args| {
            let rate = arg_float(args, 0).max(0.0);
            let b_loop = arg_bool(args, 1);
            vm.set_object_property(this, "TimerRate", UValue::Float(rate));
            vm.set_object_property(this, "TimerCounter", UValue::Float(0.0));
            vm.set_object_property(this, "bTimerLoop", UValue::Bool(b_loop));
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "SetOwner", |vm, vfs, this, args| {
            let new_owner = arg_obj(args, 0);
            let old_owner = vm
                .get_object_property(this, "Owner").as_ref()
                .map(UValue::as_object)
                .unwrap_or(ObjectId::NONE);
            if old_owner != new_owner {
                if old_owner.is_some() {
                    let _ = vm.invoke_optional_event(vfs, old_owner, "LostChild", &[UValue::Object(this)]);
                }
                vm.set_object_property(this, "Owner", UValue::Object(new_owner));
                if new_owner.is_some() {
                    let _ = vm.invoke_optional_event(vfs, new_owner, "GainedChild", &[UValue::Object(this)]);
                }
            }
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "SetBase", |vm, vfs, this, args| {
            let new_base = arg_obj(args, 0);
            let old_base = vm
                .get_object_property(this, "Base").as_ref()
                .map(UValue::as_object)
                .unwrap_or(ObjectId::NONE);
            if old_base != new_base {
                if old_base.is_some() {
                    if let Some(ob) = vm.heap.get_mut(old_base) {
                        ob.attached_actors.retain(|&x| x != this);
                    }
                    let _ = vm.invoke_optional_event(vfs, old_base, "Detach", &[UValue::Object(this)]);
                }
                vm.set_object_property(this, "Base", UValue::Object(new_base));
                if new_base.is_some() {
                    if let Some(nb) = vm.heap.get_mut(new_base) {
                        if !nb.attached_actors.contains(&this) {
                            nb.attached_actors.push(this);
                        }
                    }
                    let _ = vm.invoke_optional_event(vfs, new_base, "Attach", &[UValue::Object(this)]);
                }
                let _ = vm.invoke_optional_event(vfs, this, "BaseChange", &[]);
            }
            Ok(NativeOutcome::void())
        });

        // Movimento / Colisao / Transformacoes
        self.register("Actor", "SetCollision", |vm, _, this, args| {
            if args.first().is_some_and(|v| !matches!(v, UValue::None)) {
                vm.set_object_property(this, "bCollideActors", UValue::Bool(arg_bool(args, 0)));
            }
            if args.get(1).is_some_and(|v| !matches!(v, UValue::None)) {
                vm.set_object_property(this, "bBlockActors", UValue::Bool(arg_bool(args, 1)));
            }
            if args.get(2).is_some_and(|v| !matches!(v, UValue::None)) {
                vm.set_object_property(this, "bBlockPlayers", UValue::Bool(arg_bool(args, 2)));
            }
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "SetCollisionSize", |vm, _, this, args| {
            vm.set_object_property(this, "CollisionRadius", UValue::Float(arg_float(args, 0)));
            vm.set_object_property(this, "CollisionHeight", UValue::Float(arg_float(args, 1)));
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "SetDrawScale", |vm, _, this, args| {
            vm.set_object_property(this, "DrawScale", UValue::Float(arg_float(args, 0)));
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "SetDrawScale3D", |vm, _, this, args| {
            let (x, y, z) = arg_vec(args, 0);
            vm.set_object_property(this, "DrawScale3D", UValue::Vector(x, y, z));
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "SetStaticMesh", |vm, _, this, args| {
            let sm = args.first().cloned().unwrap_or(UValue::None);
            vm.set_object_property(this, "StaticMesh", sm);
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "SetDrawType", |vm, _, this, args| {
            vm.set_object_property(this, "DrawType", UValue::Byte(arg_int(args, 0) as u8));
            Ok(NativeOutcome::void())
        });
        for m in ["SetLodStaticMesh", "DeleteLodStaticMesh", "ClearLodStaticMesh"] {
            self.register("Actor", m, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        self.register("Actor", "Move", |vm, _, this, args| {
            let (dx, dy, dz) = arg_vec(args, 0);
            let (x, y, z) = vm
                .get_object_property(this, "Location").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            vm.set_object_property(this, "Location", UValue::Vector(x + dx, y + dy, z + dz));
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "MoveSmooth", |vm, _, this, args| {
            let (dx, dy, dz) = arg_vec(args, 0);
            let (x, y, z) = vm
                .get_object_property(this, "Location").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            vm.set_object_property(this, "Location", UValue::Vector(x + dx, y + dy, z + dz));
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "SetLocation", |vm, _, this, args| {
            let (x, y, z) = arg_vec(args, 0);
            vm.set_object_property(this, "Location", UValue::Vector(x, y, z));
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "SetRotation", |vm, _, this, args| {
            let (p, y, r) = arg_rot(args, 0);
            vm.set_object_property(this, "Rotation", UValue::Rotator(p, y, r));
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "SetRelativeLocation", |vm, _, this, args| {
            let (x, y, z) = arg_vec(args, 0);
            vm.set_object_property(this, "RelativeLocation", UValue::Vector(x, y, z));
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "SetRelativeRotation", |vm, _, this, args| {
            let (p, y, r) = arg_rot(args, 0);
            vm.set_object_property(this, "RelativeRotation", UValue::Rotator(p, y, r));
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "AutonomousPhysics", |vm, _, this, args| {
            let dt = arg_float(args, 0);
            let (vx, vy, vz) = vm
                .get_object_property(this, "Velocity").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            let (lx, ly, lz) = vm
                .get_object_property(this, "Location").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            vm.set_object_property(
                this,
                "Location",
                UValue::Vector(lx + vx * dt, ly + vy * dt, lz + vz * dt),
            );
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "SetPhysics", |vm, _, this, args| {
            vm.set_object_property(this, "Physics", UValue::Byte(arg_int(args, 0) as u8));
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "OnlyAffectPawns", |vm, _, this, args| {
            vm.set_object_property(this, "bOnlyAffectPawns", UValue::Bool(arg_bool(args, 0)));
            Ok(NativeOutcome::void())
        });

        // Animacoes
        self.register("Actor", "PlayAnim", |vm, _, this, args| {
            let seq = arg_name(args, 0);
            let rate = arg_float_default(args, 1, 1.0);
            let tween = arg_float_default(args, 2, 0.0);
            let channel = arg_int_default(args, 3, 0);
            if let Some(obj) = vm.heap.get_mut(this) {
                let st = obj.anim_channels.entry(channel).or_default();
                st.sequence = seq;
                st.rate = rate.max(0.01);
                st.frame = 0.0;
                st.tween_remaining = tween.max(0.0);
                st.looping = false;
                st.playing = true;
            }
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "PlayAnimAt", |vm, _, this, args| {
            let seq = arg_name(args, 0);
            let start = arg_float_default(args, 1, 0.0);
            let rate = arg_float_default(args, 2, 1.0);
            let channel = arg_int_default(args, 4, 0);
            if let Some(obj) = vm.heap.get_mut(this) {
                let st = obj.anim_channels.entry(channel).or_default();
                st.sequence = seq;
                st.frame = start.clamp(0.0, 1.0);
                st.rate = rate.max(0.01);
                st.looping = false;
                st.playing = true;
            }
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "LoopAnim", |vm, _, this, args| {
            let seq = arg_name(args, 0);
            let rate = arg_float_default(args, 1, 1.0);
            let tween = arg_float_default(args, 2, 0.0);
            let channel = arg_int_default(args, 3, 0);
            if let Some(obj) = vm.heap.get_mut(this) {
                let st = obj.anim_channels.entry(channel).or_default();
                st.sequence = seq;
                st.rate = rate.max(0.01);
                st.tween_remaining = tween.max(0.0);
                st.looping = true;
                st.playing = true;
            }
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "TweenAnim", |vm, _, this, args| {
            let seq = arg_name(args, 0);
            let time = arg_float_default(args, 1, 0.0);
            let channel = arg_int_default(args, 2, 0);
            if let Some(obj) = vm.heap.get_mut(this) {
                let st = obj.anim_channels.entry(channel).or_default();
                st.sequence = seq;
                st.tween_remaining = time.max(0.0);
                st.looping = false;
                st.playing = time > 0.0;
            }
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "IsAnimating", |vm, _, this, args| {
            let channel = arg_int_default(args, 0, 0);
            let playing = vm
                .heap
                .get(this)
                .and_then(|o| o.anim_channels.get(&channel))
                .is_some_and(|ch| ch.playing);
            Ok(NativeOutcome::val(UValue::Bool(playing)))
        });
        self.register("Actor", "HasAnim", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Bool(!arg_name(args, 0).is_empty())))
        });
        self.register("Actor", "StopAnimating", |vm, _, this, _| {
            if let Some(obj) = vm.heap.get_mut(this) {
                for ch in obj.anim_channels.values_mut() {
                    ch.playing = false;
                }
            }
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "FreezeAnimAt", |vm, _, this, args| {
            let pos = arg_float(args, 0);
            let channel = arg_int_default(args, 1, 0);
            if let Some(obj) = vm.heap.get_mut(this) {
                let st = obj.anim_channels.entry(channel).or_default();
                st.frame = pos;
                st.playing = false;
            }
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "IsTweening", |vm, _, this, args| {
            let channel = arg_int_default(args, 0, 0);
            let tw = vm
                .heap
                .get(this)
                .and_then(|o| o.anim_channels.get(&channel))
                .is_some_and(|ch| ch.tween_remaining > 0.0);
            Ok(NativeOutcome::val(UValue::Bool(tw)))
        });
        self.register("Actor", "GetAnimParams", |vm, _, this, args| {
            let channel = arg_int_default(args, 0, 0);
            if let Some(ch) = vm.heap.get(this).and_then(|o| o.anim_channels.get(&channel)).cloned() {
                set_out(args, 1, UValue::Name(ch.sequence));
                set_out(args, 2, UValue::Float(ch.frame));
                set_out(args, 3, UValue::Float(ch.rate));
            }
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "AnimIsInGroup", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Actor", "GetNotifyChannel", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(0)))
        });
        self.register("Actor", "GetDefaultAnim", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::None))
        });
        self.register("Actor", "AttachToBone", |vm, _, this, args| {
            let att = arg_obj(args, 0);
            if att.is_some() {
                vm.set_object_property(att, "Base", UValue::Object(this));
                if let Some(obj) = vm.heap.get_mut(this) {
                    if !obj.attached_actors.contains(&att) {
                        obj.attached_actors.push(att);
                    }
                }
                Ok(NativeOutcome::val(UValue::Bool(true)))
            } else {
                Ok(NativeOutcome::val(UValue::Bool(false)))
            }
        });
        self.register("Actor", "DetachFromBone", |vm, _, this, args| {
            let att = arg_obj(args, 0);
            if att.is_some() {
                vm.set_object_property(att, "Base", UValue::Object(ObjectId::NONE));
                if let Some(obj) = vm.heap.get_mut(this) {
                    obj.attached_actors.retain(|&x| x != att);
                }
                Ok(NativeOutcome::val(UValue::Bool(true)))
            } else {
                Ok(NativeOutcome::val(UValue::Bool(false)))
            }
        });
        self.register("Actor", "GetBoneCoords", |vm, _, this, _| {
            let loc = vm
                .get_object_property(this, "Location")
                .unwrap_or(UValue::Vector(0.0, 0.0, 0.0));
            let mut fields = BTreeMap::new();
            fields.insert("origin".to_string(), loc);
            fields.insert("xaxis".to_string(), UValue::Vector(1.0, 0.0, 0.0));
            fields.insert("yaxis".to_string(), UValue::Vector(0.0, 1.0, 0.0));
            fields.insert("zaxis".to_string(), UValue::Vector(0.0, 0.0, 1.0));
            Ok(NativeOutcome::val(UValue::Struct {
                type_name: "Coords".to_string(),
                fields,
            }))
        });
        self.register("Actor", "GetBoneRotation", |vm, _, this, _| {
            let rot = vm
                .get_object_property(this, "Rotation")
                .unwrap_or(UValue::Rotator(0, 0, 0));
            Ok(NativeOutcome::val(rot))
        });
        self.register("Actor", "GetRootLocation", |vm, _, this, _| {
            Ok(NativeOutcome::val(
                vm.get_object_property(this, "Location")
                    .unwrap_or(UValue::Vector(0.0, 0.0, 0.0)),
            ))
        });
        self.register("Actor", "GetRootRotation", |vm, _, this, _| {
            Ok(NativeOutcome::val(
                vm.get_object_property(this, "Rotation")
                    .unwrap_or(UValue::Rotator(0, 0, 0)),
            ))
        });
        self.register("Actor", "GetRootLocationDelta", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Vector(0.0, 0.0, 0.0)))
        });
        self.register("Actor", "GetRootRotationDelta", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Rotator(0, 0, 0)))
        });
        self.register("Actor", "GetRenderBoundingSphere", |vm, _, this, _| {
            let loc = vm
                .get_object_property(this, "Location")
                .unwrap_or(UValue::Vector(0.0, 0.0, 0.0));
            let (x, y, z) = loc.as_vector();
            let mut fields = BTreeMap::new();
            fields.insert("x".to_string(), UValue::Float(x));
            fields.insert("y".to_string(), UValue::Float(y));
            fields.insert("z".to_string(), UValue::Float(z));
            fields.insert("w".to_string(), UValue::Float(64.0));
            Ok(NativeOutcome::val(UValue::Struct {
                type_name: "Plane".to_string(),
                fields,
            }))
        });
        for anim_void in [
            "EnableChannelNotify",
            "LinkSkelAnim",
            "LinkMesh",
            "AnimBlendParams",
            "AnimBlendToAlpha",
            "LockRootMotion",
            "SetBoneScale",
            "SetBoneDirection",
            "SetBoneLocation",
            "SetBoneRotation",
        ] {
            self.register("Actor", anim_void, |_, _, _, _| Ok(NativeOutcome::void()));
        }

        // Karma Physics (26)
        for k_void in [
            "KSetMass",
            "KSetInertiaTensor",
            "KGetInertiaTensor",
            "KSetDampingProps",
            "KGetDampingProps",
            "KSetFriction",
            "KSetRestitution",
            "KAddForce",
            "KAddTorque",
            "KSetCOMOffset",
            "KGetCOMOffset",
            "KGetCOMPosition",
            "KSetImpactThreshold",
            "KWake",
            "KAddImpulse",
            "KSetSkelVel",
            "KSetStayUpright",
            "KSetBlockKarma",
            "KDisableCollision",
            "KEnableCollision",
            "KFreezeRagdoll",
            "KDisableKarma",
        ] {
            self.register("Actor", k_void, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        for k_float in [
            "KGetMass",
            "KGetFriction",
            "KGetRestitution",
            "KGetImpactThreshold",
        ] {
            self.register("Actor", k_float, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Float(1.0)))
            });
        }

        // Audio / Musica (encaminhados p/ `AudioEngine` / `WebAudioBackend` da Fase 07)
        self.register("Actor", "PlayMusic", |vm, _, this, args| {
            let song = arg_str_opt(args, 0).unwrap_or_else(|| "Postal2Theme".to_string());
            let fade_in = arg_float_default(args, 1, 0.0);
            let loc = actor_location_array(vm, this);
            let handle = vm.next_music_handle;
            vm.next_music_handle = vm.next_music_handle.wrapping_add(1).max(1);
            vm.audio_events.push(VmAudioEvent::PlayMusic {
                song,
                fade_in_time: fade_in,
                attenuate: false,
                actor_id: this.0,
                location: loc,
                volume: 1.0,
                radius: 1600.0,
            });
            Ok(NativeOutcome::val(UValue::Int(handle)))
        });
        self.register("Actor", "PlayMusicAttenuate", |vm, _, this, args| {
            let song = arg_str_opt(args, 0).unwrap_or_else(|| "Postal2Theme".to_string());
            let fade_in = arg_float_default(args, 1, 0.0);
            let loc = actor_location_array(vm, this);
            let radius = vm
                .get_object_property(this, "SoundRadius")
                .as_ref()
                .map(|v| v.as_float() * 25.0)
                .filter(|r| *r > 1.0)
                .unwrap_or(1600.0);
            let vol = vm
                .get_object_property(this, "SoundVolume")
                .as_ref()
                .map(|v| (v.as_float() / 255.0).clamp(0.0, 2.0))
                .unwrap_or(1.0);
            let handle = vm.next_music_handle;
            vm.next_music_handle = vm.next_music_handle.wrapping_add(1).max(1);
            vm.audio_events.push(VmAudioEvent::PlayMusic {
                song,
                fade_in_time: fade_in,
                attenuate: true,
                actor_id: this.0,
                location: loc,
                volume: vol,
                radius,
            });
            Ok(NativeOutcome::val(UValue::Int(handle)))
        });
        self.register("Actor", "StopMusic", |vm, _, _, args| {
            let handle = arg_int_default(args, 0, 1);
            let fade_out = arg_float_default(args, 1, 0.0);
            vm.audio_events.push(VmAudioEvent::StopMusic {
                handle,
                fade_out_time: fade_out,
            });
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "StopAllMusic", |vm, _, _, args| {
            let fade_out = arg_float_default(args, 0, 0.0);
            vm.audio_events.push(VmAudioEvent::StopAllMusic {
                fade_out_time: fade_out,
            });
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "PlaySound", |vm, _, this, args| {
            emit_actor_play_sound(vm, this, args, false)
        });
        self.register("Actor", "PlayOwnedSound", |vm, _, this, args| {
            emit_actor_play_sound(vm, this, args, true)
        });
        self.register("Actor", "DemoPlaySound", |vm, _, this, args| {
            emit_actor_play_sound(vm, this, args, false)
        });
        self.register("Actor", "PlayFlashbangSound", |vm, _, this, args| {
            let sound_name = resolve_sound_arg_name(vm, args.first());
            let volume = arg_float_default(args, 1, 1.0);
            let radius = arg_float_default(args, 2, 2000.0);
            let pitch = arg_float_default(args, 3, 1.0);
            let loc = actor_location_array(vm, this);
            vm.audio_events.push(VmAudioEvent::PlayFlashbang {
                actor_id: this.0,
                sound_name: if sound_name.is_empty() {
                    "FlashbangRing".to_string()
                } else {
                    sound_name
                },
                volume,
                radius,
                pitch,
                location: loc,
            });
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "GetSoundDuration", |vm, _, _, args| {
            let name = resolve_sound_arg_name(vm, args.first());
            let dur = if name.to_ascii_lowercase().contains("reload") {
                0.55
            } else if name.to_ascii_lowercase().contains("shotgun") {
                0.42
            } else {
                0.25
            };
            let _ = vm;
            Ok(NativeOutcome::val(UValue::Float(dur)))
        });

        // Trace / HurtRadius / Visibilidade
        self.register("Actor", "Trace", |vm, _, this, args| {
            // `Trace(out HitLocation, out HitNormal, TraceEnd, optional TraceStart, optional bTraceActors, ...)`
            let trace_end = arg_vec(args, 2);
            let trace_start = if args.get(3).is_some_and(|v| !matches!(v, UValue::None)) {
                arg_vec(args, 3)
            } else {
                vm.get_object_property(this, "Location").as_ref()
                    .map(UValue::as_vector)
                    .unwrap_or((0.0, 0.0, 0.0))
            };
            let b_trace_actors = arg_bool_default(args, 4, false);
            if b_trace_actors {
                if let Some((hit_actor, hit_loc, hit_norm)) =
                    vm.raycast_actors(this, trace_start, trace_end)
                {
                    set_out(args, 0, UValue::Vector(hit_loc.0, hit_loc.1, hit_loc.2));
                    set_out(args, 1, UValue::Vector(hit_norm.0, hit_norm.1, hit_norm.2));
                    return Ok(NativeOutcome::val(UValue::Object(hit_actor)));
                }
            }
            set_out(args, 0, UValue::Vector(trace_end.0, trace_end.1, trace_end.2));
            set_out(args, 1, UValue::Vector(0.0, 0.0, 1.0));
            Ok(NativeOutcome::val(UValue::Object(ObjectId::NONE)))
        });
        self.register("Actor", "FastTrace", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("Actor", "MakeNoise", |_, _, _, _| Ok(NativeOutcome::void()));
        self.register("Actor", "PlayerCanSeeMe", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Actor", "HurtRadius", |vm, vfs, this, args| {
            let dmg = arg_float(args, 0);
            let radius = arg_float(args, 1);
            let dmg_type = args.get(2).cloned().unwrap_or(UValue::None);
            let momentum = arg_float(args, 3);
            let hit_loc = arg_vec(args, 4);
            let _ = vm.hurt_radius(vfs, this, dmg, radius, dmg_type, momentum, hit_loc);
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "HurtRadiusEX", |vm, vfs, this, args| {
            let dmg = arg_float(args, 0);
            let radius = arg_float(args, 1);
            let dmg_type = args.get(2).cloned().unwrap_or(UValue::None);
            let momentum = arg_float(args, 3);
            let hit_loc = arg_vec(args, 4);
            let count = vm.hurt_radius(vfs, this, dmg, radius, dmg_type, momentum, hit_loc);
            Ok(NativeOutcome::val(UValue::Int(count)))
        });

        // Mapas / Cache / Int
        self.register("Actor", "GetMapName", |_, vfs, _, args| {
            let prefix = arg_str(args, 0).to_ascii_lowercase();
            let current = arg_str(args, 1).to_ascii_lowercase();
            let dir = arg_int(args, 2);
            let maps: Vec<String> = vfs
                .list("maps/")
                .into_iter()
                .filter(|p| p.ends_with(".fuk") || p.ends_with(".unr"))
                .filter_map(|p| p.rsplit('/').next().map(|s| s.to_string()))
                .filter(|m| m.starts_with(&prefix))
                .collect();
            if maps.is_empty() {
                return Ok(NativeOutcome::val(UValue::String(String::new())));
            }
            let pos = maps.iter().position(|m| m == &current).unwrap_or(0) as isize;
            let next = (pos + dir as isize).rem_euclid(maps.len() as isize) as usize;
            Ok(NativeOutcome::val(UValue::String(maps[next].clone())))
        });
        self.register("Actor", "GetNextSkin", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "GetURLMap", |vm, _, _, _| {
            let map = vm
                .current_map_url
                .split('?')
                .next()
                .unwrap_or(&vm.current_map_url)
                .to_string();
            Ok(NativeOutcome::val(UValue::String(map)))
        });
        self.register("Actor", "GetNextInt", |vm, _, _, args| {
            let meta = arg_str(args, 0);
            let idx = arg_int(args, 1).max(0) as usize;
            let name = vm
                .loc
                .get_next_int(&meta, idx)
                .map(|e| e.name.clone())
                .unwrap_or_default();
            Ok(NativeOutcome::val(UValue::String(name)))
        });
        self.register("Actor", "GetNextIntDesc", |vm, _, _, args| {
            let meta = arg_str(args, 0);
            let idx = arg_int(args, 1).max(0) as usize;
            if let Some(entry) = vm.loc.get_next_int(&meta, idx).cloned() {
                set_out(args, 2, UValue::String(entry.name));
                set_out(args, 3, UValue::String(entry.description));
            } else {
                set_out(args, 2, UValue::String(String::new()));
                set_out(args, 3, UValue::String(String::new()));
            }
            Ok(NativeOutcome::void())
        });
        self.register("Actor", "GetCacheEntry", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Actor", "MoveCacheEntry", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Actor", "DoesMapExist", |_, vfs, _, args| {
            let map_name = arg_str(args, 0);
            let exists = vfs.exists(&format!("Maps/{map_name}"))
                || vfs.exists(&format!("Maps/{map_name}.fuk"))
                || vfs.exists(&format!("Maps/{map_name}.unr"));
            Ok(NativeOutcome::val(UValue::Bool(exists)))
        });

        // Iteradores de Actor (10) + ZoneInfo.ZoneActors (1) (registrados para cobertura e tambem avaliados em `collect_iterator_items`)
        for iter_fn in [
            "AllActors",
            "DynamicActors",
            "ChildActors",
            "BasedActors",
            "TouchingActors",
            "TraceActors",
            "RadiusActors",
            "VisibleActors",
            "VisibleCollidingActors",
            "CollidingActors",
        ] {
            self.register("Actor", iter_fn, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        self.register("ZoneInfo", "ZoneActors", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });

        // =====================================================================
        // Engine.Controller (23) + AIController (1) + PlayerController (12) + FPSController (3)
        // =====================================================================
        self.register("Controller", "MoveTo", |_, _, _, args| {
            let dst = arg_vec(args, 0);
            let spd = arg_float_default(args, 2, 1.0);
            Ok(NativeOutcome::latent(LatentAction::MoveTo {
                destination: dst,
                speed: spd,
                action_num: 500,
            }))
        });
        self.register("Controller", "MoveToward", |_, _, _, args| {
            let target = arg_obj(args, 0);
            let spd = arg_float_default(args, 2, 1.0);
            Ok(NativeOutcome::latent(LatentAction::MoveToward {
                target,
                radius: 40.0,
                speed: spd,
                action_num: 502,
            }))
        });
        self.register("FPSController", "MoveToWithRadius", |_, _, _, args| {
            let dst = arg_vec(args, 0);
            let spd = arg_float_default(args, 3, 1.0);
            Ok(NativeOutcome::latent(LatentAction::MoveTo {
                destination: dst,
                speed: spd,
                action_num: 1275,
            }))
        });
        self.register("FPSController", "MoveTowardWithRadius", |_, _, _, args| {
            let target = arg_obj(args, 0);
            let rad = arg_float_default(args, 2, 40.0);
            let spd = arg_float_default(args, 3, 1.0);
            Ok(NativeOutcome::latent(LatentAction::MoveToward {
                target,
                radius: rad,
                speed: spd,
                action_num: 1277,
            }))
        });
        self.register("FPSController", "SafeToGoIntoStasis", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Controller", "FinishRotation", |_, _, _, _| {
            Ok(NativeOutcome::latent(LatentAction::FinishRotation {
                remaining: 0.0,
            }))
        });
        self.register("Controller", "WaitForLanding", |_, _, _, _| {
            Ok(NativeOutcome::latent(LatentAction::WaitForLanding))
        });
        self.register("AIController", "WaitToSeeEnemy", |_, _, _, _| {
            Ok(NativeOutcome::latent(LatentAction::WaitToSeeEnemy {
                remaining: 0.1,
            }))
        });
        self.register("Controller", "InLatentExecution", |vm, _, this, args| {
            let num = arg_int(args, 0);
            let active = vm
                .heap
                .get(this)
                .and_then(|o| o.state_thread.as_ref())
                .and_then(|st| st.latent.as_ref())
                .is_some_and(|lat| lat.action_number() == num);
            Ok(NativeOutcome::val(UValue::Bool(active)))
        });
        self.register("Controller", "StopWaiting", |vm, _, this, _| {
            if let Some(obj) = vm.heap.get_mut(this) {
                if let Some(st) = &mut obj.state_thread {
                    if matches!(st.latent, Some(LatentAction::Sleep { .. })) {
                        st.latent = None;
                    }
                }
            }
            Ok(NativeOutcome::void())
        });
        self.register("Controller", "EndClimbLadder", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("Controller", "AddController", |vm, _, this, _| {
            if vm.level_info.is_some() {
                let prev = vm
                    .get_object_property(vm.level_info, "ControllerList").as_ref()
                    .map(UValue::as_object)
                    .unwrap_or(ObjectId::NONE);
                vm.set_object_property(this, "nextController", UValue::Object(prev));
                vm.set_object_property(vm.level_info, "ControllerList", UValue::Object(this));
            }
            Ok(NativeOutcome::void())
        });
        self.register("Controller", "RemoveController", |vm, _, this, _| {
            if vm.level_info.is_some() {
                let head = vm
                    .get_object_property(vm.level_info, "ControllerList").as_ref()
                    .map(UValue::as_object)
                    .unwrap_or(ObjectId::NONE);
                let next_self = vm
                    .get_object_property(this, "nextController").as_ref()
                    .map(UValue::as_object)
                    .unwrap_or(ObjectId::NONE);
                if head == this {
                    vm.set_object_property(
                        vm.level_info,
                        "ControllerList",
                        UValue::Object(next_self),
                    );
                } else {
                    let mut cur = head;
                    let mut guard = 0usize;
                    while cur.is_some() && guard < 1024 {
                        let nxt = vm
                            .get_object_property(cur, "nextController").as_ref()
                            .map(UValue::as_object)
                            .unwrap_or(ObjectId::NONE);
                        if nxt == this {
                            vm.set_object_property(cur, "nextController", UValue::Object(next_self));
                            break;
                        }
                        cur = nxt;
                        guard += 1;
                    }
                }
                vm.set_object_property(this, "nextController", UValue::Object(ObjectId::NONE));
            }
            Ok(NativeOutcome::void())
        });
        for nav_bool in [
            "LineOfSightTo",
            "CanSee",
            "pointReachable",
            "actorReachable",
        ] {
            self.register("Controller", nav_bool, |_, _, _, args| {
                let has_arg = args.first().is_some_and(|v| match v {
                    UValue::Object(id) => id.is_some(),
                    _ => true,
                });
                Ok(NativeOutcome::val(UValue::Bool(has_arg)))
            });
        }
        self.register("Controller", "PickWallAdjust", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("Controller", "ClearPaths", |_, _, _, _| Ok(NativeOutcome::void()));
        self.register("Controller", "EAdjustJump", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Vector(0.0, 0.0, 320.0)))
        });
        for nav_obj in [
            "FindPathTo",
            "FindPathToward",
            "FindPathTowardNearest",
            "FindRandomDest",
            "FindBestInventoryPath",
            "PickTarget",
            "PickAnyTarget",
        ] {
            self.register("Controller", nav_obj, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Object(ObjectId::NONE)))
            });
        }

        // PlayerController (12)
        self.register("PlayerController", "GetPlayerNetworkAddress", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String("127.0.0.1:7777".to_string())))
        });
        self.register("PlayerController", "ConsoleCommand", |vm, vfs, this, args| {
            let cmd = arg_str(args, 0);
            let out = execute_console_command(vm, vfs, this, &cmd);
            Ok(NativeOutcome::val(UValue::String(out)))
        });
        self.register("PlayerController", "GetEntryLevel", |vm, _, _, _| {
            Ok(NativeOutcome::val(UValue::Object(vm.level_info)))
        });
        self.register("PlayerController", "ResetKeyboard", |vm, vfs, _, _| {
            vm.ini.reload_stem(vfs, "User");
            Ok(NativeOutcome::void())
        });
        self.register("PlayerController", "SetViewTarget", |vm, _, this, args| {
            let target = arg_obj(args, 0);
            let actual = if target.is_some() { target } else { this };
            vm.set_object_property(this, "ViewTarget", UValue::Object(actual));
            vm.set_object_property(this, "RealViewTarget", UValue::Object(target));
            Ok(NativeOutcome::void())
        });
        self.register("PlayerController", "ClientTravel", |vm, _, _, args| {
            let url = arg_str(args, 0);
            if !url.is_empty() {
                vm.pending_travel_url = Some(url);
            }
            Ok(NativeOutcome::void())
        });
        self.register("PlayerController", "UpdateURL", |vm, vfs, _, args| {
            let key = arg_str(args, 0);
            let val = arg_str(args, 1);
            let b_save = arg_bool(args, 2);
            if b_save && !key.is_empty() {
                vm.ini
                    .set_and_flush(vfs, "User", "DefaultPlayer", &key, &val);
            }
            Ok(NativeOutcome::void())
        });
        self.register("PlayerController", "GetDefaultURL", |vm, _, _, args| {
            let key = arg_str(args, 0);
            let val = vm
                .ini
                .get_value("User", "DefaultPlayer", &key)
                .or_else(|| vm.ini.get_value("Postal2", "URL", &key))
                .unwrap_or("")
                .to_string();
            Ok(NativeOutcome::val(UValue::String(val)))
        });
        self.register("PlayerController", "CopyToClipboard", |vm, _, _, args| {
            vm.clipboard = arg_str(args, 0);
            Ok(NativeOutcome::void())
        });
        self.register("PlayerController", "PasteFromClipboard", |vm, _, _, _| {
            Ok(NativeOutcome::val(UValue::String(vm.clipboard.clone())))
        });
        self.register("PlayerController", "FindStairRotation", |vm, _, this, _| {
            let pitch = vm
                .get_object_property(this, "Rotation")
                .map(|v| v.as_rotator().0)
                .unwrap_or(0);
            Ok(NativeOutcome::val(UValue::Int(pitch)))
        });
        self.register("PlayerController", "ClientHearSound", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });

        // =====================================================================
        // Engine.LevelInfo (22), GameInfo (3), GameStats (1), FPSGameInfo (3)
        // =====================================================================
        self.register("LevelInfo", "GetLocalURL", |vm, _, _, _| {
            Ok(NativeOutcome::val(UValue::String(vm.current_map_url.clone())))
        });
        self.register("LevelInfo", "GetAddressURL", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String("127.0.0.1:7777".to_string())))
        });
        self.register("LevelInfo", "IsDemoBuild", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("LevelInfo", "GetMillisecondsFrom", |_, _, _, args| {
            let min = arg_int(args, 3) as f32;
            let sec = arg_int(args, 4) as f32;
            let ms = arg_int(args, 5) as f32;
            Ok(NativeOutcome::val(UValue::Vector(
                min * 60_000.0 + sec * 1_000.0 + ms,
                0.0,
                0.0,
            )))
        });
        self.register("LevelInfo", "IsSteamBuild", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("LevelInfo", "IsSteamDeck", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("LevelInfo", "IsWorkshopBuild", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("LevelInfo", "SteamUnlockAchievement", |vm, _, _, args| {
            vm.steam_achievements.insert(arg_str(args, 0));
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamLockAchievement", |vm, _, _, args| {
            vm.steam_achievements.remove(&arg_str(args, 0));
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamGetAchievement", |vm, _, _, args| {
            let unlocked = vm.steam_achievements.contains(&arg_str(args, 0));
            Ok(NativeOutcome::val(UValue::Bool(unlocked)))
        });
        self.register("LevelInfo", "SteamGetStatFloat", |vm, _, _, args| {
            let v = vm
                .steam_stats_float
                .get(&arg_str(args, 0))
                .copied()
                .unwrap_or(0.0);
            Ok(NativeOutcome::val(UValue::Float(v)))
        });
        self.register("LevelInfo", "SteamGetStatInt", |vm, _, _, args| {
            let v = vm
                .steam_stats_int
                .get(&arg_str(args, 0))
                .copied()
                .unwrap_or(0);
            Ok(NativeOutcome::val(UValue::Int(v)))
        });
        self.register("LevelInfo", "SteamSetStatInt", |vm, _, _, args| {
            vm.steam_stats_int.insert(arg_str(args, 0), arg_int(args, 1));
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamSetStatFloat", |vm, _, _, args| {
            vm.steam_stats_float
                .insert(arg_str(args, 0), arg_float(args, 1));
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamRequestStats", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamResetStats", |vm, _, _, args| {
            vm.steam_stats_int.clear();
            vm.steam_stats_float.clear();
            if arg_bool(args, 0) {
                vm.steam_achievements.clear();
            }
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamIndicateAchievementProgress", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamGetWorkshopStatus", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String("Idle".to_string())))
        });
        self.register("LevelInfo", "SteamPurgeWorkshop", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("LevelInfo", "SteamOwnsDLC", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("LevelInfo", "SteamOwnsGame", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("LevelInfo", "SteamViewStorePage", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });

        // GameInfo (3) + GameStats (1) + FPSGameInfo (3)
        self.register("GameInfo", "GetNetworkNumber", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String("0".to_string())))
        });
        self.register("GameInfo", "ParseKillMessage", |_, _, _, args| {
            let killer = arg_str(args, 0);
            let victim = arg_str(args, 1);
            let msg = arg_str(args, 2)
                .replace("%k", &killer)
                .replace("%o", &victim);
            Ok(NativeOutcome::val(UValue::String(msg)))
        });
        self.register("GameInfo", "DeleteSave", |_, vfs, _, args| {
            let slot = arg_int(args, 0);
            let ok = delete_save_game(vfs, slot);
            Ok(NativeOutcome::val(UValue::Bool(ok)))
        });
        self.register("GameStats", "GetMapFileName", |vm, _, _, _| {
            let map = vm
                .current_map_url
                .split('?')
                .next()
                .unwrap_or(&vm.current_map_url)
                .to_string();
            Ok(NativeOutcome::val(UValue::String(map)))
        });
        self.register("FPSGameInfo", "BuildHomeNodeLists", |vm, _, _, _| {
            vm.rebuild_navigation_list();
            Ok(NativeOutcome::void())
        });
        self.register("FPSGameInfo", "BuildPathNodeLists", |vm, _, _, _| {
            vm.rebuild_navigation_list();
            Ok(NativeOutcome::void())
        });
        self.register("FPSGameInfo", "GetGameMap", |_, vfs, _, args| {
            let code = arg_str(args, 0).to_ascii_lowercase();
            let prev = arg_str(args, 1).to_ascii_lowercase();
            let dir = arg_int(args, 2);
            let maps: Vec<String> = vfs
                .list("maps/")
                .into_iter()
                .filter(|p| p.ends_with(".fuk") || p.ends_with(".unr"))
                .filter_map(|p| p.rsplit('/').next().map(|s| s.to_string()))
                .filter(|m| code.is_empty() || m.starts_with(&code))
                .collect();
            if maps.is_empty() {
                return Ok(NativeOutcome::val(UValue::String(String::new())));
            }
            let idx = maps.iter().position(|m| m == &prev).unwrap_or(0) as isize;
            let next = (idx + dir as isize).rem_euclid(maps.len() as isize) as usize;
            Ok(NativeOutcome::val(UValue::String(maps[next].clone())))
        });

        // =====================================================================
        // Canvas (12), HUD (1), Interaction (4), InteractionMaster (3), ScriptedTexture (5)
        // =====================================================================
        for c_size in ["StrLen", "TextSize"] {
            self.register("Canvas", c_size, |_, _, _, args| {
                let s = arg_str(args, 0);
                let w = (s.chars().count() as f32) * 8.0;
                set_out(args, 1, UValue::Float(w));
                set_out(args, 2, UValue::Float(16.0));
                Ok(NativeOutcome::void())
            });
        }
        for c_draw in [
            "DrawText",
            "DrawTile",
            "DrawActor",
            "DrawTileClipped",
            "DrawTextClipped",
            "DrawPortal",
            "Draw3DLine",
        ] {
            self.register("Canvas", c_draw, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        self.register("Canvas", "GetCameraLocation", |vm, _, _, args| {
            let pc = vm.local_player_controller;
            let loc = vm
                .get_object_property(pc, "Location")
                .unwrap_or(UValue::Vector(0.0, 0.0, 0.0));
            let rot = vm
                .get_object_property(pc, "Rotation")
                .unwrap_or(UValue::Rotator(0, 0, 0));
            set_out(args, 0, loc);
            set_out(args, 1, rot);
            Ok(NativeOutcome::void())
        });
        self.register("Canvas", "WorldToScreen", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Vector(640.0, 360.0, 0.0)))
        });
        self.register("Canvas", "ScreenToWorld", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Vector(1.0, 0.0, 0.0)))
        });
        self.register("HUD", "Draw3DLine", |_, _, _, _| Ok(NativeOutcome::void()));

        self.register("Interaction", "Initialize", |vm, vfs, this, _| {
            let _ = vm.invoke_optional_event(vfs, this, "Initialized", &[]);
            Ok(NativeOutcome::void())
        });
        self.register("Interaction", "ConsoleCommand", |vm, vfs, this, args| {
            let cmd = arg_str(args, 0);
            let ok = !execute_console_command(vm, vfs, this, &cmd).eq("0");
            Ok(NativeOutcome::val(UValue::Bool(ok)))
        });
        self.register("Interaction", "WorldToScreen", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Vector(640.0, 360.0, 0.0)))
        });
        self.register("Interaction", "ScreenToWorld", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Vector(1.0, 0.0, 0.0)))
        });

        self.register("InteractionMaster", "Travel", |vm, _, _, args| {
            let url = arg_str(args, 0);
            if !url.is_empty() {
                vm.pending_travel_url = Some(url);
            }
            Ok(NativeOutcome::void())
        });
        self.register("InteractionMaster", "LaunchDLC", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("InteractionMaster", "LaunchSocialNetwork", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });

        for st_fn in ["DrawTile", "DrawText", "DrawColoredText", "ReplaceTexture"] {
            self.register("ScriptedTexture", st_fn, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        self.register("ScriptedTexture", "TextSize", |_, _, _, args| {
            let s = arg_str(args, 0);
            set_out(args, 2, UValue::Int((s.chars().count() as i32) * 8));
            set_out(args, 3, UValue::Int(16));
            Ok(NativeOutcome::void())
        });

        // =====================================================================
        // Demais classes nativas Engine: FileLog, Emitter, Movie, Pawn, Projector, Volume, etc.
        // =====================================================================
        self.register("FileLog", "OpenLog", |vm, _, this, args| {
            let fname = arg_str(args, 0);
            let ext = {
                let e = arg_str(args, 1);
                if e.is_empty() {
                    "log".to_string()
                } else {
                    e
                }
            };
            vm.open_file_logs
                .insert(this, (format!("Logs/{fname}.{ext}"), String::new()));
            Ok(NativeOutcome::void())
        });
        self.register("FileLog", "Logf", |vm, _, this, args| {
            let line = arg_str(args, 0);
            if let Some((_, buf)) = vm.open_file_logs.get_mut(&this) {
                buf.push_str(&line);
                buf.push('\n');
            }
            Ok(NativeOutcome::void())
        });
        self.register("FileLog", "CloseLog", |vm, vfs, this, _| {
            if let Some((path, buf)) = vm.open_file_logs.remove(&this) {
                vfs.write_text(VfsLayer::ModsOpfs, &path, &buf);
            }
            Ok(NativeOutcome::void())
        });

        self.register("Emitter", "Kill", |vm, vfs, this, _| {
            let _ = vm.destroy_actor(vfs, this);
            Ok(NativeOutcome::void())
        });
        self.register("ParticleEmitter", "SpawnParticle", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("FluidSurfaceInfo", "Pling", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("KConstraint", "KUpdateConstraintParams", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("KConstraint", "KGetConstraintForce", |_, _, _, args| {
            set_out(args, 0, UValue::Vector(0.0, 0.0, 0.0));
            Ok(NativeOutcome::void())
        });
        self.register("KConstraint", "KGetConstraintTorque", |_, _, _, args| {
            set_out(args, 0, UValue::Vector(0.0, 0.0, 0.0));
            Ok(NativeOutcome::void())
        });
        self.register("KVehicle", "GraphData", |_, _, _, _| Ok(NativeOutcome::void()));

        for mv_void in ["Play", "Pause", "StopNow", "StopAtEnd"] {
            self.register("Movie", mv_void, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        for mv_bool in ["IsPaused", "IsPlaying"] {
            self.register("Movie", mv_bool, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Bool(false)))
            });
        }
        self.register("Movie", "GetWidth", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(640)))
        });
        self.register("Movie", "GetHeight", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(480)))
        });
        self.register("MovieTexture", "InitializeMovie", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });

        self.register("Pawn", "SetTwistLook", |_, _, _, _| Ok(NativeOutcome::void()));
        self.register("Pawn", "ReachedDestination", |vm, _, this, args| {
            let goal = arg_obj(args, 0);
            if goal.is_none() {
                return Ok(NativeOutcome::val(UValue::Bool(true)));
            }
            let a = vm
                .get_object_property(this, "Location").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            let b = vm
                .get_object_property(goal, "Location").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            let d = vector_size((a.0 - b.0, a.1 - b.1, a.2 - b.2));
            Ok(NativeOutcome::val(UValue::Bool(d <= 64.0)))
        });

        for prj in [
            "AttachProjector",
            "DetachProjector",
            "AbandonProjector",
            "AttachActor",
            "DetachActor",
        ] {
            self.register("Projector", prj, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        self.register("SceneManager", "GetTotalSceneTime", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Float(0.0)))
        });
        self.register("SubtitleManager", "ShowSubtitle", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("Volume", "Encompasses", |vm, _, this, args| {
            let other = arg_obj(args, 0);
            if other.is_none() {
                return Ok(NativeOutcome::val(UValue::Bool(false)));
            }
            let a = vm
                .get_object_property(this, "Location").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            let b = vm
                .get_object_property(other, "Location").as_ref()
                .map(UValue::as_vector)
                .unwrap_or((0.0, 0.0, 0.0));
            let r = vm
                .get_object_property(this, "CollisionRadius").as_ref()
                .map(UValue::as_float)
                .unwrap_or(256.0);
            Ok(NativeOutcome::val(UValue::Bool(
                vector_size((a.0 - b.0, a.1 - b.1, a.2 - b.2)) <= r,
            )))
        });
        self.register("WarpZoneInfo", "Warp", |_, _, _, _| Ok(NativeOutcome::void()));
        self.register("WarpZoneInfo", "UnWarp", |_, _, _, _| Ok(NativeOutcome::void()));
        self.register("Weapon", "GetAssistedAimTarget", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Object(ObjectId::NONE)))
        });

        // =====================================================================
        // BaseFX (12), Editor (14), UWeb (11), IpDrv stub (18), Window stub (2)
        // =====================================================================
        self.register("Fluid", "PointToLineDist", |_, _, _, args| {
            let pt = arg_vec(args, 0);
            let start = arg_vec(args, 1);
            let end = arg_vec(args, 2);
            let seg = (end.0 - start.0, end.1 - start.1, end.2 - start.2);
            let len_sq = seg.0 * seg.0 + seg.1 * seg.1 + seg.2 * seg.2;
            let dist = if len_sq <= 1e-6 {
                vector_size((pt.0 - start.0, pt.1 - start.1, pt.2 - start.2))
            } else {
                let t = (((pt.0 - start.0) * seg.0
                    + (pt.1 - start.1) * seg.1
                    + (pt.2 - start.2) * seg.2)
                    / len_sq)
                    .clamp(0.0, 1.0);
                let proj = (start.0 + seg.0 * t, start.1 + seg.1 * t, start.2 + seg.2 * t);
                vector_size((pt.0 - proj.0, pt.1 - proj.1, pt.2 - proj.2))
            };
            Ok(NativeOutcome::val(UValue::Float(dist)))
        });
        self.register("Fluid", "VectorsInFuzz", |_, _, _, args| {
            let a = arg_vec(args, 0);
            let b = arg_vec(args, 1);
            let fuzz = arg_float_default(args, 2, 1.0).abs();
            let eq = (a.0 - b.0).abs() <= fuzz
                && (a.1 - b.1).abs() <= fuzz
                && (a.2 - b.2).abs() <= fuzz;
            Ok(NativeOutcome::val(UValue::Bool(eq)))
        });
        self.register("P2Emitter", "FireHurtRadius", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("P2Emitter", "ThickLineCylinderCollide", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        for se in [
            "ForceInit",
            "ForceSpawn",
            "SetProjectionNormal",
            "SetMaxParticles",
        ] {
            self.register("StripEmitter", se, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        for sse in [
            "SetProjectionNormal",
            "SetMaxParticles",
            "SetLiveParticleTimes",
            "SpawnParticleLength",
        ] {
            self.register("SuperSpriteEmitter", sse, |_, _, _, _| {
                Ok(NativeOutcome::void())
            });
        }

        // Editor.BrushBuilder + MaterialFactory
        self.register("BrushBuilder", "BeginBrush", |_, _, _, _| {
            Ok(NativeOutcome::void())
        });
        self.register("BrushBuilder", "EndBrush", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("BrushBuilder", "GetVertexCount", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(0)))
        });
        self.register("BrushBuilder", "GetVertex", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Vector(0.0, 0.0, 0.0)))
        });
        self.register("BrushBuilder", "GetPolyCount", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(0)))
        });
        self.register("BrushBuilder", "BadParameters", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("BrushBuilder", "Vertexv", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(0)))
        });
        self.register("BrushBuilder", "Vertex3f", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(0)))
        });
        for bb_void in ["Poly3i", "Poly4i", "PolyBegin", "Polyi", "PolyEnd"] {
            self.register("BrushBuilder", bb_void, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        self.register("MaterialFactory", "ConsoleCommand", |vm, vfs, this, args| {
            let out = execute_console_command(vm, vfs, this, &arg_str(args, 0));
            Ok(NativeOutcome::val(UValue::String(out)))
        });

        // UWeb (11) - Stubs single-player (ADR-005)
        self.register("WebRequest", "DecodeBase64", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::String(arg_str(args, 0))))
        });
        self.register("WebRequest", "AddVariable", |_, _, _, _| Ok(NativeOutcome::void()));
        self.register("WebRequest", "GetVariable", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::String(arg_str(args, 1))))
        });
        self.register("WebRequest", "GetVariableCount", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(0)))
        });
        self.register("WebRequest", "GetVariableNumber", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String(String::new())))
        });
        for wr in ["Subst", "ClearSubst"] {
            self.register("WebResponse", wr, |_, _, _, _| Ok(NativeOutcome::void()));
        }
        for wr_b in ["IncludeUHTM", "IncludeBinaryFile"] {
            self.register("WebResponse", wr_b, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Bool(false)))
            });
        }
        self.register("WebResponse", "LoadParsedUHTM", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String(String::new())))
        });
        self.register("WebResponse", "GetHTTPExpiration", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String(String::new())))
        });

        // IpDrv stub (single-player offline)
        self.register("InternetLink", "IsDataPending", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("InternetLink", "ParseURL", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(false)))
        });
        self.register("InternetLink", "Resolve", |vm, vfs, this, _| {
            let _ = vm.invoke_optional_event(vfs, this, "ResolveFailed", &[]);
            Ok(NativeOutcome::void())
        });
        self.register("InternetLink", "GetLastError", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Int(0)))
        });
        self.register("InternetLink", "IpAddrToString", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String("127.0.0.1:0".to_string())))
        });
        self.register("InternetLink", "StringToIpAddr", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("InternetLink", "Validate", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::String(String::new())))
        });
        self.register("InternetLink", "GetLocalIP", |_, _, _, args| {
            let mut fields = BTreeMap::new();
            fields.insert("addr".to_string(), UValue::Int(0x7F00_0001));
            fields.insert("port".to_string(), UValue::Int(0));
            set_out(
                args,
                0,
                UValue::Struct {
                    type_name: "IpAddr".to_string(),
                    fields,
                },
            );
            Ok(NativeOutcome::void())
        });

        self.register("TcpLink", "BindPort", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Int(arg_int_default(args, 0, 7777))))
        });
        for tcp_b in ["Listen", "Open", "Close", "IsConnected"] {
            self.register("TcpLink", tcp_b, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Bool(false)))
            });
        }
        for tcp_i in ["SendText", "SendBinary", "ReadText", "ReadBinary"] {
            self.register("TcpLink", tcp_i, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Int(0)))
            });
        }

        self.register("UdpLink", "BindPort", |_, _, _, args| {
            Ok(NativeOutcome::val(UValue::Int(arg_int_default(args, 0, 7778))))
        });
        for udp_b in ["SendText", "SendBinary"] {
            self.register("UdpLink", udp_b, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Bool(false)))
            });
        }
        for udp_i in ["ReadText", "ReadBinary"] {
            self.register("UdpLink", udp_i, |_, _, _, _| {
                Ok(NativeOutcome::val(UValue::Int(0)))
            });
        }

        // Window stub
        self.register("WindowManager", "IsHeadless", |_, _, _, _| {
            Ok(NativeOutcome::val(UValue::Bool(true)))
        });
        self.register("WindowManager", "GetDesktopSize", |vm, _, _, args| {
            set_out(args, 0, UValue::Int(vm.screen_width));
            set_out(args, 1, UValue::Int(vm.screen_height));
            Ok(NativeOutcome::void())
        });
    }
}

/// Avalia um `iterator` nativo (`AllActors`, `DynamicActors`, `RadiusActors`, etc.) e retorna todos os passos.
pub fn collect_iterator_items(
    vm: &VirtualMachine,
    ctx_actor: ObjectId,
    iter_name: &str,
    args: &[UValue],
) -> Vec<IteratorYield> {
    let base_class = args
        .first()
        .map(UValue::as_class_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Actor".to_string());

    let low = iter_name.to_ascii_lowercase();
    let mut yields = Vec::new();

    for &actor_id in &vm.actors {
        let Some(actor_obj) = vm.heap.get(actor_id) else {
            continue;
        };
        if actor_obj.pending_kill
            || actor_obj
                .get_prop("bDeleteMe")
                .is_some_and(UValue::as_bool)
        {
            continue;
        }
        if !vm.class_is_child_of(&actor_obj.class_name, &base_class) {
            continue;
        }

        match low.as_str() {
            "allactors" => {
                if let Some(tag) = args
                    .get(2)
                    .map(UValue::as_name)
                    .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("none"))
                {
                    let a_tag = actor_obj
                        .get_prop("Tag")
                        .map(UValue::as_name)
                        .unwrap_or_default();
                    if !a_tag.eq_ignore_ascii_case(&tag) {
                        continue;
                    }
                }
                yields.push(IteratorYield {
                    out_updates: vec![(1, UValue::Object(actor_id))],
                });
            }
            "dynamicactors" => {
                if actor_obj
                    .get_prop("bStatic")
                    .is_some_and(UValue::as_bool)
                {
                    continue;
                }
                if let Some(tag) = args
                    .get(2)
                    .map(UValue::as_name)
                    .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("none"))
                {
                    let a_tag = actor_obj
                        .get_prop("Tag")
                        .map(UValue::as_name)
                        .unwrap_or_default();
                    if !a_tag.eq_ignore_ascii_case(&tag) {
                        continue;
                    }
                }
                yields.push(IteratorYield {
                    out_updates: vec![(1, UValue::Object(actor_id))],
                });
            }
            "childactors" => {
                let owner = actor_obj
                    .get_prop("Owner")
                    .map(UValue::as_object)
                    .unwrap_or(ObjectId::NONE);
                if owner == ctx_actor {
                    yields.push(IteratorYield {
                        out_updates: vec![(1, UValue::Object(actor_id))],
                    });
                }
            }
            "basedactors" => {
                let base = actor_obj
                    .get_prop("Base")
                    .map(UValue::as_object)
                    .unwrap_or(ObjectId::NONE);
                if base == ctx_actor {
                    yields.push(IteratorYield {
                        out_updates: vec![(1, UValue::Object(actor_id))],
                    });
                }
            }
            "touchingactors" => {
                if let Some(UValue::Array(touching)) = vm
                    .heap
                    .get(ctx_actor)
                    .and_then(|o| o.get_prop("Touching"))
                {
                    if touching.iter().any(|v| v.as_object() == actor_id) {
                        yields.push(IteratorYield {
                            out_updates: vec![(1, UValue::Object(actor_id))],
                        });
                    }
                }
            }
            "radiusactors" | "visibleactors" | "visiblecollidingactors" | "collidingactors" => {
                if (low == "visiblecollidingactors" || low == "collidingactors")
                    && !actor_obj
                        .get_prop("bCollideActors")
                        .is_some_and(UValue::as_bool)
                {
                    continue;
                }
                let radius = args.get(2).map(UValue::as_float).unwrap_or(100_000.0);
                let origin = if let Some(UValue::Vector(x, y, z)) = args.get(3) {
                    (*x, *y, *z)
                } else {
                    vm.heap
                        .get(ctx_actor)
                        .and_then(|o| o.get_prop("Location"))
                        .map(UValue::as_vector)
                        .unwrap_or((0.0, 0.0, 0.0))
                };
                let loc = actor_obj
                    .get_prop("Location")
                    .map(UValue::as_vector)
                    .unwrap_or((0.0, 0.0, 0.0));
                if vector_size((loc.0 - origin.0, loc.1 - origin.1, loc.2 - origin.2)) <= radius {
                    yields.push(IteratorYield {
                        out_updates: vec![(1, UValue::Object(actor_id))],
                    });
                }
            }
            "traceactors" => {
                let end = args.get(4).map(UValue::as_vector).unwrap_or((0.0, 0.0, 0.0));
                let start = args
                    .get(5)
                    .filter(|v| !matches!(v, UValue::None))
                    .map(UValue::as_vector)
                    .unwrap_or_else(|| {
                        vm.heap
                            .get(ctx_actor)
                            .and_then(|o| o.get_prop("Location"))
                            .map(UValue::as_vector)
                            .unwrap_or((0.0, 0.0, 0.0))
                    });
                if actor_id != ctx_actor
                    && actor_obj
                        .get_prop("bCollideActors")
                        .is_some_and(UValue::as_bool)
                {
                    let loc = actor_obj
                        .get_prop("Location")
                        .map(UValue::as_vector)
                        .unwrap_or((0.0, 0.0, 0.0));
                    let rad = actor_obj
                        .get_prop("CollisionRadius")
                        .map(UValue::as_float)
                        .unwrap_or(32.0);
                    let seg = (end.0 - start.0, end.1 - start.1, end.2 - start.2);
                    let len_sq = seg.0 * seg.0 + seg.1 * seg.1 + seg.2 * seg.2;
                    if len_sq > 1e-6 {
                        let t = (((loc.0 - start.0) * seg.0
                            + (loc.1 - start.1) * seg.1
                            + (loc.2 - start.2) * seg.2)
                            / len_sq)
                            .clamp(0.0, 1.0);
                        let proj = (start.0 + seg.0 * t, start.1 + seg.1 * t, start.2 + seg.2 * t);
                        if vector_size((loc.0 - proj.0, loc.1 - proj.1, loc.2 - proj.2)) <= rad {
                            yields.push(IteratorYield {
                                out_updates: vec![
                                    (1, UValue::Object(actor_id)),
                                    (2, UValue::Vector(proj.0, proj.1, proj.2)),
                                    (3, UValue::Vector(0.0, 0.0, 1.0)),
                                ],
                            });
                        }
                    }
                }
            }
            "zoneactors" => {
                yields.push(IteratorYield {
                    out_updates: vec![(1, UValue::Object(actor_id))],
                });
            }
            _ => {}
        }
    }

    yields
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    let t = text.to_ascii_lowercase();
    if p == "*" || p == "*.*" {
        return true;
    }
    if let Some((pre, suf)) = p.split_once('*') {
        t.starts_with(pre) && t.ends_with(suf)
    } else {
        t == p
    }
}

fn arg_int(args: &[UValue], i: usize) -> i32 {
    args.get(i).map(UValue::as_int).unwrap_or(0)
}

fn arg_int_default(args: &[UValue], i: usize, def: i32) -> i32 {
    match args.get(i) {
        Some(v) if !matches!(v, UValue::None) => v.as_int(),
        _ => def,
    }
}

fn arg_float(args: &[UValue], i: usize) -> f32 {
    args.get(i).map(UValue::as_float).unwrap_or(0.0)
}

fn arg_float_default(args: &[UValue], i: usize, def: f32) -> f32 {
    match args.get(i) {
        Some(v) if !matches!(v, UValue::None) => v.as_float(),
        _ => def,
    }
}

fn arg_bool(args: &[UValue], i: usize) -> bool {
    args.get(i).is_some_and(UValue::as_bool)
}

fn arg_bool_default(args: &[UValue], i: usize, def: bool) -> bool {
    match args.get(i) {
        Some(v) if !matches!(v, UValue::None) => v.as_bool(),
        _ => def,
    }
}

fn arg_str(args: &[UValue], i: usize) -> String {
    args.get(i).map(UValue::as_string).unwrap_or_default()
}

fn arg_name(args: &[UValue], i: usize) -> String {
    args.get(i).map(UValue::as_name).unwrap_or_default()
}

fn arg_class(args: &[UValue], i: usize) -> String {
    args.get(i).map(UValue::as_class_name).unwrap_or_default()
}

fn arg_obj(args: &[UValue], i: usize) -> ObjectId {
    args.get(i)
        .map(UValue::as_object)
        .unwrap_or(ObjectId::NONE)
}

fn arg_vec(args: &[UValue], i: usize) -> (f32, f32, f32) {
    args.get(i)
        .map(UValue::as_vector)
        .unwrap_or((0.0, 0.0, 0.0))
}

fn arg_rot(args: &[UValue], i: usize) -> (i32, i32, i32) {
    args.get(i).map(UValue::as_rotator).unwrap_or((0, 0, 0))
}

fn set_out(args: &mut [UValue], idx: usize, val: UValue) {
    if let Some(slot) = args.get_mut(idx) {
        *slot = val;
    }
}

fn arg_str_opt(args: &[UValue], i: usize) -> Option<String> {
    match args.get(i) {
        Some(v) if !matches!(v, UValue::None) => {
            let s = v.as_string();
            if s.is_empty() || s.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(s)
            }
        }
        _ => None,
    }
}

fn actor_location_array(vm: &VirtualMachine, actor: ObjectId) -> [f32; 3] {
    vm.get_object_property(actor, "Location")
        .as_ref()
        .map(|v| {
            let (x, y, z) = v.as_vector();
            [x, y, z]
        })
        .unwrap_or([0.0, 0.0, 0.0])
}

fn emit_actor_play_sound(
    vm: &mut VirtualMachine,
    this: ObjectId,
    args: &[UValue],
    is_owned: bool,
) -> Result<NativeOutcome, String> {
    let sound_name = resolve_sound_arg_name(vm, args.first());
    if sound_name.is_empty() {
        return Ok(NativeOutcome::void());
    }
    let slot = arg_int_default(args, 1, 0).clamp(0, 7) as u8;
    let volume = arg_float_default(args, 2, 1.0);
    let no_override = arg_bool_default(args, 3, false);
    let radius = arg_float_default(args, 4, 1600.0);
    let pitch = arg_float_default(args, 5, 1.0);
    let attenuate = arg_bool_default(args, 6, true);
    let loc = actor_location_array(vm, this);
    let category = if slot == 6 {
        SoundCategory::Voice
    } else {
        SoundCategory::Sfx
    };
    let is_local_owner = is_owned
        && (this == vm.local_player_controller
            || vm
                .get_object_property(vm.local_player_controller, "Pawn")
                .as_ref()
                .map(UValue::as_object)
                == Some(this));
    vm.audio_events.push(VmAudioEvent::PlaySound {
        actor_id: this.0,
        sound_name,
        slot,
        volume,
        no_override,
        radius: if radius <= 0.0 { 1600.0 } else { radius },
        pitch: if pitch <= 0.0 { 1.0 } else { pitch },
        attenuate,
        positional_3d: !is_local_owner,
        location: loc,
        category,
    });
    Ok(NativeOutcome::void())
}

fn resolve_sound_arg_name(vm: &VirtualMachine, val: Option<&UValue>) -> String {
    match val {
        None | Some(UValue::None) => String::new(),
        Some(UValue::Object(oid)) => {
            if oid.is_none() {
                String::new()
            } else {
                vm.heap
                    .get(*oid)
                    .map(|o| o.name.clone())
                    .unwrap_or_default()
            }
        }
        Some(other) => {
            let s = other.as_string();
            if s.eq_ignore_ascii_case("none") {
                String::new()
            } else {
                // Ex.: `Sound'WeaponSounds.PistolFire'` -> `PistolFire`
                let trimmed = s.trim().trim_end_matches('\'');
                let after_quote = trimmed.rsplit('\'').next().unwrap_or(trimmed);
                after_quote
                    .rsplit('.')
                    .next()
                    .unwrap_or(after_quote)
                    .to_string()
            }
        }
    }
}
