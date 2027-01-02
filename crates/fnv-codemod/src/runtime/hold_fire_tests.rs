//! `SetHoldFire` from a Luau mod through `script.call`: held for the mod's
//! instance and gone with it.

use super::gameplay_tests::WorldFixture;
use super::*;
use fnv_sim::FormId;
use std::time::Duration;
use tempfile::tempdir;

/// The fixture's placed person.
const ACTOR: FormId = FormId(0x106);

const SOURCE: &str = r#"
function on_init()
    assert(not pcall(script.call, "SetHoldFire", nil, { 1 }))
    assert(not pcall(script.call, "SetHoldFire", 0x14, { 1 }))
    assert(not pcall(script.call, "SetHoldFire", ACTOR, {}))
    assert(not pcall(script.call, "SetHoldFire", ACTOR, { 1, 1, "him" }))
    assert(not pcall(script.call, "SetHoldFire", ACTOR, { 1, 1, { form = 0x14 }, -1 }))
    script.call("SetHoldFire", ACTOR, { 1, 1, { form = 0x14 }, 400 })
end
"#;

#[test]
fn a_mod_holds_an_actors_fire_until_it_ends() {
    let dir = tempdir().unwrap();
    let mod_dir = dir.path().join("CodeMods").join("hold-one");
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(mod_dir.join("mod.luau"), SOURCE.replace("ACTOR", &format!("{:#x}", ACTOR.0))).unwrap();
    std::fs::write(
        mod_dir.join("codemod.toml"),
        r#"
id = "hold-one"
name = "Hold fire"
version = "0.4.0"
api = "0.4"
runtime = "luau"
scripts = ["mod.luau"]
authors = ["Test"]
license = "MIT"
description = "SetHoldFire test"
permissions = ["game.write"]
script-permissions = ["game.write"]
function-prefix = "Hold_"
"#,
    )
    .unwrap();
    let pkg = Package::open(&mod_dir).unwrap();
    let mut host = Host::new(None, 7, Duration::ZERO).unwrap();
    let fixture = WorldFixture::new();
    let mut game = fixture.game();
    host.load_package_in_game(&pkg, dir.path(), None, &mut game)
        .unwrap();
    assert!(game.combat_disabled(ACTOR) && game.sneaks(ACTOR));
    assert_eq!(game.gaps.hold_fire.target(ACTOR), Some(FormId::PLAYER_REF));
    assert!(host.unload_in_game("hold-one", &mut game).unwrap());
    assert!(!game.combat_disabled(ACTOR) && !game.sneaks(ACTOR));
}
