//! Shared co-op scene fast-forward multiplier kept in `nvf-play` so `script` reads the
//! current speed-up without depending on `nvf-play-coop`.

use bevy::prelude::*;

/// Current co-op scene fast-forward time multiplier (1.0 when inactive).
/// Updated by `nvf_play_coop::coop_skip` and read by `crate::script`.
#[derive(Resource, Debug, Clone, Copy)]
pub struct CoopSkipScale(pub f32);

impl Default for CoopSkipScale {
    fn default() -> Self {
        Self(1.0)
    }
}

impl CoopSkipScale {
    pub fn fast_forward(&self) -> f32 {
        self.0
    }
}
