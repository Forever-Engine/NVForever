//! Host systems and integration tests for nvf_terrain::treelod.

pub(crate) use nvf_terrain::treelod::*;
use crate::draw_distance::DrawDistances;
use crate::fade;
use crate::lod::LodState;
#[cfg(test)]
use crate::lod::square_distance;
use crate::tree::BillboardMaterial;
use crate::world::{bevy_to_game, WorldData, WorldRoot};
use bevy::camera::visibility::NoAutoAabb;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use fnv_world::{cell_of, CELL_SIZE};
use nvf_assets::model::ModelCtx;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[allow(clippy::too_many_arguments)]
pub fn update_distant_trees(
    mut commands: Commands,
    drawn: crate::full_detail::DrawnCells,
    world: Res<WorldData>,
    mut lod: ResMut<LodState>,
    root: Query<Entity, With<WorldRoot>>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    mut models: ModelCtx,
    mut materials: ResMut<Assets<BillboardMaterial>>,
    pace: Res<crate::stream_pace::StreamPace>,
    distances: Option<Res<DrawDistances>>,
) {
    let (flag, far) = (lod.settings.trees, lod.settings.far);
    let dist = reach(flag, far, distances.map_or_else(|| start_part(flag, far), |d| d.trees));
    let lod = &mut *lod;
    let trees = &mut lod.trees;
    if !lod.enabled || dist <= 0.0 || drawn.streamer.interior.is_some() {
        if !trees.drawn.is_empty() {
            trees.clear(&mut commands);
        }
        return;
    }
    let (Ok(root), Ok(cam)) = (root.single(), camera.single()) else { return };
    let g = bevy_to_game(cam.translation());
    let c = cell_of(g.x, g.y);
    if let Some(was) = trees.follow_reach(dist).filter(|was| *was > 0.0) {
        info!("distant trees: reach {was:.0} -> {dist:.0} units");
    }
    if trees.centre != Some(c) {
        trees.centre = Some(c);
        trees.want = cells_within(g.truncate(), dist);
        let keep: HashSet<Grid> = trees.want.iter().copied().collect();
        let gone: Vec<Grid> = trees.drawn.keys().filter(|g| !keep.contains(g)).copied().collect();
        for g in gone {
            if let Some(d) = trees.drawn.remove(&g) {
                trees.count -= d.trees;
                for e in d.entities {
                    commands.entity(e).despawn();
                }
            }
        }
        // Keep the reference lists of cells a little beyond the range.
        let r = (dist / CELL_SIZE).ceil() as i32 + 3;
        trees.cells.retain(|g, _| (g.0 - c.0).abs() <= r && (g.1 - c.1).abs() <= r);
        trees.reading.retain(|g, _| (g.0 - c.0).abs() <= r && (g.1 - c.1).abs() <= r);
    }
    // Fade steps of the drawn cells follow their cells (culled when fully drawn).
    for (g, d) in trees.drawn.iter_mut() {
        let k = fade::step(drawn.tree_level(*g));
        if k != d.step {
            d.step = k;
            for &e in &d.entities {
                commands.entity(e).insert(fade::complement(k));
            }
        }
    }
    // The cells' TREE references are read on the read pool, nearest first; a cell's cards
    // are built once its list is in.
    let mut read = Vec::new();
    trees.reading.retain(|g, task| match check_ready(task) {
        Some(list) => {
            read.push((*g, list));
            false
        }
        None => true,
    });
    for (g, list) in read {
        trees.cells.insert(g, Arc::new(list));
    }
    // Above 60 fps a frame gets the same share of itself (stream_pace.rs).
    let per_frame = pace.count(CELLS_PER_FRAME);
    let mut missing: Vec<Grid> = Vec::new();
    let on_read_threads = crate::stream_pace::on_read_threads();
    for &g in trees.want.iter().filter(|g| !trees.drawn.contains_key(g)) {
        if !on_read_threads && missing.len() < per_frame {
            // As before: read here, within the frame's count.
            trees.cells.entry(g).or_insert_with(|| Arc::new(trees_of(world.lo, world.schema, world.index, &cell_refs(&world, g))));
        }
        if trees.cells.contains_key(&g) {
            if missing.len() < per_frame {
                missing.push(g);
            }
        } else if on_read_threads {
            let in_flight = trees.reading.len();
            if let std::collections::hash_map::Entry::Vacant(reading) = trees.reading.entry(g) {
                if in_flight < READS_IN_FLIGHT {
                    let (lo, schema, index, refs) = (world.lo, world.schema, world.index, cell_refs(&world, g));
                    reading.insert(nvf_assets::read_pool::read_pool().spawn(async move { trees_of(lo, schema, index, &refs) }));
                }
            }
        }
    }
    let _spending = (!missing.is_empty()).then(|| pace.spending());
    for g in missing {
        let Some(placed) = trees.cells.get(&g).cloned() else { continue };
        let mut by_base: HashMap<u32, Vec<Placed>> = HashMap::new();
        for t in placed.iter() {
            by_base.entry(t.base).or_default().push(*t);
        }
        let mut bases: Vec<u32> = by_base.keys().copied().collect();
        bases.sort_unstable();
        let origin = Vec3::new(g.0 as f32 * CELL_SIZE, g.1 as f32 * CELL_SIZE, 0.0);
        let step = fade::step(drawn.tree_level(g));
        let mut d = DrawnCell { entities: Vec::new(), trees: 0, step };
        for b in bases {
            let board = trees.bases.entry(b).or_insert_with(|| board(&world, b, &mut models, &mut materials)).clone();
            let Some((mat, size)) = board else { continue };
            let list = &by_base[&b];
            let (mesh, aabb) = cards(list, origin, size);
            let e = commands
                .spawn((
                    Name::new(format!("Distant trees {},{}", g.0, g.1)),
                    Mesh3d(models.meshes.add(mesh)),
                    MeshMaterial3d(mat),
                    Transform::from_translation(origin),
                    aabb,
                    NoAutoAabb,
                    NotShadowCaster,
                    NotShadowReceiver,
                    fade::complement(step),
                ))
                .id();
            commands.entity(root).add_child(e);
            d.entities.push(e);
            d.trees += list.len();
        }
        trees.count += d.trees;
        trees.drawn.insert(g, d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    #[test]
    fn cells_in_range_nearest_first() {
        let p = Vec2::new(100.0, 100.0);
        let cells = cells_within(p, 10_000.0);
        assert_eq!(cells[0], (0, 0));
        assert!(cells.iter().all(|&g| square_distance(p, g, 1) < 10_000.0));
        // A disc around the camera's cell: (2, 2) is 11,444 units away, (2, 1) 9,025.
        assert!(cells.contains(&(2, 1)) && !cells.contains(&(2, 2)) && cells.contains(&(-3, 0)));
        let d: Vec<f32> = cells.iter().map(|&g| square_distance(p, g, 1)).collect();
        assert!(d.windows(2).all(|w| w[0] <= w[1]));
        assert!(cells_within(p, 0.0).is_empty());
    }

    #[test]
    fn the_reach_is_the_part_of_the_far_limit_and_starts_at_the_flag() {
        let (flag, far) = (40_000.0, 125_000.0);
        assert_eq!(start_part(flag, far), 0.32, "the defaults: 40,000 of 125,000");
        assert_eq!(reach(flag, far, start_part(flag, far)), 40_000.0, "untouched: exactly the flag's value");
        assert_eq!(reach(flag, far, 1.0), 125_000.0, "the full part: the distant LOD's far limit");
        assert_eq!(reach(flag, far, 0.08), 10_000.0);
        assert_eq!(reach(flag, far, 0.34) - reach(flag, far, 0.32), 2_500.0, "a step of 0.02");
        assert_eq!(reach(flag, far, 1.5), 125_000.0, "never beyond the far limit");
        assert_eq!(reach(flag, far, 0.0), 0.0);
        assert_eq!(reach(0.0, far, 0.5), 0.0, "--tree-distance 0 stays off whatever the part");
        assert_eq!(reach(0.0, far, 1.0), 0.0);
        assert_eq!(start_part(200_000.0, far), 1.0, "a flag beyond the far limit is taken as it");
        assert_eq!(reach(200_000.0, far, start_part(200_000.0, far)), 125_000.0);
        assert_eq!(start_part(0.0, far), 0.0);
        assert_eq!(start_part(flag, 0.0), 0.0, "no distant LOD: no part");
        assert_eq!(reach(flag, 0.0, 0.5), 0.0);
    }

    #[test]
    fn a_changed_reach_chooses_the_cells_again_in_the_same_cell() {
        let mut t = DistantTrees::default();
        // The first update's choice: the reach before it was none.
        assert_eq!(t.follow_reach(40_000.0), Some(0.0));
        t.centre = Some((3, 4));
        assert_eq!(t.follow_reach(40_000.0), None, "unchanged: the choice stands");
        assert_eq!(t.centre, Some((3, 4)));
        // Shortened: chosen again at once, and the cells beyond are no longer wanted.
        assert_eq!(t.follow_reach(10_000.0), Some(40_000.0));
        assert_eq!(t.centre, None);
        let p = Vec2::new(100.0, 100.0);
        let (long, short) = (cells_within(p, 40_000.0), cells_within(p, 10_000.0));
        assert!(short.len() < long.len() && short.iter().all(|g| long.contains(g)));
        assert!(long.iter().any(|g| !short.contains(g)), "billboards of those cells go");
        // Lengthened again: the nearer cells stay, the farther come back.
        t.centre = Some((3, 4));
        assert_eq!(t.follow_reach(40_000.0), Some(10_000.0));
        assert_eq!(t.centre, None);
    }

    #[test]
    fn card_layout() {
        let trees = [Placed { base: 1, pos: [4196.0, 50.0, 300.0], scale: 2.0 }, Placed { base: 1, pos: [5000.0, 900.0, 310.0], scale: 1.0 }];
        let (m, aabb) = cards(&trees, Vec3::new(4096.0, 0.0, 0.0), [100.0, 175.0]);
        assert_eq!(m.count_vertices(), 8);
        let Some(VertexAttributeValues::Float32x3(p)) = m.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        assert!(p[..4].iter().all(|v| *v == [100.0, 50.0, 300.0]));
        let Some(VertexAttributeValues::Float32x2(c)) = m.attribute(Mesh::ATTRIBUTE_UV_1) else { panic!() };
        // Scaled: half width 100, height 350.
        assert_eq!(&c[..4], &[[-100.0, 0.0], [100.0, 0.0], [100.0, 350.0], [-100.0, 350.0]]);
        let Some(VertexAttributeValues::Float32x2(uv)) = m.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
        assert_eq!(&uv[..4], &[[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]]);
        assert_eq!(m.indices().unwrap().len(), 12);
        // Bounds hold both trees at full size.
        assert_eq!(Vec3::from(aabb.min()), Vec3::new(0.0, -50.0, 300.0));
        assert_eq!(Vec3::from(aabb.max()), Vec3::new(954.0, 950.0, 650.0));
    }
}
