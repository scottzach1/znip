//! Everything about znip that needs no Wayland, sockets, files, processes or clock.
#![forbid(unsafe_code)]

pub mod bspwm;
pub mod cards;
pub mod config;
pub mod geometry;
pub mod matroska;
pub mod message;
pub mod name;
pub mod picture;
pub mod recording;
pub mod selection;
pub mod sound;
pub mod waiting;
pub mod windows;
