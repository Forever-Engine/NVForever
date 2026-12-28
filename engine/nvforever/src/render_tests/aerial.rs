use bevy::prelude::*;
use crate::aerial::add_systems_for_test as add_systems;

/// The cameras that clone the main camera's fog do so after it got this frame's aerial
/// terms and haze: at a horizon crossing the lens shows no frame with the lobe on the moon's
/// side, and never the aerial fog without the haze. (The scope's systems are added first,
/// so the order comes from the constraint.)
#[test]
fn the_fog_copies_follow_the_aerial_terms() {
    let mut app = App::new();
    app.add_plugins(crate::scope_view::ScopeViewPlugin);
    add_systems(&mut app);
    crate::haze::add_systems(&mut app);
    app.world_mut().schedule_scope(Update, |world, update| {
        update.initialize(world).expect("the Update schedule builds");
        let names: Vec<String> = update.systems().expect("initialized").map(|(_, s)| s.name().to_string()).collect();
        let at = |n: &str| names.iter().position(|s| s.ends_with(n)).unwrap_or_else(|| panic!("{n} not in {names:?}"));
        assert!(at("aerial::update_aerial") < at("scope_view::lens_camera"), "{names:?}");
        assert!(at("haze::update_haze") < at("scope_view::lens_camera"), "the haze's density restored first: {names:?}");
    });
}
