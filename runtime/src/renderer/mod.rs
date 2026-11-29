//! Renderer (Fase 06) — modulos puros + camada WebGPU.
//!
//! A logica do renderer e dividida em dois niveis:
//!
//! * **Rust puro** (compilado tambem no host, com testes): matematica e
//!   camera ([`math`], [`camera`]), formato BSP e visibilidade ([`bsp`]),
//!   materiais UE2 ([`material`]), lightmaps e luzes dinamicas
//!   ([`lightmap`]), malhas estaticas/esqueletais e animacao ([`mesh`]),
//!   terreno ([`terrain`]), emitters de particulas ([`particles`]), ceu,
//!   coronas e fog de zona ([`sky`]), pos-processamento ([`post`]),
//!   frame graph ([`framegraph`]), Canvas 2D/HUD ([`canvas2d`]), texturas
//!   UE2 ([`textures`]), opcoes ([`options`]), entrada ([`input`]), leitura
//!   de pixels para testes de fumaca ([`capture`]) e a montagem da cena
//!   ([`scene`]).
//! * **WebGPU** (`wasm32`): [`gpu`] executa o frame graph, faz upload de
//!   buffers/texturas e submete os passes com os shaders WGSL.
//!
//! A camada WebGPU nao toma nenhuma decisao de jogo: ela consome uma
//! [`scene::Scene`] pronta, gerada por codigo testado no host.

pub mod bsp;
pub mod camera;
pub mod capture;
pub mod canvas2d;
pub mod framegraph;
pub mod input;
pub mod lightmap;
pub mod material;
pub mod math;
pub mod mesh;
pub mod options;
pub mod particles;
pub mod post;
pub mod scene;
pub mod shaders;
pub mod sky;
pub mod terrain;
pub mod textures;

#[cfg(target_arch = "wasm32")]
pub mod gpu;

pub use scene::Scene;
