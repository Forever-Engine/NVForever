//! Shared co-op lobby state, requests and screen-open handle kept in `nvf-play` so menus,
//! `seamless` and `photo_mode` stay decoupled from `nvf-play-coop`.

use bevy::prelude::*;

/// Players a lobby takes: the host and `nvf_coop::net::MAX_GUESTS` guests (nvforever's
/// co-op tests check the two agree).
pub const LOBBY_PLAYERS: usize = 6;

/// The host's choices for its lobby (docs/design/coop-lobby-browser.md §4, §7): listed or
/// not, its title in the browser (empty: "<name>'s game"), and its password (empty: none).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostOptions {
    pub public: bool,
    pub title: String,
    pub password: String,
}

/// What the Browse tab asks the service for: the search, and lobbies of every version
/// (off: only this game's protocol).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowseQuery {
    pub search: String,
    pub all_versions: bool,
}

/// A public lobby as the Browse tab shows it (nvforever `coop/browse.rs` makes them from
/// the service's answer).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublicLobby {
    /// What a join takes (`K7Q-M2X`).
    pub code: String,
    pub title: String,
    pub host_name: String,
    pub place: String,
    pub players: u8,
    pub max_players: u8,
    pub locked: bool,
    pub friendly_fire: bool,
    /// "continent/country", or empty.
    pub region: String,
    /// The round trip estimated from the distance, once the service knows it.
    pub ping_ms: Option<u32>,
    /// The host's key fingerprint: what a favourite is kept by.
    pub host_fp: String,
    pub favourite: bool,
    /// Why this game cannot join it (another version, another load order), if it cannot.
    pub cannot: Option<String>,
    /// The host's build origin when it is not the main repository's (#4939; self-reported).
    pub unofficial: Option<String>,
}

/// The Browse tab's list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Browse {
    #[default]
    Idle,
    Loading,
    Ready(Vec<PublicLobby>),
    Failed(String),
}

/// Which screen is up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Host,
    Join,
    /// The Lobby menu, opened by the pause menu's Lobby entry: the session's options on
    /// three tabs (`nvf_play_coop::lobby::LobbyTab`) [design].
    Options,
}

/// What the screen asks of the network side.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub enum LobbyRequest {
    /// Open a lobby on this game, with the host's choices for it.
    Create(HostOptions),
    /// Close it (guests are told the game ended).
    Close,
    /// Split screen's lobby (for player 2 only) opened to online players: a code is asked for.
    OpenOnline(HostOptions),
    /// Split screen's lobby closed to online players again; player 2 stays.
    CloseOnline,
    /// A guest leaves its host's lobby.
    Leave,
    /// Look for the host of this code or address, with the lobby's password (empty: none).
    Find { code: String, password: String },
    /// The Browse tab's list, asked of the service again.
    Browse(BrowseQuery),
    /// Report public lobby `code` to the service (docs/design/coop-lobby-browser.md §6).
    Report { code: String },
    /// A host made a favourite (by its key fingerprint), or no longer one.
    Favourite { host_fp: String, on: bool },
    /// Stop looking (or leave the host found).
    Cancel,
    /// The host removes guest `id`; with `ban`, keeps it out while the lobby lasts.
    Kick { id: u8, ban: bool },
    /// The host's answer to player `peer` asking to join (its number in the service's lobby).
    Admit { peer: u32, yes: bool },
    /// A guest turns its quest progression sync on or off (docs/design/coop-quest-sync.md §1).
    QuestSync(bool),
    /// A guest sits out questline `line` (a row of `fnv_game::coop_questlines::LINES`), or
    /// takes it again.
    SitOut { line: usize, out: bool },
}

/// A guest's quest progression sync as the lobby shows it (written by
/// `nvf_play_coop::coop_progress` while the screen is open; docs/design/coop-quest-sync.md).
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestSyncView {
    /// This game is a guest with a character (the rows show).
    pub guest: bool,
    pub on: Option<bool>,
    /// The lines sat out (`fnv_game::coop_questlines::Mask`).
    pub sat_out: u64,
    /// The shown names of the shared quests part way through, and those of each line.
    pub busy: Vec<String>,
    pub busy_by_line: Vec<(usize, Vec<String>)>,
}

/// The host's lobby.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Hosting {
    #[default]
    Off,
    /// Split screen's lobby for player 2 on this PC only: no online code is asked for until
    /// the host opens it to online players ([`LobbyRequest::OpenOnline`]).
    Local {
        /// Why the last try to open it failed, if it did.
        note: Option<String>,
    },
    Open {
        code: String,
        /// Anything friends should know to get in, if anything.
        note: Option<String>,
    },
}

/// A guest's search for its host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Joining {
    #[default]
    Idle,
    Finding,
    /// The host answered and keeps a place.
    Found,
    Failed(String),
}

/// What the network side says (written by nvforever `coop.rs`).
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct LobbyState {
    pub hosting: Hosting,
    /// The players in the lobby, this game's first.
    pub players: Vec<String>,
    pub joining: Joining,
    /// This game is a guest in another player's lobby.
    pub guest: bool,
    /// The host's guests, by id, as the list names them (for Kick and Ban).
    pub guests: Vec<(u8, String)>,
    /// The host's: players asking to join (their number, name).
    pub asks: Vec<(u32, String)>,
    /// The host's lobby is listed in the browser, and has a password.
    pub public: bool,
    pub locked: bool,
    /// The Browse tab's list.
    pub browse: Browse,
    /// The last report: the lobby's code, and what the service said.
    pub report_note: Option<(String, String)>,
    /// Split screen is on in this game (`crate::split_screen::SplitScreen::on`).
    pub split: bool,
}

/// The Co-op switch: off by default; its row of the settings page is [`COOP_KEY`],
/// kept in the settings file.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct CoopSwitch {
    pub on: bool,
}

/// The settings row that is the switch.
pub const COOP_KEY: &str = "coop";

impl CoopSwitch {
    /// A test aid's state: `on` (any case); anything else is off.
    pub fn read_line(line: &str) -> bool {
        line.trim().eq_ignore_ascii_case("on")
    }
}

/// Lightweight handle shared between menus in `nvf-play` (`main_menu`, `pause`) and the
/// live `nvf_play_coop::lobby::LobbyScreen` so menus can open the lobby screen and yield
/// input while it is open without `nvf-play` depending on `nvf-play-coop`.
#[derive(Resource, Debug, Default)]
pub struct LobbyHandle {
    #[doc(hidden)]
    pub pending_open: Option<Mode>,
    #[doc(hidden)]
    pub open_settings: bool,
    #[doc(hidden)]
    pub open: bool,
    #[doc(hidden)]
    pub holds_input: bool,
}

impl LobbyHandle {
    /// Ask `nvf_play_coop::lobby` to open `mode`'s screen.
    pub fn open(&mut self, mode: Mode) {
        self.pending_open = Some(mode);
        self.open_settings = false;
        self.open = true;
        self.holds_input = true;
    }

    /// Ask `nvf_play_coop::lobby` to open the Lobby menu on its last tab.
    pub fn open_lobby_settings(&mut self) {
        self.open_settings = true;
        self.pending_open = None;
        self.open = true;
        self.holds_input = true;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether the menus under the lobby screen should leave keys and pointer alone this frame.
    pub fn holds_input(&self) -> bool {
        self.holds_input
    }
}
