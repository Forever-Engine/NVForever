use bevy::prelude::Resource;
/// `--light-shadows=<mode>`: the mode lamp shadows start in.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightShadowMode {
    Off,
    Performance,
    Quality,
}

/// The row's choices, in the order the page and the INI keep them (the Sun shadows row's).
/// An Ultra choice (the near lamps' maps at the Shadow resolution row's full side, 2048 or
/// 4096, the far ones at 1024; 1.8 GB for nine lamps) was built and dropped on 2026-11-24:
/// "basically not noticeable even at 4k native" [observed: a play test].
pub const CHOICES: [&str; 3] = ["Off", "Performance", "Quality"];

/// The ALC shadows row's choice: an index into [`CHOICES`] (0: off).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightShadows {
    pub choice: usize,
}

impl LightShadows {
    pub fn of(mode: LightShadowMode) -> Self {
        Self { choice: mode as usize }
    }
}
