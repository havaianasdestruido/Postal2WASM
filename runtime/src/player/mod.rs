//! Jogador (Fase 07): fisica do `Pawn`, mira/armas e a sessao de tick fixo.
//!
//! | Modulo | Conteudo |
//! |---|---|
//! | [`movement`] | `PlayerMove`/`ProcessMove` em Rust: andar, correr, agachar, pular, cair, escada, colisao de capsula. |
//! | [`shooting`] | `AdjustAim` (auto-aim), `Fire`/`AltFire` (cadencia, municao, recarga), raycast de balas e viewmodel (bob/recuo/flash). |
//! | [`session`] | Junta entrada + fisica + armas + audio + VM num [`session::PlayerSession::tick`] de 30/60 Hz, com camera interpolada. |
//!
//! A fisica do UE2 original roda em C++ (as `native` de `Pawn`/`Actor`); aqui
//! ela existe em Rust puro, testada no host e usada tanto pelo navegador
//! (`app.rs`) quanto pelos testes de integracao (`tests/phase07_*`).

pub mod movement;
pub mod session;
pub mod shooting;

pub use movement::{
    step_player, CylinderObstacle, MoveBlock, MoveInputs, MovementConfig, Physics, PlayerBody,
    SimpleWorld, WorldCollider,
};
pub use session::{
    aim_at, target_box, weapon_for_class, GameCamera, PlayerSession, SessionConfig, SessionTarget,
    TickReport,
};
pub use shooting::{
    look_direction, pick_assist_target, ray_aabb, shot_direction, trace_shot, AimState, AimTarget,
    FireMode, ImpactKind, ShotHit, ShotTarget, WeaponState, WeaponView,
};
