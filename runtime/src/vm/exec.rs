//! Interpretador de bytecode UnrealScript, resolucao de `LValRef` e execucao de threads de estado.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::vfs::Vfs;

use super::bytecode::{ArgSpec, AssignOp, BinaryOp, BytecodeChunk, Op, UnaryOp};
use super::natives::{collect_iterator_items, IteratorYield};
use super::object::{LatentAction, PropType, UFunction};
use super::value::{
    clockwise_from, get_axes, parse_property_literal, vector_cross, vector_dot, vector_to_rotator,
    ObjectId, UValue,
};
use super::VirtualMachine;

const MAX_OPS_PER_INVOCATION: usize = 500_000;
const MAX_CALL_DEPTH: usize = 96;

#[derive(Debug, Clone)]
pub enum LValRoot {
    Local(usize),
    ObjectProp(ObjectId, String),
    ClassDefault(String, String),
    Discard,
}

#[derive(Debug, Clone)]
pub enum LValStep {
    Field(String),
    Index(usize),
}

#[derive(Debug, Clone)]
pub struct LValRef {
    pub root: LValRoot,
    pub steps: Vec<LValStep>,
}

struct ActiveIterator {
    items: Vec<IteratorYield>,
    cursor: usize,
    arg_lvals: Vec<Option<LValRef>>,
}

struct ExecFrame {
    self_id: ObjectId,
    owner_class: String,
    state_name: Option<String>,
    locals: Vec<UValue>,
    local_index: BTreeMap<String, usize>,
    vstack: Vec<UValue>,
    lstack: Vec<LValRef>,
    iter_stack: Vec<ActiveIterator>,
}

/// Resultado da execucao de um bloco de codigo (funcao ou thread de estado).
pub enum ChunkExit {
    Returned(UValue),
    Latent(usize, LatentAction),
    Stopped(usize),
}

impl VirtualMachine {
    /// Executa uma `UFunction` (nativa ou bytecode) sobre `this`.
    pub(crate) fn invoke_ufunction(
        &mut self,
        vfs: &mut Vfs,
        this: ObjectId,
        func: Rc<UFunction>,
        passed_args: &[UValue],
        caller_out_slots: &mut Vec<(usize, UValue)>,
    ) -> Result<(UValue, Option<LatentAction>), String> {
        if self.call_depth >= MAX_CALL_DEPTH {
            let msg = format!(
                "Infinite script recursion ({MAX_CALL_DEPTH} calls) in {}.{}",
                func.owner_class, func.name
            );
            self.warnings.push(msg);
            return Ok((
                func.return_type
                    .as_ref()
                    .map(PropType::default_value)
                    .unwrap_or(UValue::None),
                None,
            ));
        }

        // Verifica guarda `singular`
        let sig_key = if func.is_singular && this.is_some() {
            let k = func.name.to_ascii_lowercase();
            if let Some(obj) = self.heap.get_mut(this) {
                if obj.singular_active.contains(&k) {
                    return Ok((
                        func.return_type
                            .as_ref()
                            .map(PropType::default_value)
                            .unwrap_or(UValue::None),
                        None,
                    ));
                }
                obj.singular_active.insert(k.clone());
            }
            Some(k)
        } else {
            None
        };

        self.call_depth += 1;
        let result = self.invoke_ufunction_inner(vfs, this, &func, passed_args, caller_out_slots);
        self.call_depth = self.call_depth.saturating_sub(1);

        if let Some(k) = sig_key {
            if let Some(obj) = self.heap.get_mut(this) {
                obj.singular_active.remove(&k);
            }
        }
        result
    }

    fn invoke_ufunction_inner(
        &mut self,
        vfs: &mut Vfs,
        this: ObjectId,
        func: &Rc<UFunction>,
        passed_args: &[UValue],
        caller_out_slots: &mut Vec<(usize, UValue)>,
    ) -> Result<(UValue, Option<LatentAction>), String> {
        let mut arg_buf: Vec<UValue> = Vec::with_capacity(func.params.len().max(passed_args.len()));
        for (i, param) in func.params.iter().enumerate() {
            match passed_args.get(i) {
                Some(v) if !(param.flags.is_optional && matches!(v, UValue::None)) => {
                    arg_buf.push(coerce_to_prop_type(v.clone(), &param.prop_type));
                }
                _ => arg_buf.push(param.prop_type.default_value()),
            }
        }
        if passed_args.len() > func.params.len() {
            for extra in &passed_args[func.params.len()..] {
                arg_buf.push(extra.clone());
            }
        }

        if func.is_native {
            let Some(handler) = self
                .natives
                .lookup_hierarchy(&self.classes, &func.owner_class, &func.name)
            else {
                let err = format!(
                    "native nao implementado: {}.{}.{}",
                    func.owner_package, func.owner_class, func.name
                );
                self.script_errors.push(err.clone());
                return Err(err);
            };
            let outcome = handler(self, vfs, this, &mut arg_buf)?;
            for (idx, param) in func.params.iter().enumerate() {
                if param.flags.is_out {
                    if let Some(updated) = arg_buf.get(idx) {
                        caller_out_slots.push((idx, updated.clone()));
                    }
                }
            }
            return Ok((outcome.value, outcome.latent));
        }

        // Monta frame de variaveis locais (parametros primeiro, depois `local`)
        let mut local_index = BTreeMap::new();
        let mut locals = Vec::with_capacity(func.params.len() + func.locals.len());
        for (i, p) in func.params.iter().enumerate() {
            local_index.insert(p.name.to_ascii_lowercase(), i);
            locals.push(arg_buf[i].clone());
        }
        for l in &func.locals {
            let slot = locals.len();
            local_index.insert(l.name.to_ascii_lowercase(), slot);
            locals.push(self.default_value_with_structs(&func.owner_class, &l.prop_type));
        }

        let mut frame = ExecFrame {
            self_id: this,
            owner_class: func.owner_class.clone(),
            state_name: func.state_name.clone(),
            locals,
            local_index,
            vstack: Vec::with_capacity(16),
            lstack: Vec::with_capacity(8),
            iter_stack: Vec::new(),
        };

        let exit = self.run_bytecode_chunk(vfs, &func.code, 0, &mut frame, false)?;

        for (idx, param) in func.params.iter().enumerate() {
            if param.flags.is_out {
                if let Some(updated) = frame.locals.get(idx) {
                    caller_out_slots.push((idx, updated.clone()));
                }
            }
        }

        let ret_val = match exit {
            ChunkExit::Returned(v) => match &func.return_type {
                Some(rt) => {
                    if matches!(v, UValue::None) && !matches!(rt, PropType::Object(_) | PropType::Class(_)) {
                        rt.default_value()
                    } else {
                        coerce_to_prop_type(v, rt)
                    }
                }
                None => UValue::None,
            },
            ChunkExit::Latent(_, lat) => return Ok((UValue::None, Some(lat))),
            ChunkExit::Stopped(_) => func
                .return_type
                .as_ref()
                .map(PropType::default_value)
                .unwrap_or(UValue::None),
        };

        Ok((ret_val, None))
    }

    /// Avanca o codigo de rotulo (`Begin:`) da thread de estado ativa de um objeto.
    pub fn step_state_thread(
        &mut self,
        vfs: &mut Vfs,
        actor_id: ObjectId,
    ) -> Result<(), String> {
        let Some((code, start_pc, cls_name, st_name)) = self.heap.get(actor_id).and_then(|o| {
            let st = o.state_thread.as_ref()?;
            if st.stopped || st.latent.is_some() {
                return None;
            }
            Some((
                Rc::clone(&st.code),
                st.pc,
                o.class_name.clone(),
                st.state_name.clone(),
            ))
        }) else {
            return Ok(());
        };

        let mut frame = ExecFrame {
            self_id: actor_id,
            owner_class: cls_name,
            state_name: Some(st_name),
            locals: Vec::new(),
            local_index: BTreeMap::new(),
            vstack: Vec::new(),
            lstack: Vec::new(),
            iter_stack: Vec::new(),
        };

        let exit = self.run_bytecode_chunk(vfs, &code, start_pc, &mut frame, true)?;
        if let Some(obj) = self.heap.get_mut(actor_id) {
            if let Some(st) = &mut obj.state_thread {
                // So atualiza se `GotoState` nao tiver substituido a thread durante a execucao!
                if Rc::ptr_eq(&st.code, &code) {
                    match exit {
                        ChunkExit::Latent(next_pc, lat) => {
                            st.pc = next_pc;
                            st.latent = Some(lat);
                        }
                        ChunkExit::Stopped(_) | ChunkExit::Returned(_) => {
                            st.stopped = true;
                            st.latent = None;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn run_bytecode_chunk(
        &mut self,
        vfs: &mut Vfs,
        chunk: &Rc<BytecodeChunk>,
        mut pc: usize,
        frame: &mut ExecFrame,
        is_state_code: bool,
    ) -> Result<ChunkExit, String> {
        let ops = &chunk.ops;
        let mut executed = 0usize;

        while pc < ops.len() {
            executed += 1;
            if executed > MAX_OPS_PER_INVOCATION {
                let err = format!(
                    "limite de instrucoes excedido em {} (self={:?})",
                    frame.owner_class, frame.self_id
                );
                self.script_errors.push(err.clone());
                return Err(err);
            }

            let op = &ops[pc];
            pc += 1;

            match op {
                Op::Nop => {}
                Op::Pop => {
                    frame.vstack.pop();
                }
                Op::Dup => {
                    let top = frame.vstack.last().cloned().unwrap_or(UValue::None);
                    frame.vstack.push(top);
                }

                // Constantes
                Op::PushNone => frame.vstack.push(UValue::None),
                Op::PushBool(b) => frame.vstack.push(UValue::Bool(*b)),
                Op::PushByte(b) => frame.vstack.push(UValue::Byte(*b)),
                Op::PushInt(i) => frame.vstack.push(UValue::Int(*i)),
                Op::PushFloat(f) => frame.vstack.push(UValue::Float(*f)),
                Op::PushString(s) => frame.vstack.push(UValue::String(s.clone())),
                Op::PushName(n) => frame.vstack.push(UValue::Name(n.clone())),
                Op::PushClass(c) => {
                    let short = c.rsplit('.').next().unwrap_or(c).to_string();
                    frame.vstack.push(UValue::Class(short));
                }
                Op::PushAssetRef { class_name, path } => {
                    frame.vstack.push(UValue::AssetRef {
                        class_name: class_name.clone(),
                        path: path.clone(),
                    });
                }
                Op::PushSelf => frame.vstack.push(UValue::Object(frame.self_id)),
                Op::MakeVector => {
                    let z = pop_val(frame).as_float();
                    let y = pop_val(frame).as_float();
                    let x = pop_val(frame).as_float();
                    frame.vstack.push(UValue::Vector(x, y, z));
                }
                Op::MakeRotator => {
                    let r = pop_val(frame).as_int();
                    let y = pop_val(frame).as_int();
                    let p = pop_val(frame).as_int();
                    frame.vstack.push(UValue::Rotator(p, y, r));
                }
                Op::ArrayCount(prop_name) => {
                    let count = self.lookup_static_array_count(frame, prop_name);
                    frame.vstack.push(UValue::Int(count as i32));
                }

                // Leitura de simbolos / campos / indices
                Op::LoadVar(name) => {
                    let val = self.read_symbol(frame, name);
                    frame.vstack.push(val);
                }
                Op::LoadDefault {
                    class_from_stack,
                    prop,
                } => {
                    let cls_name = if *class_from_stack {
                        pop_val(frame).as_class_name()
                    } else {
                        self.instance_or_owner_class(frame)
                    };
                    let val = if cls_name.is_empty() {
                        self.warnings
                            .push(format!("Accessed None class default '{prop}'"));
                        UValue::None
                    } else {
                        self.get_class_default(&cls_name, prop).unwrap_or(UValue::None)
                    };
                    frame.vstack.push(val);
                }
                Op::GetMember(field) => {
                    let base = pop_val(frame);
                    let val = self.read_member_from_value(base, field);
                    frame.vstack.push(val);
                }
                Op::GetIndex => {
                    let idx_val = pop_val(frame);
                    let base = pop_val(frame);
                    let idx = idx_val.as_int();
                    let val = match base {
                        UValue::Array(items) if idx >= 0 => {
                            items.get(idx as usize).cloned().unwrap_or(UValue::None)
                        }
                        _ => UValue::None,
                    };
                    frame.vstack.push(val);
                }

                // Pilha de LValues
                Op::LValVar { name, push_val } => {
                    let lref = self.make_var_lval(frame, name);
                    if *push_val {
                        let v = self.read_lval(frame, &lref);
                        frame.vstack.push(v);
                    }
                    frame.lstack.push(lref);
                }
                Op::LValDefault {
                    class_from_stack,
                    prop,
                    push_val,
                } => {
                    let cls_name = if *class_from_stack {
                        pop_val(frame).as_class_name()
                    } else {
                        self.instance_or_owner_class(frame)
                    };
                    let lref = if cls_name.is_empty() {
                        self.warnings
                            .push(format!("Accessed None class default '{prop}'"));
                        LValRef {
                            root: LValRoot::Discard,
                            steps: Vec::new(),
                        }
                    } else {
                        LValRef {
                            root: LValRoot::ClassDefault(cls_name, prop.clone()),
                            steps: Vec::new(),
                        }
                    };
                    if *push_val {
                        let v = self.read_lval(frame, &lref);
                        frame.vstack.push(v);
                    }
                    frame.lstack.push(lref);
                }
                Op::LValFromValue => {
                    let v = pop_val(frame);
                    let lref = match v {
                        UValue::Object(id) if id.is_some() => LValRef {
                            root: LValRoot::ObjectProp(id, String::new()),
                            steps: Vec::new(),
                        },
                        _ => {
                            self.warnings
                                .push("Accessed None in expression context".to_string());
                            LValRef {
                                root: LValRoot::Discard,
                                steps: Vec::new(),
                            }
                        }
                    };
                    frame.lstack.push(lref);
                }
                Op::LValField { field, push_val } => {
                    let mut lref = frame.lstack.pop().unwrap_or(LValRef {
                        root: LValRoot::Discard,
                        steps: Vec::new(),
                    });
                    if let LValRoot::ObjectProp(_id, ref mut prop) = lref.root {
                        if prop.is_empty() {
                            *prop = field.clone();
                        } else {
                            lref.steps.push(LValStep::Field(field.clone()));
                        }
                    } else {
                        lref.steps.push(LValStep::Field(field.clone()));
                    }
                    lref = self.reanchor_lval(frame, lref);
                    if *push_val {
                        let v = self.read_lval(frame, &lref);
                        frame.vstack.push(v);
                    }
                    frame.lstack.push(lref);
                }
                Op::LValIndex { push_val } => {
                    let idx = pop_val(frame).as_int().max(0) as usize;
                    let mut lref = frame.lstack.pop().unwrap_or(LValRef {
                        root: LValRoot::Discard,
                        steps: Vec::new(),
                    });
                    lref.steps.push(LValStep::Index(idx));
                    lref = self.reanchor_lval(frame, lref);
                    if *push_val {
                        let v = self.read_lval(frame, &lref);
                        frame.vstack.push(v);
                    }
                    frame.lstack.push(lref);
                }

                // Escrita via LValue
                Op::Assign(aop) => {
                    let rhs = pop_val(frame);
                    let lref = frame.lstack.pop().unwrap_or(LValRef {
                        root: LValRoot::Discard,
                        steps: Vec::new(),
                    });
                    let new_val = match aop {
                        AssignOp::Set => rhs,
                        AssignOp::AddAssign => {
                            let lhs = pop_val(frame);
                            eval_binary(BinaryOp::Add, lhs, rhs)
                        }
                        AssignOp::SubAssign => {
                            let lhs = pop_val(frame);
                            eval_binary(BinaryOp::Sub, lhs, rhs)
                        }
                        AssignOp::MulAssign => {
                            let lhs = pop_val(frame);
                            eval_binary(BinaryOp::Mul, lhs, rhs)
                        }
                        AssignOp::DivAssign => {
                            let lhs = pop_val(frame);
                            eval_binary(BinaryOp::Div, lhs, rhs)
                        }
                        AssignOp::ConcatAssign => {
                            let lhs = pop_val(frame);
                            eval_binary(BinaryOp::Concat, lhs, rhs)
                        }
                        AssignOp::SpaceConcatAssign => {
                            let lhs = pop_val(frame);
                            eval_binary(BinaryOp::SpaceConcat, lhs, rhs)
                        }
                    };
                    self.write_lval(frame, &lref, new_val.clone());
                    frame.vstack.push(new_val);
                }
                Op::IncDec { is_inc, is_post } => {
                    let old_val = pop_val(frame);
                    let lref = frame.lstack.pop().unwrap_or(LValRef {
                        root: LValRoot::Discard,
                        steps: Vec::new(),
                    });
                    let delta = if *is_inc { 1 } else { -1 };
                    let new_val = match &old_val {
                        UValue::Byte(b) => UValue::Byte((*b as i32 + delta) as u8),
                        UValue::Float(f) => UValue::Float(*f + delta as f32),
                        _ => UValue::Int(old_val.as_int().wrapping_add(delta)),
                    };
                    self.write_lval(frame, &lref, new_val.clone());
                    frame.vstack.push(if *is_post { old_val } else { new_val });
                }
                Op::DynArrayInsert => {
                    let arg1 = pop_val(frame);
                    let arg0 = pop_val(frame);
                    if let Some(lref) = frame.lstack.pop() {
                        match self.read_lval(frame, &lref) {
                            UValue::Object(obj_id) if obj_id.is_some() => {
                                let _ = self.call_function_with_vfs(
                                    vfs,
                                    obj_id,
                                    "Insert",
                                    &[arg0, arg1],
                                )?;
                            }
                            other => {
                                let count = arg1.as_int().max(0) as usize;
                                let idx = arg0.as_int().max(0) as usize;
                                let mut arr = match other {
                                    UValue::Array(v) => v,
                                    _ => Vec::new(),
                                };
                                let pos = idx.min(arr.len());
                                arr.splice(pos..pos, std::iter::repeat_n(UValue::None, count));
                                self.write_lval(frame, &lref, UValue::Array(arr));
                            }
                        }
                    }
                }
                Op::DynArrayRemove => {
                    let arg1 = pop_val(frame);
                    let arg0 = pop_val(frame);
                    if let Some(lref) = frame.lstack.pop() {
                        match self.read_lval(frame, &lref) {
                            UValue::Object(obj_id) if obj_id.is_some() => {
                                let _ = self.call_function_with_vfs(
                                    vfs,
                                    obj_id,
                                    "Remove",
                                    &[arg0, arg1],
                                )?;
                            }
                            UValue::Array(mut arr) => {
                                let count = arg1.as_int().max(0) as usize;
                                let idx = arg0.as_int().max(0) as usize;
                                if idx < arr.len() {
                                    let end = (idx + count).min(arr.len());
                                    arr.drain(idx..end);
                                    self.write_lval(frame, &lref, UValue::Array(arr));
                                }
                            }
                            _ => {}
                        }
                    }
                }

                // Operacoes e conversoes
                Op::Unary(uop) => {
                    let v = pop_val(frame);
                    let res = match uop {
                        UnaryOp::Not => UValue::Bool(!v.as_bool()),
                        UnaryOp::Neg => match v {
                            UValue::Float(f) => UValue::Float(-f),
                            UValue::Vector(x, y, z) => UValue::Vector(-x, -y, -z),
                            UValue::Rotator(p, y, r) => UValue::Rotator(-p, -y, -r),
                            other => UValue::Int(other.as_int().wrapping_neg()),
                        },
                        UnaryOp::BitNot => UValue::Int(!v.as_int()),
                    };
                    frame.vstack.push(res);
                }
                Op::Binary(bop) => {
                    let rhs = pop_val(frame);
                    let lhs = pop_val(frame);
                    frame.vstack.push(eval_binary(*bop, lhs, rhs));
                }
                Op::Cast {
                    target_type,
                    meta_class,
                } => {
                    let v = pop_val(frame);
                    let casted = self.eval_cast(v, target_type, meta_class.as_deref());
                    frame.vstack.push(casted);
                }
                Op::NewObject {
                    has_outer,
                    has_name,
                    has_flags,
                } => {
                    let cls_val = pop_val(frame);
                    let flags = if *has_flags {
                        pop_val(frame).as_int() as u32
                    } else {
                        0
                    };
                    let name_opt = if *has_name {
                        Some(pop_val(frame).as_string())
                    } else {
                        None
                    };
                    let outer = if *has_outer {
                        pop_val(frame).as_object()
                    } else {
                        ObjectId::NONE
                    };
                    let cls_name = cls_val.as_class_name();
                    let created = if cls_name.is_empty() {
                        ObjectId::NONE
                    } else {
                        self.new_object(&cls_name, outer, name_opt.as_deref(), flags)
                            .unwrap_or(ObjectId::NONE)
                    };
                    frame.vstack.push(UValue::Object(created));
                }

                // Saltos e controle de fluxo
                Op::Jump(dst) => {
                    pc = *dst;
                }
                Op::JumpIfFalse(dst) => {
                    if !pop_val(frame).as_bool() {
                        pc = *dst;
                    }
                }
                Op::JumpIfFalseKeep(dst) => {
                    let top_bool = frame.vstack.last().is_some_and(UValue::as_bool);
                    if !top_bool {
                        if let Some(last) = frame.vstack.last_mut() {
                            *last = UValue::Bool(false);
                        } else {
                            frame.vstack.push(UValue::Bool(false));
                        }
                        pc = *dst;
                    } else {
                        frame.vstack.pop();
                    }
                }
                Op::JumpIfTrueKeep(dst) => {
                    let top_bool = frame.vstack.last().is_some_and(UValue::as_bool);
                    if top_bool {
                        if let Some(last) = frame.vstack.last_mut() {
                            *last = UValue::Bool(true);
                        } else {
                            frame.vstack.push(UValue::Bool(true));
                        }
                        pc = *dst;
                    } else {
                        frame.vstack.pop();
                    }
                }
                Op::SwitchCase(dst) => {
                    let case_val = pop_val(frame);
                    let switch_val = frame.vstack.last().cloned().unwrap_or(UValue::None);
                    if switch_val.ue_eq(&case_val) {
                        frame.vstack.pop();
                        pc = *dst;
                    }
                }
                Op::GotoLabelExpr => {
                    let lbl = pop_val(frame).as_name().to_ascii_lowercase();
                    if lbl.is_empty() || lbl == "none" {
                        return Ok(ChunkExit::Stopped(pc));
                    }
                    if let Some(&target_pc) = chunk.labels.get(&lbl) {
                        pc = target_pc;
                    } else if let Some((state_chunk, target_pc)) =
                        self.find_state_label_in_hierarchy(frame.self_id, &lbl)
                    {
                        if Rc::ptr_eq(&state_chunk, chunk) {
                            pc = target_pc;
                        } else if let Some(obj) = self.heap.get_mut(frame.self_id) {
                            if let Some(st) = &mut obj.state_thread {
                                st.code = state_chunk;
                                st.pc = target_pc;
                                st.stopped = false;
                            }
                            return Ok(ChunkExit::Stopped(target_pc));
                        }
                    } else {
                        return Ok(ChunkExit::Stopped(pc));
                    }
                }
                Op::Return { has_value } => {
                    let ret = if *has_value {
                        pop_val(frame)
                    } else {
                        UValue::None
                    };
                    return Ok(ChunkExit::Returned(ret));
                }
                Op::Stop => {
                    return Ok(ChunkExit::Stopped(pc));
                }
                Op::Assert { line } => {
                    let ok = pop_val(frame).as_bool();
                    if !ok {
                        let msg = format!(
                            "Assertion failed in {} at line {}",
                            frame.owner_class, line
                        );
                        self.script_errors.push(msg.clone());
                        return Err(msg);
                    }
                }

                // Chamadas
                Op::Call { name, args } => {
                    let (vals, lvals) = pop_call_args(frame, args);
                    // Verifica primeiro se e um cast dinamico de classe (`Pawn(Other)`, `P2GameMod(BaseMutator)`)!
                    if args.len() == 1
                        && !self.has_callable_or_delegate(frame.self_id, &frame.owner_class, name)
                        && (self.classes.contains_key(&name.to_ascii_lowercase())
                            || self.is_known_enum(name))
                    {
                        let casted = self.eval_cast(
                            vals.into_iter().next().unwrap_or(UValue::None),
                            name,
                            None,
                        );
                        frame.vstack.push(casted);
                        continue;
                    }

                    let (ret, latent) =
                        self.dispatch_self_or_delegate(vfs, frame, name, &vals, &lvals)?;
                    if let Some(lat) = latent {
                        if is_state_code {
                            return Ok(ChunkExit::Latent(pc, lat));
                        }
                    }
                    frame.vstack.push(ret);
                }
                Op::CallSuper {
                    super_class,
                    name,
                    args,
                } => {
                    let (vals, lvals) = pop_call_args(frame, args);
                    let mut out_updates = Vec::new();
                    let mut ret = UValue::None;
                    let mut latent = None;
                    if let Some(func) = self.resolve_super_function(
                        &frame.owner_class,
                        frame.state_name.as_deref(),
                        super_class.as_deref(),
                        name,
                    ) {
                        let (r, l) = self.invoke_ufunction(
                            vfs,
                            frame.self_id,
                            func,
                            &vals,
                            &mut out_updates,
                        )?;
                        ret = r;
                        latent = l;
                    }
                    self.apply_out_updates(frame, &lvals, out_updates);
                    if let Some(lat) = latent {
                        if is_state_code {
                            return Ok(ChunkExit::Latent(pc, lat));
                        }
                    }
                    frame.vstack.push(ret);
                }
                Op::CallGlobal { name, args } => {
                    let (vals, lvals) = pop_call_args(frame, args);
                    let cls_name = self.instance_or_owner_class(frame);
                    let mut out_updates = Vec::new();
                    let mut ret = UValue::None;
                    let mut latent = None;
                    if let Some(func) = self.find_class_function_from(&cls_name, name) {
                        let (r, l) = self.invoke_ufunction(
                            vfs,
                            frame.self_id,
                            func,
                            &vals,
                            &mut out_updates,
                        )?;
                        ret = r;
                        latent = l;
                    }
                    self.apply_out_updates(frame, &lvals, out_updates);
                    if let Some(lat) = latent {
                        if is_state_code {
                            return Ok(ChunkExit::Latent(pc, lat));
                        }
                    }
                    frame.vstack.push(ret);
                }
                Op::CallContext { name, args } => {
                    let (vals, lvals) = pop_call_args(frame, args);
                    let target_val = pop_val(frame);
                    let target_id = target_val.as_object();
                    if target_id.is_none() {
                        self.warnings
                            .push(format!("Accessed None calling '{name}'"));
                        let fallback = self
                            .guess_function_return_default(name)
                            .unwrap_or(UValue::None);
                        frame.vstack.push(fallback);
                        continue;
                    }
                    let mut out_updates = Vec::new();
                    let ret = if let Some(func) = self.resolve_virtual_function(target_id, name) {
                        let (r, _) =
                            self.invoke_ufunction(vfs, target_id, func, &vals, &mut out_updates)?;
                        r
                    } else {
                        UValue::None
                    };
                    self.apply_out_updates(frame, &lvals, out_updates);
                    frame.vstack.push(ret);
                }
                Op::CallStatic {
                    explicit_class,
                    name,
                    args,
                } => {
                    let (vals, lvals) = pop_call_args(frame, args);
                    let cls_name = match explicit_class {
                        Some(c) => c.clone(),
                        None => pop_val(frame).as_class_name(),
                    };
                    if cls_name.is_empty() {
                        self.warnings
                            .push(format!("Accessed None class calling static '{name}'"));
                        frame.vstack.push(
                            self.guess_function_return_default(name)
                                .unwrap_or(UValue::None),
                        );
                        continue;
                    }
                    let mut out_updates = Vec::new();
                    let ret = if let Some(func) = self.find_class_function_from(&cls_name, name) {
                        let (r, _) = self.invoke_ufunction(
                            vfs,
                            ObjectId::NONE,
                            func,
                            &vals,
                            &mut out_updates,
                        )?;
                        r
                    } else {
                        UValue::None
                    };
                    self.apply_out_updates(frame, &lvals, out_updates);
                    frame.vstack.push(ret);
                }

                // Iteradores (`foreach`)
                Op::BeginIterator {
                    has_context,
                    name,
                    args,
                    end_pc,
                } => {
                    let (vals, lvals) = pop_call_args(frame, args);
                    let ctx_id = if *has_context {
                        pop_val(frame).as_object()
                    } else {
                        frame.self_id
                    };
                    if ctx_id.is_none() {
                        self.warnings
                            .push(format!("Accessed None in foreach '{name}'"));
                        pc = *end_pc;
                        continue;
                    }
                    let items = collect_iterator_items(self, ctx_id, name, &vals);
                    frame.iter_stack.push(ActiveIterator {
                        items,
                        cursor: 0,
                        arg_lvals: lvals,
                    });
                }
                Op::NextIterator { loop_pc, end_pc } => {
                    let next_step = frame.iter_stack.last_mut().and_then(|it| {
                        if it.cursor < it.items.len() {
                            let item = it.items[it.cursor].clone();
                            it.cursor += 1;
                            Some((it.arg_lvals.clone(), item))
                        } else {
                            None
                        }
                    });
                    if let Some((arg_lvals, item)) = next_step {
                        self.apply_out_updates(frame, &arg_lvals, item.out_updates);
                        pc = *loop_pc;
                    } else {
                        frame.iter_stack.pop();
                        pc = *end_pc;
                    }
                }
                Op::PopIterator => {
                    frame.iter_stack.pop();
                }
            }
        }

        Ok(ChunkExit::Returned(UValue::None))
    }

    fn dispatch_self_or_delegate(
        &mut self,
        vfs: &mut Vfs,
        frame: &mut ExecFrame,
        name: &str,
        vals: &[UValue],
        lvals: &[Option<LValRef>],
    ) -> Result<(UValue, Option<LatentAction>), String> {
        // Verifica se existe delegate vinculado com esse nome em `self`
        if frame.self_id.is_some() {
            if let Some(UValue::Delegate { object, func }) =
                self.get_object_property(frame.self_id, name)
            {
                if object.is_some() && !func.is_empty() {
                    if let Some(bound_fn) = self.resolve_virtual_function(object, &func) {
                        let mut out_updates = Vec::new();
                        let res = self.invoke_ufunction(vfs, object, bound_fn, vals, &mut out_updates)?;
                        self.apply_out_updates(frame, lvals, out_updates);
                        return Ok(res);
                    }
                }
            }
        }

        // Procura em `self`, ou em `Outer` se a classe atual usa `within`!
        let mut target_id = frame.self_id;
        let mut func_opt = if target_id.is_some() {
            self.resolve_virtual_function(target_id, name)
        } else {
            self.find_class_function_from(&frame.owner_class, name)
        };

        if func_opt.is_none() && target_id.is_some() {
            if let Some(outer_id) = self.heap.get(target_id).map(|o| o.outer).filter(|id| id.is_some()) {
                if let Some(f) = self.resolve_virtual_function(outer_id, name) {
                    target_id = outer_id;
                    func_opt = Some(f);
                }
            }
        }

        if let Some(func) = func_opt {
            let mut out_updates = Vec::new();
            let res = self.invoke_ufunction(vfs, target_id, func, vals, &mut out_updates)?;
            self.apply_out_updates(frame, lvals, out_updates);
            Ok(res)
        } else {
            Ok((UValue::None, None))
        }
    }

    fn apply_out_updates(
        &mut self,
        frame: &mut ExecFrame,
        lvals: &[Option<LValRef>],
        updates: Vec<(usize, UValue)>,
    ) {
        for (idx, val) in updates {
            if let Some(Some(lref)) = lvals.get(idx) {
                self.write_lval(frame, lref, val);
            }
        }
    }

    fn instance_or_owner_class(&self, frame: &ExecFrame) -> String {
        if frame.self_id.is_some() {
            if let Some(obj) = self.heap.get(frame.self_id) {
                return obj.class_name.clone();
            }
        }
        frame.owner_class.clone()
    }

    fn read_symbol(&self, frame: &ExecFrame, name: &str) -> UValue {
        let low = name.to_ascii_lowercase();
        if let Some(&slot) = frame.local_index.get(&low) {
            return frame.locals[slot].clone();
        }
        if frame.self_id.is_some() {
            if let Some(v) = self.get_object_property(frame.self_id, name) {
                return v;
            }
            // Suporte a `within` (ex.: `PlayerInput` acessa propriedades de `PlayerController` via `Outer`)
            if let Some(outer_id) = self
                .heap
                .get(frame.self_id)
                .map(|o| o.outer)
                .filter(|id| id.is_some())
            {
                if self.class_uses_within(&frame.owner_class) {
                    if let Some(v) = self.get_object_property(outer_id, name) {
                        return v;
                    }
                }
            }
        }
        // Constantes na hierarquia da classe ou tabela global (inclui todos os tags de `enum`)
        if let Some(cval) = self.lookup_const(&frame.owner_class, &low) {
            return cval;
        }
        // Referencia a funcao como valor `Delegate`
        if frame.self_id.is_some()
            && self
                .resolve_virtual_function(frame.self_id, name)
                .is_some()
        {
            return UValue::Delegate {
                object: frame.self_id,
                func: name.to_string(),
            };
        }
        UValue::None
    }

    fn read_member_from_value(&mut self, base: UValue, field: &str) -> UValue {
        let low = field.to_ascii_lowercase();
        match base {
            UValue::Object(id) => {
                if id.is_none() {
                    self.warnings
                        .push(format!("Accessed None reading '{field}'"));
                    return self
                        .guess_property_default(field)
                        .unwrap_or(UValue::None);
                }
                if let Some(v) = self.get_object_property(id, field) {
                    return v;
                }
                if let Some(cls_name) = self.heap.get(id).map(|o| o.class_name.clone()) {
                    if let Some(cval) = self.lookup_const(&cls_name, &low) {
                        return cval;
                    }
                }
                if self.resolve_virtual_function(id, field).is_some() {
                    return UValue::Delegate {
                        object: id,
                        func: field.to_string(),
                    };
                }
                UValue::None
            }
            UValue::Class(cls_name) => {
                if low == "name" {
                    UValue::Name(cls_name)
                } else {
                    self.get_class_default(&cls_name, field)
                        .unwrap_or(UValue::None)
                }
            }
            UValue::AssetRef { class_name, path } => match low.as_str() {
                "name" => UValue::Name(path.rsplit('.').next().unwrap_or(&path).to_string()),
                "class" => UValue::Class(class_name),
                _ => UValue::None,
            },
            UValue::Vector(x, y, z) => match low.as_str() {
                "x" => UValue::Float(x),
                "y" => UValue::Float(y),
                "z" => UValue::Float(z),
                _ => UValue::Float(0.0),
            },
            UValue::Rotator(p, y, r) => match low.as_str() {
                "pitch" => UValue::Int(p),
                "yaw" => UValue::Int(y),
                "roll" => UValue::Int(r),
                _ => UValue::Int(0),
            },
            UValue::Color(r, g, b, a) => match low.as_str() {
                "r" => UValue::Byte(r),
                "g" => UValue::Byte(g),
                "b" => UValue::Byte(b),
                "a" => UValue::Byte(a),
                _ => UValue::Byte(0),
            },
            UValue::Struct { fields, .. } => fields.get(&low).cloned().unwrap_or(UValue::None),
            UValue::Array(items) => {
                if low == "length" {
                    UValue::Int(items.len() as i32)
                } else {
                    UValue::None
                }
            }
            UValue::None => {
                self.warnings
                    .push(format!("Accessed None reading '{field}'"));
                self.guess_property_default(field).unwrap_or(UValue::None)
            }
            _ => UValue::None,
        }
    }

    fn make_var_lval(&self, frame: &ExecFrame, name: &str) -> LValRef {
        let low = name.to_ascii_lowercase();
        if let Some(&slot) = frame.local_index.get(&low) {
            return LValRef {
                root: LValRoot::Local(slot),
                steps: Vec::new(),
            };
        }
        if frame.self_id.is_some() {
            if self.class_uses_within(&frame.owner_class)
                && !self.object_declares_property(frame.self_id, name)
            {
                if let Some(outer_id) = self
                    .heap
                    .get(frame.self_id)
                    .map(|o| o.outer)
                    .filter(|id| id.is_some())
                {
                    if self.object_declares_property(outer_id, name) {
                        return LValRef {
                            root: LValRoot::ObjectProp(outer_id, name.to_string()),
                            steps: Vec::new(),
                        };
                    }
                }
            }
            return LValRef {
                root: LValRoot::ObjectProp(frame.self_id, name.to_string()),
                steps: Vec::new(),
            };
        }
        LValRef {
            root: LValRoot::Discard,
            steps: Vec::new(),
        }
    }

    /// Re-ancora `LValRef` quando o caminho atravessa uma referencia `UValue::Object(child_id)`.
    fn reanchor_lval(&mut self, frame: &ExecFrame, lref: LValRef) -> LValRef {
        if lref.steps.is_empty() {
            return lref;
        }
        let mut root_val = self.read_lval_root(frame, &lref.root);
        for (i, step) in lref.steps.iter().enumerate() {
            match (&root_val, step) {
                (UValue::Object(id), LValStep::Field(f)) => {
                    if id.is_none() {
                        self.warnings
                            .push(format!("Accessed None accessing '{f}'"));
                        return LValRef {
                            root: LValRoot::Discard,
                            steps: Vec::new(),
                        };
                    }
                    let new_lref = LValRef {
                        root: LValRoot::ObjectProp(*id, f.clone()),
                        steps: lref.steps[i + 1..].to_vec(),
                    };
                    return self.reanchor_lval(frame, new_lref);
                }
                (UValue::None, LValStep::Field(f)) => {
                    // Pode ser struct nao inicializada em local/prop OU referencia nula a objeto!
                    if self.is_object_typed_step(frame, &lref.root, &lref.steps[..i]) {
                        self.warnings
                            .push(format!("Accessed None accessing '{f}'"));
                        return LValRef {
                            root: LValRoot::Discard,
                            steps: Vec::new(),
                        };
                    }
                    return lref;
                }
                _ => {
                    root_val = step_read_value(root_val, step);
                }
            }
        }
        lref
    }

    fn is_object_typed_step(
        &self,
        _frame: &ExecFrame,
        root: &LValRoot,
        steps_before: &[LValStep],
    ) -> bool {
        if !steps_before.is_empty() {
            return false;
        }
        match root {
            LValRoot::ObjectProp(id, prop) => self
                .heap
                .get(*id)
                .and_then(|o| self.find_property_type(&o.class_name, prop))
                .is_some_and(|pt| matches!(pt, PropType::Object(_) | PropType::Class(_))),
            LValRoot::ClassDefault(cls, prop) => self
                .find_property_type(cls, prop)
                .is_some_and(|pt| matches!(pt, PropType::Object(_) | PropType::Class(_))),
            LValRoot::Local(_) | LValRoot::Discard => false,
        }
    }

    fn read_lval_root(&self, frame: &ExecFrame, root: &LValRoot) -> UValue {
        match root {
            LValRoot::Local(slot) => frame.locals.get(*slot).cloned().unwrap_or(UValue::None),
            LValRoot::ObjectProp(id, prop) => self
                .get_object_property(*id, prop)
                .unwrap_or(UValue::None),
            LValRoot::ClassDefault(cls, prop) => {
                self.get_class_default(cls, prop).unwrap_or(UValue::None)
            }
            LValRoot::Discard => UValue::None,
        }
    }

    fn read_lval(&self, frame: &ExecFrame, lref: &LValRef) -> UValue {
        if matches!(lref.root, LValRoot::Discard) {
            return UValue::None;
        }
        let mut cur = self.read_lval_root(frame, &lref.root);
        for step in &lref.steps {
            cur = step_read_value(cur, step);
        }
        cur
    }

    fn write_lval(&mut self, frame: &mut ExecFrame, lref: &LValRef, val: UValue) {
        if matches!(lref.root, LValRoot::Discard) {
            return;
        }
        if lref.steps.is_empty() {
            match &lref.root {
                LValRoot::Local(slot) => {
                    if let Some(s) = frame.locals.get_mut(*slot) {
                        *s = val;
                    }
                }
                LValRoot::ObjectProp(id, prop) => {
                    self.set_object_property(*id, prop, val);
                }
                LValRoot::ClassDefault(cls, prop) => {
                    self.set_class_default_only(cls, prop, val);
                }
                LValRoot::Discard => {}
            }
            return;
        }

        let mut root_val = self.read_lval_root(frame, &lref.root);
        mutate_value_at_steps(&mut root_val, &lref.steps, val);
        match &lref.root {
            LValRoot::Local(slot) => {
                if let Some(s) = frame.locals.get_mut(*slot) {
                    *s = root_val;
                }
            }
            LValRoot::ObjectProp(id, prop) => {
                self.set_object_property(*id, prop, root_val);
            }
            LValRoot::ClassDefault(cls, prop) => {
                self.set_class_default_only(cls, prop, root_val);
            }
            LValRoot::Discard => {}
        }
    }

    fn eval_cast(&self, val: UValue, target_type: &str, meta_class: Option<&str>) -> UValue {
        let low = target_type.rsplit('.').next().unwrap_or(target_type).to_ascii_lowercase();
        match low.as_str() {
            "bool" => UValue::Bool(val.as_bool()),
            "byte" => UValue::Byte(val.as_byte()),
            "int" => UValue::Int(val.as_int()),
            "float" => UValue::Float(val.as_float()),
            "string" => match &val {
                UValue::Object(id) => {
                    if let Some(obj) = self.heap.get(*id) {
                        UValue::String(format!("{}.{}", obj.package_name, obj.name))
                    } else {
                        UValue::String("None".to_string())
                    }
                }
                _ => UValue::String(val.as_string()),
            },
            "name" => UValue::Name(val.as_name()),
            "vector" => match val {
                UValue::Rotator(p, y, r) => {
                    let (fwd, _, _) = get_axes((p, y, r));
                    UValue::Vector(fwd.0, fwd.1, fwd.2)
                }
                UValue::String(s) => parse_property_literal(&s),
                other => {
                    let (x, y, z) = other.as_vector();
                    UValue::Vector(x, y, z)
                }
            },
            "rotator" => match val {
                UValue::Vector(x, y, z) => {
                    let (p, yw, r) = vector_to_rotator(x, y, z);
                    UValue::Rotator(p, yw, r)
                }
                UValue::String(s) => parse_property_literal(&s),
                other => {
                    let (p, yw, r) = other.as_rotator();
                    UValue::Rotator(p, yw, r)
                }
            },
            "class" => {
                let cname = val.as_class_name();
                if cname.is_empty() {
                    return UValue::None;
                }
                if let Some(meta) = meta_class {
                    let short_meta = meta.rsplit('.').next().unwrap_or(meta);
                    if self.class_is_child_of(&cname, short_meta) {
                        UValue::Class(cname)
                    } else {
                        UValue::None
                    }
                } else {
                    UValue::Class(cname)
                }
            }
            _ => {
                if self.is_known_enum(&low) {
                    return UValue::Byte(val.as_byte());
                }
                match val {
                    UValue::Object(id) if id.is_some() => {
                        let ok = self
                            .heap
                            .get(id)
                            .is_some_and(|o| self.class_is_child_of(&o.class_name, &low));
                        if ok {
                            UValue::Object(id)
                        } else {
                            UValue::None
                        }
                    }
                    UValue::AssetRef { class_name, path } => {
                        if class_name.eq_ignore_ascii_case(&low)
                            || self.class_is_child_of(&class_name, &low)
                        {
                            UValue::AssetRef { class_name, path }
                        } else {
                            UValue::None
                        }
                    }
                    _ => UValue::None,
                }
            }
        }
    }

    fn lookup_static_array_count(&self, frame: &ExecFrame, prop_name: &str) -> usize {
        let low = prop_name.to_ascii_lowercase();
        if let Some(&slot) = frame.local_index.get(&low) {
            if let Some(UValue::Array(items)) = frame.locals.get(slot) {
                return items.len();
            }
        }
        let cls_name = self.instance_or_owner_class(frame);
        if let Some(PropType::StaticArray(_, len)) = self.find_property_type(&cls_name, prop_name) {
            return len;
        }
        0
    }
}

fn pop_val(frame: &mut ExecFrame) -> UValue {
    frame.vstack.pop().unwrap_or(UValue::None)
}

fn pop_call_args(frame: &mut ExecFrame, specs: &[ArgSpec]) -> (Vec<UValue>, Vec<Option<LValRef>>) {
    let n = specs.len();
    let mut vals = vec![UValue::None; n];
    let mut lvals = vec![None; n];
    for i in (0..n).rev() {
        match specs[i] {
            ArgSpec::Omitted => {
                vals[i] = UValue::None;
            }
            ArgSpec::Value => {
                vals[i] = pop_val(frame);
            }
            ArgSpec::LValue => {
                vals[i] = pop_val(frame);
                lvals[i] = frame.lstack.pop();
            }
        }
    }
    (vals, lvals)
}

fn step_read_value(cur: UValue, step: &LValStep) -> UValue {
    match (cur, step) {
        (UValue::Vector(x, y, z), LValStep::Field(f)) => match f.to_ascii_lowercase().as_str() {
            "x" => UValue::Float(x),
            "y" => UValue::Float(y),
            "z" => UValue::Float(z),
            _ => UValue::Float(0.0),
        },
        (UValue::Rotator(p, y, r), LValStep::Field(f)) => match f.to_ascii_lowercase().as_str() {
            "pitch" => UValue::Int(p),
            "yaw" => UValue::Int(y),
            "roll" => UValue::Int(r),
            _ => UValue::Int(0),
        },
        (UValue::Color(r, g, b, a), LValStep::Field(f)) => match f.to_ascii_lowercase().as_str() {
            "r" => UValue::Byte(r),
            "g" => UValue::Byte(g),
            "b" => UValue::Byte(b),
            "a" => UValue::Byte(a),
            _ => UValue::Byte(0),
        },
        (UValue::Struct { fields, .. }, LValStep::Field(f)) => fields
            .get(&f.to_ascii_lowercase())
            .cloned()
            .unwrap_or(UValue::None),
        (UValue::Array(items), LValStep::Field(f)) if f.eq_ignore_ascii_case("length") => {
            UValue::Int(items.len() as i32)
        }
        (UValue::Array(items), LValStep::Index(idx)) => {
            items.get(*idx).cloned().unwrap_or(UValue::None)
        }
        _ => UValue::None,
    }
}

fn mutate_value_at_steps(cur: &mut UValue, steps: &[LValStep], new_val: UValue) {
    let Some((first, rest)) = steps.split_first() else {
        *cur = new_val;
        return;
    };

    match first {
        LValStep::Field(f) => {
            let low = f.to_ascii_lowercase();
            match cur {
                UValue::Vector(x, y, z) if rest.is_empty() => match low.as_str() {
                    "x" => *x = new_val.as_float(),
                    "y" => *y = new_val.as_float(),
                    "z" => *z = new_val.as_float(),
                    _ => {}
                },
                UValue::Rotator(p, y, r) if rest.is_empty() => match low.as_str() {
                    "pitch" => *p = new_val.as_int(),
                    "yaw" => *y = new_val.as_int(),
                    "roll" => *r = new_val.as_int(),
                    _ => {}
                },
                UValue::Color(r, g, b, a) if rest.is_empty() => match low.as_str() {
                    "r" => *r = new_val.as_byte(),
                    "g" => *g = new_val.as_byte(),
                    "b" => *b = new_val.as_byte(),
                    "a" => *a = new_val.as_byte(),
                    _ => {}
                },
                UValue::Array(items) if rest.is_empty() && low == "length" => {
                    let new_len = new_val.as_int().max(0) as usize;
                    items.resize(new_len, UValue::None);
                }
                UValue::Struct { fields, .. } => {
                    if rest.is_empty() {
                        fields.insert(low, new_val);
                    } else {
                        let entry = fields.entry(low).or_insert(UValue::None);
                        mutate_value_at_steps(entry, rest, new_val);
                    }
                }
                UValue::None => {
                    let mut fields = BTreeMap::new();
                    if rest.is_empty() {
                        fields.insert(low, new_val);
                    } else {
                        let mut child = UValue::None;
                        mutate_value_at_steps(&mut child, rest, new_val);
                        fields.insert(low, child);
                    }
                    *cur = UValue::Struct {
                        type_name: String::new(),
                        fields,
                    };
                }
                _ => {}
            }
        }
        LValStep::Index(idx) => {
            if !matches!(cur, UValue::Array(_)) {
                *cur = UValue::Array(Vec::new());
            }
            if let UValue::Array(items) = cur {
                if items.len() <= *idx {
                    items.resize(*idx + 1, UValue::None);
                }
                if rest.is_empty() {
                    items[*idx] = new_val;
                } else {
                    mutate_value_at_steps(&mut items[*idx], rest, new_val);
                }
            }
        }
    }
}

fn coerce_to_prop_type(val: UValue, pt: &PropType) -> UValue {
    match pt {
        PropType::Bool => UValue::Bool(val.as_bool()),
        PropType::Byte | PropType::Enum(_) => UValue::Byte(val.as_byte()),
        PropType::Int => UValue::Int(val.as_int()),
        PropType::Float => UValue::Float(val.as_float()),
        PropType::String => UValue::String(val.as_string()),
        PropType::Name => UValue::Name(val.as_name()),
        PropType::Vector => {
            let (x, y, z) = val.as_vector();
            UValue::Vector(x, y, z)
        }
        PropType::Rotator => {
            let (p, y, r) = val.as_rotator();
            UValue::Rotator(p, y, r)
        }
        _ => val,
    }
}

pub fn eval_binary(op: BinaryOp, lhs: UValue, rhs: UValue) -> UValue {
    let any_float = matches!(lhs, UValue::Float(_)) || matches!(rhs, UValue::Float(_));

    match op {
        BinaryOp::Add => match (&lhs, &rhs) {
            (UValue::Vector(ax, ay, az), UValue::Vector(bx, by, bz)) => {
                UValue::Vector(ax + bx, ay + by, az + bz)
            }
            (UValue::Rotator(ap, ay, ar), UValue::Rotator(bp, by, br)) => {
                UValue::Rotator(ap + bp, ay + by, ar + br)
            }
            (UValue::Color(ar, ag, ab, aa), UValue::Color(br, bg, bb, _)) => UValue::Color(
                ar.saturating_add(*br),
                ag.saturating_add(*bg),
                ab.saturating_add(*bb),
                *aa,
            ),
            _ if any_float => UValue::Float(lhs.as_float() + rhs.as_float()),
            _ => UValue::Int(lhs.as_int().wrapping_add(rhs.as_int())),
        },
        BinaryOp::Sub => match (&lhs, &rhs) {
            (UValue::Vector(ax, ay, az), UValue::Vector(bx, by, bz)) => {
                UValue::Vector(ax - bx, ay - by, az - bz)
            }
            (UValue::Rotator(ap, ay, ar), UValue::Rotator(bp, by, br)) => {
                UValue::Rotator(ap - bp, ay - by, ar - br)
            }
            (UValue::Color(ar, ag, ab, aa), UValue::Color(br, bg, bb, _)) => UValue::Color(
                ar.saturating_sub(*br),
                ag.saturating_sub(*bg),
                ab.saturating_sub(*bb),
                *aa,
            ),
            _ if any_float => UValue::Float(lhs.as_float() - rhs.as_float()),
            _ => UValue::Int(lhs.as_int().wrapping_sub(rhs.as_int())),
        },
        BinaryOp::Mul => match (&lhs, &rhs) {
            (UValue::Vector(ax, ay, az), UValue::Vector(bx, by, bz)) => {
                UValue::Vector(ax * bx, ay * by, az * bz)
            }
            (UValue::Vector(x, y, z), s) => {
                let k = s.as_float();
                UValue::Vector(x * k, y * k, z * k)
            }
            (s, UValue::Vector(x, y, z)) => {
                let k = s.as_float();
                UValue::Vector(x * k, y * k, z * k)
            }
            (UValue::Rotator(p, y, r), s) => {
                let k = s.as_float();
                UValue::Rotator((*p as f32 * k) as i32, (*y as f32 * k) as i32, (*r as f32 * k) as i32)
            }
            (s, UValue::Rotator(p, y, r)) => {
                let k = s.as_float();
                UValue::Rotator((*p as f32 * k) as i32, (*y as f32 * k) as i32, (*r as f32 * k) as i32)
            }
            (UValue::Color(r, g, b, a), s) => {
                let k = s.as_float().max(0.0);
                UValue::Color(
                    (*r as f32 * k).min(255.0) as u8,
                    (*g as f32 * k).min(255.0) as u8,
                    (*b as f32 * k).min(255.0) as u8,
                    *a,
                )
            }
            (s, UValue::Color(r, g, b, a)) => {
                let k = s.as_float().max(0.0);
                UValue::Color(
                    (*r as f32 * k).min(255.0) as u8,
                    (*g as f32 * k).min(255.0) as u8,
                    (*b as f32 * k).min(255.0) as u8,
                    *a,
                )
            }
            _ if any_float => UValue::Float(lhs.as_float() * rhs.as_float()),
            _ => UValue::Int(lhs.as_int().wrapping_mul(rhs.as_int())),
        },
        BinaryOp::Div => match (&lhs, &rhs) {
            (UValue::Vector(x, y, z), s) => {
                let k = s.as_float();
                if k.abs() <= 1e-12 {
                    UValue::Vector(0.0, 0.0, 0.0)
                } else {
                    UValue::Vector(x / k, y / k, z / k)
                }
            }
            (UValue::Rotator(p, y, r), s) => {
                let k = s.as_float();
                if k.abs() <= 1e-12 {
                    UValue::Rotator(0, 0, 0)
                } else {
                    UValue::Rotator(
                        (*p as f32 / k) as i32,
                        (*y as f32 / k) as i32,
                        (*r as f32 / k) as i32,
                    )
                }
            }
            _ if any_float => {
                let d = rhs.as_float();
                UValue::Float(if d.abs() <= 1e-12 {
                    0.0
                } else {
                    lhs.as_float() / d
                })
            }
            _ => {
                let d = rhs.as_int();
                UValue::Int(if d == 0 {
                    0
                } else {
                    lhs.as_int().wrapping_div(d)
                })
            }
        },
        BinaryOp::Mod => {
            let b = rhs.as_float();
            UValue::Float(if b.abs() <= 1e-12 {
                0.0
            } else {
                lhs.as_float() % b
            })
        }
        BinaryOp::Pow => UValue::Float(lhs.as_float().powf(rhs.as_float())),
        BinaryOp::Shl => UValue::Int(lhs.as_int().wrapping_shl((rhs.as_int() & 31) as u32)),
        BinaryOp::Shr => UValue::Int(lhs.as_int().wrapping_shr((rhs.as_int() & 31) as u32)),
        BinaryOp::UShr => {
            UValue::Int(((lhs.as_int() as u32).wrapping_shr((rhs.as_int() & 31) as u32)) as i32)
        }
        BinaryOp::BitAnd => UValue::Int(lhs.as_int() & rhs.as_int()),
        BinaryOp::BitXor => UValue::Int(lhs.as_int() ^ rhs.as_int()),
        BinaryOp::BitOr => UValue::Int(lhs.as_int() | rhs.as_int()),
        BinaryOp::LogicalXor => UValue::Bool(lhs.as_bool() ^ rhs.as_bool()),
        BinaryOp::Eq => UValue::Bool(lhs.ue_eq(&rhs)),
        BinaryOp::Ne => UValue::Bool(!lhs.ue_eq(&rhs)),
        BinaryOp::ApproxEq => match (&lhs, &rhs) {
            (UValue::String(a), UValue::String(b)) => UValue::Bool(a.eq_ignore_ascii_case(b)),
            _ => UValue::Bool((lhs.as_float() - rhs.as_float()).abs() < 1e-4),
        },
        BinaryOp::Lt => match (&lhs, &rhs) {
            (UValue::String(a), UValue::String(b)) => UValue::Bool(a < b),
            _ if any_float => UValue::Bool(lhs.as_float() < rhs.as_float()),
            _ => UValue::Bool(lhs.as_int() < rhs.as_int()),
        },
        BinaryOp::Le => match (&lhs, &rhs) {
            (UValue::String(a), UValue::String(b)) => UValue::Bool(a <= b),
            _ if any_float => UValue::Bool(lhs.as_float() <= rhs.as_float()),
            _ => UValue::Bool(lhs.as_int() <= rhs.as_int()),
        },
        BinaryOp::Gt => match (&lhs, &rhs) {
            (UValue::String(a), UValue::String(b)) => UValue::Bool(a > b),
            _ if any_float => UValue::Bool(lhs.as_float() > rhs.as_float()),
            _ => UValue::Bool(lhs.as_int() > rhs.as_int()),
        },
        BinaryOp::Ge => match (&lhs, &rhs) {
            (UValue::String(a), UValue::String(b)) => UValue::Bool(a >= b),
            _ if any_float => UValue::Bool(lhs.as_float() >= rhs.as_float()),
            _ => UValue::Bool(lhs.as_int() >= rhs.as_int()),
        },
        BinaryOp::Concat => UValue::String(format!("{}{}", lhs.as_string(), rhs.as_string())),
        BinaryOp::SpaceConcat => {
            UValue::String(format!("{} {}", lhs.as_string(), rhs.as_string()))
        }
        BinaryOp::Dot => UValue::Float(vector_dot(lhs.as_vector(), rhs.as_vector())),
        BinaryOp::Cross => {
            let (x, y, z) = vector_cross(lhs.as_vector(), rhs.as_vector());
            UValue::Vector(x, y, z)
        }
        BinaryOp::ClockwiseFrom => UValue::Bool(clockwise_from(lhs.as_int(), rhs.as_int())),
    }
}
