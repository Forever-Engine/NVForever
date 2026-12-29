//! Non-overlapping Mods page submodules extracted in `#7235` Wave 1a (X1a).
//! `list`, `plugins`, and scan coordination stay in `app.rs` until `#10194` lands.

mod install;
mod profiles;
mod tabs;

pub(super) use install::*;
pub(super) use profiles::*;
pub(super) use tabs::*;
