//! Compilador de UnrealScript 2.x (`.uc` e `.usir.json`) para `UClass` + bytecode (`BytecodeChunk`).

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::bytecode::{ArgSpec, AssignOp, BinaryOp, BytecodeChunk, Op, UnaryOp};
use super::ini::split_indexed_key;
use super::lexer::{lex_uc_source, LexToken, TokKind};
use super::object::{
    DefaultPropEntry, FunctionKind, PropFlags, PropType, ReplicationRule, SubobjectTemplate,
    UClass, UEnum, UFunction, UProperty, UState, UStruct,
};
use super::value::{parse_property_literal, UValue};

/// Fontes sinteticas dos pacotes nativos ausentes no fork publico (`IpDrv` stub e `Window` stub).
pub fn builtin_stub_sources() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "IpDrv",
            r#"
class InternetInfo extends Info native transient;
"#,
        ),
        (
            "IpDrv",
            r#"
class InternetLink extends InternetInfo native transient;

enum ELinkMode { MODE_Text, MODE_Line, MODE_Binary };
enum ELineMode { LMODE_auto, LMODE_DOS, LMODE_UNIX, LMODE_MAC };
enum EReceiveMode { RMODE_Manual, RMODE_Event };

struct IpAddr {
    var int Addr;
    var int Port;
};

var ELinkMode LinkMode;
var ELineMode InLineMode;
var ELineMode OutLineMode;
var EReceiveMode ReceiveMode;
var const int Socket;
var const int Port;
var const int RemoteSocket;
var private native const int PrivateResolveInfo;
var const int DataPending;
var const int BroadcastAddr;

native function bool IsDataPending();
native function bool ParseURL(coerce string URL, out string Addr, out int Port, out string LevelName, out string EntryName);
native function Resolve(coerce string Domain);
native function int GetLastError();
native function string IpAddrToString(IpAddr Arg);
native function bool StringToIpAddr(string Str, out IpAddr Addr);
native function string Validate(string Challenge, string GameName);
native function GetLocalIP(out IpAddr Arg);

event Resolved(IpAddr Addr);
event ResolveFailed();
"#,
        ),
        (
            "IpDrv",
            r#"
class TcpLink extends InternetLink native transient;

enum ELinkState {
    STATE_Initialized,
    STATE_Ready,
    STATE_Listening,
    STATE_Connecting,
    STATE_Connected,
    STATE_ListenClosePending,
    STATE_ConnectClosePending,
    STATE_ListenClosing,
    STATE_ConnectClosing
};

var ELinkState LinkState;
var IpAddr RemoteAddr;
var class<TcpLink> AcceptClass;
var array<byte> SendFIFO;

native function int BindPort(optional int Port, optional bool bUseNextAvailable);
native function bool Listen();
native function bool Open(IpAddr Addr);
native function bool Close();
native function bool IsConnected();
native function int SendText(coerce string Str);
native function int SendBinary(int Count, byte B[255]);
native function int ReadText(out string Str);
native function int ReadBinary(int Count, out byte B[255]);

event Accepted();
event Opened();
event Closed();
event ReceivedText(string Text);
event ReceivedLine(string Line);
event ReceivedBinary(int Count, byte B[255]);
"#,
        ),
        (
            "IpDrv",
            r#"
class UdpLink extends InternetLink native transient;

var const int BroadcastAddr;

native function int BindPort(optional int Port, optional bool bUseNextAvailable);
native function bool SendText(IpAddr Addr, coerce string Str);
native function bool SendBinary(IpAddr Addr, int Count, byte B[255]);
native function int ReadText(out IpAddr Addr, out string Str);
native function int ReadBinary(out IpAddr Addr, int Count, out byte B[255]);

event ReceivedText(IpAddr Addr, string Text);
event ReceivedLine(IpAddr Addr, string Line);
event ReceivedBinary(IpAddr Addr, int Count, byte B[255]);
"#,
        ),
        (
            "Window",
            r#"
class WindowManager extends Subsystem native;

native function bool IsHeadless();
native function GetDesktopSize(out int Width, out int Height);
"#,
        ),
    ]
}

/// Extrai `(package, Vec<(class_name, source)>)` de um arquivo `.usir.json` gerado por `tools/uscc`.
pub fn extract_usir_classes(json_text: &str) -> Result<(String, Vec<(String, String)>), String> {
    let bytes = json_text.as_bytes();
    let mut i = 0usize;
    let mut pkg_name = String::new();
    let mut classes = Vec::new();

    while i < bytes.len() {
        if bytes[i] == b'"' {
            let (key, next_i) = parse_json_string(json_text, i)?;
            i = skip_json_ws(bytes, next_i);
            if i < bytes.len() && bytes[i] == b':' {
                i = skip_json_ws(bytes, i + 1);
                if key == "package" && i < bytes.len() && bytes[i] == b'"' {
                    let (val, ni) = parse_json_string(json_text, i)?;
                    pkg_name = val;
                    i = ni;
                    continue;
                } else if key == "classes" && i < bytes.len() && bytes[i] == b'[' {
                    i += 1;
                    while i < bytes.len() {
                        i = skip_json_ws(bytes, i);
                        if i >= bytes.len() || bytes[i] == b']' {
                            i += 1;
                            break;
                        }
                        if bytes[i] == b',' {
                            i += 1;
                            continue;
                        }
                        if bytes[i] == b'{' {
                            let (cls_entry, ni) = parse_usir_class_obj(json_text, i)?;
                            classes.push(cls_entry);
                            i = ni;
                        } else {
                            i += 1;
                        }
                    }
                    continue;
                }
            }
            continue;
        }
        i += 1;
    }

    if pkg_name.is_empty() {
        return Err("campo 'package' ausente em .usir.json".to_string());
    }
    Ok((pkg_name, classes))
}

fn skip_json_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn parse_json_string(text: &str, start_quote: usize) -> Result<(String, usize), String> {
    let bytes = text.as_bytes();
    if bytes.get(start_quote) != Some(&b'"') {
        return Err("esperava '\"' em JSON".to_string());
    }
    let mut out = String::new();
    let mut i = start_quote + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return Ok((out, i + 1));
        }
        if b == b'\\' {
            i += 1;
            if i >= bytes.len() {
                return Err("escape JSON truncado".to_string());
            }
            match bytes[i] {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    if i + 4 >= bytes.len() {
                        return Err("escape \\u JSON truncado".to_string());
                    }
                    let hex = &text[i + 1..i + 5];
                    let code = u32::from_str_radix(hex, 16)
                        .map_err(|_| format!("escape \\u invalido: {hex}"))?;
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                    }
                    i += 4;
                }
                other => out.push(other as char),
            }
            i += 1;
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Err("string JSON nao terminada".to_string())
}

fn skip_json_value(text: &str, mut i: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    i = skip_json_ws(bytes, i);
    if i >= bytes.len() {
        return Ok(i);
    }
    match bytes[i] {
        b'"' => Ok(parse_json_string(text, i)?.1),
        b'{' | b'[' => {
            let open = bytes[i];
            let close = if open == b'{' { b'}' } else { b']' };
            let mut depth = 1usize;
            i += 1;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'"' {
                    i = parse_json_string(text, i)?.1;
                    continue;
                }
                if bytes[i] == open {
                    depth += 1;
                } else if bytes[i] == close {
                    depth -= 1;
                }
                i += 1;
            }
            Ok(i)
        }
        _ => {
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b',' | b'}' | b']')
            {
                i += 1;
            }
            Ok(i)
        }
    }
}

fn parse_usir_class_obj(text: &str, start_brace: usize) -> Result<((String, String), usize), String> {
    let bytes = text.as_bytes();
    let mut i = start_brace + 1;
    let mut name = String::new();
    let mut source = String::new();

    while i < bytes.len() {
        i = skip_json_ws(bytes, i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'}' {
            return Ok(((name, source), i + 1));
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            let (key, ni) = parse_json_string(text, i)?;
            i = skip_json_ws(bytes, ni);
            if i < bytes.len() && bytes[i] == b':' {
                i = skip_json_ws(bytes, i + 1);
                if key == "name" && i < bytes.len() && bytes[i] == b'"' {
                    let (v, after) = parse_json_string(text, i)?;
                    name = v;
                    i = after;
                } else if key == "source" && i < bytes.len() && bytes[i] == b'"' {
                    let (v, after) = parse_json_string(text, i)?;
                    source = v;
                    i = after;
                } else {
                    i = skip_json_value(text, i)?;
                }
            }
        } else {
            i += 1;
        }
    }
    Err("objeto de classe .usir.json nao terminado".to_string())
}

/// Compila um arquivo `.uc` em uma `UClass` completa com funcoes/estados compilados para bytecode.
pub fn compile_uc_class(package: &str, source: &str) -> Result<UClass, String> {
    let lexed = lex_uc_source(source)?;
    let mut parser = ClassParser {
        package,
        tokens: &lexed.tokens,
        pos: 0,
    };
    let mut cls = parser.parse_class()?;
    if let Some(def_block) = &lexed.default_properties_block {
        parse_default_properties_block(def_block, &mut cls);
    }
    Ok(cls)
}

struct ClassParser<'a> {
    package: &'a str,
    tokens: &'a [LexToken],
    pos: usize,
}

impl<'a> ClassParser<'a> {
    fn peek(&self) -> &'a LexToken {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_at(&self, offset: usize) -> &'a LexToken {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn next_tok(&mut self) -> &'a LexToken {
        let tok = self.peek();
        if !matches!(tok.kind, TokKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek().kind, TokKind::Eof)
    }

    fn check_sym(&self, sym: &str) -> bool {
        matches!(&self.peek().kind, TokKind::Sym(s) if s == sym)
    }

    fn eat_sym(&mut self, sym: &str) -> bool {
        if self.check_sym(sym) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: &str) -> Result<(), String> {
        if self.eat_sym(sym) {
            Ok(())
        } else {
            Err(format!(
                "line {}: expected '{}', found {:?}",
                self.peek().line,
                sym,
                self.peek().kind
            ))
        }
    }

    fn check_kw(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, TokKind::Ident(s) if s.eq_ignore_ascii_case(kw))
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.check_kw(kw) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_ident(&mut self) -> Result<String, String> {
        match &self.peek().kind {
            TokKind::Ident(s) => {
                let out = s.clone();
                self.pos += 1;
                Ok(out)
            }
            other => Err(format!(
                "line {}: expected identifier, found {:?}",
                self.peek().line,
                other
            )),
        }
    }

    fn skip_balanced_parens(&mut self) {
        if !self.eat_sym("(") {
            return;
        }
        let mut depth = 1usize;
        while !self.is_eof() && depth > 0 {
            if self.eat_sym("(") {
                depth += 1;
            } else if self.eat_sym(")") {
                depth -= 1;
            } else {
                self.pos += 1;
            }
        }
    }

    fn skip_to_semicolon(&mut self) {
        let mut brace_depth = 0usize;
        while !self.is_eof() {
            if self.eat_sym("{") {
                brace_depth += 1;
            } else if self.eat_sym("}") {
                if brace_depth == 0 {
                    break;
                }
                brace_depth -= 1;
            } else if brace_depth == 0 && self.eat_sym(";") {
                break;
            } else {
                self.pos += 1;
            }
        }
    }

    fn parse_qualified_name(&mut self) -> Result<String, String> {
        let mut out = self.expect_ident()?;
        while self.eat_sym(".") {
            let part = self.expect_ident()?;
            out.push('.');
            out.push_str(&part);
        }
        Ok(out)
    }

    fn parse_class(&mut self) -> Result<UClass, String> {
        while !self.is_eof() && !self.check_kw("class") && !self.check_kw("interface") {
            self.pos += 1;
        }
        if self.is_eof() {
            return Err("declaracao de class ausente".to_string());
        }
        self.pos += 1; // class | interface
        let class_name = self.expect_ident()?;
        let mut parent = None;
        if self.eat_kw("extends") || self.eat_kw("expands") {
            parent = Some(self.parse_qualified_name()?);
        } else if !class_name.eq_ignore_ascii_case("object") {
            parent = Some("Object".to_string());
        }

        let mut cls = UClass::new(self.package, class_name, parent);

        // Modificadores do cabecalho da classe ate `;`
        while !self.is_eof() && !self.eat_sym(";") {
            if let TokKind::Ident(m) = &self.peek().kind {
                let low = m.to_ascii_lowercase();
                self.pos += 1;
                match low.as_str() {
                    "native" | "intrinsic" => {
                        cls.is_native = true;
                        if self.check_sym("(") {
                            self.skip_balanced_parens();
                        }
                    }
                    "nativereplication" => cls.is_nativereplication = true,
                    "noexport" => cls.is_noexport = true,
                    "abstract" => cls.is_abstract = true,
                    "transient" => cls.is_transient = true,
                    "perobjectconfig" => cls.is_perobjectconfig = true,
                    "placeable" => cls.is_placeable = true,
                    "within" => {
                        if let Ok(w) = self.parse_qualified_name() {
                            cls.within_class = Some(w);
                        }
                    }
                    "config" => {
                        if self.eat_sym("(") {
                            let cfg_name = self.expect_ident().unwrap_or_default();
                            let _ = self.eat_sym(")");
                            cls.config_name = Some(cfg_name);
                        } else if cls.config_name.is_none() {
                            cls.config_name = Some(String::new());
                        }
                    }
                    _ => {
                        if self.check_sym("(") {
                            self.skip_balanced_parens();
                        }
                    }
                }
            } else {
                self.pos += 1;
            }
        }

        // Declaracoes de topo da classe
        while !self.is_eof() {
            if self.eat_sym(";") {
                continue;
            }
            if self.check_kw("const") {
                self.parse_const_decl(&mut cls)?;
            } else if self.check_kw("enum") {
                let en = self.parse_enum_decl(&mut cls)?;
                cls.enums.insert(en.name.to_ascii_lowercase(), en);
                let _ = self.eat_sym(";");
            } else if self.check_kw("struct") {
                let st = self.parse_struct_decl(&mut cls)?;
                cls.structs.insert(st.name.to_ascii_lowercase(), st);
                let _ = self.eat_sym(";");
            } else if self.check_kw("var") {
                let props = self.parse_var_decl(&mut cls)?;
                for p in props {
                    cls.add_property(p);
                }
            } else if self.check_kw("replication") {
                self.parse_replication_block(&mut cls)?;
            } else if self.is_state_start() {
                let st = self.parse_state_decl(&cls)?;
                cls.states.insert(st.name.to_ascii_lowercase(), st);
            } else if self.is_callable_start() {
                let func = Rc::new(self.parse_callable_decl(&cls, None)?);
                match func.kind {
                    FunctionKind::Operator(_)
                    | FunctionKind::PreOperator
                    | FunctionKind::PostOperator => {
                        cls.operators.push(func);
                    }
                    FunctionKind::Delegate => {
                        cls.add_property(UProperty {
                            name: func.name.clone(),
                            prop_type: PropType::Delegate(func.name.clone()),
                            flags: PropFlags::default(),
                            category: None,
                        });
                        cls.functions.insert(func.name.to_ascii_lowercase(), func);
                    }
                    _ => {
                        cls.functions.insert(func.name.to_ascii_lowercase(), func);
                    }
                }
            } else {
                self.skip_to_semicolon();
            }
        }

        Ok(cls)
    }

    fn is_state_start(&self) -> bool {
        let mut k = 0usize;
        while let TokKind::Ident(s) = &self.peek_at(k).kind {
            let low = s.to_ascii_lowercase();
            if low == "state" {
                return true;
            }
            if matches!(low.as_str(), "auto" | "simulated") {
                k += 1;
            } else {
                break;
            }
        }
        false
    }

    fn is_callable_start(&self) -> bool {
        let mut k = 0usize;
        while !matches!(self.peek_at(k).kind, TokKind::Eof) {
            match &self.peek_at(k).kind {
                TokKind::Ident(s) => {
                    let low = s.to_ascii_lowercase();
                    if matches!(
                        low.as_str(),
                        "function"
                            | "event"
                            | "operator"
                            | "preoperator"
                            | "postoperator"
                            | "delegate"
                    ) {
                        return true;
                    }
                    if matches!(
                        low.as_str(),
                        "native"
                            | "intrinsic"
                            | "static"
                            | "final"
                            | "simulated"
                            | "exec"
                            | "latent"
                            | "singular"
                            | "iterator"
                            | "private"
                            | "protected"
                            | "public"
                            | "coerce"
                    ) {
                        k += 1;
                        if matches!(&self.peek_at(k).kind, TokKind::Sym(sym) if sym == "(") {
                            while !matches!(self.peek_at(k).kind, TokKind::Eof) {
                                if matches!(&self.peek_at(k).kind, TokKind::Sym(sym) if sym == ")")
                                {
                                    k += 1;
                                    break;
                                }
                                k += 1;
                            }
                        }
                    } else {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        false
    }

    fn parse_const_decl(&mut self, cls: &mut UClass) -> Result<(), String> {
        self.pos += 1; // const
        let name = self.expect_ident()?;
        self.expect_sym("=")?;
        let val = self.parse_const_value(cls);
        let _ = self.eat_sym(";");
        cls.consts.insert(name.to_ascii_lowercase(), val);
        Ok(())
    }

    fn parse_const_value(&mut self, cls: &UClass) -> UValue {
        let neg = self.eat_sym("-");
        let _ = self.eat_sym("+");
        let val = match &self.peek().kind {
            TokKind::Int(i) => {
                let v = *i;
                self.pos += 1;
                UValue::Int(if neg { -v } else { v })
            }
            TokKind::Float(f) => {
                let v = *f;
                self.pos += 1;
                UValue::Float(if neg { -v } else { v })
            }
            TokKind::Str(s) => {
                let v = s.clone();
                self.pos += 1;
                UValue::String(v)
            }
            TokKind::Name(n) => {
                let v = n.clone();
                self.pos += 1;
                UValue::Name(v)
            }
            TokKind::Ident(id) => {
                let word = id.clone();
                let low = word.to_ascii_lowercase();
                self.pos += 1;
                if low == "true" {
                    UValue::Bool(true)
                } else if low == "false" {
                    UValue::Bool(false)
                } else if low == "none" {
                    UValue::None
                } else if low == "vect" && self.eat_sym("(") {
                    let x = self.parse_const_value(cls).as_float();
                    let _ = self.eat_sym(",");
                    let y = self.parse_const_value(cls).as_float();
                    let _ = self.eat_sym(",");
                    let z = self.parse_const_value(cls).as_float();
                    let _ = self.eat_sym(")");
                    UValue::Vector(x, y, z)
                } else if low == "rot" && self.eat_sym("(") {
                    let p = self.parse_const_value(cls).as_int();
                    let _ = self.eat_sym(",");
                    let y = self.parse_const_value(cls).as_int();
                    let _ = self.eat_sym(",");
                    let r = self.parse_const_value(cls).as_int();
                    let _ = self.eat_sym(")");
                    UValue::Rotator(p, y, r)
                } else if let TokKind::Name(asset_path) = &self.peek().kind {
                    let p = asset_path.clone();
                    self.pos += 1;
                    if low == "class" {
                        UValue::Class(p)
                    } else {
                        UValue::AssetRef {
                            class_name: word,
                            path: p,
                        }
                    }
                } else if let Some(existing) = cls.consts.get(&low) {
                    existing.clone()
                } else {
                    UValue::Name(word)
                }
            }
            _ => UValue::Int(0),
        };
        // Consome tokens extras ate `;`, `,` ou `)` caso seja expressao aritmetica constante simples.
        let mut acc = val;
        while !self.is_eof()
            && !self.check_sym(";")
            && !self.check_sym(",")
            && !self.check_sym(")")
            && !self.check_sym("]")
        {
            if self.eat_sym("+") {
                let rhs = self.parse_const_value(cls);
                acc = UValue::Int(acc.as_int().wrapping_add(rhs.as_int()));
            } else if self.eat_sym("-") {
                let rhs = self.parse_const_value(cls);
                acc = UValue::Int(acc.as_int().wrapping_sub(rhs.as_int()));
            } else if self.eat_sym("*") {
                let rhs = self.parse_const_value(cls);
                acc = UValue::Int(acc.as_int().wrapping_mul(rhs.as_int()));
            } else if self.eat_sym("|") {
                let rhs = self.parse_const_value(cls);
                acc = UValue::Int(acc.as_int() | rhs.as_int());
            } else if self.eat_sym("<<") {
                let rhs = self.parse_const_value(cls);
                acc = UValue::Int(acc.as_int().wrapping_shl(rhs.as_int() as u32));
            } else {
                self.pos += 1;
            }
        }
        acc
    }

    fn parse_enum_decl(&mut self, cls: &mut UClass) -> Result<UEnum, String> {
        self.pos += 1; // enum
        let name = self.expect_ident()?;
        self.expect_sym("{")?;
        let mut variants = Vec::new();
        while !self.is_eof() && !self.eat_sym("}") {
            if self.eat_sym(",") {
                continue;
            }
            if let TokKind::Ident(v) = &self.peek().kind {
                let vname = v.clone();
                self.pos += 1;
                let idx = variants.len() as u8;
                cls.consts
                    .insert(vname.to_ascii_lowercase(), UValue::Byte(idx));
                variants.push(vname);
            } else {
                self.pos += 1;
            }
        }
        Ok(UEnum { name, variants })
    }

    fn parse_struct_decl(&mut self, cls: &mut UClass) -> Result<UStruct, String> {
        self.pos += 1; // struct
        let mut is_native = false;
        // Modificadores opcionais antes do nome da struct: `native`, `export`, `long`, `transient`, `init`
        while let TokKind::Ident(m) = &self.peek().kind {
            let low = m.to_ascii_lowercase();
            if matches!(
                low.as_str(),
                "native" | "export" | "long" | "transient" | "init"
            ) {
                if low == "native" {
                    is_native = true;
                }
                self.pos += 1;
            } else {
                break;
            }
        }
        let name = self.expect_ident()?;
        let parent = if self.eat_kw("extends") || self.eat_kw("expands") {
            Some(self.parse_qualified_name()?)
        } else {
            None
        };
        self.expect_sym("{")?;
        let mut fields = Vec::new();
        while !self.is_eof() && !self.eat_sym("}") {
            if self.eat_sym(";") {
                continue;
            }
            if self.check_kw("var") {
                let mut f = self.parse_var_decl(cls)?;
                fields.append(&mut f);
            } else if self.check_kw("structcpptext") || self.check_kw("cpptext") {
                self.pos += 1;
                if self.eat_sym("{") {
                    let mut d = 1usize;
                    while !self.is_eof() && d > 0 {
                        if self.eat_sym("{") {
                            d += 1;
                        } else if self.eat_sym("}") {
                            d -= 1;
                        } else {
                            self.pos += 1;
                        }
                    }
                }
            } else {
                self.skip_to_semicolon();
            }
        }
        Ok(UStruct {
            name,
            parent,
            is_native,
            fields,
        })
    }

    fn parse_var_decl(&mut self, cls: &mut UClass) -> Result<Vec<UProperty>, String> {
        self.pos += 1; // var
        let mut category = None;
        if self.eat_sym("(") {
            if let TokKind::Ident(cat) = &self.peek().kind {
                category = Some(cat.clone());
                self.pos += 1;
            }
            let _ = self.eat_sym(")");
        }

        let mut flags = PropFlags::default();
        loop {
            let TokKind::Ident(w) = &self.peek().kind else {
                break;
            };
            let low = w.to_ascii_lowercase();
            match low.as_str() {
                "config" => flags.is_config = true,
                "globalconfig" => {
                    flags.is_config = true;
                    flags.is_globalconfig = true;
                }
                "localized" => flags.is_localized = true,
                "const" | "editconst" | "editconstarray" => flags.is_const = true,
                "transient" => flags.is_transient = true,
                "travel" => flags.is_travel = true,
                "native" | "intrinsic" => flags.is_native = true,
                "private" => flags.is_private = true,
                "protected" => flags.is_protected = true,
                "public" | "input" | "export" | "editinline" | "editinlineuse"
                | "editinlinenotify" | "edfindable" | "deprecated" | "automated" | "noimport" => {}
                _ => break,
            }
            self.pos += 1;
        }

        let base_type = self.parse_type_spec(cls, &mut flags)?;
        let mut props = Vec::new();
        loop {
            let name = self.expect_ident()?;
            let prop_type = if self.eat_sym("[") {
                let len = self.parse_static_array_len(cls);
                let _ = self.eat_sym("]");
                PropType::StaticArray(Box::new(base_type.clone()), len.max(1))
            } else {
                base_type.clone()
            };
            props.push(UProperty {
                name,
                prop_type,
                flags,
                category: category.clone(),
            });
            if !self.eat_sym(",") {
                break;
            }
        }
        let _ = self.eat_sym(";");
        Ok(props)
    }

    fn parse_static_array_len(&mut self, cls: &UClass) -> usize {
        let v = self.parse_const_value(cls);
        match v {
            UValue::Int(i) if i > 0 => i as usize,
            UValue::Byte(b) if b > 0 => b as usize,
            UValue::Name(n) => cls
                .enums
                .get(&n.to_ascii_lowercase())
                .map(|e| e.variants.len())
                .unwrap_or(16),
            _ => 16,
        }
    }

    fn parse_type_spec(
        &mut self,
        cls: &mut UClass,
        flags: &mut PropFlags,
    ) -> Result<PropType, String> {
        if self.check_kw("enum") {
            let en = self.parse_enum_decl(cls)?;
            let name = en.name.clone();
            cls.enums.insert(name.to_ascii_lowercase(), en);
            return Ok(PropType::Enum(name));
        }
        if self.check_kw("struct") {
            let st = self.parse_struct_decl(cls)?;
            let name = st.name.clone();
            cls.structs.insert(name.to_ascii_lowercase(), st);
            return Ok(PropType::Struct(name));
        }
        if self.eat_kw("array") {
            self.expect_sym("<")?;
            while let TokKind::Ident(m) = &self.peek().kind {
                match m.to_ascii_lowercase().as_str() {
                    "localized" => flags.is_localized = true,
                    "config" => flags.is_config = true,
                    "globalconfig" => {
                        flags.is_config = true;
                        flags.is_globalconfig = true;
                    }
                    "const" | "editconst" => flags.is_const = true,
                    "transient" => flags.is_transient = true,
                    "export" | "editinline" | "editinlineuse" | "editinlinenotify" | "init"
                    | "noimport" => {}
                    _ => break,
                }
                self.pos += 1;
            }
            let inner = self.parse_type_spec(cls, flags)?;
            self.expect_sym(">")?;
            return Ok(PropType::DynamicArray(Box::new(inner)));
        }
        if self.eat_kw("class") {
            if self.eat_sym("<") {
                let meta = self.parse_qualified_name()?;
                self.expect_sym(">")?;
                return Ok(PropType::Class(Some(meta)));
            }
            return Ok(PropType::Class(None));
        }
        let type_name = self.parse_qualified_name()?;
        Ok(classify_named_type(&type_name, cls))
    }

    fn parse_replication_block(&mut self, cls: &mut UClass) -> Result<(), String> {
        self.pos += 1; // replication
        self.expect_sym("{")?;
        while !self.is_eof() && !self.eat_sym("}") {
            let reliable = if self.eat_kw("reliable") {
                true
            } else if self.eat_kw("unreliable") {
                false
            } else {
                self.pos += 1;
                continue;
            };
            let _ = self.eat_kw("if");
            let mut cond_parts = Vec::new();
            if self.eat_sym("(") {
                let mut d = 1usize;
                while !self.is_eof() && d > 0 {
                    if self.eat_sym("(") {
                        d += 1;
                        cond_parts.push("(".to_string());
                    } else if self.eat_sym(")") {
                        d -= 1;
                        if d > 0 {
                            cond_parts.push(")".to_string());
                        }
                    } else {
                        cond_parts.push(token_display(self.next_tok()));
                    }
                }
            }
            let mut symbols = Vec::new();
            while !self.is_eof() && !self.eat_sym(";") && !self.check_sym("}") {
                if self.eat_sym(",") {
                    continue;
                }
                if let TokKind::Ident(sym) = &self.peek().kind {
                    symbols.push(sym.clone());
                }
                self.pos += 1;
            }
            cls.replications.push(ReplicationRule {
                reliable,
                condition: cond_parts.join(" "),
                symbols,
            });
        }
        Ok(())
    }

    fn parse_state_decl(&mut self, cls: &UClass) -> Result<UState, String> {
        let mut is_auto = false;
        let mut is_simulated = false;
        while let TokKind::Ident(m) = &self.peek().kind {
            let low = m.to_ascii_lowercase();
            if low == "auto" {
                is_auto = true;
                self.pos += 1;
            } else if low == "simulated" {
                is_simulated = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        self.expect_ident()?; // state
        if self.check_sym("(") {
            self.skip_balanced_parens();
        }
        let name = self.expect_ident()?;
        let parent_state = if self.eat_kw("extends") || self.eat_kw("expands") {
            Some(self.expect_ident()?)
        } else {
            None
        };
        self.expect_sym("{")?;

        let mut ignores = BTreeSet::new();
        let mut functions = BTreeMap::new();

        // `ignores` e funcoes do estado vem antes dos rotulos (`Begin:`).
        loop {
            if self.eat_sym(";") {
                continue;
            }
            if self.check_sym("}") || self.is_eof() {
                break;
            }
            if self.eat_kw("ignores") {
                while !self.is_eof() && !self.eat_sym(";") {
                    if self.eat_sym(",") {
                        continue;
                    }
                    if let TokKind::Ident(ig) = &self.peek().kind {
                        ignores.insert(ig.to_ascii_lowercase());
                    }
                    self.pos += 1;
                }
                continue;
            }
            if self.is_callable_start() {
                let func = Rc::new(self.parse_callable_decl(cls, Some(name.clone()))?);
                functions.insert(func.name.to_ascii_lowercase(), func);
                continue;
            }
            break;
        }

        // Restante do corpo do estado: rotulos (`Begin:`, etc.) e instrucoes latentes/script.
        let mut bc = BodyCompiler::new(cls, &[], false);
        while !self.is_eof() && !self.eat_sym("}") {
            let before = self.pos;
            bc.parse_stmt_or_label(self)?;
            if self.pos == before {
                self.pos += 1;
            }
        }
        bc.chunk.ops.push(Op::Stop);

        Ok(UState {
            name,
            parent_state,
            is_auto,
            is_simulated,
            ignores,
            functions,
            code: Rc::new(bc.chunk),
        })
    }

    fn parse_callable_decl(
        &mut self,
        cls: &UClass,
        state_name: Option<String>,
    ) -> Result<UFunction, String> {
        let mut is_native = false;
        let mut native_index = None;
        let mut is_static = false;
        let mut is_final = false;
        let mut is_simulated = false;
        let mut is_exec = false;
        let mut is_latent = false;
        let mut is_singular = false;
        let mut is_iterator = false;

        loop {
            let TokKind::Ident(w) = &self.peek().kind else {
                break;
            };
            let low = w.to_ascii_lowercase();
            match low.as_str() {
                "native" | "intrinsic" => {
                    is_native = true;
                    self.pos += 1;
                    if self.eat_sym("(") {
                        if let TokKind::Int(idx) = self.peek().kind {
                            native_index = Some(idx as u16);
                            self.pos += 1;
                        }
                        let _ = self.eat_sym(")");
                    }
                    continue;
                }
                "static" => is_static = true,
                "final" => is_final = true,
                "simulated" => is_simulated = true,
                "exec" => is_exec = true,
                "latent" => is_latent = true,
                "singular" => is_singular = true,
                "iterator" => is_iterator = true,
                "private" | "protected" | "public" | "coerce" => {}
                _ => break,
            }
            self.pos += 1;
        }

        let kw = self.expect_ident()?.to_ascii_lowercase();
        let mut kind = match kw.as_str() {
            "event" => FunctionKind::Event,
            "preoperator" => FunctionKind::PreOperator,
            "postoperator" => FunctionKind::PostOperator,
            "delegate" => FunctionKind::Delegate,
            "operator" => {
                let mut prec = 20u8;
                if self.eat_sym("(") {
                    if let TokKind::Int(p) = self.peek().kind {
                        prec = p as u8;
                        self.pos += 1;
                    }
                    let _ = self.eat_sym(")");
                }
                FunctionKind::Operator(prec)
            }
            _ => {
                if is_iterator {
                    FunctionKind::Iterator
                } else {
                    FunctionKind::Function
                }
            }
        };
        if is_iterator {
            kind = FunctionKind::Iterator;
        }

        // Tipo de retorno opcional + nome da funcao/operador antes de `(`
        let mut header_tokens = Vec::new();
        while !self.is_eof()
            && !self.check_sym("(")
            && !self.check_sym(";")
            && !self.check_sym("{")
        {
            header_tokens.push(self.next_tok().clone());
        }

        let (return_type, fn_name) = split_return_and_name(&header_tokens, cls);

        // Parametros `( ... )`
        let mut params = Vec::new();
        if self.eat_sym("(") {
            while !self.is_eof() && !self.eat_sym(")") {
                if self.eat_sym(",") {
                    continue;
                }
                let param = self.parse_param_decl(cls)?;
                params.push(param);
            }
        }

        // Modificadores pos-lista de parametros (raros, ex.: `const`)
        while let TokKind::Ident(w) = &self.peek().kind {
            if w.eq_ignore_ascii_case("const") {
                self.pos += 1;
            } else {
                break;
            }
        }

        let mut locals = Vec::new();
        let mut chunk = BytecodeChunk::default();
        if self.eat_sym(";") {
            chunk.ops.push(Op::Return { has_value: false });
        } else if self.eat_sym("{") {
            let mut bc = BodyCompiler::new(cls, &params, return_type.is_some());
            bc.parse_function_locals_and_body(self)?;
            locals = bc.locals;
            chunk = bc.chunk;
        }

        Ok(UFunction {
            name: fn_name,
            owner_class: cls.name.clone(),
            owner_package: cls.package.clone(),
            state_name,
            kind,
            is_native,
            native_index,
            is_static,
            is_final,
            is_simulated,
            is_exec,
            is_latent,
            is_singular,
            is_iterator,
            params,
            locals,
            return_type,
            code: Rc::new(chunk),
        })
    }

    fn parse_param_decl(&mut self, cls: &UClass) -> Result<UProperty, String> {
        let mut flags = PropFlags::default();
        loop {
            let TokKind::Ident(w) = &self.peek().kind else {
                break;
            };
            match w.to_ascii_lowercase().as_str() {
                "optional" => flags.is_optional = true,
                "out" => flags.is_out = true,
                "coerce" => flags.is_coerce = true,
                "skip" => flags.is_skip = true,
                "const" | "init" => flags.is_const = true,
                _ => break,
            }
            self.pos += 1;
        }

        let base_type = self.parse_param_type_spec(cls)?;
        let name = self.expect_ident()?;
        let prop_type = if self.eat_sym("[") {
            let len = self.parse_static_array_len(cls);
            let _ = self.eat_sym("]");
            PropType::StaticArray(Box::new(base_type), len.max(1))
        } else {
            base_type
        };

        Ok(UProperty {
            name,
            prop_type,
            flags,
            category: None,
        })
    }

    fn parse_param_type_spec(&mut self, cls: &UClass) -> Result<PropType, String> {
        if self.eat_kw("array") {
            self.expect_sym("<")?;
            while let TokKind::Ident(m) = &self.peek().kind {
                if matches!(
                    m.to_ascii_lowercase().as_str(),
                    "localized" | "config" | "globalconfig" | "const" | "editconst"
                    | "transient" | "export" | "editinline" | "editinlineuse"
                    | "editinlinenotify" | "init" | "noimport"
                ) {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            let inner = self.parse_param_type_spec(cls)?;
            self.expect_sym(">")?;
            return Ok(PropType::DynamicArray(Box::new(inner)));
        }
        if self.eat_kw("class") {
            if self.eat_sym("<") {
                let meta = self.parse_qualified_name()?;
                self.expect_sym(">")?;
                return Ok(PropType::Class(Some(meta)));
            }
            return Ok(PropType::Class(None));
        }
        let tn = self.parse_qualified_name()?;
        Ok(classify_named_type(&tn, cls))
    }
}

fn classify_named_type(type_name: &str, cls: &UClass) -> PropType {
    let short = type_name.rsplit('.').next().unwrap_or(type_name);
    let low = short.to_ascii_lowercase();
    match low.as_str() {
        "bool" => PropType::Bool,
        "byte" => PropType::Byte,
        "int" => PropType::Int,
        "float" => PropType::Float,
        "string" => PropType::String,
        "name" => PropType::Name,
        "vector" => PropType::Vector,
        "rotator" => PropType::Rotator,
        "color" => PropType::Color,
        "class" => PropType::Class(None),
        "object" => PropType::Object(None),
        _ => {
            if cls.enums.contains_key(&low) {
                PropType::Enum(short.to_string())
            } else if cls.structs.contains_key(&low)
                || matches!(
                    low.as_str(),
                    "guid"
                        | "plane"
                        | "coords"
                        | "range"
                        | "rangevector"
                        | "scale"
                        | "box"
                        | "boundingvolume"
                        | "matrix"
                        | "interpcurvepoint"
                        | "interpcurve"
                        | "ipaddr"
                )
            {
                PropType::Struct(short.to_string())
            } else {
                PropType::Object(Some(short.to_string()))
            }
        }
    }
}

fn has_two_arg_call_not_chained(tokens: &[LexToken], open_paren: usize) -> bool {
    if !matches!(tokens.get(open_paren).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == "(") {
        return false;
    }
    let mut k = open_paren + 1;
    let mut paren_d = 1usize;
    let mut bracket_d = 0usize;
    let mut commas = 0usize;
    let mut non_empty_seg = false;
    while k < tokens.len() && paren_d > 0 {
        match &tokens[k].kind {
            TokKind::Sym(s) if s == "(" => {
                if paren_d == 1 && bracket_d == 0 {
                    non_empty_seg = true;
                }
                paren_d += 1;
            }
            TokKind::Sym(s) if s == ")" => {
                paren_d -= 1;
                if paren_d == 0 {
                    if commas != 1 || !non_empty_seg {
                        return false;
                    }
                    let after = tokens.get(k + 1).map(|t| &t.kind);
                    return !matches!(after, Some(TokKind::Sym(n)) if n == "." || n == "[");
                }
            }
            TokKind::Sym(s) if s == "[" => {
                if paren_d == 1 && bracket_d == 0 {
                    non_empty_seg = true;
                }
                bracket_d += 1;
            }
            TokKind::Sym(s) if s == "]" => {
                bracket_d = bracket_d.saturating_sub(1);
            }
            TokKind::Sym(s) if s == "," && paren_d == 1 && bracket_d == 0 => {
                if !non_empty_seg {
                    return false;
                }
                commas += 1;
                non_empty_seg = false;
            }
            TokKind::Eof => return false,
            _ => {
                if paren_d == 1 && bracket_d == 0 {
                    non_empty_seg = true;
                }
            }
        }
        k += 1;
    }
    false
}

fn split_return_and_name(tokens: &[LexToken], cls: &UClass) -> (Option<PropType>, String) {
    if tokens.is_empty() {
        return (None, String::new());
    }
    let name_tok = &tokens[tokens.len() - 1];
    let fn_name = token_display(name_tok);
    let ret_slice = &tokens[..tokens.len() - 1];
    if ret_slice.is_empty() {
        return (None, fn_name);
    }
    // Filtra modificadores residuais como `coerce`
    let filtered: Vec<&LexToken> = ret_slice
        .iter()
        .filter(|t| !matches!(&t.kind, TokKind::Ident(s) if s.eq_ignore_ascii_case("coerce")))
        .collect();
    if filtered.is_empty() {
        return (None, fn_name);
    }
    if let TokKind::Ident(first) = &filtered[0].kind {
        if first.eq_ignore_ascii_case("array") && filtered.len() >= 4 {
            if let TokKind::Ident(inner) = &filtered[2].kind {
                return (
                    Some(PropType::DynamicArray(Box::new(classify_named_type(
                        inner, cls,
                    )))),
                    fn_name,
                );
            }
        }
        if first.eq_ignore_ascii_case("class") {
            if filtered.len() >= 4 {
                if let TokKind::Ident(meta) = &filtered[2].kind {
                    return (Some(PropType::Class(Some(meta.clone()))), fn_name);
                }
            }
            return (Some(PropType::Class(None)), fn_name);
        }
        let joined: String = filtered
            .iter()
            .map(|t| token_display(t))
            .collect::<Vec<_>>()
            .join("");
        return (Some(classify_named_type(&joined, cls)), fn_name);
    }
    (None, fn_name)
}

fn token_display(tok: &LexToken) -> String {
    match &tok.kind {
        TokKind::Ident(s) | TokKind::Sym(s) => s.clone(),
        TokKind::Int(i) => i.to_string(),
        TokKind::Float(f) => f.to_string(),
        TokKind::Str(s) => format!("\"{s}\""),
        TokKind::Name(n) => format!("'{n}'"),
        TokKind::Eof => String::new(),
    }
}

struct LoopContext {
    continue_target: Option<usize>,
    continue_patches: Vec<usize>,
    break_patches: Vec<usize>,
    iterator_depth_at_entry: usize,
    is_switch: bool,
}

struct BodyCompiler<'a> {
    cls: &'a UClass,
    locals: Vec<UProperty>,
    has_return_type: bool,
    chunk: BytecodeChunk,
    loops: Vec<LoopContext>,
    iterator_depth: usize,
}

impl<'a> BodyCompiler<'a> {
    fn new(cls: &'a UClass, _params: &[UProperty], has_return_type: bool) -> Self {
        Self {
            cls,
            locals: Vec::new(),
            has_return_type,
            chunk: BytecodeChunk::default(),
            loops: Vec::new(),
            iterator_depth: 0,
        }
    }

    fn emit(&mut self, op: Op) -> usize {
        let idx = self.chunk.ops.len();
        self.chunk.ops.push(op);
        idx
    }

    fn current_pc(&self) -> usize {
        self.chunk.ops.len()
    }

    fn patch_jump(&mut self, op_idx: usize, target: usize) {
        match &mut self.chunk.ops[op_idx] {
            Op::Jump(dst)
            | Op::JumpIfFalse(dst)
            | Op::JumpIfFalseKeep(dst)
            | Op::JumpIfTrueKeep(dst)
            | Op::SwitchCase(dst) => *dst = target,
            Op::BeginIterator { end_pc, .. } => *end_pc = target,
            Op::NextIterator { end_pc, .. } => *end_pc = target,
            _ => {}
        }
    }

    fn parse_function_locals_and_body(
        &mut self,
        p: &mut ClassParser<'_>,
    ) -> Result<(), String> {
        loop {
            while p.eat_sym(";") {}
            if !p.eat_kw("local") {
                break;
            }
            let base_ty = p.parse_param_type_spec(self.cls)?;
            loop {
                let vname = p.expect_ident()?;
                let prop_type = if p.eat_sym("[") {
                    let len = p.parse_static_array_len(self.cls);
                    let _ = p.eat_sym("]");
                    PropType::StaticArray(Box::new(base_ty.clone()), len.max(1))
                } else {
                    base_ty.clone()
                };
                self.locals.push(UProperty {
                    name: vname,
                    prop_type,
                    flags: PropFlags::default(),
                    category: None,
                });
                if !p.eat_sym(",") {
                    break;
                }
            }
            let _ = p.eat_sym(";");
        }

        while !p.is_eof() && !p.eat_sym("}") {
            let before = p.pos;
            self.parse_stmt_or_label(p)?;
            if p.pos == before {
                p.pos += 1;
            }
        }
        self.emit(Op::Return { has_value: false });
        Ok(())
    }

    fn parse_stmt_or_label(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        // Rotulo `LabelName:`
        if let TokKind::Ident(lbl) = &p.peek().kind {
            if matches!(&p.peek_at(1).kind, TokKind::Sym(s) if s == ":")
                && !lbl.eq_ignore_ascii_case("default")
            {
                let label_name = lbl.to_ascii_lowercase();
                p.pos += 2;
                self.chunk.labels.insert(label_name, self.current_pc());
                return Ok(());
            }
        }
        self.parse_stmt(p)
    }

    fn parse_stmt(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        if p.eat_sym(";") {
            return Ok(());
        }
        if p.eat_sym("{") {
            while !p.is_eof() && !p.eat_sym("}") {
                let before = p.pos;
                self.parse_stmt_or_label(p)?;
                if p.pos == before {
                    p.pos += 1;
                }
            }
            return Ok(());
        }
        if p.eat_kw("if") {
            p.expect_sym("(")?;
            self.parse_expr(p)?;
            p.expect_sym(")")?;
            let j_false = self.emit(Op::JumpIfFalse(0));
            self.parse_stmt(p)?;
            if p.eat_kw("else") {
                let j_end = self.emit(Op::Jump(0));
                let else_pc = self.current_pc();
                self.patch_jump(j_false, else_pc);
                self.parse_stmt(p)?;
                let end_pc = self.current_pc();
                self.patch_jump(j_end, end_pc);
            } else {
                let end_pc = self.current_pc();
                self.patch_jump(j_false, end_pc);
            }
            return Ok(());
        }
        if p.eat_kw("while") {
            let cond_pc = self.current_pc();
            p.expect_sym("(")?;
            self.parse_expr(p)?;
            p.expect_sym(")")?;
            let j_exit = self.emit(Op::JumpIfFalse(0));
            self.loops.push(LoopContext {
                continue_target: Some(cond_pc),
                continue_patches: Vec::new(),
                break_patches: vec![j_exit],
                iterator_depth_at_entry: self.iterator_depth,
                is_switch: false,
            });
            self.parse_stmt(p)?;
            self.emit(Op::Jump(cond_pc));
            let exit_pc = self.current_pc();
            let ctx = self.loops.pop().unwrap();
            for patch in ctx.break_patches {
                self.patch_jump(patch, exit_pc);
            }
            for patch in ctx.continue_patches {
                self.patch_jump(patch, cond_pc);
            }
            return Ok(());
        }
        if p.eat_kw("do") {
            let body_pc = self.current_pc();
            self.loops.push(LoopContext {
                continue_target: None,
                continue_patches: Vec::new(),
                break_patches: Vec::new(),
                iterator_depth_at_entry: self.iterator_depth,
                is_switch: false,
            });
            self.parse_stmt(p)?;
            let cond_pc = self.current_pc();
            let _ = p.eat_kw("until") || p.eat_kw("while");
            p.expect_sym("(")?;
            self.parse_expr(p)?;
            p.expect_sym(")")?;
            let _ = p.eat_sym(";");
            // Em UnrealScript `do { ... } until (cond)` repete enquanto `cond` for FALSE!
            self.emit(Op::JumpIfFalse(body_pc));
            let exit_pc = self.current_pc();
            let ctx = self.loops.pop().unwrap();
            for patch in ctx.continue_patches {
                self.patch_jump(patch, cond_pc);
            }
            for patch in ctx.break_patches {
                self.patch_jump(patch, exit_pc);
            }
            return Ok(());
        }
        if p.eat_kw("for") {
            p.expect_sym("(")?;
            if !p.eat_sym(";") {
                self.parse_expr(p)?;
                self.emit(Op::Pop);
                p.expect_sym(";")?;
            }
            let cond_pc = self.current_pc();
            let mut j_exit = None;
            if !p.eat_sym(";") {
                self.parse_expr(p)?;
                j_exit = Some(self.emit(Op::JumpIfFalse(0)));
                p.expect_sym(";")?;
            }
            let j_to_body = self.emit(Op::Jump(0));
            let step_pc = self.current_pc();
            if !p.check_sym(")") {
                self.parse_expr(p)?;
                self.emit(Op::Pop);
            }
            p.expect_sym(")")?;
            self.emit(Op::Jump(cond_pc));

            let body_pc = self.current_pc();
            self.patch_jump(j_to_body, body_pc);

            let mut breaks = Vec::new();
            if let Some(j) = j_exit {
                breaks.push(j);
            }
            self.loops.push(LoopContext {
                continue_target: Some(step_pc),
                continue_patches: Vec::new(),
                break_patches: breaks,
                iterator_depth_at_entry: self.iterator_depth,
                is_switch: false,
            });
            self.parse_stmt(p)?;
            self.emit(Op::Jump(step_pc));
            let exit_pc = self.current_pc();
            let ctx = self.loops.pop().unwrap();
            for patch in ctx.continue_patches {
                self.patch_jump(patch, step_pc);
            }
            for patch in ctx.break_patches {
                self.patch_jump(patch, exit_pc);
            }
            return Ok(());
        }
        if p.eat_kw("foreach") {
            return self.parse_foreach_stmt(p);
        }
        if p.eat_kw("switch") {
            return self.parse_switch_stmt(p);
        }
        if p.eat_kw("return") {
            for _ in 0..self.iterator_depth {
                self.emit(Op::PopIterator);
            }
            if p.eat_sym(";") {
                self.emit(Op::Return { has_value: false });
            } else {
                self.parse_expr(p)?;
                let _ = p.eat_sym(";");
                self.emit(Op::Return {
                    has_value: self.has_return_type,
                });
            }
            return Ok(());
        }
        if p.eat_kw("break") {
            let _ = p.eat_sym(";");
            if let Some(target_idx) = self.loops.iter().rposition(|_| true) {
                let iter_diff = self
                    .iterator_depth
                    .saturating_sub(self.loops[target_idx].iterator_depth_at_entry);
                for _ in 0..iter_diff {
                    self.emit(Op::PopIterator);
                }
                let j = self.emit(Op::Jump(0));
                self.loops[target_idx].break_patches.push(j);
            }
            return Ok(());
        }
        if p.eat_kw("continue") {
            let _ = p.eat_sym(";");
            if let Some(target_idx) = self.loops.iter().rposition(|l| !l.is_switch) {
                let iter_diff = self
                    .iterator_depth
                    .saturating_sub(self.loops[target_idx].iterator_depth_at_entry);
                for _ in 0..iter_diff {
                    self.emit(Op::PopIterator);
                }
                if let Some(dst) = self.loops[target_idx].continue_target {
                    self.emit(Op::Jump(dst));
                } else {
                    let j = self.emit(Op::Jump(0));
                    self.loops[target_idx].continue_patches.push(j);
                }
            }
            return Ok(());
        }
        if p.eat_kw("goto") {
            if p.eat_sym("(") {
                self.parse_expr(p)?;
                let _ = p.eat_sym(")");
            } else if let TokKind::Ident(lbl) = &p.peek().kind {
                let l = lbl.clone();
                p.pos += 1;
                self.emit(Op::PushName(l));
            } else {
                self.parse_expr(p)?;
            }
            let _ = p.eat_sym(";");
            self.emit(Op::GotoLabelExpr);
            return Ok(());
        }
        if p.eat_kw("stop") {
            let _ = p.eat_sym(";");
            self.emit(Op::Stop);
            return Ok(());
        }
        if p.eat_kw("assert") {
            let line = p.peek().line;
            p.expect_sym("(")?;
            self.parse_expr(p)?;
            p.expect_sym(")")?;
            let _ = p.eat_sym(";");
            self.emit(Op::Assert { line });
            return Ok(());
        }
        // Expressao como instrucao
        self.parse_expr(p)?;
        self.emit(Op::Pop);
        let _ = p.eat_sym(";");
        Ok(())
    }

    fn parse_foreach_stmt(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        // `foreach AllActors(...)` ou `foreach ctx.AllActors(...)`
        let first_ident = p.expect_ident()?;
        let (has_context, iter_name) = if p.eat_sym(".") {
            self.emit(Op::LoadVar(first_ident));
            let mut next_name = p.expect_ident()?;
            while p.eat_sym(".") {
                self.emit(Op::GetMember(next_name));
                next_name = p.expect_ident()?;
            }
            (true, next_name)
        } else {
            (false, first_ident)
        };

        let args = self.parse_call_args(p)?;
        let begin_op = self.emit(Op::BeginIterator {
            has_context,
            name: iter_name,
            args,
            end_pc: 0,
        });
        let next_pc = self.current_pc();
        let next_op = self.emit(Op::NextIterator {
            loop_pc: next_pc + 1,
            end_pc: 0,
        });

        let prev_iter_depth = self.iterator_depth;
        self.iterator_depth += 1;
        self.loops.push(LoopContext {
            continue_target: Some(next_pc),
            continue_patches: Vec::new(),
            break_patches: Vec::new(),
            iterator_depth_at_entry: prev_iter_depth,
            is_switch: false,
        });

        self.parse_stmt(p)?;
        self.emit(Op::Jump(next_pc));

        let exit_after_iter = self.current_pc();
        self.iterator_depth = prev_iter_depth;
        self.patch_jump(begin_op, exit_after_iter);
        self.patch_jump(next_op, exit_after_iter);

        let ctx = self.loops.pop().unwrap();
        for patch in ctx.continue_patches {
            self.patch_jump(patch, next_pc);
        }
        for patch in ctx.break_patches {
            self.patch_jump(patch, exit_after_iter);
        }
        Ok(())
    }

    fn parse_switch_stmt(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        self.parse_expr(p)?;
        p.expect_sym("{")?;

        self.loops.push(LoopContext {
            continue_target: None,
            continue_patches: Vec::new(),
            break_patches: Vec::new(),
            iterator_depth_at_entry: self.iterator_depth,
            is_switch: true,
        });

        let mut pending_fallthrough: Option<usize> = None;
        let mut prev_case_miss: Option<usize> = None;
        let mut saw_default = false;

        while !p.is_eof() && !p.eat_sym("}") {
            if p.eat_kw("case") {
                if let Some(miss) = prev_case_miss.take() {
                    let here = self.current_pc();
                    self.patch_jump(miss, here);
                }
                self.parse_expr(p)?;
                p.expect_sym(":")?;
                let case_jump = self.emit(Op::SwitchCase(0));
                let miss_jump = self.emit(Op::Jump(0));
                let body_start = self.current_pc();
                self.patch_jump(case_jump, body_start);
                if let Some(ft) = pending_fallthrough.take() {
                    self.patch_jump(ft, body_start);
                }
                prev_case_miss = Some(miss_jump);
            } else if p.check_kw("default") && matches!(&p.peek_at(1).kind, TokKind::Sym(s) if s == ":") {
                p.pos += 2;
                saw_default = true;
                if let Some(miss) = prev_case_miss.take() {
                    let here = self.current_pc();
                    self.patch_jump(miss, here);
                }
                self.emit(Op::Pop); // Desempilha o seletor do switch
                let body_start = self.current_pc();
                if let Some(ft) = pending_fallthrough.take() {
                    self.patch_jump(ft, body_start);
                }
            } else {
                let before = p.pos;
                self.parse_stmt_or_label(p)?;
                if p.pos == before {
                    p.pos += 1;
                }
                // Se o proximo token for `case` ou `default:`, salta o teste e cai direto no corpo!
                let next_is_default_label = p.check_kw("default")
                    && matches!(&p.peek_at(1).kind, TokKind::Sym(s) if s == ":");
                if p.check_kw("case") || next_is_default_label {
                    pending_fallthrough = Some(self.emit(Op::Jump(0)));
                }
            }
        }

        let after_loop_body = self.current_pc();
        if let Some(ft) = pending_fallthrough.take() {
            self.patch_jump(ft, after_loop_body);
        }
        if !saw_default {
            let skip_pop = self.emit(Op::Jump(0));
            let pop_pc = self.current_pc();
            if let Some(miss) = prev_case_miss.take() {
                self.patch_jump(miss, pop_pc);
            }
            self.emit(Op::Pop);
            let final_pc = self.current_pc();
            self.patch_jump(skip_pop, final_pc);
        } else if let Some(miss) = prev_case_miss.take() {
            self.patch_jump(miss, after_loop_body);
        }

        let end_pc = self.current_pc();
        let ctx = self.loops.pop().unwrap();
        for patch in ctx.break_patches {
            self.patch_jump(patch, end_pc);
        }
        Ok(())
    }

    // =========================================================================
    // Expressoes (precedencia completa UE2)
    // =========================================================================

    fn parse_expr(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        self.parse_assignment_expr(p)
    }

    fn parse_assignment_expr(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        if let Some(end_pos) = peek_lvalue_end(p.tokens, p.pos, usize::MAX) {
            if let Some(TokKind::Sym(sym)) = p.tokens.get(end_pos).map(|t| &t.kind) {
                let assign_op = match sym.as_str() {
                    "=" => Some((AssignOp::Set, false)),
                    "+=" => Some((AssignOp::AddAssign, true)),
                    "-=" => Some((AssignOp::SubAssign, true)),
                    "*=" => Some((AssignOp::MulAssign, true)),
                    "/=" => Some((AssignOp::DivAssign, true)),
                    "$=" => Some((AssignOp::ConcatAssign, true)),
                    "@=" => Some((AssignOp::SpaceConcatAssign, true)),
                    _ => None,
                };
                if let Some((aop, needs_old_val)) = assign_op {
                    self.emit_lvalue(p, needs_old_val)?;
                    p.pos += 1; // consome operador `=` / `+=` / ...
                    self.parse_assignment_expr(p)?;
                    self.emit(Op::Assign(aop));
                    return Ok(());
                }
            }
        }

        self.parse_ternary_expr(p)
    }

    fn parse_ternary_expr(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        self.parse_binary_prec(p, 40)?;
        if p.eat_sym("?") {
            let j_false = self.emit(Op::JumpIfFalse(0));
            self.parse_expr(p)?;
            p.expect_sym(":")?;
            let j_end = self.emit(Op::Jump(0));
            let else_pc = self.current_pc();
            self.patch_jump(j_false, else_pc);
            self.parse_ternary_expr(p)?;
            let end_pc = self.current_pc();
            self.patch_jump(j_end, end_pc);
        }
        Ok(())
    }

    /// Precedencia UE2: numero MENOR = liga MAIS FORTE (`12` = `**`, `40` = `$` / `@`).
    fn parse_binary_prec(
        &mut self,
        p: &mut ClassParser<'_>,
        max_prec: u8,
    ) -> Result<(), String> {
        self.parse_unary_expr(p)?;

        loop {
            let Some((prec, op_kind, tok_consume)) = peek_binary_op(p) else {
                break;
            };
            if prec > max_prec {
                break;
            }
            p.pos += tok_consume;

            match op_kind {
                BinToken::ShortCircuitAnd => {
                    let j_keep = self.emit(Op::JumpIfFalseKeep(0));
                    self.parse_binary_prec(p, prec - 1)?;
                    // Converte resultado RHS para bool
                    self.emit(Op::Cast {
                        target_type: "bool".to_string(),
                        meta_class: None,
                    });
                    let after = self.current_pc();
                    self.patch_jump(j_keep, after);
                }
                BinToken::ShortCircuitOr => {
                    let j_keep = self.emit(Op::JumpIfTrueKeep(0));
                    self.parse_binary_prec(p, prec - 1)?;
                    self.emit(Op::Cast {
                        target_type: "bool".to_string(),
                        meta_class: None,
                    });
                    let after = self.current_pc();
                    self.patch_jump(j_keep, after);
                }
                BinToken::Standard(bop) => {
                    self.parse_binary_prec(p, prec - 1)?;
                    self.emit(Op::Binary(bop));
                }
            }
        }
        Ok(())
    }

    fn parse_unary_expr(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        if p.eat_sym("!") {
            self.parse_unary_expr(p)?;
            self.emit(Op::Unary(UnaryOp::Not));
            return Ok(());
        }
        if p.eat_sym("-") {
            self.parse_unary_expr(p)?;
            self.emit(Op::Unary(UnaryOp::Neg));
            return Ok(());
        }
        if p.eat_sym("+") {
            return self.parse_unary_expr(p);
        }
        if p.eat_sym("~") {
            self.parse_unary_expr(p)?;
            self.emit(Op::Unary(UnaryOp::BitNot));
            return Ok(());
        }
        if p.eat_sym("++") {
            self.emit_lvalue(p, true)?;
            self.emit(Op::IncDec {
                is_inc: true,
                is_post: false,
            });
            return Ok(());
        }
        if p.eat_sym("--") {
            self.emit_lvalue(p, true)?;
            self.emit(Op::IncDec {
                is_inc: false,
                is_post: false,
            });
            return Ok(());
        }
        if p.eat_kw("new") {
            let mut has_outer = false;
            let mut has_name = false;
            let mut has_flags = false;
            if p.eat_sym("(") {
                if !p.eat_sym(")") {
                    if !p.check_sym(",") {
                        self.parse_expr(p)?;
                        has_outer = true;
                    }
                    if p.eat_sym(",") {
                        if !p.check_sym(",") && !p.check_sym(")") {
                            self.parse_expr(p)?;
                            has_name = true;
                        }
                        if p.eat_sym(",") && !p.check_sym(")") {
                            self.parse_expr(p)?;
                            has_flags = true;
                        }
                    }
                    p.expect_sym(")")?;
                }
            }
            self.parse_unary_expr(p)?;
            self.emit(Op::NewObject {
                has_outer,
                has_name,
                has_flags,
            });
            return Ok(());
        }

        // Pos-incremento / pos-decremento sobre LValue (verificacao linear sem recursao)
        if let Some(end_pos) = peek_lvalue_end(p.tokens, p.pos, usize::MAX) {
            if matches!(
                p.tokens.get(end_pos).map(|t| &t.kind),
                Some(TokKind::Sym(s)) if s == "++" || s == "--"
            ) {
                self.emit_lvalue(p, true)?;
                let is_inc = p.eat_sym("++");
                if !is_inc {
                    p.eat_sym("--");
                }
                self.emit(Op::IncDec {
                    is_inc,
                    is_post: true,
                });
                return Ok(());
            }
        }

        self.parse_postfix_expr(p)
    }

    fn parse_postfix_expr(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        self.parse_primary_expr(p)?;

        loop {
            if p.eat_sym("[") {
                self.parse_expr(p)?;
                p.expect_sym("]")?;
                self.emit(Op::GetIndex);
                continue;
            }
            if p.eat_sym(".") {
                if p.eat_kw("default") {
                    p.expect_sym(".")?;
                    let prop = p.expect_ident()?;
                    self.emit(Op::LoadDefault {
                        class_from_stack: true,
                        prop,
                    });
                    continue;
                }
                if p.eat_kw("static") {
                    p.expect_sym(".")?;
                    let fn_name = p.expect_ident()?;
                    let args = self.parse_call_args(p)?;
                    self.emit(Op::CallStatic {
                        explicit_class: None,
                        name: fn_name,
                        args,
                    });
                    continue;
                }
                let member = p.expect_ident()?;
                if p.check_sym("(") {
                    let args = self.parse_call_args(p)?;
                    self.emit(Op::CallContext { name: member, args });
                } else {
                    self.emit(Op::GetMember(member));
                }
                continue;
            }
            break;
        }
        Ok(())
    }

    fn parse_primary_expr(&mut self, p: &mut ClassParser<'_>) -> Result<(), String> {
        // Caso especial: `arr.Insert(i, count)` ou `arr.Remove(i, count)` sobre um LValue!
        let saved_pos = p.pos;
        let saved_len = self.chunk.ops.len();
        if let Some(is_insert) = self.try_parse_dynarray_mut_op(p)? {
            self.emit(if is_insert {
                Op::DynArrayInsert
            } else {
                Op::DynArrayRemove
            });
            self.emit(Op::PushNone);
            return Ok(());
        }
        self.chunk.ops.truncate(saved_len);
        p.pos = saved_pos;

        if p.eat_sym("(") {
            self.parse_expr(p)?;
            p.expect_sym(")")?;
            return Ok(());
        }

        match p.peek().kind.clone() {
            TokKind::Int(i) => {
                p.pos += 1;
                self.emit(Op::PushInt(i));
                Ok(())
            }
            TokKind::Float(f) => {
                p.pos += 1;
                self.emit(Op::PushFloat(f));
                Ok(())
            }
            TokKind::Str(s) => {
                p.pos += 1;
                self.emit(Op::PushString(s));
                Ok(())
            }
            TokKind::Name(n) => {
                p.pos += 1;
                self.emit(Op::PushName(n));
                Ok(())
            }
            TokKind::Ident(word) => {
                p.pos += 1;
                let low = word.to_ascii_lowercase();
                match low.as_str() {
                    "true" => {
                        self.emit(Op::PushBool(true));
                        Ok(())
                    }
                    "false" => {
                        self.emit(Op::PushBool(false));
                        Ok(())
                    }
                    "none" => {
                        self.emit(Op::PushNone);
                        Ok(())
                    }
                    "self" => {
                        self.emit(Op::PushSelf);
                        Ok(())
                    }
                    "default" if p.eat_sym(".") => {
                        let prop = p.expect_ident()?;
                        self.emit(Op::LoadDefault {
                            class_from_stack: false,
                            prop,
                        });
                        Ok(())
                    }
                    "static" if p.eat_sym(".") => {
                        let fn_name = p.expect_ident()?;
                        let args = self.parse_call_args(p)?;
                        self.emit(Op::CallStatic {
                            explicit_class: Some(self.cls.name.clone()),
                            name: fn_name,
                            args,
                        });
                        Ok(())
                    }
                    "global" if p.eat_sym(".") => {
                        let fn_name = p.expect_ident()?;
                        let args = self.parse_call_args(p)?;
                        self.emit(Op::CallGlobal {
                            name: fn_name,
                            args,
                        });
                        Ok(())
                    }
                    "super" => {
                        let mut explicit_parent = None;
                        if p.eat_sym("(") {
                            explicit_parent = Some(p.parse_qualified_name()?);
                            p.expect_sym(")")?;
                        }
                        p.expect_sym(".")?;
                        let fn_name = p.expect_ident()?;
                        let args = self.parse_call_args(p)?;
                        self.emit(Op::CallSuper {
                            super_class: explicit_parent,
                            name: fn_name,
                            args,
                        });
                        Ok(())
                    }
                    "vect" if p.eat_sym("(") => {
                        self.parse_expr(p)?;
                        p.expect_sym(",")?;
                        self.parse_expr(p)?;
                        p.expect_sym(",")?;
                        self.parse_expr(p)?;
                        p.expect_sym(")")?;
                        self.emit(Op::MakeVector);
                        Ok(())
                    }
                    "rot" if p.eat_sym("(") => {
                        self.parse_expr(p)?;
                        p.expect_sym(",")?;
                        self.parse_expr(p)?;
                        p.expect_sym(",")?;
                        self.parse_expr(p)?;
                        p.expect_sym(")")?;
                        self.emit(Op::MakeRotator);
                        Ok(())
                    }
                    "arraycount" if p.eat_sym("(") => {
                        let mut last_ident = String::new();
                        let mut paren_depth = 1usize;
                        let mut bracket_depth = 0usize;
                        while !p.is_eof() && paren_depth > 0 {
                            if p.eat_sym("(") {
                                paren_depth += 1;
                            } else if p.eat_sym(")") {
                                paren_depth -= 1;
                            } else if p.eat_sym("[") {
                                bracket_depth += 1;
                            } else if p.eat_sym("]") {
                                bracket_depth = bracket_depth.saturating_sub(1);
                            } else {
                                if paren_depth == 1 && bracket_depth == 0 {
                                    if let TokKind::Ident(id) = &p.peek().kind {
                                        last_ident = id.clone();
                                    }
                                }
                                p.pos += 1;
                            }
                        }
                        self.emit(Op::ArrayCount(last_ident));
                        Ok(())
                    }
                    "class" if p.check_sym("<") => {
                        p.pos += 1; // <
                        let meta = p.parse_qualified_name()?;
                        p.expect_sym(">")?;
                        p.expect_sym("(")?;
                        self.parse_expr(p)?;
                        p.expect_sym(")")?;
                        self.emit(Op::Cast {
                            target_type: "class".to_string(),
                            meta_class: Some(meta),
                        });
                        Ok(())
                    }
                    _ => {
                        // Literal `class'Foo'` ou `Texture'Pkg.Name'`
                        if let TokKind::Name(obj_path) = &p.peek().kind {
                            let path = obj_path.clone();
                            p.pos += 1;
                            if low == "class" {
                                self.emit(Op::PushClass(path));
                            } else {
                                self.emit(Op::PushAssetRef {
                                    class_name: word,
                                    path,
                                });
                            }
                            return Ok(());
                        }

                        // Cast primitivo ou chamada `Ident(...)`
                        if p.check_sym("(") {
                            if matches!(
                                low.as_str(),
                                "int"
                                    | "float"
                                    | "bool"
                                    | "byte"
                                    | "string"
                                    | "name"
                                    | "vector"
                                    | "rotator"
                            ) {
                                p.pos += 1; // (
                                self.parse_expr(p)?;
                                p.expect_sym(")")?;
                                self.emit(Op::Cast {
                                    target_type: low,
                                    meta_class: None,
                                });
                                return Ok(());
                            }
                            let args = self.parse_call_args(p)?;
                            self.emit(Op::Call { name: word, args });
                            return Ok(());
                        }

                        self.emit(Op::LoadVar(word));
                        Ok(())
                    }
                }
            }
            _ => {
                // Recuperacao segura para expressoes vazias/simbolos inesperados
                if !p.is_eof()
                    && !p.check_sym(";")
                    && !p.check_sym(")")
                    && !p.check_sym("]")
                    && !p.check_sym("}")
                    && !p.check_sym(",")
                    && !p.check_sym(":")
                {
                    p.pos += 1;
                }
                self.emit(Op::PushNone);
                Ok(())
            }
        }
    }

    fn try_parse_dynarray_mut_op(&mut self, p: &mut ClassParser<'_>) -> Result<Option<bool>, String> {
        let TokKind::Ident(first) = &p.peek().kind else {
            return Ok(None);
        };
        let first_low = first.to_ascii_lowercase();
        if matches!(
            first_low.as_str(),
            "true" | "false" | "none" | "new" | "vect" | "rot" | "super" | "global" | "static"
        ) {
            return Ok(None);
        }

        // Coleta cadeia de `.field` / `[idx]` procurando `.Insert(a, b)` ou `.Remove(a, b)` final.
        let mut scan = p.pos;
        if matches!(&p.tokens[scan].kind, TokKind::Ident(w) if w.eq_ignore_ascii_case("self")) {
            if !matches!(&p.tokens.get(scan + 1).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == ".") {
                return Ok(None);
            }
            scan += 2;
        }
        if !matches!(p.tokens.get(scan).map(|t| &t.kind), Some(TokKind::Ident(_))) {
            return Ok(None);
        }
        scan += 1;
        let mut method_dot_pos = None;
        loop {
            match p.tokens.get(scan).map(|t| &t.kind) {
                Some(TokKind::Sym(s)) if s == "[" => {
                    let mut d = 1usize;
                    scan += 1;
                    while scan < p.tokens.len() && d > 0 {
                        match &p.tokens[scan].kind {
                            TokKind::Sym(x) if x == "[" => d += 1,
                            TokKind::Sym(x) if x == "]" => d -= 1,
                            _ => {}
                        }
                        scan += 1;
                    }
                }
                Some(TokKind::Sym(s)) if s == "." => {
                    if let Some(TokKind::Ident(m)) = p.tokens.get(scan + 1).map(|t| &t.kind) {
                        let ml = m.to_ascii_lowercase();
                        if (ml == "insert" || ml == "remove")
                            && has_two_arg_call_not_chained(p.tokens, scan + 2)
                        {
                            method_dot_pos = Some((scan, ml == "insert"));
                            break;
                        }
                        scan += 2;
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }

        let Some((stop_dot, is_insert)) = method_dot_pos else {
            return Ok(None);
        };

        // Emite LValue ate `stop_dot`
        self.emit_lvalue_until(p, stop_dot, false)?;
        p.expect_sym(".")?;
        let _ = p.expect_ident()?; // Insert | Remove
        p.expect_sym("(")?;
        self.parse_expr(p)?;
        p.expect_sym(",")?;
        self.parse_expr(p)?;
        p.expect_sym(")")?;
        Ok(Some(is_insert))
    }

    fn parse_call_args(&mut self, p: &mut ClassParser<'_>) -> Result<Vec<ArgSpec>, String> {
        p.expect_sym("(")?;
        let mut specs = Vec::new();
        if p.eat_sym(")") {
            return Ok(specs);
        }
        loop {
            if p.check_sym(",") {
                specs.push(ArgSpec::Omitted);
                p.pos += 1;
                if p.eat_sym(")") {
                    specs.push(ArgSpec::Omitted);
                    break;
                }
                continue;
            }
            if p.eat_sym(")") {
                break;
            }

            // Se o argumento inteiro for um LValue puro (ex.: `Options`, `v.x`, `Slots[i]`),
            // emite como `ArgSpec::LValue` sem especulacao recursiva!
            let is_pure_lval = peek_lvalue_end(p.tokens, p.pos, usize::MAX).is_some_and(|end| {
                matches!(
                    p.tokens.get(end).map(|t| &t.kind),
                    Some(TokKind::Sym(s)) if s == "," || s == ")"
                )
            });
            if is_pure_lval {
                self.emit_lvalue(p, true)?;
                specs.push(ArgSpec::LValue);
            } else {
                self.parse_expr(p)?;
                specs.push(ArgSpec::Value);
            }

            if p.eat_sym(",") {
                if p.eat_sym(")") {
                    specs.push(ArgSpec::Omitted);
                    break;
                }
                continue;
            }
            p.expect_sym(")")?;
            break;
        }
        Ok(specs)
    }

    fn emit_lvalue(&mut self, p: &mut ClassParser<'_>, push_final_val: bool) -> Result<(), String> {
        self.emit_lvalue_until(p, usize::MAX, push_final_val)
    }

    fn emit_lvalue_until(
        &mut self,
        p: &mut ClassParser<'_>,
        stop_pos: usize,
        push_final_val: bool,
    ) -> Result<(), String> {
        // Caso 1: `default.Prop`
        if p.check_kw("default") && matches!(&p.peek_at(1).kind, TokKind::Sym(s) if s == ".") {
            p.pos += 2;
            let prop = p.expect_ident()?;
            let has_more = p.pos < stop_pos && (p.check_sym(".") || p.check_sym("["));
            self.emit(Op::LValDefault {
                class_from_stack: false,
                prop,
                push_val: push_final_val && !has_more,
            });
            return self.emit_lvalue_tail(p, stop_pos, push_final_val);
        }

        // Caso 2: `class'X'.default.Prop` ou `class<T>(C).default.Prop`
        if p.check_kw("class") {
            let start = p.pos;
            p.pos += 1;
            let mut pushed_cls = false;
            if let TokKind::Name(cname) = &p.peek().kind {
                let c = cname.clone();
                p.pos += 1;
                self.emit(Op::PushClass(c));
                pushed_cls = true;
            } else if p.eat_sym("<") {
                if let Ok(meta) = p.parse_qualified_name() {
                    if p.eat_sym(">") && p.eat_sym("(") && self.parse_expr(p).is_ok() && p.eat_sym(")")
                    {
                        self.emit(Op::Cast {
                            target_type: "class".to_string(),
                            meta_class: Some(meta),
                        });
                        pushed_cls = true;
                    }
                }
            }
            if pushed_cls && p.eat_sym(".") && p.eat_kw("default") && p.eat_sym(".") {
                let prop = p.expect_ident()?;
                let has_more = p.pos < stop_pos && (p.check_sym(".") || p.check_sym("["));
                self.emit(Op::LValDefault {
                    class_from_stack: true,
                    prop,
                    push_val: push_final_val && !has_more,
                });
                return self.emit_lvalue_tail(p, stop_pos, push_final_val);
            }
            p.pos = start;
            return Err("nao e LValue de class default".to_string());
        }

        // Caso 3: `self.Prop...` ou `Ident...` (mas nao chamada `Ident(...)` a menos que seguida de `.Field`)
        let mut explicit_self = false;
        if p.check_kw("self") && matches!(&p.peek_at(1).kind, TokKind::Sym(s) if s == ".") {
            p.pos += 2;
            explicit_self = true;
        }

        let TokKind::Ident(root_name) = p.peek().kind.clone() else {
            return Err("esperava identificador de LValue".to_string());
        };
        let low = root_name.to_ascii_lowercase();
        if !explicit_self
            && matches!(
                low.as_str(),
                "true"
                    | "false"
                    | "none"
                    | "self"
                    | "super"
                    | "global"
                    | "static"
                    | "new"
                    | "vect"
                    | "rot"
                    | "arraycount"
                    | "if"
                    | "while"
                    | "for"
                    | "return"
            )
        {
            return Err("palavra-chave nao e LValue".to_string());
        }
        p.pos += 1;

        // Ex.: `GetPlayer().MyHUD.bHideHud = true` ou `TC.default.bTrue1`
        if p.check_sym("(") {
            let args = self.parse_call_args(p)?;
            self.emit(Op::Call {
                name: root_name,
                args,
            });
            if p.pos >= stop_pos || (!p.check_sym(".") && !p.check_sym("[")) {
                return Err("chamada de funcao isolada nao e LValue".to_string());
            }
            self.emit(Op::LValFromValue);
            return self.emit_lvalue_tail(p, stop_pos, push_final_val);
        }

        if p.check_sym(".") && matches!(&p.peek_at(1).kind, TokKind::Ident(w) if w.eq_ignore_ascii_case("default")) {
            self.emit(Op::LoadVar(root_name));
            p.pos += 2; // .default
            p.expect_sym(".")?;
            let prop = p.expect_ident()?;
            let has_more = p.pos < stop_pos && (p.check_sym(".") || p.check_sym("["));
            self.emit(Op::LValDefault {
                class_from_stack: true,
                prop,
                push_val: push_final_val && !has_more,
            });
            return self.emit_lvalue_tail(p, stop_pos, push_final_val);
        }

        let has_more = p.pos < stop_pos && (p.check_sym(".") || p.check_sym("["));
        if has_more && p.check_sym(".") && self.has_method_call_ahead(p, stop_pos) {
            // Ex.: `P.Player.InteractionMaster.GetRoot().Prop = 1`
            self.emit(Op::LoadVar(root_name));
            while p.pos < stop_pos {
                if p.eat_sym("[") {
                    self.parse_expr(p)?;
                    p.expect_sym("]")?;
                    self.emit(Op::GetIndex);
                } else if p.eat_sym(".") {
                    let m = p.expect_ident()?;
                    if p.check_sym("(") {
                        let args = self.parse_call_args(p)?;
                        self.emit(Op::CallContext { name: m, args });
                        if !self.has_method_call_ahead(p, stop_pos) {
                            if p.pos >= stop_pos || (!p.check_sym(".") && !p.check_sym("[")) {
                                return Err("chamada final nao e LValue".to_string());
                            }
                            self.emit(Op::LValFromValue);
                            return self.emit_lvalue_tail(p, stop_pos, push_final_val);
                        }
                    } else {
                        self.emit(Op::GetMember(m));
                    }
                } else {
                    break;
                }
            }
            return Err("cadeia de chamadas sem campo final".to_string());
        }

        self.emit(Op::LValVar {
            name: root_name,
            push_val: push_final_val && !has_more,
        });
        self.emit_lvalue_tail(p, stop_pos, push_final_val)
    }

    fn has_method_call_ahead(&self, p: &ClassParser<'_>, stop_pos: usize) -> bool {
        let mut k = p.pos;
        while k < stop_pos && k < p.tokens.len() {
            match &p.tokens[k].kind {
                TokKind::Sym(s) if s == "[" => {
                    let mut d = 1usize;
                    k += 1;
                    while k < p.tokens.len() && d > 0 {
                        match &p.tokens[k].kind {
                            TokKind::Sym(x) if x == "[" => d += 1,
                            TokKind::Sym(x) if x == "]" => d -= 1,
                            _ => {}
                        }
                        k += 1;
                    }
                }
                TokKind::Sym(s) if s == "." => {
                    if matches!(p.tokens.get(k + 1).map(|t| &t.kind), Some(TokKind::Ident(_))) {
                        if matches!(p.tokens.get(k + 2).map(|t| &t.kind), Some(TokKind::Sym(ps)) if ps == "(")
                        {
                            return true;
                        }
                        k += 2;
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        false
    }

    fn emit_lvalue_tail(
        &mut self,
        p: &mut ClassParser<'_>,
        stop_pos: usize,
        push_final_val: bool,
    ) -> Result<(), String> {
        while p.pos < stop_pos {
            if p.eat_sym("[") {
                self.parse_expr(p)?;
                p.expect_sym("]")?;
                let more = p.pos < stop_pos && (p.check_sym(".") || p.check_sym("["));
                self.emit(Op::LValIndex {
                    push_val: push_final_val && !more,
                });
            } else if p.eat_sym(".") {
                let field = p.expect_ident()?;
                if p.check_sym("(") {
                    return Err("chamada de metodo nao e LValue".to_string());
                }
                let more = p.pos < stop_pos && (p.check_sym(".") || p.check_sym("["));
                self.emit(Op::LValField {
                    field,
                    push_val: push_final_val && !more,
                });
            } else {
                break;
            }
        }
        Ok(())
    }
}

fn skip_balanced_delim(tokens: &[LexToken], mut k: usize, open: &str, close: &str) -> Option<usize> {
    if !matches!(tokens.get(k).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == open) {
        return None;
    }
    let mut depth = 1usize;
    k += 1;
    while k < tokens.len() && depth > 0 {
        match &tokens[k].kind {
            TokKind::Sym(s) if s == open => depth += 1,
            TokKind::Sym(s) if s == close => depth -= 1,
            TokKind::Eof => return None,
            _ => {}
        }
        k += 1;
    }
    if depth == 0 {
        Some(k)
    } else {
        None
    }
}

/// Scanner linear `O(k)` (sem recursao) que retorna o indice do primeiro token apos um LValue valido.
fn peek_lvalue_end(tokens: &[LexToken], start: usize, stop_pos: usize) -> Option<usize> {
    let limit = stop_pos.min(tokens.len());
    let mut k = start;
    if k >= limit {
        return None;
    }

    let mut last_is_lval: bool;

    match &tokens[k].kind {
        TokKind::Ident(w) if w.eq_ignore_ascii_case("default") => {
            if !matches!(tokens.get(k + 1).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == ".") {
                return None;
            }
            if !matches!(tokens.get(k + 2).map(|t| &t.kind), Some(TokKind::Ident(_))) {
                return None;
            }
            k += 3;
            last_is_lval = true;
        }
        TokKind::Ident(w) if w.eq_ignore_ascii_case("class") => {
            k += 1;
            if matches!(tokens.get(k).map(|t| &t.kind), Some(TokKind::Name(_))) {
                k += 1;
            } else if let Some(after_angle) = skip_balanced_delim(tokens, k, "<", ">") {
                k = skip_balanced_delim(tokens, after_angle, "(", ")")?;
            } else {
                return None;
            }
            if !matches!(tokens.get(k).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == ".") {
                return None;
            }
            if !matches!(tokens.get(k + 1).map(|t| &t.kind), Some(TokKind::Ident(d)) if d.eq_ignore_ascii_case("default"))
            {
                return None;
            }
            if !matches!(tokens.get(k + 2).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == ".") {
                return None;
            }
            if !matches!(tokens.get(k + 3).map(|t| &t.kind), Some(TokKind::Ident(_))) {
                return None;
            }
            k += 4;
            last_is_lval = true;
        }
        TokKind::Ident(w) => {
            if w.eq_ignore_ascii_case("self") {
                if !matches!(tokens.get(k + 1).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == ".") {
                    return None;
                }
                k += 2;
                let Some(TokKind::Ident(_)) = tokens.get(k).map(|t| &t.kind) else {
                    return None;
                };
                k += 1;
            } else {
                let low = w.to_ascii_lowercase();
                if matches!(
                    low.as_str(),
                    "true"
                        | "false"
                        | "none"
                        | "super"
                        | "global"
                        | "static"
                        | "new"
                        | "vect"
                        | "rot"
                        | "arraycount"
                        | "int"
                        | "float"
                        | "bool"
                        | "byte"
                        | "string"
                        | "name"
                        | "vector"
                        | "rotator"
                        | "if"
                        | "while"
                        | "for"
                        | "return"
                ) {
                    return None;
                }
                // `Texture'Pkg.Tex'` e AssetRef, nao LValue!
                if matches!(tokens.get(k + 1).map(|t| &t.kind), Some(TokKind::Name(_))) {
                    return None;
                }
                k += 1;
            }

            if matches!(tokens.get(k).map(|t| &t.kind), Some(TokKind::Sym(s)) if s == "(") {
                k = skip_balanced_delim(tokens, k, "(", ")")?;
                last_is_lval = false;
            } else {
                last_is_lval = true;
            }
        }
        _ => return None,
    }

    while k < limit {
        match &tokens[k].kind {
            TokKind::Sym(s) if s == "[" => {
                k = skip_balanced_delim(tokens, k, "[", "]")?;
                last_is_lval = true;
            }
            TokKind::Sym(s) if s == "." => {
                let Some(TokKind::Ident(field)) = tokens.get(k + 1).map(|t| &t.kind) else {
                    break;
                };
                if field.eq_ignore_ascii_case("static") {
                    return None;
                }
                if field.eq_ignore_ascii_case("default") {
                    if matches!(tokens.get(k + 2).map(|t| &t.kind), Some(TokKind::Sym(dot)) if dot == ".")
                        && matches!(tokens.get(k + 3).map(|t| &t.kind), Some(TokKind::Ident(_)))
                    {
                        k += 4;
                        last_is_lval = true;
                        continue;
                    }
                    return None;
                }
                k += 2;
                if matches!(tokens.get(k).map(|t| &t.kind), Some(TokKind::Sym(p)) if p == "(") {
                    k = skip_balanced_delim(tokens, k, "(", ")")?;
                    last_is_lval = false;
                } else {
                    last_is_lval = true;
                }
            }
            _ => break,
        }
    }

    if last_is_lval && k <= limit {
        Some(k)
    } else {
        None
    }
}

enum BinToken {
    ShortCircuitAnd,
    ShortCircuitOr,
    Standard(BinaryOp),
}

fn peek_binary_op(p: &ClassParser<'_>) -> Option<(u8, BinToken, usize)> {
    match &p.peek().kind {
        TokKind::Sym(s) => match s.as_str() {
            "**" => Some((12, BinToken::Standard(BinaryOp::Pow), 1)),
            "*" => Some((16, BinToken::Standard(BinaryOp::Mul), 1)),
            "/" => Some((16, BinToken::Standard(BinaryOp::Div), 1)),
            "%" => Some((18, BinToken::Standard(BinaryOp::Mod), 1)),
            "+" => Some((20, BinToken::Standard(BinaryOp::Add), 1)),
            "-" => Some((20, BinToken::Standard(BinaryOp::Sub), 1)),
            "<<" => Some((22, BinToken::Standard(BinaryOp::Shl), 1)),
            ">>" => Some((22, BinToken::Standard(BinaryOp::Shr), 1)),
            ">>>" => Some((22, BinToken::Standard(BinaryOp::UShr), 1)),
            "<" => Some((24, BinToken::Standard(BinaryOp::Lt), 1)),
            ">" => Some((24, BinToken::Standard(BinaryOp::Gt), 1)),
            "<=" => Some((24, BinToken::Standard(BinaryOp::Le), 1)),
            ">=" => Some((24, BinToken::Standard(BinaryOp::Ge), 1)),
            "==" => Some((24, BinToken::Standard(BinaryOp::Eq), 1)),
            "~=" => Some((24, BinToken::Standard(BinaryOp::ApproxEq), 1)),
            "!=" => Some((26, BinToken::Standard(BinaryOp::Ne), 1)),
            "&" => Some((28, BinToken::Standard(BinaryOp::BitAnd), 1)),
            "^" => Some((28, BinToken::Standard(BinaryOp::BitXor), 1)),
            "|" => Some((28, BinToken::Standard(BinaryOp::BitOr), 1)),
            "&&" => Some((30, BinToken::ShortCircuitAnd, 1)),
            "^^" => Some((30, BinToken::Standard(BinaryOp::LogicalXor), 1)),
            "||" => Some((32, BinToken::ShortCircuitOr, 1)),
            "$" => Some((40, BinToken::Standard(BinaryOp::Concat), 1)),
            "@" => Some((40, BinToken::Standard(BinaryOp::SpaceConcat), 1)),
            _ => None,
        },
        TokKind::Ident(w) => {
            let low = w.to_ascii_lowercase();
            match low.as_str() {
                "dot" => Some((16, BinToken::Standard(BinaryOp::Dot), 1)),
                "cross" => Some((16, BinToken::Standard(BinaryOp::Cross), 1)),
                "clockwisefrom" => Some((24, BinToken::Standard(BinaryOp::ClockwiseFrom), 1)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Faz o parse linha a linha do bloco `defaultproperties` (incluindo `Begin Object ... End Object`).
pub fn parse_default_properties_block(raw_block: &str, cls: &mut UClass) {
    let mut current_subobj: Option<SubobjectTemplate> = None;

    for raw_line in raw_block.lines() {
        let line = strip_inline_comment(raw_line).trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let low = line.to_ascii_lowercase();
        if low.starts_with("begin object") {
            let mut sub_cls = String::new();
            let mut sub_name = String::new();
            for part in line["begin object".len()..].split_whitespace() {
                if let Some((k, v)) = part.split_once('=') {
                    if k.eq_ignore_ascii_case("class") {
                        sub_cls = v.trim_matches('"').to_string();
                    } else if k.eq_ignore_ascii_case("name") {
                        sub_name = v.trim_matches('"').to_string();
                    }
                }
            }
            current_subobj = Some(SubobjectTemplate {
                name: sub_name,
                class_name: sub_cls,
                properties: Vec::new(),
            });
            continue;
        }
        if low.starts_with("end object") {
            if let Some(sub) = current_subobj.take() {
                if !sub.name.is_empty() {
                    cls.subobjects.insert(sub.name.to_ascii_lowercase(), sub);
                }
            }
            continue;
        }

        // Operacoes `Arr.Empty` ou `Arr.Add(...)`
        if let Some(dot_empty) = line.strip_suffix(".Empty").or_else(|| line.strip_suffix(".empty")) {
            if current_subobj.is_none() {
                cls.default_entries.push(DefaultPropEntry::ArrayEmpty {
                    key: dot_empty.trim().to_string(),
                });
            }
            continue;
        }
        if let Some(add_pos) = low.find(".add(") {
            let key = line[..add_pos].trim().to_string();
            let rest = line[add_pos + 5..].trim_end_matches(')').to_string();
            if current_subobj.is_none() {
                cls.default_entries.push(DefaultPropEntry::ArrayAdd {
                    key,
                    raw_value: rest,
                });
            }
            continue;
        }

        let Some(eq_idx) = line.find('=') else {
            continue;
        };
        let lhs = line[..eq_idx].trim();
        let rhs = line[eq_idx + 1..].trim().to_string();
        let (base_key, index) = split_indexed_key(lhs);

        if let Some(sub) = &mut current_subobj {
            sub.properties
                .push((base_key.to_string(), index, rhs));
        } else {
            cls.default_entries.push(DefaultPropEntry::Assign {
                key: base_key.to_string(),
                index,
                raw_value: rhs,
            });
        }
    }

    // Aplica um passe inicial de `defaultproperties` locais para que consultas diretas ja tenham valor.
    for entry in cls.default_entries.clone() {
        apply_default_entry_raw(&mut cls.default_properties, &cls.consts, &cls.subobjects, entry);
    }
}

pub fn apply_default_entry_raw(
    props: &mut BTreeMap<String, UValue>,
    consts: &BTreeMap<String, UValue>,
    subobjects: &BTreeMap<String, SubobjectTemplate>,
    entry: DefaultPropEntry,
) {
    match entry {
        DefaultPropEntry::ArrayEmpty { key } => {
            props.insert(key.to_ascii_lowercase(), UValue::Array(Vec::new()));
        }
        DefaultPropEntry::ArrayAdd { key, raw_value } => {
            let k = key.to_ascii_lowercase();
            let v = resolve_default_literal(&raw_value, consts, subobjects);
            let arr = props.entry(k).or_insert_with(|| UValue::Array(Vec::new()));
            if let UValue::Array(items) = arr {
                items.push(v);
            }
        }
        DefaultPropEntry::Assign {
            key,
            index,
            raw_value,
        } => {
            let k = key.to_ascii_lowercase();
            let v = resolve_default_literal(&raw_value, consts, subobjects);
            if let Some(idx) = index {
                let arr = props.entry(k).or_insert_with(|| UValue::Array(Vec::new()));
                if let UValue::Array(items) = arr {
                    if items.len() <= idx {
                        items.resize(idx + 1, UValue::None);
                    }
                    items[idx] = v;
                } else {
                    let mut items = vec![UValue::None; idx + 1];
                    items[idx] = v;
                    *arr = UValue::Array(items);
                }
            } else {
                props.insert(k, v);
            }
        }
    }
}

fn resolve_default_literal(
    raw: &str,
    consts: &BTreeMap<String, UValue>,
    subobjects: &BTreeMap<String, SubobjectTemplate>,
) -> UValue {
    let v = parse_property_literal(raw);
    match v {
        UValue::Name(ref sym) => {
            let low = sym.to_ascii_lowercase();
            if !raw.trim_start().starts_with('\'') {
                if let Some(cval) = consts.get(&low) {
                    return cval.clone();
                }
                if let Some(sub) = subobjects.get(&low) {
                    return UValue::AssetRef {
                        class_name: sub.class_name.clone(),
                        path: sub.name.clone(),
                    };
                }
            }
            v
        }
        other => other,
    }
}

fn strip_inline_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && q == b'"' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_class_with_states_defaultproperties_and_usir() {
        let src = r#"
class Counter extends Object config(User);
const START_VAL = 10;
var config int Count;
function int Bump(optional out int Extra) {
    Extra += 2;
    Count = Count + Extra;
    return Count;
}
auto state Idle {
Begin:
    Count = Count + 1;
    stop;
}
defaultproperties {
    Count=START_VAL
}
"#;
        let cls = compile_uc_class("TestPkg", src).expect("compile Counter");
        assert_eq!(cls.name, "Counter");
        assert_eq!(cls.config_name.as_deref(), Some("User"));
        assert!(cls.functions.contains_key("bump"));
        assert!(cls.states.contains_key("idle"));
        assert_eq!(
            cls.default_properties.get("count"),
            Some(&UValue::Int(10))
        );
    }
}
