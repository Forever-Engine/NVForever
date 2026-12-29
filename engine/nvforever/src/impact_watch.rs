//! Test aids for the shapes of an impact model (#10406: the short column of dust on wood and
//! concrete that the original shows and ours does not).
//!
//! - `NVF_IMPACT_WATCH=1`: when an impact model is put in the world, a line with its nodes,
//!   its clip's tracks and how long it stays, then for each of its shapes a line a frame (the
//!   first [`FRAMES`]): whether a view sees it, its material's alpha, the scale it is drawn
//!   at, how far it reaches out of the surface that was hit, which way it faces, and how much
//!   the soft fade (nif_material.rs, "Soft intersections") leaves of its best point.
//! - `NVF_IMPACT_SOFT=0`: impact models are drawn without that fade.

use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use nvf_assets::model::{ModelCtx, PreparedModel};
use nvf_assets::nif_material::{placed_soft_distance, NifMaterial};
use std::sync::OnceLock;

/// Frames of one impact that are logged.
const FRAMES: u32 = 24;

/// On the holder of an impact model that is watched.
#[derive(Component)]
pub struct Watched {
    model: String,
    /// Its shapes' names by the mesh they draw.
    shapes: Vec<(AssetId<Mesh>, String)>,
    /// The surface hit, game space.
    point: Vec3,
    normal: Vec3,
    age: f32,
    frames: u32,
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("NVF_IMPACT_WATCH").as_deref() == Ok("1"))
}

fn soft_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| std::env::var("NVF_IMPACT_SOFT").as_deref() == Ok("0"))
}

pub struct ImpactWatchPlugin;

impl Plugin for ImpactWatchPlugin {
    fn build(&self, app: &mut App) {
        if on() {
            app.add_systems(Last, watch);
        }
    }
}

/// `NVF_IMPACT_SOFT=0`: take the soft fade off an impact model's materials, before it is
/// put in the world.
pub fn take_soft_off(pm: &PreparedModel, models: &mut ModelCtx) {
    if !soft_off() {
        return;
    }
    let of_rig = pm.rig.iter().flat_map(|r| r.shapes.iter().map(|s| &s.material));
    for h in pm.shapes.iter().map(|s| &s.material).chain(of_rig) {
        if models.materials.get(h).is_some_and(|m| m.extension.soft != Vec4::ZERO) {
            if let Some(mut m) = models.materials.get_mut(h) {
                m.extension.soft = Vec4::ZERO;
            }
        }
    }
}

/// Watch the impact model just put in the world under `holder`.
pub fn start(commands: &mut Commands, holder: Entity, model: &str, pm: &PreparedModel, point: Vec3, normal: Vec3, stays: f32) {
    if !on() {
        return;
    }
    info!("impact watch: {model}: {}; stays {stays:.2} s", outline(pm));
    let shapes = pm.rig.iter().flat_map(|r| &r.shapes).map(|s| (s.mesh.id(), s.look.0.clone())).collect();
    commands.entity(holder).insert(Watched { model: model.to_string(), shapes, point, normal, age: 0.0, frames: 0 });
}

/// A model's nodes and what its effect clip drives, in one line. A name that stands twice
/// matters: tracks find their node by name.
fn outline(pm: &PreparedModel) -> String {
    let Some(rig) = &pm.rig else { return format!("no rig, {} shapes", pm.shapes.len()) };
    let name = |n: &Option<String>| n.clone().unwrap_or_else(|| "?".into());
    let nodes: Vec<String> = rig
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let drawn = rig.shapes.iter().any(|s| s.node == i);
            let twice = n.name.is_some() && rig.nodes.iter().filter(|m| m.name == n.name).count() > 1;
            format!(
                "{i} {}{}{}{}{} in {}",
                name(&n.name),
                if drawn { " (shape)" } else { "" },
                n.billboard.map_or(String::new(), |m| format!(" (billboard {m})")),
                if n.hidden { " (hidden)" } else { "" },
                if twice { " (NAME TWICE)" } else { "" },
                n.parent.map_or("-".into(), |p| p.to_string()),
            )
        })
        .collect();
    let clip = rig.effect.as_ref().map_or("no effect clip".to_string(), |c| {
        let moved: Vec<&str> = c.tracks.iter().map(|t| t.0.as_str()).collect();
        let shown: Vec<&str> = c.visibility.iter().map(|t| t.0.as_str()).collect();
        let painted: Vec<String> = c.materials.iter().map(|t| format!("{} {:?}", t.shape, t.target)).collect();
        format!("clip {:.2} s moves [{}], shows [{}], drives [{}]", c.length(), moved.join(", "), shown.join(", "), painted.join(", "))
    });
    format!("nodes [{}]; {clip}", nodes.join(", "))
}

/// How far the box reaches out of the surface at `point` (its least and its greatest height
/// along `normal`), and the share of itself the soft fade over `distance` leaves the point
/// that lies furthest before the surface as seen from `eye` (1 without a fade), all in one
/// space. The fade goes by view depth, taken here along the line from the eye, and what lies
/// flat along the surface is not faded by the shader; `facing` tells.
fn reach(corners: &[Vec3], point: Vec3, normal: Vec3, eye: Vec3, distance: f32) -> (f32, f32, f32) {
    let (mut least, mut most, mut share) = (f32::INFINITY, f32::NEG_INFINITY, 0.0f32);
    for &c in corners {
        let h = (c - point).dot(normal);
        (least, most) = (least.min(h), most.max(h));
        let slant = (c - eye).normalize_or_zero().dot(normal).abs().max(1e-3);
        share = share.max(if distance > 0.0 { (h / slant / distance).clamp(0.0, 1.0) } else { f32::from(h > 0.0) });
    }
    (least, most, share)
}

/// What [`watch`] reads of a drawn shape.
type DrawnShape = (&'static Mesh3d, &'static GlobalTransform, Option<&'static Aabb>, &'static MeshMaterial3d<NifMaterial>, &'static ViewVisibility);

#[allow(clippy::too_many_arguments)]
fn watch(
    time: Res<Time>,
    mut commands: Commands,
    mut watched: Query<(Entity, &mut Watched)>,
    children: Query<&Children>,
    shapes: Query<DrawnShape>,
    materials: Res<Assets<NifMaterial>>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    root: Query<&GlobalTransform, With<crate::world::WorldRoot>>,
) {
    let (Ok(eye), Ok(root)) = (camera.single(), root.single()) else { return };
    let eye = eye.translation();
    let unit = root.affine().matrix3.x_axis.length().max(1e-9);
    for (holder, mut w) in &mut watched {
        if w.frames >= FRAMES {
            commands.entity(holder).try_remove::<Watched>();
            continue;
        }
        let point = root.transform_point(w.point);
        let normal = root.affine().transform_vector3(w.normal).normalize_or(Vec3::Y);
        for (k, e) in children.iter_descendants(holder).enumerate() {
            let Ok((mesh, g, aabb, m, seen)) = shapes.get(e) else { continue };
            let name = w.shapes.iter().find(|n| n.0 == mesh.0.id()).map_or_else(|| format!("shape {k}"), |n| n.1.clone());
            let Some(m) = materials.get(&m.0) else { continue };
            let a = g.affine();
            let soft = if m.extension.soft.x > 0.0 { placed_soft_distance(m.extension.soft, Mat3::from(a.matrix3)) } else { 0.0 };
            let (c, h) = aabb.map_or((Vec3::ZERO, Vec3::ZERO), |b| (b.center.into(), b.half_extents.into()));
            let corners: Vec<Vec3> = (0..8).map(|i| a.transform_point3(c + h * Vec3::new(if i & 1 == 0 { -1.0 } else { 1.0 }, if i & 2 == 0 { -1.0 } else { 1.0 }, if i & 4 == 0 { -1.0 } else { 1.0 }))).collect();
            let (least, most, share) = reach(&corners, point, normal, eye, soft * unit);
            let thin = if h.x <= h.y.min(h.z) { a.matrix3.x_axis } else if h.y <= h.z { a.matrix3.y_axis } else { a.matrix3.z_axis };
            let facing = Vec3::from(thin).normalize_or_zero().dot((eye - a.transform_point3(c)).normalize_or_zero());
            info!(
                "impact watch: {} {:.3} s: {name}: {}, alpha {:.2}, {:?}{}, scale {:.3}, {:.0} x {:.0} x {:.0} units in its own size, reaches {:.1} to {:.1} units out of the surface, faces the eye by {facing:.2}, soft fade over {soft:.1} units leaves {:.0} % at best",
                w.model,
                w.age,
                if seen.get() { "seen" } else { "NOT SEEN" },
                m.base.base_color.alpha(),
                m.base.alpha_mode,
                if m.base.unlit { " unlit" } else { " lit" },
                Vec3::from(a.matrix3.x_axis).length() / unit,
                h.x * 2.0,
                h.y * 2.0,
                h.z * 2.0,
                least / unit,
                most / unit,
                share * 100.0
            );
        }
        w.age += time.delta_secs();
        w.frames += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square 8 units wide standing in a wall, half of it out of the wall, seen along the
    /// wall's normal at 45 degrees: 4 units out are 5.7 along the view.
    #[test]
    fn the_reach_out_of_a_surface_is_measured() {
        let corners = [Vec3::new(0.0, 0.0, -4.0), Vec3::new(0.0, 0.0, 4.0)];
        let eye = Vec3::new(1e5, 0.0, 1e5);
        let (least, most, share) = reach(&corners, Vec3::ZERO, Vec3::Z, eye, 16.0);
        assert_eq!((least, most), (-4.0, 4.0));
        assert!((share - 4.0 * 2f32.sqrt() / 16.0).abs() < 1e-3, "{share}");
        assert_eq!(reach(&corners, Vec3::ZERO, Vec3::Z, eye, 0.0).2, 1.0, "no fade");
    }
}
