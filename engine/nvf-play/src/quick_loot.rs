//! **Quick Loot** [design, #2933, docs/design/quick-loot.md]: a container, a body
//! or (sneaking) a person under the crosshair shows what it holds in a small list beside the
//! crosshair, without the menu that stops the game.
//!
//! - **What shows it**: the activation target (`crate::activate::Target`) is a container
//!   that opens (`Action::Open` on a CONT; a locked one keeps its lock prompt), a body or ash
//!   pile to search (`Action::Search`) or a pocket the player may pick (`Action::Steal`
//!   with no refusal, `fnv_game::Game::pickpocket_refusal`), and the NVF Features row Quick
//!   Loot is on (off by default). Not for a container or body whose script's OnActivate
//!   block replaces or may block the search, or waits for its lid with `IsAnimPlaying`
//!   (#5795: the menu plays the lid), one set off by its activate parents only or one that
//!   cannot be activated: the game's own activation decides those, so their prompt stays as
//!   it is. A pocket follows E while sneaking, which picks it past an OnActivate block (#6530).
//! - **An OnActivate block that passes the activation on** (#9700): a block that reaches a
//!   bare `Activate` whatever its conditions come to (Primm's residents, who note the
//!   citizen for a quest and then `Activate`; `fnv_game::data::Compiled::on_activate_passes_on`)
//!   only adds to the search, so the list shows. Looking runs nothing; the block runs at
//!   the first take of each showing of the list, as one search with E runs it once, with
//!   its own `Activate` opening no menu (`crate::script::Runtime::quick_loot_block`)
//!   [design, #9700]. T's full menu is E's activation, block and all.
//! - **Keys** (the player's bindings): Activate (E) takes the selected stack, Ready Item (R)
//!   takes everything (not from a pocket: each item is its own roll), Wait (T) opens the
//!   full container or pickpocket menu as Activate would without Quick Loot (so does
//!   Activate on an empty list [design, #9163]: [`press`]), and the mouse
//!   wheel moves the selection [design, #2933: fifth look, R and T swapped]. With a
//!   controller, Hotkey 1 and Hotkey 3 (the D-pad's up and down) move it [design, #5904:
//!   the wheel has no button there]. While the list shows, those keys do nothing else:
//!   no reload, no Wait menu, no camera zoom, no hotkey ([`holds_input`], [`holds_hotkey`]).
//! - **The rules are the container menu's** (`crate::menu::model::MenuModel`, opened on the
//!   target as the menu opens it, its pickpocket rolls included): a take from someone
//!   else's container is theft (`crate::crime::ItemsTaken`), a pocket's take rolls its
//!   chance and a failure is caught (`crate::pickpocket::Pickpocketed`).
//! - **Drawn** in the HUD colour (`crate::interface::amber`, recoloured with it), the crime
//!   colour for theft, at its own scale (the Quick Loot section's Scale row, 50-100%, not the HUD's), in the font the
//!   Menu Font row picks (`crate::pause::MenuFont`: the game's font 7 or the sharp one).
//!   Columns for weight, value and value per weight each have a row of their own (off by
//!   default); with any column (or a pocket's chance) the count goes beside the name, else
//!   it is right-aligned in a column of its own [design, #2933].
//! - **Logs** (smoke): `quick loot: shown on 0x… "<name>" (<kind>, <n> rows)`,
//!   `quick loot: took …`, `quick loot: the full menu`, and per drawing `quick loot: drawn
//!   "<name>" … font Original|Sharp …: no overlaps` (or what overlaps, [`overlaps`]).

use crate::activate::outcome::Action;
use crate::activate::Target;
use crate::bindings::Control;
use crate::interface::{amber, at, bc_supported, set_line, Face};
use crate::menu::model::{Command, MenuModel, Row, Side};
use crate::start_menu::Faces;
use crate::sim::SimState;
use crate::{PlayState, RefChanged};
use bevy::image::CompressedImageFormatSupport;
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::prelude::*;
use fnv_extender::traits::NvseShowoffGame;
use fnv_sim::forms::BaseData;
use fnv_sim::FormId;
use fnv_game::game::event;
use fnv_util::words::tr;
use nvf_assets::GameData;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

// ---- the settings -----------------------------------------------------------------------

static ON: AtomicBool = AtomicBool::new(false);
static WEIGHT: AtomicBool = AtomicBool::new(false);
static VALUE: AtomicBool = AtomicBool::new(false);
static PER_WEIGHT: AtomicBool = AtomicBool::new(false);
static ITEM_CARD: AtomicBool = AtomicBool::new(false);
/// Where Quick View shows (`quick-view-show`): Both (default), World items only, or Quick Loot only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum QuickViewShow {
    Both = 0,
    World = 1,
    QuickLoot = 2,
}

static QUICK_VIEW_SHOW: AtomicU8 = AtomicU8::new(QuickViewShow::Both as u8);

const QUICK_VIEW_SHOW_NAMES: [&str; 3] = ["Both", "World items", "Quick Loot"];

fn quick_view_show() -> QuickViewShow {
    match QUICK_VIEW_SHOW.load(Ordering::Relaxed) {
        1 => QuickViewShow::World,
        2 => QuickViewShow::QuickLoot,
        _ => QuickViewShow::Both,
    }
}

fn quick_view_on_world() -> bool {
    matches!(quick_view_show(), QuickViewShow::Both | QuickViewShow::World)
}

fn quick_view_on_quick_loot() -> bool {
    matches!(quick_view_show(), QuickViewShow::Both | QuickViewShow::QuickLoot)
}

fn show_names() -> Vec<String> {
    QUICK_VIEW_SHOW_NAMES.iter().map(|s| (*s).to_string()).collect()
}

fn show_chosen(_: &World) -> String {
    QUICK_VIEW_SHOW_NAMES[quick_view_show() as usize].to_string()
}

fn take_show(_: &mut World, text: &str) -> bool {
    let t = text.trim();
    if t.eq_ignore_ascii_case("Both") || t == "0" {
        QUICK_VIEW_SHOW.store(QuickViewShow::Both as u8, Ordering::Relaxed);
        true
    } else if t.eq_ignore_ascii_case("World items") || t.eq_ignore_ascii_case("World") || t == "1" {
        QUICK_VIEW_SHOW.store(QuickViewShow::World as u8, Ordering::Relaxed);
        true
    } else if t.eq_ignore_ascii_case("Quick Loot") || t == "2" {
        QUICK_VIEW_SHOW.store(QuickViewShow::QuickLoot as u8, Ordering::Relaxed);
        true
    } else {
        false
    }
}
/// The backing's darkness (the Background Opacity row, 0 to 1), the bits of an `f32`: 0.7 by
/// default, the darkness chosen after the first build [design, #2933: third
/// look].
static BACKING: AtomicU32 = AtomicU32::new(0x3F33_3333);

/// The backing's darkness, 0 to 1.
pub fn backing() -> f32 {
    f32::from_bits(BACKING.load(Ordering::Relaxed)).clamp(0.0, 1.0)
}

/// The list's own size (the Quick Loot section's Scale row), the bits of an `f32`.
static SCALE: AtomicU32 = AtomicU32::new(0x3F80_0000);

/// The Quick Loot section's Scale row's choices: 50% to 100% in steps of 10%, the list's own size,
/// independent of the HUD scale [design, #2933: second look].
pub const SCALES: [f32; 6] = [0.5, 0.6, 0.7, 0.8, 0.9, 1.0];

/// The size the list is drawn at.
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

fn scale_names() -> Vec<String> {
    SCALES.iter().map(|s| format!("{:.0}%", s * 100.0)).collect()
}

fn scale_chosen(_: &World) -> String {
    scale_names()[crate::settings::nearest(&SCALES, scale())].clone()
}

fn take_scale(_: &mut World, text: &str) -> bool {
    match crate::settings::choice_of(text, &scale_names(), |v| crate::settings::nearest(&SCALES, if v > 1.5 { v / 100.0 } else { v })) {
        Some(i) => {
            SCALE.store(SCALES[i].to_bits(), Ordering::Relaxed);
            true
        }
        None => false,
    }
}
/// The list shows and has its keys this frame ([`holds_input`]).
static HOLDS: AtomicBool = AtomicBool::new(false);
/// The list took something this frame: `crate::world_sounds` sounds the player's inventory
/// changes as the container menu's takes only then ([`took_this_frame`]), not a shot's
/// spent ammo or a hotkeyed Stimpak while the list shows.
static TOOK: AtomicBool = AtomicBool::new(false);
/// Wait asked for the full menu: `crate::activate::activate` activates the target as
/// Activate would ([`take_full_request`]).
static FULL: AtomicBool = AtomicBool::new(false);

/// Quick Loot on for the rest of this process, as its settings row turns it on.
#[cfg(test)]
pub(crate) fn switch_on_for_tests() {
    ON.store(true, Ordering::Relaxed);
}

/// Whether the Quick Loot list shows and has Activate, Wait, Ready Item and the mouse wheel:
/// the systems that read those leave them alone while it does (set in `PlaySet::Activation`;
/// the input systems before it see the last frame's).
pub fn holds_input() -> bool {
    HOLDS.load(Ordering::Relaxed)
}

/// Whether the Quick Loot list has hotkey `c` this frame: with a controller, Hotkey 1 and
/// Hotkey 3 (the D-pad's up and down) move its selection (#5904), so the hotkeys
/// (`crate::weapon_wheel`) leave them alone.
pub fn holds_hotkey(c: Control, controller: bool) -> bool {
    controller && holds_input() && scroll_of(c).is_some()
}

/// The step of the selection a controller's hotkey control makes: Hotkey 1 (D-pad up) up,
/// Hotkey 3 (D-pad down) down.
fn scroll_of(c: Control) -> Option<i32> {
    match c {
        Control::Hotkey1 => Some(-1),
        Control::Hotkey3 => Some(1),
        _ => None,
    }
}

/// The list took something since the last call (read once, by `crate::world_sounds`).
pub fn took_this_frame() -> bool {
    TOOK.swap(false, Ordering::Relaxed)
}

/// Wait asked for the full menu this frame (read once).
pub fn take_full_request() -> bool {
    FULL.swap(false, Ordering::Relaxed)
}

/// Which columns are on (the rows' switches) and whether a pocket's chance shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Columns {
    pub weight: bool,
    pub value: bool,
    pub per_weight: bool,
    pub chance: bool,
}

impl Columns {
    pub fn any(&self) -> bool {
        self.weight || self.value || self.per_weight || self.chance
    }

    fn chosen(chance: bool) -> Columns {
        Columns { weight: WEIGHT.load(Ordering::Relaxed), value: VALUE.load(Ordering::Relaxed), per_weight: PER_WEIGHT.load(Ordering::Relaxed), chance }
    }
}

// ---- what is shown ----------------------------------------------------------------------

/// What the list is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Container,
    Body,
    Pocket,
}

/// Rows shown at once; the list scrolls to keep the selection in them [design, #2933:
/// design A].
pub const VISIBLE: usize = 6;

/// The list on one target.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The reference under the crosshair, and the one whose items these are (a body's for
    /// its ash pile).
    pub target: u32,
    pub holder: FormId,
    pub kind: Kind,
    /// Taking is theft (someone else's container, any pocket).
    pub crime: bool,
    pub title: String,
    pub model: MenuModel,
    /// Seconds since the rows were read from the simulation.
    since_read: f32,
    /// The target's OnActivate block, which passes the activation on, has yet to run for
    /// this showing: the first take runs it ([`take_allowed`], #9700).
    block: bool,
    /// Separate left-side Quick View card for the currently selected row
    /// (populated when `quick-view` and `quick-view-quick-loot` are enabled).
    selected_card: Option<QuickViewCard>,
    /// When Shift is held with Quick Use (`bQuickUse`) enabled and the selected row is
    /// quick-usable, holds the live action verb ("Equip" or "Use") [design].
    quick_use_verb: Option<&'static str>,
}

impl Shown {
    fn take(&mut self, sim: &mut SimState, script: Option<&mut crate::script::ScriptState>, cmd: Command) -> crate::menu::model::Applied {
        self.model.focus = Side::Container;
        crate::menu::apply_in_play(&mut self.model, sim, script, cmd)
    }

    pub fn rows(&self) -> &[Row] {
        &self.model.list(Side::Container).rows
    }

    pub fn selected(&self) -> usize {
        self.model.selected[Side::Container as usize].min(self.rows().len().saturating_sub(1))
    }

    /// The first row shown: the selection kept two rows from the top where it can be.
    pub fn first(&self) -> usize {
        let n = self.rows().len();
        self.selected().saturating_sub(2).min(n.saturating_sub(VISIBLE))
    }
}

/// Presentation mode of the left-side Quick View card [design].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardLayout {
    /// Standalone world-item card with item name & category header.
    Header,
    /// Compact Quick Loot companion (no duplicated item title).
    Compact,
    /// Content-sized effects strip when effects are the only new info beyond WG/VAL.
    EffectsOnly,
}

/// Item data rendered by the left-side Quick View card (`pipboy::items::tiles_in`) [design].
#[derive(Clone, Debug, PartialEq)]
pub struct QuickViewCard {
    pub item: FormId,
    pub kind: Option<fnv_sim::forms::ItemKind>,
    pub name: String,
    pub category: &'static str,
    pub info: crate::pipboy::items::Info,
    /// Rich floating inspector model (Hover or Inspect on `I`) [design].
    pub model: Option<crate::quick_view::QuickViewModel>,
}

/// Count how many trailing effect tiles `pipboy::items::tiles_in` emits for `info`.
fn effect_tile_count(info: &crate::pipboy::items::Info) -> usize {
    let Some(effects) = info.effects.as_deref().filter(|s| !s.trim().is_empty()) else {
        return 0;
    };
    if info.ammo_effects {
        effects.lines().count()
    } else {
        1
    }
}

/// Conditional display & layout selector for Quick View ("new useful info only") [design]:
/// - Equipment / custom stats beyond WG/VAL and effects (DAM/DT, DPS, CND, STR/skill req,
///   ammo/armour-class beside text, or any extra tile emitted by `tiles_in`): `Header` on
///   loose world items, `Compact` alongside Quick Loot.
/// - Effects-only items (Stimpaks, food/drink, skill books with effects, special ammo):
///   collapse to a content-sized `EffectsOnly` strip on loose world items (where the
///   crosshair already shows name/WG/VAL) and in Quick Loot when both Weight and Value
///   columns are enabled; otherwise `Compact` alongside Quick Loot.
/// - WG/VAL-only items: hidden on world items and in Quick Loot when both Weight and Value
///   columns are on; also skip Bottle Caps (`0x0000000F`), Keys, Notes, and weightless
///   items worth `<= 1` cap.
pub(crate) fn quick_view_layout(
    item: FormId,
    kind: Option<fnv_sim::forms::ItemKind>,
    info: &crate::pipboy::items::Info,
    is_world: bool,
    ql_shows_wg_val: bool,
) -> Option<CardLayout> {
    use fnv_sim::forms::ItemKind;
    const BOTTLE_CAP: FormId = FormId(0x0000_000F);

    let effects_n = effect_tile_count(info);
    // `tiles_in` always emits WG and VAL (2 tiles), plus any equipment/custom stat tiles,
    // plus `effects_n` trailing effect tiles. Checking tile count keeps Quick View
    // automatically extensible whenever new tiles are added to `pipboy::items::tiles_in`.
    let tile_count = crate::pipboy::items::tiles_in(info, Vec2::new(300.0, 120.0)).len();
    let has_other_stats = tile_count > 2 + effects_n || info.skill_req.is_some();
    if has_other_stats {
        return Some(if is_world { CardLayout::Header } else { CardLayout::Compact });
    }
    if effects_n > 0 {
        return Some(if is_world || ql_shows_wg_val {
            CardLayout::EffectsOnly
        } else {
            CardLayout::Compact
        });
    }
    if is_world || ql_shows_wg_val {
        return None;
    }
    if item == BOTTLE_CAP || matches!(kind, Some(ItemKind::Key | ItemKind::Note)) {
        return None;
    }
    if info.weight.is_some()
        || info.value.as_deref().and_then(|v| v.trim().parse::<i32>().ok()).is_some_and(|v| v > 1)
    {
        Some(CardLayout::Compact)
    } else {
        None
    }
}

/// Pip-Boy `Info` for a loose 3D world item under the crosshair (`Action::Take`),
/// rendered via `pipboy::items::tiles_in` in the left-side Quick View card [design].
#[derive(Debug, Clone)]
pub struct WorldCard {
    pub crime: bool,
    pub card: QuickViewCard,
}

#[derive(Resource, Default)]
pub struct QuickLoot {
    pub shown: Option<Shown>,
    /// Standalone item details card for a loose physical item under the crosshair.
    pub world_card: Option<WorldCard>,
    /// Active Quick View presentation mode (Hover or Inspect on `I`) [design].
    pub view_mode: crate::quick_view::ViewMode,
    /// Last `(target, crime, player_state_sig)` checked for `world_card`.
    world_card_checked: Option<(u32, bool, u64)>,
    /// The target a caught pickpocketing closed the list on: not shown on it again until
    /// the crosshair leaves it.
    closed_on: Option<u32>,
    /// The target last seen with zero listable items: not reopened every frame until the
    /// crosshair leaves it (lets the native `[Empty]` crosshair prompt show instead) [design].
    empty_on: Option<u32>,
}

/// The rows' words: what [`layout`] lays out.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub title: String,
    /// "3/8": the selection's place and the rows.
    pub position: String,
    pub rows: Vec<RowSpec>,
    pub more_up: bool,
    pub more_down: bool,
    pub columns: Columns,
    /// The keys' lines ("E) Take").
    pub prompts: Vec<String>,
    pub crime: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowSpec {
    pub name: String,
    pub count: i32,
    pub weight: Option<f32>,
    pub value: Option<i32>,
    pub chance: Option<i32>,
    pub selected: bool,
}

/// What an empty list says [design].
pub const EMPTY: &str = "Empty";
const TAKE: &str = "Take";
const STEAL: &str = "Steal";
const TAKE_ALL: &str = "Take All";
const STEAL_ALL: &str = "Steal All";
const SEARCH: &str = "Search";
/// The translation key for [`SEARCH`] in the sense of searching a body or container: the
/// settings page's search box shares the English word but not its translation (fr
/// "Rechercher" looks up a text, "Fouiller" searches a body), so the list has its own key
/// and shows the English word where no table has it (review of #2935).
const SEARCH_KEY: &str = "Search (a body or container)";

fn search_word() -> &'static str {
    let w = tr(SEARCH_KEY);
    if w == SEARCH_KEY {
        SEARCH
    } else {
        w
    }
}
/// The names' head, on the columns' heads' line [design, #2933: sixth look].
const ITEM: &str = "ITEM";
/// The weight and value columns' heads: NVForever's own words (WT, an English abbreviation the
/// original does not show, to keep the box inside the HUD with every column) [design, #4495:
/// in place of the abbreviations read from the original's screen].
const WG: &str = "WT";
const VAL: &str = "VALUE";
const PER_WG: &str = "V/W";
const CHANCE: &str = "CHANCE";

impl Spec {
    pub fn of(s: &Shown, columns: Columns, key: impl Fn(Control) -> String) -> Spec {
        let rows = s.rows();
        let (first, sel) = (s.first(), s.selected());
        let chance_of = |r: &Row| s.model.steal.as_ref().map(|st| st.chance(r, r.count));
        let shown: Vec<RowSpec> = rows
            .iter()
            .enumerate()
            .skip(first)
            .take(VISIBLE)
            .map(|(i, r)| RowSpec { name: r.name.clone(), count: r.count, weight: r.weight, value: r.value, chance: chance_of(r), selected: i == sel })
            .collect();
        let steal = s.crime;
        // NVForever's own words in the chosen language (`lang/*.toml`, `fnv_util::words`).
        let first_verb = s.quick_use_verb.map_or_else(|| tr(if steal { STEAL } else { TAKE }), tr);
        let mut prompts = vec![format!("{} {}", key(Control::Activate), first_verb)];
        if s.kind != Kind::Pocket {
            prompts.push(format!("{} {}", key(Control::ReadyItem), if steal { tr(STEAL_ALL) } else { crate::pipboy::labels::label("sTakeAll", tr(TAKE_ALL)) }));
        }
        prompts.push(format!("{} {}", key(Control::Rest), search_word()));
        Spec {
            title: s.title.clone(),
            position: if rows.is_empty() { "0/0".into() } else { format!("{}/{}", sel + 1, rows.len()) },
            more_up: first > 0,
            more_down: first + VISIBLE < rows.len(),
            rows: shown,
            columns,
            prompts,
            crime: steal,
        }
    }
}

// ---- layout -----------------------------------------------------------------------------

/// The list's measures, interface units (960 to the view's height) [design, #2933:
/// design A, and the first look at it]: its left edge right
/// of the crosshair, its box centred on the crosshair's height.
pub const LEFT: f32 = 150.0;
/// Every line of words is one height, the rows' [design, #2933: second look, "all
/// text lines ... should be the same height even if their text size is different"]: the
/// name's, the columns' heads', each row's and the keys'; the words' capitals centred in it
/// ([`centred`]).
pub const LINE: f32 = 40.0;
pub const ROW_H: f32 = LINE;
/// Between the heading's lines and the rule, and round the rows (where the bars for more
/// rows stand).
const GAP_Y: f32 = 6.0;
const RULE: f32 = 1.5;
const ROW_GAP: f32 = 2.0;
/// The box's edge to the rows' box, and the rows' box to their words: the name, the heading
/// and the keys under the box start on one line [design, #2933: step 1]. The rows' box stands as
/// far in from the box's sides as the last row from its bottom, the frame and [`GAP_Y`] [design,
/// #2933: fourth look, the selection's box with the same room beside it as under
/// it].
const PAD_X: f32 = FRAME + GAP_Y;
const CELL: f32 = 10.0;
/// Between columns [design, #2933: step 6, wider than the first build's 22].
pub const GAP: f32 = 40.0;
const NAME_MIN: f32 = 200.0;
const PROMPT_GAP: f32 = 4.0;
const PROMPT_SPACE: f32 = 30.0;
const FRAME: f32 = 3.0;
const TICK: f32 = 14.0;

/// The faces the list is drawn in: the name's (title, bold in the sharp font), the columns'
/// heads' and the place's ("1/4": head, bold in the sharp font) and the rows' words, figures
/// and the keys' line (small, regular, the heads' size) [design, #2933: steps 4 and 4.5; the item
/// names at the figures' size, the third look; the keys at theirs, the fifth]. Entry is the
/// game's row face, kept for its measures.
#[derive(Clone)]
pub struct Fonts {
    pub entry: Face,
    pub title: Face,
    pub head: Face,
    pub small: Face,
    /// The name and its place ("1/4") at the rows' size, bold in the sharp font (the heads'
    /// face), instead of the title's and the heads' ([`Fonts::with_name_as_rows`]).
    pub name_as_rows: bool,
}

impl Fonts {
    /// The game's faces as they are: font 7, and font 3 for the heads and figures (it has no
    /// bold).
    pub fn raster(f: &Faces) -> Fonts {
        Fonts { entry: f.entry.clone(), title: f.title.clone(), head: f.small.clone(), small: f.small.clone(), name_as_rows: false }
    }

    /// The sharp font's (`crate::vector_font`, its metrics `m`): `f` as the Menu Font row
    /// makes it sharp, and the heads bold at the small size.
    pub fn sharp(f: &Faces, m: &crate::vector_font::Metrics, font: Handle<bevy::text::Font>) -> Fonts {
        use crate::vector_font::{face, BOLD, SMALL_EM};
        let s = f.sharp(m, font.clone());
        Fonts { head: face(m, font, SMALL_EM, BOLD, f.small.font.size), entry: s.entry, title: s.title, small: s.small, name_as_rows: false }
    }

    /// The faces as the list is drawn while the Menu Font row says Sharp: the name at the rows'
    /// size, not the title's larger one, and bold, in the heads' face (the rows' em and lines in
    /// the sharp font's bold, [`Fonts::sharp`]; the game's font 3 as the rows' where the letters
    /// are the game's), and its place ("1/4") with it; its line stays every line's height
    /// ([`LINE`]), the words' capitals centred in it as a row's [design:
    /// "Make the NPC name in quick loot the same size as the rest of the text.";
    /// the second test of that day, "make the npc title bold in quick loot menu"]. The game's
    /// font, and the sharp letters a language draws under Original, keep upstream's faces.
    pub fn with_name_as_rows(self) -> Fonts {
        Fonts { name_as_rows: true, ..self }
    }
}

/// Which of the faces a text is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Entry,
    Title,
    Head,
    Small,
}

/// How a text or a bar is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// The HUD colour, full.
    Hud,
    /// Card header title: crime colour for theft, else HUD colour, full.
    CrimeTitle,
    /// The columns' heads (ITEM, WT …): the HUD colour at 50% [design, #2933: sixth
    /// look, "not that visible"].
    Head,
    /// The HUD colour, dim.
    Dim,
    /// A row's text: the crime colour for theft, else the HUD's; full when selected.
    Row(bool),
    /// The selection's fill under its row.
    Fill,
    /// The dark backing.
    Backing,
    /// Slightly darker backing for the Quick View card on bright scenery, preserving `backing()`.
    CardBacking,
    /// The frame's lines: the HUD colour, full; with Sharp on drawn as one vector drawing with
    /// the letters' dark glow (`crate::vector_menu`), their places as laid out.
    Frame,
    /// Quick View positive comparison delta (green) [design].
    Good,
    /// Quick View negative comparison delta / warning (red-orange) [design].
    Bad,
    /// Quick View candidate graph curve & legend (ice blue) [design].
    Ice,
    /// Quick View light amber highlight [design].
    Light,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub which: Which,
    pub x: f32,
    pub base: f32,
    pub width: f32,
    pub ink: Ink,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub rect: Rect,
    pub ink: Ink,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Laid {
    pub size: Vec2,
    /// The framed box's height (the keys are under it).
    pub box_h: f32,
    pub pieces: Vec<Piece>,
    pub bars: Vec<Bar>,
    /// Each row's band (the selection's box), top to bottom.
    pub bands: Vec<Rect>,
    /// The top of the rule under the name.
    pub rule: f32,
    /// Every line of words ([`LINE`] high): the name's, the heads', the rows', the keys'.
    pub lines: Vec<Rect>,
    /// Optional icons to render (game texture path, target rectangle in panel units, HUD-tinted).
    pub icons: Vec<(String, Rect, bool)>,
    /// Optional antialiased vector layers (charts, circles, segmented bars, arrows) [design].
    pub vectors: Vec<crate::quick_view::VectorLayer>,
}

fn face(fonts: &Fonts, w: Which) -> &Face {
    match w {
        Which::Entry => &fonts.entry,
        Which::Title => &fonts.title,
        Which::Head => &fonts.head,
        Which::Small => &fonts.small,
    }
}

/// How wide a text is drawn: its advances, or further where the last glyph's picture reaches
/// past its advance (the game's font 7 has glyphs with room after them less than nothing), so
/// right edges and the room after the keys' line are where the ink is [design, #2933: step 2].
pub fn ink_width(f: &Face, text: &str) -> f32 {
    f.font.lines(text, None).first().map_or(0.0, |l| {
        l.glyphs.iter().map(|p| {
            let g = f.font.glyph_of(p.ch);
            p.x + g.before + g.width
        })
        .fold(l.width, f32::max)
    })
}

/// The baseline that centres a face's capitals in a line from `top`, [`LINE`] high.
pub fn centred(f: &Face, top: f32) -> f32 {
    top + (LINE + cap(f)) / 2.0
}

/// How tall a face's capitals are drawn above the line: the inked part of `H`. A game font's
/// glyph picture has room round its letter for the glow, as much over it as under the line
/// (`H` has nothing under the line), so the ink stands `2 * ascent - height` high
/// [observed: the first build's screenshots, the words a few pixels low in their rows]; the
/// sharp font's metrics have none. Half the line for a stand-in font without measures.
pub fn cap(f: &Face) -> f32 {
    let g = f.font.glyph(b'H');
    let ink = 2.0 * g.ascent - g.height;
    if ink > 0.0 && g.height > 0.0 {
        ink
    } else if g.ascent > 0.0 {
        g.ascent
    } else {
        f.font.size * 0.5
    }
}

/// A value per unit of weight as written: whole above 10, else one place; "--" for nothing
/// carried or nothing worth [design].
pub fn per_weight_text(weight: Option<f32>, value: Option<i32>) -> String {
    match (weight.filter(|w| *w > 0.0), value.filter(|v| *v > 0)) {
        (Some(w), Some(v)) => {
            let r = v as f32 / w;
            if r >= 10.0 {
                format!("{}", r.round() as i64)
            } else {
                format!("{r:.1}")
            }
        }
        _ => "--".into(),
    }
}

/// The widest the list may be from [`LEFT`] in a view `half` units from its middle to its
/// right edge, `edge` units in from which the HUD's bottom right pieces end
/// (`crate::hud::RIGHT_EDGE_IN` at the HUD's scale): its right edge on theirs [design,
/// #2933: step 10]. Both in the list's own units.
pub fn widest(half: f32, edge: f32) -> f32 {
    half - edge - LEFT
}

/// The scale at which a list `width` units wide at `size` fits a room `max_w` units wide at
/// `size`: the room (`widest`) grows as the scale shrinks, the list's width does not.
pub fn fitted_scale(max_w: f32, width: f32, size: f32) -> f32 {
    ((max_w + LEFT) * size / (width + LEFT)).max(0.1)
}

/// [design] Move tall cards up first, then shrink only the card if it still
/// cannot clear the HP panel. Return the top in the card's own scaled units.
fn card_vertical_fit(height: f32, requested: f32, hud_scale: f32) -> (f32, f32) {
    let top = -450.0;
    let bottom = 480.0 - (crate::hud::MARGIN_Y + crate::hud::HP_PANEL.y) * hud_scale - 16.0;
    let scale = requested.min((bottom - top) / height.max(1.0));
    let y = (-height * scale / 2.0).min(bottom - height * scale).max(top);
    (scale, y / scale)
}

/// The list laid out from its top left corner, measured by `fonts` (the drawn faces), at
/// most `max_w` wide: the names' room gives way (cut with "...") before the list passes it.
pub fn layout(spec: &Spec, fonts: &Fonts, max_w: f32) -> Laid {
    layout_on(spec, fonts, max_w, 0.0)
}

/// [`layout`] with the bars' edges on whole pixels `px` units wide (0: no snapping), so
/// rooms the same in units are the same on screen: the frame's sides and its bottom stand as
/// far from the selection's box [design, #2933: fifth look, the bottom line a pixel
/// closer than the left one, each edge rounded on its own].
pub fn layout_on(spec: &Spec, fonts: &Fonts, max_w: f32, px: f32) -> Laid {
    // A size in whole pixels (at least one), and a place on the nearest pixel.
    let snap = |v: f32| if px > 0.0 { (v / px).round().max(1.0) * px } else { v };
    let on_pixel = |v: f32| if px > 0.0 { (v / px).round() * px } else { v };
    // The box's width up to the next pixel, never down: rounded down, a name that just fits
    // was cut, its count with it [design, #2933: sixth look, "Sunset Sarsaparilla (..."].
    let wide = |v: f32| if px > 0.0 { (v / px - 1e-3).ceil() * px } else { v };
    let (frame, gap_y, half_gap, line_h, row_h, row_gap, rule_h, tick) = (snap(FRAME), snap(GAP_Y), snap(GAP_Y / 2.0), snap(LINE), snap(ROW_H), snap(ROW_GAP), snap(RULE), snap(TICK));
    let pad_x = frame + gap_y;
    let width = |w: Which, s: &str| ink_width(face(fonts, w), s);
    let c = spec.columns;
    let counted = !c.any();
    // Each row's words: the name (with its count where columns show), the count, the columns.
    let label = |r: &RowSpec| if !counted && r.count > 1 { format!("{} ({})", r.name, r.count) } else { r.name.clone() };
    let count = |r: &RowSpec| if counted && r.count > 1 { format!("({})", r.count) } else { String::new() };
    let mut cols: Vec<(&str, Vec<String>)> = Vec::new();
    if c.weight {
        cols.push((tr(WG), spec.rows.iter().map(|r| crate::reticle::weight_text(r.weight)).collect()));
    }
    if c.value {
        cols.push((tr(VAL), spec.rows.iter().map(|r| crate::reticle::value_text(r.value)).collect()));
    }
    if c.per_weight {
        cols.push((tr(PER_WG), spec.rows.iter().map(|r| per_weight_text(r.weight, r.value)).collect()));
    }
    if c.chance {
        cols.push((tr(CHANCE), spec.rows.iter().map(|r| r.chance.map_or_else(|| "--".into(), |p| format!("{p}%"))).collect()));
    }
    let col_w: Vec<f32> = cols.iter().map(|(h, cells)| cells.iter().map(|t| width(Which::Small, t)).fold(width(Which::Head, h), f32::max)).collect();
    let count_w = spec.rows.iter().map(|r| width(Which::Small, &count(r))).fold(0.0, f32::max);
    let item_w = if cols.is_empty() { 0.0 } else { width(Which::Head, tr(ITEM)) };
    let names = spec.rows.iter().map(|r| width(Which::Small, &label(r))).fold(width(Which::Small, tr(EMPTY)).max(item_w), f32::max);
    let x0 = pad_x + CELL;
    // The box is at least as wide as the keys' line with the words' room on both sides [design,
    // #2933: step 2 and third look].
    let prompts_w = spec.prompts.iter().map(|p| width(Which::Small, p)).sum::<f32>() + PROMPT_SPACE * spec.prompts.len().saturating_sub(1) as f32;
    // The name's face and its place's: the title's and the heads'; Sharp: both the heads', the
    // rows' size in bold ([`Fonts::with_name_as_rows`]).
    let (name_in, place_in) = if fonts.name_as_rows { (Which::Head, Which::Head) } else { (Which::Title, Which::Head) };
    let position_w = width(place_in, &spec.position);
    let title_w = width(name_in, &spec.title);
    let others = col_w.iter().map(|w| GAP + w).sum::<f32>() + if count_w > 0.0 { GAP + count_w } else { 0.0 };
    let wanted = (2.0 * x0 + names.max(NAME_MIN) + others).max(2.0 * x0 + prompts_w).max(2.0 * x0 + NAME_MIN.max(title_w) + GAP + position_w);
    let w = wide(wanted.min(max_w.max(2.0 * x0 + NAME_MIN + others).max(2.0 * x0 + prompts_w)));
    let x1 = w - x0;
    let mut pieces = Vec::new();
    let mut bars = Vec::new();
    let mut bands = Vec::new();
    let mut piece = |text: String, which: Which, x: f32, base: f32, ink: Ink| {
        let width = width(which, &text);
        pieces.push(Piece { text, which, x, base, width, ink });
    };
    let mut lines = Vec::new();
    let mut line = |top: f32| lines.push(Rect::new(0.0, top, w, top + LINE));
    // The heading: the name and its place in the rows ("1/4") on one line; the rule; the
    // columns' heads on a line of their own.
    let mut y = frame + half_gap;
    line(y);
    let title = crate::pause::fit_text(|t| width(name_in, t), &spec.title, x1 - x0 - GAP - position_w);
    piece(title, name_in, x0, centred(face(fonts, name_in), y), Ink::Hud);
    piece(spec.position.clone(), place_in, x1 - position_w, centred(face(fonts, place_in), y), Ink::Hud);
    y += line_h + half_gap;
    let rule = y;
    bars.push(Bar { rect: Rect::new(pad_x, rule, w - pad_x, rule + rule_h), ink: Ink::Dim });
    y += rule_h + half_gap;
    // The columns right-aligned at their ends, the last at the rows' right.
    let mut col_end = Vec::new();
    let mut end = x1;
    for cw in col_w.iter().rev() {
        col_end.push(end);
        end -= cw + GAP;
    }
    col_end.reverse();
    let count_end = end;
    if !cols.is_empty() {
        line(y);
        // The names' head where the names start [design, #2933: sixth look].
        piece(tr(ITEM).to_string(), Which::Head, x0, centred(&fonts.head, y), Ink::Head);
        for ((h, _), e) in cols.iter().zip(&col_end) {
            piece((*h).to_string(), Which::Head, e - width(Which::Head, h), centred(&fonts.head, y), Ink::Head);
        }
        y += line_h;
    }
    y += gap_y;
    // More rows above or below: a short bar in the room before or after them.
    let more = |y: f32| {
        let (x, t) = (on_pixel(w / 2.0 - 16.0), on_pixel(y - 1.5));
        Bar { rect: Rect::new(x, t, x + snap(32.0), t + snap(3.0)), ink: Ink::Dim }
    };
    if spec.more_up {
        bars.push(more(y - GAP_Y / 2.0));
    }
    let name_end = if count_w > 0.0 { count_end - count_w - GAP } else { count_end };
    for (i, r) in spec.rows.iter().enumerate() {
        let band = Rect::new(pad_x, y, w - pad_x, y + row_h);
        bands.push(band);
        line(y);
        if r.selected {
            bars.push(Bar { rect: band, ink: Ink::Fill });
            let edge = |rect: Rect| Bar { rect, ink: Ink::Row(true) };
            bars.push(edge(Rect::new(band.min.x, band.min.y, band.max.x, band.min.y + rule_h)));
            bars.push(edge(Rect::new(band.min.x, band.max.y - rule_h, band.max.x, band.max.y)));
            bars.push(edge(Rect::new(band.min.x, band.min.y, band.min.x + rule_h, band.max.y)));
            bars.push(edge(Rect::new(band.max.x - rule_h, band.min.y, band.max.x, band.max.y)));
        }
        let ink = Ink::Row(r.selected);
        // A name too long for its room gives way before its count, which always shows
        // [design, #2933: sixth look].
        let name = if !counted && r.count > 1 {
            let tail = format!(" ({})", r.count);
            let cut = crate::pause::fit_text(|t| width(Which::Small, &format!("{t}{tail}")), &r.name, name_end - x0);
            format!("{cut}{tail}")
        } else {
            crate::pause::fit_text(|t| width(Which::Small, t), &label(r), name_end - x0)
        };
        piece(name, Which::Small, x0, centred(&fonts.small, y), ink);
        let n = count(r);
        if !n.is_empty() {
            let nw = width(Which::Small, &n);
            piece(n, Which::Small, count_end - nw, centred(&fonts.small, y), ink);
        }
        for ((_, cells), e) in cols.iter().zip(&col_end) {
            let t = cells[i].clone();
            let tw = width(Which::Small, &t);
            piece(t, Which::Small, e - tw, centred(&fonts.small, y), ink);
        }
        y += row_h + row_gap;
    }
    if spec.rows.is_empty() {
        bands.push(Rect::new(pad_x, y, w - pad_x, y + row_h));
        line(y);
        piece(tr(EMPTY).into(), Which::Small, x0, centred(&fonts.small, y), Ink::Dim);
        y += row_h + row_gap;
    }
    y += gap_y - row_gap;
    if spec.more_down {
        bars.push(more(y - GAP_Y / 2.0));
    }
    let box_h = y + frame;
    // The frame: the backing, top and bottom lines with ticks down and up at their ends.
    let mut frame_bars = vec![
        Bar { rect: Rect::new(0.0, 0.0, w, box_h), ink: Ink::Backing },
        Bar { rect: Rect::new(0.0, 0.0, w, frame), ink: Ink::Frame },
        Bar { rect: Rect::new(0.0, box_h - frame, w, box_h), ink: Ink::Frame },
    ];
    for (x, y0) in [(0.0, 0.0), (w - frame, 0.0), (0.0, box_h - tick), (w - frame, box_h - tick)] {
        frame_bars.push(Bar { rect: Rect::new(x, y0, x + frame, y0 + tick), ink: Ink::Frame });
    }
    frame_bars.extend(bars);
    // The keys under the box, centred on it; the box at least as wide as they are with the
    // words' room before them on both sides [design, #2933: third look].
    let top = box_h + PROMPT_GAP;
    line(top);
    let mut x = (w - prompts_w) / 2.0;
    for (i, p) in spec.prompts.iter().enumerate() {
        let ink = if i == 0 || (i == 1 && spec.prompts.len() == 3) { Ink::Row(true) } else { Ink::Hud };
        piece(p.clone(), Which::Small, x, centred(&fonts.small, top), ink);
        x += width(Which::Small, p) + PROMPT_SPACE;
    }
    Laid { size: Vec2::new(w, top + LINE), box_h, pieces, bars: frame_bars, bands, rule, lines, icons: Vec::new(), vectors: Vec::new() }
}

/// Short category label for the Quick View header bar.
fn item_category_label(kind: Option<fnv_sim::forms::ItemKind>) -> &'static str {
    use fnv_sim::forms::ItemKind;
    match kind {
        Some(ItemKind::Weapon) => "WEAPON",
        Some(ItemKind::Armor) => "APPAREL",
        Some(ItemKind::Aid) => "AID",
        Some(ItemKind::Ammo) => "AMMO",
        Some(ItemKind::Key) => "KEY",
        Some(ItemKind::Book | ItemKind::Note) => "BOOK",
        _ => "MISC",
    }
}

/// Lay out the separate left-side Quick View card directly from Pip-Boy's
/// `crate::pipboy::items::tiles_in` (`Vec<Tile>`) using Quick Loot's open-border frame
/// [design]:
/// - `CardLayout::Header`: standalone world-item card with item name & category header
/// - `CardLayout::Compact`: compact Quick Loot companion (no duplicated item title)
/// - `CardLayout::EffectsOnly`: content-sized effects strip omitting duplicated name/WG/VAL
pub fn layout_item_card(card: &QuickViewCard, layout: CardLayout, fonts: &Fonts, max_w: f32, px: f32) -> Laid {
    const CARD_WIDTH: f32 = 440.0;
    const EFFECTS_MIN_W: f32 = 260.0;
    const EFFECTS_EXTRA_GAP: f32 = 24.0;
    const TITLE_VAL_GAP: f32 = 10.0;
    /// Exact Pip-Boy condition bar height (`pipboy::items::METER`: 20 units high).
    const CND_BAR_H: f32 = 20.0;
    /// Pip-Boy condition threshold arrows (`repair_meter_pips.dds`, 16 × 20, middle at 3.5/16).
    const CND_ARROWS_PATH: &str = "Interface\\Shared\\Arrow\\repair_meter_pips.dds";
    const CND_ARROWS_W: f32 = 16.0;
    const CND_ARROWS_MID: f32 = 3.5 / 16.0;
    /// Weapon skill badge size in HUD units (larger to fill the 40-unit row cleanly since the
    /// vanilla `weap_skill_icon_*.dds` textures carry internal transparent margins).
    const ICON_SIZE: f32 = 40.0;
    /// Vertical optical correction for the downward-biased inner box in `weap_skill_icon_*.dds`.
    const ICON_OPTICAL_Y_BIAS: f32 = 0.12;
    const MAX_VALUE_LINES: usize = 4;

    let snap = |v: f32| if px > 0.0 { (v / px).round().max(1.0) * px } else { v };
    let on_pixel = |v: f32| if px > 0.0 { (v / px).round() * px } else { v };
    let wide = |v: f32| if px > 0.0 { (v / px - 1e-3).ceil() * px } else { v };
    let (frame, gap_y, half_gap, line_h, rule_h, tick) = (snap(FRAME), snap(GAP_Y), snap(GAP_Y / 2.0), snap(LINE), snap(RULE), snap(TICK));
    let pad_x = frame + gap_y;
    let width = |w: Which, s: &str| ink_width(face(fonts, w), s);
    let small_font = &face(fonts, Which::Small).font;
    let show_header = layout == CardLayout::Header;
    let is_weapon = card.category == "WEAPON"
        || card.info.dps.is_some()
        || card.info.strength.is_some()
        || matches!(&card.info.first, Some((crate::pipboy::items::FirstStat::Damage, _, _)));

    let base_w = wide(CARD_WIDTH.min(max_w).max(280.0f32.min(max_w)));
    let base_inner_w = (base_w - 2.0 * pad_x).max(120.0);
    let tiles_size = Vec2::new((base_inner_w - 20.0).max(90.0), 3.0 * line_h);
    let mut tiles = crate::pipboy::items::tiles_in(&card.info, tiles_size);
    if layout == CardLayout::EffectsOnly {
        // Select effects tiles structurally: `tiles_in` always appends them last.
        let keep = effect_tile_count(&card.info);
        let drop_n = tiles.len().saturating_sub(keep);
        tiles.drain(..drop_n);
    }
    if tiles.is_empty() && (layout == CardLayout::EffectsOnly || card.info.skill_req.is_none()) {
        return Laid { size: Vec2::ZERO, box_h: 0.0, pieces: Vec::new(), bars: Vec::new(), bands: Vec::new(), rule: -rule_h, lines: Vec::new(), icons: Vec::new(), vectors: Vec::new() };
    }

    let w = if layout == CardLayout::EffectsOnly {
        let natural = tiles
            .iter()
            .map(|t| {
                let title_w = if t.title.is_empty() {
                    0.0
                } else {
                    width(Which::Head, &t.title) + TITLE_VAL_GAP + EFFECTS_EXTRA_GAP
                };
                let val_w = width(Which::Small, t.value.trim());
                2.0 * (pad_x + CELL) + title_w + val_w
            })
            .fold(0.0f32, f32::max);
        wide(natural.clamp(EFFECTS_MIN_W.min(max_w), CARD_WIDTH.min(max_w)))
    } else {
        base_w
    };
    let inner_w = (w - 2.0 * pad_x).max(120.0);

    // Group `tiles_in` tiles into rows by `rect.min.y` while keeping each tile's exact
    // 3-column grid span (`1`, `2`, or `3` columns).
    struct Cell {
        span: u8,
        title: String,
        value: String,
        meter: Option<f32>,
        icon: Option<String>,
    }
    let col_unit = (tiles_size.x / 3.0).max(1.0);
    tiles.sort_by(|a, b| a.rect.min.y.total_cmp(&b.rect.min.y).then_with(|| a.rect.min.x.total_cmp(&b.rect.min.x)));
    let mut rows_by_y: Vec<(f32, Vec<Cell>)> = Vec::new();
    for t in tiles {
        let span = ((t.rect.width() + 10.0) / (col_unit + 10.0)).round().clamp(1.0, 3.0) as u8;
        let cell = Cell { span, title: t.title, value: t.value, meter: t.meter, icon: None };
        if let Some((_, row)) = rows_by_y.last_mut().filter(|(ry, _)| (t.rect.min.y - *ry).abs() <= 1.0) {
            row.push(cell);
        } else {
            rows_by_y.push((t.rect.min.y, vec![cell]));
        }
    }

    // Inject weapon skill badge + requirement (`info.badge` / `info.skill_req`) into Pip-Boy's
    // top row (`y = -line_h`), matching the Pip-Boy's badge-left / STR-right top row (or
    // DPS | badge | STR in Container detail mode).
    if layout != CardLayout::EffectsOnly {
        if let Some(req) = card.info.skill_req {
            let skill_cell = Cell {
                span: 1,
                title: if card.info.badge.is_some() { String::new() } else { "SKILL".into() },
                value: req.to_string(),
                meter: None,
                icon: card.info.badge.clone(),
            };
            let top_y = -line_h;
            if let Some((_, row)) = rows_by_y.iter_mut().find(|(ry, _)| (*ry - top_y).abs() <= 1.0) {
                // Insert before STR (or at the start if only STR is present, after DPS if DPS is present).
                let pos = usize::from(row.len() >= 2 || row.first().is_some_and(|c| c.title.eq_ignore_ascii_case("DPS")));
                row.insert(pos, skill_cell);
            } else {
                rows_by_y.insert(0, (top_y, vec![skill_cell]));
            }
        }
    }

    let mut pieces = Vec::new();
    let mut bars = Vec::new();
    let mut lines = Vec::new();
    let mut icons = Vec::new();
    let mut piece = |text: String, which: Which, x: f32, base: f32, ink: Ink| {
        let width = width(which, &text);
        pieces.push(Piece { text, which, x, base, width, ink });
    };
    let mut line = |top: f32| lines.push(Rect::new(0.0, top, w, top + LINE));

    let mut y = frame + half_gap * 0.5;
    let mut rule = -rule_h;

    // Standalone world-item header: item name (crime-tinted on stolen items) + subtler category + rule.
    if show_header && !card.name.is_empty() {
        let name_in = if fonts.name_as_rows { Which::Head } else { Which::Title };
        let cat_w = width(Which::Head, card.category);
        let x0 = pad_x + CELL;
        let x1 = w - x0;
        line(y);
        let fit_name = crate::pause::fit_text(|s| width(name_in, s), &card.name, (x1 - x0 - GAP - cat_w).max(20.0));
        piece(fit_name, name_in, x0, centred(face(fonts, name_in), y), Ink::CrimeTitle);
        piece(card.category.to_string(), Which::Head, x1 - cat_w, centred(&fonts.head, y), Ink::Dim);
        y += line_h + half_gap * 0.35;
        rule = y;
        bars.push(Bar { rect: Rect::new(pad_x, y, w - pad_x, y + rule_h), ink: Ink::Frame });
        y += rule_h;
    }

    // Packed gap-free Pip-Boy rows aligned to the 3-column grid.
    let single_col_w = (inner_w / 3.0).max(20.0);
    for (ri, (_, row)) in rows_by_y.into_iter().enumerate() {
        if ri > 0 {
            bars.push(Bar { rect: Rect::new(pad_x, y, w - pad_x, y + rule_h), ink: Ink::Dim });
            y += rule_h;
        }
        let total_span: u8 = row.iter().map(|c| c.span).sum::<u8>().max(1);
        let mut row_lines = 1usize;
        let n = row.len();
        let usable_w = inner_w.max(60.0);
        let mut cell_x = pad_x;
        let mut dividers = Vec::new();

        for (ci, c) in row.into_iter().enumerate() {
            // Keep lone 1-column tiles (e.g. CND on melee/clothing without ammo/class text)
            // capped to a single grid column instead of stretching across the whole card.
            let cw = if c.span == 1 && (n == 1 || (total_span == 3 && ci + 1 < n)) {
                single_col_w
            } else if ci + 1 == n {
                (pad_x + inner_w - cell_x).max(20.0)
            } else {
                usable_w * (c.span as f32 / total_span as f32)
            };
            let cx0 = cell_x;
            let cx1 = cx0 + cw;
            if ci > 0 {
                dividers.push(on_pixel(cx0));
            }
            let tx0 = cx0 + CELL;
            let tx1 = (cx1 - CELL).max(tx0);

            let mut content_x0 = tx0;
            let has_icon = c.icon.is_some();
            let trimmed = c.value.trim();
            if let Some(icon_path) = c.icon {
                let iy = on_pixel(y + (line_h - ICON_SIZE) / 2.0 - ICON_SIZE * ICON_OPTICAL_Y_BIAS);
                icons.push((icon_path, Rect::new(on_pixel(tx0), iy, on_pixel(tx0) + ICON_SIZE, iy + ICON_SIZE), true));
                content_x0 = tx0 + ICON_SIZE + 6.0;
            } else if !c.title.is_empty() {
                line(y);
                let cell_w = (tx1 - tx0).max(0.0);
                let which = if trimmed.is_empty() && c.meter.is_none() { Which::Small } else { Which::Head };
                let title_gap = if !trimmed.is_empty()
                    && width(which, &c.title) + TITLE_VAL_GAP + width(Which::Small, trimmed) > cell_w + 0.5
                {
                    4.0
                } else {
                    TITLE_VAL_GAP
                };
                let fit_title = if trimmed.is_empty() && c.meter.is_none() {
                    crate::pause::fit_text(|s| width(Which::Small, s), &c.title, cell_w)
                } else if !trimmed.is_empty() {
                    // Reserve room for the value in tight 1-column cells so a long label
                    // never squeezes out or overlaps the value.
                    let min_val_room = width(Which::Small, trimmed).min(cell_w * 0.5);
                    let max_title_w = (cell_w - title_gap - min_val_room).max(0.0);
                    if width(which, &c.title) > max_title_w + 0.5 {
                        crate::pause::fit_text(|s| width(which, s), &c.title, max_title_w)
                    } else {
                        c.title.clone()
                    }
                } else {
                    c.title.clone()
                };
                if !fit_title.is_empty() {
                    piece(fit_title.clone(), which, tx0, centred(face(fonts, which), y), Ink::Hud);
                    content_x0 = tx0 + width(which, &fit_title) + title_gap;
                }
            }

            if let Some(fill) = c.meter {
                let bx = on_pixel(content_x0);
                let bw = snap((tx1 - bx).max(24.0));
                let bh = snap(CND_BAR_H);
                let text_mid = centred(&fonts.small, y) - cap(&fonts.small) / 2.0;
                let by = on_pixel(text_mid - bh / 2.0);
                bars.push(Bar { rect: Rect::new(bx, by, bx + bw, by + bh), ink: Ink::Dim });
                let fw = bw * fill.clamp(0.0, 1.0);
                if fw > 0.5 {
                    bars.push(Bar { rect: Rect::new(bx, by, bx + fw, by + bh), ink: Ink::Hud });
                }
                // Pip-Boy CND threshold arrows (`repair_meter_pips.dds`, 75% weapon / 50% armour).
                let threshold = if is_weapon { 0.75 } else { 0.50 };
                let ax = on_pixel(bx + bw * threshold - CND_ARROWS_W * CND_ARROWS_MID);
                icons.push((CND_ARROWS_PATH.into(), Rect::new(ax, by, ax + CND_ARROWS_W, by + bh), false));
            } else if !trimmed.is_empty() {
                let avail_v = (tx1 - content_x0).max(0.0);
                if width(Which::Small, trimmed) <= avail_v + 0.5 {
                    if c.title.is_empty() {
                        line(y);
                    }
                    let vw = width(Which::Small, trimmed);
                    let vx = if c.title.is_empty() && !has_icon { content_x0 } else { (tx1 - vw).max(content_x0) };
                    piece(trimmed.to_string(), Which::Small, vx, centred(&fonts.small, y), Ink::Hud);
                } else {
                    let wrapped = small_font.lines(trimmed, Some(avail_v));
                    if wrapped.is_empty() {
                        // Single unbreakable token wider than `avail_v`: clip gracefully inside
                        // the cell instead of dropping the value silently.
                        if c.title.is_empty() {
                            line(y);
                        }
                        let fit = crate::pause::fit_text(|s| width(Which::Small, s), trimmed, avail_v);
                        if !fit.is_empty() {
                            let vw = width(Which::Small, &fit);
                            let vx = if c.title.is_empty() && !has_icon { content_x0 } else { (tx1 - vw).max(content_x0) };
                            piece(fit, Which::Small, vx, centred(&fonts.small, y), Ink::Hud);
                        }
                    } else {
                        let truncated = wrapped.len() > MAX_VALUE_LINES;
                        let used = wrapped.len().clamp(1, MAX_VALUE_LINES);
                        row_lines = row_lines.max(used);
                        for (li, raw_line) in wrapped.into_iter().take(MAX_VALUE_LINES).enumerate() {
                            let ly = y + li as f32 * line_h;
                            if li > 0 || c.title.is_empty() {
                                line(ly);
                            }
                            let mut text = raw_line.text_spaced(small_font);
                            if truncated && li + 1 == MAX_VALUE_LINES {
                                text = crate::pause::fit_text(|s| width(Which::Small, &format!("{s}...")), &text, avail_v);
                                text.push_str("...");
                            } else {
                                text = crate::pause::fit_text(|s| width(Which::Small, s), &text, avail_v);
                            }
                            piece(text, Which::Small, content_x0, centred(&fonts.small, ly), Ink::Hud);
                        }
                    }
                }
            }
            cell_x = cx1;
        }

        let row_h = row_lines as f32 * line_h;
        for dx in dividers {
            bars.push(Bar { rect: Rect::new(dx, y + 4.0, dx + rule_h, y + row_h - 4.0), ink: Ink::Dim });
        }
        y += row_h;
    }

    y += half_gap * 0.5;
    let box_h = y + frame;
    // Quick Loot's open-border frame: dark backing + top & bottom bars + 4 corner ticks.
    let mut frame_bars = vec![
        Bar { rect: Rect::new(0.0, 0.0, w, box_h), ink: Ink::CardBacking },
        Bar { rect: Rect::new(0.0, 0.0, w, frame), ink: Ink::Frame },
        Bar { rect: Rect::new(0.0, box_h - frame, w, box_h), ink: Ink::Frame },
    ];
    for (x, y0) in [(0.0, 0.0), (w - frame, 0.0), (0.0, box_h - tick), (w - frame, box_h - tick)] {
        frame_bars.push(Bar { rect: Rect::new(x, y0, x + frame, y0 + tick), ink: Ink::Frame });
    }
    frame_bars.extend(bars);
    Laid { size: Vec2::new(w, box_h), box_h, pieces, bars: frame_bars, bands: Vec::new(), rule, lines, icons, vectors: Vec::new() }
}

/// A text's box: from the top of its capitals to a little under its baseline.
pub fn text_box(p: &Piece, fonts: &Fonts) -> Rect {
    let c = cap(face(fonts, p.which));
    Rect::new(p.x, p.base - c, p.x + p.width, p.base + c * 0.3)
}

/// What overlaps in a laid-out list, as words for the log: two texts whose boxes meet, a
/// text outside the box or across the rule, a row's text off its row [design, #2933:
/// "no elements should overlap"].
pub fn overlaps(l: &Laid, fonts: &Fonts) -> Vec<String> {
    let mut out = Vec::new();
    let boxes: Vec<Rect> = l.pieces.iter().map(|p| text_box(p, fonts)).collect();
    for i in 0..boxes.len() {
        for j in i + 1..boxes.len() {
            let (a, b) = (boxes[i], boxes[j]);
            if a.width() > 0.0 && b.width() > 0.0 && !a.intersect(b).is_empty() {
                out.push(format!("\"{}\" and \"{}\"", l.pieces[i].text, l.pieces[j].text));
            }
        }
        let p = &l.pieces[i];
        let b = boxes[i];
        let inside = if p.base < l.box_h { Rect::new(PAD_X, FRAME, l.size.x - PAD_X, l.box_h - FRAME) } else { Rect::new(0.0, l.box_h, l.size.x, l.size.y) };
        if b.width() > 0.0 && (b.min.x < inside.min.x - 0.01 || b.max.x > inside.max.x + 0.01 || b.min.y < inside.min.y - 0.01 || b.max.y > inside.max.y + 0.01) {
            out.push(format!("\"{}\" outside the list", p.text));
        }
        if p.base < l.box_h && b.min.y < l.rule + RULE && b.max.y > l.rule {
            out.push(format!("\"{}\" across the rule", p.text));
        }
        if matches!(p.ink, Ink::Row(_)) && p.base < l.box_h && !l.bands.iter().any(|band| p.base > band.min.y && p.base < band.max.y) {
            out.push(format!("\"{}\" off its row", p.text));
        }
    }
    out
}

// ---- following the target ---------------------------------------------------------------

/// How often the rows are read again while the list stays on one target (a script or a
/// companion may change what it holds), seconds [design].
const REREAD: f32 = 0.5;

/// The list's kind for an activation `action`, before the target's own checks.
fn kind_of(action: &Action, container: bool) -> Option<Kind> {
    match action {
        Action::Search => Some(Kind::Body),
        Action::Open if container => Some(Kind::Container),
        Action::Steal => Some(Kind::Pocket),
        _ => None,
    }
}

/// The list's kind for target `t`, or none; `container`: its base is a container.
fn wanted(t: &crate::activate::Targeted, container: bool, g: &mut fnv_game::Game) -> Option<Kind> {
    let kind = kind_of(&t.action, container)?;
    // Empty containers and bodies fall back to the native crosshair prompt (`E) Search [Empty]`),
    // so Activate still opens empty containers natively without an empty Quick Loot box [design].
    if t.empty {
        return None;
    }
    let id = FormId(t.form_id);
    // A pocket follows what E does while sneaking: `activate::activate` opens the pickpocket
    // menu for `Action::Steal` before `script::activate_by_hand`, asking only
    // `pickpocket_refusal`, so an OnActivate block on a living actor does not stop it (#6530)
    // [design: matches our E; whether the original runs OnActivate first is
    // hypothesis, observer check 6530-pickpocket-onactivate].
    if kind == Kind::Pocket {
        return g.pickpocket_refusal(id).is_none().then_some(kind);
    }
    // The game's own activation decides the rest (module notes): a refused or parent-only
    // reference, or one whose OnActivate block replaces or may block the default action
    // (`script.rs` `activate_by_hand`).
    if !by_hand_default(id, g) {
        return None;
    }
    Some(kind)
}

/// Whether activating `id` by hand comes to the default action: not refused, not
/// parent-only, and its script has no OnActivate block or one that passes the activation
/// on whatever happens (`Compiled::on_activate_passes_on`, #9700: Primm's residents). A
/// block that may end without its `Activate` (a locked trunk's refusal, a message in the
/// search's place) keeps its prompt and E.
fn by_hand_default(id: FormId, g: &fnv_game::Game) -> bool {
    if g.activation_refused(id) || g.parent_activate_only(id) {
        return false;
    }
    // A script that waits for the container's lid (`IsAnimPlaying`, #5795) is left to the
    // menu, which plays the lid's Open first (`crate::container_anim`).
    !g.ref_script(id).and_then(|s| g.data.script(s)).is_some_and(|u| (u.has_block(event::ON_ACTIVATE) && !u.on_activate_passes_on()) || u.calls_is_anim_playing())
}

/// Whether `id`'s script has an OnActivate block: on a target [`by_hand_default`] let
/// through, one that passes the activation on, to be run by the first take (#9700).
fn on_activate_block(id: FormId, g: &fnv_game::Game) -> bool {
    g.ref_script(id).and_then(|s| g.data.script(s)).is_some_and(|u| u.has_block(event::ON_ACTIVATE))
}

fn open(t: &crate::activate::Targeted, kind: Kind, sim: &mut SimState, rt: &mut crate::script::Runtime) -> Option<Shown> {
    let id = FormId(t.form_id);
    let holder = match kind {
        Kind::Body => rt.game.ash_pile_source(id).unwrap_or(id),
        _ => id,
    };
    let opened = match kind {
        Kind::Pocket => {
            let (rules, (thief, target), worn, overhaul) = crate::script::with_world(rt, sim, |rt| (rt.game.pickpocket_settings(), rt.game.pickpocket_skills(id), rt.game.pickpocket_worn(id), rt.game.pickpocket_overhaul(id)));
            MenuModel::open_container(&mut sim.world, id).and_then(|mut m| {
                let mut steal = crate::menu::model::Steal::new(id, rules, thief, target, crate::menu::model::steal_seed_now(id));
                steal.worn = worn;
                steal.overhaul = overhaul;
                m.steal = Some(steal);
                m.refresh(&mut sim.world)?;
                Ok(m)
            })
        }
        _ => MenuModel::open_container(&mut sim.world, holder),
    };
    // Read with the world attached, as `wanted` was (`script::with_world`).
    let block = kind != Kind::Pocket && crate::script::with_world(rt, sim, |rt| on_activate_block(id, &rt.game));
    match opened {
        Ok(model) => Some(Shown { target: t.form_id, holder, kind, crime: t.crime, title: t.name.clone(), model, since_read: 0.0, block, selected_card: None, quick_use_verb: None }),
        Err(e) => {
            warn!("quick loot: 0x{:08X} {}: cannot be listed: {e}", t.form_id, t.name);
            None
        }
    }
}

/// A take from a container or a body notifies the extender's `OnActivate` handlers without
/// firing `ShowOff:OnPreActivate` [design, #9036; `fnv_game::Game::quick_loot_activation`]:
/// T still uses the cancellable opening path. Mod hook choices remain a hypothesis.
/// `false`: activation on the target is refused.
/// A pocket's take sends none, as E's pickpocket menu sends none (`activate::activate` opens
/// it before any script runs).
///
/// `block`: the target's OnActivate block, which passes the activation on, has yet to run
/// for this showing of the list (#9700). This take is then E's whole activation without
/// the menu: the same events, then the block and what it does, its own `Activate` opening
/// nothing (`crate::script::Runtime::quick_loot_block`); `false` as well when the block
/// did not come to the search after all. Once per showing, not per take [design, #9700:
/// one search with E runs the block once however many items are then taken; a block that
/// counts or shows a message would do so for every item otherwise].
fn take_allowed(kind: Kind, target: u32, block: bool, sim: &mut SimState, rt: Option<&mut crate::script::Runtime>) -> bool {
    // Do not spend the list's one OnActivate before private stock is ready.
    if kind == Kind::Container && sim.world.guest_loot_pending(FormId(target)) {
        return false;
    }
    match rt {
        Some(rt) if kind != Kind::Pocket && block => crate::script::with_world(rt, sim, |rt| rt.quick_loot_block(FormId(target))),
        Some(rt) if kind != Kind::Pocket => crate::script::with_world(rt, sim, |rt| rt.game.quick_loot_activation(FormId(target))),
        _ => true,
    }
}

/// Hotkeys toggle worn apparel off. Quick Use must only equip it.
fn row_quick_use(id: FormId, sim: &mut SimState) -> Option<&'static str> {
    let item = sim.forms.item(id)?;
    let verb = crate::activate::quick_use_verb(&item)?;
    if item.kind == fnv_sim::forms::ItemKind::Armor
        && sim.world.inventory_mut(FormId::PLAYER_REF).is_ok_and(|inv| inv.is_equipped(id))
    {
        return None;
    }
    Some(verb)
}

type Overlays<'w> = (
    Option<Res<'w, crate::weapon_wheel::WeaponWheel>>,
    Option<Res<'w, crate::vats_mode::VatsMode>>,
    Option<Res<'w, crate::creator::CreatorMenu>>,
    Option<Res<'w, crate::player::ViewDriven>>,
    Option<Res<'w, crate::camera_hooks::KillCamState>>,
    Option<Res<'w, crate::control::ControlLocks>>,
    Option<Res<'w, crate::hud::HudHidden>>,
    Option<Res<'w, crate::free_cam::MenusHidden>>,
);

type Out<'w> = (
    MessageWriter<'w, crate::crime::ItemsTaken>,
    MessageWriter<'w, crate::pickpocket::Pickpocketed>,
    MessageWriter<'w, RefChanged>,
    MessageWriter<'w, crate::ui_sounds::UiSound>,
    Option<MessageWriter<'w, crate::ItemUsed>>,
);

type CardReads<'w, 's> = (
    Option<Res<'w, crate::combat::Combat>>,
    Option<Res<'w, crate::PlayWorld>>,
    Local<'s, Option<crate::pipboy::stats::read::Forms>>,
);

fn world_item_row(world: &fnv_sim::World<'_>, ref_id: FormId, name: &str) -> Option<Row> {
    let (base, count, cond, mods) = if let Some(s) = world.peek(ref_id) {
        (s.base, s.count.max(1), s.extra.condition_or_whole(), s.extra.mods)
    } else {
        let p = world.placed.get(ref_id)?;
        (p.base, world.forms.placed_count(p.base, p.count).max(1), p.health.unwrap_or(1.0), 0)
    };
    let it = world.forms.item(base);
    let kind = it.as_ref().map(|i| i.kind);
    let at = matches!(kind, Some(fnv_sim::forms::ItemKind::Weapon | fnv_sim::forms::ItemKind::Armor)).then_some(cond);
    Some(Row {
        item: base,
        at,
        name: name.to_string(),
        count,
        weight: it.as_ref().and_then(|i| i.weight),
        value: it.as_ref().and_then(|i| i.worth()),
        kind,
        equipped: false,
        quest: world.is_quest_item(base),
        condition: at,
        icon: world.item_icon(base),
        price: None,
        bartered: false,
        loaded: false,
        dim: false,
        mods,
        mods_value: world.forms.mods_value(base, mods),
        folder: None,
        reference: Some(ref_id),
        live: false,
        source: None,
        ysi: None,
    })
}

fn update_selected_info(
    s: &mut Shown,
    combat: Option<&crate::combat::Combat>,
    sim: &mut SimState,
    forms: Option<&mut crate::pipboy::stats::read::Forms>,
    script: Option<&mut crate::script::ScriptState>,
) {
    if !ITEM_CARD.load(Ordering::Relaxed) || !quick_view_on_quick_loot() {
        s.selected_card = None;
        return;
    }
    let Some(row) = s.rows().get(s.selected()).cloned() else {
        s.selected_card = None;
        return;
    };
    let ql_shows_wg_val = WEIGHT.load(Ordering::Relaxed) && VALUE.load(Ordering::Relaxed);
    let mut forms = forms;
    let mut script = script;
    let info = crate::pipboy::items::info_of(&row, combat, sim, forms.as_deref_mut(), script.as_deref_mut());
    let model = crate::quick_view::build_quick_view(&row, false, ql_shows_wg_val, combat, sim, forms, script);
    s.selected_card = Some(QuickViewCard { item: row.item, kind: row.kind, name: row.name.clone(), category: item_category_label(row.kind), info, model });
}

/// Whether a scripted HUD quick-loot mod is actively showing its own overlay [design].
///
/// Checks Just Assorted Mods' Just Loot Menu (`JustAssortedMods.esp` /
/// `menus/prefabs/JLM/JLM.xml`, injected into `HUDMainMenu/JLM`; no DLL/source consulted):
/// returns `true` when `HUDMainMenu/JLM/_JLMVisible > 0`, or when `Control::Rest` is
/// script-blocked (`DisableKey`) while `HUDMainMenu/JLM/_JLMExists > 0` (closing the
/// one-frame window between `JLMCrosshairEventHandler` calling `DisableKey` and
/// `JLMMainLoopEventHandler` setting `_JLMVisible = 1`, while keeping NVForever Quick Loot
/// working normally whenever JLM is absent or disabled in MCM).
pub(crate) fn mod_quick_loot_active(ui: &fnv_ui::Ui, rest_blocked: bool) -> bool {
    if ui.get_float("HUDMainMenu/JLM/_JLMVisible").is_some_and(|v| v > 0.0) {
        return true;
    }
    rest_blocked && ui.get_float("HUDMainMenu/JLM/_JLMExists").is_some_and(|v| v > 0.0)
}

/// What a key pressed while the list shows does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    /// A take through the list (`Command::Stack` or `Command::TakeAll`).
    Take(Command),
    /// The full container or pickpocket menu, activated as Activate would ([`FULL`]).
    Full,
}

/// What the keys pressed this frame do with the list on a `kind` holding nothing (`empty`)
/// or something. Activate takes the selected stack; on an empty list it opens the full
/// menu instead, as Activate does without Quick Loot, so an empty dresser does not look
/// like one that cannot be opened [design, #9163]. Ready Item takes everything (not from
/// a pocket, and nothing on an empty list); Wait opens the full menu [design, #2933].
fn press(activate: bool, ready_item: bool, rest: bool, kind: Kind, empty: bool) -> Option<Press> {
    if activate {
        Some(if empty { Press::Full } else { Press::Take(Command::Stack) })
    } else if ready_item && kind != Kind::Pocket {
        (!empty).then_some(Press::Take(Command::TakeAll))
    } else {
        rest.then_some(Press::Full)
    }
}

/// Drops `empty_on` when the crosshair leaves the target or when a container/body
/// reports items again (`!t.empty`, refreshed every frame by `activate::holds_nothing`).
/// Pockets do not set `t.empty`, so they keep `empty_on` until the crosshair moves or
/// `leave_play` clears it.
fn clear_stale_empty_on(empty_on: &mut Option<u32>, t: Option<&crate::activate::Targeted>) {
    if let Some(id) = *empty_on {
        let still_empty = t.is_some_and(|t| t.form_id == id && (t.empty || matches!(t.action, Action::Steal)));
        if !still_empty {
            *empty_on = None;
        }
    }
}

/// Follows the target, reads the keys: in `PlaySet::Activation`, after the target is found
/// and before `crate::activate::activate` reads Activate.
#[allow(clippy::too_many_arguments)]
pub(crate) fn follow(
    input: crate::bindings::ControlInput,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    target: Res<Target>,
    mut ql: ResMut<QuickLoot>,
    mut sim: ResMut<SimState>,
    script: Option<ResMut<crate::script::ScriptState>>,
    (combat, play, mut forms): CardReads,
    (wheel, vats, creator, driven, kill_cam, locks, hud_hidden, menus_hidden): Overlays,
    (mut taken, mut stolen, mut changed, mut sounds, mut used): Out,
) {
    if ITEM_CARD.load(Ordering::Relaxed) && forms.is_none() {
        *forms = play.as_ref().map(|p| crate::pipboy::stats::read::Forms::new(p.lo, p.schema));
    }
    let mut script = script;
    let rest_binding = input.bindings.get(Control::Rest);
    let rest_blocked = input.blocked.as_deref().is_some_and(|b| {
        rest_binding.key.is_some_and(|k| b.keys.contains(&k))
            || rest_binding.mouse.is_some_and(|m| b.mouse.contains(&m))
    });
    let mod_loot = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .is_some_and(|rt| mod_quick_loot_active(&rt.game.ui_tree, rest_blocked));
    let busy_overlay = wheel.is_some_and(|w| w.holds_input())
        || vats.is_some_and(|v| v.holds_input() || v.selected().is_some() || v.playing_back())
        || creator.is_some_and(|c| c.is_open())
        || driven.is_some_and(|d| d.0)
        || kill_cam.is_some_and(|k| k.active())
        || locks.is_some_and(|l| l.rollover || l.movement)
        // Not drawn, so not holding the keys either (module notes).
        || hud_hidden.is_some_and(|h| h.hides_a_part())
        || menus_hidden.is_some_and(|h| h.0);
    let busy = busy_overlay || mod_loot;
    let t = target.0.as_ref().filter(|_| ON.load(Ordering::Relaxed) && !busy);
    if ql.closed_on.is_some() && t.map(|t| t.form_id) != ql.closed_on {
        ql.closed_on = None;
    }
    clear_stale_empty_on(&mut ql.empty_on, t);
    let t = t.filter(|t| Some(t.form_id) != ql.closed_on && Some(t.form_id) != ql.empty_on);
    // The list on the target: kept while it stays what it was, opened anew on another or when
    // the same reference's action changed (a pocket whose owner stood up, died or was
    // spotted; a knocked-out body that woke) or its theft did.
    let same = matches!((t, ql.shown.as_ref()), (Some(t), Some(s)) if s.target == t.form_id && s.crime == t.crime && kind_of(&t.action, s.kind == Kind::Container) == Some(s.kind));
    if !same {
        let container = t.is_some_and(|t| sim.base_of(t.form_id).and_then(|b| sim.forms.get(b)).is_some_and(|b| matches!(b.data, BaseData::Container(_))));
        let opened = match (t, script.as_mut().and_then(|s| s.rt.as_mut())) {
            (Some(t), Some(rt)) => crate::script::with_world(rt, &mut sim, |rt| wanted(t, container, &mut rt.game)).and_then(|kind| open(t, kind, &mut sim, rt)),
            _ => None,
        };
        let mut opened = match opened {
            Some(s) if s.rows().is_empty() => {
                ql.empty_on = Some(s.target);
                None
            }
            other => other,
        };
        if let Some(s) = opened.as_mut() {
            update_selected_info(s, combat.as_deref(), &mut sim, forms.as_mut(), script.as_deref_mut());
            info!("quick loot: shown on 0x{:08X} \"{}\" ({:?}{}, {} rows)", s.target, s.title, s.kind, if s.crime { ", theft" } else { "" }, s.rows().len());
        } else if let Some(s) = &ql.shown {
            info!("quick loot: hidden (was on 0x{:08X} \"{}\")", s.target, s.title);
        }
        ql.shown = opened;
    }
    let shown_now = ql.shown.is_some();
    HOLDS.store(shown_now, Ordering::Relaxed);
    if !shown_now {
        FULL.store(false, Ordering::Relaxed);
    }
    // Quick View mode: I for Inspect, else Hover [design].
    // Holding Shift only switches the Quick Loot / world prompt to Use/Equip, never Quick View.
    ql.view_mode = if input.keys.pressed(KeyCode::KeyI) {
        crate::quick_view::ViewMode::Inspect
    } else {
        crate::quick_view::ViewMode::Hover
    };
    // Quick View for loose 3D world items is independent of Quick Loot and JLM suppression.
    let world_t = target.0.as_ref().filter(|_| !busy_overlay);
    if shown_now || !ITEM_CARD.load(Ordering::Relaxed) || !quick_view_on_world() {
        ql.world_card = None;
        ql.world_card_checked = None;
    } else if let Some(t) = world_t.filter(|t| matches!(t.action, Action::Take { .. })) {
        // Include equipped gear + carried weight in cache key so hotkey weapon swaps / chems refresh live.
        let mut sig = (sim.world.carried_weight(FormId::PLAYER_REF).unwrap_or(0.0) * 10.0).round() as u64;
        if let Some(worn) = sim.world.equipment(FormId::PLAYER_REF) {
            for e in worn {
                sig = sig.rotate_left(7) ^ (e.0 as u64);
            }
        }
        let key = (t.form_id, t.crime, sig);
        if ql.world_card_checked != Some(key) {
            let card = world_item_row(&sim.world, FormId(t.form_id), &t.name).map(|row| {
                let info = crate::pipboy::items::info_of(&row, combat.as_deref(), &mut sim, forms.as_mut(), script.as_deref_mut());
                let model = crate::quick_view::build_quick_view(&row, true, false, combat.as_deref(), &mut sim, forms.as_mut(), script.as_deref_mut());
                QuickViewCard { item: row.item, kind: row.kind, name: row.name, category: item_category_label(row.kind), info, model }
            });
            ql.world_card = card.map(|card| WorldCard { crime: t.crime, card });
            if forms.is_some() && script.as_ref().and_then(|s| s.rt.as_ref()).is_some() {
                ql.world_card_checked = Some(key);
            }
        }
    } else {
        ql.world_card = None;
        ql.world_card_checked = None;
    }
    let Some(s) = ql.shown.as_mut() else { return };
    // The frame a list opens, its keys are not read: the systems that read them before
    // `PlaySet::Activation` (Ready Item, the wheel) saw no list and may have used them.
    if !same {
        return;
    }
    let want_ql_card = ITEM_CARD.load(Ordering::Relaxed) && quick_view_on_quick_loot();
    let mut info_dirty = want_ql_card != s.selected_card.is_some() && !s.rows().is_empty();
    s.since_read += time.delta_secs();
    if s.since_read >= REREAD {
        s.since_read = 0.0;
        if let Err(e) = s.model.refresh(&mut sim.world) {
            warn!("quick loot: 0x{:08X} cannot be listed again: {e}", s.target);
        }
        if s.rows().is_empty() {
            info!("quick loot: 0x{:08X} \"{}\" became empty: hidden", s.target, s.title);
            ql.empty_on = Some(s.target);
            ql.shown = None;
            HOLDS.store(false, Ordering::Relaxed);
            return;
        }
        info_dirty = true;
    }
    // The wheel moves the selection, up moving it up; with a controller the D-pad's up and
    // down (Hotkey 1, Hotkey 3) do (#5904).
    let notches = scroll.delta.y;
    let controller = input.bindings.device == crate::bindings::InputDevice::Controller;
    let pad_step = [Control::Hotkey1, Control::Hotkey3].into_iter().filter(|_| controller).find(|&c| input.just_pressed(c)).and_then(scroll_of);
    if notches != 0.0 && !input.suppressed() {
        let steps = if notches > 0.0 { -1 } else { 1 };
        s.model.apply(&mut sim.world, Command::Scroll(steps));
        info_dirty = true;
    } else if let Some(steps) = pad_step {
        s.model.apply(&mut sim.world, Command::Scroll(steps));
        info_dirty = true;
        info!("quick loot: the controller moves the selection {} to row {}", if steps < 0 { "up" } else { "down" }, s.selected() + 1);
    }
    if info_dirty {
        update_selected_info(s, combat.as_deref(), &mut sim, forms.as_mut(), script.as_deref_mut());
    }
    // Quick Use (`bQuickUse` / `bRealtimeQuickUse`): holding Shift on a quick-usable row
    // previews Equip / Use in the prompt and equips/consumes one unit on Activate [design].
    let quick_held = script.as_deref().and_then(|st| st.rt.as_ref()).is_some_and(|rt| rt.game.tweaks.quick_use)
        && input.keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    s.quick_use_verb = if quick_held {
        s.rows()
            .get(s.selected())
            .and_then(|r| row_quick_use(r.item, &mut sim))
    } else {
        None
    };
    let pressed = press(
        input.just_pressed(Control::Activate),
        input.just_pressed(Control::ReadyItem),
        input.just_pressed(Control::Rest),
        s.kind,
        s.rows().is_empty(),
    );
    let mut cmd = match pressed {
        None => return,
        Some(Press::Full) => {
            let why = if input.just_pressed(Control::Activate) { " (Activate on an empty list)" } else { "" };
            info!("quick loot: the full menu on 0x{:08X} \"{}\"{why}", s.target, s.title);
            FULL.store(true, Ordering::Relaxed);
            return;
        }
        Some(Press::Take(cmd)) => cmd,
    };
    if !take_allowed(s.kind, s.target, s.block, &mut sim, script.as_mut().and_then(|st| st.rt.as_mut())) {
        info!("quick loot: {cmd:?} on 0x{:08X} \"{}\": the activation was prevented", s.target, s.title);
        return;
    }
    if std::mem::take(&mut s.block) {
        info!("quick loot: the OnActivate block of 0x{:08X} \"{}\" ran before the take, once for this list", s.target, s.title);
        // The block may have changed what the target holds: the take is from what is there now.
        if let Err(e) = s.model.refresh(&mut sim.world) {
            warn!("quick loot: 0x{:08X} cannot be listed again: {e}", s.target);
        }
    }
    let quick_use_item = (cmd == Command::Stack && quick_held)
        .then(|| {
            s.rows()
                .get(s.selected())
                .filter(|r| row_quick_use(r.item, &mut sim).is_some())
                .map(|r| (r.item, r.name.clone(), crate::hotkeys::Slot { item: r.item.0, mods: r.mods, condition: r.condition }))
        })
        .flatten();
    if quick_use_item.is_some() {
        // Quick Use takes one unit from a stack so e.g. Shift+E on 5 Stimpaks uses 1 and leaves 4.
        cmd = Command::OneSingle;
    }
    let a = s.take(&mut sim, script.as_deref_mut(), cmd);
    if !a.taken.is_empty() || !a.picked.is_empty() {
        TOOK.store(true, Ordering::Relaxed);
    }
    let status = s.model.status.clone().unwrap_or_default();
    info!("quick loot: {cmd:?} on 0x{:08X} \"{}\": {status}", s.target, s.title);
    if s.kind == Kind::Pocket {
        if !a.taken.is_empty() || a.caught.is_some() {
            stolen.write(crate::pickpocket::Pickpocketed { victim: s.holder, taken: a.taken.clone(), given: Vec::new(), placed: Vec::new(), caught: a.caught });
        }
    } else if !a.taken.is_empty() {
        // Taking owned items is theft (`crate::crime`; a body's never is).
        taken.write(crate::crime::ItemsTaken { container: s.holder, items: a.taken.clone() });
    }
    // A body's dropped weapon taken: picked up from the world (`menu::model::Row::reference`).
    for id in &a.picked {
        info!("quick loot: picked up reference {id} lying beside 0x{:08X}", s.target);
        changed.write(RefChanged::picked_up(id.0, FormId::PLAYER_REF.0));
    }
    if cmd == Command::TakeAll && !a.taken.is_empty() {
        sounds.write(crate::ui_sounds::UiSound { menu: crate::ui_sounds::UiMenu::Container, event: crate::ui_sounds::UiEvent::TakeAll });
    }
    // No "X added" corner message for a take through the box: the Quick Loot mod shows none
    // and a run of takes piled them up for minutes [design: the mod's behaviour per the player
    // reports; #5498]. Pick-ups in the world and the full container menu keep theirs.
    if a.caught.is_some() {
        info!("quick loot: caught on 0x{:08X} \"{}\": hidden", s.target, s.title);
        ql.closed_on = Some(s.target);
        ql.shown = None;
        // `HOLDS` stays set this frame: the E that was caught is not Activate's as well
        // (it would open the pocket); the next frame lets it go.
        return;
    }
    // Quick Use: equip weapon / 0-DT apparel or consume aid/book taken with Shift+E [design].
    if let Some((item_id, item_name, slot)) = quick_use_item.filter(|_| !a.taken.is_empty() || !a.picked.is_empty()) {
        let allowed = match script.as_deref_mut().and_then(|st| st.rt.as_mut()).filter(|rt| rt.game.has_pre_activate_inventory_handlers()) {
            Some(rt) => crate::script::with_world(rt, &mut sim, |rt| rt.game.pre_activate_inventory_item(FormId::PLAYER_REF, item_id, 0, true)),
            None => true,
        };
        if allowed {
            let r = crate::hotkeys::use_live_slot(&mut sim, script.as_deref_mut(), Some(slot));
            if let crate::hotkeys::Used::UsedUp(u) = r {
                if let Some(m) = used.as_mut() {
                    m.write(crate::ItemUsed { item: u.0, limb: None });
                }
            }
            info!("quick loot: quick use 0x{:08X} {}: {} (tweak)", item_id.0, item_name, r.describe(&item_name));
        } else {
            info!("quick loot: quick use 0x{:08X} {} prevented by script", item_id.0, item_name);
        }
    }
    if let Err(e) = s.model.refresh(&mut sim.world) {
        warn!("quick loot: 0x{:08X} cannot be listed again: {e}", s.target);
    }
    if s.rows().is_empty() {
        info!("quick loot: 0x{:08X} \"{}\" is now empty: hidden", s.target, s.title);
        ql.empty_on = Some(s.target);
        ql.shown = None;
        // `HOLDS` stays set this frame so the Activate that took the last item does not also
        // open the now-empty container menu; next frame falls back to the `[Empty]` prompt.
    } else {
        update_selected_info(s, combat.as_deref(), &mut sim, forms.as_mut(), script.as_deref_mut());
    }
}

/// Out of play (a menu, dialogue, a loading screen) the list goes; it is opened again on
/// the target when play comes back, so what the full menu changed is read.
fn leave_play(mut ql: ResMut<QuickLoot>) {
    ql.shown = None;
    ql.world_card = None;
    ql.world_card_checked = None;
    ql.empty_on = None;
    HOLDS.store(false, Ordering::Relaxed);
}

pub struct QuickLootPlugin;

// ---- drawing ----------------------------------------------------------------------------

#[derive(Component)]
struct Root;

#[derive(Component)]
struct Panel;

#[derive(Component)]
struct CardPanel;

/// The game's raster faces, loaded once (the sharp ones are made from them as the Menu
/// Font row says, [`crate::pause::MenuFont::faces`]).
#[derive(Default)]
struct Kit {
    raster: Option<Faces>,
    pictures: Option<crate::interface::Pictures>,
}

/// What the drawing shows: the Quick Loot list (right), the separate Item Card (left),
/// whether in the sharp font, the room to the HUD's edge (whole units), the scale and the
/// backing's darkness (percent), the view's height (physical pixels), the words' language
/// (`fnv_util::words::generation`), the CJK font's revision and whether the frame is in
/// vector (`crate::vector_menu::on`).
type Drawn = Option<(Option<Spec>, Option<(QuickViewCard, bool, CardLayout, crate::quick_view::ViewMode)>, bool, i32, i32, i32, u32, u32, u32, bool)>;

fn colour(ink: Ink, crime: bool) -> Color {
    let row = |full: bool| {
        let c = if crime { crate::reticle::crime_colour() } else { amber(255.0) };
        if full {
            c
        } else {
            c.with_alpha(0.72)
        }
    };
    match ink {
        Ink::Hud | Ink::Frame => amber(255.0),
        Ink::CrimeTitle => row(true),
        Ink::Head => amber(255.0).with_alpha(0.5),
        Ink::Dim => amber(255.0).with_alpha(0.6),
        Ink::Row(full) => row(full),
        Ink::Fill => row(true).with_alpha(0.16),
        Ink::Backing => Color::BLACK.with_alpha(backing()),
        Ink::CardBacking => {
            let b = backing();
            Color::BLACK.with_alpha(if b <= 0.0 { 0.0 } else { (b + 0.10).min(0.95) })
        }
        Ink::Good => crate::quick_view::charts::GOOD,
        Ink::Bad => crate::quick_view::charts::BAD,
        Ink::Ice => crate::quick_view::charts::ICE,
        Ink::Light => crate::quick_view::charts::LIGHT,
    }
}

/// The frame's lines as one vector drawing over the box (Sharp): each laid-out line a block at
/// its place, so the geometry is the plain bars' and the corners stay joined.
pub fn frame_drawing(laid: &Laid) -> crate::vector_menu::Drawing {
    laid.bars
        .iter()
        .filter(|b| b.ink == Ink::Frame)
        .fold(crate::vector_menu::Drawing::new(laid.size.x, laid.box_h), |d, b| d.block(b.rect.min.x, b.rect.min.y, b.rect.max.x, b.rect.max.y))
}

fn spawn_panel(
    p: &mut ChildSpawnerCommands,
    laid: &Laid,
    faces: &Fonts,
    crime: bool,
    vector_frame: bool,
    images: &mut Assets<Image>,
    mut icons_ctx: Option<(&mut crate::interface::Pictures, &GameData, bool)>,
) {
    let mut framed = false;
    for b in &laid.bars {
        if vector_frame && b.ink == Ink::Frame {
            // The frame's lines with the letters' dark glow, over the backing, under the rest.
            if !framed {
                crate::vector_menu::spawn(p, &frame_drawing(laid), 0.0, 0.0, colour(Ink::Frame, crime), images);
                framed = true;
            }
            continue;
        }
        p.spawn((at(b.rect.min.x, b.rect.min.y, b.rect.width(), b.rect.height()), BackgroundColor(colour(b.ink, crime)), Pickable::IGNORE));
    }
    if let Some((pictures, data, bc)) = icons_ctx.as_mut() {
        for (path, rect, tinted) in &laid.icons {
            if let Some((image, uv)) = pictures.picture(path, Some(*data), images, *bc) {
                let color = if *tinted { colour(Ink::Hud, crime) } else { Color::WHITE };
                p.spawn((
                    at(rect.min.x, rect.min.y, rect.width(), rect.height()),
                    ImageNode { rect: uv, color, image_mode: NodeImageMode::Stretch, ..ImageNode::new(image) },
                    Pickable::IGNORE,
                ));
            }
        }
    }
    for v in &laid.vectors {
        crate::vector_menu::spawn(p, &v.drawing, v.x, v.y, v.color, images);
    }
    for piece in &laid.pieces {
        let f = face(faces, piece.which);
        let line = f.font.lines(&piece.text, None).into_iter().next().unwrap_or_default();
        set_line(p, f, &line, piece.x, piece.base, colour(piece.ink, crime));
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn draw(
    mut commands: Commands,
    state: Res<State<PlayState>>,
    ql: Res<QuickLoot>,
    bindings: Option<Res<crate::bindings::Bindings>>,
    (menu_font, mut fonts, hidden, menus_hidden): (Option<ResMut<crate::pause::MenuFont>>, Option<ResMut<Assets<bevy::text::Font>>>, Option<Res<crate::hud::HudHidden>>, Option<Res<crate::free_cam::MenusHidden>>),
    (data, mut images, formats): (Option<Res<GameData>>, ResMut<Assets<Image>>, Option<Res<CompressedImageFormatSupport>>),
    mut kit: Local<Kit>,
    mut drawn: Local<Drawn>,
    mut root: Query<&mut Visibility, With<Root>>,
    mut panels: Query<(Entity, &mut Node), (With<Panel>, Without<CardPanel>)>,
    mut card_panels: Query<(Entity, &mut Node), (With<CardPanel>, Without<Panel>)>,
    window: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    // The list's own size, not the HUD's [design, #2933: second look].
    let size = scale();
    let units = crate::interface::units_at(size);
    let playing = *state.get() == PlayState::Playing;
    let visible = playing && !hidden.is_some_and(|h| h.hides_a_part()) && !menus_hidden.is_some_and(|h| h.0);
    let shown = ql.shown.as_ref().filter(|_| visible);
    let world_card = ql.world_card.as_ref().filter(|_| visible && shown.is_none());
    let key = |c: Control| bindings.as_deref().map_or_else(|| "?)".into(), |b| b.prompt(c));
    let spec = shown.map(|s| Spec::of(s, Columns::chosen(s.kind == Kind::Pocket), key));
    // Contextual layout [design]: `Header` for loose 3D equipment, `Compact` alongside
    // Quick Loot, `EffectsOnly` strip when effects are the only new info beyond WG/VAL,
    // and hidden when the card would add no useful information (`quick_view_layout`).
    let ql_shows_wg_val = WEIGHT.load(Ordering::Relaxed) && VALUE.load(Ordering::Relaxed);
    let view_mode = ql.view_mode;
    let card = shown
        .and_then(|s| {
            s.selected_card.as_ref().and_then(|c| {
                if let Some(m) = &c.model {
                    if view_mode == crate::quick_view::ViewMode::Hover && m.hidden_on_hover() {
                        return None;
                    }
                    return Some((c.clone(), s.crime, CardLayout::Compact, view_mode));
                }
                quick_view_layout(c.item, c.kind, &c.info, false, ql_shows_wg_val)
                    .map(|layout| (c.clone(), s.crime, layout, view_mode))
            })
        })
        .or_else(|| {
            world_card.and_then(|w| {
                if let Some(m) = &w.card.model {
                    if view_mode == crate::quick_view::ViewMode::Hover && m.hidden_on_hover() {
                        return None;
                    }
                    return Some((w.card.clone(), w.crime, CardLayout::Header, view_mode));
                }
                quick_view_layout(w.card.item, w.card.kind, &w.card.info, true, false)
                    .map(|layout| (w.card.clone(), w.crime, layout, view_mode))
            })
        });
    let any_shown = spec.is_some() || card.is_some();
    if kit.raster.is_none() {
        if !any_shown {
            return;
        }
        kit.raster = Some(Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref())));
        kit.pictures = Some(crate::interface::Pictures::load(data.as_deref()));
        commands
            .spawn((Root, Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), top: Val::Percent(50.0), width: Val::Px(0.0), height: Val::Px(0.0), ..default() }, Visibility::Hidden, Pickable::IGNORE))
            .with_children(|r| {
                r.spawn((Panel, at(LEFT, 0.0, 0.0, 0.0), Pickable::IGNORE));
                r.spawn((CardPanel, at(-LEFT, 0.0, 0.0, 0.0), Pickable::IGNORE));
            });
        return;
    }
    let Ok(mut vis) = root.single_mut() else { return };
    let want = if any_shown { Visibility::Inherited } else { Visibility::Hidden };
    if *vis != want {
        *vis = want;
    }
    if !any_shown {
        *drawn = None;
        return;
    }
    let mut menu_font = menu_font;
    let sharp = menu_font.as_deref().is_some_and(crate::pause::MenuFont::drawn_sharp);
    // The frame in vector only while the row says Sharp (`crate::vector_menu::on`): the
    // letters follow the language too, as upstream's, the frame upstream's plain bars.
    let vector_frame = crate::vector_menu::on();
    // The room from the list's left to the HUD's right edge, in the list's units at `size`
    // (the HUD's are `ui_scale` of the view's).
    let aspect = window.single().map_or(16.0 / 9.0, |w| w.width() / w.height().max(1.0));
    let room = |size: f32| {
        let (half, edge) = (480.0 * aspect / size.max(0.1), crate::hud::RIGHT_EDGE_IN * crate::interface::ui_scale() / size.max(0.1));
        (half, edge, widest(half, edge))
    };
    let (half, edge, max_w) = room(size);
    // A physical pixel in the list's units (`crate::interface::u` is a 960th of the view's
    // height at the list's scale).
    let tall = window.single().map_or(0, |w| w.physical_height());
    let px_at = |size: f32| if tall > 0 { 960.0 / (tall as f32 * size.max(0.1)) } else { 0.0 };
    let now = Some((spec, card, sharp, max_w.round() as i32, (size * 100.0).round() as i32, (backing() * 100.0).round() as i32, tall, fnv_util::words::generation(), crate::cjk_font::revision(), vector_frame));
    if *drawn == now {
        return;
    }
    let (spec, card, ..) = now.clone().expect("set above");
    let raster = kit.raster.as_ref().expect("loaded above");
    let faces = match (sharp, crate::vector_font::metrics(), menu_font.as_deref_mut(), fonts.as_deref_mut()) {
        (true, Some(m), Some(menu), Some(fonts)) => Fonts::sharp(raster, m, menu.handle(fonts)),
        _ => Fonts::raster(raster),
    };
    // While the row says Sharp the name at the rows' size ([`Fonts::with_name_as_rows`]).
    let faces = if vector_frame { faces.with_name_as_rows() } else { faces };
    let (mut size, mut half, mut edge, mut cur_max_w) = (size, half, edge, max_w);
    let mut laid = spec.as_ref().map(|s| layout_on(s, &faces, cur_max_w, px_at(size)));
    // Wider than its room even with the names cut (every column on a narrow screen, long
    // keys): drawn smaller until it fits. The room grows as the scale shrinks, so the scale
    // that fits is `(max_w + LEFT) * size / (width + LEFT)`.
    if let (Some(s), Some(l)) = (spec.as_ref(), laid.as_ref()) {
        if l.size.x > cur_max_w + 0.01 {
            let fitted = fitted_scale(cur_max_w, l.size.x, size);
            info!("quick loot: {:.0} units wide in a room of {:.0}: drawn at {:.0}% instead of {:.0}%", l.size.x, cur_max_w, fitted * 100.0, size * 100.0);
            size = fitted;
            let fitted_room = room(size);
            (half, edge, cur_max_w) = (fitted_room.0, fitted_room.1, fitted_room.2);
            laid = Some(layout_on(s, &faces, cur_max_w, px_at(size)));
        }
    }
    let card_laid = card.as_ref().map(|(c, _, layout, mode)| {
        if let Some(m) = &c.model {
            let card_max_w = if *mode == crate::quick_view::ViewMode::Inspect && m.is_wide_inspect() {
                (half - edge - 24.0).max(cur_max_w)
            } else {
                cur_max_w
            };
            crate::quick_view::layout_quick_view(m, *mode, &faces, card_max_w)
        } else {
            layout_item_card(c, *layout, &faces, cur_max_w, px_at(size))
        }
    });
    drop(units);
    let _units = crate::interface::units_at(size);
    // Logged when the words or the font change, not as the selection moves.
    if let (Some(spec), Some(laid)) = (spec.as_ref(), laid.as_ref()) {
        let new_words = drawn.as_ref().is_none_or(|(d, _, f, _, z, ..)| {
            d.as_ref().is_none_or(|d| d.title != spec.title || d.columns != spec.columns || d.rows.len() != spec.rows.len()) || *f != sharp || *z != (size * 100.0).round() as i32
        });
        if new_words {
            let bad = overlaps(laid, &faces);
            let font = if sharp { "Sharp" } else { "Original" };
            let c = |w: Which| cap(face(&faces, w));
            info!("quick loot: capitals {:.1} (rows), {:.1} (name), {:.1} (heads), {:.1} (figures) units high, font {}", c(Which::Entry), c(Which::Title), c(Which::Head), c(Which::Small), if sharp { "Sharp" } else { "Original" });
            if bad.is_empty() {
                info!("quick loot: drawn \"{}\" ({} rows, columns {:?}, font {font}, scale {:.0}%, {:.0} x {:.0} units, box centred, right edge {:.0} of {:.0}, keys \"{}\"): no overlaps", spec.title, spec.rows.len(), spec.columns, size * 100.0, laid.size.x, laid.size.y, LEFT + laid.size.x, half - edge, spec.prompts.join(" | "));
            } else {
                warn!("quick loot: drawn \"{}\" (font {font}): overlaps: {}", spec.title, bad.join(", "));
            }
        }
    }
    // Right panel: Quick Loot list centred on the crosshair's height [design, #2933: step 3].
    for (e, mut node) in &mut panels {
        commands.entity(e).despawn_related::<Children>();
        if let (Some(spec), Some(laid)) = (spec.as_ref(), laid.as_ref()) {
            let (left, top) = (crate::interface::u(LEFT), crate::interface::u(-laid.box_h / 2.0));
            if node.top != top || node.left != left {
                node.top = top;
                node.left = left;
            }
            let crime = spec.crime;
            let (laid, faces) = (laid.clone(), faces.clone());
            commands.entity(e).with_children(|p| spawn_panel(p, &laid, &faces, crime, vector_frame, &mut images, None));
        }
    }
    // Left panel: Separate Item Card mirrored across the crosshair (`right edge = -LEFT`).
    let bc = bc_supported(formats.as_deref());
    for (e, mut node) in &mut card_panels {
        commands.entity(e).despawn_related::<Children>();
        if let (Some((_, crime, _, _)), Some(laid)) = (card.as_ref(), card_laid.as_ref()) {
            let (card_size, top_y) = card_vertical_fit(laid.box_h, size, crate::interface::ui_scale());
            let _card_units = crate::interface::units_at(card_size);
            let left_x = (-LEFT - laid.size.x).max((-half + edge) * size / card_size);
            let (left, top) = (crate::interface::u(left_x), crate::interface::u(top_y));
            if node.top != top || node.left != left {
                node.top = top;
                node.left = left;
            }
            let crime = *crime;
            let (laid, faces) = (laid.clone(), faces.clone());
            let icons_ctx = kit.pictures.as_mut().zip(data.as_deref()).map(|(pics, d)| (pics, d, bc));
            commands.entity(e).with_children(|p| spawn_panel(p, &laid, &faces, crime, vector_frame, &mut images, icons_ctx));
        }
    }
    *drawn = now;
}

impl Plugin for QuickLootPlugin {
    fn build(&self, app: &mut App) {
        use crate::settings::{add_setting, Setting};
        let group = crate::pause::GROUP_MENUS;
        add_setting(
            app,
            Setting {
                key: "quick-loot",
                group,
                label: "Enabled",
                note: "Look at a container, body or (sneaking) pocket to list its items. Activate takes, Ready Item takes all, Wait opens the menu. Off while Hide HUD hides a part.",
                switches: "",
                get: |_| ON.load(Ordering::Relaxed),
                set: |_, on| ON.store(on, Ordering::Relaxed),
                slider: None,
            },
        );
        crate::settings::add_choice_list(
            app,
            Setting {
                key: "quick-loot-scale",
                group,
                label: "Scale",
                note: "Size of the Quick Loot list, independent of HUD scale.",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: None,
            },
            crate::settings::ChoiceList { names: |_| scale_names(), chosen: scale_chosen, pick: take_scale, save: scale_chosen, load: take_scale, ask_keep: false },
        );
        add_setting(
            app,
            Setting {
                key: "quick-loot-background",
                group,
                label: "Background opacity",
                note: "How dark the box behind the Quick Loot list's words is.",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: Some(crate::settings::Slider { get: |_| backing(), set: |_, v| BACKING.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed), min: 0.0, step: 0.05, shown: None }),
            },
        );
        add_setting(
            app,
            Setting {
                key: "quick-loot-weight",
                group,
                label: "Show weight",
                note: "Quick Loot lists each item's weight.",
                switches: "",
                get: |_| WEIGHT.load(Ordering::Relaxed),
                set: |_, on| WEIGHT.store(on, Ordering::Relaxed),
                slider: None,
            },
        );
        add_setting(
            app,
            Setting {
                key: "quick-loot-value",
                group,
                label: "Show value",
                note: "Quick Loot lists each item's value.",
                switches: "",
                get: |_| VALUE.load(Ordering::Relaxed),
                set: |_, on| VALUE.store(on, Ordering::Relaxed),
                slider: None,
            },
        );
        add_setting(
            app,
            Setting {
                key: "quick-loot-value-per-weight",
                group,
                label: "Show value per weight",
                note: "Quick Loot lists each item's value divided by its weight.",
                switches: "",
                get: |_| PER_WEIGHT.load(Ordering::Relaxed),
                set: |_, on| PER_WEIGHT.store(on, Ordering::Relaxed),
                slider: None,
            },
        );
        add_setting(
            app,
            Setting {
                key: "quick-view",
                group,
                label: "Enabled",
                note: "Shows a Pip-Boy item preview card to the left of the crosshair.",
                switches: "",
                get: |_| ITEM_CARD.load(Ordering::Relaxed),
                set: |_, on| ITEM_CARD.store(on, Ordering::Relaxed),
                slider: None,
            },
        );
        crate::settings::add_choice_list(
            app,
            Setting {
                key: "quick-view-show",
                group,
                label: "Show on",
                note: "Where the Quick View item card appears: loose 3D world items, Quick Loot rows, or both.",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: None,
            },
            crate::settings::ChoiceList { names: |_| show_names(), chosen: show_chosen, pick: take_show, save: show_chosen, load: take_show, ask_keep: false },
        );
        app.init_resource::<QuickLoot>()
            .add_systems(OnExit(PlayState::Playing), leave_play)
            .add_systems(Update, draw.in_set(crate::PlaySet::Ui));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_container_listed_by_quick_loot_still_qualifies_for_the_mod_prompt_query() {
        use crate::activate::test_support::{scene, CHEST_REF, STIMPAK};
        use crate::activate::{activate, find_target};
        use crate::script::ScriptState;
        use fnv_script::vm::XVal;

        let mut app = scene(&[(CHEST_REF, 100.0)]);
        // An empty container has no list.
        app.world_mut().resource_mut::<SimState>().world.add_item(FormId(CHEST_REF), FormId(STIMPAK), 1).unwrap();
        // Open the list between targeting and activation without changing global input flags.
        let list = |target: Res<Target>, mut sim: ResMut<SimState>, mut script: ResMut<ScriptState>, mut loot: ResMut<QuickLoot>| {
            let t = target.0.as_ref().unwrap();
            let rt = script.rt.as_mut().unwrap();
            let kind = crate::script::with_world(rt, &mut sim, |rt| wanted(t, true, &mut rt.game));
            assert_eq!(kind, Some(Kind::Container));
            loot.shown = open(t, Kind::Container, &mut sim, rt);
        };
        app.insert_resource(ScriptState::over_no_plugins())
            .init_resource::<QuickLoot>()
            .add_systems(Update, list.after(find_target).before(activate));
        app.update();
        assert_eq!(app.world().resource::<QuickLoot>().shown.as_ref().unwrap().target, CHEST_REF);
        let mut script = app.world_mut().resource_mut::<ScriptState>();
        let game = &mut script.rt.as_mut().unwrap().game;
        let ctx = fnv_game::functions::Ctx {
            unit: "mod".into(), opcode: 0, on: None, self_ref: None,
            action_ref: None, quest: None, inst: None, in_condition: false,
        };
        assert_eq!(game.senses.any_prompt_shown, Some(true));
        assert_eq!(game.invoke_gameplay_extender("GetIsActivationPromptShown", &ctx, &[]), Some(Ok(XVal::Num(1.0))));
    }

    /// #5498: a take through the box raises no "X added" corner message, so the take path
    /// (`follow`) neither reads nor writes the corner messages at all.
    #[test]
    fn a_take_through_the_box_adds_no_corner_message() {
        let mut world = World::new();
        let corner = world.init_resource::<crate::corner_messages::CornerMessages>();
        let mut system = IntoSystem::into_system(follow);
        let access = system.initialize(&mut world);
        let access = access.to_filtered_access_set();
        let combined = access.combined_access();
        assert!(!combined.has_write(corner) && !combined.has_read(corner), "Quick Loot's take path touches the corner messages");
    }

    /// #9163: Activate on an empty list opens the full menu (as without Quick Loot);
    /// on a list with rows it takes the selected stack as before.
    #[test]
    fn activate_on_an_empty_list_opens_the_full_menu() {
        for kind in [Kind::Container, Kind::Body, Kind::Pocket] {
            assert_eq!(press(true, false, false, kind, true), Some(Press::Full), "{kind:?}");
            assert_eq!(press(true, false, false, kind, false), Some(Press::Take(Command::Stack)), "{kind:?}");
            // Activate wins over the other keys pressed in the same frame.
            assert_eq!(press(true, true, true, kind, false), Some(Press::Take(Command::Stack)), "{kind:?}");
            assert_eq!(press(true, true, true, kind, true), Some(Press::Full), "{kind:?}");
            // Wait opens the full menu, empty or not.
            assert_eq!(press(false, false, true, kind, true), Some(Press::Full), "{kind:?}");
            assert_eq!(press(false, false, true, kind, false), Some(Press::Full), "{kind:?}");
            assert_eq!(press(false, false, false, kind, true), None, "{kind:?}");
        }
        // Ready Item takes everything, but nothing from an empty list and never from a pocket.
        assert_eq!(press(false, true, false, Kind::Container, false), Some(Press::Take(Command::TakeAll)));
        assert_eq!(press(false, true, false, Kind::Body, false), Some(Press::Take(Command::TakeAll)));
        assert_eq!(press(false, true, false, Kind::Container, true), None);
        assert_eq!(press(false, true, false, Kind::Pocket, false), None);
        assert_eq!(press(false, true, true, Kind::Pocket, false), Some(Press::Full));
    }

    #[test]
    fn the_dpad_up_and_down_move_the_selection() {
        assert_eq!(scroll_of(Control::Hotkey1), Some(-1));
        assert_eq!(scroll_of(Control::Hotkey3), Some(1));
        assert_eq!(scroll_of(Control::AmmoSwap), None);
        assert_eq!(scroll_of(Control::Activate), None);
        // With no list showing, the hotkeys keep them.
        assert!(!holds_hotkey(Control::Hotkey1, false));
    }

    fn jlm_hud(exists: Option<f64>, visible: Option<f64>) -> fnv_ui::Ui {
        let mut ui = fnv_ui::Ui::default();
        let exists_xml = exists.map_or_else(String::new, |v| format!("<_JLMExists>{v}</_JLMExists>"));
        let visible_xml = visible.map_or_else(String::new, |v| format!("<_JLMVisible>{v}</_JLMVisible>"));
        let xml = format!(r#"<menu name="HUDMainMenu"><rect name="JLM">{exists_xml}{visible_xml}</rect></menu>"#);
        let src = fnv_ui::MemSource::default().with("hud.xml", &xml);
        ui.load_menu(&src, "hud.xml").unwrap();
        ui
    }

    #[test]
    fn mod_quick_loot_active_suppresses_builtin_when_jlm_visible() {
        let ui = jlm_hud(Some(1.0), Some(1.0));
        assert!(mod_quick_loot_active(&ui, false));
        assert!(mod_quick_loot_active(&ui, true));
    }

    #[test]
    fn mod_quick_loot_active_stays_off_when_jlm_disabled_in_mcm() {
        let ui = jlm_hud(Some(1.0), Some(0.0));
        assert!(!mod_quick_loot_active(&ui, false));

        let ui_missing_exists = jlm_hud(Some(0.0), Some(0.0));
        assert!(!mod_quick_loot_active(&ui_missing_exists, false));
        assert!(!mod_quick_loot_active(&ui_missing_exists, true));
    }

    #[test]
    fn mod_quick_loot_active_catches_first_frame_disable_key() {
        let ui = jlm_hud(Some(1.0), Some(0.0));
        assert!(mod_quick_loot_active(&ui, true));
    }

    #[test]
    fn mod_quick_loot_active_stays_off_without_jlm_even_when_rest_blocked() {
        let mut vanilla_hud = fnv_ui::Ui::default();
        let src = fnv_ui::MemSource::default().with("hud.xml", r#"<menu name="HUDMainMenu"/>"#);
        vanilla_hud.load_menu(&src, "hud.xml").unwrap();
        assert!(!mod_quick_loot_active(&vanilla_hud, false));
        assert!(!mod_quick_loot_active(&vanilla_hud, true));

        let empty_ui = fnv_ui::Ui::default();
        assert!(!mod_quick_loot_active(&empty_ui, true));
    }

    fn row(name: &str, count: i32, selected: bool) -> RowSpec {
        RowSpec { name: name.into(), count, weight: Some(3.0), value: Some(225), chance: None, selected }
    }

    fn spec(columns: Columns, rows: Vec<RowSpec>) -> Spec {
        let mut prompts = vec!["E) Take".to_string()];
        if !columns.chance {
            prompts.push("R) Take All".into());
        }
        prompts.push("T) Search".into());
        Spec { title: "Footlocker".into(), position: "3/8".into(), more_up: true, more_down: true, rows, columns, prompts, crime: false }
    }

    #[test]
    fn item_details_card_lays_out_without_overlaps_for_weapon_and_aid() {
        let weapon = QuickViewCard {
            item: FormId(0x0017_8DB2),
            kind: Some(fnv_sim::forms::ItemKind::Weapon),
            name: "Silenced .22 Pistol".into(),
            category: "WEAPON",
            model: None,
            info: crate::pipboy::items::Info {
                first: Some((crate::pipboy::items::FirstStat::Damage, "DAM", "8".into())),
                weight: Some("1.50".into()),
                value: Some("100".into()),
                strength: Some(2),
                condition: Some(0.65),
                beside: Some("9mm (13/21)".into()),
                dps: Some("34".into()),
                badge: Some("Interface\\Icons\\TypeIcons\\weap_skill_icon_sm_arms.dds".into()),
                skill_req: Some(0),
                ..crate::pipboy::items::Info::default()
            },
        };
        let aid = QuickViewCard {
            item: FormId(0x0001_5169),
            kind: Some(fnv_sim::forms::ItemKind::Aid),
            name: "Stimpak".into(),
            category: "AID",
            model: None,
            info: crate::pipboy::items::Info {
                weight: Some("0.15".into()),
                value: Some("25".into()),
                effects: Some("Restore Limb Condition, SLP +5 (1x5s), FOD +10 (1x10s), H2O +10 (2x5s), HP +66 (3x22s)".into()),
                ..crate::pipboy::items::Info::default()
            },
        };
        let short_aid = QuickViewCard {
            item: FormId(0x0001_5169),
            kind: Some(fnv_sim::forms::ItemKind::Aid),
            name: "Stimpak".into(),
            category: "AID",
            model: None,
            info: crate::pipboy::items::Info {
                weight: None,
                value: Some("75".into()),
                effects: Some("HP +39".into()),
                ..crate::pipboy::items::Info::default()
            },
        };
        for (font, fonts) in both_fonts() {
            for layout in [CardLayout::Header, CardLayout::Compact, CardLayout::EffectsOnly] {
                for (kind, card) in [("weapon", weapon.clone()), ("aid", aid.clone()), ("short_aid", short_aid.clone())] {
                    if kind == "weapon" && layout == CardLayout::EffectsOnly {
                        continue;
                    }
                    let l = layout_item_card(&card, layout, &fonts, room(), 0.0);
                    let bad = overlaps(&l, &fonts);
                    assert!(bad.is_empty(), "{font} {kind} layout={layout:?}: overlaps: {bad:?}");
                    assert!(l.box_h > 0.0 && l.size.x > 0.0);
                    if kind == "aid" {
                        let joined: String = l.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
                        assert!(joined.contains("Restore Limb"), "{font} aid effects lost spaces: {joined:?}");
                        if layout == CardLayout::EffectsOnly {
                            assert!(!joined.contains("WG") && !joined.contains("VAL") && !joined.contains("Stimpak"), "{font} EffectsOnly should omit name/WG/VAL: {joined:?}");
                        }
                    } else if kind == "short_aid" && layout == CardLayout::EffectsOnly {
                        let joined: String = l.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
                        assert!(joined.contains("HP +39") && !joined.contains("WG") && !joined.contains("VAL") && !joined.contains("Stimpak"), "{font} short EffectsOnly: {joined:?}");
                        assert!(l.size.x <= 320.0, "{font} short EffectsOnly strip should be content-sized, got {}", l.size.x);
                    } else if kind == "weapon" {
                        assert_eq!(l.icons.len(), 2, "{font} weapon should include skill badge + CND arrows");
                    }
                }
            }
        }
    }

    fn rows() -> Vec<RowSpec> {
        vec![
            row("Test Pistol", 1, false),
            row("Test Round", 240, false),
            row("Bandage", 2, true),
            row("Lukewarm Water", 3, false),
            row("Meadow Raspberryade Star Bottle Lid", 1057, false),
            row("Broken Tile", 1, false),
        ]
    }

    /// #9520: an Omerta thug's body listed its ambient light. An entry that is no item has
    /// no row and is not in the "1/2" of the heading, on a body, a container and a pocket.
    #[test]
    fn an_entry_that_is_no_item_has_no_row_and_no_count() {
        use crate::sim::test_world::{item_base, placed, sim};
        use fnv_sim::forms::Container;

        let (holder, loot, lamp, unknown) = (FormId(0x811), FormId(0x810), FormId(0x813), FormId(0xABC));
        let mut base = item_base(0x812);
        base.sig = *b"CONT";
        base.data = BaseData::Container(Container { entries: Vec::new(), respawns: false });
        let mut named = item_base(loot.0);
        named.name = Some("Loot".into());
        let mut sim = sim(vec![base, named], vec![placed(holder.0, 0x812)]);
        // As the store has a light that cannot be carried: its signature and no base form.
        let mut forms = fnv_sim::FormStore::default();
        forms.bases = sim.forms.bases.clone();
        forms.sigs = sim.forms.sigs.clone();
        forms.sigs.insert(lamp, *b"LIGH");
        let forms: &'static fnv_sim::FormStore = Box::leak(Box::new(forms));
        sim = SimState { forms, refs: sim.refs, world: fnv_sim::World::new(forms, sim.refs, fnv_sim::SimConfig::default()) };
        for item in [loot, lamp, unknown] {
            sim.world.inventory_mut(holder).unwrap().add(item, 1);
        }
        let mut script = crate::script::ScriptState::over_no_plugins();
        let rt = script.rt.as_mut().unwrap();
        for (kind, action) in [(Kind::Body, Action::Search), (Kind::Container, Action::Open), (Kind::Pocket, Action::Steal)] {
            let target = crate::activate::Targeted {
                form_id: holder.0, name: "Thug".into(), action, distance: 50.0,
                source: crate::activate::pick::Source::Collision, crime: false, empty: false, through: None,
            };
            let shown = open(&target, kind, &mut sim, rt).unwrap();
            let spec = Spec::of(&shown, Columns::default(), |_| "E".into());
            let names: Vec<&str> = spec.rows.iter().map(|r| r.name.as_str()).collect();
            assert_eq!(names, [unknown.to_string().as_str(), "Loot"], "{kind:?}");
            assert_eq!(spec.position, "1/2", "{kind:?}");
        }
    }

    #[test]
    fn itr_pre_pickup_quick_loot_honors_allow_and_veto() {
        use crate::script::ScriptState;
        use crate::sim::test_world::{item_base, placed, sim};
        use fnv_sim::forms::Container;

        let item = FormId(0x810);
        let holder = FormId(0x811);
        for cmd in [Command::Stack, Command::TakeAll] {
            for allow in [false, true] {
                let mut base = item_base(0x812);
                base.sig = *b"CONT";
                base.data = BaseData::Container(Container { entries: Vec::new(), respawns: false });
                let mut loot = item_base(item.0);
                loot.name = Some("Loot".into());
                let mut sim = sim(vec![base, loot], vec![placed(holder.0, 0x812)]);
                sim.world.add_item(holder, item, 2).unwrap();
                let mut script = ScriptState::over_no_plugins();
                let rt = script.rt.as_mut().unwrap();
                rt.game.run_source(&format!(r#"SetEventHandler "ITR:OnPrePickUp" (Begin Function {{ref baseItem, ref itemRef}}
ref actor
let actor := GetSelf
PrintC "%i|%i|%i" baseItem itemRef actor
SetFunctionValue {}
End)"#, u8::from(allow)), Default::default()).unwrap();
                let target = crate::activate::Targeted {
                    form_id: holder.0, name: "Box".into(), action: Action::Open, distance: 50.0,
                    source: crate::activate::pick::Source::Collision, crime: false, empty: false, through: None,
                };
                let mut shown = open(&target, Kind::Container, &mut sim, rt).unwrap();
                let applied = shown.take(&mut sim, Some(&mut script), cmd);
                let count = if allow { 2 } else { 0 };
                assert_eq!(applied.changed, allow);
                assert_eq!(sim.world.item_count(FormId::PLAYER_REF, item).unwrap(), count);
                assert_eq!(sim.world.item_count(holder, item).unwrap(), 2 - count);
                assert_eq!(script.rt.as_ref().unwrap().game.console_out, ["00000810|00000000|00000014"]);
            }
        }
    }

    /// The faces the list is drawn in: the stand-ins of the game's fonts 7 and 3, and the
    /// sharp font as the Menu Font row's Sharp makes them.
    fn both_fonts() -> Vec<(&'static str, Fonts)> {
        let plain = Faces::plain();
        let mut out = vec![("Original", Fonts::raster(&plain))];
        if let Some(m) = crate::vector_font::metrics() {
            out.push(("Sharp", Fonts::sharp(&plain, m, Handle::default())));
        }
        out
    }

    const ALL: Columns = Columns { weight: true, value: true, per_weight: true, chance: false };

    /// A 16:9 view's room at HUD scale 1.
    fn room() -> f32 {
        widest(480.0 * 16.0 / 9.0, crate::hud::RIGHT_EDGE_IN)
    }

    fn find<'a>(l: &'a Laid, text: &str) -> &'a Piece {
        l.pieces.iter().find(|p| p.text == text).unwrap_or_else(|| panic!("no \"{text}\""))
    }

    /// #6530: sneaking, E picks a living actor's pockets without running its OnActivate
    /// block (`activate::activate` handles `Action::Steal` first), so the list shows a
    /// scripted actor's pockets as well as a plain one's; a container with the same
    /// OnActivate block still gets no list (the block, which never calls `Activate`, runs
    /// instead of the menu; one that passes the activation on is #9700's, below).
    #[test]
    fn a_scripted_actors_pockets_are_listed_but_not_a_scripted_container() {
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        use fnv_script::vm::XVal;
        let text = |sig: &[u8; 4], s: &str| sub(sig, [s.as_bytes(), &[0]].concat());
        // An enabled Object script header (`menu::preactivation_tests`).
        let header = [0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u16.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec()].concat();
        // The string_var makes the build compile the unit from its source (`source_compile`).
        let source = "scn QuickLootGuardScript\nstring_var guardNote\nBegin OnActivate\nSetModLocalData \"guard.block\" 1\nEnd\n";
        let play = play_over(&[
            top(
                b"NPC_",
                &[
                    record(b"NPC_", 0, 7, &[text(b"EDID", "Player")]),
                    record(b"NPC_", 0, 0x810, &[text(b"EDID", "QuickLootGuard"), sub(b"SCRI", 0x820u32.to_le_bytes().to_vec())]),
                    record(b"NPC_", 0, 0x811, &[text(b"EDID", "QuickLootPlain")]),
                ]
                .concat(),
            ),
            top(b"CONT", &record(b"CONT", 0, 0x812, &[text(b"EDID", "QuickLootGuardTrunk"), sub(b"SCRI", 0x820u32.to_le_bytes().to_vec())])),
            top(b"SCPT", &record(b"SCPT", 0, 0x820, &[text(b"EDID", "QuickLootGuardScript"), sub(b"SCHR", header), sub(b"SCDA", vec![]), sub(b"SCTX", source.as_bytes().to_vec())])),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let mut sim = SimState::new(play.lo, play.schema, play.index);
        let rt = scripts.rt.as_mut().unwrap();
        let target = |form_id: u32, action: Action| crate::activate::Targeted { form_id, name: "Guard".into(), action, distance: 50.0, source: crate::activate::pick::Source::Collision, crime: true, empty: false, through: None };
        // Placed and judged with the world attached, as the frame does (`script::with_world`).
        let (guard, plain, trunk) = crate::script::with_world(rt, &mut sim, |rt| {
            let mut placed = |base: &str| {
                let body = format!("ref r\nBegin Function {{}}\nlet r := player.PlaceAtMe {base}\nSetFunctionValue r\nEnd");
                match rt.game.run_query(&body, default()).unwrap() {
                    XVal::Ref(id) if id != 0 => id,
                    other => panic!("placing {base}: {other:?}"),
                }
            };
            let guard = placed("QuickLootGuard");
            let plain = placed("QuickLootPlain");
            let trunk = placed("QuickLootGuardTrunk");
            (wanted(&target(guard, Action::Steal), false, &mut rt.game), wanted(&target(plain, Action::Steal), false, &mut rt.game), wanted(&target(trunk, Action::Open), true, &mut rt.game))
        });
        assert_eq!(guard, Some(Kind::Pocket), "E steals past the OnActivate block, so the list does too");
        assert_eq!(plain, Some(Kind::Pocket));
        assert_eq!(trunk, None, "a container's OnActivate block with no Activate runs instead of the menu");
    }

    /// #5795: a container whose script waits for its lid (`IsAnimPlaying`, Fallout 3's
    /// `VendorMerchantContainerScript`) is left to the menu, which plays the lid; the same
    /// container without the script is listed.
    #[test]
    fn a_container_waiting_for_its_lid_is_not_listed() {
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        use fnv_script::vm::XVal;
        let text = |sig: &[u8; 4], s: &str| sub(sig, [s.as_bytes(), &[0]].concat());
        let header = [0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u16.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec()].concat();
        let source = "scn QuickLootLidScript
string_var lidNote
short doonce
Begin GameMode
if doonce == 0
if IsAnimPlaying == 1
set doonce to 1
endif
endif
End
";
        let play = play_over(&[
            top(b"NPC_", &record(b"NPC_", 0, 7, &[text(b"EDID", "Player")])),
            top(
                b"CONT",
                &[
                    record(b"CONT", 0, 0x810, &[text(b"EDID", "QuickLootLidTrunk"), sub(b"SCRI", 0x820u32.to_le_bytes().to_vec())]),
                    record(b"CONT", 0, 0x811, &[text(b"EDID", "QuickLootPlainTrunk")]),
                ]
                .concat(),
            ),
            top(b"SCPT", &record(b"SCPT", 0, 0x820, &[text(b"EDID", "QuickLootLidScript"), sub(b"SCHR", header), sub(b"SCDA", vec![]), sub(b"SCTX", source.as_bytes().to_vec())])),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let mut sim = SimState::new(play.lo, play.schema, play.index);
        let rt = scripts.rt.as_mut().unwrap();
        let target = |form_id: u32| crate::activate::Targeted { form_id, name: "Trunk".into(), action: Action::Open, distance: 50.0, source: crate::activate::pick::Source::Collision, crime: false, empty: false, through: None };
        let (lid, plain) = crate::script::with_world(rt, &mut sim, |rt| {
            let mut placed = |base: &str| {
                let body = format!("ref r
Begin Function {{}}
let r := player.PlaceAtMe {base}
SetFunctionValue r
End");
                match rt.game.run_query(&body, default()).unwrap() {
                    XVal::Ref(id) if id != 0 => id,
                    other => panic!("placing {base}: {other:?}"),
                }
            };
            let lid = placed("QuickLootLidTrunk");
            let plain = placed("QuickLootPlainTrunk");
            (wanted(&target(lid), true, &mut rt.game), wanted(&target(plain), true, &mut rt.game))
        });
        assert_eq!(lid, None, "the menu plays the lid the script waits for");
        assert_eq!(plain, Some(Kind::Container));
    }

    /// Ordinary list takes send OnActivate even with a veto handler installed.
    /// A pocket take sends neither event.
    #[test]
    fn a_take_sends_the_players_activation_events() {
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        use fnv_script::vm::XVal;
        let text = |sig: &[u8; 4], s: &str| sub(sig, [s.as_bytes(), &[0]].concat());
        let play = play_over(&[
            top(b"NPC_", &[record(b"NPC_", 0, 7, &[text(b"EDID", "Player")]), record(b"NPC_", 0, 0x811, &[text(b"EDID", "QuickLootMark")])].concat()),
            top(b"CONT", &record(b"CONT", 0, 0x810, &[text(b"EDID", "QuickLootLootTrunk")])),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let mut sim = SimState::new(play.lo, play.schema, play.index);
        let rt = scripts.rt.as_mut().unwrap();
        let query = |rt: &mut crate::script::Runtime, sim: &mut SimState, body: &str| crate::script::with_world(rt, sim, |rt| rt.game.run_query(&format!("ref r\nBegin Function {{}}\n{body}\nEnd"), default()).unwrap());
        let XVal::Ref(trunk) = query(rt, &mut sim, "let r := player.PlaceAtMe QuickLootLootTrunk\nSetFunctionValue r") else { panic!("trunk") };
        let XVal::Ref(mark) = query(rt, &mut sim, "let r := player.PlaceAtMe QuickLootMark\nSetFunctionValue r") else { panic!("mark") };
        // The handlers a loot-animation mod would register (its idle stood in by a record).
        query(rt, &mut sim, "SetEventHandler \"OnActivate\" (Begin Function {ref object, ref actor}\nSetModLocalData \"loot.object\" object\nSetModLocalData \"loot.actor\" actor\nSetModLocalData \"loot.heard\" ((GetModLocalData \"loot.heard\") + 1)\nEnd)\nSetEventHandlerAlt \"ShowOff:OnPreActivate\" (Begin Function {ref actor, int allowed}\nSetModLocalData \"loot.pre\" 1\nSetFunctionValue 0\nEnd)");
        let read = |rt: &mut crate::script::Runtime, sim: &mut SimState, key: &str| query(rt, sim, &format!("SetFunctionValue (GetModLocalData \"{key}\")"));
        sim.world.defer_guest_loot([FormId(trunk)]);
        assert!(!take_allowed(Kind::Container, trunk, false, &mut sim, Some(&mut *rt)));
        sim.world.defer_guest_loot([]);
        assert!(take_allowed(Kind::Container, trunk, false, &mut sim, Some(&mut *rt)));
        assert_eq!(read(rt, &mut sim, "loot.object"), XVal::Ref(trunk));
        assert_eq!(read(rt, &mut sim, "loot.actor"), XVal::Ref(FormId::PLAYER_REF.0));
        assert_ne!(read(rt, &mut sim, "loot.pre"), XVal::Num(1.0));
        // A pocket's take sends nothing.
        assert!(take_allowed(Kind::Pocket, mark, false, &mut sim, Some(&mut *rt)));
        assert_eq!(read(rt, &mut sim, "loot.heard"), XVal::Num(1.0));
        // The unconditional veto must not run on a body either.
        assert!(take_allowed(Kind::Body, trunk, false, &mut sim, Some(&mut *rt)));
        assert_ne!(read(rt, &mut sim, "loot.pre"), XVal::Num(1.0));
        assert_eq!(read(rt, &mut sim, "loot.heard"), XVal::Num(2.0));
    }

    /// #9700: an OnActivate block that reaches a bare `Activate` whatever its conditions
    /// come to (Primm's residents: note the citizen, then `Activate`) only adds to the
    /// search, so the body or container is listed; one that may end without it, or has
    /// none, replaces or blocks the search and keeps its prompt. Looking runs nothing; the
    /// first take runs the block with what it does, and the block's own `Activate` opens
    /// no menu.
    #[test]
    fn an_onactivate_block_that_passes_the_activation_on_is_listed_and_runs_at_the_first_take() {
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        use fnv_game::trace::EventKind;
        use fnv_script::vm::XVal;
        let text = |sig: &[u8; 4], s: &str| sub(sig, [s.as_bytes(), &[0]].concat());
        let header = [0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 0u16.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec()].concat();
        // The string_var makes the build compile each unit from its source (`source_compile`).
        let script = |id: u32, name: &str, block: &str| {
            let source = format!("scn {name}\nstring_var note\nshort open\nBegin OnActivate\n{block}\nEnd\n");
            record(b"SCPT", 0, id, &[text(b"EDID", name), sub(b"SCHR", header.clone()), sub(b"SCDA", vec![]), sub(b"SCTX", source.into_bytes())])
        };
        let scripted = |sig: &[u8; 4], id: u32, name: &str, script: u32| record(sig, 0, id, &[text(b"EDID", name), sub(b"SCRI", script.to_le_bytes().to_vec())]);
        let play = play_over(&[
            top(b"NPC_", &[record(b"NPC_", 0, 7, &[text(b"EDID", "Player")]), scripted(b"NPC_", 0x810, "QuickLootResident", 0x820)].concat()),
            top(
                b"CONT",
                &[
                    scripted(b"CONT", 0x811, "QuickLootNotedTrunk", 0x820),
                    scripted(b"CONT", 0x812, "QuickLootBothArmsTrunk", 0x821),
                    scripted(b"CONT", 0x813, "QuickLootLockedTrunk", 0x822),
                    scripted(b"CONT", 0x814, "QuickLootLeavesTrunk", 0x823),
                    scripted(b"CONT", 0x815, "QuickLootLoopTrunk", 0x824),
                ]
                .concat(),
            ),
            top(
                b"SCPT",
                &[
                    // The residents' kind: something on a condition, then the search.
                    script(0x820, "QuickLootResidentScript", "if IsActionRef player == 1\nPrintC \"noted\"\nendif\nActivate"),
                    // Every arm of an If with an Else comes to the search.
                    script(0x821, "QuickLootBothArmsScript", "if open == 1\nActivate\nelse\nset open to 1\nActivate\nendif"),
                    // The search only on a condition: the block may refuse it.
                    script(0x822, "QuickLootLockedScript", "if open == 1\nActivate\nelse\nPrintC \"refused\"\nendif"),
                    // A Return that may run before the search.
                    script(0x823, "QuickLootLeavesScript", "if open == 0\nreturn\nendif\nActivate"),
                    // A loop's body may never run.
                    script(0x824, "QuickLootLoopScript", "while open == 0\nset open to 1\nActivate\nloop"),
                ]
                .concat(),
            ),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let mut sim = SimState::new(play.lo, play.schema, play.index);
        let rt = scripts.rt.as_mut().unwrap();
        let target = |form_id: u32, action: Action| crate::activate::Targeted { form_id, name: "Resident".into(), action, distance: 50.0, source: crate::activate::pick::Source::Collision, crime: false, empty: false, through: None };
        let place = |rt: &mut crate::script::Runtime, sim: &mut SimState, base: &str, then: &str| {
            let body = format!("ref r\nBegin Function {{}}\nlet r := player.PlaceAtMe {base}\n{then}\nSetFunctionValue r\nEnd");
            match crate::script::with_world(rt, sim, |rt| rt.game.run_query(&body, default()).unwrap()) {
                XVal::Ref(id) if id != 0 => id,
                other => panic!("placing {base}: {other:?}"),
            }
        };
        let body = place(rt, &mut sim, "QuickLootResident", "r.Kill");
        let [noted, both, locked, leaves, looped] = ["QuickLootNotedTrunk", "QuickLootBothArmsTrunk", "QuickLootLockedTrunk", "QuickLootLeavesTrunk", "QuickLootLoopTrunk"].map(|base| place(rt, &mut sim, base, ""));
        let kind = |rt: &mut crate::script::Runtime, sim: &mut SimState, id: u32, action: Action| crate::script::with_world(rt, sim, |rt| wanted(&target(id, action.clone()), action == Action::Open, &mut rt.game));
        assert_eq!(kind(rt, &mut sim, body, Action::Search), Some(Kind::Body), "the block ends in the search: listed");
        assert_eq!(kind(rt, &mut sim, noted, Action::Open), Some(Kind::Container));
        assert_eq!(kind(rt, &mut sim, both, Action::Open), Some(Kind::Container), "every arm comes to the search");
        assert_eq!(kind(rt, &mut sim, locked, Action::Open), None, "the block may refuse the search: its prompt stays");
        assert_eq!(kind(rt, &mut sim, leaves, Action::Open), None, "a Return may run before the search");
        assert_eq!(kind(rt, &mut sim, looped, Action::Open), None, "a loop's body may never run");
        // The list remembers that the block has yet to run; looking ran nothing.
        for (id, action, list) in [(body, Action::Search, Kind::Body), (noted, Action::Open, Kind::Container)] {
            let shown = open(&target(id, action), list, &mut sim, rt).unwrap();
            assert!(shown.block, "{list:?}: the first take runs the block");
        }
        assert!(rt.game.console_out.is_empty(), "looking at it runs no block: {:?}", rt.game.console_out);
        for (n, (id, list)) in [(body, Kind::Body), (noted, Kind::Container)].into_iter().enumerate() {
            let from = rt.game.events.len();
            // The first take: E's activation without the menu, the block and what it does.
            assert!(take_allowed(list, id, true, &mut sim, Some(&mut *rt)), "{list:?}: the block came to the search");
            assert_eq!(rt.game.console_out.len(), n + 1, "{list:?}: the block ran once: {:?}", rt.game.console_out);
            let opened: Vec<usize> = rt.game.events.iter().enumerate().skip(from).filter(|(_, e)| matches!(&e.kind, EventKind::Activated { reference, .. } if reference.0 == id)).map(|(i, _)| i).collect();
            assert_eq!(opened.len(), 1, "{list:?}: the block's Activate took the default action");
            assert!(rt.is_event_skipped(opened[0]), "{list:?}: which opens no menu over the list");
            // The showing's later takes send the activation's events only (#9036).
            assert!(take_allowed(list, id, false, &mut sim, Some(&mut *rt)));
            assert_eq!(rt.game.console_out.len(), n + 1, "{list:?}: not run again for the same list");
        }
        assert!(rt.game.console_out.iter().all(|l| l == "noted"), "{:?}", rt.game.console_out);
    }

    #[test]
    fn nothing_overlaps_in_either_font_with_any_columns() {
        assert_eq!(both_fonts().len(), 2, "the sharp font's metrics read");
        for (font, fonts) in both_fonts() {
            for bits in 0..16u8 {
                let c = Columns { weight: bits & 1 != 0, value: bits & 2 != 0, per_weight: bits & 4 != 0, chance: bits & 8 != 0 };
                let l = layout(&spec(c, rows()), &fonts, room());
                assert_eq!(overlaps(&l, &fonts), Vec::<String>::new(), "{font}, {c:?}");
                assert!(l.size.x <= room() + 0.01, "{font}, {c:?}: {} units wide passes the HUD's right edge ({})", l.size.x, room());
            }
            let empty = layout(&spec(Columns::default(), Vec::new()), &fonts, room());
            assert_eq!(overlaps(&empty, &fonts), Vec::<String>::new(), "{font}: an empty list");
            find(&empty, EMPTY);
        }
    }

    /// Third look (#2933): the keys' line centred under the box; a box no wider than its
    /// words is as wide as that line with the words' room (the name's start) on both sides.
    #[test]
    fn the_keys_are_centred_and_the_box_holds_them_with_room() {
        for (font, fonts) in both_fonts() {
            let short = Spec { title: "Box".into(), rows: vec![row("Gum", 1, true)], ..spec(Columns::default(), Vec::new()) };
            for (what, l) in [("short", layout(&short, &fonts, room())), ("wide", layout(&spec(ALL, rows()), &fonts, room()))] {
                let (first, last) = (find(&l, "E) Take"), find(&l, "T) Search"));
                let (before, after) = (first.x, l.size.x - (last.x + last.width));
                assert!((before - after).abs() < 0.01, "{font}, {what}: {before} before the keys, {after} after");
            }
            let l = layout(&short, &fonts, room());
            let (title, key) = (find(&l, "Box"), find(&l, "E) Take"));
            assert!((key.x - title.x).abs() < 0.01, "{font}: the narrowest box has the words' room before E: {} and {}", key.x, title.x);
        }
    }

    /// Second look (#2933): every line of words is one height, the rows', whatever its
    /// face; the words' capitals centred in it; the place ("3/8") and the heads bold and alike,
    /// the figures at their size.
    #[test]
    fn every_line_is_one_height_with_its_words_centred() {
        for (font, fonts) in both_fonts() {
            for c in [Columns::default(), ALL, Columns { chance: true, ..Columns::default() }] {
                let l = layout(&spec(c, rows()), &fonts, room());
                assert!(l.lines.iter().all(|r| (r.height() - LINE).abs() < 0.01), "{font}: every line {LINE} high");
                assert_eq!(l.lines.len(), 1 + usize::from(c.any()) + 6 + 1, "{font}, {c:?}: the name's, the heads', six rows', the keys'");
                for p in &l.pieces {
                    let line = l.lines.iter().find(|r| p.base > r.min.y && p.base <= r.max.y).unwrap_or_else(|| panic!("{font}: \"{}\" on no line", p.text));
                    let middle = p.base - cap(face(&fonts, p.which)) / 2.0;
                    assert!((middle - (line.min.y + line.max.y) / 2.0).abs() < 0.01, "{font}: \"{}\" not centred in its line", p.text);
                }
            }
            let l = layout(&spec(ALL, rows()), &fonts, room());
            let (title, head) = (find(&l, "Footlocker"), find(&l, WG));
            assert!(title.base < l.rule && head.base > l.rule + RULE, "{font}: the rule between the name and the heads");
            let place = find(&l, "3/8");
            assert_eq!((place.which, head.which), (Which::Head, Which::Head), "{font}");
            assert!(l.pieces.iter().filter(|p| p.text == "225").all(|p| p.which == Which::Small), "{font}: the figures in the small face");
            assert_eq!(fonts.head.font.size, fonts.small.font.size, "{font}: heads and figures one size");
        }
    }

    /// While the row says Sharp the name and its place are at the
    /// rows' size and bold (the heads' face: the rows' em and lines, the sharp font's bold),
    /// centred in a line of every line's height as a row's words are; nothing overlaps.
    #[test]
    fn the_sharp_name_is_in_the_rows_face() {
        for (font, fonts) in both_fonts() {
            let fonts = fonts.with_name_as_rows();
            // The heads' face: the rows' size; in the sharp font the same em, bold.
            assert_eq!(fonts.head.font.size, fonts.small.font.size, "{font}");
            if let (Some(head), Some(small)) = (&fonts.head.vector, &fonts.small.vector) {
                assert_eq!((head.em, head.weight, small.weight), (small.em, crate::vector_font::BOLD, crate::vector_font::REGULAR), "{font}");
            }
            for c in [Columns::default(), ALL] {
                let l = layout(&spec(c, rows()), &fonts, room());
                assert_eq!(overlaps(&l, &fonts), Vec::<String>::new(), "{font}, {c:?}");
                assert!(l.lines.iter().all(|r| (r.height() - LINE).abs() < 0.01), "{font}: every line {LINE} high");
                let (title, place, row) = (find(&l, "Footlocker"), find(&l, "3/8"), find(&l, "Test Pistol"));
                assert_eq!((title.which, place.which, row.which), (Which::Head, Which::Head, Which::Small), "{font}");
                // Measured in the face it is drawn in (the bold's advances).
                assert!((title.width - ink_width(&fonts.head, "Footlocker")).abs() < 0.01, "{font}");
                // As far under its line's top as a row's words under theirs.
                let top = |base: f32| l.lines.iter().find(|r| base > r.min.y && base <= r.max.y).unwrap().min.y;
                assert!((title.base - top(title.base) - (row.base - top(row.base))).abs() < 0.01, "{font}");
                assert!((place.base - title.base).abs() < 0.01, "{font}: the place on the name's line");
            }
        }
    }

    /// With Sharp on the frame is one vector drawing of the laid-out lines: the same
    /// rectangles, the corners' ticks sharing the lines' corners.
    #[test]
    fn the_sharp_frame_is_the_laid_out_lines() {
        for (font, fonts) in both_fonts() {
            let l = layout_on(&spec(ALL, rows()), &fonts, room(), 960.0 / (2160.0 * 0.5));
            let d = frame_drawing(&l);
            let lines: Vec<Rect> = l.bars.iter().filter(|b| b.ink == Ink::Frame).map(|b| b.rect).collect();
            assert_eq!(lines.len(), 6, "{font}");
            let drawn: Vec<Rect> = d.parts.iter().map(|p| match &p.form {
                crate::vector_hud::Form::Rect(r) => *r,
                _ => panic!("a line is a rectangle"),
            }).collect();
            assert_eq!(drawn, lines, "{font}: the geometry is the bars'");
            assert_eq!(d.size, Vec2::new(l.size.x, l.box_h));
            // Each tick starts on its line's corner.
            let (top, bottom) = (lines[0], lines[1]);
            assert_eq!((lines[2].min, lines[3].max.x, lines[3].min.y), (top.min, top.max.x, top.min.y), "{font}");
            assert_eq!((lines[4].max.y, lines[5].max), (bottom.max.y, bottom.max), "{font}");
        }
    }

    /// Fifth look (#2933): on screen, every bar's edge on a whole pixel, and the rows'
    /// box as many pixels from the frame's sides as from its bottom; the keys at the item
    /// names' size.
    #[test]
    fn the_rows_box_has_as_many_pixels_beside_it_as_under_it() {
        for (font, fonts) in both_fonts() {
            for px in [960.0 / 1080.0, 960.0 / 1440.0, 960.0 / (2160.0 * 0.7), 960.0 / (1080.0 * 0.5), 960.0 / (1600.0 * 0.9)] {
                let l = layout_on(&spec(ALL, rows()), &fonts, room(), px);
                let last = *l.bands.last().expect("rows");
                let frame = l.bars[1].rect.height();
                let (side, under) = (last.min.x - frame, l.box_h - frame - last.max.y);
                assert!((side - under).abs() < 1e-3, "{font}, {px}: {side} beside, {under} under");
                let on_grid = |v: f32| (v / px - (v / px).round()).abs() < 1e-2;
                for b in &l.bars {
                    let r = b.rect;
                    assert!(on_grid(r.min.x) && on_grid(r.min.y) && on_grid(r.max.x) && on_grid(r.max.y), "{font}, {px}: {r:?} off the pixels");
                }
            }
            let l = layout(&spec(ALL, rows()), &fonts, room());
            assert!(l.pieces.iter().filter(|p| p.text.contains(") ")).all(|p| p.which == Which::Small), "{font}: the keys in the names' face");
        }
    }

    /// The bug check before the pull request: a pocket list stays only while the pocket is
    /// one (its owner standing up, dying or waking makes another list or none).
    #[test]
    fn the_kind_follows_the_action() {
        assert_eq!(kind_of(&Action::Steal, false), Some(Kind::Pocket));
        assert_eq!(kind_of(&Action::Search, false), Some(Kind::Body));
        assert_eq!(kind_of(&Action::Open, true), Some(Kind::Container));
        assert_eq!(kind_of(&Action::Open, false), None, "a door is no container");
        assert_eq!(kind_of(&Action::Talk, false), None, "a pocket's owner who stood up");
    }

    /// The bug check: a list wider than its room (every column on a 5:4 screen with long
    /// keys) is drawn at a scale where it fits, never past the HUD's edge.
    #[test]
    fn a_list_too_wide_for_its_room_is_drawn_smaller_to_fit() {
        for (font, fonts) in both_fonts() {
            let room_at = |s: f32| widest(480.0 * 5.0 / 4.0 / s, crate::hud::RIGHT_EDGE_IN / s);
            let mut wide = spec(ALL, rows());
            wide.prompts = vec!["E) Tout prendre ici".into(), "R) Tout voler partout".into(), "T) Fouiller le conteneur".into()];
            let l = layout(&wide, &fonts, room_at(1.0));
            assert!(l.size.x > room_at(1.0) + 0.01, "{font}: the case is too wide at 100% ({} in {})", l.size.x, room_at(1.0));
            let s = fitted_scale(room_at(1.0), l.size.x, 1.0);
            assert!(s < 1.0, "{font}: drawn smaller");
            let fitted = layout(&wide, &fonts, room_at(s));
            assert!(fitted.size.x <= room_at(s) + 0.01, "{font}: {} units in a room of {} at {s}", fitted.size.x, room_at(s));
        }
    }

    /// The bug check: a container's long name is whole when the room allows it, however
    /// short its items' names.
    #[test]
    fn a_long_container_name_widens_the_box() {
        for (font, fonts) in both_fonts() {
            let mut long = spec(Columns::default(), vec![row("Pen", 1, true)]);
            long.title = "Block 21 Overseer's Footlocker".into();
            let l = layout(&long, &fonts, room());
            find(&l, "Block 21 Overseer's Footlocker");
            assert!(overlaps(&l, &fonts).is_empty(), "{font}: {:?}", overlaps(&l, &fonts));
        }
    }

    /// #6229: a long container name ("Meadow Raspberryade Crate") and the weight column's
    /// head stand on rows of their own, the rule between them, full or empty, in either font
    /// and with any columns; a name too long for the room gives way before the place.
    #[test]
    fn a_long_container_name_stays_clear_of_the_weight_head() {
        let names = ["Meadow Raspberryade Crate", "Meadow Raspberryade Crate of the Mojave Wasteland's Longest Names"];
        for (font, fonts) in both_fonts() {
            for name in names {
                for bits in 0..16u8 {
                    let c = Columns { weight: bits & 1 != 0, value: bits & 2 != 0, per_weight: bits & 4 != 0, chance: bits & 8 != 0 };
                    for rows in [rows(), Vec::new()] {
                        let mut s = spec(c, rows);
                        s.title = name.into();
                        let l = layout(&s, &fonts, room());
                        assert_eq!(overlaps(&l, &fonts), Vec::<String>::new(), "{font}, {name:?}, {c:?}");
                        let title = l.pieces.iter().find(|p| p.which == Which::Title).expect("the name");
                        let place = find(&l, &s.position);
                        let title_box = text_box(title, &fonts);
                        assert!(title_box.max.x <= text_box(place, &fonts).min.x, "{font}, {name:?}: the name ends before its place");
                        assert!(title_box.max.y <= l.rule, "{font}, {name:?}: the name above the rule");
                        if c.weight {
                            let wg = text_box(find(&l, WG), &fonts);
                            assert!(wg.min.y >= l.rule + RULE, "{font}, {name:?}, {c:?}: the weight head under the rule");
                            assert!(title_box.intersect(wg).is_empty(), "{font}, {name:?}, {c:?}");
                        }
                    }
                }
            }
        }
    }

    /// Sixth look (#2933): with columns, the names' head on their heads' line, where the
    /// names start; none without columns.
    #[test]
    fn the_item_head_stands_over_the_names() {
        for (font, fonts) in both_fonts() {
            let l = layout(&spec(ALL, rows()), &fonts, room());
            let (head, name, wg) = (find(&l, ITEM), find(&l, "Test Pistol"), find(&l, WG));
            assert!((head.x - name.x).abs() < 0.01, "{font}: the head where the names start");
            assert_eq!((head.base, head.which), (wg.base, Which::Head), "{font}: on the heads' line, in their face");
            assert_eq!((head.ink, wg.ink), (Ink::Head, Ink::Head), "{font}: the heads faint");
            let plain = layout(&spec(Columns::default(), rows()), &fonts, room());
            assert!(!plain.pieces.iter().any(|p| p.text == ITEM), "{font}: no heads' line without columns");
        }
    }

    /// Sixth look (#2933): a count never gives way, the name before it does; and a name
    /// that fits is never cut, at any pixel size.
    #[test]
    fn a_cut_name_keeps_its_count_and_a_fitting_one_is_not_cut() {
        for (font, fonts) in both_fonts() {
            let mut r = rows();
            r[0].name = "A very long item name that runs on and on past any list the HUD has room for".into();
            r[0].count = 6;
            let l = layout(&spec(ALL, r), &fonts, room());
            let cut = l.pieces.iter().find(|p| p.text.starts_with("A very")).expect("the long row");
            assert!(cut.text.ends_with("... (6)"), "{font}: {:?}", cut.text);
            assert_eq!(overlaps(&l, &fonts), Vec::<String>::new(), "{font}");
            let mut r = rows();
            r[0].name = "Meadow Raspberryade".into();
            r[0].count = 6;
            for px in [0.0, 960.0 / 1080.0, 960.0 / 1440.0, 960.0 / (2160.0 * 0.7), 960.0 / (1600.0 * 0.9), 960.0 / (1080.0 * 0.5)] {
                let l = layout_on(&spec(ALL, r.clone()), &fonts, room(), px);
                // Found whole: neither the name nor its count cut.
                find(&l, "Meadow Raspberryade (6)");
            }
        }
    }

    /// Step 10 (#2933) and long names: the list stops at the HUD's right edge and the
    /// name gives way.
    #[test]
    fn a_long_name_is_cut_at_the_huds_edge() {
        for (font, fonts) in both_fonts() {
            let mut r = rows();
            r[0].name = "A very long item name that runs on and on past any list the HUD has room for".into();
            let l = layout(&spec(ALL, r), &fonts, room());
            assert!((l.size.x - room()).abs() < 0.01, "{font}: as wide as it may be: {}", l.size.x);
            assert!(l.pieces.iter().any(|p| p.text.contains("...")), "{font}: cut with the mark");
            assert_eq!(overlaps(&l, &fonts), Vec::<String>::new(), "{font}");
            let fits = layout(&spec(Columns::default(), rows()), &fonts, room());
            for name in ["Test Pistol", "Lukewarm Water", "Broken Tile"] {
                find(&fits, name);
            }
        }
    }

    #[test]
    fn counts_stand_right_without_columns_and_beside_the_name_with_them() {
        for (font, fonts) in both_fonts() {
            let l = layout(&spec(Columns::default(), rows()), &fonts, room());
            let counts: Vec<&Piece> = l.pieces.iter().filter(|p| p.text.starts_with('(')).collect();
            assert_eq!(counts.len(), 4, "{font}: the four stacks' counts");
            let ends: Vec<f32> = counts.iter().map(|p| p.x + p.width).collect();
            assert!(ends.iter().all(|e| (e - ends[0]).abs() < 0.01), "{font}: the counts right-aligned: {ends:?}");
            find(&l, "Bandage");
            let with = layout(&spec(ALL, rows()), &fonts, room());
            find(&with, "Bandage (2)");
            assert!(!with.pieces.iter().any(|p| p.text == "(2)"), "{font}: no count column");
            for h in [WG, VAL, PER_WG] {
                let head = find(&with, h);
                let cells: Vec<&Piece> = with.pieces.iter().filter(|p| p.which == Which::Small && (p.x + p.width - head.x - head.width).abs() < 0.01).collect();
                assert_eq!(cells.len(), 6, "{font}: {h}'s figures right-aligned under it");
            }
        }
    }

    #[test]
    fn a_pocket_has_its_chance_and_no_take_all() {
        let pocket = spec(Columns { chance: true, ..Columns::default() }, rows());
        assert!(!pocket.prompts.iter().any(|p| p.contains(TAKE_ALL)));
        for (font, fonts) in both_fonts() {
            let l = layout(&pocket, &fonts, room());
            find(&l, CHANCE);
            assert_eq!(overlaps(&l, &fonts), Vec::<String>::new(), "{font}");
        }
    }

    #[test]
    fn value_per_weight() {
        assert_eq!(per_weight_text(Some(3.0), Some(225)), "75");
        assert_eq!(per_weight_text(Some(2.0), Some(5)), "2.5");
        assert_eq!(per_weight_text(None, Some(5)), "--");
        assert_eq!(per_weight_text(Some(1.0), None), "--");
    }

    #[test]
    fn quick_view_fits_above_health_at_independent_scales() {
        assert_eq!(card_vertical_fit(200.0, 1.0, 1.0), (1.0, -100.0));
        for (size, hud) in [(1.0, 1.0), (1.2, 0.8), (0.9, 1.25)] {
            let (scale, y) = card_vertical_fit(860.0, size, hud);
            assert!(scale <= size && y * scale >= -450.01);
            assert!((y + 860.0) * scale <= 480.0 - (crate::hud::MARGIN_Y + crate::hud::HP_PANEL.y) * hud - 15.99);
        }
    }

    #[test]
    fn quick_view_cnd_bar_stays_single_column_without_ammo() {
        use crate::pipboy::items::{FirstStat, Info};
        let melee = QuickViewCard {
            item: FormId(0x0000_4326),
            kind: Some(fnv_sim::forms::ItemKind::Weapon),
            name: "Combat Knife".into(),
            category: "WEAPON",
            model: None,
            info: Info {
                first: Some((FirstStat::Damage, "DAM", "9".into())),
                weight: Some("1.00".into()),
                value: Some("75".into()),
                strength: Some(3),
                condition: Some(0.9),
                beside: None,
                effects: None,
                ammo_effects: false,
                dps: Some("39".into()),
                badge: None,
                skill_req: Some(0),
                mod_hint: false,
            },
        };
        let ranged = QuickViewCard {
            item: FormId(0x0017_8DB2),
            kind: Some(fnv_sim::forms::ItemKind::Weapon),
            name: "Silenced .22 Pistol".into(),
            category: "WEAPON",
            model: None,
            info: Info { beside: Some("22LR (0/0)".into()), ..melee.info.clone() },
        };
        let fonts = both_fonts().into_iter().next().unwrap().1;
        for layout in [CardLayout::Header, CardLayout::Compact] {
            let lm = layout_item_card(&melee, layout, &fonts, 500.0, 0.0);
            let lr = layout_item_card(&ranged, layout, &fonts, 500.0, 0.0);
            let bar_w = |l: &Laid| {
                l.bars
                    .iter()
                    .find(|b| b.ink == Ink::Dim && (b.rect.height() - 20.0).abs() < 1.0)
                    .expect("CND meter background bar")
                    .rect
                    .width()
            };
            let mw = bar_w(&lm);
            let rw = bar_w(&lr);
            assert!((mw - rw).abs() < 0.5, "layout={layout:?}: melee CND bar ({mw}) should match ranged ({rw})");
            assert!(mw < lm.size.x * 0.35, "layout={layout:?}: CND bar ({mw}) must stay within one column of {}", lm.size.x);
        }
    }

    #[test]
    fn quick_view_layout_selects_contextual_presentation() {
        use crate::pipboy::items::{FirstStat, Info};
        use fnv_sim::forms::ItemKind;

        let cap = Info { weight: None, value: Some("1".into()), ..Info::default() };
        assert_eq!(quick_view_layout(FormId(0x0000_000F), Some(ItemKind::Misc), &cap, false, false), None, "Bottle Caps hidden in Quick Loot");
        assert_eq!(quick_view_layout(FormId(0x0000_000F), Some(ItemKind::Misc), &cap, true, false), None, "Bottle Caps hidden in world");

        let key = Info::default();
        assert_eq!(quick_view_layout(FormId(0x100), Some(ItemKind::Key), &key, false, false), None, "Keys hidden");
        assert_eq!(quick_view_layout(FormId(0x101), Some(ItemKind::Note), &key, false, false), None, "Notes hidden");

        let battery = Info { weight: Some("10.00".into()), value: Some("75".into()), ..Info::default() };
        assert_eq!(quick_view_layout(FormId(0x102), Some(ItemKind::Misc), &battery, false, false), Some(CardLayout::Compact), "Weighted junk Compact in Quick Loot without WT+VAL columns");
        assert_eq!(quick_view_layout(FormId(0x102), Some(ItemKind::Misc), &battery, false, true), None, "Weighted junk hidden in Quick Loot when WT+VAL columns are both on");
        assert_eq!(quick_view_layout(FormId(0x102), Some(ItemKind::Misc), &battery, true, false), None, "WG/VAL-only junk hidden on world items");

        let prewar_money = Info { weight: None, value: Some("10".into()), ..Info::default() };
        assert_eq!(quick_view_layout(FormId(0x103), Some(ItemKind::Misc), &prewar_money, false, false), Some(CardLayout::Compact), "Valuable weightless item (>1 cap) Compact in Quick Loot");
        assert_eq!(quick_view_layout(FormId(0x103), Some(ItemKind::Misc), &prewar_money, false, true), None, "Pre-war money hidden in Quick Loot when WT+VAL columns are both on");
        assert_eq!(quick_view_layout(FormId(0x104), Some(ItemKind::Misc), &cap, false, false), None, "Weightless 1-cap item hidden");

        let stim = Info { weight: None, value: Some("75".into()), effects: Some("HP +50".into()), ..Info::default() };
        assert_eq!(quick_view_layout(FormId(0x105), Some(ItemKind::Aid), &stim, true, false), Some(CardLayout::EffectsOnly), "World Stimpak collapses to EffectsOnly strip");
        assert_eq!(quick_view_layout(FormId(0x105), Some(ItemKind::Aid), &stim, false, false), Some(CardLayout::Compact), "Quick Loot Aid without WT+VAL uses Compact");
        assert_eq!(quick_view_layout(FormId(0x105), Some(ItemKind::Aid), &stim, false, true), Some(CardLayout::EffectsOnly), "Quick Loot Aid with WT+VAL collapses to EffectsOnly");

        let ammo_special = Info { weight: Some("0.05".into()), value: Some("2".into()), effects: Some("Damage x1.25\nDT -5".into()), ammo_effects: true, ..Info::default() };
        assert_eq!(quick_view_layout(FormId(0x107), Some(ItemKind::Ammo), &ammo_special, true, false), Some(CardLayout::EffectsOnly), "Special ammo collapses to EffectsOnly on world items");

        let gun = Info { first: Some((FirstStat::Damage, "DAM", "10".into())), ..Info::default() };
        assert_eq!(quick_view_layout(FormId(0x106), Some(ItemKind::Weapon), &gun, true, false), Some(CardLayout::Header), "World weapon uses Header");
        assert_eq!(quick_view_layout(FormId(0x106), Some(ItemKind::Weapon), &gun, false, false), Some(CardLayout::Compact), "Quick Loot weapon uses Compact");
    }

    #[test]
    fn quick_view_narrow_cell_fits_long_label_and_unbreakable_value() {
        use crate::pipboy::items::{FirstStat, Info};
        let crit = QuickViewCard {
            item: FormId(0x108),
            kind: Some(fnv_sim::forms::ItemKind::Weapon),
            name: "Test Rifle".into(),
            category: "WEAPON",
            model: None,
            info: Info {
                first: Some((FirstStat::Damage, "CRIT %", "15%".into())),
                weight: Some("3.50".into()),
                value: Some("250".into()),
                ..Info::default()
            },
        };
        let tight = QuickViewCard {
            info: Info {
                first: Some((FirstStat::Damage, "LONGSTAT", "1234567890".into())),
                ..crit.info.clone()
            },
            ..crit.clone()
        };
        for (_, fonts) in both_fonts() {
            let lc = layout_item_card(&crit, CardLayout::Compact, &fonts, 500.0, 0.0);
            assert!(overlaps(&lc, &fonts).is_empty(), "tight 1-col crit cell must not overlap: {:?}", overlaps(&lc, &fonts));
            assert!(lc.pieces.iter().any(|p| p.text == "CRIT %"), "CRIT % label preserved: {:?}", lc.pieces.iter().map(|p| &p.text).collect::<Vec<_>>());
            assert!(lc.pieces.iter().any(|p| p.text == "15%"), "15% value preserved: {:?}", lc.pieces.iter().map(|p| &p.text).collect::<Vec<_>>());

            for max_w in [500.0, 300.0] {
                let laid = layout_item_card(&tight, CardLayout::Compact, &fonts, max_w, 0.0);
                assert!(overlaps(&laid, &fonts).is_empty(), "narrow cell (max_w={max_w}) must not overlap or overflow: {:?}", overlaps(&laid, &fonts));
                assert!(
                    laid.pieces.len() >= 6,
                    "unbreakable value in narrow cell (max_w={max_w}) must not disappear: {:?}",
                    laid.pieces.iter().map(|p| &p.text).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn empty_targets_are_not_shown_by_quick_loot() {
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        let text = |sig: &[u8; 4], s: &str| sub(sig, [s.as_bytes(), &[0]].concat());
        let play = play_over(&[
            top(b"NPC_", &record(b"NPC_", 0, 7, &[text(b"EDID", "Player")])),
            top(b"CONT", &record(b"CONT", 0, 0x810, &[text(b"EDID", "EmptyTrunk")])),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let rt = scripts.rt.as_mut().unwrap();
        let t = crate::activate::Targeted {
            form_id: 0x810,
            name: "Trunk".into(),
            action: Action::Open,
            distance: 50.0,
            source: crate::activate::pick::Source::Collision,
            crime: false,
            empty: true,
            through: None,
        };
        assert_eq!(wanted(&t, true, &mut rt.game), None, "empty container falls back to native [Empty] prompt");
    }

    #[test]
    fn emptied_target_is_listed_again_once_filled_or_after_leave_play() {
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        let text = |sig: &[u8; 4], s: &str| sub(sig, [s.as_bytes(), &[0]].concat());
        let play = play_over(&[
            top(b"NPC_", &record(b"NPC_", 0, 7, &[text(b"EDID", "Player")])),
            top(b"CONT", &record(b"CONT", 0, 0x810, &[text(b"EDID", "Trunk")])),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let rt = scripts.rt.as_mut().unwrap();

        let mut target = crate::activate::Targeted {
            form_id: 0x810,
            name: "Trunk".into(),
            action: Action::Open,
            distance: 50.0,
            source: crate::activate::pick::Source::Collision,
            crime: false,
            empty: true,
            through: None,
        };

        // Emptied container stays suppressed while `t.empty` is true.
        let mut empty_on = Some(target.form_id);
        clear_stale_empty_on(&mut empty_on, Some(&target));
        assert_eq!(empty_on, Some(target.form_id));
        assert_eq!(wanted(&target, true, &mut rt.game), None);

        // Once filled again (by menu, script, or co-op player), `t.empty` flips false,
        // `empty_on` clears immediately, and Quick Loot wants the container again.
        target.empty = false;
        clear_stale_empty_on(&mut empty_on, Some(&target));
        assert_eq!(empty_on, None);
        assert_eq!(wanted(&target, true, &mut rt.game), Some(Kind::Container));

        // Pockets do not set `t.empty`, so `empty_on` holds while the crosshair stays on
        // the same target, and clears when looking away or leaving play.
        let pocket = crate::activate::Targeted {
            form_id: 0x811,
            name: "Wastelander".into(),
            action: Action::Steal,
            distance: 50.0,
            source: crate::activate::pick::Source::Collision,
            crime: true,
            empty: false,
            through: None,
        };
        let mut ql = QuickLoot { empty_on: Some(pocket.form_id), ..QuickLoot::default() };
        clear_stale_empty_on(&mut ql.empty_on, Some(&pocket));
        assert_eq!(ql.empty_on, Some(pocket.form_id));
        let mut app = App::new();
        app.insert_resource(ql);
        app.add_systems(Update, leave_play);
        app.update();
        assert_eq!(app.world().resource::<QuickLoot>().empty_on, None);
    }

    /// #11212: with the HUD hidden by `tm`, ToggleMenus or the Show/Hide HUD key the list is
    /// closed (no list, no keys held: [`follow`]); shown again, it is back.
    #[test]
    fn a_hidden_hud_closes_the_list_and_frees_its_keys() {
        use crate::free_cam::MenusHidden;
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        let text = |sig: &[u8; 4], s: &str| sub(sig, [s.as_bytes(), &[0]].concat());
        let play = play_over(&[
            top(b"NPC_", &record(b"NPC_", 0, 7, &[text(b"EDID", "Player")])),
            top(b"CONT", &record(b"CONT", 0, 0x810, &[text(b"EDID", "HiddenHudTrunk")])),
            top(b"MISC", &record(b"MISC", 0, 0x812, &[text(b"EDID", "HiddenHudTin"), text(b"FULL", "Tin"), sub(b"DATA", vec![0; 8])])),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let mut sim = SimState::new(play.lo, play.schema, play.index);
        let placed = crate::script::with_world(scripts.rt.as_mut().unwrap(), &mut sim, |rt| {
            rt.game.run_query("ref r\nBegin Function {}\nlet r := player.PlaceAtMe HiddenHudTrunk\nr.AddItem HiddenHudTin 1\nSetFunctionValue r\nEnd", default()).unwrap()
        });
        let fnv_script::vm::XVal::Ref(trunk) = placed else { panic!("trunk") };
        let target = crate::activate::Targeted {
            form_id: trunk,
            name: "Trunk".into(),
            action: Action::Open,
            distance: 50.0,
            source: crate::activate::pick::Source::Collision,
            crime: false,
            empty: false,
            through: None,
        };
        switch_on_for_tests();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<crate::bindings::Bindings>()
            .init_resource::<AccumulatedMouseScroll>()
            .init_resource::<QuickLoot>()
            .init_resource::<MenusHidden>()
            .insert_resource(Target(Some(target)))
            .insert_resource(sim)
            .insert_resource(scripts)
            .add_message::<crate::crime::ItemsTaken>()
            .add_message::<crate::pickpocket::Pickpocketed>()
            .add_message::<RefChanged>()
            .add_message::<crate::ui_sounds::UiSound>()
            .add_systems(Update, follow);
        app.update();
        assert!(app.world().resource::<QuickLoot>().shown.is_some());
        app.world_mut().resource_mut::<MenusHidden>().0 = true;
        app.update();
        assert!(app.world().resource::<QuickLoot>().shown.is_none());
        app.world_mut().resource_mut::<MenusHidden>().0 = false;
        app.update();
        assert!(app.world().resource::<QuickLoot>().shown.is_some());
    }

    /// #11172: Hidden After Loading with none of the key's parts chosen hides nothing, so the
    /// list still opens after a load; with a part hidden it does not.
    #[test]
    fn hidden_after_loading_stops_the_list_only_when_a_part_is_hidden() {
        use crate::hud::HudHidden;
        use crate::script::ScriptState;
        use crate::script_draw::tests::{play_over, record, sub, top};
        use crate::tweaks::{TweakSettings, HIDE_HUD_SAVE_HOOK};
        use bevy::input::mouse::AccumulatedMouseScroll;
        use fnv_script::vm::XVal;
        let edid = |s: &str| sub(b"EDID", [s.as_bytes(), &[0]].concat());
        let play = play_over(&[
            top(b"NPC_", &record(b"NPC_", 0, 7, &[edid("Player")])),
            top(b"CONT", &record(b"CONT", 0, 0x810, &[edid("QuickLootHudTrunk")])),
            top(b"MISC", &record(b"MISC", 0, 0x812, &[edid("QuickLootHudTin"), sub(b"FULL", b"Tin\0".to_vec()), sub(b"DATA", vec![0; 8])])),
        ]);
        let mut scripts = ScriptState::over_plugins(play.lo.plugins);
        let mut sim = SimState::new(play.lo, play.schema, play.index);
        let placed = crate::script::with_world(scripts.rt.as_mut().unwrap(), &mut sim, |rt| {
            rt.game.run_query("ref r\nBegin Function {}\nlet r := player.PlaceAtMe QuickLootHudTrunk\nr.AddItem QuickLootHudTin 1\nSetFunctionValue r\nEnd", default()).unwrap()
        });
        let XVal::Ref(trunk) = placed else { panic!("trunk") };
        let target = crate::activate::Targeted {
            form_id: trunk,
            name: "Trunk".into(),
            action: Action::Open,
            distance: 50.0,
            source: crate::activate::pick::Source::Collision,
            crime: false,
            empty: false,
            through: None,
        };
        let was = ON.swap(true, Ordering::Relaxed);
        let mut app = App::new();
        app.add_message::<crate::crime::ItemsTaken>()
            .add_message::<crate::pickpocket::Pickpocketed>()
            .add_message::<RefChanged>()
            .add_message::<crate::ui_sounds::UiSound>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<crate::bindings::Bindings>()
            .init_resource::<AccumulatedMouseScroll>()
            .init_resource::<Time>()
            .init_resource::<QuickLoot>()
            .insert_resource(Target(Some(target)))
            .insert_resource(sim)
            .insert_resource(scripts)
            .insert_resource(TweakSettings { hide_hud_on_load: true, ..default() })
            .insert_resource(HudHidden::default())
            .add_systems(Update, follow);
        (HIDE_HUD_SAVE_HOOK.load)(app.world_mut(), &serde_json::Value::Bool(true));
        app.update();
        assert!(app.world().resource::<HudHidden>().on, "the load hides the key's parts");
        assert!(app.world().resource::<QuickLoot>().shown.is_some(), "no part is chosen, so nothing is hidden");
        app.world_mut().resource_mut::<HudHidden>().needs = true;
        app.update();
        assert!(app.world().resource::<QuickLoot>().shown.is_none(), "a part is hidden, and the list with it");
        ON.store(was, Ordering::Relaxed);
    }

    #[test]
    fn quick_use_leaves_worn_apparel_on() {
        use crate::sim::test_world::{item_base, sim};
        let id = FormId(0x810);
        let mut base = item_base(id.0);
        let BaseData::Item(item) = &mut base.data else { unreachable!() };
        item.kind = fnv_sim::forms::ItemKind::Armor;
        item.armor_dt = Some(0.0);
        let mut sim = sim(vec![base], Vec::new());
        assert_eq!(row_quick_use(id, &mut sim), Some("Equip"));
        let inv = sim.world.inventory_mut(FormId::PLAYER_REF).unwrap();
        inv.add(id, 2);
        assert!(inv.set_equipped(id));
        assert_eq!(row_quick_use(id, &mut sim), None);
        assert!(sim.world.inventory_mut(FormId::PLAYER_REF).unwrap().is_equipped(id));
    }

    #[test]
    fn quick_use_verb_matches_bquickuse_rules() {
        use fnv_sim::forms::{Item, ItemKind};
        let item = |kind: ItemKind, armor_dt: Option<f32>| {
            let mut it = Item::minimal(kind, None, None);
            it.armor_dt = armor_dt;
            it
        };
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Weapon, None)), Some("Equip"));
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Aid, None)), Some("Use"));
        let mut book = item(ItemKind::Book, None);
        assert_eq!(crate::activate::quick_use_verb(&book), None);
        book.teaches = Some(32);
        assert_eq!(crate::activate::quick_use_verb(&book), Some("Use"));
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Armor, None)), Some("Equip"));
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Armor, Some(0.0))), Some("Equip"));
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Armor, Some(6.0))), None);
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Ammo, None)), None);
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Misc, None)), None);
        assert_eq!(crate::activate::quick_use_verb(&item(ItemKind::Key, None)), None);
    }
}
