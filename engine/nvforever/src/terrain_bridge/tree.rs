//! Host systems and integration tests for nvf_terrain::tree.

pub(crate) use nvf_terrain::tree::*;
use bevy::camera::visibility::NoAutoAabb;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use nvf_assets::model::ModelCtx;
use std::collections::HashMap;
use std::sync::Arc;
use crate::world::WorldData;

pub struct TreePlugin;

impl Plugin for TreePlugin {
    fn build(&self, app: &mut App) {
        nvf_terrain::shaders::tree(app);
        app.add_plugins((
            MaterialPlugin::<LeafMaterial>::default(),
            MaterialPlugin::<BarkMaterial>::default(),
            MaterialPlugin::<BillboardMaterial>::default(),
        ))
            .init_resource::<TreeCache>()
            .add_systems(Update, wind.after(crate::sky::update_sky))
            .add_systems(PostUpdate, order_leaves.after(bevy::transform::TransformSystems::Propagate));
    }
}

/// The weather's wind as drawn: xyz its direction (Bevy world space, horizontal, unit), w its
/// strength 0-1 (WTHR DATA wind speed / 255, faded with the drawn weather fade, `sky::Look`;
/// none indoors). Also the grass's, the dust's and every drawn thing's wind (grass.rs).
pub fn wind_vector(sky: &crate::sky::SkyState) -> Vec4 {
    wind_vector_by(sky, sky.look.prev.as_ref(), sky.look.fade)
}

/// [`wind_vector`] faded with the game's weather fade: the tumbleweeds' wind (tumble.rs), which
/// is physics, not a picture, and may run up to 90 s ahead of the drawn wind in a stretched fade
/// [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
pub fn game_wind_vector(sky: &crate::sky::SkyState) -> Vec4 {
    wind_vector_by(sky, sky.prev.as_ref(), sky.fade)
}

/// The weather's wind with its speed faded from `prev` at `fade`.
fn wind_vector_by(sky: &crate::sky::SkyState, prev: Option<&fnv_world::sky::Weather>, fade: f32) -> Vec4 {
    if let Some(wind_game) = sky.codemod_override.as_deref().and_then(|o| o.wind_vector_game) {
        if sky.interior.is_some() {
            return Vec4::new(1.0, 0.0, 0.0, 0.0);
        }
        // Game (x, y) -> Bevy (x, 0, -y); normalize direction and scale strength to 0..1.
        let horiz = Vec3::new(wind_game[0], 0.0, -wind_game[1]);
        let speed = horiz.length();
        let dir = if speed > 1e-4 { horiz / speed } else { Vec3::X };
        let strength = (speed / 200.0).clamp(0.0, 1.0);
        return dir.extend((strength * 1000.0).round() / 1000.0);
    }
    let speed = |w: &fnv_world::sky::Weather| w.wind_speed as f32 / 255.0;
    let now = speed(&sky.weather);
    let strength = match prev {
        Some(p) => speed(p) + (now - speed(p)) * fade.clamp(0.0, 1.0),
        None => now,
    };
    let strength = if sky.interior.is_some() { 0.0 } else { strength };
    // A script's direction (SetWindDirection) in place of the fixed one.
    let a = sky.script_wind.unwrap_or(WIND_DIRECTION_DEG).to_radians();
    // Game (x, y, z) is Bevy (x, z, -y).
    // Steps of 1/1000 so a weather fade touches the materials a few hundred times at most.
    Vec3::new(a.cos(), 0.0, -a.sin()).extend((strength * 1000.0).round() / 1000.0)
}

/// Give every tree material the weather's wind ([`wind_vector`]). Materials are only touched when the wind or the set of
/// trees changes: a changed material is prepared again with every entity drawn with it,
/// which every frame cost a third of the frame rate while cells streamed [observed].
fn wind(
    sky: Res<crate::sky::SkyState>,
    cache: Res<TreeCache>,
    frame: Res<bevy::diagnostic::FrameCount>,
    mut leaves: ResMut<Assets<LeafMaterial>>,
    mut bark: ResMut<Assets<BarkMaterial>>,
    mut last: Local<(Vec4, usize)>,
) {
    let dir = wind_vector(&sky);
    let built = cache.0.len();
    if *last == (dir, built) {
        return;
    }
    *last = (dir, built);
    let set = |w: &mut WindParams| {
        w.previous_wind = w.wind;
        w.change_frame.x = frame.0.wrapping_add(1);
        w.wind = dir;
    };
    for v in cache.0.values().flatten() {
        for p in &v.parts {
            match &p.material {
                PartMaterial::Bark(h) => {
                    // Read first: taking the asset mutably marks it changed.
                    if bark.get(h).is_some_and(|m| m.extension.wind.wind != dir) {
                        if let Some(mut m) = bark.get_mut(h) {
                            set(&mut m.extension.wind);
                        }
                    }
                }
                PartMaterial::Leaves(h) => {
                    // Read first: taking the asset mutably marks it changed.
                    if leaves.get(h).is_some_and(|m| m.extension.wind.wind != dir) {
                        if let Some(mut m) = leaves.get_mut(h) {
                            set(&mut m.extension.wind);
                        }
                    }
                }
            }
        }
    }
}

#[derive(SystemParam)]
pub struct TreeCtx<'w> {
    cache: ResMut<'w, TreeCache>,
    leaf_materials: ResMut<'w, Assets<LeafMaterial>>,
    bark_materials: ResMut<'w, Assets<BarkMaterial>>,
}

impl TreeCtx<'_> {
    /// Whether TREE `tree`'s geometry was built (or found missing) already, so
    /// [`Self::visual`] reads nothing.
    pub fn built(&self, tree: u32) -> bool {
        self.cache.0.contains_key(&tree)
    }

    pub fn visual(&mut self, world: &WorldData, tree: u32, models: &mut ModelCtx) -> Option<Arc<TreeVisual>> {
        if let Some(v) = self.cache.0.get(&tree) {
            return v.clone();
        }
        let made = build(world, tree, models, &mut self.leaf_materials, &mut self.bark_materials).map(Arc::new);
        if made.is_none() {
            warn!("TREE {tree:08X}: no generated geometry, drawing its billboard");
        }
        self.cache.0.insert(tree, made.clone());
        made
    }
}

fn build(
    world: &WorldData,
    tree: u32,
    models: &mut ModelCtx,
    leaf_materials: &mut Assets<LeafMaterial>,
    bark_materials: &mut Assets<BarkMaterial>,
) -> Option<TreeVisual> {
    let rec = fnv_world::placed::tree_record(world.lo, world.schema, tree)?;
    let bytes = models.data.read(&rec.model)?;
    // A broken file (an error or a panic) draws the billboard instead.
    let (spt, g) = match nvf_assets::guard::guarded(|| {
        let spt = fnv_spt::Tree::parse(&bytes).map_err(|e| e.to_string())?;
        let mut g = fnv_spt::generate(&spt);
        // Physical lighting: the canopy's dome normals in place of the original-look rule
        // (fnv_spt `canopy_normals`; speedtree.md §6).
        if nvf_assets::authored::physical_pbr() {
            fnv_spt::canopy_normals(&mut g.leaves);
        }
        Ok((spt, g))
    }) {
        Ok(v) => v,
        Err(e) => {
            warn!("{}: {e}", rec.model);
            return None;
        }
    };
    let scale = rec.size? / g.width().max(g.top()).max(1e-6);
    let mut parts = Vec::new();
    let (rock, rustle) = angular_speeds(rec.rock_speed.unwrap_or(1.0), rec.rustle_speed.unwrap_or(1.0));
    let wind = WindParams { wind: Vec4::ZERO, motion: Vec4::new(0.0, rock, rustle, g.top()), ..default() };
    // Room for the swing (tree.wesl ROCK: a quarter of the height at the top).
    let sway = 0.3 * g.top();

    if !g.indices.is_empty() {
        let bark = bark_texture(&spt.bark_texture);
        let image = bark.and_then(|b| models.textures.get(&b, true, &models.data, &mut models.images, models.formats.as_deref()));
        let mut mesh = Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::RENDER_WORLD);
        let aabb = bounds(g.positions.iter().copied(), sway);
        if let Some(d) = rec.branch_dimming {
            let c: Vec<[f32; 4]> = g.positions.iter().map(|p| dim_colour(g.brightness(d, p[2]))).collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, c);
        }
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, g.positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, g.normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, g.uvs.clone());
        mesh.insert_indices(bevy::mesh::Indices::U32(g.indices.clone()));
        let mat = bark_materials.add(BarkMaterial {
            base: StandardMaterial {
                base_color: if image.is_some() { Color::WHITE } else { Color::srgb(0.3, 0.25, 0.2) },
                base_color_texture: image,
                perceptual_roughness: 0.9,
                reflectance: 0.2,
                ..default()
            },
            extension: BarkWind { wind },
        });
        parts.push(TreePart { mesh: models.meshes.add(mesh), material: PartMaterial::Bark(mat), aabb, leaf_orders: None });
    }

    if !g.leaves.is_empty() {
        let texture = rec.leaf_texture.as_deref()?;
        let image = models.textures.get(texture, true, &models.data, &mut models.images, models.formats.as_deref())?;
        // Each leaf-map cell's visible part (`trimmed_cells`), worked out once per tree.
        let alpha = trim_leaves().then(|| {
            let path = nvf_assets::texture::resolved_path(texture, |p| models.data.vfs.exists(p));
            models.data.read(&path).and_then(|b| nvf_assets::texture::alpha_map(&b))
        }).flatten();
        let mut kept_parts: HashMap<usize, Option<[f32; 4]>> = HashMap::new();
        let (mut whole_area, mut kept_area) = (0.0f32, 0.0f32);
        let n = g.leaves.len();
        let (mut pos, mut nor, mut uv, mut corner) = (Vec::with_capacity(4 * n), Vec::with_capacity(4 * n), Vec::with_capacity(4 * n), Vec::with_capacity(4 * n));
        let mut colour = Vec::with_capacity(4 * n);
        let mut reach = 0.0f32;
        // Canopy shading (Physical lighting): cards near the crown's core darker, out to
        // their full colour at its rim, the core a third of the way up the crown [design,
        // tuned by eye on #3828's branch].
        let canopy_depth = nvf_assets::authored::physical_pbr();
        let (crown_core, crown_max_dist) = if canopy_depth {
            let (mut c_min, mut c_max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for l in &g.leaves {
                let p = Vec3::from_array(l.position);
                c_min = c_min.min(p);
                c_max = c_max.max(p);
            }
            let core = Vec3::new((c_min.x + c_max.x) * 0.5, (c_min.y + c_max.y) * 0.5, c_min.z + 0.35 * (c_max.z - c_min.z));
            let max_d = g.leaves.iter().map(|l| Vec3::from_array(l.position).distance(core)).fold(0.0f32, f32::max).max(1e-4);
            (core, max_d)
        } else {
            (Vec3::ZERO, 1.0)
        };
        // Each card's first vertex and its place, for the draw orders (`LeafOrder`).
        let mut cards: Vec<(u32, Vec3)> = Vec::with_capacity(n);
        for l in &g.leaves {
            let [w, h] = l.size;
            let [px, py] = l.pivot;
            let (x0, x1, y0, y1) = (-px * w, (1.0 - px) * w, -py * h, (1.0 - py) * h);
            reach = reach.max(x0.abs()).max(x1.abs()).max(y0.abs()).max(y1.abs());
            // Leaf-map cell corners as stored: bottom right, bottom left, top left, top
            // right (speedtree.md §3, tag 10002); the whole texture without one.
            let c = spt.leaf_uvs.get(l.map).copied().unwrap_or([1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
            // Corner k's texture coordinate.
            let at = |k: usize| [c[2 * k], c[2 * k + 1]];
            // The card is cut down to its cell's visible part, the texture coordinates with
            // it, so the same texels land on the same places and the clear rest is never
            // rasterised (bottom left is corner 1, bottom right 0, top left 2).
            let [s0, s1, t0, t1] = match &alpha {
                Some(a) => match *kept_parts.entry(l.map).or_insert_with(|| a.kept_part(at(1), at(0), at(2), LEAF_CLEAR, LEAF_PAD)) {
                    Some(k) => k,
                    None => continue,
                },
                None => [0.0, 1.0, 0.0, 1.0],
            };
            whole_area += w * h;
            kept_area += w * h * (s1 - s0) * (t1 - t0);
            let uv_at = |s: f32, t: f32| {
                let (bl, br, tl) = (at(1), at(0), at(2));
                [bl[0] + s * (br[0] - bl[0]) + t * (tl[0] - bl[0]), bl[1] + s * (br[1] - bl[1]) + t * (tl[1] - bl[1])]
            };
            let (x0, x1, y0, y1) = (x0 + s0 * (x1 - x0), x0 + s1 * (x1 - x0), y0 + t0 * (y1 - y0), y0 + t1 * (y1 - y0));
            let first = pos.len() as u32;
            cards.push((first, Vec3::from_array(l.position)));
            let mut tint = dim_colour(rec.leaf_dimming.map_or(1.0, |d| g.brightness(d, l.position[2])));
            if canopy_depth {
                let r_norm = (Vec3::from_array(l.position).distance(crown_core) / crown_max_dist).clamp(0.0, 1.0);
                let depth = 0.60 + 0.40 * r_norm.powf(0.75);
                tint[0] *= depth;
                tint[1] *= depth;
                tint[2] *= depth;
            }
            // Bottom left, bottom right, top right, top left: counter-clockwise on screen.
            for (cx, cy, s, t) in [(x0, y0, s0, t0), (x1, y0, s1, t0), (x1, y1, s1, t1), (x0, y1, s0, t1)] {
                pos.push(l.position);
                nor.push(l.normal);
                uv.push(uv_at(s, t));
                corner.push([cx, cy]);
                colour.push(tint);
            }
        }
        debug!("{}: leaf cards cut to {:.0} % of their area", rec.model, 100.0 * kept_area / whole_area.max(1e-6));
        LEAF_AREA.lock().unwrap_or_else(|e| e.into_inner()).add(whole_area, kept_area);
        let aabb = bounds(pos.iter().copied(), reach + sway);
        let crown = crown_sphere(cards.iter().map(|c| c.1), reach);
        let mut mesh = Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::RENDER_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, corner);
        if rec.leaf_dimming.is_some() || canopy_depth {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colour);
        }
        let orders: [Handle<Mesh>; LEAF_ORDERS] = std::array::from_fn(|k| {
            let mut m = mesh.clone();
            m.insert_indices(bevy::mesh::Indices::U32(leaf_indices(&cards, k)));
            models.meshes.add(m)
        });
        let mat = leaf_materials.add(LeafMaterial {
            base: StandardMaterial {
                base_color_texture: Some(image),
                alpha_mode: AlphaMode::Mask(0.5),
                cull_mode: None,
                double_sided: false,
                perceptual_roughness: 1.0,
                reflectance: 0.1,
                ..default()
            },
            extension: LeafCards { wind: WindParams { crown, ..wind } },
        });
        parts.push(TreePart { mesh: orders[0].clone(), material: PartMaterial::Leaves(mat), aabb, leaf_orders: Some(Arc::new(orders)) });
    }
    (!parts.is_empty()).then_some(TreeVisual { parts, scale })
}

/// Spawn a tree's parts under `parent` with the reference transform `rt` (game space,
/// relative to the parent). Returns the number of parts.
pub fn spawn(commands: &mut Commands, parent: Entity, v: &TreeVisual, rt: Mat4, extra: impl Bundle + Clone) -> usize {
    let t = Transform::from_matrix(rt * Mat4::from_scale(Vec3::splat(v.scale)));
    for p in &v.parts {
        let common = (Mesh3d(p.mesh.clone()), t, p.aabb, NoAutoAabb, extra.clone(), crate::shadow_rate::TreePart);
        match &p.material {
            PartMaterial::Bark(m) => {
                commands.entity(parent).with_child((common, MeshMaterial3d(m.clone())));
            }
            // Leaf cards cast shadows (onto the ground and other objects) but receive
            // none: in the shadow pass they face the light, in the main pass the camera,
            // so a tree's own cards blacken its lower half in hard, mismatched blocks
            // [observed]. The crown darkens by the CNAM dimming instead (vertex colours),
            // and the sun's shadow from other objects is taken outside the crown
            // (`NVF_CROWN_SHADOW`, tree.wesl).
            PartMaterial::Leaves(m) => {
                let mut leaves = commands.entity(parent);
                match &p.leaf_orders {
                    Some(orders) => leaves.with_child((
                        common,
                        MeshMaterial3d(m.clone()),
                        bevy::light::NotShadowReceiver,
                        LeafOrder { meshes: orders.clone(), current: 0 },
                    )),
                    None => leaves.with_child((common, MeshMaterial3d(m.clone()), bevy::light::NotShadowReceiver)),
                };
            }
        }
    }
    v.parts.len()
}

#[cfg(test)]
mod tests {
    #[test]
    fn wind_speeds() {
        let (rock, rustle) = super::angular_speeds(0.07, 0.35);
        let period = |w: f32| std::f32::consts::TAU / w;
        assert!((period(rock) - 4.0).abs() < 0.3, "{}", period(rock));
        assert!((period(rustle) - 1.0).abs() < 0.1, "{}", period(rustle));
        assert_eq!(super::angular_speeds(-1.0, -1.0), super::angular_speeds(0.0, 0.0));
    }

    #[test]
    fn crown_sphere_holds_every_card() {
        use bevy::prelude::*;
        let places = [Vec3::new(-2.0, 0.0, 10.0), Vec3::new(2.0, 0.0, 10.0), Vec3::new(0.0, 0.0, 14.0)];
        let s = super::crown_sphere(places.iter().copied(), 1.5);
        assert_eq!(s.truncate(), Vec3::new(0.0, 0.0, 12.0));
        for p in places {
            assert!(p.distance(s.truncate()) + 1.5 <= s.w + 1e-5);
        }
        assert_eq!(super::crown_sphere(std::iter::empty(), 1.0), Vec4::ZERO, "no cards: off");
    }

    #[test]
    fn leaf_cards_are_drawn_from_the_heading_side_first() {
        use bevy::prelude::*;
        // Three cards along x: at -1, 0 and +1 (first vertices 0, 4, 8).
        let cards = [(0u32, Vec3::new(-1.0, 0.0, 0.0)), (4, Vec3::ZERO), (8, Vec3::new(1.0, 0.0, 0.0))];
        // Heading 0 is +x: the card at +1 first.
        assert_eq!(super::leaf_indices(&cards, 0), [8, 9, 10, 8, 10, 11, 4, 5, 6, 4, 6, 7, 0, 1, 2, 0, 2, 3]);
        // Heading 4 is -x.
        assert_eq!(&super::leaf_indices(&cards, 4)[..6], [0, 1, 2, 0, 2, 3]);
        // A camera at +y of a tree turned a quarter turn about z lies at its -x: heading 4.
        let tree = GlobalTransform::from(Transform::from_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)));
        assert_eq!(super::leaf_heading(&tree, Vec3::new(0.0, 5.0, 0.0)), 0);
        assert_eq!(super::leaf_heading(&tree, Vec3::new(0.0, -5.0, 0.0)), 4);
        assert_eq!(super::leaf_heading(&GlobalTransform::IDENTITY, Vec3::new(-3.0, 0.1, 0.0)), 4);
        assert_eq!(super::leaf_heading(&GlobalTransform::IDENTITY, Vec3::new(1.0, 1.0, 0.0)), 1);
    }

    #[test]
    fn bark_paths() {
        assert_eq!(
            super::bark_texture("C:\\Noah\\Fallout\\Trees\\WastelandShrub01\\\\WastelandShrub01Bark.tga").as_deref(),
            Some("textures\\trees\\branches\\wastelandshrub01bark.dds")
        );
        assert_eq!(super::bark_texture(""), None);
    }
}
