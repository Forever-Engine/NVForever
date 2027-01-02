//! #10406: an impact model with a billboard plane that grows and fades over the model's clip,
//! as the wood and concrete ones hold, put in the world by the shot effects' own system: the
//! plane is built, grows, fades, turns to the camera and goes. The file is made up.

use super::*;
use crate::outfits::tests::{asset_fixture_with, floats, nif, words};
use nvf_assets::anim_play::{advance_instances, Playing};
use nvf_assets::material_anim::{animate_rig_materials, bind_rig_materials};

const HIT: FormId = FormId(0x3333);
const NONE: u32 = u32::MAX;
/// Where the shot lands, and the wall's normal there (game space).
const AT: [f32; 3] = [100.0, 200.0, 300.0];
const OUT: [f32; 3] = [0.0, -1.0, 0.0];

/// NiAVObject with its name (a string's index) and properties.
fn object(name: u32, properties: &[u32]) -> Vec<u8> {
    let mut b = vec![];
    words(&mut b, &[name, 0, NONE, 14]);
    floats(&mut b, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0]);
    words(&mut b, &[properties.len() as u32]);
    words(&mut b, properties);
    words(&mut b, &[NONE]);
    b
}

/// A controller of its own as the impact models have them: flags 69 (not active, clamped),
/// 0 to 0.2 s.
fn controller(target: u32, interpolator: u32) -> Vec<u8> {
    let mut b = vec![];
    words(&mut b, &[NONE]);
    b.extend(69u16.to_le_bytes());
    floats(&mut b, &[1.0, 0.0, 0.0, 0.2]);
    words(&mut b, &[target, interpolator]);
    b
}

/// Linear float keys (a KeyGroup).
fn keys(b: &mut Vec<u8>, keys: &[(f32, f32)]) {
    words(b, &[keys.len() as u32, 1]);
    for &(t, v) in keys {
        floats(b, &[t, v]);
    }
}

/// A 64-unit square under a billboard node of `mode`. The node grows from a quarter to its
/// whole size and the square's alpha goes 0, 0.8, 0, in 0.2 s; the file stores alpha 0.
fn plane_nif(mode: u16) -> Vec<u8> {
    let mut root = object(0, &[]);
    words(&mut root, &[1, 1, 0]);
    let mut board = object(1, &[]);
    words(&mut board, &[1, 2, 0]);
    board.extend(mode.to_le_bytes());
    let mut square = object(2, &[4, 5, 6]);
    words(&mut square, &[3, NONE, 0, NONE]);
    square.push(0);
    let mut data = vec![];
    words(&mut data, &[0]);
    data.extend(4u16.to_le_bytes());
    data.extend([0, 0, 1]);
    floats(&mut data, &[-32.0, -32.0, 0.0, 32.0, -32.0, 0.0, -32.0, 32.0, 0.0, 32.0, 32.0, 0.0]);
    data.extend(1u16.to_le_bytes());
    data.push(0);
    floats(&mut data, &[0.0, 0.0, 0.0, 46.0]);
    data.push(0);
    floats(&mut data, &[0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
    data.extend(0u16.to_le_bytes());
    words(&mut data, &[NONE]);
    for v in [2u16, 1, 4] {
        data.extend(v.to_le_bytes());
    }
    data.push(1);
    for v in [0u16, 1, 2, 3] {
        data.extend(v.to_le_bytes());
    }
    let property = || {
        let mut b = vec![];
        words(&mut b, &[NONE, 0, NONE]);
        b
    };
    let mut material = property();
    floats(&mut material, &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 10.0, 0.0, 1.0]);
    let mut alpha = property();
    alpha.extend(0x10EDu16.to_le_bytes());
    alpha.push(0);
    let mut shader = property();
    shader.extend(1u16.to_le_bytes());
    words(&mut shader, &[0, 0x8200_0000, 1]);
    floats(&mut shader, &[1.0]);
    words(&mut shader, &[3, 8]);
    shader.extend(b"dust.dds");
    floats(&mut shader, &[1.0, 1.0, 1.0, 1.0]);
    // A pose that says nothing (every member at the lowest float), then the keys.
    let mut turn = vec![];
    floats(&mut turn, &[f32::MIN; 8]);
    words(&mut turn, &[9]);
    let mut grow = vec![];
    words(&mut grow, &[0, 0]);
    keys(&mut grow, &[(0.0, 0.25), (0.2, 1.0)]);
    let mut fade = vec![];
    floats(&mut fade, &[f32::MIN]);
    words(&mut fade, &[12]);
    let mut faded = vec![];
    keys(&mut faded, &[(0.0, 0.0), (0.1, 0.8), (0.2, 0.0)]);
    nif(
        &[
            ("NiNode", root),
            ("NiBillboardNode", board),
            ("NiTriStrips", square),
            ("NiTriStripsData", data),
            ("NiMaterialProperty", material),
            ("NiAlphaProperty", alpha),
            ("BSShaderNoLightingProperty", shader),
            ("NiTransformController", controller(1, 8)),
            ("NiTransformInterpolator", turn),
            ("NiTransformData", grow),
            ("NiAlphaController", controller(4, 11)),
            ("NiFloatInterpolator", fade),
            ("NiFloatData", faded),
        ],
        &["Root", "Puff", "Puff:0"],
    )
}

fn advance(time: Res<Time>, playing: Query<&mut Playing>, transforms: Query<&mut Transform>, visibility: Query<&mut Visibility>) {
    advance_instances(time, playing, transforms, visibility);
}

/// The square's place in the world, its material's alpha and its soft fade; `None`: gone.
fn square(app: &mut App) -> Option<(Affine3A, f32, Vec4)> {
    let world = app.world_mut();
    let (e, m) = world.query::<(Entity, &MeshMaterial3d<NifMaterial>)>().iter(world).next().map(|(e, m)| (e, m.0.clone()))?;
    let mut place = Affine3A::IDENTITY;
    let mut at = Some(e);
    while let Some(p) = at {
        place = world.get::<Transform>(p).unwrap().compute_affine() * place;
        at = world.get::<ChildOf>(p).map(ChildOf::parent);
    }
    let m = world.resource::<Assets<NifMaterial>>().get(&m).unwrap();
    Some((place, m.base.base_color.alpha(), m.extension.soft))
}

#[test]
fn a_billboard_plane_grows_fades_and_faces_the_camera() {
    for mode in [0, 1] {
        let (mut app, _files) = asset_fixture_with(|dir| std::fs::write(dir.join("meshes/puff.nif"), plane_nif(mode)).unwrap());
        let mut forms = fnv_combat::fx::FxForms::default();
        forms.impacts.insert(HIT, fnv_combat::fx::Impact { model: Some("puff.nif".into()), effect_duration: 0.25, ..Default::default() });
        app.insert_resource(Sfx::new(forms))
            .init_resource::<Time>()
            .init_resource::<ShotFx>()
            .add_message::<ImpactFx>()
            .add_systems(Update, (age_flashes, impacts, advance, bind_rig_materials, animate_rig_materials, crate::world::face_camera).chain());
        // Game space as it is: only the plane's own turning is looked at.
        app.world_mut().spawn((WorldRoot, Transform::IDENTITY, Visibility::Inherited));
        // Off the wall and to its side.
        let eye = Vec3::from_array(AT) + Vec3::new(150.0, -200.0, 0.0);
        app.world_mut().spawn((Camera3d::default(), Transform::from_translation(eye), crate::fly::FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }));
        app.world_mut().write_message(ImpactFx { impact: HIT, shooter: FormId(0), point: AT, normal: OUT, dir: [0.0, 1.0, 0.0], actor: None, no_spray: false, no_decal: false, splatter: false, shot: None, stump: None });
        app.update();
        app.world_mut().resource_mut::<Messages<ImpactFx>>().clear();

        let step = |app: &mut App, ms: u64| {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(ms));
            app.update();
        };
        let (at, alpha, _) = square(&mut app).expect("the plane is built");
        assert!((Vec3::from(at.matrix3.x_axis).length() - 0.25).abs() < 1e-3, "mode {mode}: {at:?}");
        assert!(alpha.abs() < 1e-3, "mode {mode}: {alpha}");
        step(&mut app, 100);
        let (at, alpha, soft) = square(&mut app).unwrap();
        assert!((Vec3::from(at.matrix3.x_axis).length() - 0.625).abs() < 1e-3, "mode {mode}: half grown: {at:?}");
        assert!((alpha - 0.8).abs() < 1e-3, "mode {mode}: {alpha}");
        assert!(Vec3::from(at.translation).distance(Vec3::from_array(AT)) < 1e-2, "mode {mode}: on the spot");
        // It shows its front, straight on or as far as turning about its own axis goes.
        let facing = Vec3::from(at.matrix3.z_axis).normalize().dot((eye - Vec3::from_array(AT)).normalize());
        assert!(facing > 0.5, "mode {mode}: {facing}");
        // The fade near the wall goes by the square's whole size, however small it still is.
        assert_eq!(soft.x, 16.0, "mode {mode}: {soft}");
        // It blends in display values, and the model as loaded, which a placed one shares, does not.
        let world = app.world_mut();
        let drawn = world.query::<&MeshMaterial3d<NifMaterial>>().iter(world).next().unwrap().0.clone();
        let rule = |w: &World, m: &Handle<NifMaterial>| w.resource::<Assets<NifMaterial>>().get(m).unwrap().extension.emissive_rule.z;
        assert_eq!(rule(world, &drawn), nvf_assets::nif_material::SHEET_RULE);
        let (loaded, made, sheets) = world.resource::<ShotFx>().sheet_models.values().next().unwrap().clone();
        let stored = |pm: &PreparedModel| pm.rig.as_ref().unwrap().shapes[0].material.clone();
        assert_eq!((rule(world, &stored(&loaded)), rule(world, &stored(&made)), sheets), (1.0, nvf_assets::nif_material::SHEET_RULE, 1));
        assert_eq!(world.query::<&Sheets>().iter(world).map(|s| s.0).sum::<u32>(), 1);
        step(&mut app, 100);
        assert!(square(&mut app).unwrap().1.abs() < 1e-3, "mode {mode}: faded");
        step(&mut app, 100);
        assert!(square(&mut app).is_none(), "mode {mode}: gone with the model");
    }
}
