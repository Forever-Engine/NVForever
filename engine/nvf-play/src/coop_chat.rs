//! Shared co-op chat input state kept in `nvf-play` so `pause::collect_search_keys`
//! yields keyboard capture while the co-op chat line is open (`nvf_play_coop::coop_chat`).

use bevy::prelude::*;

/// The length limit's default, in characters [owner request, 2026-12-07, #8124].
pub const LIMIT_DEFAULT: usize = 256;

/// The chat line at the screen's foot while the player types.
#[derive(Resource, Default, Debug)]
pub struct ChatLine {
    pub open: bool,
    pub text: String,
    /// The most characters the line takes: the host's limit, as the lobby says it.
    pub limit: usize,
    /// The Chat control's key as bound (for the Pip-Boy Social tab's hint).
    pub key: Option<KeyCode>,
    /// The Chat control's mouse binding, used for the Social hint if no key is assigned.
    pub mouse: Option<MouseButton>,
    /// The Pip-Boy Social tab's Chat hint was clicked: the line opens there.
    pub ask_open: bool,
    /// The line is open on the Pip-Boy's Social tab, drawn in its pane (not at the screen's foot).
    pub in_pipboy: bool,
    /// Recent messages for the Social tab, with names resolved at display time.
    pub recent: std::collections::VecDeque<(u8, String)>,
    /// Lines sent since `nvf_play_coop::coop_chat::net` last ran.
    #[doc(hidden)]
    pub sent: Vec<String>,
}
