//! Shared co-op session role and restart environment keys kept in `nvf-play` so `save`
//! and `pipboy::data::travel` stay decoupled from `nvf-play-coop`.

use bevy::prelude::*;

/// Set on a guest that loads for everyone being down: its new run goes beside the host
/// (a guest's save is its own game where it left it; nvforever `coop::rejoin`).
pub const REJOIN_ENV: &str = "NVF_COOP_REJOIN_HOST";
/// Set for the run a load starts when that run must hold the syncing screen until it has
/// the host's world (a first join, or a save loaded after going down;
/// nvforever `coop::syncing`). Not set for ordinary loads.
pub const SYNC_ENV: &str = "NVF_COOP_SYNC_SCREEN";

/// This game's part in a co-op session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    #[default]
    Solo,
    Host,
    Guest,
}

/// Shared view of this game's co-op role, kept in sync with
/// `nvf_play_coop::coop_progress::CoopProgress::role`.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoopRole(pub Role);
