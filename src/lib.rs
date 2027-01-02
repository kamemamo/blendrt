//! blendrt: .blend を Metal レイトレーシングで描く Cycles 風パストレーサー。
//! CLI（main.rs）と Blender アドオン用の Python モジュール（py/）から使う。
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

#[cfg(target_os = "macos")]
pub mod adaptive;
pub mod ame;
pub mod honoo;
pub mod blend;
pub mod day;
pub mod bsdf_tables;
pub mod denoise;
#[cfg(target_os = "macos")]
pub mod deyes;
pub mod diffraction;
pub mod displace;
#[cfg(target_os = "macos")]
pub mod double;
pub mod effects;
pub mod film;
mod film_data;
pub mod hanabi;
pub mod halo;
pub mod kiri;
pub mod akari;
pub mod host;
pub mod lens;
pub mod lighttree;
pub mod maki;
pub mod math;
#[cfg(target_os = "macos")]
pub mod metal;
#[cfg(unix)]
pub mod michi;
pub mod mikktspace;
pub mod motion;
pub mod kama;
pub mod karakami;
pub mod night;
pub mod noise;
pub mod part;
pub mod post;
pub mod raden;
pub mod wire;
pub mod yu;
pub mod scene;
#[cfg(unix)]
pub mod share;
pub mod update;
pub mod sky;
mod sky_hosek_data;
pub mod twilight;
