//! `AddItemAlt` `noMessage` flag: emits `EventKind::ItemAdded` with `silent: false`
//! when `noMessage` is omitted or `0`, and `silent: true` when `noMessage != 0`.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::trace::EventKind;
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const ITEM_MISC: u32 = 0x0000_0F40;
const ITEM_WEAP: u32 = 0x0000_0F41;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let misc = record(b"MISC", 0, ITEM_MISC, &[sub(b"EDID", z("OwnAddAltMisc")), sub(b"FULL", z("Own Misc"))]);
    let mut weap_data = vec![0u8; 15];
    weap_data[0..4].copy_from_slice(&10u32.to_le_bytes()); // value
    weap_data[4..8].copy_from_slice(&100u32.to_le_bytes()); // health
    let weap = record(
        b"WEAP",
        0,
        ITEM_WEAP,
        &[sub(b"EDID", z("OwnAddAltWeap")), sub(b"FULL", z("Own Weap")), sub(b"DATA", weap_data)],
    );
    let npc = record(b"NPC_", 0, 0x07, &[sub(b"EDID", z("Player"))]);
    let achr = record(b"ACHR", 0x400, 0x14, &[sub(b"EDID", z("PlayerREF")), sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]);
    let cell = record(b"CELL", 0, 0x0000_0F42, &[sub(b"EDID", z("OwnAddAltCell")), sub(b"DATA", vec![1])]);
    let placed = group(0x0000_0F42u32.to_le_bytes(), 6, &group(0x0000_0F42u32.to_le_bytes(), 8, &achr));
    let mut bytes = tes4();
    bytes.extend(top(b"NPC_", &npc));
    bytes.extend(top(b"MISC", &misc));
    bytes.extend(top(b"WEAP", &weap));
    bytes.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, placed].concat()))));

    let plugins = vec![Plugin::parse(&bytes, "OwnAddItemAlt.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&functions).unwrap(), &json, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..Default::default() })
}

#[test]
fn add_item_alt_honors_no_message_silent_flag() {
    let f = fixture();
    let mut g = game(&f);

    g.run_query(
        r#"
        Begin Function {}
            PlayerREF.AddItemAlt OwnAddAltMisc 2 -1 0
            PlayerREF.AddItemAlt OwnAddAltMisc 3 -1 0 0
            PlayerREF.AddItemAlt OwnAddAltMisc 4 -1 0 1
            PlayerREF.AddItemAlt OwnAddAltWeap 1 50 1 1
        End
        "#,
        RunCtx::default(),
    )
    .unwrap();

    let added: Vec<(FormId, FormId, i32, bool)> = g
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::ItemAdded { to, item, count, silent } => Some((to, item, count, silent)),
            _ => None,
        })
        .collect();

    assert_eq!(
        added,
        vec![
            (FormId::PLAYER_REF, FormId(ITEM_MISC), 2, false),
            (FormId::PLAYER_REF, FormId(ITEM_MISC), 3, false),
            (FormId::PLAYER_REF, FormId(ITEM_MISC), 4, true),
            (FormId::PLAYER_REF, FormId(ITEM_WEAP), 1, true),
        ]
    );
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_MISC)).unwrap(), 9);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(ITEM_WEAP)).unwrap(), 1);
    assert!(g.world.inventory_mut(FormId::PLAYER_REF).unwrap().is_equipped(FormId(ITEM_WEAP)));
}
