//! Despachante de comandos de console (`ConsoleCommand()`, `exec function`, `GET`/`SET` INI, input e saves).

use crate::input::{einput_key_name, name_to_einput_key};
use crate::vfs::Vfs;

use super::object::PropType;
use super::savegame::{check_save_game, delete_save_game};
use super::value::{parse_property_literal, ObjectId, UValue};
use super::VirtualMachine;

/// Executa uma linha de comando de console no contexto da `VirtualMachine` e do `Vfs`.
pub fn execute_console_command(
    vm: &mut VirtualMachine,
    vfs: &mut Vfs,
    caller: ObjectId,
    command_line: &str,
) -> String {
    let trimmed = command_line.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let (cmd, rest) = split_first_word(trimmed);
    let upper = cmd.to_ascii_uppercase();

    match upper.as_str() {
        "GET" => handle_get(vm, rest),
        "SET" => handle_set(vm, vfs, rest),
        "SAVEGAME" => {
            let slot = rest.trim().parse::<i32>().unwrap_or(0);
            if vm.save_game(vfs, slot).is_ok() {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        "LOADGAME" => {
            let slot = rest.trim().parse::<i32>().unwrap_or(0);
            if vm.load_game(vfs, slot).is_ok() {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        "CHECKSAVEGAME" => {
            let slot = rest.trim().parse::<i32>().unwrap_or(0);
            if check_save_game(vfs, slot) {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        "DELETESAVE" => {
            let slot = rest.trim().parse::<i32>().unwrap_or(0);
            if delete_save_game(vfs, slot) {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        "GETGMTIME" => current_gmtime_string(vm.time_seconds()),
        "KEYNAME" => {
            let code = rest.trim().parse::<i32>().unwrap_or(0);
            key_code_to_name(code).to_string()
        }
        "KEYBINDING" => {
            let key = rest.trim();
            let resolved_key = if let Ok(code) = key.parse::<i32>() {
                key_code_to_name(code).to_string()
            } else {
                key.to_string()
            };
            vm.ini
                .get_value("User", "Engine.Input", &resolved_key)
                .unwrap_or("")
                .to_string()
        }
        "BINDING2KEYSTR" | "GETKEYFORBINDING" => {
            let target = rest.trim().trim_matches('"');
            find_key_for_binding(vm, target)
        }
        "BINDING2KEYVAL" => {
            // Ex.: `BINDING2KEYVAL "SwitchWeapon 1" 0` ou `BINDING2KEYVAL "ConsoleToggle" 0`
            let words = tokenize_console_words(rest);
            let wanted = words.first().map(String::as_str).unwrap_or("");
            let nth = words
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            find_nth_key_code_for_binding(vm, wanted, nth, false).to_string()
        }
        "FINDAXIS" => {
            // Ex.: `FINDAXIS aBaseY 0` -> procura `Axis aBaseY` em `[Engine.Input]`
            let words = tokenize_console_words(rest);
            let axis_name = words.first().map(String::as_str).unwrap_or("");
            let nth = words
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            find_nth_key_code_for_binding(vm, axis_name, nth, true).to_string()
        }
        "ISKEYBIND" => {
            let (k_tok, bind_tok) = split_first_word(rest);
            let key_name = if let Ok(code) = k_tok.parse::<i32>() {
                key_code_to_name(code).to_string()
            } else {
                k_tok.to_string()
            };
            let wanted = bind_tok.trim();
            let actual = vm
                .ini
                .get_value("User", "Engine.Input", &key_name)
                .unwrap_or("");
            let matched = actual
                .split('|')
                .any(|part| part.trim().eq_ignore_ascii_case(wanted));
            if matched {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        "GETCURRENTRES" => format!("{}x{}", vm.screen_width, vm.screen_height),
        "GETRES" => "640x480 800x600 1024x768 1280x720 1920x1080".to_string(),
        "GETCOLORDEPTHS" => "32".to_string(),
        "SETRES" => {
            parse_and_apply_res(vm, rest);
            String::new()
        }
        "ISFULLSCREEN" => {
            if vm.is_fullscreen {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        "TOGGLEFULLSCREEN" => {
            vm.is_fullscreen = !vm.is_fullscreen;
            String::new()
        }
        "OBJ" => {
            if rest.trim().eq_ignore_ascii_case("garbage") {
                let stats = vm.collect_garbage();
                format!("Collected {} objects", stats.collected)
            } else {
                String::new()
            }
        }
        "OPEN" | "START" | "SWITCH" => {
            let url = rest.trim();
            if !url.is_empty() {
                vm.pending_travel_url = Some(url.to_string());
            }
            String::new()
        }
        "DISCONNECT" | "EXIT" | "QUIT" | "FLUSH" | "STAT" | "MEMSTAT" | "SOUND_REBOOT" => {
            if upper == "SOUND_REBOOT" {
                vm.audio_config_dirty = true;
            }
            String::new()
        }
        _ => dispatch_exec_function(vm, vfs, caller, cmd, rest),
    }
}

fn handle_get(vm: &VirtualMachine, rest: &str) -> String {
    let (target_cls, prop_raw) = split_first_word(rest);
    let prop_name = prop_raw.trim();
    if target_cls.is_empty() || prop_name.is_empty() {
        return String::new();
    }

    let resolved_cls = resolve_ini_alias(vm, target_cls);
    let short_cls = resolved_cls.rsplit('.').next().unwrap_or(&resolved_cls);

    if short_cls.eq_ignore_ascii_case("input") {
        return vm
            .ini
            .get_value("User", "Engine.Input", prop_name)
            .unwrap_or("")
            .to_string();
    }

    if let Some(val) = vm.get_class_default(short_cls, prop_name) {
        return match val {
            UValue::String(s) => s,
            UValue::Bool(b) => if b { "True" } else { "False" }.to_string(),
            other => other.as_string(),
        };
    }

    // Fallback direto nas secoes de `Postal2.ini` e `User.ini`
    for stem in ["Postal2", "User"] {
        if let Some(v) = vm.ini.get_value(stem, &resolved_cls, prop_name) {
            return v.to_string();
        }
    }
    String::new()
}

fn handle_set(vm: &mut VirtualMachine, vfs: &mut Vfs, rest: &str) -> String {
    let (target_cls, rem) = split_first_word(rest);
    let (prop_name, raw_val) = split_first_word(rem);
    if target_cls.is_empty() || prop_name.is_empty() {
        return String::new();
    }

    let resolved_cls = resolve_ini_alias(vm, target_cls);
    let short_cls = resolved_cls
        .rsplit('.')
        .next()
        .unwrap_or(&resolved_cls)
        .to_string();

    if short_cls.eq_ignore_ascii_case("input") {
        vm.ini
            .set_and_flush(vfs, "User", "Engine.Input", prop_name, raw_val.trim());
        return String::new();
    }

    let parsed = parse_property_literal(raw_val.trim());
    vm.set_class_default_and_live(&short_cls, prop_name, parsed.clone());

    let (ini_stem, sec_name) = if let Some(c) = vm.classes.get(&short_cls.to_ascii_lowercase()) {
        (
            c.ini_file_stem().to_string(),
            format!("{}.{}", c.package, c.name),
        )
    } else if resolved_cls.contains('.') {
        ("Postal2".to_string(), resolved_cls)
    } else {
        ("Postal2".to_string(), format!("Engine.{short_cls}"))
    };

    vm.ini
        .set_and_flush(vfs, &ini_stem, &sec_name, prop_name, raw_val.trim());
    if sec_name.to_ascii_lowercase().contains("audio") {
        vm.audio_config_dirty = true;
    }
    String::new()
}

fn resolve_ini_alias(vm: &VirtualMachine, cls_spec: &str) -> String {
    if let Some(ini_path) = cls_spec
        .strip_prefix("ini:")
        .or_else(|| cls_spec.strip_prefix("INI:"))
    {
        // Ex.: `ini:Engine.Engine.AudioDevice` -> secao `Engine.Engine`, chave `AudioDevice`
        if let Some(dot_idx) = ini_path.rfind('.') {
            let sec = &ini_path[..dot_idx];
            let key = &ini_path[dot_idx + 1..];
            if let Some(mapped) = vm.ini.get_value("Postal2", sec, key) {
                return mapped.to_string();
            }
        }
        return ini_path.to_string();
    }
    cls_spec.to_string()
}

fn find_key_for_binding(vm: &VirtualMachine, wanted: &str) -> String {
    let Some(doc) = vm.ini.doc("User") else {
        return String::new();
    };
    let Some(sec) = doc.section("Engine.Input") else {
        return String::new();
    };
    for (_, (orig_key, vals)) in &sec.entries {
        if orig_key.to_ascii_lowercase().starts_with("aliases") {
            continue;
        }
        for (_, v) in vals {
            if v.split('|')
                .any(|part| part.trim().eq_ignore_ascii_case(wanted))
            {
                return orig_key.clone();
            }
        }
    }
    String::new()
}

fn find_nth_key_code_for_binding(
    vm: &VirtualMachine,
    wanted: &str,
    nth: usize,
    is_axis: bool,
) -> i32 {
    if wanted.is_empty() {
        return 0;
    }
    let Some(doc) = vm.ini.doc("User") else {
        return 0;
    };
    let Some(sec) = doc.section("Engine.Input") else {
        return 0;
    };
    let axis_needle = format!("axis {}", wanted.to_ascii_lowercase());
    let mut seen = 0usize;
    for (_, (orig_key, vals)) in &sec.entries {
        if orig_key.to_ascii_lowercase().starts_with("aliases") {
            continue;
        }
        let code = name_to_einput_key(orig_key);
        if code == 0 {
            continue;
        }
        let matched = vals.iter().any(|(_, v)| {
            v.split('|').any(|part| {
                let p = part.trim();
                if is_axis {
                    p.to_ascii_lowercase().contains(&axis_needle)
                } else {
                    p.eq_ignore_ascii_case(wanted)
                }
            })
        });
        if matched {
            if seen == nth {
                return code as i32;
            }
            seen += 1;
        }
    }
    0
}

fn dispatch_exec_function(
    vm: &mut VirtualMachine,
    vfs: &mut Vfs,
    caller: ObjectId,
    fn_name: &str,
    raw_args: &str,
) -> String {
    let mut candidates = Vec::new();
    if caller.is_some() {
        candidates.push(caller);
    }
    let pc = vm.local_player_controller;
    if pc.is_some() && !candidates.contains(&pc) {
        candidates.push(pc);
    }
    if pc.is_some() {
        if let Some(pc_obj) = vm.heap.get(pc) {
            for prop in ["pawn", "cheatmanager", "myhud", "playerinput"] {
                if let Some(UValue::Object(sub_id)) = pc_obj.get_prop(prop) {
                    if sub_id.is_some() && !candidates.contains(sub_id) {
                        candidates.push(*sub_id);
                    }
                }
            }
        }
        // Tambem verifica a arma equipada e cadeia `Inventory` do `Pawn`
        if let Some(pawn_id) = vm
            .heap
            .get(pc)
            .and_then(|o| o.get_prop("pawn"))
            .map(UValue::as_object)
            .filter(|id| id.is_some())
        {
            if let Some(wpn) = vm
                .heap
                .get(pawn_id)
                .and_then(|p| p.get_prop("weapon"))
                .map(UValue::as_object)
                .filter(|id| id.is_some())
            {
                if !candidates.contains(&wpn) {
                    candidates.push(wpn);
                }
            }
            let mut inv = vm
                .heap
                .get(pawn_id)
                .and_then(|p| p.get_prop("inventory"))
                .map(UValue::as_object)
                .unwrap_or(ObjectId::NONE);
            let mut guard = 0usize;
            while inv.is_some() && guard < 64 {
                if !candidates.contains(&inv) {
                    candidates.push(inv);
                }
                inv = vm
                    .heap
                    .get(inv)
                    .and_then(|o| o.get_prop("inventory"))
                    .map(UValue::as_object)
                    .unwrap_or(ObjectId::NONE);
                guard += 1;
            }
        }
    }
    if vm.game_info.is_some() && !candidates.contains(&vm.game_info) {
        candidates.push(vm.game_info);
    }

    for target_id in candidates {
        let Some(func) = vm.find_exec_method(target_id, fn_name) else {
            continue;
        };
        let args = build_exec_args(&func.params, raw_args);
        let res = vm.call_function_with_vfs(vfs, target_id, fn_name, &args);
        return match res {
            Ok(UValue::None) => String::new(),
            Ok(v) => v.as_string(),
            Err(_) => String::new(),
        };
    }

    String::new()
}

fn build_exec_args(params: &[super::object::UProperty], raw_args: &str) -> Vec<UValue> {
    if params.is_empty() {
        return Vec::new();
    }
    if params.len() == 1 && matches!(params[0].prop_type, PropType::String) {
        let s = raw_args.trim().trim_matches('"').to_string();
        return vec![UValue::String(s)];
    }
    let words = tokenize_console_words(raw_args);
    let mut out = Vec::with_capacity(params.len());
    for (idx, param) in params.iter().enumerate() {
        let Some(w) = words.get(idx) else {
            out.push(param.prop_type.default_value());
            continue;
        };
        let val = match &param.prop_type {
            PropType::Bool => UValue::Bool(
                w.eq_ignore_ascii_case("true") || w == "1" || w.eq_ignore_ascii_case("on"),
            ),
            PropType::Byte | PropType::Enum(_) => UValue::Byte(w.parse::<u8>().unwrap_or(0)),
            PropType::Int => UValue::Int(w.parse::<i32>().unwrap_or(0)),
            PropType::Float => UValue::Float(w.parse::<f32>().unwrap_or(0.0)),
            PropType::Name => UValue::Name(w.clone()),
            PropType::String => {
                if idx + 1 == params.len() {
                    UValue::String(words[idx..].join(" "))
                } else {
                    UValue::String(w.clone())
                }
            }
            _ => parse_property_literal(w),
        };
        out.push(val);
    }
    out
}

fn tokenize_console_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch.is_whitespace() && !in_quotes {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn split_first_word(s: &str) -> (&str, &str) {
    let s = s.trim();
    match s.find(char::is_whitespace) {
        Some(idx) => (&s[..idx], s[idx..].trim_start()),
        None => (s, ""),
    }
}

fn parse_and_apply_res(vm: &mut VirtualMachine, spec: &str) {
    let s = spec.trim().to_ascii_lowercase();
    if s.ends_with('f') {
        vm.is_fullscreen = true;
    } else if s.ends_with('w') {
        vm.is_fullscreen = false;
    }
    let clean = s.trim_end_matches(['f', 'w']);
    let mut parts = clean.split('x');
    if let (Some(w), Some(h)) = (parts.next(), parts.next()) {
        if let (Ok(wi), Ok(hi)) = (w.parse::<i32>(), h.parse::<i32>()) {
            if wi > 0 && hi > 0 {
                vm.screen_width = wi;
                vm.screen_height = hi;
            }
        }
    }
}

fn key_code_to_name(code: i32) -> &'static str {
    if let Ok(b) = u8::try_from(code) {
        let n = einput_key_name(b);
        if !n.is_empty() {
            return n;
        }
    }
    "Unknown"
}

fn current_gmtime_string(sim_seconds: f32) -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(dur) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            return format!("{}", dur.as_secs());
        }
    }
    format!("{}", 1_700_000_000u64 + sim_seconds.max(0.0) as u64)
}
