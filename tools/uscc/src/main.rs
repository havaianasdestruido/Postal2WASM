//! `uscc` — UnrealScript source inventory and portable IR compiler.
//!
//! UE2's binary package/bytecode format is proprietary and the upstream fork does
//! not contain reference `.u` packages. This Phase 02 implementation therefore
//! emits a documented, versioned source IR (`.usir.json`), not a falsely-labelled
//! UE2 package. It lexes every source file, validates lexical/delimiter structure,
//! extracts declarations and #exec references, resolves class inheritance, and
//! fails closed on malformed input or duplicate classes within one package. The source and token
//! stream are retained in the IR so a later VM/compiler can consume the same input.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;

const VERSION: &str = "0.2.0";

#[derive(Clone, Debug)]
struct Token {
    value: String,
    line: usize,
    col: usize,
}

#[derive(Debug)]
struct ExecRef {
    directive: String,
    command: String,
    attributes: BTreeMap<String, String>,
    line: usize,
}

#[derive(Debug)]
struct ClassInfo {
    name: String,
    parent: Option<String>,
    declarations: Vec<Declaration>,
}

#[derive(Debug)]
struct Declaration {
    kind: String,
    name: String,
    line: usize,
}

#[derive(Debug)]
struct CompiledSource {
    package: String,
    path: String,
    source: String,
    tokens: Vec<Token>,
    class: ClassInfo,
    execs: Vec<ExecRef>,
    diagnostics: Vec<String>,
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_ident_start(c: char) -> bool { c == '_' || c.is_ascii_alphabetic() || !c.is_ascii() }
fn is_ident_continue(c: char) -> bool { is_ident_start(c) || c.is_ascii_digit() }

/// Lex UnrealScript, preserving source positions and string contents. Preprocessor
/// lines are retained as tokens so directives are not silently thrown away.
fn lex(source: &str, path: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = source.chars().collect();
    let (mut i, mut line, mut col) = (0usize, 1usize, 1usize);
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            if c == '\n' { line += 1; col = 1; } else { col += 1; }
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' { i += 1; col += 1; }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            let start_line = line;
            i += 2; col += 2;
            let mut closed = false;
            while i + 1 < chars.len() {
                if chars[i] == '*' && chars[i + 1] == '/' { i += 2; col += 2; closed = true; break; }
                if chars[i] == '\n' { line += 1; col = 1; i += 1; } else { i += 1; col += 1; }
            }
            if !closed { return Err(format!("{path}:{start_line}: unterminated block comment")); }
            continue;
        }
        let start_line = line;
        let start_col = col;
        if c == '"' || c == '\'' {
            let quote = c;
            let mut value = String::new();
            i += 1; col += 1;
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if ch == '\\' && i + 1 < chars.len() {
                    value.push(ch); value.push(chars[i + 1]); i += 2; col += 2; continue;
                }
                if ch == quote { i += 1; col += 1; closed = true; break; }
                if ch == '\n' { return Err(format!("{path}:{start_line}:{start_col}: newline in string literal")); }
                value.push(ch); i += 1; col += 1;
            }
            if !closed { return Err(format!("{path}:{start_line}:{start_col}: unterminated string literal")); }
            out.push(Token { value: format!("{}{}{}", quote, value, quote), line: start_line, col: start_col });
            continue;
        }
        if is_ident_start(c) {
            let start = i;
            while i < chars.len() && is_ident_continue(chars[i]) { i += 1; col += 1; }
            out.push(Token { value: chars[start..i].iter().collect(), line: start_line, col: start_col });
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_') { i += 1; col += 1; }
            out.push(Token { value: chars[start..i].iter().collect(), line: start_line, col: start_col });
            continue;
        }
        // Keep multi-character operators intact for downstream parsing.
        let mut op = c.to_string();
        for candidate in [">>> =", "<<=", ">>=", "==", "!=", "<=", ">=", "&&", "||", "^^", "++", "--", "+=", "-=", "*=", "/=", "~=", "<<", ">>", "**", "@=", "?="] {
            let candidate = candidate.replace(' ', "");
            let n = candidate.chars().count();
            if i + n <= chars.len() && chars[i..i+n].iter().collect::<String>() == candidate { op = candidate; break; }
        }
        i += op.chars().count(); col += op.chars().count();
        out.push(Token { value: op, line: start_line, col: start_col });
    }
    Ok(out)
}

fn match_bracket(tokens: &[Token], open: usize) -> Result<usize, String> {
    let left = tokens[open].value.as_str();
    let right = match left { "(" => ")", "[" => "]", "{" => "}", _ => return Err("internal bracket parser error".into()) };
    let mut depth = 0usize;
    for i in open..tokens.len() {
        if tokens[i].value == left { depth += 1; }
        if tokens[i].value == right { depth -= 1; if depth == 0 { return Ok(i); } }
    }
    Err(format!("line {}: unclosed '{}'", tokens[open].line, left))
}

fn parse_execs(source: &str) -> Vec<ExecRef> {
    let mut result = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if !trimmed.get(1..).is_some_and(|rest| rest.trim_start().to_ascii_lowercase().starts_with("exec ")) { continue; }
        let rest = trimmed[1..].trim();
        let mut words = rest.split_whitespace();
        let Some(command) = words.next() else { continue };
        let mut attributes = BTreeMap::new();
        // Unreal #exec syntax is a command followed by KEY=value fields; quoted
        // values can contain spaces and backslashes.
        let bytes = rest.as_bytes();
        let mut pos = command.len();
        while pos < bytes.len() {
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() { pos += 1; }
            let key_start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') { pos += 1; }
            if key_start == pos { pos += 1; continue; }
            let key = rest[key_start..pos].to_ascii_uppercase();
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() { pos += 1; }
            if pos >= bytes.len() || bytes[pos] != b'=' { continue; }
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() { pos += 1; }
            let value;
            if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                let quote = bytes[pos]; pos += 1; let start = pos;
                while pos < bytes.len() && bytes[pos] != quote { if bytes[pos] == b'\\' && pos + 1 < bytes.len() { pos += 1; } pos += 1; }
                value = rest[start..pos].to_string(); if pos < bytes.len() { pos += 1; }
            } else {
                let start = pos; while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() { pos += 1; }
                value = rest[start..pos].trim_end_matches(';').to_string();
            }
            attributes.insert(key, value);
        }
        result.push(ExecRef { directive: trimmed.to_string(), command: command.to_string(), attributes, line: idx + 1 });
    }
    result
}

fn parse_class(tokens: &[Token], path: &str) -> Result<ClassInfo, String> {
    let class_idx = tokens.iter().position(|t| t.value.eq_ignore_ascii_case("class") || t.value.eq_ignore_ascii_case("interface"))
        .ok_or_else(|| format!("{path}: no class/interface declaration found"))?;
    if class_idx + 1 >= tokens.len() { return Err(format!("{path}:{}: missing class name", tokens[class_idx].line)); }
    let name = tokens[class_idx + 1].value.clone();
    let mut parent = None;
    let mut header_end = class_idx + 2;
    while header_end < tokens.len() && tokens[header_end].value != ";" {
        if tokens[header_end].value.eq_ignore_ascii_case("extends") && header_end + 1 < tokens.len() { parent = Some(tokens[header_end + 1].value.clone()); }
        header_end += 1;
    }
    if header_end == tokens.len() { return Err(format!("{path}:{}: class header missing ';'", tokens[class_idx].line)); }
    let mut declarations = Vec::new();
    let mut i = header_end + 1;
    let mut brace_depth = 0usize;
    while i < tokens.len() {
        if brace_depth != 0 {
            match tokens[i].value.as_str() { "{" => brace_depth += 1, "}" => brace_depth -= 1, _ => {} }
            i += 1; continue;
        }
        let t = &tokens[i];
        if t.value == "{" { brace_depth = 1; i += 1; continue; }
        let low = t.value.to_ascii_lowercase();
        let recognized = ["var", "const", "struct", "enum", "function", "event", "operator", "delegate", "state", "replication", "defaultproperties", "#exec"];
        if recognized.contains(&low.as_str()) {
            let kind = low.clone();
            let name_idx = match kind.as_str() {
                "var" => (i+1..tokens.len()).find(|&j| tokens[j].value == ";").and_then(|end| (i+1..end).rev().find(|&j| tokens[j].value.chars().next().is_some_and(is_ident_start))),
                "function" | "event" | "operator" | "delegate" => {
                    // Return type and modifiers may precede the actual function name.
                    let stop = (i+1..tokens.len()).find(|&j| tokens[j].value == "(" || tokens[j].value == ";" || tokens[j].value == "{").unwrap_or(i+1);
                    (i+1..stop).rev().find(|&j| tokens[j].value.chars().next().is_some_and(is_ident_start))
                }
                "state" => (i+1..tokens.len()).find(|&j| tokens[j].value.chars().next().is_some_and(is_ident_start)),
                "const" | "struct" | "enum" => (i+1..tokens.len()).find(|&j| tokens[j].value.chars().next().is_some_and(is_ident_start)),
                _ => None,
            };
            let label = name_idx.map(|j| tokens[j].value.clone()).unwrap_or_else(|| kind.clone());
            declarations.push(Declaration { kind: kind.clone(), name: label, line: t.line });
            // Jump an entire declaration block; nested bodies are not separate declarations.
            if let Some(open) = (i+1..tokens.len()).find(|&j| tokens[j].value == "{" || tokens[j].value == ";") {
                if tokens[open].value == "{" { i = match_bracket(tokens, open).map_err(|e| format!("{path}: {e}"))? + 1; continue; }
                i = open + 1; continue;
            }
        }
        i += 1;
    }
    if brace_depth != 0 { return Err(format!("{path}: unclosed class body")); }
    Ok(ClassInfo { name, parent, declarations })
}

fn validate_delimiters(tokens: &[Token], path: &str) -> Result<(), String> {
    let mut stack: Vec<(char, usize)> = Vec::new();
    for token in tokens {
        match token.value.as_str() {
            "(" => stack.push(('(', token.line)), "[" => stack.push(('[', token.line)), "{" => stack.push(('{', token.line)),
            ")" | "]" | "}" => {
                let expected = match token.value.as_str() { ")" => '(', "]" => '[', _ => '{' };
                match stack.pop() {
                    Some((got, _)) if got == expected => {},
                    Some((got, line)) => return Err(format!("{path}:{}: mismatched '{}', opened '{}' on line {line}", token.line, token.value, got)),
                    None => return Err(format!("{path}:{}: unexpected '{}'", token.line, token.value)),
                }
            }
            _ => {}
        }
    }
    if let Some((open, line)) = stack.pop() { return Err(format!("{path}:{line}: unclosed '{open}'")); }
    Ok(())
}

fn json_tokens(tokens: &[Token]) -> String {
    tokens.iter().map(|t| format!("{{\"value\":{},\"line\":{},\"column\":{}}}", json_string(&t.value), t.line, t.col)).collect::<Vec<_>>().join(",")
}

fn read_source(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.starts_with(&[0xff, 0xfe]) {
        if (bytes.len() - 2) % 2 != 0 { return Err(format!("{}: odd byte count in UTF-16LE source", path.display())); }
        let units = bytes[2..].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>();
        return String::from_utf16(&units).map_err(|e| format!("{}: invalid UTF-16LE source: {e}", path.display()));
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        if (bytes.len() - 2) % 2 != 0 { return Err(format!("{}: odd byte count in UTF-16BE source", path.display())); }
        let units = bytes[2..].chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect::<Vec<_>>();
        return String::from_utf16(&units).map_err(|e| format!("{}: invalid UTF-16BE source: {e}", path.display()));
    }
    String::from_utf8(bytes).map_err(|e| format!("{}: source is neither UTF-8 nor BOM-marked UTF-16: {e}", path.display()))
}

fn recover_class_header(tokens: &[Token], path: &str) -> Result<ClassInfo, String> {
    let idx = tokens.iter().position(|t| t.value.eq_ignore_ascii_case("class") || t.value.eq_ignore_ascii_case("interface"))
        .ok_or_else(|| format!("{path}: no class/interface declaration found"))?;
    let name = tokens.get(idx + 1).ok_or_else(|| format!("{path}:{}: missing class name", tokens[idx].line))?.value.clone();
    let mut parent = None;
    let mut i = idx + 2;
    while i < tokens.len() && tokens[i].value != ";" {
        if tokens[i].value.eq_ignore_ascii_case("extends") && i + 1 < tokens.len() { parent = Some(tokens[i + 1].value.clone()); }
        i += 1;
    }
    if i == tokens.len() { return Err(format!("{path}:{}: class header missing ';'", tokens[idx].line)); }
    Ok(ClassInfo { name, parent, declarations: Vec::new() })
}

fn compile_source(package: &str, path: &Path, root: &Path) -> Result<CompiledSource, String> {
    let text = read_source(path)?;
    let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
    let tokens = lex(&text, &relative)?;
    let mut diagnostics = Vec::new();
    if let Err(error) = validate_delimiters(&tokens, &relative) { diagnostics.push(error); }
    let class = match parse_class(&tokens, &relative) {
        Ok(class) => class,
        Err(error) => { diagnostics.push(error); recover_class_header(&tokens, &relative)? }
    };
    Ok(CompiledSource { package: package.to_string(), path: relative, source: text.clone(), tokens, class, execs: parse_execs(&text), diagnostics })
}

fn gather_sources(root: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut sources = Vec::new();
    for entry in fs::read_dir(root)? {
        let package_dir = entry?.path();
        if !package_dir.is_dir() || package_dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.')) { continue; }
        let Some(package) = package_dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        let classes = package_dir.join("Classes");
        if !classes.is_dir() { continue; }
        let mut stack = vec![classes];
        while let Some(dir) = stack.pop() {
            for child in fs::read_dir(dir)? {
                let path = child?.path();
                if path.is_dir() { stack.push(path); }
                else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("uc")) { sources.push((package.clone(), path)); }
            }
        }
    }
    sources.sort_by(|a,b| a.1.cmp(&b.1));
    Ok(sources)
}

fn serialize_package(package: &str, files: &[&CompiledSource]) -> String {
    let mut classes = Vec::new();
    for file in files {
        let c = &file.class;
        let decls = c.declarations.iter().map(|d| format!("{{\"kind\":{},\"name\":{},\"line\":{}}}", json_string(&d.kind), json_string(&d.name), d.line)).collect::<Vec<_>>().join(",");
        let execs = file.execs.iter().map(|e| {
            let attrs = e.attributes.iter().map(|(k,v)| format!("{}:{}", json_string(k), json_string(v))).collect::<Vec<_>>().join(",");
            format!("{{\"line\":{},\"command\":{},\"directive\":{},\"attributes\":{{{}}}}}", e.line, json_string(&e.command), json_string(&e.directive), attrs)
        }).collect::<Vec<_>>().join(",");
        let diagnostics = file.diagnostics.iter().map(|d| json_string(d)).collect::<Vec<_>>().join(",");
        classes.push(format!("{{\"name\":{},\"parent\":{},\"sourcePath\":{},\"declarations\":[{}],\"execReferences\":[{}],\"diagnostics\":[{}],\"source\":{},\"tokens\":[{}]}}",
            json_string(&c.name), c.parent.as_ref().map(|p| json_string(p)).unwrap_or_else(|| "null".into()), json_string(&file.path), decls, execs, diagnostics, json_string(&file.source), json_tokens(&file.tokens)));
    }
    format!("{{\"format\":\"postal2-uscc-ir\",\"version\":{},\"package\":{},\"classCount\":{},\"classes\":[{}]}}\n", json_string(VERSION), json_string(package), files.len(), classes.join(","))
}

fn ordered_packages(files: &[CompiledSource]) -> Result<Vec<String>, String> {
    let mut symbols: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut qualified = BTreeSet::new();
    for file in files {
        let name = file.class.name.to_ascii_lowercase();
        let qualified_name = format!("{}::{name}", file.package.to_ascii_lowercase());
        if !qualified.insert(qualified_name) {
            return Err(format!("duplicate class {} within package {}", file.class.name, file.package));
        }
        symbols.entry(name).or_default().push(file.package.clone());
    }
    let packages: BTreeSet<String> = files.iter().map(|f| f.package.clone()).collect();
    let mut deps: BTreeMap<String, BTreeSet<String>> = packages.iter().map(|p| (p.clone(), BTreeSet::new())).collect();
    for file in files {
        if let Some(parent) = &file.class.parent {
            if let Some(candidates) = symbols.get(&parent.to_ascii_lowercase()) {
                // Unreal package namespaces may contain same-named classes. A local
                // class wins; otherwise only an unambiguous external superclass
                // contributes a dependency edge.
                let parent_package = if candidates.iter().any(|p| p == &file.package) {
                    Some(&file.package)
                } else if candidates.len() == 1 {
                    candidates.first()
                } else { None };
                if let Some(parent_package) = parent_package {
                    if parent_package != &file.package { deps.get_mut(&file.package).unwrap().insert(parent_package.clone()); }
                }
            }
        }
    }
    let mut remaining = deps;
    let mut ordered = Vec::new();
    while !remaining.is_empty() {
        let ready = remaining.iter().filter(|(_,d)| d.iter().all(|dep| !remaining.contains_key(dep))).map(|(p,_)| p.clone()).collect::<Vec<_>>();
        if ready.is_empty() { return Err(format!("cyclic package inheritance dependencies: {}", remaining.keys().cloned().collect::<Vec<_>>().join(", "))); }
        for p in ready { remaining.remove(&p); ordered.push(p); }
    }
    Ok(ordered)
}

fn run(input: &Path, output: &Path) -> Result<(), String> {
    if !input.is_dir() { return Err(format!("source tree not found: {}", input.display())); }
    let sources = gather_sources(input).map_err(|e| e.to_string())?;
    if sources.is_empty() { return Err(format!("no Classes/**/*.uc files found under {}", input.display())); }
    let mut compiled = Vec::with_capacity(sources.len());
    for (package, path) in sources { compiled.push(compile_source(&package, &path, input)?); }
    let package_order = ordered_packages(&compiled)?;
    fs::create_dir_all(output).map_err(|e| e.to_string())?;

    let mut package_files = Vec::new();
    for package in &package_order {
        let files = compiled.iter().filter(|f| &f.package == package).collect::<Vec<_>>();
        let filename = format!("{}.usir.json", package);
        fs::write(output.join(&filename), serialize_package(package, &files)).map_err(|e| e.to_string())?;
        package_files.push((package, filename, files.len()));
    }
    // Inventory .int/.ini metadata as source inputs, without treating config as script.
    let mut auxiliary = Vec::new();
    let mut todo = vec![input.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() { if path.file_name().and_then(|n| n.to_str()) != Some(".git") { todo.push(path); } }
            else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["int", "ini"].iter().any(|x| e.eq_ignore_ascii_case(x))) {
                auxiliary.push(path.strip_prefix(input).unwrap_or(&path).to_string_lossy().replace('\\', "/"));
            }
        }
    }
    auxiliary.sort();
    let exec_count: usize = compiled.iter().map(|f| f.execs.len()).sum();
    let diagnostics: Vec<String> = compiled.iter().flat_map(|f| f.diagnostics.iter().map(move |d| format!("{}: {}", f.path, d))).collect();
    let diagnostic_json = diagnostics.iter().map(|d| json_string(d)).collect::<Vec<_>>().join(",");
    let classes = compiled.iter().map(|f| format!("{{\"name\":{},\"package\":{},\"source\":{},\"parent\":{}}}", json_string(&f.class.name), json_string(&f.package), json_string(&f.path), f.class.parent.as_ref().map(|p| json_string(p)).unwrap_or_else(|| "null".into()))).collect::<Vec<_>>().join(",");
    let pkg_json = package_files.iter().map(|(p,f,n)| format!("{{\"name\":{},\"irFile\":{},\"classCount\":{}}}", json_string(p), json_string(f), n)).collect::<Vec<_>>().join(",");
    let aux_json = auxiliary.iter().map(|x| json_string(x)).collect::<Vec<_>>().join(",");
    let report = format!("{{\n  \"compiler\": \"uscc\",\n  \"version\": {},\n  \"outputFormat\": \"postal2-uscc-ir\",\n  \"notUe2BinaryPackages\": true,\n  \"classCount\": {},\n  \"ucFileCount\": {},\n  \"packageCount\": {},\n  \"execDirectiveCount\": {},\n  \"sourceDiagnosticCount\": {},\n  \"sourceDiagnostics\": [{}],\n  \"originalPackageComparison\": {{\"status\": \"optional-not-run\", \"compared\": false}},\n  \"auxiliaryFiles\": [{}],\n  \"packageOrder\": [{}],\n  \"packages\": [{}],\n  \"classes\": [{}]\n}}\n", json_string(VERSION), compiled.len(), compiled.len(), package_order.len(), exec_count, diagnostics.len(), diagnostic_json, aux_json, package_order.iter().map(|p| json_string(p)).collect::<Vec<_>>().join(","), pkg_json, classes);
    let index = format!("{{\n  \"usccVersion\": {},\n  \"outputFormat\": \"postal2-uscc-ir\",\n  \"classCount\": {},\n  \"ucFileCount\": {},\n  \"packageCount\": {},\n  \"execDirectiveCount\": {},\n  \"sourceDiagnosticCount\": {},\n  \"packages\": [{}]\n}}\n", json_string(VERSION), compiled.len(), compiled.len(), package_order.len(), exec_count, diagnostics.len(), pkg_json);
    fs::write(output.join("compile-report.json"), &report).map_err(|e| e.to_string())?;
    fs::write(output.join("scripts-index.json"), index).map_err(|e| e.to_string())?;
    println!("uscc {VERSION}: {} classes from {} packages; {} #exec references; {} recoverable source diagnostics; IR written to {}", compiled.len(), package_order.len(), exec_count, diagnostics.len(), output.display());
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("uscc {VERSION} — UnrealScript source to portable IR\nUsage: uscc <fork-root> <output-dir>\nOutput: one <package>.usir.json plus compile-report.json and scripts-index.json; not UE2 .u files");
        process::exit(if args.is_empty() { 0 } else { 2 });
    }
    if let Err(e) = run(Path::new(&args[0]), Path::new(&args[1])) { eprintln!("uscc error: {e}"); process::exit(1); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexer_handles_comments_strings_and_positions() {
        let tokens = lex("// ignored\nclass A extends Object; /* ok */ var string S;\n", "test.uc").unwrap();
        assert!(tokens.iter().any(|t| t.value == "class" && t.line == 2));
        assert!(!tokens.iter().any(|t| t.value == "ignored"));
    }

    #[test]
    fn class_parser_extracts_class_parent_and_declarations() {
        let src = "class Child extends Parent config(Game);\nvar() int Value;\nfunction bool Test(int X) { return true; }\ndefaultproperties { Value=3 }";
        let tokens = lex(src, "child.uc").unwrap();
        validate_delimiters(&tokens, "child.uc").unwrap();
        let class = parse_class(&tokens, "child.uc").unwrap();
        assert_eq!(class.name, "Child");
        assert_eq!(class.parent.as_deref(), Some("Parent"));
        assert!(class.declarations.iter().any(|d| d.kind == "var"));
        assert!(class.declarations.iter().any(|d| d.kind == "function"));
        assert!(class.declarations.iter().any(|d| d.kind == "defaultproperties"));
    }

    #[test]
    fn exec_references_extract_file_and_name() {
        let refs = parse_execs("#exec TEXTURE IMPORT NAME=Icon FILE=Textures\\icon.dds MIPS=off\n#ifdef WITH_KARMA\n#endif\n#include \"ALevelInfo.h\"\n");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].attributes.get("NAME").map(String::as_str), Some("Icon"));
        assert_eq!(refs[0].attributes.get("FILE").map(String::as_str), Some("Textures\\icon.dds"));
    }

    #[test]
    fn malformed_body_is_preserved_as_recoverable_ir_diagnostic() {
        let root = env::temp_dir().join(format!("uscc-recover-{}", process::id()));
        fs::create_dir_all(root.join("Pkg/Classes")).unwrap();
        let path = root.join("Pkg/Classes/Partial.uc");
        let source = "class Partial extends Object;\ndefaultproperties { Value=1";
        fs::write(&path, source).unwrap();
        let compiled = compile_source("Pkg", &path, &root).unwrap();
        assert_eq!(compiled.class.name, "Partial");
        assert!(!compiled.diagnostics.is_empty());
        assert_eq!(compiled.source, source);
        assert!(!compiled.tokens.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn utf16_bom_sources_are_decoded() {
        let root = env::temp_dir().join(format!("uscc-utf16-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("utf16.uc");
        let mut bytes = vec![0xff, 0xfe];
        for unit in "class Utf16 native;".encode_utf16() { bytes.extend_from_slice(&unit.to_le_bytes()); }
        fs::write(&path, bytes).unwrap();
        assert_eq!(read_source(&path).unwrap(), "class Utf16 native;");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_delimiters_are_errors() {
        let tokens = lex("class Broken { function X() { }", "bad.uc").unwrap();
        assert!(validate_delimiters(&tokens, "bad.uc").is_err());
    }

    #[test]
    fn end_to_end_emits_package_ir_and_report() {
        let root = env::temp_dir().join(format!("uscc-test-{}-{}", process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let input = root.join("fork");
        let output = root.join("out");
        fs::create_dir_all(input.join("Core/Classes")).unwrap();
        fs::create_dir_all(input.join("Game/Classes")).unwrap();
        fs::write(input.join("Core/Classes/Object.uc"), "class Object native;\n").unwrap();
        fs::write(input.join("Game/Classes/Thing.uc"), "#exec TEXTURE IMPORT NAME=Icon FILE=icon.dds\nclass Thing extends Object;\nvar() int Count;\nfunction bool Ready() { return true; }\ndefaultproperties { Count=1 }\n").unwrap();
        run(&input, &output).unwrap();
        let ir = fs::read_to_string(output.join("Game.usir.json")).unwrap();
        assert!(ir.contains("postal2-uscc-ir"));
        assert!(ir.contains("Icon"));
        assert!(ir.contains("defaultproperties"));
        let report = fs::read_to_string(output.join("compile-report.json")).unwrap();
        assert!(report.contains("\"classCount\": 2"));
        assert!(report.contains("optional-not-run"));
        assert!(output.join("scripts-index.json").is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn package_order_follows_known_cross_package_superclasses() {
        let files = vec![
            CompiledSource { package: "Game".into(), path: "Game/Child.uc".into(), source: String::new(), tokens: vec![], class: ClassInfo { name: "Child".into(), parent: Some("Parent".into()), declarations: vec![] }, execs: vec![], diagnostics: vec![] },
            CompiledSource { package: "Core".into(), path: "Core/Object.uc".into(), source: String::new(), tokens: vec![], class: ClassInfo { name: "Object".into(), parent: None, declarations: vec![] }, execs: vec![], diagnostics: vec![] },
            CompiledSource { package: "Engine".into(), path: "Engine/Parent.uc".into(), source: String::new(), tokens: vec![], class: ClassInfo { name: "Parent".into(), parent: Some("Object".into()), declarations: vec![] }, execs: vec![], diagnostics: vec![] },
        ];
        let order = ordered_packages(&files).unwrap();
        assert!(order.iter().position(|p| p == "Core").unwrap() < order.iter().position(|p| p == "Engine").unwrap());
        assert!(order.iter().position(|p| p == "Engine").unwrap() < order.iter().position(|p| p == "Game").unwrap());
    }

    #[test]
    fn duplicate_class_names_in_distinct_packages_are_namespaced() {
        let files = vec![
            CompiledSource { package: "One".into(), path: "One/X.uc".into(), source: String::new(), tokens: vec![], class: ClassInfo { name: "Shared".into(), parent: None, declarations: vec![] }, execs: vec![], diagnostics: vec![] },
            CompiledSource { package: "Two".into(), path: "Two/Shared.uc".into(), source: String::new(), tokens: vec![], class: ClassInfo { name: "shared".into(), parent: None, declarations: vec![] }, execs: vec![], diagnostics: vec![] },
        ];
        assert_eq!(ordered_packages(&files).unwrap().len(), 2);
    }

    #[test]
    fn duplicate_classes_fail_instead_of_overwriting_symbols() {
        let files = vec![
            CompiledSource { package: "A".into(), path: "A/X1.uc".into(), source: String::new(), tokens: vec![], class: ClassInfo { name: "X".into(), parent: None, declarations: vec![] }, execs: vec![], diagnostics: vec![] },
            CompiledSource { package: "A".into(), path: "A/X2.uc".into(), source: String::new(), tokens: vec![], class: ClassInfo { name: "x".into(), parent: None, declarations: vec![] }, execs: vec![], diagnostics: vec![] },
        ];
        assert!(ordered_packages(&files).unwrap_err().contains("duplicate class"));
    }
}
