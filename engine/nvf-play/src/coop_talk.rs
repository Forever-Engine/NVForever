//! Shared co-op conversation guard resource kept in `nvf-play` so `activate` and
//! `lobby_settings` stay decoupled from `nvf-play-coop`.

use bevy::prelude::*;
use fnv_sim::FormId;
use std::collections::HashMap;

#[derive(Resource)]
pub struct TalkGuard {
    /// The setting: players may kill an NPC in a conversation.
    pub players_may_kill: bool,
    /// What each other player talks to, and when it was last heard.
    #[doc(hidden)]
    pub heard: HashMap<u8, (u32, f32)>,
    /// What this game last told, and when.
    #[doc(hidden)]
    pub told: (u32, f32),
    /// The actors the other players talk to, with the name of the player talking
    /// (the wait prompt names them, `crate::activate`).
    pub talkers: HashMap<u32, String>,
    /// This player's conversation: its actor, how far apart the two were when it began
    /// (the walked-away measure starts there) and where the actor stood then.
    #[doc(hidden)]
    pub began: Option<(FormId, f32, Option<[f32; 3]>)>,
}

impl Default for TalkGuard {
    fn default() -> Self {
        // `NVF_COOP_KILL_IN_TALK=0` starts with the setting off (the two-window check).
        TalkGuard {
            players_may_kill: std::env::var("NVF_COOP_KILL_IN_TALK").map_or(true, |v| v != "0"),
            heard: HashMap::new(),
            told: (0, 0.0),
            talkers: HashMap::new(),
            began: None,
        }
    }
}
