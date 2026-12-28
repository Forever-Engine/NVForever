//! Co-op systems and screens built on the shared play resources in `nvf-play`.

pub mod coop_chat;
pub mod coop_companions;
pub mod coop_party;
pub mod coop_progress;
pub mod coop_skip;
pub mod coop_social;
pub mod coop_subtitles;
pub mod coop_talk;
pub mod emotes;
pub mod lobby;
pub mod lobby_settings;
pub mod world_marks;

use bevy::prelude::*;

/// Registers all play-layer co-op plugins extracted out of `nvf_play::PlayPlugin`.
///
/// Note: `coop_progress::CoopProgressPlugin` is registered by `nvforever::coop::CoopPlugin`
/// (which runs both in normal `--play` sessions and in co-op unit tests) to avoid duplicate
/// plugin registration.
pub struct PlayCoopPlugin;

impl Plugin for PlayCoopPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            coop_subtitles::CoopSubtitlesPlugin,
            coop_skip::CoopSkipPlugin,
            coop_chat::CoopChatPlugin,
            lobby::LobbyPlugin,
            lobby_settings::LobbySettingsPlugin,
            coop_social::CoopSocialPlugin,
            coop_companions::CoopCompanionsPlugin,
            coop_talk::CoopTalkPlugin,
            coop_party::CoopPartyPlugin,
            world_marks::WorldMarksPlugin,
            emotes::EmotesPlugin,
        ));
    }
}
