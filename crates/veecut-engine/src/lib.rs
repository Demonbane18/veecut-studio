//! VeeCut Studio's engine. Everything except the desktop UI and the command line lives here, so
//! the CLI, the MCP server, the desktop editor and tests all drive the same code.

pub mod actions;
pub mod agent;
pub mod analyze;
pub mod captions;
pub mod config;
pub mod derive;
mod download;
pub mod ffmpeg;
pub mod fix;
pub mod footage;
pub mod fsutil;
pub mod generate;
pub mod graphics;
pub mod handoff;
pub mod hide;
pub mod look;
pub mod matte;
pub mod media;
pub mod ops;
pub mod project;
pub mod qa;
pub mod recipes;
pub mod render;
pub mod sfx;
pub mod skills;
pub mod sound;
pub mod speak;
pub mod stickers;
pub mod strip;
pub mod style;
pub mod subtitles;
pub mod transcribe;
pub mod transcript;
mod voices;
pub mod workspace;

pub use ops::{Applied, Op, apply, apply_all};
pub use project::Project;
pub use transcript::Transcript;
