//! What a co-op guest's own items and mods do to its things stays in its save, and what the
//! story's scripts do is undone there (`fnv_game::coop_story`, docs/design/coop-save.md §5,
//! #11358). One made-up plugin, loaded under a mod's name or an official master's. No game data.

use crate::common::{group, record, script, sub, tes4, top, u32s, unit, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::coop_story::{CoopStory, HandOut, HandOutKind};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::inventory::Extra;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const CELL: u32 = 0x900;
const CRATE: u32 = 0x901;
const CRATE_REF: u32 = 0x910;
const QUEST: u32 = 0x920;
const S_GIVE: u32 = 0x930;
const S_CASE: u32 = 0x931;
const S_BOTTLE: u32 = 0x932;
const BOTTLE_EFFECT: u32 = 0x940;
const BIT: u32 = 0xA00;
const PART: u32 = 0xA01;
const CASING: u32 = 0xA02;
/// Gives 25 casings and takes itself away when it is added.
const CASE: u32 = 0xA03;
const CAP: u32 = 0xA04;
/// An ingestible whose effect script gives a cap.
const BOTTLE: u32 = 0xA05;
const PERK: u32 = 0xB00;

const MOD: &str = "OwnTools.esm";
const OFFICIAL: &str = "FalloutNV.esm";

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

/// A script compiled from its source at load. `kind`: 0 an object's, 0x100 an effect's.
fn source_script(id: u32, kind: u16, name: &str, body: &str) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", z(name))];
    subs.extend(unit(kind, &script(&[(0, None, Vec::new())]), &[(1, "sSource", 0)], &[]));
    subs.push(sub(b"SCTX", format!("scn {name}\nstring_var sSource\n{body}").into_bytes()));
    record(b"SCPT", 0, id, &subs)
}

fn fixture(plugin: &str) -> Fixture {
    let misc = |id: u32, name: &str, script: Option<u32>| {
        let mut subs = vec![sub(b"EDID", z(name)), sub(b"DATA", u32s(&[1, 0]))];
        subs.extend(script.map(|s| sub(b"SCRI", u32s(&[s]))));
        record(b"MISC", 0, id, &subs)
    };
    // A base effect of the Script archetype, and an ingestible with it, without a duration.
    let mut effect = vec![0; 72];
    effect[8..12].copy_from_slice(&S_BOTTLE.to_le_bytes());
    effect[64..68].copy_from_slice(&(fnv_game::data::ARCHETYPE_SCRIPT as u32).to_le_bytes());
    let bottle = [
        sub(b"EDID", z("OwnBottle")),
        sub(b"DATA", vec![0; 4]),
        sub(b"ENIT", vec![0; 20]),
        sub(b"EFID", u32s(&[BOTTLE_EFFECT])),
        sub(b"EFIT", u32s(&[0, 0, 0, 0, u32::MAX])),
    ];
    let crate_ref = record(b"REFR", 0x400, CRATE_REF, &[sub(b"EDID", z("OwnCrateRef")), sub(b"NAME", u32s(&[CRATE])), sub(b"DATA", vec![0; 24])]);
    let cell = [record(b"CELL", 0, CELL, &[sub(b"EDID", z("OwnRoom")), sub(b"DATA", vec![1])]), group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 8, &crate_ref))].concat();
    let bytes = [
        tes4(),
        top(
            b"SCPT",
            &[
                source_script(S_GIVE, 0, "OwnGive", "Begin Function {}\nplayer.AddItem OwnPart 5\nEnd\n"),
                source_script(S_CASE, 0, "OwnCaseScript", "Begin OnAdd player\nplayer.AddItem OwnCasing 25\nRemoveMe\nEnd\n"),
                source_script(S_BOTTLE, 0x100, "OwnBottleScript", "Begin ScriptEffectStart\nplayer.AddItem OwnCap 1\nEnd\n"),
            ]
            .concat(),
        ),
        top(b"NPC_", &record(b"NPC_", 0, 7, &[sub(b"EDID", z("Player"))])),
        top(b"CONT", &record(b"CONT", 0, CRATE, &[sub(b"EDID", z("OwnCrate")), sub(b"DATA", vec![0; 5])])),
        top(
            b"MISC",
            &[misc(BIT, "OwnBit", None), misc(PART, "OwnPart", None), misc(CASING, "OwnCasing", None), misc(CASE, "OwnCase", Some(S_CASE)), misc(CAP, "OwnCap", None)].concat(),
        ),
        top(b"MGEF", &record(b"MGEF", 0, BOTTLE_EFFECT, &[sub(b"EDID", z("OwnBottleEffect")), sub(b"DATA", effect)])),
        top(b"ALCH", &record(b"ALCH", 0, BOTTLE, &bottle)),
        top(b"PERK", &record(b"PERK", 0, PERK, &[sub(b"EDID", z("OwnPerk")), sub(b"FULL", z("Own")), sub(b"DATA", vec![0, 1, 1, 1, 0])])),
        top(b"QUST", &record(b"QUST", 0, QUEST, &[sub(b"EDID", z("OwnQuest")), sub(b"DATA", vec![0; 8])])),
        top(b"CELL", &group([0; 4], 2, &group([0; 4], 3, &cell))),
    ]
    .concat();
    let plugins = [Plugin::parse(&bytes, plugin.into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalogue = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    Fixture { data, forms, refs }
}

/// A guest with 20 bits of its own.
fn guest(f: &Fixture) -> Game<'_> {
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    g.coop_guest = true;
    g.world.add_item(FormId::PLAYER_REF, FormId(BIT), 20).unwrap();
    g
}

/// `body` run by an event handler a mod set.
fn handler(g: &mut Game, body: &str) {
    g.run_source(&format!("SetEventHandlerAlt \"OwnUse\" (begin function {{}}\n{body}\nend)"), RunCtx::default()).unwrap();
    g.run_source("DispatchEventAlt \"OwnUse\"", RunCtx::default()).unwrap();
}

/// `body` run by a quest.
fn quest(g: &mut Game, body: &str) {
    g.run_source(body, RunCtx { quest: Some(FormId(QUEST)), ..RunCtx::default() }).unwrap();
}

fn carried(g: &mut Game, item: u32) -> i32 {
    g.world.item_count(FormId::PLAYER_REF, FormId(item)).unwrap()
}

/// How many of `item` the guest's own save holds.
fn saved(g: &Game, item: u32) -> i32 {
    let mut s = g.snapshot();
    g.coop_story_to_undo().undo_on(&mut s);
    s.sim.refs.get(&FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()).map_or(0, |i| i.count(FormId(item)))
}

fn recorded(g: &Game) -> Vec<(u32, i32)> {
    let mut items: Vec<_> = g.coop_story.items.iter().map(|(i, _, n)| (i.0, *n)).collect();
    items.sort_unstable();
    items
}

const SWAP: &str = "player.RemoveItem OwnBit 4\nplayer.AddItem OwnPart 5\nplayer.AddPerk OwnPerk";

#[test]
fn what_a_mods_handler_uses_up_and_makes_stays_in_the_guests_save() {
    let f = fixture(MOD);
    let mut g = guest(&f);
    handler(&mut g, SWAP);
    assert_eq!((carried(&mut g, BIT), carried(&mut g, PART)), (16, 5));
    assert!(g.coop_story.is_empty(), "{:?}", g.coop_story);
    assert_eq!((saved(&g, BIT), saved(&g, PART)), (16, 5));
}

#[test]
fn what_a_quest_takes_and_gives_is_undone_in_the_guests_save() {
    let f = fixture(MOD);
    let mut g = guest(&f);
    quest(&mut g, SWAP);
    assert_eq!((carried(&mut g, BIT), carried(&mut g, PART)), (16, 5));
    assert_eq!(recorded(&g), [(BIT, -4), (PART, 5)]);
    assert_eq!(g.coop_story.perks.get(&FormId(PERK)), Some(&0));
    assert_eq!((saved(&g, BIT), saved(&g, PART)), (20, 0));
}

#[test]
fn an_official_script_is_the_storys_whoever_calls_it_and_a_mods_is_not() {
    for (plugin, kept) in [(OFFICIAL, 0), (MOD, 5)] {
        let f = fixture(plugin);
        let mut g = guest(&f);
        handler(&mut g, "Call OwnGive");
        assert_eq!(carried(&mut g, PART), 5, "{plugin}");
        assert_eq!(saved(&g, PART), kept, "{plugin}");
    }
}

#[test]
fn a_call_the_story_puts_off_is_still_the_storys() {
    let f = fixture(MOD);
    for (story, kept) in [(true, 0), (false, 5)] {
        let mut g = guest(&f);
        let later = "CallAfterFrames 1 OwnGive";
        if story { quest(&mut g, later) } else { handler(&mut g, later) }
        assert_eq!(carried(&mut g, PART), 0);
        g.tick();
        assert_eq!((carried(&mut g, PART), saved(&g, PART)), (5, kept), "story {story}");
    }
}

/// The effect of a drink of an official plugin, as Nuka-Cola's.
#[test]
fn the_cap_of_a_bottle_the_guest_drank_stays_in_its_save() {
    let f = fixture(OFFICIAL);
    let mut g = guest(&f);
    g.world.add_item(FormId::PLAYER_REF, FormId(BOTTLE), 1).unwrap();
    g.consume(FormId::PLAYER_REF, FormId(BOTTLE)).unwrap();
    assert_eq!((carried(&mut g, BOTTLE), carried(&mut g, CAP)), (0, 1));
    assert!(g.coop_story.is_empty(), "{:?}", g.coop_story);
    assert_eq!((saved(&g, BOTTLE), saved(&g, CAP)), (0, 1));
}

/// An item that turns into others when it is added, of an official plugin: found by the
/// guest it is its own; given by a quest, what it gave is taken back once.
#[test]
fn what_an_item_gives_as_it_is_added_is_counted_once() {
    let f = fixture(OFFICIAL);
    let mut g = guest(&f);
    handler(&mut g, "player.AddItem OwnCase 1");
    assert_eq!((carried(&mut g, CASE), carried(&mut g, CASING)), (0, 25));
    assert!(g.coop_story.is_empty(), "{:?}", g.coop_story);
    quest(&mut g, "player.AddItem OwnCase 1");
    assert_eq!((carried(&mut g, CASE), carried(&mut g, CASING)), (0, 50));
    assert_eq!(recorded(&g), [(CASING, 25)]);
    assert_eq!((saved(&g, CASE), saved(&g, CASING)), (0, 25), "the guest's own 25 stay");
}

#[test]
fn a_mod_that_takes_everything_costs_the_guest_nothing() {
    let f = fixture(MOD);
    let mut g = guest(&f);
    handler(&mut g, "player.RemoveAllItems OwnCrateRef");
    assert_eq!((carried(&mut g, BIT), saved(&g, BIT)), (0, 20));
    // What comes back with it, and was in the crate before, is the guest's: no gift.
    g.world.add_item(FormId(CRATE_REF), FormId(PART), 3).unwrap();
    // (The first handler runs again before this one, with nothing left to take.)
    handler(&mut g, "OwnCrateRef.RemoveAllItems player");
    assert_eq!((carried(&mut g, BIT), carried(&mut g, PART)), (20, 3));
    assert!(g.coop_story.is_empty(), "{:?}", g.coop_story);
    assert_eq!((saved(&g, BIT), saved(&g, PART)), (20, 3));
}

/// A mod that puts everything away and returns it item by item leaves the guest its things
/// once.
#[test]
fn what_a_mod_returns_another_way_is_there_once() {
    let f = fixture(MOD);
    let mut g = guest(&f);
    handler(&mut g, "player.RemoveAllItems OwnCrateRef");
    handler(&mut g, "player.AddItem OwnBit 20");
    assert_eq!((carried(&mut g, BIT), saved(&g, BIT)), (20, 20));
    assert!(g.coop_story.is_empty(), "{:?}", g.coop_story);
}

/// A perk or spell a mod's handler gives for a while and its quest ends is not given back in
/// the save, nor is one the handler ends and the quest gives again taken.
#[test]
fn a_perk_a_handler_and_a_quest_change_in_turn_is_as_it_was() {
    let perk = FormId(PERK);
    let saved = |g: &Game| {
        let mut s = g.snapshot();
        g.coop_story_to_undo().undo_on(&mut s);
        s.player.perks.get(&perk).copied().unwrap_or(0)
    };
    let f = fixture(MOD);
    let (give, take) = ("player.AddPerk OwnPerk", "player.RemovePerk OwnPerk");
    let mut g = guest(&f);
    handler(&mut g, give);
    assert_eq!(saved(&g), 1, "the handler's alone stays");
    quest(&mut g, take);
    assert_eq!(saved(&g), 0);
    quest(&mut g, give);
    assert_eq!(saved(&g), 1);
    let mut g = guest(&f);
    g.player.perks.insert(perk, 1);
    handler(&mut g, take);
    quest(&mut g, give);
    assert_eq!(saved(&g), 1);
    let mut g = guest(&f);
    quest(&mut g, give);
    handler(&mut g, take);
    quest(&mut g, give);
    assert_eq!(saved(&g), 0, "the story's gift is undone");
}

#[test]
fn a_spell_a_handler_and_a_quest_change_in_turn_is_as_it_was() {
    let spell = FormId(0xB10);
    let mut s = CoopStory::default();
    s.own_spell(spell, true);
    s.record_spell(spell, false);
    let f = fixture(MOD);
    let g = guest(&f);
    let mut snap = g.snapshot();
    snap.extra.entry(FormId::PLAYER_REF).or_default();
    s.undo_on(&mut snap);
    assert!(snap.extra[&FormId::PLAYER_REF].spells.is_empty());
    let mut s = CoopStory::default();
    s.record_spell(spell, false);
    s.undo_on(&mut snap);
    assert_eq!(snap.extra[&FormId::PLAYER_REF].spells, [spell]);
}

#[test]
fn the_extenders_item_functions_are_undone_with_the_rest_of_a_quest() {
    let f = fixture(MOD);
    let mut g = guest(&f);
    quest(&mut g, "player.RemoveItemTarget OwnBit OwnCrateRef 4\nplayer.AddItemAlt OwnPart 5");
    assert_eq!((carried(&mut g, BIT), carried(&mut g, PART)), (16, 5));
    assert_eq!(recorded(&g), [(BIT, -4), (PART, 5)]);
    assert_eq!((saved(&g, BIT), saved(&g, PART)), (20, 0));
    // What goes back is no longer owed.
    quest(&mut g, "OwnCrateRef.RemoveItemTarget OwnBit player 4");
    assert_eq!(recorded(&g), [(PART, 5)]);
    assert_eq!((saved(&g, BIT), saved(&g, PART)), (20, 0));
}

#[test]
fn what_the_guests_mod_uses_up_of_the_storys_gift_is_not_taken_from_its_own() {
    let f = fixture(MOD);
    let mut g = guest(&f);
    quest(&mut g, "player.AddItem OwnBit 5");
    handler(&mut g, "player.RemoveItem OwnBit 2");
    assert_eq!((carried(&mut g, BIT), recorded(&g)), (23, vec![(BIT, 3)]));
    assert_eq!(saved(&g, BIT), 20);
    // In another condition than the gift it still counts against it.
    let worn = Extra { condition: Some(0.5), ..Extra::default() };
    g.coop_story.used_own(&[(FormId(BIT), worn, 1)], &[]);
    assert_eq!(recorded(&g), [(BIT, 2)]);
}

/// The same for what the host's quest handed out, which is recorded apart.
#[test]
fn what_the_guests_mod_uses_up_of_a_hand_out_is_not_taken_from_its_own() {
    let f = fixture(MOD);
    let mut g = guest(&f);
    g.world.add_item(FormId::PLAYER_REF, FormId(BIT), 5).unwrap();
    g.coop_story.record_hand_out(HandOut { item: FormId(BIT), count: 5, kind: HandOutKind::Item, quest: Some(FormId(QUEST)), stage: Some(10) });
    handler(&mut g, "player.RemoveItem OwnBit 2");
    assert_eq!((carried(&mut g, BIT), saved(&g, BIT)), (23, 20));
}
