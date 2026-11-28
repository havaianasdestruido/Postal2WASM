//! Lexer de UnrealScript 2.x com extracao isolada de `defaultproperties`, `cpptext` e `#exec`.

#[derive(Debug, Clone, PartialEq)]
pub enum TokKind {
    Ident(String),
    Int(i32),
    Float(f32),
    Str(String),
    Name(String),
    Sym(String),
    Eof,
}

#[derive(Debug, Clone)]
pub struct LexToken {
    pub kind: TokKind,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct LexedClassSource {
    pub tokens: Vec<LexToken>,
    pub default_properties_block: Option<String>,
}

const MULTI_SYMS: &[&str] = &[
    ">>>=", "<<=", ">>=", ">>>", "==", "!=", "<=", ">=", "~=", "&&", "||", "^^", "++", "--", "+=",
    "-=", "*=", "/=", "$=", "@=", "<<", ">>", "**",
];

/// Tokeniza um arquivo `.uc` do Unreal Engine 2.
///
/// - Ignora comentarios `//` e `/* ... */` e diretivas de linha `#...` (`#exec`, etc.).
/// - Pula blocos nativos C++ `cpptext { ... }` e `cppstruct { ... }`.
/// - Extrai `defaultproperties { ... }` como bloco bruto de texto (igual ao `ImportProperties`
///   do `ucc` no UE2, tolerando parenteses/chaves de fim de arquivo em `.uc` reais do Postal 2).
pub fn lex_uc_source(source: &str) -> Result<LexedClassSource, String> {
    let chars: Vec<char> = source.chars().collect();
    let n = chars.len();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut brace_depth = 0usize;
    let mut tokens = Vec::new();
    let mut default_properties_block = None;

    while i < n {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // Comentario de linha
        if c == '/' && i + 1 < n && chars[i + 1] == '/' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // Comentario de bloco
        if c == '/' && i + 1 < n && chars[i + 1] == '*' {
            let start_line = line;
            i += 2;
            let mut closed = false;
            while i + 1 < n {
                if chars[i] == '*' && chars[i + 1] == '/' {
                    i += 2;
                    closed = true;
                    break;
                }
                if chars[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("line {start_line}: unterminated block comment"));
            }
            continue;
        }
        // Diretiva de preprocessador (`#exec ...`)
        if c == '#' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // String literal `"..."`
        if c == '"' {
            let tok_line = line;
            i += 1;
            let mut s = String::new();
            while i < n && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < n {
                    i += 1;
                    match chars[i] {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        other => {
                            s.push('\\');
                            s.push(other);
                        }
                    }
                    i += 1;
                    continue;
                }
                if chars[i] == '\n' {
                    line += 1;
                }
                s.push(chars[i]);
                i += 1;
            }
            if i < n && chars[i] == '"' {
                i += 1;
            }
            tokens.push(LexToken {
                kind: TokKind::Str(s),
                line: tok_line,
            });
            continue;
        }
        // Name literal `'...'`
        if c == '\'' {
            let tok_line = line;
            i += 1;
            let mut s = String::new();
            while i < n && chars[i] != '\'' && chars[i] != '\n' {
                if chars[i] == '\\' && i + 1 < n && chars[i + 1] == '\'' {
                    s.push('\'');
                    i += 2;
                    continue;
                }
                s.push(chars[i]);
                i += 1;
            }
            if i < n && chars[i] == '\'' {
                i += 1;
            }
            tokens.push(LexToken {
                kind: TokKind::Name(s),
                line: tok_line,
            });
            continue;
        }
        // Identificador ou palavra-chave especial (`cpptext`, `defaultproperties`)
        if c == '_' || c.is_alphabetic() {
            let tok_line = line;
            let start = i;
            while i < n && (chars[i] == '_' || chars[i].is_alphanumeric()) {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            let low = ident.to_ascii_lowercase();

            if brace_depth == 0 && (low == "cpptext" || low == "cppstruct") {
                skip_ws_and_comments(&chars, &mut i, &mut line);
                if i < n && chars[i] == '{' {
                    i += 1;
                    let mut d = 1usize;
                    while i < n && d > 0 {
                        if chars[i] == '\n' {
                            line += 1;
                        } else if chars[i] == '{' {
                            d += 1;
                        } else if chars[i] == '}' {
                            d -= 1;
                        }
                        i += 1;
                    }
                }
                continue;
            }

            if brace_depth == 0 && low == "defaultproperties" {
                skip_ws_and_comments(&chars, &mut i, &mut line);
                if i < n && chars[i] == '{' {
                    i += 1;
                    let block_start = i;
                    let mut d = 1usize;
                    let mut in_str = false;
                    while i < n && d > 0 {
                        let ch = chars[i];
                        if ch == '\n' {
                            line += 1;
                            in_str = false;
                        } else if in_str {
                            if ch == '\\' && i + 1 < n {
                                i += 2;
                                continue;
                            }
                            if ch == '"' {
                                in_str = false;
                            }
                        } else if ch == '/' && i + 1 < n && chars[i + 1] == '/' {
                            while i < n && chars[i] != '\n' {
                                i += 1;
                            }
                            continue;
                        } else if ch == '/' && i + 1 < n && chars[i + 1] == '*' {
                            i += 2;
                            while i + 1 < n && !(chars[i] == '*' && chars[i + 1] == '/') {
                                if chars[i] == '\n' {
                                    line += 1;
                                }
                                i += 1;
                            }
                            if i + 1 < n {
                                i += 2;
                            } else {
                                i = n;
                            }
                            continue;
                        } else if ch == '"' {
                            in_str = true;
                        } else if ch == '{' {
                            d += 1;
                        } else if ch == '}' {
                            d -= 1;
                            if d == 0 {
                                let raw: String = chars[block_start..i].iter().collect();
                                default_properties_block = Some(raw);
                                i += 1;
                                break;
                            }
                        }
                        i += 1;
                    }
                    if default_properties_block.is_none() {
                        let raw: String = chars[block_start..n].iter().collect();
                        default_properties_block = Some(raw);
                    }
                }
                continue;
            }

            tokens.push(LexToken {
                kind: TokKind::Ident(ident),
                line: tok_line,
            });
            continue;
        }
        // Numero decimal, hexadecimal ou ponto flutuante (`.5`, `10.`, `1.0f`, `0xFF`, `1e-4`)
        if c.is_ascii_digit() || (c == '.' && i + 1 < n && chars[i + 1].is_ascii_digit()) {
            let tok_line = line;
            if c == '0' && i + 1 < n && (chars[i + 1] == 'x' || chars[i + 1] == 'X') {
                i += 2;
                let hex_start = i;
                while i < n && chars[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let hex_str: String = chars[hex_start..i].iter().collect();
                let val = u32::from_str_radix(&hex_str, 16).unwrap_or(0) as i32;
                tokens.push(LexToken {
                    kind: TokKind::Int(val),
                    line: tok_line,
                });
                continue;
            }
            let start = i;
            let mut is_float = false;
            if chars[i] == '.' {
                is_float = true;
                i += 1;
                while i < n && chars[i].is_ascii_digit() {
                    i += 1;
                }
            } else {
                while i < n && chars[i].is_ascii_digit() {
                    i += 1;
                }
                if i < n && chars[i] == '.' {
                    is_float = true;
                    i += 1;
                    while i < n && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            if i < n && (chars[i] == 'e' || chars[i] == 'E') {
                is_float = true;
                i += 1;
                if i < n && (chars[i] == '+' || chars[i] == '-') {
                    i += 1;
                }
                while i < n && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let num_str: String = chars[start..i].iter().collect();
            if i < n && (chars[i] == 'f' || chars[i] == 'F') {
                is_float = true;
                i += 1;
            }
            if is_float {
                let f = num_str.parse::<f32>().unwrap_or(0.0);
                tokens.push(LexToken {
                    kind: TokKind::Float(f),
                    line: tok_line,
                });
            } else {
                let v = num_str
                    .parse::<i64>()
                    .map(|x| x as i32)
                    .unwrap_or(0);
                tokens.push(LexToken {
                    kind: TokKind::Int(v),
                    line: tok_line,
                });
            }
            continue;
        }

        // Operadores multi-caractere e delimitadores
        let tok_line = line;
        let mut matched_sym: Option<&str> = None;
        for &cand in MULTI_SYMS {
            let clen = cand.len();
            if i + clen <= n {
                let slice: String = chars[i..i + clen].iter().collect();
                if slice == cand {
                    matched_sym = Some(cand);
                    break;
                }
            }
        }
        if let Some(sym) = matched_sym {
            i += sym.len();
            tokens.push(LexToken {
                kind: TokKind::Sym(sym.to_string()),
                line: tok_line,
            });
        } else {
            if c == '{' {
                brace_depth += 1;
            } else if c == '}' {
                brace_depth = brace_depth.saturating_sub(1);
            }
            i += 1;
            tokens.push(LexToken {
                kind: TokKind::Sym(c.to_string()),
                line: tok_line,
            });
        }
    }

    tokens.push(LexToken {
        kind: TokKind::Eof,
        line,
    });

    Ok(LexedClassSource {
        tokens,
        default_properties_block,
    })
}

fn skip_ws_and_comments(chars: &[char], i: &mut usize, line: &mut usize) {
    let n = chars.len();
    while *i < n {
        let c = chars[*i];
        if c == '\n' {
            *line += 1;
            *i += 1;
        } else if c.is_whitespace() {
            *i += 1;
        } else if c == '/' && *i + 1 < n && chars[*i + 1] == '/' {
            while *i < n && chars[*i] != '\n' {
                *i += 1;
            }
        } else if c == '/' && *i + 1 < n && chars[*i + 1] == '*' {
            *i += 2;
            while *i + 1 < n && !(chars[*i] == '*' && chars[*i + 1] == '/') {
                if chars[*i] == '\n' {
                    *line += 1;
                }
                *i += 1;
            }
            if *i + 1 < n {
                *i += 2;
            } else {
                *i = n;
            }
        } else {
            break;
        }
    }
}
