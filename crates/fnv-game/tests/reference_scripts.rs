//! Scripts on placed references that run every frame, on a synthetic plugin built in
//! memory (no game data); the scripts are compiled by NVForever's compiler.
//!
//! - #10223: a script that calls `SetUnconscious 0` every frame leaves its actor dead.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_script::compile::{compile, Env, FormInfo};
use fnv_script::unit::{RefSlot, VarDecl};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const ROOM: FormId = FormId(0x200);
const ELSEWHERE: FormId = FormId(0x201);
const ROBOT: u32 = 0x800;
const ROBOT_REF: FormId = FormId(0x300);
const ROBOT_SCRIPT: u32 = 0x810;

/// The robot's script: the command to wake, in every frame.
const KEEP_AWAKE: &str = "scn KeepAwakeScript
Begin GameMode
  SetUnconscious 0
End
";

/// No script here names a form but its own reference.
struct Names;

impl Env for Names {
    fn form(&self, _: &str) -> Option<FormInfo> {
        None
    }
    fn info(&self, _: u32) -> Option<FormInfo> {
        None
    }
    fn editor_id(&self, _: u32) -> Option<String> {
        None
    }
    fn local_form(&self, form: u32) -> Option<u32> {
        Some(form)
    }
    fn script_vars(&self, _: u32) -> Option<Vec<VarDecl>> {
        None
    }
}

fn scpt(table: &FunctionTable, id: u32, edid: &str, source: &str) -> Vec<u8> {
    let c = compile(source, table, &Names, None);
    assert!(c.errors().next().is_none(), "{:?}", c.diags);
    let refs: Vec<u32> = c.refs.iter().filter_map(|r| if let RefSlot::Form(f) = r { Some(*f) } else { None }).collect();
    record(b"SCPT", 0, id, &[vec![sub(b"EDID", z(edid))], unit(0, &c.bytes, &[], &refs)].concat())
}

fn plugin(table: &FunctionTable) -> Vec<u8> {
    let mut acbs = vec![0u8; 24];
    acbs[4..6].copy_from_slice(&50u16.to_le_bytes());
    let robot = record(
        b"NPC_",
        0,
        ROBOT,
        &[sub(b"EDID", z("TestRobot")), sub(b"ACBS", acbs), sub(b"SCRI", u32s(&[ROBOT_SCRIPT])), sub(b"DATA", [30i32.to_le_bytes().to_vec(), vec![5; 7]].concat())],
    );
    let refs = record(b"ACHR", 0, ROBOT_REF.0, &[sub(b"EDID", z("TestRobotREF")), sub(b"NAME", u32s(&[ROBOT])), sub(b"DATA", vec![0; 24])]);
    let cell = |id: FormId, edid: &str, refs: &[u8]| {
        [record(b"CELL", 0, id.0, &[sub(b"EDID", z(edid)), sub(b"DATA", vec![1])]), group(id.0.to_le_bytes(), 6, &group(id.0.to_le_bytes(), 8, refs))].concat()
    };
    let cells = [cell(ROOM, "TestRoom", &refs), cell(ELSEWHERE, "TestElsewhere", &[])].concat();
    [
        tes4(),
        top(b"SCPT", &scpt(table, ROBOT_SCRIPT, "KeepAwakeScript", KEEP_AWAKE)),
        top(b"NPC_", &robot),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cells))),
    ]
    .concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let functions = schemas.join("script/functions.json");
    let table = FunctionTable::load(&functions).unwrap();
    let plugins = [Plugin::parse(&plugin(&table), "ReferenceScripts.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(schemas.join("fnv")).unwrap();
    let catalogue = serde_json::from_slice(&std::fs::read(&functions).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &catalogue, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let mut g = fnv_extender::new_game(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    g.set_loaded([ROOM].into());
    g
}

fn unconscious(g: &Game) -> bool {
    g.extra.get(&ROBOT_REF).is_some_and(|e| e.unconscious)
}

/// #10223: robots whose script wakes them in every frame could not be killed, as
/// `SetUnconscious` brought a dead actor back whatever its flag was. With 1 it still does.
#[test]
fn a_script_that_wakes_its_actor_every_frame_leaves_it_dead() {
    let f = fixture();
    let mut g = game(&f);
    let run = |g: &mut Game, line: &str| g.run_source(line, Default::default()).unwrap();
    // The script does run: it wakes an unconscious robot.
    run(&mut g, "TestRobotREF.SetUnconscious 1");
    assert!(unconscious(&g));
    g.tick();
    g.tick();
    assert!(!unconscious(&g), "woken by its script");
    run(&mut g, "TestRobotREF.KillActor");
    for frame in 0..120 {
        g.tick();
        assert!(g.is_dead(ROBOT_REF), "alive again in frame {frame}");
    }
    // Dead while it was unconscious: waking it does not bring it back either.
    g.resurrect(ROBOT_REF, false);
    run(&mut g, "TestRobotREF.SetUnconscious 1\nTestRobotREF.KillActor");
    g.tick();
    g.tick();
    assert!(g.is_dead(ROBOT_REF));
    assert!(!unconscious(&g));
    // Flag 1 on the dead: back, and unconscious (observed), until its script wakes it.
    run(&mut g, "TestRobotREF.SetUnconscious 1");
    assert!(!g.is_dead(ROBOT_REF) && unconscious(&g));
    g.tick();
    g.tick();
    assert!(!g.is_dead(ROBOT_REF) && !unconscious(&g));
}
