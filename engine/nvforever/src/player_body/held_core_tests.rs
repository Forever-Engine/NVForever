//! The solid core of a held weapon's blended shape (`weapons::spawn_core`, #11294). Authored
//! fixtures: a weapon whose one shape asks to be blended, lit, with an environment map, over a
//! texture that is solid all over, as the laser rifle's Focus Optics are.
use super::*;
use crate::outfits::tests::{av_object, floats, nif, spawn_fixture_with, equipped, words, TestFiles, OTHER};
use nvf_assets::actor::ShapeName;
use std::path::Path;

/// The weapon's model: `shape` under `Root`, blended by its flags 4845 with the threshold 0.
fn blended_weapon(shape: &str, texture: &str) -> Vec<u8> {
    let mut root = av_object(0);
    words(&mut root, &[1, 1, 0]); // one child, effects
    let mut mesh = av_object(1);
    let tail = mesh.split_off(mesh.len() - 8); // no properties, no collision
    words(&mut mesh, &[2, 3, 4]);
    mesh.extend(&tail[4..]);
    words(&mut mesh, &[2, u32::MAX, 0, u32::MAX]); // data, skin, materials, active
    mesh.push(0); // material needs update
    let mut data = vec![];
    words(&mut data, &[0]); // group id
    data.extend(4u16.to_le_bytes());
    data.extend([0, 0, 1]); // keep, compress, has vertices
    floats(&mut data, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0]);
    data.extend(1u16.to_le_bytes()); // one UV set
    data.push(0); // no normals
    floats(&mut data, &[0.5, 0.5, 0.0, 1.0]); // bounding sphere
    data.push(0); // no vertex colours
    floats(&mut data, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
    data.extend(0u16.to_le_bytes()); // consistency
    words(&mut data, &[u32::MAX]); // additional data
    for v in [2u16, 1, 4] {
        data.extend(v.to_le_bytes()); // triangles, strips, length
    }
    data.push(1); // has points
    for v in [0u16, 1, 2, 3] {
        data.extend(v.to_le_bytes());
    }
    let mut alpha = vec![];
    words(&mut alpha, &[u32::MAX, 0, u32::MAX]);
    alpha.extend(4845u16.to_le_bytes());
    alpha.push(0); // threshold
    let mut shader = vec![];
    words(&mut shader, &[u32::MAX, 0, u32::MAX]);
    shader.extend(1u16.to_le_bytes());
    words(&mut shader, &[1, 1 << 7, 1]); // Environment_Mapping; ZBuffer_Write
    floats(&mut shader, &[1.0]);
    words(&mut shader, &[3, 5]); // clamp mode, texture set
    floats(&mut shader, &[0.0]);
    words(&mut shader, &[0]);
    floats(&mut shader, &[4.0, 1.0]);
    let mut textures = vec![];
    let paths = [texture, "", "", "", "textures\\env.dds", ""];
    words(&mut textures, &[paths.len() as u32]);
    for p in paths {
        words(&mut textures, &[p.len() as u32]);
        textures.extend(p.as_bytes());
    }
    nif(
        &[("NiNode", root), ("NiTriStrips", mesh), ("NiTriStripsData", data), ("NiAlphaProperty", alpha), ("BSShaderPPLightingProperty", shader), ("BSShaderTextureSet", textures)],
        &["Root", shape],
    )
}

/// A DXT5 texture of 16 by 16 texels with the alpha `a`, but for one that is clear: a texture
/// that is solid all over has its blend drawn opaque (`nif_spawn::blend_is_opaque`).
fn even_dds(a: u8) -> Vec<u8> {
    let mut out = vec![0u8; 128];
    out[..4].copy_from_slice(b"DDS ");
    for (at, v) in [(4, 124u32), (8, 0x81007), (12, 16), (16, 16), (28, 1), (76, 32), (80, 4), (108, 0x1000)] {
        out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    out[84..88].copy_from_slice(b"DXT5");
    for block in 0..16 {
        // The ends `a` and 0; each texel's three bits choose the first, one of them the second.
        out.extend([a, 0, u8::from(block == 0), 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0]);
    }
    out
}

/// The arms rig's skeleton: the nodes the weapon and the first-person camera hang from.
fn arms_skeleton() -> Vec<u8> {
    let mut root = av_object(0);
    words(&mut root, &[2, 1, 2, 0]); // two children, effects
    let bone = |name| {
        let mut node = av_object(name);
        words(&mut node, &[0, 0]); // children, effects
        node
    };
    nif(&[("NiNode", root), ("NiNode", bone(1)), ("NiNode", bone(2))], &["Root", "Weapon", "Camera1st"])
}

/// The weapon in the actor's hand (the fixture's modded one) blended over a texture with the
/// alpha `a`; the arms rig's skeleton, which the player's first person needs.
fn add_files(dir: &Path, a: u8) {
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    std::fs::write(dir.join("textures/tip.dds"), even_dds(a)).unwrap();
    std::fs::write(dir.join("textures/env.dds"), even_dds(255)).unwrap();
    std::fs::write(dir.join("meshes/modded.nif"), blended_weapon("modded", "textures\\tip.dds")).unwrap();
    let arms = dir.join("meshes/characters/_1stperson");
    std::fs::create_dir_all(&arms).unwrap();
    std::fs::write(arms.join("skeleton.nif"), arms_skeleton()).unwrap();
}

/// Each drawn shape of the weapon: the entity, its parent, its material.
fn weapon_shapes(app: &mut App) -> Vec<(Entity, Entity, NifMaterial)> {
    let w = app.world_mut();
    let found: Vec<_> = w
        .query::<(Entity, &ChildOf, &ShapeName, &MeshMaterial3d<NifMaterial>)>()
        .iter(w)
        .filter(|(_, _, n, _)| n.0 == "modded")
        .map(|(e, p, _, m)| (e, p.parent(), m.0.clone()))
        .collect();
    let materials = w.resource::<Assets<NifMaterial>>();
    found.into_iter().map(|(e, p, m)| (e, p, materials.get(&m).unwrap().clone())).collect()
}

/// The one blended shape among `shapes` and the one cut-out under it, which has its mesh,
/// place and look.
fn shape_and_core(app: &App, shapes: &[(Entity, Entity, NifMaterial)]) -> (Entity, Entity) {
    let [blend] = shapes.iter().filter(|s| matches!(s.2.base.alpha_mode, AlphaMode::Blend)).collect::<Vec<_>>()[..] else { panic!("one blended shape") };
    let [core] = shapes.iter().filter(|s| s.1 == blend.0).collect::<Vec<_>>()[..] else { panic!("one core under it") };
    assert_eq!(shapes.len(), 2);
    assert!(blend.2.extension.depth_write, "the shape writes its depth in the main pass only (#6174)");
    assert_eq!(core.2.base.alpha_mode, AlphaMode::Mask(nvf_assets::nif_spawn::SOLID_CORE_CUT), "in the depth prepass");
    assert_eq!(core.2.extension.first_person, blend.2.extension.first_person);
    assert_eq!(core.2.extension.shade_light, blend.2.extension.shade_light);
    let w = app.world();
    assert_eq!(w.get::<Mesh3d>(core.0).unwrap().0, w.get::<Mesh3d>(blend.0).unwrap().0);
    assert_eq!(w.get::<Transform>(core.0), Some(&Transform::IDENTITY));
    assert_eq!(w.get::<RenderLayers>(core.0), w.get::<RenderLayers>(blend.0));
    assert!(w.get::<StoredLook>(core.0).is_some(), "a clip that fades the shape fades it too");
    (blend.0, core.0)
}

fn player(a: u8) -> (App, TestFiles) {
    super::tests::player_refresh_fixture_with(|dir| add_files(dir, a))
}

/// The player's weapon has one in both views, each a part of its rig (the cameras that see the
/// shape see it), and it goes with the weapon.
#[test]
fn the_players_blended_weapon_has_a_solid_core_in_both_views() {
    let (mut app, _files) = player(255);
    let all = weapon_shapes(&mut app);
    assert_eq!(all.len(), 4, "the shape and its core, twice");
    let (first, third): (Vec<_>, Vec<_>) = all.into_iter().partition(|s| s.2.extension.first_person);
    let pairs = [shape_and_core(&app, &first), shape_and_core(&app, &third)];
    let body = app.world().resource::<PlayerBody>().body.as_ref().unwrap();
    for (rig, (shape, core)) in [body.first.as_ref().unwrap(), &body.third].into_iter().zip(pairs) {
        assert_eq!(rig.weapon_parts.iter().map(|p| p.entity).collect::<Vec<_>>(), [shape, core], "{:?}", rig.view);
    }
    app.world_mut().resource_mut::<SimState>().world.get(FormId::PLAYER_REF).unwrap().inventory = Some(Default::default());
    app.update();
    assert!(weapon_shapes(&mut app).is_empty(), "put away with the weapon");
}

/// Glass is no core's: what is see-through by its texture stays so.
#[test]
fn a_see_through_weapon_shape_has_no_core() {
    let (mut app, _files) = player(90);
    let all = weapon_shapes(&mut app);
    assert_eq!(all.len(), 2, "the shape in each view");
    assert!(all.iter().all(|s| matches!(s.2.base.alpha_mode, AlphaMode::Blend)));
}

/// So does a character's, and its core is not a second weapon in the hand: only the shape is
/// what is hit, taken off and counted.
#[test]
fn a_characters_blended_weapon_has_a_solid_core() {
    use crate::weapons::HeldWeapon;
    let (mut app, _, _files) = spawn_fixture_with(false, equipped(), |dir| add_files(dir, 255), |_| {});
    let all = weapon_shapes(&mut app);
    let (shape, core) = shape_and_core(&app, &all);
    let w = app.world_mut();
    assert_eq!(w.query_filtered::<Entity, With<HeldWeapon>>().single(w).unwrap(), shape);
    assert_eq!(w.get::<nvf_play::RefVisual>(core).map(|r| r.0), w.get::<nvf_play::RefVisual>(shape).map(|r| r.0));
    assert_ne!(w.get::<nvf_play::RefVisual>(core).map(|r| r.0), Some(OTHER.0));
    w.despawn(shape);
    assert!(w.get_entity(core).is_err(), "gone with its shape");
}
