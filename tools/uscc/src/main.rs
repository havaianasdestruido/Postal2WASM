//! `uscc` — compilador de UnrealScript 2.x (esqueleto, fase 00).
//!
//! Na fase 2 este binario lera as Classes/*.uc do fork
//! (`havaianasdestruido/p2unrealscript`, checkout em `p2script/`), resolvera
//! dependencias de pacotes (Core -> Engine -> ... -> Postal2Game -> AW*),
//! gerara bytecode no formato de export de pacote UE2 (tokens EX_*) com
//! tabelas de nomes, imports e exports, e tratara #exec registrando
//! referencias de assets sem embuti-los no .u (resolucao em runtime, phase 04).

fn main() {
    println!("uscc v0.0.0 (esqueleto fase 00)");
    println!("Uso prevista: uscc <pasta-dos-uc> <pasta-de-saida-dos-u>");
    std::process::exit(0);
}
