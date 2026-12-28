//! Apply the shared lobby settings to play systems.

use bevy::prelude::*;
use nvf_play::lobby_settings::{load, LobbySettings, LobbySettingsFile};

/// Hand this game's own values to what reads them in play: the extra games' row and the
/// kill rule's (nvforever's co-op reads friendly fire and join approval the same way).
pub fn apply_to_consumers(settings: Option<Res<LobbySettings>>, extra: Option<ResMut<nvf_play::extra_games::ExtraGames>>, talk: Option<ResMut<nvf_play::coop_talk::TalkGuard>>) {
    let Some(settings) = settings.filter(|s| s.is_changed()) else { return };
    if let Some(mut extra) = extra {
        let on = settings.own_on("extra-coop-games");
        if extra.own() != on {
            info!("co-op: extra games {}", if on { "on" } else { "off" });
            extra.set_own(on);
        }
    }
    if let Some(mut talk) = talk {
        let on = settings.own_on("kill-in-conversation");
        if talk.players_may_kill != on {
            info!("co-op talk: players can{} kill NPCs in conversation", if on { "" } else { "not" });
            talk.players_may_kill = on;
        }
    }
}

pub struct LobbySettingsPlugin;

impl Plugin for LobbySettingsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LobbySettings>().init_resource::<LobbySettingsFile>();
        app.add_systems(PostStartup, load.after(nvf_play::settings::apply_stored));
        app.add_systems(Update, apply_to_consumers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::lobby_settings::set_text;

    #[test]
    fn a_change_of_the_row_changes_the_store_and_what_reads_it() {
        let mut app = App::new();
        app.add_plugins(LobbySettingsPlugin);
        app.add_plugins(nvf_play::extra_games::ExtraGamesPlugin);
        app.insert_resource(nvf_play::coop_talk::TalkGuard::default());
        app.update();
        assert!(set_text(app.world_mut(), "extra-coop-games", "1"));
        app.update();
        assert!(nvf_play::extra_games::on(app.world()), "the games' own accessor follows");
        assert!(set_text(app.world_mut(), "kill-in-conversation", "0"));
        app.update();
        assert!(!app.world().resource::<nvf_play::coop_talk::TalkGuard>().players_may_kill);
    }
}
