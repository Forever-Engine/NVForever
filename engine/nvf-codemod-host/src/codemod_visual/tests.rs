use super::*;
use bevy::transform::TransformPlugin;
use nvf_assets::{
    actor::{PreparedSkeleton, attach_held_nodes, spawn_actor},
    model::ModelNode,
};
use crate::seams::{held_weapon_bones, spawn_weapon_nodes};

#[test]
fn codemod_world_queries_use_live_static_physics_and_water() {
    use fnv_phys::WaterArea;

    let mut world = World::new();
    let mut phys = PhysState::default();
    let heights = vec![0.0; fnv_world::land::SIDE * fnv_world::land::SIDE];
    phys.world.add_terrain((0, 0), &heights);
    phys.world.set_water(WaterArea::Exterior(0, 0), Some(64.0));
    world.insert_resource(phys);
    let start = wit_vec(Vec3::new(512.0, 512.0, 128.0));
    let end = wit_vec(Vec3::new(512.0, 512.0, -16.0));
    let adapter = Adapter::default();
    assert!(
        adapter.raycast(start, end).is_none(),
        "outside the render callback"
    );
    adapter.with_frame(&mut world, || {
        let hit = adapter
            .raycast(start, end)
            .expect("the segment hits static terrain");
        assert!(hit.point.z.abs() < 2.0);
        assert!(hit.normal.z > 0.99);
        assert_eq!(adapter.water_height_at(start), Some(64.0));
        assert_eq!(
            adapter.water_height_at(wit_vec(Vec3::new(-512.0, 512.0, 128.0))),
            None
        );
        assert!(adapter.raycast(start, start).is_none());
    });
}

#[test]
fn visual_bones_share_the_bone_overrides_the_ik_plugin_added() {
    // #8083: a mod with visual.bones stopped the game at start.
    let mut app = App::new();
    app.add_plugins(crate::codemod_anim_ik::CodemodAnimIkPlugin);
    super::add_bone_overrides(&mut app);
    super::add_bone_overrides(&mut app);
    assert!(app.is_plugin_added::<BoneOverridePlugin>());
}

/// #8910: `skeleton-of(PLAYER)` finds the held weapon's nodes (the Animator's extra
/// nodes, `##Slide`, `##Hammer`) by name after the rig's own bones, reads them through
/// the holder up to `Weapon` as any bone, and takes a local override that moves the node.
#[test]
fn player_skeleton_reads_and_overrides_the_held_weapons_nodes() {
    let mut app = App::new();
    app.add_plugins((TransformPlugin, BoneOverridePlugin));
    let names = ["Bip01", "Bip01 R Hand", "Weapon"];
    let skel = PreparedSkeleton {
        names: names.map(|n| Some(n.to_owned())).to_vec(),
        parents: vec![None, Some(0), Some(1)],
        locals: vec![
            Transform::IDENTITY,
            Transform::from_xyz(0., 10., 40.).with_rotation(Quat::from_rotation_y(0.4)),
            Transform::from_xyz(2., 0., 1.),
        ],
        by_name: names
            .iter()
            .enumerate()
            .map(|(i, n)| ((*n).to_owned(), i))
            .collect(),
        ..default()
    };
    let model_node = |name: Option<&str>, parent, x: f32| ModelNode {
        name: name.map(str::to_owned),
        parent,
        local: bevy::math::Affine3A::from_translation(Vec3::new(x, 0., 1.)),
        billboard: None,
        addon: None,
        damage_stages: None,
    };
    let model = [
        model_node(Some("##Hammer"), Some(2), 1.),
        model_node(Some("##Slide"), None, 3.),
        model_node(None, Some(1), -2.),
    ];
    let holder_place = Transform::from_xyz(0., 0., 5.).with_rotation(Quat::from_rotation_x(0.3));
    let world = app.world_mut();
    let parent = world.spawn(Transform::from_xyz(100., 0., 0.)).id();
    let rig = {
        let mut commands = world.commands();
        let rig = spawn_actor(&mut commands, parent, Transform::IDENTITY, &skel, &[]);
        let holder = commands.spawn((holder_place, Visibility::Inherited)).id();
        commands.entity(rig.nodes[2]).add_child(holder);
        let entities = spawn_weapon_nodes(&mut commands, holder, &model);
        let held = held_weapon_bones(rig.nodes[2], holder, holder_place, &model, &entities);
        attach_held_nodes(&mut commands, rig.root, holder, held);
        rig
    };
    world.flush();
    let adapter = Adapter::default();
    world.insert_resource(VisualRuntime {
        adapter: adapter.clone(),
        order: [("weapon-fix".to_owned(), 0)].into(),
        budget: Duration::ZERO,
        host: None,
    });
    world.init_resource::<BaseGlobals>();
    let mut actors = VisualActors::default();
    actors.by_ref.insert(PLAYER, rig.root);
    world.insert_resource(actors);
    world.resource_mut::<BoneOverrides>().track_actor(rig.root);
    app.update();

    let overlay = BoneTransform {
        translation: VisualVec3 {
            x: 9.,
            y: 0.,
            z: 0.,
        },
        rotation: BoneRotation {
            x: 0.,
            y: 0.,
            z: 0.,
            w: 1.,
        },
        scale: 1.,
    };
    let (slide, hammer) = {
        let world = app.world_mut();
        let hammer_entity = {
            let skeleton = world.get::<LiveSkeleton>(rig.root).unwrap();
            skeleton
                .get(skeleton.bone("##Hammer").unwrap())
                .unwrap()
                .entity
        };
        let global = world
            .get::<GlobalTransform>(hammer_entity)
            .unwrap()
            .translation();
        let mut found = None;
        adapter.with_frame(world, || {
            let Ok(skeleton) = adapter.skeleton_of(PLAYER) else {
                panic!("the player's skeleton");
            };
            assert_eq!(
                skeleton.bone_names(),
                ["Bip01", "Bip01 R Hand", "Weapon", "##Slide", "##Hammer"]
            );
            assert_eq!(skeleton.bone("Weapon"), Some(2));
            let slide = skeleton.bone("##Slide").expect("##Slide");
            let hammer = skeleton.bone("##Hammer").expect("##Hammer");
            let holder = skeleton.parent(slide).unwrap();
            assert_eq!(
                skeleton.parent(holder),
                Some(2),
                "the holder hangs from Weapon"
            );
            let unnamed = skeleton.parent(hammer).unwrap();
            assert_eq!(skeleton.parent(unnamed), Some(slide));
            let local = skeleton.local_transform(hammer).unwrap();
            assert_eq!((local.translation.x, local.translation.z), (1., 1.));
            let world_pose = skeleton.world_transform(hammer).unwrap();
            let want = Vec3::from(space::to_game(global));
            let got = Vec3::new(
                world_pose.translation.x,
                world_pose.translation.y,
                world_pose.translation.z,
            );
            assert!(got.abs_diff_eq(want, 1e-3), "{got} != {want}");
            adapter.set_local_override("weapon-fix", PLAYER, hammer, overlay);
            found = Some((slide, hammer));
        });
        found.unwrap()
    };
    app.update();
    let world = app.world();
    let skeleton = world.get::<LiveSkeleton>(rig.root).unwrap();
    let hammer_entity = skeleton.get(hammer).unwrap().entity;
    assert_eq!(
        world.get::<Transform>(hammer_entity).unwrap().translation,
        Vec3::new(9., 0., 0.)
    );
    assert!(skeleton.get(slide).is_some());

    // Cleared, the node takes its own place again on the next frame.
    let world = app.world_mut();
    adapter.with_frame(world, || {
        adapter.clear_override("weapon-fix", PLAYER, hammer)
    });
    app.update();
    let world = app.world();
    assert_eq!(
        world.get::<Transform>(hammer_entity).unwrap().translation,
        Vec3::new(1., 0., 1.)
    );
}
