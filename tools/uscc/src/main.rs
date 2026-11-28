//! `uscc` — compilador de UnrealScript 2.x (esqueleto Phase 00/01).
//!
//! Na Phase 01 inventaria os pacotes e arquivos `.uc` do fork
//! (`havaianasdestruido/p2unrealscript`, checkout em `p2script/`) e gera
//! `scripts-index.json` na pasta de saida para cache e rastreabilidade no CI.
//!
//! Na Phase 02 este binario implementara o lexer/parser completo de
//! UnrealScript, geracao de bytecode UE2 (tokens EX_*) e registro de `#exec`.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;

fn scan_dir(dir: &Path, uc_count: &mut usize) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            scan_dir(&path, uc_count)?;
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("uc"))
        {
            *uc_count += 1;
        }
    }
    Ok(())
}

fn discover_packages(input_dir: &Path) -> io::Result<(BTreeSet<String>, usize)> {
    let mut packages = BTreeSet::new();
    let mut total_uc = 0usize;

    for entry in fs::read_dir(input_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let classes_dir = path.join("Classes");
        if classes_dir.is_dir() {
            packages.insert(name.to_string());
            scan_dir(&classes_dir, &mut total_uc)?;
        }
    }

    Ok((packages, total_uc))
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn run(input_dir: &Path, output_dir: &Path) -> io::Result<()> {
    if !input_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("pasta de entrada nao encontrada: {}", input_dir.display()),
        ));
    }

    fs::create_dir_all(output_dir)?;
    let (packages, uc_files) = discover_packages(input_dir)?;

    let packages_json: Vec<String> = packages.iter().map(|p| json_escape(p)).collect();
    let manifest = format!(
        "{{\n  \"usccVersion\": \"0.1.0\",\n  \"packageCount\": {},\n  \"ucFileCount\": {},\n  \"packages\": [{}]\n}}\n",
        packages.len(),
        uc_files,
        packages_json.join(", ")
    );

    let out_file: PathBuf = output_dir.join("scripts-index.json");
    fs::write(&out_file, manifest)?;

    println!(
        "uscc: {} pacotes, {} arquivos .uc indexados em {}",
        packages.len(),
        uc_files,
        out_file.display()
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        println!("uscc v0.1.0 (Phase 01: inventario de scripts)");
        println!("Uso: uscc <pasta-dos-uc> <pasta-de-saida>");
        return;
    }
    if args.len() != 2 {
        eprintln!("Uso: uscc <pasta-dos-uc> <pasta-de-saida>");
        process::exit(2);
    }

    let input_dir = Path::new(&args[0]);
    let output_dir = Path::new(&args[1]);
    if let Err(err) = run(input_dir, output_dir) {
        eprintln!("uscc erro: {err}");
        process::exit(1);
    }
}
