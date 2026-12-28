//! Shared emote catalogue, loadout and messages kept in `nvf-play` so `coop_voice`,
//! `drink_coop`, `drink_world` and `lobby_settings` stay decoupled from `nvf-play-coop`.

use bevy::prelude::*;
use fnv_util::words::tr;
use std::collections::HashMap;
use std::path::PathBuf;

/// The slots the wheel shows.
pub const SLOTS: usize = 8;

/// The menu's groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Greet,
    Gesture,
    SitLay,
    Fitness,
    Misc,
}

impl Category {
    pub const ALL: [Category; 5] = [Category::Greet, Category::Gesture, Category::SitLay, Category::Fitness, Category::Misc];

    pub fn label(self) -> &'static str {
        match self {
            Category::Greet => tr("Greet"),
            Category::Gesture => tr("Gesture"),
            Category::SitLay => tr("Sit and Lay"),
            Category::Fitness => tr("Fitness and Dance"),
            Category::Misc => tr("Misc"),
        }
    }
}

/// How an emote plays. Clip names are the game's `meshes\characters\_male\idleanims\<n>.kf`
/// ([`vanilla`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Once { vanilla: &'static [&'static str] },
    Loop { enter: Option<&'static str>, stay: &'static [&'static str], exit: Option<&'static str>, fast: Option<&'static str> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Emote {
    /// The test aids' and the loadout file's name for it.
    pub key: &'static str,
    pub name: &'static str,
    pub category: Category,
    pub shape: Shape,
}

const fn once(key: &'static str, name: &'static str, category: Category, vanilla: &'static [&'static str]) -> Emote {
    Emote { key, name, category, shape: Shape::Once { vanilla } }
}

const fn looped(key: &'static str, name: &'static str, category: Category, enter: Option<&'static str>, stay: &'static [&'static str], exit: Option<&'static str>, fast: Option<&'static str>) -> Emote {
    Emote { key, name, category, shape: Shape::Loop { enter, stay, exit, fast } }
}

use Category::*;

/// Every emote, in the order the wire numbers them (an emote's id is its index plus one,
/// `nvf_coop::net::EmoteState`): new ones go at the end.
pub const CATALOG: &[Emote] = &[
    once("wave", "Wave", Greet, &["wavehello", "wavehelloshort"]),
    once("salute", "Salute", Greet, &["salutea", "lazysalute"]),
    looped("sit", "Sit", SitLay, Some("sitfloorenter"), &["sitfloordynamicidle"], Some("sitfloorexit"), Some("sitfloorexitfast")),
    looped("lay", "Lay Down", SitLay, Some("floorsleepleftenter"), &["floorsleepdynamicidle"], Some("floorsleepleftexit"), Some("floorsleepleftexitfast")),
    looped("pushups", "Push-ups", Fitness, None, &["pushups"], Some("pushupsgetup"), None),
    once("shrug", "Shrug", Gesture, &["shouldershrug"]),
    once("cheer", "Cheer", Greet, &["cheeringbotharmsup", "cheeringonearmup"]),
    looped("dance", "Dance", Fitness, Some("specialidle_nvfemale_danceenter"), &["specialidle_nvfemale_danceidle01", "specialidle_nvfemale_danceidle02", "dlc04danceb", "dlc04dancec"], Some("specialidle_nvfemale_danceexit"), None),
    looped("sit-cross", "Sit Cross-legged", SitLay, Some("sitfloorcrossenter"), &["sitfloorcrossdynamicidle"], Some("sitfloorcrossexit"), Some("sitfloorcrossexitfast")),
    looped("lay-back", "Lay on Back", SitLay, None, &["specialidle_nvsleeponback"], None, None),
    looped("kneel", "Kneel", SitLay, Some("dlc05samuraikneelenter"), &["dlc05samuraikneel_dynamicidle"], Some("dlc05samuraikneelexit"), None),
    looped("meditate", "Meditate", SitLay, Some("dlc04meditationsitenter"), &["dlc04meditationdynamicidle"], Some("dlc04meditationsitexit"), None),
    looped("depressed", "Sit, Depressed", SitLay, None, &["dlcpittsitfloordepresseda", "dlcpittsitfloordepressedb"], None, None),
    looped("situps", "Sit-ups", Fitness, None, &["dlcanchsitups"], None, None),
    looped("warmup", "Warm Up", Fitness, None, &["ms09specialidle_warmingup01", "ms09specialidle_warmingup02", "ms09specialidle_warmingup03"], None, None),
    looped("tap-dance", "Tap Dance", Fitness, None, &["specialidle_nvtapdance"], None, None),
    looped("booty-shake", "Shake It", Fitness, None, &["specialidle_nvdancebootyshake"], None, None),
    looped("arms-crossed", "Arms Crossed", Misc, None, &["ttpntrlarmscrossedlistena"], None, None),
    looped("hands-up", "Hands Up", Misc, None, &["handsupnoharm"], None, None),
    looped("cower", "Cower", Misc, None, &["3rdp_cowering"], None, None),
    once("clap", "Clap", Greet, &["cheeringclapping"]),
    once("laugh", "Laugh", Gesture, &["laugha", "jollylaughter"]),
    once("laugh-point", "Laugh and Point", Gesture, &["laughandpoint"]),
    once("point", "Point", Gesture, &["thumbpointright"]),
    once("point-self", "Point at Self", Gesture, &["pointatself"]),
    once("cry", "Cry", Misc, &["cryingstandinga"]),
    once("yawn", "Rub Eyes", Misc, &["sleepyrubeyes"]),
    once("hands-on-hips", "Hands on Hips", Gesture, &["handsonhip"]),
];

/// The default loadout [design].
pub const DEFAULT_SLOTS: [&str; SLOTS] = ["wave", "salute", "sit", "lay", "pushups", "shrug", "cheer", "dance"];

/// The game's idle clip `name`.
pub fn vanilla(name: &str) -> String {
    format!("meshes\\characters\\_male\\idleanims\\{name}.kf")
}

impl Emote {
    /// The wire's id.
    pub fn id(index: usize) -> u8 {
        (index + 1) as u8
    }

    /// A one-shot's clips, the game's first: the wire's `variant` indexes them.
    pub fn candidates(&self) -> Vec<String> {
        match self.shape {
            Shape::Once { vanilla: v } => v.iter().map(|n| vanilla(n)).collect(),
            Shape::Loop { .. } => Vec::new(),
        }
    }

    /// Every clip the emote needs to play at all (a loop's entry, stays and exit; a
    /// one-shot needs one of its candidates).
    pub fn needs(&self) -> Vec<String> {
        match self.shape {
            Shape::Once { .. } => Vec::new(),
            Shape::Loop { enter, stay, exit, .. } => enter.iter().chain(stay.iter()).chain(exit.iter()).map(|n| vanilla(n)).collect(),
        }
    }

    pub fn is_loop(&self) -> bool {
        matches!(self.shape, Shape::Loop { .. })
    }
}

pub fn by_key(key: &str) -> Option<usize> {
    let k = key.trim().to_ascii_lowercase();
    CATALOG.iter().position(|e| e.key == k).or_else(|| k.parse::<usize>().ok().filter(|n| (1..=CATALOG.len()).contains(n)).map(|n| n - 1))
}

/// What the load order has: per emote, which of its one-shot candidates are installed,
/// and whether it can play at all. Filled once the game data is loaded.
#[derive(Resource, Debug, Default, Clone)]
pub struct EmoteBook {
    pub ready: bool,
    /// Per emote: its candidates installed (a one-shot's), in [`Emote::candidates`] order.
    pub installed: Vec<Vec<bool>>,
    pub available: Vec<bool>,
}

impl EmoteBook {
    /// From `has` (whether the load order has a file).
    pub fn of(has: impl Fn(&str) -> bool) -> EmoteBook {
        let mut book = EmoteBook { ready: true, ..default() };
        for e in CATALOG {
            let inst: Vec<bool> = e.candidates().iter().map(|p| has(p)).collect();
            let ok = if e.is_loop() { e.needs().iter().all(|p| has(p)) } else { inst.iter().any(|b| *b) };
            book.installed.push(inst);
            book.available.push(ok);
        }
        book
    }

    pub fn available(&self, i: usize) -> bool {
        !self.ready || self.available.get(i).copied().unwrap_or(false)
    }
}

/// The eight emotes the wheel shows (catalogue indices).
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct EmoteSlots {
    pub slots: [Option<usize>; SLOTS],
    /// Where they are kept (`None`: not kept, a test aid's loadout or no home).
    pub file: Option<PathBuf>,
}

impl Default for EmoteSlots {
    fn default() -> Self {
        EmoteSlots { slots: DEFAULT_SLOTS.map(by_key), file: None }
    }
}

impl EmoteSlots {
    /// Put `emote` in `slot`; one already in another slot swaps with what `slot` held.
    pub fn equip(&mut self, slot: usize, emote: usize) {
        if slot >= SLOTS {
            return;
        }
        if let Some(other) = self.slots.iter().position(|s| *s == Some(emote)) {
            self.slots[other] = self.slots[slot];
        }
        self.slots[slot] = Some(emote);
    }

    pub fn empty(&mut self, slot: usize) {
        if let Some(s) = self.slots.get_mut(slot) {
            *s = None;
        }
    }

    /// The file's one line: the keys in slot order, empty slots as nothing.
    pub fn line(&self) -> String {
        self.slots.iter().map(|s| s.map_or("", |i| CATALOG[i].key)).collect::<Vec<_>>().join(",")
    }

    /// A file's line; unknown keys leave their slot empty.
    pub fn read_line(line: &str) -> [Option<usize>; SLOTS] {
        let mut slots = [None; SLOTS];
        for (s, k) in slots.iter_mut().zip(line.trim().split(',')) {
            *s = by_key(k).filter(|_| !k.trim().is_empty());
        }
        slots
    }

    /// `NVF_PLAY_TEST_EMOTE_SLOTS`: `<n>:<key>` pairs over the defaults.
    pub fn read_aid(&mut self, aid: &str) {
        for part in aid.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let Some((n, k)) = part.split_once(':') else {
                warn!("NVF_PLAY_TEST_EMOTE_SLOTS: {part:?}: expected <slot>:<emote>");
                continue;
            };
            let Some(slot) = n.trim().parse::<usize>().ok().filter(|n| (1..=SLOTS).contains(n)).map(|n| n - 1) else {
                warn!("NVF_PLAY_TEST_EMOTE_SLOTS: {part:?}: no slot {n}");
                continue;
            };
            if k.trim().is_empty() {
                self.empty(slot);
            } else if let Some(e) = by_key(k) {
                self.equip(slot, e);
            } else {
                warn!("NVF_PLAY_TEST_EMOTE_SLOTS: {part:?}: no emote {k:?}");
            }
        }
    }

    pub fn save(&self) {
        let Some(f) = self.file.as_ref() else { return };
        match std::fs::write(f, self.line() + "\n") {
            Ok(()) => info!("emotes: loadout kept in {}: {}", f.display(), self.line()),
            Err(e) => warn!("emotes: could not keep the loadout in {}: {e}", f.display()),
        }
    }
}

/// What the wheel and the test aids ask of the emote player (nvforever `emote_play.rs`).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub enum EmoteAsk {
    /// Play catalogue emote `emote`; `cancel_after`: a test aid ends it that long after;
    /// `variant`: a test aid's choice of a one-shot's clip (else one at random).
    Play { emote: usize, cancel_after: Option<f32>, variant: Option<u8> },
    /// End the emote playing (its exit, if a loop's).
    Cancel,
}

/// Where the other players' heads are (game space, by their puppets' references): their
/// drawn head bones, standing, in an emote or seated on furniture, for their name tags
/// (`nvf_play_coop::world_marks`): written by nvforever `mate_heads.rs`.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct MateHeads(pub HashMap<u32, [f32; 3]>);
