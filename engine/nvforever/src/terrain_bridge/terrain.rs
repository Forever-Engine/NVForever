//! Host systems and integration tests for nvf_terrain::terrain.

pub(crate) use nvf_terrain::terrain::*;
use crate::world::WorldData;
#[cfg(test)]
use bevy::asset::{uuid_handle, RenderAssetUsages};
use bevy::ecs::system::SystemParam;
#[cfg(test)]
use bevy::mesh::Indices;
#[cfg(test)]
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;
#[cfg(test)]
use bevy::render::render_resource::RenderPipelineDescriptor;
use fnv_world::land::land_texture;
use fnv_world::land::Land;
use fnv_world::land::Layer;
use fnv_world::land::DEFAULT_DIFFUSE;
use fnv_world::land::DEFAULT_NORMAL;
#[cfg(test)]
use fnv_world::land::QUAD_SIDE;
#[cfg(test)]
use fnv_world::land::SIDE;
use fnv_world::land_surface::QuadrantDraw;
use fnv_world::land_surface::Surface;
use nvf_assets::model::ModelCtx;
use nvf_assets::nif_material::sort_first;
use nvf_assets::NifMaterial;
#[cfg(test)]
use nvf_assets::nif_material;
#[cfg(test)]
use crate::decals::bc5_fixture;

/// The terrain march's grazing parameter and self-shadow clamp: monotonic offset limiting
/// `denom = sqrt(c^2 + PARALLAX_GRAZING_K * (1 - c^2)^2)` keeps walking look-down views near
/// exact ray-cast parallax and flattens smoothly (`df/dtheta -> 0`) to a bounded 2x plateau at
/// cliff and horizon angles without reversing direction
/// [design, #3322 round 2, #6375, #8229; terrain.wesl's `PARALLAX_GRAZING*`, the tests read them].
#[cfg(test)]
pub const PARALLAX_GRAZING: f32 = 0.25;
#[cfg(test)]
pub const PARALLAX_GRAZING_K: f32 = 0.25;

/// The relief search's halvings after the linear search (Policarpo, Oliveira and Comba,
/// "Real-Time Relief Mapping on Arbitrary Polygonal Surfaces", I3D 2005; Bevy's relief
/// method), as NIF shapes take them (nvf-assets authored.rs `PARALLAX_METHOD`, relief:4)
/// [design, #3322 round 2; terrain.wesl's `PARALLAX_RELIEF_STEPS`].
#[cfg(test)]
pub const PARALLAX_RELIEF_STEPS: u32 = 4;

/// How much the curve's power grows over the row's range: 1 + this x s, so 2 at 50 % and 3 at
/// 100 % [design, #7403; terrain.wesl's `PARALLAX_CONTRAST_GAIN`, the tests read it].
#[cfg(test)]
pub const PARALLAX_CONTRAST_GAIN: f32 = 2.0;

/// A CPU statement of terrain.wesl's `parallax_contrast_height`: the height `h` the march
/// reads at the contrast row's part `s` (the uniform's `tile.z`): `h` itself at 0, else
/// 1 - (1 - h)^(1 + [`PARALLAX_CONTRAST_GAIN`] x s) [design, #7403; the test
/// `the_contrast_curves_shader_and_cpu_statements_agree` reads the shader's line].
#[cfg(test)]
pub fn parallax_contrast_height(h: f32, s: f32) -> f32 {
    if s <= 0.0 { h } else { 1.0 - (1.0 - h).max(0.0).powf(1.0 + PARALLAX_CONTRAST_GAIN * s) }
}

pub struct TerrainPlugin;

impl Plugin for TerrainPlugin {
    fn build(&self, app: &mut App) {
        nvf_terrain::shaders::terrain(app);
        // [design] The bake's import module is loaded whether or not the mesh terrain blend
        // is on (the settings row switches it while the game runs, #2661); only a bake
        // copy's pipeline (`SURFACE_BAKE`) ever imports it.
        nvf_terrain::shaders::terrain_surface(app, SURFACE_BAKE_SHADER);
        nvf_terrain::shaders::terrain_weights(app, WEIGHTS_SHADER);
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default()).add_systems(Startup, log_height_blend_params);
        add_switch_systems(app);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if nvf_assets::texture::terrain_bc1_prototype() {
            use bevy::render::{Render, RenderApp, RenderSystems};
            let upload = MeshNormalUploads::default();
            if let Some(render) = app.get_sub_app_mut(RenderApp) {
                render.insert_resource(upload.clone()).add_systems(Render, check_mesh_normal_uploads.after(RenderSystems::PrepareAssets));
                app.insert_resource(upload).add_systems(PostUpdate, rebind_terrain_normals
                    .before(bevy::asset::AssetEventSystems).run_if(resource_exists::<TerrainCache>));
            }
        }
    }
}

/// The terrain switches' systems: each flips the folded materials in place, all before the
/// asset events are sent ([`bevy::asset::AssetEventSystems`]), so a frame's edits reach the
/// mesh terrain blend's capture refresh (after the events) that same frame. Anti-tiling runs
/// before the parallax and the alpha heights, as when it kept both off (#5135); neither
/// follows it now (#7343: the march runs under it), and the fixed order keeps a frame's edits
/// in one order whatever the build.
/// The parallax depth follows the parallax switch, and the alpha heights take the depth's
/// factor as they come (#7342); the contrast follows the depth, and the alpha heights take
/// it too (#7403).
fn add_switch_systems(app: &mut App) {
    app.init_resource::<ParallaxEdits>()
        .init_resource::<AlphaHeightSync>()
        .init_resource::<TerrainParallaxDepth>()
        .init_resource::<TerrainParallaxContrast>()
        .add_systems(PostUpdate, (sync_height_blend, (sync_anti_tiling, sync_parallax, sync_parallax_depth, sync_parallax_contrast, alpha_heights_system()).chain()).before(bevy::asset::AssetEventSystems))
        .add_systems(Last, (|mut edits: ResMut<ParallaxEdits>| edits.0.clear(), release_terrain_materials));
}

/// Whether the settings ask for height blending (module notes); false without the
/// `Graphics` resource.
fn height_blend_wanted(graphics: Option<&crate::graphics::Graphics>) -> bool {
    graphics.is_some_and(|g| g.terrain_height_blend)
}

/// Height blending switched on or off: every folded material flipped in place (the
/// pipeline follows its key), logged with how many there are. New materials take the
/// setting when they are made ([`TerrainCtx::folded_material`]).
pub fn sync_height_blend(graphics: Option<Res<crate::graphics::Graphics>>, mut materials: ResMut<Assets<TerrainMaterial>>, mut last: Local<Option<bool>>) {
    let want = height_blend_wanted(graphics.as_deref());
    if *last == Some(want) {
        return;
    }
    let stale: Vec<AssetId<TerrainMaterial>> = materials.iter().filter(|(_, m)| m.extension.height_blend != want).map(|(id, _)| id).collect();
    for id in &stale {
        if let Some(mut m) = materials.get_mut(*id) {
            m.extension.height_blend = want;
        }
    }
    if last.is_some() || want {
        info!(
            "terrain: height blending {} ({} folded quadrant materials, {} changed; layers drawn separately keep the ordered blend)",
            if want { "on" } else { "off" },
            materials.len(),
            stale.len()
        );
    }
    *last = Some(want);
}

/// Whether the settings ask for parallax (module notes, "Parallax"); false without the
/// `Graphics` resource.
fn parallax_wanted(graphics: Option<&crate::graphics::Graphics>) -> bool {
    graphics.is_some_and(|g| g.terrain_parallax)
}

/// Parallax switched on or off: the folded materials that hold a height map flipped in
/// place (the pipeline follows their key), logged with how many there are, how many hold a
/// height map and how many changed. A material without one is not touched: its key cannot
/// change (and an edit would make the mesh terrain blend recapture it for nothing); the
/// switch it was made with stays recorded, unread. New materials take the setting when
/// they are made ([`TerrainCtx::folded_material`]).
pub fn sync_parallax(graphics: Option<Res<crate::graphics::Graphics>>, mut materials: ResMut<Assets<TerrainMaterial>>, mut edits: Option<ResMut<ParallaxEdits>>, mut last: Local<Option<bool>>) {
    let want = parallax_wanted(graphics.as_deref());
    if *last == Some(want) {
        return;
    }
    let stale: Vec<AssetId<TerrainMaterial>> = materials.iter().filter(|(_, m)| m.extension.parallax != want && m.extension.holds_heights()).map(|(id, _)| id).collect();
    for id in &stale {
        if let Some(mut m) = materials.get_mut(*id) {
            m.extension.parallax = want;
            if let Some(edits) = edits.as_deref_mut() {
                *edits.0.entry(*id).or_default() += 1;
            }
        }
    }
    if last.is_some() || want {
        let heights = materials.iter().filter(|(_, m)| m.extension.holds_heights()).count();
        info!(
            "terrain: parallax {} ({} folded quadrant materials, {heights} with height maps, {} changed; separately drawn layers stay unshifted)",
            if want { "on" } else { "off" },
            materials.len(),
            stale.len()
        );
    }
    *last = Some(want);
}

/// Whether the heights in diffuse alphas are wanted (module notes, "Heights from a diffuse's
/// alpha"): whenever the settings ask for parallax, with anti-tiling or without, as
/// [`TerrainLayersKey`]'s march is (#7343: it runs over the anti-tiling taps; #5135 left them
/// out where anti-tiling applied, when no march ran there); false without the `Graphics`
/// resource [design].
fn alpha_heights_wanted(graphics: Option<&crate::graphics::Graphics>) -> bool {
    parallax_wanted(graphics)
}

/// Whether [`sync_alpha_heights`] has anything to do.
fn alpha_heights_due(sync: Res<AlphaHeightSync>, graphics: Option<Res<crate::graphics::Graphics>>) -> bool {
    sync.last != Some(alpha_heights_wanted(graphics.as_deref())) || !sync.pending.is_empty()
}

/// [`sync_alpha_heights`] where a world's resources are (not in the tests of the other
/// switches) and it has something to do.
fn alpha_heights_system() -> bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::system::ScheduleSystem> {
    sync_alpha_heights
        .run_if(resource_exists::<TerrainCache>)
        .run_if(resource_exists::<TerrainSettings>)
        .run_if(resource_exists::<nvf_assets::GameData>)
        .run_if(resource_exists::<nvf_assets::TextureCache>)
        .run_if(resource_exists::<nvf_assets::ModelCache>)
        .run_if(alpha_heights_due)
}

/// Parallax switched, for the heights read from diffuse alphas (module notes,
/// "Heights from a diffuse's alpha"; [`alpha_heights_wanted`]): wanted, each folded material's
/// layers without a height map
/// ask for their diffuse's, a few a frame ([`ALPHA_HEIGHTS_FRAME`]: each new one reads its
/// file), so the relief comes in over some frames; not, the materials let go of them at once.
/// A material given its first height is flipped with it (after [`sync_parallax`] has been) to
/// the parallax switch's own state (that sync passes over a material without a height map),
/// and given the Terrain parallax depth's factor and contrast's part ([`sync_parallax_depth`]
/// and [`sync_parallax_contrast`] pass over a material without a height map);
/// the edits are noted in [`ParallaxEdits`] as that one's are (the mesh terrain blend's
/// captures hold no height maps). New materials ask when they are made
/// ([`TerrainCtx::folded_material`]).
pub fn sync_alpha_heights(mut sync: ResMut<AlphaHeightSync>, mut tm: TerrainMaterials, mut assets: ModelCtx, mut edits: Option<ResMut<ParallaxEdits>>) {
    let want = alpha_heights_wanted(tm.graphics.as_deref());
    let parallax = parallax_wanted(tm.graphics.as_deref());
    let depth = tm.parallax_depth.as_deref().copied().unwrap_or_default();
    let contrast = tm.parallax_contrast.as_deref().copied().unwrap_or_default();
    let sync = &mut *sync;
    if sync.last != Some(want) {
        sync.last = Some(want);
        sync.pending = tm.cache.folded.iter().map(|((base, layers, _), h)| (base.clone(), layers.clone(), h.clone())).collect();
        sync.changed = 0;
        sync.textures.clear();
        if sync.pending.is_empty() {
            return;
        }
    }
    let start = std::time::Instant::now();
    while let Some((base, layers, handle)) = sync.pending.pop() {
        let Some(e) = tm.folded.get(&handle).map(|m| &m.extension) else { continue };
        let (bits, held) = (e.alpha_heights, std::array::from_fn::<bool, { BASE_HEIGHT + 1 }, _>(|k| e.has_height(k)));
        let mut set: Vec<(usize, Option<HeightMap>)> = Vec::new();
        let paths = layers.iter().enumerate().take(FOLDED_LAYERS).chain(base.iter().map(|b| (BASE_HEIGHT, b)));
        for (k, layer) in paths {
            if want && !held[k] {
                let found = TerrainCtx { tm: &mut tm, assets: &mut assets }.alpha_height(layer);
                if let Some(height) = found {
                    sync.textures.insert(layer.clone());
                    set.push((k, Some(height)));
                }
            } else if !want && bits & 1 << k != 0 {
                set.push((k, None));
            }
        }
        if !set.is_empty() {
            if let Some(mut m) = tm.folded.get_mut(&handle) {
                for (k, height) in set {
                    m.extension.set_alpha_height(k, height);
                }
                m.extension.parallax = parallax;
                m.extension.parallax_depth = depth;
                m.extension.parallax_contrast = contrast;
                sync.changed += 1;
                if let Some(edits) = edits.as_deref_mut() {
                    *edits.0.entry(handle.id()).or_default() += 1;
                }
            }
        }
        if want && start.elapsed() >= ALPHA_HEIGHTS_FRAME {
            break;
        }
    }
    if sync.pending.is_empty() && sync.changed > 0 {
        info!("terrain: heights from diffuse alphas {}: {} folded quadrant materials changed, {} textures", if want { "on" } else { "off" }, sync.changed, sync.textures.len());
    }
}

/// Whether the settings ask for anti-tiling (module notes); false without the `Graphics`
/// resource.
fn anti_tiling_wanted(graphics: Option<&crate::graphics::Graphics>) -> bool {
    graphics.is_some_and(|g| g.terrain_anti_tiling)
}

/// Anti-tiling switched on or off: every folded material and every landscape NIF material
/// (a texture repeat set, [`terrain_nif_material`]) flipped in place (the pipelines follow
/// their keys), logged with how many of each there are and how many changed. New materials
/// take the setting when they are made ([`TerrainCtx::folded_material`],
/// [`TerrainCtx::base_material`], [`TerrainCtx::layer_material`]). A texture repeat that
/// cannot place the reads (not above 0) keeps the ordinary reads, said when it is switched
/// on.
pub fn sync_anti_tiling(
    graphics: Option<Res<crate::graphics::Graphics>>,
    settings: Option<Res<TerrainSettings>>,
    mut folded: ResMut<Assets<TerrainMaterial>>,
    mut separate: Option<ResMut<Assets<NifMaterial>>>,
    mut last: Local<Option<bool>>,
) {
    let want = anti_tiling_wanted(graphics.as_deref());
    if *last == Some(want) {
        return;
    }
    let stale: Vec<AssetId<TerrainMaterial>> = folded.iter().filter(|(_, m)| m.extension.anti_tiling != want).map(|(id, _)| id).collect();
    for id in &stale {
        if let Some(mut m) = folded.get_mut(*id) {
            m.extension.anti_tiling = want;
        }
    }
    let (mut landscape, mut stale_separate) = (0usize, 0usize);
    if let Some(separate) = separate.as_deref_mut() {
        let ids: Vec<(AssetId<NifMaterial>, bool)> = separate.iter().filter(|(_, m)| m.extension.terrain_repeat != 0.0).map(|(id, m)| (id, m.extension.anti_tiling != want)).collect();
        landscape = ids.len();
        for (id, _) in ids.iter().filter(|(_, stale)| *stale) {
            if let Some(mut m) = separate.get_mut(*id) {
                m.extension.anti_tiling = want;
                stale_separate += 1;
            }
        }
    }
    if want {
        let repeat = settings.as_deref().map_or(0.0, |s| s.tile);
        if !nvf_assets::terrain_sampling::repeat_valid(repeat) {
            warn!("terrain: anti-tiling needs a texture repeat above 0 (it is {repeat}); the textures keep their ordinary reads");
        }
    }
    if last.is_some() || want {
        info!("terrain: anti-tiling {} ({} folded quadrant materials, {} changed) and {landscape} separate landscape materials ({stale_separate} changed)", if want { "on" } else { "off" }, folded.len(), stale.len());
    }
    *last = Some(want);
}

/// Terrain settings and caches; GPU assets come from the shared [`ModelCtx`].
#[derive(SystemParam)]
pub struct TerrainMaterials<'w> {
    pub settings: Res<'w, TerrainSettings>,
    pub cache: ResMut<'w, TerrainCache>,
    pub folded: ResMut<'w, Assets<TerrainMaterial>>,
    device: Option<Res<'w, bevy::render::renderer::RenderDevice>>,
    burn: Option<Res<'w, crate::grass::GrassBurn>>,
    graphics: Option<Res<'w, crate::graphics::Graphics>>,
    parallax_depth: Option<Res<'w, TerrainParallaxDepth>>,
    parallax_contrast: Option<Res<'w, TerrainParallaxContrast>>,
}

impl TerrainMaterials<'_> {
    /// Whether quadrants fold their first layers into the base (module notes): the GPU
    /// keeps materials' textures in bindless tables. Test aid `NVF_PLAY_TEST_TERRAIN_LAYERS=blended`:
    /// every layer keeps its blended draw, for comparing the two.
    pub fn folds(&self) -> bool {
        static BLENDED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *BLENDED.get_or_init(|| std::env::var("NVF_PLAY_TEST_TERRAIN_LAYERS").is_ok_and(|v| v == "blended")) {
            return false;
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        let folds = self.device.as_ref().is_some_and(|d| bevy::render::material_bind_groups::material_uses_bindless_resources::<TerrainMaterial>(d));
        ONCE.call_once(|| info!("terrain: the first {} texture layers of a quadrant are {} (render device {})", folded_layers(self.settings.tile), if folds { "folded into its base's draw" } else { "blended over it, as every layer" }, if self.device.is_some() { "known" } else { "not known" }));
        folds
    }
}

/// Terrain state plus the shared asset context, for one spawn.
pub struct TerrainCtx<'a, 'w1, 'w2> {
    pub tm: &'a mut TerrainMaterials<'w1>,
    pub assets: &'a mut ModelCtx<'w2>,
}

impl TerrainCtx<'_, '_, '_> {
    /// Diffuse path of an LTEX; `None` (no BTXT, or a null layer texture) is the default.
    fn texture_of(&mut self, world: &WorldData, ltex: Option<u32>) -> Option<String> {
        let cache = &mut *self.tm.cache;
        let Some(id) = ltex else {
            cache.normals.entry(DEFAULT_DIFFUSE.to_string()).or_insert_with(|| DEFAULT_NORMAL.to_string());
            return Some(DEFAULT_DIFFUSE.to_string());
        };
        if let Some(diffuse) = cache.textures.get(&id) {
            return diffuse.clone();
        }
        let tex = land_texture(world.lo, world.schema, id);
        let diffuse = tex.as_ref().and_then(|t| t.diffuse.clone());
        if let (Some(d), Some(n)) = (&diffuse, tex.and_then(|t| t.normal)) {
            cache.normals.entry(d.clone()).or_insert(n);
        }
        cache.textures.insert(id, diffuse.clone());
        diffuse
    }

    fn image(&mut self, path: &str, srgb: bool) -> Option<Handle<Image>> {
        let a = &mut *self.assets;
        a.textures.get(path, srgb, &a.data, &mut a.images, a.formats.as_deref())
    }

    fn normal(&mut self, path: &str) -> Option<Handle<Image>> {
        let a = &mut *self.assets;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if nvf_assets::texture::terrain_bc1_prototype() {
            return a.textures.terrain_normal_bc1(path, &a.data, &mut a.images, a.formats.as_deref());
        }
        a.textures.normal(path, &a.data, &mut a.images, a.formats.as_deref()).map(|(image, _)| image)
    }

    /// The authored height map of a landscape texture and its set's depth (module notes,
    /// "Parallax"): `None` without one, or while the run's Authored materials state is off.
    fn height(&mut self, diffuse: &str) -> Option<(Handle<Image>, f32)> {
        let a = &mut *self.assets;
        a.textures.authored_height(diffuse, &a.data, &mut a.images, a.formats.as_deref())
    }

    /// The height in a landscape texture's alpha (module notes, "Heights from a diffuse's
    /// alpha"), while it is wanted ([`alpha_heights_wanted`]: parallax on, anti-tiling or
    /// not): `None` otherwise, where the authored index knows a set for the texture, and
    /// where its alpha is none.
    fn alpha_height(&mut self, diffuse: &str) -> Option<(Handle<Image>, f32)> {
        if !alpha_heights_wanted(self.tm.graphics.as_deref()) {
            return None;
        }
        let a = &mut *self.assets;
        a.textures.alpha_height(diffuse, &a.data, &mut a.images, a.formats.as_deref())
    }

    /// The lit surface of a landscape texture: diffuse and normal map. `None` for the
    /// diffuse path (an LTEX without a texture set) gives a plain grey.
    fn surface(&mut self, tex: Option<&str>) -> StandardMaterial {
        let image = tex.and_then(|t| self.image(t, true));
        let normal = tex.and_then(|t| self.tm.cache.normals.get(t).cloned()).and_then(|n| self.normal(&n));
        surface_material(image, normal)
    }

    /// A landscape NIF material: `base` with the texture repeat and the anti-tiling switch
    /// (module notes, "Anti-tiling").
    fn terrain_nif(&self, base: StandardMaterial) -> NifMaterial {
        terrain_nif_material(base, self.tm.settings.tile, anti_tiling_wanted(self.tm.graphics.as_deref()))
    }

    fn base_material(&mut self, tex: Option<String>) -> Handle<NifMaterial> {
        if let Some(h) = self.tm.cache.base.get(&tex) {
            return h.clone();
        }
        let m = self.surface(tex.as_deref());
        let m = self.terrain_nif(m);
        let h = self.assets.materials.add(m);
        self.tm.cache.base.insert(tex, h.clone());
        h
    }

    /// Whether a quadrant of the base `tex` alone, without painted layers, is drawn by the
    /// folded material with no layers, so it can march over the base's height (#3846): the base
    /// has an authored height map, or no set and a diffuse of the layout whose alpha may be one
    /// (BC3, whatever the switch and the alpha, so the draws do not change with them). The
    /// game's own ground (DXT1, no sets) never: it keeps the separate landscape material. Told
    /// once a texture and run.
    fn base_may_march(&mut self, tex: Option<&str>) -> bool {
        let Some(tex) = tex.filter(|_| nvf_assets::authored::enabled()) else { return false };
        if let Some(&known) = self.tm.cache.base_marches.get(tex) {
            return known;
        }
        let a = &mut *self.assets;
        let key = nvf_assets::texture::resolved_path(tex, |p| a.data.vfs.exists(p));
        let may = if a.data.pbr_index().lookup(&key).is_some() {
            self.height(tex).is_some()
        } else {
            // The alpha before the picture, as `folded_material` asks.
            use bevy::render::render_resource::TextureFormat::{Bc3RgbaUnorm, Bc3RgbaUnormSrgb};
            self.alpha_height(tex).is_some() || self.image(tex, true).and_then(|h| self.assets.images.get(&h)).is_some_and(|i| matches!(i.texture_descriptor.format, Bc3RgbaUnorm | Bc3RgbaUnormSrgb))
        };
        self.tm.cache.base_marches.insert(tex.to_string(), may);
        may
    }

    /// The material of a quadrant with `layers` (diffuse paths, in order; none: the base alone,
    /// [`Self::base_may_march`]) folded into the
    /// base `tex`. `None` when a layer's diffuse texture is not found: the quadrant then
    /// keeps its blended layers, which leave such a layer out.
    fn folded_material(&mut self, tex: Option<String>, layers: &[String], tile: f32) -> Option<Handle<TerrainMaterial>> {
        let key = (tex.clone(), layers.to_vec(), tile > 0.0);
        if let Some(h) = self.tm.cache.folded.get(&key) {
            return Some(h.clone());
        }
        // Asked for before the pictures: a file read ahead is still there to be looked at.
        let alphas: Vec<Option<HeightMap>> = layers.iter().take(FOLDED_LAYERS).map(|l| self.alpha_height(l)).collect();
        let base_alpha = tex.as_deref().and_then(|t| self.alpha_height(t));
        let mut textures = Vec::with_capacity(layers.len());
        let mut two_comp_normals = 0u32;
        for (k, l) in layers.iter().enumerate() {
            let diffuse = self.image(l, true)?;
            let normal = self.tm.cache.normals.get(l).and_then(|path| {
                let a = &mut *self.assets;
                #[cfg(any(target_os = "macos", target_os = "ios"))]
                if nvf_assets::texture::terrain_bc1_prototype() {
                    let image = a.textures.terrain_normal_bc1(path, &a.data, &mut a.images, a.formats.as_deref())?;
                    let format = a.images.get(&image)?.texture_descriptor.format;
                    return Some((image, format));
                }
                a.textures.normal_with_format(path, &a.data, &mut a.images, a.formats.as_deref())
                    .map(|(image, format, _)| (image, format))
            });
            if let Some((_, format)) = &normal {
                use bevy::render::render_resource::TextureFormat;
                if k < FOLDED_LAYERS && matches!(format, TextureFormat::Bc5RgUnorm | TextureFormat::Rg8Unorm) {
                    two_comp_normals |= 1u32 << k;
                }
            }
            textures.push((diffuse, normal.map(|(image, _)| image)));
        }
        let mut textures = textures.into_iter();
        let mut next = || textures.next().map_or((None, None), |(d, n)| (Some(d), n));
        let ((diffuse0, normal0), (diffuse1, normal1), (diffuse2, normal2), (diffuse3, normal3), (diffuse4, normal4), (diffuse5, normal5)) = (next(), next(), next(), next(), next(), next());
        // The layers' authored height maps in their order (module notes, "Parallax"); none
        // while the run's Authored materials state is off. The base's likewise (#3846). One
        // without an authored set may have a height in its diffuse's alpha ("Heights
        // from a diffuse's alpha").
        let mut alpha_heights = 0u32;
        let layer_heights: Vec<Option<(Handle<Image>, f32)>> = layers
            .iter()
            .enumerate()
            .map(|(k, l)| {
                // Never both: an alpha is none where the index knows a set.
                self.height(l).or_else(|| {
                    let height = alphas.get(k).cloned().flatten();
                    alpha_heights |= u32::from(height.is_some()) << k;
                    height
                })
            })
            .collect();
        let (heights, parallax_depths) = layer_height_slots(layer_heights);
        let base_height = tex.as_deref().and_then(|t| self.height(t)).or_else(|| {
            alpha_heights |= u32::from(base_alpha.is_some()) << BASE_HEIGHT;
            base_alpha
        });
        let (height_base, base_depth) = base_height.map_or((None, 0.0), |(h, d)| (Some(h), d));
        let [height0, height1, height2, height3, height4, height5] = heights;
        let burn = self.tm.burn.as_deref().map(|b| b.0.clone());
        let height_blend = height_blend_wanted(self.tm.graphics.as_deref());
        let anti_tiling = anti_tiling_wanted(self.tm.graphics.as_deref());
        let texture_repeat = self.tm.settings.tile;
        let parallax = parallax_wanted(self.tm.graphics.as_deref());
        let parallax_depth = self.tm.parallax_depth.as_deref().copied().unwrap_or_default();
        let parallax_contrast = self.tm.parallax_contrast.as_deref().copied().unwrap_or_default();
        let extension = TerrainLayers {
            count: layers.len() as u32, tile, height_blend, anti_tiling, texture_repeat, parallax, parallax_depths, base_depth, parallax_depth, parallax_contrast, alpha_heights, two_comp_normals,
            diffuse0, normal0, diffuse1, normal1, diffuse2, normal2, diffuse3, normal3, diffuse4, normal4, diffuse5, normal5, burn,
            height0, height1, height2, height3, height4, height5, height_base, ..default()
        };
        if alpha_heights != 0 {
            let cache = &mut *self.tm.cache;
            cache.alpha_height_materials += 1;
            cache.alpha_height_textures.extend(layers.iter().enumerate().take(FOLDED_LAYERS).chain(tex.iter().map(|t| (BASE_HEIGHT, t))).filter(|(k, _)| alpha_heights & 1 << k != 0).map(|(_, l)| l.clone()));
            let n = cache.alpha_height_materials;
            if n == 1 {
                info!("terrain: first folded material with heights from diffuse alphas: {} of {} layers{} (depth {})", (alpha_heights & LAYER_BITS).count_ones(), layers.len(), if alpha_heights >> BASE_HEIGHT != 0 { " and the base" } else { "" }, nvf_assets::ALPHA_HEIGHT_DEPTH);
            } else if n.is_power_of_two() {
                info!("terrain: {n} folded materials made with heights from {} textures' diffuse alphas", cache.alpha_height_textures.len());
            }
        }
        if extension.height_bits() & !extension.alpha_heights & LAYER_BITS != 0 {
            self.tm.cache.parallax_materials += 1;
            if self.tm.cache.parallax_materials == 1 {
                info!("terrain: first folded material with authored height maps: {} of {} layers (depths {:?}, marched on scale {PARALLAX_SCALE})", (extension.height_bits() & !extension.alpha_heights & LAYER_BITS).count_ones(), layers.len(), extension.layer_depths());
            }
        }
        let base = self.surface(tex.as_deref());
        let h = self.tm.folded.add(TerrainMaterial { base, extension });
        self.tm.cache.folded.insert(key, h.clone());
        Some(h)
    }

    fn layer_material(&mut self, tex: String, rank: usize) -> Option<Handle<NifMaterial>> {
        if let Some(h) = self.tm.cache.layer.get(&(tex.clone(), rank)) {
            return Some(h.clone());
        }
        let surface = self.surface(Some(&tex));
        surface.base_color_texture.as_ref()?;
        let m = StandardMaterial {
            alpha_mode: AlphaMode::Blend,
            // Draw over the base and earlier layers (also orders the blending), and before
            // every other blended mesh: one without depth (the corn rows of
            // `scol\scolmaizerow*.nif`) was painted over by the layers of the ground
            // behind it and looked see-through [observed].
            depth_bias: sort_first(2.0 * (rank as f32 + 1.0)),
            ..surface
        };
        let m = self.terrain_nif(m);
        let h = self.assets.materials.add(m);
        self.tm.cache.layer.insert((tex, rank), h.clone());
        Some(h)
    }
}

/// Mesh of one quadrant in cell-local game space, on `surface` (17 × 17 vertices as
/// stored, 65 × 65 with the default 4 × 4 smoothing), drawn in full; `alpha`: a layer's
/// opacities on the same vertices ([`refine_quad`]).
#[cfg(test)]
fn quadrant_mesh(land: &Land, surface: &Surface, q: u8, alpha: Option<&[f32]>, cell_origin: Vec2, tile: f32) -> Option<Mesh> {
    quadrant_mesh_drawn(land, surface, q, QuadrantDraw::FULL, alpha, cell_origin, tile)
}

/// The base mesh of quadrant `q` with the opacities of its first layers (`alphas`, at most
/// [`folded_layers`], in the layers' order, on the mesh's vertices: [`refine_quad`]) at each vertex, where terrain.wesl reads them:
/// the first in the vertex colour's alpha, the second and third in the second texture
/// coordinate, the fourth in the size of the tangent's last number past 1 (its sign stays
/// [`TANGENT_SIGN`]), and, where [`folded_layers`] is [`FOLDED_LAYERS`], the fifth and
/// sixth in the first texture coordinate, which the shader then works out.
#[cfg(test)]
fn folded_mesh(land: &Land, surface: &Surface, q: u8, alphas: &[&[f32]], cell_origin: Vec2, tile: f32) -> Option<Mesh> {
    folded_mesh_drawn(land, surface, q, QuadrantDraw::FULL, alphas, cell_origin, tile)
}

/// [`prepare_land_on`] on the stored triangles, drawn in full (`land` has heights).
#[cfg(test)]
pub(crate) fn prepare_land(land: Land, around: &[Option<Vec<Layer>>; 4], grid: (i32, i32), tile: f32) -> TerrainPrep {
    let surface = Surface::stored(land.heights.as_ref().expect("a land with heights"));
    prepare_land_on(land, surface, around, grid, tile, QuadrantDraw::FULL)
}

/// Spawn a cell's terrain from its prepared landscape ([`prepare_terrain`]) in one go;
/// returns the landscape and the surface it is drawn on (for the grass). Under 4 × 4 near
/// the cell's quadrants are handed to `crate::terrain_lod` to be redrawn by distance. Cell
/// streaming spawns the same through [`TerrainSpawn`], a quadrant at a time.
pub fn spawn_terrain(commands: &mut Commands, cell: Entity, world: &WorldData, prep: TerrainPrep, tm: &mut TerrainCtx) -> (Land, Surface) {
    let mut spawn = TerrainSpawn::begin(world, prep, tm);
    while !spawn.step(commands, cell, world, tm) {}
    spawn.finish(commands, cell, tm)
}

/// [`spawn_terrain`] with the fold decision and the mesh terrain blend's capture given
/// (`capture`: the blend is on, `mesh_terrain_blend.rs::recording`). With it, the cell
/// also gets a [`crate::terrain_surface::SurfaceCell`]: every quadrant's draws in their
/// drawing order, the base (folded or not) and then each blended layer drawn over it, for
/// the bake's flat unlit copies [design]. The near draws are the same either way.
#[cfg(test)]
pub(crate) fn spawn_terrain_with(commands: &mut Commands, cell: Entity, world: &WorldData, prep: TerrainPrep, tm: &mut TerrainCtx, folds: bool, capture: bool) -> (Land, Surface) {
    let mut spawn = TerrainSpawn::begin_with(world, prep, tm, folds, capture, true);
    while !spawn.step(commands, cell, world, tm) {}
    spawn.finish(commands, cell, tm)
}

/// A cell's terrain drawn only, for the full-detail ring (full_detail.rs, #2701): as
/// [`spawn_terrain`] draws it, but it adds nothing to the cache's counts (the smoothed and
/// stored cells of the terrain summary, the layers past a folded group), captures no
/// surface for the mesh terrain blend and is not redrawn by distance under 4 × 4 near
/// (`crate::terrain_lod` knows the loaded cells only) [design].
pub(crate) fn spawn_terrain_draw_only(commands: &mut Commands, cell: Entity, world: &WorldData, prep: TerrainPrep, tm: &mut TerrainCtx) -> (Land, Surface) {
    let folds = tm.tm.folds();
    let mut spawn = TerrainSpawn::begin_with(world, prep, tm, folds, false, false);
    while !spawn.step(commands, cell, world, tm) {}
    spawn.finish(commands, cell, tm)
}

/// [design] A cell's terrain being spawned a quadrant at a time (docs/design/
/// streaming-hitches.md §3.4): [`spawn_terrain`] in steps, so cell streaming can stop
/// between two quadrants when its frame's budget is spent (world.rs `CellStart`). The cell
/// stays hidden until all of it is in, and what is spawned is the same either way.
pub struct TerrainSpawn {
    grid: (i32, i32),
    land: Land,
    surface: Surface,
    drawn: Vec<Layer>,
    /// The quadrants not spawned yet, in order.
    quads: std::vec::IntoIter<(usize, QuadMeshes)>,
    draw: QuadrantDraw,
    origin: Vec2,
    tile: f32,
    folds: bool,
    /// A loaded cell's terrain (counted, handed to `crate::terrain_lod`), not a draw-only
    /// one ([`spawn_terrain_draw_only`]).
    counted: bool,
    captured: Option<crate::terrain_surface::SurfaceCell>,
    overflow: usize,
    entities: [Vec<Entity>; 4],
}

impl TerrainSpawn {
    /// A loaded cell's terrain: the run's fold decision, and the capture while the mesh
    /// terrain blend records.
    pub fn begin(world: &WorldData, prep: TerrainPrep, tm: &mut TerrainCtx) -> Self {
        let folds = tm.tm.folds();
        Self::begin_with(world, prep, tm, folds, crate::mesh_terrain_blend::recording(), true)
    }

    fn begin_with(world: &WorldData, prep: TerrainPrep, tm: &mut TerrainCtx, folds: bool, capture: bool, counted: bool) -> Self {
        let TerrainPrep { grid, land, surface, layers: drawn, quads, draw, origin, tile } = prep;
        if counted {
            if surface.is_smoothed() {
                tm.tm.cache.smoothed_cells += 1;
            } else {
                tm.tm.cache.stored_cells += 1;
            }
        }
        let captured = capture.then(|| surface_cell(world, grid, &surface));
        let quads: Vec<(usize, QuadMeshes)> = quads.into_iter().enumerate().collect();
        Self { grid, land, surface, drawn, quads: quads.into_iter(), draw, origin, tile, folds, counted, captured, overflow: 0, entities: Default::default() }
    }

    /// The landscape and the cell's grid square (for the grass, world.rs).
    pub fn grid(&self) -> (i32, i32) { self.grid }

    /// Spawn the next quadrant; `true` when none is left.
    pub fn step(&mut self, commands: &mut Commands, cell: Entity, world: &WorldData, tm: &mut TerrainCtx) -> bool {
        let Some((q, meshes)) = self.quads.next() else { return true };
        let near = NearDraw { commands: &mut *commands, cell, visibility: Visibility::Inherited, count: self.counted };
        let spawned = quadrant_draws(Some(near), world, &self.drawn, q as u8, meshes, self.tile, tm, self.folds, self.captured.as_mut());
        self.overflow += spawned.overflow;
        self.entities[q] = spawned.entities;
        self.quads.len() == 0
    }

    /// Every quadrant is in ([`TerrainSpawn::step`] said so): the capture, the 4 × 4 near
    /// hand-over and the landscape and surface for the grass.
    pub fn finish(self, commands: &mut Commands, cell: Entity, tm: &mut TerrainCtx) -> (Land, Surface) {
        let Self { land, surface, drawn, draw, origin, tile, counted, captured, overflow, entities, quads, .. } = self;
        debug_assert_eq!(quads.len(), 0, "finished with quadrants left");
        // The first cell with layers past a folded group says how many it drew blended over
        // them (once a run; the smoke check that such layer draws exist at all).
        if overflow > 0 && counted {
            let most = folded_layers(tile);
            let first = tm.tm.cache.overflow_layers == 0;
            tm.tm.cache.overflow_layers += overflow;
            if first {
                info!("terrain: {overflow} layers drawn blended over folded quadrants (past the first {most} of a quadrant), in the first cell that has them");
            }
        }
        if let Some(captured) = captured {
            commands.entity(cell).insert(captured);
        }
        // 4 x 4 near (the run's choice, fixed before the first cell): the cell's quadrants are
        // redrawn by distance from what they were built from.
        if let Some(rule) = nvf_play::smooth_terrain::distance_rule().filter(|_| counted) {
            let source = TerrainSource { land: land.clone(), surface: surface.clone(), layers: drawn, origin, tile };
            tm.tm.cache.lod.get_or_insert_with(|| crate::terrain_lod::TerrainLod::new(rule)).add_cell(cell, std::sync::Arc::new(source), draw, entities);
        }
        (land, surface)
    }
}

/// [design] The capture alone of a cell drawn while the mesh terrain blend was off
/// (#2661: the settings row turns it on while the game runs): the same quadrant stacks
/// as [`spawn_terrain_with`] gives, from the same prepared landscape and the same cached
/// materials, without spawning a near draw again. Always `Some`: a prepared landscape has
/// heights.
pub(crate) fn capture_surface(world: &WorldData, prep: TerrainPrep, tm: &mut TerrainCtx, folds: bool) -> Option<crate::terrain_surface::SurfaceCell> {
    let TerrainPrep { grid, surface, layers: drawn, quads, tile, .. } = prep;
    let mut captured = surface_cell(world, grid, &surface);
    for (q, meshes) in quads.into_iter().enumerate() {
        quadrant_draws(None, world, &drawn, q as u8, meshes, tile, tm, folds, Some(&mut captured));
    }
    Some(captured)
}

/// Spawn quadrant `q`'s meshes under `cell` with `visibility`; `count`: add them to the
/// cache's counts (a cell's first spawn; not a redraw at another level).
#[allow(clippy::too_many_arguments)]
pub fn spawn_quadrant(commands: &mut Commands, cell: Entity, world: &WorldData, drawn: &[Layer], q: u8, meshes: QuadMeshes, tile: f32, tm: &mut TerrainCtx, visibility: Visibility, count: bool) -> SpawnedQuadrant {
    let folds = tm.tm.folds();
    quadrant_draws(Some(NearDraw { commands, cell, visibility, count }), world, drawn, q, meshes, tile, tm, folds, None)
}

/// Where [`quadrant_draws`] spawns a quadrant's near draws: under `cell` with
/// `visibility`; `count`: add them to the cache's counts.
struct NearDraw<'a, 'w, 's> {
    commands: &'a mut Commands<'w, 's>,
    cell: Entity,
    visibility: Visibility,
    count: bool,
}

impl NearDraw<'_, '_, '_> {
    fn spawn(&mut self, tm: &mut TerrainCtx, out: &mut SpawnedQuadrant, q: u8, mesh: Mesh, mat: MeshMaterialAny) {
        let mesh = tm.assets.meshes.add(mesh);
        let id = mesh.id();
        let land = (Mesh3d(mesh), Transform::IDENTITY, self.visibility, LandMesh, LandQuadrant(q));
        let e = match mat {
            MeshMaterialAny::Folded(m) => self.commands.spawn((land, MeshMaterial3d(m))).id(),
            MeshMaterialAny::Nif(m) => self.commands.spawn((land, MeshMaterial3d(m))).id(),
        };
        self.commands.entity(self.cell).add_child(e);
        out.entities.push(e);
        out.meshes.push(id);
    }
}

/// Quadrant `q`'s draws from its built `meshes`: spawned at `near` when given
/// ([`spawn_quadrant`]) and, with `capture` (the mesh terrain blend, #2661), added to the
/// cell's [`crate::terrain_surface::SurfaceCell`] in their drawing order: the base (folded
/// or not), then each blended layer drawn over it, with the quadrant's detail parts
/// [design]. The cache's counts move only with a counting `near`.
#[allow(clippy::too_many_arguments)]
fn quadrant_draws(mut near: Option<NearDraw>, world: &WorldData, drawn: &[Layer], q: u8, meshes: QuadMeshes, tile: f32, tm: &mut TerrainCtx, folds: bool, mut capture: Option<&mut crate::terrain_surface::SurfaceCell>) -> SpawnedQuadrant {
    use crate::terrain_surface::{CaptureDraw, CapturePath, CaptureSource, DetailBase, DetailCapture, SurfaceCaptureMaterial};
    let QuadMeshes { base: mut base_mesh, layers: mut layer_meshes, folded } = meshes;
    let count = near.as_ref().is_some_and(|n| n.count);
    let most = folded_layers(tile);
    // The repeat for the shader to work the texture coordinate out with, 0 when the mesh
    // carries the coordinate.
    let shader_tile = if most == FOLDED_LAYERS { tile } else { 0.0 };
    let mut out = SpawnedQuadrant { entities: Vec::new(), meshes: Vec::new(), overflow: 0 };
    let base = drawn.iter().rev().find(|l| l.base && l.quadrant == q);
    if base.is_none() && count {
        tm.tm.cache.quadrants_without_base += 1;
    }
    let tex = tm.texture_of(world, base.and_then(|b| b.texture));
    let layers = quadrant_layers(drawn, q);
    // [design] The bake's copies of this quadrant's draws, in drawing order; `None`
    // while no base is drawn (the quadrant's colour then stays invalid).
    let mut stack: Option<(bool, Vec<(Mesh, CaptureDraw)>)> = None;
    // [design] Round 10a: the same draws' detail parts (only while capturing).
    let mut detail: Option<DetailParts> = None;
    // The first layers folded into the base's draw (module notes), when each of them
    // has a texture; otherwise the base alone and every layer blended over it.
    let mut blended_from = 0;
    let folded_mat = match folded.filter(|_| folds) {
        Some(mesh) => {
            let first: Option<Vec<String>> = layers.iter().take(most).map(|(_, l)| tm.texture_of(world, l.texture)).collect();
            first.and_then(|first: Vec<String>| Some((mesh, tm.folded_material(tex.clone(), &first, shader_tile)?, first.len())))
        }
        // The base alone (#3846): its own mesh, which carries the texture coordinate.
        None if folds && layers.is_empty() && base_mesh.is_some() && tm.base_may_march(tex.as_deref()) => tm.folded_material(tex.clone(), &[], 0.0).and_then(|mat| Some((base_mesh.take()?, mat, 0))),
        None => None,
    };
    if let Some((mesh, mat, n)) = folded_mat {
        if let Some(surface) = capture.as_deref_mut() {
            surface.sources.push(CaptureSource::Folded(mat.clone()));
            // [design] #2149/#2661: the bake's copy at the LAND grid's resolution
            // ([`land_resolution`]); the detail reads the drawn mesh itself.
            stack = Some((true, vec![(land_resolution(&mesh), CaptureDraw::Folded(Box::new(tm.tm.folded.get(&mat).unwrap().clone())))]));
            detail = Some(DetailParts {
                base: DetailBase::Folded(mat.clone()), vertices: detail_vertices(&mesh), cell_local: n > 0 && shader_tile > 0.0,
                opacity: layers.iter().take(n).map(|(_, l)| alpha_grid(l)).collect(), overflow: Vec::new(),
            });
        }
        if let Some(near) = near.as_mut() {
            near.spawn(tm, &mut out, q, mesh, MeshMaterialAny::Folded(mat));
        }
        if count && n > 0 {
            tm.tm.cache.folded_quadrants += 1;
            tm.tm.cache.folded_layers += n;
        }
        if count && n == 0 {
            tm.tm.cache.marched_bases += 1;
            if tm.tm.cache.marched_bases == 1 {
                info!("terrain: first quadrant without painted layers drawn by the folded material (its base has or may have a height)");
            }
        }
        blended_from = n;
    } else {
        let mat = tm.base_material(tex);
        if let Some(mesh) = base_mesh {
            if let Some(surface) = capture.as_deref_mut() {
                surface.sources.push(CaptureSource::Single(mat.clone(), false));
                // [design] Not folded: the single-texture capture, never TerrainMaterial
                // (whose layout a GPU without bindless textures cannot bind).
                let copy = SurfaceCaptureMaterial::from_source(tm.assets.materials.get(&mat).unwrap(), false);
                stack = Some((false, vec![(land_resolution(&mesh), CaptureDraw::Single(copy))]));
                detail = Some(DetailParts { base: DetailBase::Single(mat.clone()), vertices: detail_vertices(&mesh), cell_local: false, opacity: Vec::new(), overflow: Vec::new() });
            }
            if let Some(near) = near.as_mut() {
                near.spawn(tm, &mut out, q, mesh, MeshMaterialAny::Nif(mat));
            }
        }
    }
    for (rank, (i, l)) in layers.into_iter().enumerate().skip(blended_from) {
        let Some(tex) = tm.texture_of(world, l.texture) else { continue };
        let Some(mat) = tm.layer_material(tex, rank) else { continue };
        if let Some(mesh) = layer_meshes.remove(&i) {
            // [design] The near layer's colour, texture, blending and depth bias (so its
            // draw order), as a single-texture layer capture.
            if let Some((_, draws)) = &mut stack {
                if let Some(surface) = capture.as_deref_mut() { surface.sources.push(CaptureSource::Single(mat.clone(), true)); }
                let copy = SurfaceCaptureMaterial::from_source(tm.assets.materials.get(&mat).unwrap(), true);
                draws.push((land_resolution(&mesh), CaptureDraw::Single(copy)));
                // [design] Round 10a: an overflow layer joins the detail after the folded
                // ones, in drawing order, with the opacity grid its mesh was built from.
                if let Some(d) = &mut detail {
                    d.opacity.push(alpha_grid(l));
                    d.overflow.push(mat.clone());
                }
            }
            if let Some(near) = near.as_mut() {
                near.spawn(tm, &mut out, q, mesh, MeshMaterialAny::Nif(mat));
            }
            if count {
                tm.tm.cache.layers += 1;
            }
            if blended_from > 0 {
                out.overflow += 1;
            }
        }
    }
    if let (Some(surface), Some((folded, draws))) = (capture, stack) {
        let layers = draws.len() - 1;
        surface.detail[q as usize] = detail.map_or(DetailCapture::Colour("no-base-draw"), |d| d.capture(&tm.tm.folded, &tm.assets.materials, tile));
        surface.capture(q, draws, if folded { CapturePath::Folded { layers } } else { CapturePath::Fallback { layers } });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;
    use bevy::render::render_resource::{AsBindGroup, ShaderType};
    use fnv_world::land::SPACING;

    #[test]
    fn terrain_keeps_the_ordinary_material_slab_limit() {
        assert_eq!(TerrainMaterial::bindless_slot_count().unwrap().resolve(), NifMaterial::bindless_slot_count().unwrap().resolve());
    }

    /// The land's own grid as stored (smoothing off).
    fn stored(land: &Land) -> Surface {
        Surface::stored(land.heights.as_ref().unwrap())
    }

    /// Hills with ridges across the split diagonal, coloured by height.
    fn hilly_land() -> Land {
        let heights: Vec<f32> = (0..SIDE * SIDE)
            .map(|i| {
                let (r, c) = ((i / SIDE) as f32, (i % SIDE) as f32);
                ((200.0 * (c * 0.4).sin() * (r * 0.3).cos() + 60.0 * ((c - r) * 0.9).sin()) / 8.0).round() * 8.0
            })
            .collect();
        let colors = (0..SIDE * SIDE).map(|i| [(i % 251) as u8, (i % 7 * 30) as u8, 200]).collect();
        Land { heights: Some(heights), normals: Some(vec![[0, 0, 127]; SIDE * SIDE]), colors: Some(colors), ..Default::default() }
    }

    fn smoothed_with(land: &Land, p: fnv_world::land_surface::SmoothParams) -> Surface {
        let mut block: fnv_world::land_surface::Block = [[None; 3]; 3];
        block[1][1] = land.heights.as_deref();
        Surface::smoothed(&block, p).unwrap()
    }

    /// Each mode at each subdivision (the bound does not change the meshes' layout).
    fn variants() -> Vec<fnv_world::land_surface::SmoothParams> {
        use fnv_world::land_surface::{SmoothMode, SmoothParams, SUBDIVS};
        let modes = [SmoothMode::Interpolate, SmoothMode::Fit, SmoothMode::DETAIL];
        modes.iter().flat_map(|&mode| SUBDIVS.map(|subdiv| SmoothParams { mode, subdiv, max_deviation: 12.0 })).collect()
    }

    fn attr3(mesh: &Mesh, a: bevy::mesh::MeshVertexAttribute) -> Vec<[f32; 3]> {
        let Some(VertexAttributeValues::Float32x3(v)) = mesh.attribute(a) else { panic!() };
        v.clone()
    }

    /// Smoothed, each quadrant mesh lies exactly on the surface the collision is built on
    /// (its vertices are the surface's), with the surface's normals and subdiv² times the
    /// squares; the LAND vertices keep their colours even when their heights move.
    #[test]
    fn a_smoothed_quadrant_is_drawn_on_the_collision_surface() {
        let land = hilly_land();
        for p in variants() {
            let s = smoothed_with(&land, p);
            let (sub, qs) = (s.sub(), quad_side(s.sub()));
            for q in 0..4u8 {
                let mesh = quadrant_mesh(&land, &s, q, None, Vec2::ZERO, 256.0).unwrap();
                let pos = attr3(&mesh, Mesh::ATTRIBUTE_POSITION);
                let nor = attr3(&mesh, Mesh::ATTRIBUTE_NORMAL);
                assert_eq!((pos.len(), triangles(&mesh).len()), (qs * qs, (qs - 1) * (qs - 1) * 2), "{p:?}");
                let (qx, qy) = ((q % 2) as usize * (qs - 1), (q / 2) as usize * (qs - 1));
                for (v, pt) in pos.iter().enumerate() {
                    let i = (qy + v / qs) * s.side() + qx + v % qs;
                    assert_eq!(*pt, s.vertex(i), "{p:?} quadrant {q} vertex {v}");
                    let n = Vec3::from_array(nor[v]);
                    assert!(n.dot(Vec3::from_array(s.normals().unwrap()[i])) > 0.9999);
                }
                // The triangles are the collision's, by vertex position: every one of them.
                let all: std::collections::HashSet<[u32; 3]> = s.triangles().into_iter().collect();
                for tri in triangles(&mesh) {
                    let global = tri.map(|v| ((qy + v as usize / qs) * s.side() + qx + v as usize % qs) as u32);
                    assert!(all.contains(&global), "{p:?} {global:?}");
                }
            }
            let mesh = quadrant_mesh(&land, &s, 0, None, Vec2::ZERO, 256.0).unwrap();
            let Some(VertexAttributeValues::Float32x4(col)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!() };
            let colors = land.colors.as_ref().unwrap();
            // LAND vertex (1, 1) is mesh vertex (sub, sub): its colour exactly; the point half
            // way along the diagonal to (2, 2) the mean of the two (the stored triangles'
            // paint), whether or not the fit moved the vertex's height.
            let at = |r: usize, c: usize| colors[r * SIDE + c].map(srgb_to_linear);
            assert_eq!(col[sub * qs + sub][..3], at(1, 1), "{p:?}");
            let half = sub + sub / 2;
            let mid = col[half * qs + half];
            for ((m, a), b) in mid.iter().zip(at(1, 1)).zip(at(2, 2)) {
                assert!((m - (a + b) / 2.0).abs() < 1e-6, "{p:?}");
            }
        }
    }

    #[test]
    fn layer_opacities_are_interpolated_on_the_stored_triangles() {
        let mut alpha = vec![0.0; QUAD_SIDE * QUAD_SIDE];
        alpha[5 * QUAD_SIDE + 7] = 0.8;
        let fine = refine_quad(&alpha, 2);
        let qs = quad_side(2);
        assert_eq!(fine.len(), qs * qs);
        assert_eq!(fine[10 * qs + 14], 0.8);
        // Half way to each neighbour along the rows, the columns and the diagonal.
        for v in [10 * qs + 15, 10 * qs + 13, 11 * qs + 14, 9 * qs + 14, 11 * qs + 15, 9 * qs + 13] {
            assert!((fine[v] - 0.4).abs() < 1e-6, "{v}: {}", fine[v]);
        }
        // Not across the other diagonal: the stored triangles never join those corners.
        assert_eq!((fine[11 * qs + 13], fine[9 * qs + 15]), (0.0, 0.0));
        assert_eq!(refine_quad(&alpha, 1), alpha);
        // By 4: the vertex at (20, 28), a quarter and half of the way to its neighbours.
        let (fine4, qs4) = (refine_quad(&alpha, 4), quad_side(4));
        assert_eq!((fine4.len(), fine4[20 * qs4 + 28]), (qs4 * qs4, 0.8));
        for (v, want) in [(20 * qs4 + 29, 0.6), (20 * qs4 + 30, 0.4), (22 * qs4 + 28, 0.4), (22 * qs4 + 30, 0.4), (22 * qs4 + 26, 0.0)] {
            assert!((fine4[v] - want).abs() < 1e-6, "{v}: {}", fine4[v]);
        }
        // A smoothed layer keeps only the triangles it paints: six stored triangles,
        // each split into subdiv² triangles. The opacity grid must match the surface.
        let land = hilly_land();
        for (subdiv, alpha, count) in [(2, &fine, 24), (4, &fine4, 96)] {
            let s = smoothed_with(&land, fnv_world::land_surface::SmoothParams { subdiv, ..Default::default() });
            let layer = quadrant_mesh(&land, &s, 0, Some(alpha), Vec2::ZERO, 256.0).unwrap();
            assert_eq!(attr3(&layer, Mesh::ATTRIBUTE_POSITION).len(), quad_side(subdiv).pow(2));
            assert_eq!(triangles(&layer).len(), count);
        }
    }

    /// Off: the stored surface draws exactly what was drawn before smoothing came.
    #[test]
    fn stored_quadrants_are_the_land_grid() {
        let land = hilly_land();
        let mesh = quadrant_mesh(&land, &stored(&land), 3, None, Vec2::ZERO, 256.0).unwrap();
        let pos = attr3(&mesh, Mesh::ATTRIBUTE_POSITION);
        let h = land.heights.as_ref().unwrap();
        assert_eq!(pos.len(), QUAD_SIDE * QUAD_SIDE);
        for (v, p) in pos.iter().enumerate() {
            let (gr, gc) = (16 + v / QUAD_SIDE, 16 + v % QUAD_SIDE);
            assert_eq!(*p, [gc as f32 * SPACING, gr as f32 * SPACING, h[gr * SIDE + gc]]);
        }
        let Some(VertexAttributeValues::Float32x4(col)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!() };
        assert_eq!(col[0][..3], land.colors.as_ref().unwrap()[16 * SIDE + 16].map(srgb_to_linear));
        assert!(attr3(&mesh, Mesh::ATTRIBUTE_NORMAL).iter().all(|n| *n == [0.0, 0.0, 1.0]));
    }


    #[test]
    fn surface_height_planes_match_real_mesh_triangles() {
        let h: Vec<_> = (0..SIDE * SIDE).map(|i| ((i * 17 + i / SIDE * 11) % 73) as f32 * 3.25 - 90.0).collect();
        let land = Land { heights: Some(h.clone()), ..default() };
        for q in 0..4 {
            let mesh = quadrant_mesh(&land, &stored(&land), q, None, Vec2::new(-8192.0, -4096.0), 256.0).unwrap();
            let VertexAttributeValues::Float32x3(vertices) = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() else { panic!() };
            let triangles = triangles(&mesh);
            for (n, triangle) in triangles.iter().enumerate() {
                let v = triangle.map(|i| Vec3::from_array(vertices[i as usize]));
                let square = n / 2;
                let x = (q as usize % 2) * 16 + square % 16;
                let y = (q as usize / 2) * 16 + square / 16;
                let i = y * SIDE + x;
                let planes = crate::terrain_surface::height_planes(h[i], h[i + 1], h[i + SIDE], h[i + SIDE + 1]);
                for bary in [[0.2, 0.3, 0.5], [0.8, 0.1, 0.1], [0.0, 0.5, 0.5], if n % 2 == 0 { [0.5, 0.0, 0.5] } else { [0.5, 0.5, 0.0] }] {
                    let p = v[0] * bary[0] + v[1] * bary[1] + v[2] * bary[2];
                    let f = p.truncate() / SPACING - Vec2::new(x as f32, y as f32);
                    let plane = planes[n % 2];
                    let z = plane[0] + f.x * plane[1] + f.y * plane[2];
                    assert!((z - p.z).abs() < 0.001, "quadrant={q} triangle={n}");
                    if (f.y - f.x).abs() > 0.0001 {
                        assert_eq!(usize::from(f.y > f.x), n % 2, "actual mesh diagonal");
                    } else {
                        for plane in planes {
                            assert!((plane[0] + f.x * plane[1] + f.y * plane[2] - p.z).abs() < 0.001, "shared diagonal");
                        }
                    }
                }
            }
        }
    }

    fn sloped_land() -> Land {
        // A slope rising to the east and, less, to the north.
        let heights = (0..SIDE * SIDE).map(|i| (i % SIDE) as f32 * 40.0 + (i / SIDE) as f32 * 15.0).collect();
        let n = Vec3::new(-40.0 / SPACING, -15.0 / SPACING, 1.0).normalize() * 127.0;
        Land { heights: Some(heights), normals: Some(vec![[n.x as i8, n.y as i8, n.z as i8]; SIDE * SIDE]), ..Default::default() }
    }

    #[test]
    fn texture_repeat_and_direction() {
        // Quadrant 3 (north-east) of cell (-17, 0): u and v grow with world x and y.
        let origin = Vec2::new(-17.0 * 4096.0, 0.0);
        let mesh = quadrant_mesh(&sloped_land(), &stored(&sloped_land()), 3, None, origin, 256.0).unwrap();
        let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
        assert_eq!(uv[0], [(origin.x + 2048.0) / 256.0, 2048.0 / 256.0]);
        // One repeat every two grid squares, eastwards and northwards.
        assert_eq!(uv[2][0] - uv[0][0], 1.0);
        assert_eq!(uv[2 * QUAD_SIDE][1] - uv[0][1], 1.0);
    }

    #[test]
    fn tangents_match_the_generator() {
        let mesh = quadrant_mesh(&sloped_land(), &stored(&sloped_land()), 0, None, Vec2::ZERO, 256.0).unwrap();
        let Some(VertexAttributeValues::Float32x4(ours)) = mesh.attribute(Mesh::ATTRIBUTE_TANGENT).cloned() else { panic!() };
        let mut generated = mesh.clone();
        generated.generate_tangents().unwrap();
        let Some(VertexAttributeValues::Float32x4(theirs)) = generated.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
        let Some(VertexAttributeValues::Float32x3(normals)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!() };
        for ((a, b), n) in ours.iter().zip(theirs).zip(normals) {
            let (ta, tb) = (Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2]));
            assert!(ta.dot(tb) > 0.99, "{a:?} {b:?}");
            assert_eq!(a[3], b[3]);
            assert!(ta.dot(Vec3::from_array(*n)).abs() < 1e-3 && (ta.length() - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn a_folded_mesh_carries_its_layers_opacities_and_keeps_the_base() {
        let land = sloped_land();
        let n = QUAD_SIDE * QUAD_SIDE;
        let v = 5 * QUAD_SIDE + 7;
        let layer = |o: f32| {
            let mut a = vec![0.0; n];
            a[v] = o;
            a
        };
        let alphas = [layer(0.2), layer(0.4), layer(0.6), layer(0.8)];
        let refs: Vec<&[f32]> = alphas.iter().map(Vec::as_slice).collect();
        // A repeat that does not divide the cell: four layers, the mesh keeps its texture
        // coordinate.
        assert_eq!((folded_layers(256.0), folded_layers(300.0), folded_layers(0.0)), (FOLDED_LAYERS, FOLDED_LAYERS_WITH_UV, FOLDED_LAYERS_WITH_UV));
        let base = quadrant_mesh(&land, &stored(&land), 0, None, Vec2::ZERO, 300.0).unwrap();
        let folded = folded_mesh(&land, &stored(&land), 0, &refs, Vec2::ZERO, 300.0).unwrap();
        // The base's own geometry: every triangle, the same positions, normals and texture
        // coordinates, so the depth prepass and the shadows see the same ground.
        assert_eq!(triangles(&folded), triangles(&base));
        for a in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL, Mesh::ATTRIBUTE_UV_0] {
            assert_eq!(folded.attribute(a).unwrap().get_bytes(), base.attribute(a).unwrap().get_bytes());
        }
        let Some(VertexAttributeValues::Float32x4(col)) = folded.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!() };
        let Some(VertexAttributeValues::Float32x2(uv_b)) = folded.attribute(Mesh::ATTRIBUTE_UV_1) else { panic!() };
        let Some(VertexAttributeValues::Float32x4(tan)) = folded.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
        let Some(VertexAttributeValues::Float32x4(base_tan)) = base.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
        // As terrain.wesl reads them back.
        let read = |i: usize| [col[i][3], uv_b[i][0], uv_b[i][1], tan[i][3].abs() - 1.0];
        let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
        assert!(close(read(v), [0.2, 0.4, 0.6, 0.8]), "{:?}", read(v));
        assert!(close(read(0), [0.0; 4]), "{:?}", read(0));
        // The tangent's direction and handedness are the base's.
        for (t, b) in tan.iter().zip(base_tan) {
            assert_eq!(t[..3], b[..3]);
            assert_eq!(t[3].signum(), b[3].signum());
        }
        // The game's repeat: six layers, the fifth and sixth in the first texture coordinate,
        // which is the vertex's place in the cell over the repeat but for whole repeats (the
        // cell's origin is a whole number of them away), so the shader can work it out.
        let six = [layer(0.1), layer(0.2), layer(0.3), layer(0.4), layer(0.5), layer(0.6)];
        let six_refs: Vec<&[f32]> = six.iter().map(Vec::as_slice).collect();
        let origin = Vec2::new(-17.0 * 4096.0, 3.0 * 4096.0);
        let all = folded_mesh(&land, &stored(&land), 0, &six_refs, origin, 256.0).unwrap();
        let Some(VertexAttributeValues::Float32x2(uv)) = all.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
        assert!(close([uv[v][0], uv[v][1], 0.0, 0.0], [0.5, 0.6, 0.0, 0.0]) && uv[0] == [0.0, 0.0]);
        let with_uv = quadrant_mesh(&land, &stored(&land), 0, None, origin, 256.0).unwrap();
        let Some(VertexAttributeValues::Float32x2(real)) = with_uv.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
        let Some(VertexAttributeValues::Float32x3(pos)) = with_uv.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        for (uv, p) in real.iter().zip(pos) {
            let worked_out = [p[0] / 256.0, p[1] / 256.0];
            assert_eq!(((uv[0] - worked_out[0]).fract(), (uv[1] - worked_out[1]).fract()), (0.0, 0.0), "{uv:?} {p:?}");
        }
        // Fewer layers: the others' opacities are 0.
        let two = folded_mesh(&land, &stored(&land), 0, &refs[..2], Vec2::ZERO, 300.0).unwrap();
        let Some(VertexAttributeValues::Float32x2(uv_b)) = two.attribute(Mesh::ATTRIBUTE_UV_1) else { panic!() };
        let Some(VertexAttributeValues::Float32x4(tan)) = two.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
        assert_eq!((uv_b[v], tan[v][3]), ([0.4, 0.0], TANGENT_SIGN));
    }

    #[test]
    fn the_shader_is_told_how_many_layers_and_which_have_normal_maps() {
        let image = Handle::<Image>::default();
        let layers = TerrainLayers { count: 3, diffuse0: Some(image.clone()), normal0: Some(image.clone()), diffuse1: Some(image.clone()), diffuse2: Some(image.clone()), normal2: Some(image.clone()), ..default() };
        let uniform = TerrainLayersUniform::from(&layers);
        assert_eq!((uniform.counts, uniform.tile.x), (UVec4::new(3, 0b101, 0, 0), 0.0));
        // No more layers than the mesh can carry: four with its own texture coordinate, six
        // when the shader works it out.
        assert_eq!(TerrainLayersUniform::from(&TerrainLayers { count: 9, ..default() }).counts.x, FOLDED_LAYERS_WITH_UV as u32);
        let six = TerrainLayersUniform::from(&TerrainLayers { count: 9, tile: 256.0, normal5: Some(image), ..default() });
        assert_eq!((six.counts, six.tile.x), (UVec4::new(FOLDED_LAYERS as u32, 1 << 5, 0, 0), 256.0));
    }

    // CPU mirror of terrain_weights.wesl, line for line (its constants are checked against
    // the file below).
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    // A fixture gain for the height function's own tests (the default is 8, tested above).
    const HEIGHT_GAIN: f32 = 4.0;
    const HEIGHT_LIMIT: f32 = 0.25;
    const DEPTH: f32 = 0.10;

    fn luma(c: [f32; 3]) -> f32 {
        c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2]
    }

    fn terrain_height(texel: [f32; 3], reference: [f32; 3], gain: f32) -> f32 {
        (gain * (luma(texel) - luma(reference))).clamp(-HEIGHT_LIMIT, HEIGHT_LIMIT)
    }

    fn ordered_shares(a: [f32; 6], n: usize) -> [f32; 7] {
        let mut w = [0.0; 7];
        let mut remaining = 1.0;
        for i in (0..n.min(6)).rev() {
            let s = a[i].clamp(0.0, 1.0);
            w[i + 1] = s * remaining;
            remaining *= 1.0 - s;
        }
        w[0] = remaining;
        w
    }

    fn height_weights(w: [f32; 7], h: [f32; 7], depth: f32) -> [f32; 7] {
        let mut p = w.map(|x| x.max(0.0));
        let total: f32 = p.iter().sum();
        if total <= 0.0 {
            return [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        }
        let mut score = [0.0f32; 7];
        let mut highest = 0.0f32;
        for i in 0..7 {
            p[i] /= total;
            score[i] = p[i] + h[i].clamp(-p[i], p[i]);
            highest = highest.max(score[i]);
        }
        let d = depth.max(MIN_DEPTH);
        let q: [f32; 7] = std::array::from_fn(|i| p[i] * (d - (highest - score[i])).max(0.0));
        let sum: f32 = q.iter().sum();
        q.map(|x| x / sum)
    }

    fn close7(a: [f32; 7], b: [f32; 7], tol: f32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tol)
    }

    #[test]
    fn the_weights_shader_is_valid_wgsl_and_matches_the_mirror() {
        use wgpu::naga;
        let source = include_str!("../../../nvf-terrain/src/terrain_weights.wesl");
        let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
        for line in [
            "const TERRAIN_LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);",
            "const TERRAIN_HEIGHT_LIMIT: f32 = 0.25;",
        ] {
            assert!(source.contains(line), "terrain_weights.wesl must declare `{line}` (the tests' mirror)");
        }
        // terrain.wesl takes those functions by name, only with the switch on.
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl");
        assert!(terrain.contains("@if(TERRAIN_HEIGHT_BLEND) import nvforever::terrain_weights::{terrain_height, terrain_ordered_shares, terrain_height_weights};"));
        for f in ["fn terrain_height(", "fn terrain_ordered_shares(", "fn terrain_height_weights("] {
            assert!(source.contains(f), "{f}");
        }
    }

    #[test]
    fn height_reference_sampling_is_valid_wgsl() {
        use wgpu::naga;
        // Validate the actual shared reference sampler, including its texture/sampler
        // arguments and explicit LOD. Runtime smoke covers the active binding form.
        // Line endings as checked out (CRLF on Windows) normalised before cutting the function out.
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        // From the plain-value helper through the non-bindless reader that calls it; the WESL
        // conditions in front of each `fn` are left out of the cut.
        let start = terrain.find("fn height_reference_at(").unwrap();
        let reader = terrain.find("fn height_reference(").unwrap();
        let end = reader + terrain[reader..].find("\n}\n").unwrap() + 2;
        let source = format!("struct View {{ mip_bias: f32 }} @group(0) @binding(0) var<uniform> view: View;\n{}", terrain[start..end].replace("@if(TERRAIN_HEIGHT_BLEND) ", ""));
        let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
    }

    #[test]
    fn ordered_shares_give_what_the_mix_chain_gives() {
        // Synthetic colours and opacities (no texture's values), the chain of terrain.wesl's
        // ordinary path against the weighted sum, within rounding.
        let mut seed = 0x2550u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for case in 0..400 {
            let n = case % 7;
            let mut a = [0.0f32; 6];
            for x in a.iter_mut().take(n) {
                // Zeros, ones, tiny shares and the rest.
                *x = match (next() * 5.0) as u32 {
                    0 => 0.0,
                    1 => 1.0,
                    2 => 1e-4,
                    _ => next(),
                };
            }
            let colours: Vec<[f32; 3]> = (0..7).map(|_| [next(), next(), next()]).collect();
            let mut chain = colours[0];
            for (k, layer) in colours[1..=n].iter().enumerate() {
                for (x, l) in chain.iter_mut().zip(layer) {
                    *x = *x * (1.0 - a[k]) + l * a[k];
                }
            }
            let w = ordered_shares(a, n);
            assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5, "{w:?}");
            assert!(w.iter().all(|x| *x >= 0.0) && w[n + 1..].iter().all(|x| *x == 0.0), "{w:?}");
            for (c, want) in chain.iter().enumerate() {
                let sum: f32 = w.iter().zip(&colours).map(|(w, colour)| w * colour[c]).sum();
                assert!((sum - want).abs() < 1e-5, "case {case}: {sum} vs {want}");
            }
            // A sufficiently large depth converges to the ordered shares, even though
            // equal heights at the starting depth now sharpen unequal shares.
            assert!(close7(height_weights(w, [0.1; 7], 1e6), w, 2e-6));
        }
    }

    #[test]
    fn height_weights_keep_what_the_data_paints() {
        let heights = [0.2, -0.25, 0.25, 0.0, -0.1, 0.15, 0.05];
        for (paint, expected) in [
            ([0.0; 6], [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            ([1.0; 6], [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
            ([0.5, 0.7, 1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
        ] {
            assert_eq!(height_weights(ordered_shares(paint, 6), heights, DEPTH), expected);
        }
        let w = ordered_shares([0.4, 0.0, 1e-4, 0.6, 0.0, 0.3], 6);
        let f = height_weights(w, heights, DEPTH);
        for (fi, wi) in f.iter().zip(w) {
            assert!(*fi >= 0.0 && fi.is_finite(), "{f:?}");
            if wi == 0.0 {
                assert_eq!(*fi, 0.0);
            }
        }
        assert!((f.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(height_weights([0.0; 7], heights, DEPTH), [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let half = [0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0];
        let f = height_weights(half, [-0.05, 0.05, 0.0, 0.0, 0.0, 0.0, 0.0], DEPTH);
        assert!(close7(f, [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0], 1e-6), "{f:?}");
        assert!(close7(height_weights(half, [0.0; 7], DEPTH), half, 1e-6));
        let unequal = [0.6, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(height_weights(unequal, [0.0; 7], DEPTH), [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        // Inactive heights have no vote, even at their extremes.
        assert_eq!(height_weights(half, [0.0, 0.0, 0.25, -0.25, 0.25, -0.25, 0.25], DEPTH), height_weights(half, [0.0; 7], DEPTH));
    }

    #[test]
    fn depth_weights_are_continuous_at_share_and_height_boundaries() {
        let epsilon = 1e-6;
        // Appearance/disappearance, equal shares, a score crossing the depth cutoff,
        // and a score crossing the share cap. No equal-height gate or special cases.
        for h in [[0.0; 7], [-0.05, 0.05, 0.0, 0.0, 0.0, 0.0, 0.0], [0.25, -0.25, 0.0, 0.0, 0.0, 0.0, 0.0]] {
            for a in [0.0f32, 1e-4, 0.25, 0.45, 0.5, 0.55, 0.75, 1.0] {
                let weights = |a: f32| height_weights(ordered_shares([a, 0.0, 0.0, 0.0, 0.0, 0.0], 1), h, DEPTH);
                assert!(close7(weights((a - epsilon).max(0.0)), weights((a + epsilon).min(1.0)), 1e-4), "a={a} h={h:?}");
            }
        }
        let half = [0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0];
        for h in [-0.1, 0.0, 0.1] {
            let weights = |h| height_weights(half, [0.0, h, 0.0, 0.0, 0.0, 0.0, 0.0], DEPTH);
            assert!(close7(weights(h - epsilon), weights(h + epsilon), 1e-4));
        }
    }

    #[test]
    fn large_depth_converges_to_ordered_shares() {
        let w = ordered_shares([0.4, 0.0, 1e-4, 0.6, 0.0, 0.3], 6);
        let h = [0.2, -0.25, 0.25, 0.0, -0.1, 0.15, 0.05];
        let error = |d| height_weights(w, h, d).iter().zip(w).map(|(a, b)| (a - b).abs()).sum::<f32>();
        assert!(error(100.0) < error(1.0));
        assert!(error(1e6) < 2e-6);
    }

    #[test]
    fn height_blend_parameters_parse_without_changing_the_environment() {
        assert_eq!(HeightBlendParams::default().gain, 8.0);
        assert_eq!(HeightBlendParams::default().depth, DEPTH);
        assert_eq!(parse_height_blend("0.10:8"), Ok(HeightBlendParams::default()));
        assert_eq!(parse_height_blend("0.10:8:global"), Ok(HeightBlendParams::default()));
        assert_ne!(parse_height_blend("0.10:4"), Ok(HeightBlendParams::default()));
        let local = parse_height_blend("0.05:8:local").unwrap();
        assert_eq!(local.uniform(), Vec4::new(0.05, 8.0, 1.0, 0.0));
        assert_eq!(parse_height_blend("1:0").unwrap().uniform(), Vec4::new(1.0, 0.0, 0.0, 0.0));
        assert_eq!(parse_height_blend("0.001:4").unwrap().depth, MIN_DEPTH);
        for invalid in ["", "0.1", "0.1:4:", "0.1:4:GLOBAL", "0.1:4:local:extra", "0:4", "0.0009:4", "0.00000001:8:local", "-1:4", "NaN:4", "inf:4", "0.1:NaN", "0.1:inf", "0.1:-1", ":4", "0.1:", "abc:4"] {
            assert!(parse_height_blend(invalid).is_err(), "{invalid}");
        }
        // The additional uniform does not enter TerrainLayersKey or enable the effect.
        // Six four-number fields since #3322 (parallax and each layer's depth).
        assert_eq!(TerrainLayersUniform::min_size().get(), 96);
        let off = TerrainLayers::default();
        assert!(!TerrainLayersKey::from(&off).height_blend);
        assert_eq!(TerrainLayersUniform::from(&off).height, height_blend_params().uniform());
    }

    #[test]
    fn a_texel_height_is_its_brightness_over_its_textures_mean() {
        assert_eq!(terrain_height([0.5; 3], [0.5; 3], HEIGHT_GAIN), 0.0);
        assert!((terrain_height([0.55; 3], [0.5; 3], HEIGHT_GAIN) - 0.2).abs() < 1e-6);
        assert_eq!(terrain_height([0.6; 3], [0.5; 3], 0.0), 0.0);
        assert!((terrain_height([0.55; 3], [0.5; 3], 1.0) - 0.05).abs() < 1e-6);
        assert_eq!(terrain_height([0.55; 3], [0.5; 3], 8.0), HEIGHT_LIMIT);
        // A bright texture does not stand higher for being bright: only the texel against
        // its own texture's mean counts.
        assert_eq!(terrain_height([0.9; 3], [0.9; 3], HEIGHT_GAIN), terrain_height([0.1; 3], [0.1; 3], HEIGHT_GAIN));
        assert_eq!(terrain_height([1.0; 3], [0.0; 3], HEIGHT_GAIN), HEIGHT_LIMIT);
        assert_eq!(terrain_height([0.0; 3], [1.0; 3], HEIGHT_GAIN), -HEIGHT_LIMIT);
        // Green counts most, blue least.
        assert!(terrain_height([0.0, 0.1, 0.0], [0.0; 3], HEIGHT_GAIN) > terrain_height([0.1, 0.0, 0.0], [0.0; 3], HEIGHT_GAIN));
    }

    #[test]
    fn height_blending_selects_the_pipeline_and_the_feature_bit() {
        let off = TerrainLayers { count: 2, ..default() };
        let on = TerrainLayers { count: 2, height_blend: true, ..default() };
        assert_eq!((TerrainLayersKey::from(&off), TerrainLayersKey::from(&on)), (TerrainLayersKey { height_blend: false, anti_tiling: false, surface_bake: false, parallax: false }, TerrainLayersKey { height_blend: true, anti_tiling: false, surface_bake: false, parallax: false }));
        assert_eq!((TerrainLayersUniform::from(&off).counts.w, TerrainLayersUniform::from(&on).counts.w), (0, FEATURE_HEIGHT_BLEND));
        assert_eq!(TerrainLayersUniform::from(&on).counts.truncate(), TerrainLayersUniform::from(&off).counts.truncate());
        let main = || RenderPipelineDescriptor { fragment: Some(bevy::render::render_resource::FragmentState { shader_defs: vec!["VERTEX_UVS_A".into()], ..default() }), ..default() };
        let has = |d: &RenderPipelineDescriptor| d.fragment.as_ref().unwrap().shader_defs.contains(&"TERRAIN_HEIGHT_BLEND".into());
        let mut d = main();
        height_blend_def(&mut d, TerrainLayersKey { height_blend: true, anti_tiling: false, surface_bake: false, parallax: false });
        assert!(has(&d));
        let mut d = main();
        height_blend_def(&mut d, TerrainLayersKey { height_blend: false, anti_tiling: false, surface_bake: false, parallax: false });
        assert!(!has(&d), "off: the pipeline there always was");
        let mut prepass = main();
        prepass.vertex.shader_defs.push("PREPASS_PIPELINE".into());
        height_blend_def(&mut prepass, TerrainLayersKey { height_blend: true, anti_tiling: false, surface_bake: false, parallax: false });
        assert!(!has(&prepass), "the prepass draws the same depth either way");
    }

    #[test]
    fn parallax_needs_a_height_map_and_selects_the_main_pass_only() {
        // #3322: the switch alone changes nothing; a held layer's height map and a depth do.
        let image = Handle::<Image>::default();
        let plain = TerrainLayers { count: 2, tile: 256.0, normal1: Some(image.clone()), ..default() };
        let asked = TerrainLayers { parallax: true, ..plain.clone() };
        assert!(!TerrainLayersKey::from(&asked).parallax, "no height map: the pipeline there always was");
        assert_eq!(TerrainLayersUniform::from(&asked).counts, TerrainLayersUniform::from(&plain).counts);
        let mapped = TerrainLayers { height1: Some(image.clone()), parallax_depths: [0.0, 0.04, 0.0, 0.0, 0.0, 0.0], ..asked.clone() };
        assert!(mapped.holds_heights() && TerrainLayersKey::from(&mapped).parallax);
        let u = TerrainLayersUniform::from(&mapped);
        assert_eq!(u.counts.y, 0b10 | 0b10 << HEIGHT_BITS_SHIFT, "layer 1's normal map and height map, each in its bits");
        assert_eq!(u.counts.w, FEATURE_PARALLAX);
        assert_eq!(u.parallax, Vec4::new(PARALLAX_SCALE, PARALLAX_LAYERS, PARALLAX_FADE.0, PARALLAX_FADE.1));
        assert_eq!((u.depths_low, u.depths_high), (Vec4::new(0.0, 0.04, 0.0, 0.0), Vec4::ZERO));
        assert_eq!(TerrainLayersUniform::from(&mapped).counts.truncate(), TerrainLayersUniform::from(&TerrainLayers { parallax: false, ..mapped.clone() }).counts.truncate(), "the switch moves only the feature bit");
        // Off with height maps held: the old pipeline, the height bits still recorded.
        let off = TerrainLayers { parallax: false, ..mapped.clone() };
        assert!(!TerrainLayersKey::from(&off).parallax && TerrainLayersUniform::from(&off).counts.w == 0);
        // A height map past the layers drawn, or a depth of 0: nothing to march.
        let past = TerrainLayers { count: 1, height3: Some(image.clone()), parallax_depths: [0.04; 6], parallax: true, tile: 256.0, ..default() };
        assert_eq!((past.height_bits(), past.holds_heights(), TerrainLayersKey::from(&past).parallax), (0, false, false));
        let flat = TerrainLayers { parallax_depths: [0.0; 6], ..mapped.clone() };
        assert!(!TerrainLayersKey::from(&flat).parallax);
        // The mesh terrain blend's bake copy keeps the unshifted surface.
        assert!(!TerrainLayersKey::from(&TerrainLayers { surface_bake: true, ..mapped.clone() }).parallax);
        // #7343: with anti-tiling too (the march over the anti-tiling taps), both feature bits
        // set; a repeat that cannot place anti-tiling leaves parallax on alone.
        let anti = TerrainLayers { anti_tiling: true, texture_repeat: 256.0, ..mapped.clone() };
        assert_eq!(TerrainLayersKey::from(&anti), TerrainLayersKey { height_blend: false, anti_tiling: true, surface_bake: false, parallax: true });
        assert_eq!(TerrainLayersUniform::from(&anti).counts.w, FEATURE_ANTI_TILING | FEATURE_PARALLAX);
        assert_eq!(TerrainLayersKey::from(&TerrainLayers { anti_tiling: true, texture_repeat: 0.0, ..mapped.clone() }), TerrainLayersKey { height_blend: false, anti_tiling: false, surface_bake: false, parallax: true });
        assert!(!TerrainLayersKey::from(&TerrainLayers { surface_bake: true, ..anti.clone() }).parallax, "an anti-tiled bake copy keeps the unshifted surface too");
        // The pipeline: the main pass only, and only with the key.
        let key = |parallax: bool, surface_bake: bool| TerrainLayersKey { height_blend: false, anti_tiling: false, surface_bake, parallax };
        let main = || RenderPipelineDescriptor { fragment: Some(bevy::render::render_resource::FragmentState { shader_defs: vec!["VERTEX_UVS_A".into()], ..default() }), ..default() };
        let has = |d: &RenderPipelineDescriptor| d.fragment.as_ref().unwrap().shader_defs.contains(&"TERRAIN_PARALLAX".into());
        let mut d = main();
        parallax_def(&mut d, key(true, false));
        assert!(has(&d));
        let mut d = main();
        parallax_def(&mut d, key(false, false));
        assert!(!has(&d), "off: the pipeline there always was");
        let mut d = main();
        parallax_def(&mut d, key(true, true));
        assert!(!has(&d), "never on a bake copy");
        let mut d = main();
        parallax_def(&mut d, TerrainLayersKey { anti_tiling: true, ..key(true, false) });
        assert!(has(&d), "with anti-tiling too (#7343): the march over its taps");
        let mut prepass = main();
        prepass.vertex.shader_defs.push("PREPASS_PIPELINE".into());
        parallax_def(&mut prepass, TerrainLayersKey { anti_tiling: true, ..key(true, false) });
        assert!(!has(&prepass), "the anti-tiled prepass draws the unshifted surface too");
        let mut prepass = main();
        prepass.vertex.shader_defs.push("PREPASS_PIPELINE".into());
        parallax_def(&mut prepass, key(true, false));
        assert!(!has(&prepass), "the prepass and the shadows draw the unshifted surface");
        // Height blending's switch does not bring parallax in, nor the other way round.
        let mut d = main();
        height_blend_def(&mut d, key(true, false));
        assert!(!has(&d) && d.fragment.as_ref().unwrap().shader_defs.len() == 1);
    }

    /// #3322 review: terrain.wesl's `TerrainLayers` and `TerrainIndices` are the Rust side's
    /// uniform and bindless index table, field for field.
    #[test]
    fn the_shader_structs_match_the_rust_layouts() {
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        let fields = |name: &str| -> Vec<(String, String)> {
            let body = terrain.split(&format!("struct {name} {{\n")).nth(1).unwrap_or_else(|| panic!("struct {name}")).split("\n}").next().unwrap();
            body.lines()
                .map(|l| l.split("//").next().unwrap().trim())
                .filter(|l| !l.is_empty())
                .map(|l| {
                    let (n, t) = l.trim_end_matches(',').split_once(':').unwrap();
                    (n.trim().to_string(), t.trim().to_string())
                })
                .collect()
        };
        let layers = fields("TerrainLayers");
        let names: Vec<&str> = layers.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["counts", "tile", "height", "parallax", "depths_low", "depths_high"], "TerrainLayersUniform's fields, in order");
        assert!(layers[0].1 == "vec4<u32>" && layers[1..].iter().all(|(_, t)| t == "vec4<f32>"), "{layers:?}");
        assert_eq!(TerrainLayersUniform::min_size().get(), 16 * layers.len() as u64);
        // The index table: one u32 per index of range(50..71) (the data, then every texture).
        let indices = fields("TerrainIndices");
        assert_eq!(indices.len(), 71 - 50);
        assert!(indices.iter().all(|(_, t)| t == "u32"));
        let heights: Vec<&str> = indices.iter().map(|(n, _)| n.as_str()).filter(|n| n.starts_with("height")).collect();
        assert_eq!(heights, ["height0", "height1", "height2", "height3", "height4", "height5", "height_base"], "bindings 64 to 70, last");
        assert!(terrain.contains("    height0: u32,   // 64") && terrain.contains("    height5: u32,   // 69"));
        assert!(terrain.contains("    height_base: u32, // 70"));
        assert!(include_str!("../../../nvf-terrain/src/terrain.rs").contains("index_table(range(50..71), binding(100))"));
    }

    #[test]
    fn height_maps_take_their_layers_slots_and_keep_their_own_depths() {
        // #3322: the layers' order; a layer without a height map keeps its slot empty and
        // depth 0; each layer keeps its own set's depth, the deepest scales the march.
        let a: Handle<Image> = uuid_handle!("5a3e2b5c-3322-4c1e-8f00-000000000001");
        let b: Handle<Image> = uuid_handle!("5a3e2b5c-3322-4c1e-8f00-000000000002");
        let (slots, depths) = layer_height_slots(vec![None, Some((a.clone(), 0.02)), None, Some((b.clone(), 0.05))]);
        assert_eq!(slots, [None, Some(a.clone()), None, Some(b.clone()), None, None]);
        assert_eq!(depths, [0.0, 0.02, 0.0, 0.05, 0.0, 0.0]);
        let (slots, depths) = layer_height_slots(vec![None, None]);
        assert!(slots.iter().all(Option::is_none) && depths == [0.0; 6], "no height map: nothing to march");
        let [height0, height1, height2, height3, height4, height5] = slots_of(&a, &b);
        let l = TerrainLayers { count: 4, tile: 256.0, parallax_depths: depths_of(), height0, height1, height2, height3, height4, height5, ..default() };
        assert_eq!(l.height_bits(), 0b1010, "bit k for layer k");
        assert_eq!((l.layer_depths(), l.parallax_scale()), ([0.0, 0.02, 0.0, 0.05, 0.0, 0.0], PARALLAX_SCALE));
        let u = TerrainLayersUniform::from(&l);
        assert_eq!((u.parallax.x, u.depths_low, u.depths_high), (PARALLAX_SCALE, Vec4::new(0.0, 0.02, 0.0, 0.05), Vec4::ZERO));
        // The base's (#3846): its own bit and depth, clamped as a layer's, alone enough to march.
        let based = TerrainLayers { height_base: Some(a.clone()), base_depth: 0.04, ..l.clone() };
        assert_eq!((based.height_bits(), TerrainLayersUniform::from(&based).depths_high, TerrainLayersUniform::from(&based).counts.y >> HEIGHT_BITS_SHIFT), (0b100_1010, Vec4::new(0.0, 0.0, 0.04, 0.0), 0b100_1010));
        let alone = TerrainLayers { height_base: Some(a.clone()), base_depth: 9.0, parallax: true, texture_repeat: 256.0, ..default() };
        assert_eq!((alone.height_bits(), alone.marched_base_depth(), alone.holds_heights(), TerrainLayersKey::from(&alone).parallax), (1 << BASE_HEIGHT, PARALLAX_SCALE, true, true));
        assert!(!TerrainLayers { base_depth: 0.04, ..default() }.holds_heights(), "a depth without a map is none");
        // Only the layers drawn count: with three, the fourth's map and depth are left out.
        let three = TerrainLayers { count: 3, ..l.clone() };
        assert_eq!((three.height_bits(), three.layer_depths()), (0b10, [0.0, 0.02, 0.0, 0.0, 0.0, 0.0]));
        // Without the shader-worked coordinate four layers are drawn, so a fifth's map is not.
        let carried = TerrainLayers { count: 6, tile: 0.0, height4: Some(a.clone()), parallax_depths: [0.05; 6], ..default() };
        assert_eq!((carried.height_bits(), carried.holds_heights()), (0, false));

        fn slots_of(a: &Handle<Image>, b: &Handle<Image>) -> [Option<Handle<Image>>; 6] {
            layer_height_slots(vec![None, Some((a.clone(), 0.02)), None, Some((b.clone(), 0.05))]).0
        }
        fn depths_of() -> [f32; 6] {
            [0.0, 0.02, 0.0, 0.05, 0.0, 0.0]
        }
    }

    /// A CPU statement of terrain.wesl's march (`parallax_shift` over `parallax_depth_at`:
    /// the vendored parallax_mapping.wesl's linear search, grazing clamp and relief search)
    /// on the march's scale `scale`, for a depth function already on that scale.
    fn parallax_march(depth_at: &dyn Fn(Vec2) -> f32, vt: Vec3, scale: f32) -> Vec2 {
        parallax_march_with(depth_at, vt, scale, PARALLAX_LAYERS, true)
    }

    /// The march with `layers` and either the relief search (`relief`, terrain.wesl now) or
    /// the round-1 shader's occlusion refinement and unclamped divisor (kept here only to
    /// show what the round-1 pictures showed).
    fn parallax_march_with(depth_at: &dyn Fn(Vec2) -> f32, vt: Vec3, scale: f32, layers: f32, relief: bool) -> Vec2 {
        let steepness = if relief { vt.z.abs().clamp(0.0, 1.0) } else { vt.z.abs().max(1e-3) };
        let layer_count = layers + (1.0 - layers) * steepness;
        let layer_depth = 1.0 / layer_count;
        let divisor = if relief {
            let sin2 = (1.0 - steepness * steepness).max(0.0);
            (steepness * steepness + PARALLAX_GRAZING_K * sin2 * sin2).sqrt()
        } else {
            steepness
        };
        let mut delta = scale * layer_depth * Vec2::new(vt.x, -vt.y) / divisor;
        let (mut shift, mut current, mut depth) = (Vec2::ZERO, 0.0, depth_at(Vec2::ZERO));
        if relief && depth <= 0.0 {
            return Vec2::ZERO;
        }
        let mut i = 0;
        while depth > current && i <= layer_count as i32 {
            current += layer_depth;
            shift += delta;
            depth = depth_at(shift);
            i += 1;
        }
        if relief {
            delta *= 0.5;
            let mut step_depth = 0.5 * layer_depth;
            shift -= delta;
            current -= step_depth;
            for _ in 0..PARALLAX_RELIEF_STEPS {
                depth = depth_at(shift);
                delta *= 0.5;
                step_depth *= 0.5;
                if depth > current {
                    shift += delta;
                    current += step_depth;
                } else {
                    shift -= delta;
                    current -= step_depth;
                }
            }
            return shift;
        }
        let previous = shift - delta;
        let next_depth = depth - current;
        let previous_depth = depth_at(previous) - current + layer_depth;
        let gap = next_depth - previous_depth;
        let weight = if gap.abs() > 1e-6 { next_depth / gap } else { 0.0 };
        shift.lerp(previous, weight)
    }

    /// A view `elevation` degrees above flat ground, looking along +u (east): the vector
    /// towards the surface in the tangent frame.
    fn view_at(elevation: f32) -> Vec3 {
        let e = elevation.to_radians();
        Vec3::new(e.cos(), 0.0, -e.sin())
    }

    /// The ground pack's generated height map (nvf-assets pbr_field/ground.rs: 256 texels a
    /// repeat, a ridge 8 texels wide every 64, high on the ridges and low elsewhere) as the
    /// march's depth for one fully painted layer at the scale's depth: 0 on a ridge, 1 off.
    fn ground_pack_depth(p: Vec2) -> f32 {
        let on = |c: f32| (c * 256.0).rem_euclid(64.0) < 8.0;
        if on(p.x) || on(p.y) { 0.0 } else { 1.0 }
    }

    /// The march's horizontal-shift-per-unit-depth at `elevation` degrees above flat ground
    /// under the monotonic grazing denominator (`sqrt(c^2 + PARALLAX_GRAZING_K * (1 - c^2)^2)`).
    fn grazing_slope(elevation: f32) -> f32 {
        let e = elevation.to_radians();
        let (c, s) = (e.sin(), e.cos());
        let denom = (c * c + PARALLAX_GRAZING_K * (1.0 - c * c).powi(2)).sqrt();
        s / denom
    }

    #[test]
    fn the_march_moves_a_sunk_layer_by_its_depth_over_the_views_slope() {
        // #3322 round 2 / #8229: the shift is in texture-coordinate units (one texture repeat,
        // 256 world units on the landscape), using the monotonic grazing denominator
        // `sqrt(c^2 + PARALLAX_GRAZING_K * (1 - c^2)^2)`; the relief search ends within a
        // thirty-second of a layer's step of it.
        let floor = |_: Vec2| 1.0;
        let e = 20f32.to_radians();
        let (c, s) = (e.sin(), e.cos());
        let want = PARALLAX_SCALE * grazing_slope(20.0);
        let shift = parallax_march(&floor, view_at(20.0), PARALLAX_SCALE);
        assert!((shift.x - want).abs() < 2e-3 && shift.y == 0.0, "{shift} against {want}");
        // The frame's signs: towards +B (Bevy's bitangent, -v on the landscape) moves -v.
        let sideways = parallax_march(&floor, Vec3::new(0.0, s, -c), PARALLAX_SCALE);
        assert!(sideways.x == 0.0 && (sideways.y + want).abs() < 2e-3, "{sideways}");
        // At the surface already (a ridge's top): nothing, not a step backwards.
        assert_eq!(parallax_march(&|_| 0.0, view_at(20.0), PARALLAX_SCALE), Vec2::ZERO);
    }

    #[test]
    fn the_march_is_bounded_at_grazing_views() {
        // #3322 round 2 / #8229: the monotonic grazing denominator bounds the full-depth shift
        // at `PARALLAX_SCALE / sqrt(PARALLAX_GRAZING_K)` (2x) and never reverses direction as
        // elevation drops from straight down (90 deg) to the horizon (0 deg).
        let floor = |_: Vec2| 1.0;
        let limit = PARALLAX_SCALE / PARALLAX_GRAZING_K.sqrt();
        let mut prev = -1.0f32;
        for elevation in (0..=90).rev() {
            let shift = parallax_march(&floor, view_at(elevation as f32), PARALLAX_SCALE);
            assert!(shift.is_finite() && shift.length() <= limit * 1.001, "{elevation} degrees: {shift}");
            assert!(shift.x >= prev - 2e-3, "non-monotonic reversal at {elevation} deg: {} < {prev}", shift.x);
            prev = shift.x;
        }
        let unclamped = parallax_march_with(&floor, view_at(3.0), PARALLAX_SCALE, 8.0, false);
        assert!(unclamped.length() > 1.0, "round 1 at 3 degrees: {unclamped}");
        let shader = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        assert!(shader.contains(&format!("const PARALLAX_GRAZING: f32 = {PARALLAX_GRAZING};")));
        assert!(shader.contains(&format!("const PARALLAX_GRAZING_K: f32 = {PARALLAX_GRAZING_K};")));
        assert!(shader.contains(&format!("const PARALLAX_RELIEF_STEPS: u32 = {PARALLAX_RELIEF_STEPS}u;")));
    }

    /// Where along +u from `u0` the ray (seen `elevation` degrees above the ground) first goes
    /// below the ground pack's surface, found by small steps: the shift a perfect march would
    /// return, `None` when the ray stays above it within the full depth.
    fn first_crossing(u0: f32, elevation: f32) -> Option<f32> {
        first_crossing_at(u0, elevation, PARALLAX_SCALE, 1.0)
    }

    /// [`first_crossing`] for a march on the scale `scale` over the pack's ridges, the ground
    /// between them sunk to `sunk` of that scale (its depth over the scale) [#7342].
    fn first_crossing_at(u0: f32, elevation: f32, scale: f32, sunk: f32) -> Option<f32> {
        let e = elevation.to_radians();
        let steepness = e.sin();
        let sin2 = (1.0 - steepness * steepness).max(0.0);
        let denom = (steepness * steepness + PARALLAX_GRAZING_K * sin2 * sin2).sqrt();
        let full = scale * e.cos() / denom;
        (0..=4000).map(|k| k as f32 / 4000.0 * full).find(|&s| ground_pack_depth(Vec2::new(u0 + s, 0.5 / 256.0 + 16.0 / 256.0)) * sunk <= s / full + 1e-6)
    }

    #[test]
    fn the_march_meets_the_ground_packs_ridges_where_the_ray_does() {
        // #3322 round 2, the cause of the round-1 pictures' doubled, stair-stepped bands:
        // over the ground pack's sharp ridges the occlusion refinement put each pixel's hit
        // between two layers' guesses, so a ridge's wall showed once per layer, and at 8
        // layers a step (0.039 of a repeat at 20 degrees) was longer than a ridge is wide
        // (0.031), so rays stepped over ridges. Now each pixel ends where its ray first meets
        // the surface, within a small part of a texel, along a scanline of start points
        // across two ridge periods (v kept between ridges, so only the ridges across +u count).
        let v = 0.5 / 256.0 + 16.0 / 256.0;
        let misses = |elevation: f32, march: &dyn Fn(Vec2) -> Vec2| {
            (0..512)
                .filter(|&k| {
                    let u0 = k as f32 / 512.0 * 0.5;
                    let got = march(Vec2::new(u0, v)).x;
                    first_crossing(u0, elevation).is_none_or(|want| (got - want).abs() > 1.5 / 256.0)
                })
                .count()
        };
        for elevation in [45.0, 30.0, 20.0, 15.0, 12.0] {
            let now = misses(elevation, &|p| parallax_march(&|s| ground_pack_depth(p + s), view_at(elevation), PARALLAX_SCALE));
            assert_eq!(now, 0, "{elevation} degrees: pixels whose hit is not where the ray meets the surface");
        }
        let round_one = misses(20.0, &|p| parallax_march_with(&|s| ground_pack_depth(p + s), view_at(20.0), PARALLAX_SCALE, 8.0, false));
        assert!(round_one > 50, "the round-1 march misplaced {round_one} of 512 at 20 degrees");
    }

    /// The blended depth on the march's scale, as `parallax_depth_at` adds it from a
    /// material's uniform: each layer's share x its depth over the scale x (1 - height, the
    /// height reshaped by the contrast row's part in `tile.z`, #7403), and the base's after
    /// them (#3846).
    fn parallax_depth_from(u: &TerrainLayersUniform, shares: [f32; 7], heights: [f32; 7]) -> f32 {
        let depths = [u.depths_low.x, u.depths_low.y, u.depths_low.z, u.depths_low.w, u.depths_high.x, u.depths_high.y, u.depths_high.z];
        (0..7).filter(|&k| shares[k] > 0.0 && depths[k] > 0.0).map(|k| shares[k] * depths[k] / u.parallax.x * (1.0 - parallax_contrast_height(heights[k], u.tile.z))).sum()
    }

    /// #3846: a base marches by its own share and depth as a layer of the same height map would.
    #[test]
    fn a_base_moves_as_a_layer_of_the_same_map_would() {
        let image = Handle::<Image>::default();
        let layer = TerrainLayersUniform::from(&TerrainLayers { count: 1, tile: 256.0, parallax: true, height0: Some(image.clone()), parallax_depths: [0.03, 0.0, 0.0, 0.0, 0.0, 0.0], ..default() });
        let base = TerrainLayersUniform::from(&TerrainLayers { parallax: true, height_base: Some(image), base_depth: 0.03, ..default() });
        assert_eq!((layer.parallax.x, base.parallax.x), (PARALLAX_SCALE, PARALLAX_SCALE));
        let ridges = |p: Vec2| 0.5 + 0.5 * (p.x * 900.0).sin().powi(15);
        let tilted = Vec3::new(0.6, 0.0, -0.8);
        for share in [1.0, 0.4] {
            let a = parallax_march(&|p| parallax_depth_from(&layer, [share, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], [ridges(p); 7]), tilted, layer.parallax.x);
            let b = parallax_march(&|p| parallax_depth_from(&base, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, share], [ridges(p); 7]), tilted, base.parallax.x);
            assert_eq!(a, b, "share {share}");
            assert_ne!(b, Vec2::ZERO);
        }
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        assert!(terrain.contains("    if w[0] > 0.0 && scale[6] > 0.0 {\n        depth += w[0] * scale[6] * (1.0 - parallax_contrast_height(layer_height(6u, instance_index, uv, footprint), contrast));\n    }\n"));
        assert!(terrain.contains("    var relief = w[0] > 0.0 && scale[6] > 0.0;\n"));
    }

    #[test]
    fn a_layer_moves_as_far_whatever_else_its_quadrant_holds() {
        // #3322 review: a 0.02 layer beside a quadrant edge, its neighbour quadrant also
        // holding a 0.08 layer that is not painted there (share 0): the same steps and the
        // same shift on both sides, over a varying height field (narrow ridges a coarser grid
        // would step over), as each layer keeps its own depth on the one fixed scale.
        let image = Handle::<Image>::default();
        let alone = TerrainLayers { count: 1, tile: 256.0, parallax: true, height0: Some(image.clone()), parallax_depths: [0.02, 0.0, 0.0, 0.0, 0.0, 0.0], ..default() };
        let beside = TerrainLayers { count: 2, height1: Some(image.clone()), parallax_depths: [0.02, 0.08, 0.0, 0.0, 0.0, 0.0], ..alone.clone() };
        let (ua, ub) = (TerrainLayersUniform::from(&alone), TerrainLayersUniform::from(&beside));
        assert_eq!((ua.parallax.x, ub.parallax.x), (PARALLAX_SCALE, PARALLAX_SCALE), "one step grid for both quadrants");
        assert_eq!(PARALLAX_SCALE, 0.08, "the scalar range's end (fnv_pbr::PARALLAX_DEPTH_RANGE)");
        let tilted = Vec3::new(0.6, 0.0, -0.8);
        // Narrow ridges along U in the 0.02 layer's height map; the 0.08 layer high and flat.
        let ridges = |p: Vec2| [0.5 + 0.5 * (p.x * 900.0).sin().powi(15), 0.9, 0.0, 0.0, 0.0, 0.0, 0.0];
        for share in [1.0, 0.6, 0.25] {
            let shares = [share, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
            let a = parallax_march(&|p| parallax_depth_from(&ua, shares, ridges(p)), tilted, ua.parallax.x);
            let b = parallax_march(&|p| parallax_depth_from(&ub, shares, ridges(p)), tilted, ub.parallax.x);
            assert!(a.length() > 0.0 && a == b, "share {share}: {a} and {b}");
        }
        // A set deeper than the scale is held to it.
        let deep = TerrainLayers { parallax_depths: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0], ..alone.clone() };
        assert_eq!(deep.layer_depths()[0], PARALLAX_SCALE);
    }

    /// A uniform's fields as bits, to compare two uniforms exactly.
    fn uniform_bits(u: &TerrainLayersUniform) -> (UVec4, [[u32; 4]; 5]) {
        let bits = |v: Vec4| v.to_array().map(f32::to_bits);
        (u.counts, [bits(u.tile), bits(u.height), bits(u.parallax), bits(u.depths_low), bits(u.depths_high)])
    }

    /// The march as terrain.wesl makes it from a material's uniform: on its scale, with its
    /// most layers.
    fn march_of(u: &TerrainLayersUniform, depth_at: &dyn Fn(Vec2) -> f32, vt: Vec3) -> Vec2 {
        parallax_march_with(depth_at, vt, u.parallax.x, u.parallax.y, true)
    }

    /// #7342: at the Terrain parallax depth row's default (100 %, also as the slider's middle
    /// gives it) a folded material's uniform is the one `From` gave before the row, field for
    /// field and bit for bit: the march's scale, most layers and fade, and the depths as the
    /// layers and the base keep them; at any value the row leaves the counts, the tile and the
    /// height blend's values alone. Every material made without the row is at 100 %.
    #[test]
    fn the_uniform_at_the_depth_rows_default_is_the_one_without_it() {
        assert_eq!(TerrainLayers::default().parallax_depth, TerrainParallaxDepth(1.0));
        assert_eq!((TerrainParallaxDepth::default().factor(), TerrainParallaxDepth::from_part(0.5)), (1.0, TerrainParallaxDepth(1.0)));
        let image = Handle::<Image>::default();
        let materials = [
            TerrainLayers { count: 4, tile: 256.0, texture_repeat: 256.0, parallax: true, height1: Some(image.clone()), height3: Some(image.clone()), parallax_depths: [0.0, 0.02, 0.0, 0.05, 0.0, 0.0], ..default() },
            TerrainLayers {
                count: 6, tile: 256.0, parallax: true, height_blend: true, burn: Some(image.clone()), normal2: Some(image.clone()),
                height0: Some(image.clone()), height5: Some(image.clone()), height_base: Some(image.clone()),
                parallax_depths: [nvf_assets::ALPHA_HEIGHT_DEPTH, 0.0, 0.0, 0.0, 0.0, 0.08], base_depth: 0.03, alpha_heights: 1 | 1 << BASE_HEIGHT, ..default()
            },
            TerrainLayers { parallax: true, height_base: Some(image.clone()), base_depth: 0.2, ..default() },
            TerrainLayers { count: 2, tile: 256.0, parallax: true, ..default() },
        ];
        let bits = |v: Vec4| v.to_array().map(f32::to_bits);
        for (i, l) in materials.iter().enumerate() {
            let u = TerrainLayersUniform::from(l);
            // ce696e5a98's `From`: the march's values and the depths straight from the layers.
            let d = l.layer_depths();
            assert_eq!(bits(u.parallax), bits(Vec4::new(l.parallax_scale(), PARALLAX_LAYERS, PARALLAX_FADE.0, PARALLAX_FADE.1)), "material {i}");
            assert_eq!(bits(u.depths_low), bits(Vec4::new(d[0], d[1], d[2], d[3])), "material {i}");
            assert_eq!(bits(u.depths_high), bits(Vec4::new(d[4], d[5], l.marched_base_depth(), 0.0)), "material {i}");
            let given = TerrainLayers { parallax_depth: TerrainParallaxDepth::from_part(0.5), ..l.clone() };
            assert_eq!(uniform_bits(&TerrainLayersUniform::from(&given)), uniform_bits(&u), "material {i}: 100 % as the slider gives it");
            for k in [0.0, 0.5, 2.0] {
                let other = TerrainLayersUniform::from(&TerrainLayers { parallax_depth: TerrainParallaxDepth(k), ..l.clone() });
                assert_eq!((other.counts, bits(other.tile), bits(other.height)), (u.counts, bits(u.tile), bits(u.height)), "material {i} at {k}");
            }
        }
    }

    /// #7342: the row's factor k multiplies every depth (the layers' and the base's, alpha
    /// heights and authored alike) and grows the march's scale and most layers by max(1, k),
    /// so below 100 % the grid is the one without the row and above it the deepest depth over
    /// the scale stays at most 1; the pipeline key never follows it; at 0 % nothing moves.
    #[test]
    fn the_depth_row_scales_the_depths_and_grows_the_march_above_100_percent() {
        let image = Handle::<Image>::default();
        let l = TerrainLayers {
            count: 2, tile: 256.0, parallax: true, height0: Some(image.clone()), height1: Some(image.clone()), height_base: Some(image.clone()),
            parallax_depths: [nvf_assets::ALPHA_HEIGHT_DEPTH, 0.08, 0.0, 0.0, 0.0, 0.0], base_depth: 0.02, alpha_heights: 1, ..default()
        };
        for (k, grow) in [(0.0, 1.0), (0.5, 1.0), (2.0, 2.0)] {
            let at = TerrainLayers { parallax_depth: TerrainParallaxDepth(k), ..l.clone() };
            let u = TerrainLayersUniform::from(&at);
            assert_eq!(u.parallax, Vec4::new(PARALLAX_SCALE * grow, PARALLAX_LAYERS * grow, PARALLAX_FADE.0, PARALLAX_FADE.1), "{k}");
            assert_eq!((u.depths_low, u.depths_high), (Vec4::new(nvf_assets::ALPHA_HEIGHT_DEPTH * k, 0.08 * k, 0.0, 0.0), Vec4::new(0.0, 0.0, 0.02 * k, 0.0)), "{k}");
            assert!(u.depths_low.max_element() <= u.parallax.x, "{k}: the deepest at most the scale");
            assert_eq!(TerrainLayersKey::from(&at), TerrainLayersKey::from(&l), "{k}: the pipeline whatever the factor");
        }
        assert_eq!((TerrainParallaxDepth(3.0).factor(), TerrainParallaxDepth(-1.0).factor(), TerrainParallaxDepth(f32::NAN).factor()), (2.0, 0.0, 1.0), "held to 0..=2");
        let flat = TerrainLayersUniform::from(&TerrainLayers { parallax_depth: TerrainParallaxDepth(0.0), ..l.clone() });
        assert_eq!(march_of(&flat, &|_| parallax_depth_from(&flat, [0.3, 0.3, 0.0, 0.0, 0.0, 0.0, 0.4], [0.0; 7]), view_at(20.0)), Vec2::ZERO, "0 %: no depth, no shift");
    }

    /// #7342: the row's slider part is the factor / 2: 0, 100 % (the default) and 200 % at its
    /// ends and middle, each 10 % step a twentieth of the slider.
    #[test]
    fn the_depth_row_maps_its_part_to_0_to_200_percent() {
        assert_eq!(TerrainParallaxDepth::default().part(), 0.5);
        assert_eq!([0.0, 0.5, 1.0, 2.0].map(|p| TerrainParallaxDepth::from_part(p).0), [0.0, 1.0, 2.0, 2.0]);
        assert_eq!(TerrainParallaxDepth::from_part(f32::NAN), TerrainParallaxDepth::default());
        assert_eq!(TerrainParallaxDepth(3.0).part(), 1.0);
        assert_eq!([0.0, 0.05, 0.25, 0.5, 1.0].map(TerrainParallaxDepth::shown), ["0%", "10%", "50%", "100%", "200%"]);
    }

    /// #7403 (the issue's "Done when"): at the Terrain parallax contrast row's default (0 %,
    /// also as the slider gives it, and for every value held to that step) a folded material's
    /// uniform is the one `From` gave before the row, bit for bit: `tile` as (tile, repeat, 0,
    /// 0), +0 in `tile.z`. At any other step only `tile.z` differs, holding the step's part;
    /// the pipeline key never follows the row.
    #[test]
    fn the_uniform_at_the_contrast_rows_default_is_the_one_without_it() {
        assert_eq!(TerrainLayers::default().parallax_contrast, TerrainParallaxContrast(0.0));
        let image = Handle::<Image>::default();
        let materials = [
            TerrainLayers { count: 4, tile: 256.0, texture_repeat: 256.0, parallax: true, height1: Some(image.clone()), height3: Some(image.clone()), parallax_depths: [0.0, 0.02, 0.0, 0.05, 0.0, 0.0], ..default() },
            TerrainLayers {
                count: 6, tile: 256.0, parallax: true, height_blend: true, burn: Some(image.clone()), normal2: Some(image.clone()),
                height0: Some(image.clone()), height5: Some(image.clone()), height_base: Some(image.clone()),
                parallax_depths: [nvf_assets::ALPHA_HEIGHT_DEPTH, 0.0, 0.0, 0.0, 0.0, 0.08], base_depth: 0.03, alpha_heights: 1 | 1 << BASE_HEIGHT, parallax_depth: TerrainParallaxDepth(2.0), ..default()
            },
            TerrainLayers { parallax: true, height_base: Some(image.clone()), base_depth: 0.2, ..default() },
            TerrainLayers { count: 2, tile: 256.0, parallax: true, ..default() },
        ];
        let bits = |v: Vec4| v.to_array().map(f32::to_bits);
        for (i, l) in materials.iter().enumerate() {
            let u = TerrainLayersUniform::from(l);
            // 33885c5791's `From`: the tile's last two fields 0.
            let repeat = if nvf_assets::terrain_sampling::repeat_valid(l.texture_repeat) { l.texture_repeat } else { 0.0 };
            assert_eq!(bits(u.tile), bits(Vec4::new(l.tile.max(0.0), repeat, 0.0, 0.0)), "material {i}");
            assert_eq!(u.tile.z.to_bits(), 0, "material {i}: +0, not -0");
            for at in [TerrainParallaxContrast::from_part(0.0), TerrainParallaxContrast::from_part(-0.0), TerrainParallaxContrast(-1.0), TerrainParallaxContrast(0.04), TerrainParallaxContrast(f32::NAN)] {
                let given = TerrainLayersUniform::from(&TerrainLayers { parallax_contrast: at, ..l.clone() });
                assert_eq!(uniform_bits(&given), uniform_bits(&u), "material {i} at {at:?}: the default's step");
            }
            for n in 1..=10 {
                let s = n as f32 / 10.0;
                let at = TerrainLayers { parallax_contrast: TerrainParallaxContrast::from_part(s), ..l.clone() };
                let other = TerrainLayersUniform::from(&at);
                assert_eq!((other.counts, bits(other.height), bits(other.parallax), bits(other.depths_low), bits(other.depths_high)), (u.counts, bits(u.height), bits(u.parallax), bits(u.depths_low), bits(u.depths_high)), "material {i} at {s}");
                assert_eq!(bits(other.tile), bits(Vec4::new(u.tile.x, u.tile.y, s, 0.0)), "material {i} at {s}: the step's part in tile.z");
                assert_eq!(TerrainLayersKey::from(&at), TerrainLayersKey::from(l), "material {i} at {s}: the pipeline whatever the part");
            }
        }
    }

    /// #7403: the row's part is the slider's (0 to 100 % in steps of 10 %), taken to its
    /// nearest step on reading, so every step is exactly the f32 nearest n / 10 and 0 % is +0.
    #[test]
    fn the_contrast_row_maps_its_part_to_0_to_100_percent() {
        assert_eq!(TerrainParallaxContrast::default().part(), 0.0);
        for n in 0..=10 {
            let s = n as f32 / 10.0;
            assert_eq!(TerrainParallaxContrast::from_part(s), TerrainParallaxContrast(s), "{n}0 %");
            assert_eq!(TerrainParallaxContrast(s).part().to_bits(), s.to_bits(), "{n}0 %");
        }
        assert_eq!([0.34, 0.36, 2.0, -1.0].map(|p| TerrainParallaxContrast::from_part(p).0), [0.3, 0.4, 1.0, 0.0]);
        assert_eq!(TerrainParallaxContrast::from_part(-1.0).0.to_bits(), 0);
        assert_eq!(TerrainParallaxContrast::from_part(f32::NAN), TerrainParallaxContrast::default());
        assert_eq!([0.0, 0.1, 0.3, 0.5, 1.0].map(TerrainParallaxContrast::shown), ["0%", "10%", "30%", "50%", "100%"]);
        // The curve's powers at the steps the docs' table names: exactly 2 and 3.
        assert_eq!([0.5f32, 1.0].map(|p| 1.0 + PARALLAX_CONTRAST_GAIN * TerrainParallaxContrast::from_part(p).strength()), [2.0, 3.0]);
    }

    /// #7403 (the issue's "Done when"): at every step of the row the curve keeps 0 (the
    /// deepest) and 1 (the top) exactly, rises with the height over 0..=1, never lowers a
    /// height (nothing is drawn deeper than at 0 %), and at 0 % is the identity bit for bit;
    /// the table of the docs (pbr-materials.md "Contrast control") at 50 % and 100 %.
    #[test]
    fn the_contrast_curve_keeps_its_ends_rises_and_is_the_identity_at_0_percent() {
        let grid: Vec<f32> = (0..=1000).map(|i| i as f32 / 1000.0).collect();
        for n in 0..=10 {
            let s = TerrainParallaxContrast::from_part(n as f32 / 10.0).strength();
            assert_eq!((parallax_contrast_height(0.0, s), parallax_contrast_height(1.0, s)), (0.0, 1.0), "{n}0 %: the ends stay");
            let mut previous = -1.0;
            for &h in &grid {
                let c = parallax_contrast_height(h, s);
                assert!(c >= previous, "{n}0 %: {h} reads {c}, below {previous} a step lower");
                assert!(c >= h - 1e-6 && c <= 1.0, "{n}0 %: {h} reads {c}: never lowered, never above the top");
                previous = c;
            }
        }
        for &h in &grid {
            assert_eq!(parallax_contrast_height(h, 0.0).to_bits(), h.to_bits(), "0 %: {h} as read");
            assert_eq!(parallax_contrast_height(h, TerrainParallaxContrast::default().strength()).to_bits(), h.to_bits());
        }
        // h -> c(h): at 50 % (power 2) 1 - (1 - h)^2, at 100 % (power 3) 1 - (1 - h)^3.
        let table: [(f32, f32, f32); 7] = [
            (0.0, 0.0, 0.0),
            (0.1, 0.19, 0.271),
            (0.25, 0.4375, 0.578125),
            (0.5, 0.75, 0.875),
            (0.75, 0.9375, 0.984375),
            (0.9, 0.99, 0.999),
            (1.0, 1.0, 1.0),
        ];
        for (h, half, full) in table {
            assert_eq!(parallax_contrast_height(h, 0.0), h);
            assert!((parallax_contrast_height(h, 0.5) - half).abs() < 1e-6, "50 %: {h} reads {} against {half}", parallax_contrast_height(h, 0.5));
            assert!((parallax_contrast_height(h, 1.0) - full).abs() < 1e-6, "100 %: {h} reads {} against {full}", parallax_contrast_height(h, 1.0));
        }
    }

    /// #7403: the curve's CPU statement and terrain.wesl's cannot drift: the shader holds the
    /// same gain and the one expression, reads the part from `tile.z` in both bindings, and
    /// every height-map read of the march goes through the curve (`layer_height` is called
    /// twice, both inside `parallax_contrast_height`, both in `parallax_depth_at`, the one
    /// reader the drawn march, its relief search and the self-shadow share; under anti-tiling,
    /// #7343, the march over the taps too, through `parallax_depth_at_taps`).
    #[test]
    fn the_contrast_curves_shader_and_cpu_statements_agree() {
        let shader = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        assert!(shader.contains(&format!("const PARALLAX_CONTRAST_GAIN: f32 = {PARALLAX_CONTRAST_GAIN:?};")));
        assert!(shader.contains("    return select(1.0 - pow(max(1.0 - h, 0.0), 1.0 + PARALLAX_CONTRAST_GAIN * s), h, s <= 0.0);\n"));
        assert!(shader.contains("    @if(BINDLESS) return terrain_layers[terrain_indices[material_slot(instance_index)].layers].tile.z;\n    @if(!BINDLESS) return terrain_layer_values.tile.z;\n"));
        assert_eq!(shader.matches("layer_height(").count(), 3, "its definition and the two reads");
        assert_eq!(shader.matches("parallax_contrast_height(layer_height(").count(), 2, "both reads reshaped");
        assert!(!shader.contains("(1.0 - layer_height("), "no read left as it was");
        let reader = &shader[shader.find("fn parallax_depth_at(").unwrap()..];
        let reader = &reader[..reader.find("\n}\n").unwrap()];
        assert!(reader.contains("    let contrast = parallax_contrast(instance_index);\n"));
        assert_eq!(reader.matches("parallax_contrast_height(layer_height(").count(), 2, "both in the one reader");
        // #7343: the march under anti-tiling reads its heights through the same reader, tap by
        // tap (`parallax_depth_at_taps`), so the curve shapes the anti-tiled relief too.
        for caller in ["fn parallax_shift(", "fn parallax_shift_taps(", "fn parallax_depth_at_taps(", "fn parallax_self_shadow("] {
            let body = &shader[shader.find(caller).unwrap_or_else(|| panic!("{caller}"))..];
            let body = &body[..body.find("\n}\n").unwrap()];
            assert!(body.contains("parallax_depth_at") && !body.contains("layer_height("), "{caller}: its heights through parallax_depth_at");
        }
        // The CPU statement at the shader's literal values: s = 0 returns h; above it the power.
        assert_eq!(parallax_contrast_height(0.3, 0.0), 0.3);
        assert!((parallax_contrast_height(0.3, 1.0) - (1.0 - 0.7f32.powf(3.0))).abs() < 1e-7);
    }

    /// #7403: over a sunk floor (height 0) the march moves as far at every contrast step as at
    /// 0 %, bit for bit, and a top (height 1) not at all; a middle height (0.5) is raised, so it
    /// moves (1 - c(0.5)) of a sunk layer's shift: a quarter at 50 %, an eighth at 100 %. Over the
    /// ground pack's ridges (heights 0 and 1 only) the march is the 0 % one; over a smooth relief
    /// the shift never grows (no place is deeper).
    #[test]
    fn the_contrast_keeps_the_deepest_and_the_tops_and_raises_the_rest() {
        let image = Handle::<Image>::default();
        let l = TerrainLayers { count: 1, tile: 256.0, parallax: true, height0: Some(image.clone()), parallax_depths: [PARALLAX_SCALE, 0.0, 0.0, 0.0, 0.0, 0.0], ..default() };
        let shares = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let at = |s: f32| TerrainLayersUniform::from(&TerrainLayers { parallax_contrast: TerrainParallaxContrast(s), ..l.clone() });
        let flat = |u: &TerrainLayersUniform, h: f32| march_of(u, &|_| parallax_depth_from(u, shares, [h; 7]), view_at(20.0));
        let plain = at(0.0);
        let floor = flat(&plain, 0.0);
        let slope = grazing_slope(20.0);
        assert!((floor.x - PARALLAX_SCALE * slope).abs() < 2e-3);
        let ridges = |p: Vec2| 0.5 + 0.5 * (p.x * 900.0).sin();
        let v = 0.5 / 256.0 + 16.0 / 256.0;
        for n in 1..=10 {
            let s = n as f32 / 10.0;
            let u = at(s);
            assert_eq!(flat(&u, 0.0), floor, "{s}: the deepest moves as far");
            assert_eq!(flat(&u, 1.0), Vec2::ZERO, "{s}: a top stays");
            for k in 0..64 {
                let p = Vec2::new(k as f32 / 128.0, v);
                let a = march_of(&u, &|d| parallax_depth_from(&u, shares, [1.0 - ground_pack_depth(p + d); 7]), view_at(20.0));
                let b = march_of(&plain, &|d| parallax_depth_from(&plain, shares, [1.0 - ground_pack_depth(p + d); 7]), view_at(20.0));
                assert_eq!(a, b, "{s} at {p}: the ground pack's 0 and 1 heights are kept");
                let c = march_of(&u, &|d| parallax_depth_from(&u, shares, [ridges(p + d); 7]), view_at(20.0));
                let e = march_of(&plain, &|d| parallax_depth_from(&plain, shares, [ridges(p + d); 7]), view_at(20.0));
                assert!(c.x <= e.x + 1e-3, "{s} at {p}: {c} beyond the 0 % march's {e}");
            }
        }
        for (s, part) in [(0.5, 0.25), (1.0, 0.125)] {
            let mid = flat(&at(s), 0.5);
            let want = PARALLAX_SCALE * part * slope;
            assert!((mid.x - want).abs() < 2e-3 && mid.y == 0.0, "{s}: {mid} against {want}");
        }
    }

    /// #7342 (the issue's "Done when") / #8229: a sunk layer (the floor of its height map) seen
    /// 20 degrees above the ground moves k times as far at the row's k = 0.5 and 2 as at 100 %,
    /// for an alpha height (0.03), the deepest authored set (0.08) and a base alike: its depth
    /// x k x the monotonic grazing slope at 20 degrees, within the relief search's reach.
    #[test]
    fn a_sunk_layer_moves_k_times_as_far_at_the_depth_row() {
        let image = Handle::<Image>::default();
        let slope = grazing_slope(20.0);
        for (depth, base) in [(nvf_assets::ALPHA_HEIGHT_DEPTH, false), (PARALLAX_SCALE, false), (0.05, true)] {
            let (l, shares) = if base {
                (TerrainLayers { parallax: true, height_base: Some(image.clone()), base_depth: depth, ..default() }, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0])
            } else {
                (TerrainLayers { count: 1, tile: 256.0, parallax: true, height0: Some(image.clone()), parallax_depths: [depth, 0.0, 0.0, 0.0, 0.0, 0.0], ..default() }, [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
            };
            let shift_at = |k: f32| {
                let u = TerrainLayersUniform::from(&TerrainLayers { parallax_depth: TerrainParallaxDepth(k), ..l.clone() });
                march_of(&u, &|_| parallax_depth_from(&u, shares, [0.0; 7]), view_at(20.0))
            };
            let full = shift_at(1.0);
            for k in [0.5, 2.0] {
                let shift = shift_at(k);
                let want = depth * k * slope;
                assert!((shift.x - want).abs() < 2e-3 && shift.y == 0.0, "{depth} at {k}: {shift} against {want}");
                assert!((shift.x - k * full.x).abs() < 2e-3, "{depth} at {k}: {shift} against {k} x {full}");
            }
        }
    }

    /// #7342 (the issue's "Done when"): at the row's 200 % the march over the ground pack's
    /// ridges still ends where each ray first meets the surface, along the scanline of
    /// `the_march_meets_the_ground_packs_ridges_where_the_ray_does`, on the uniform's own grown
    /// scale and step count: for a layer at the deepest authored depth (0.08, drawn at 0.16)
    /// and one at the alpha heights' 0.03 (drawn at 0.06).
    #[test]
    fn the_march_meets_the_ground_packs_ridges_at_200_percent() {
        let image = Handle::<Image>::default();
        let v = 0.5 / 256.0 + 16.0 / 256.0;
        // The pack's height map: high (1) on a ridge, low (0) between.
        let height = |p: Vec2| 1.0 - ground_pack_depth(p);
        for depth in [PARALLAX_SCALE, nvf_assets::ALPHA_HEIGHT_DEPTH] {
            let u = TerrainLayersUniform::from(&TerrainLayers { count: 1, tile: 256.0, parallax: true, height0: Some(image.clone()), parallax_depths: [depth, 0.0, 0.0, 0.0, 0.0, 0.0], parallax_depth: TerrainParallaxDepth(2.0), ..default() });
            assert_eq!((u.parallax.x, u.parallax.y), (2.0 * PARALLAX_SCALE, 2.0 * PARALLAX_LAYERS));
            let sunk = u.depths_low.x / u.parallax.x;
            for elevation in [45.0, 30.0, 20.0, 15.0, 12.0] {
                let misses = (0..512)
                    .filter(|&k| {
                        let u0 = k as f32 / 512.0 * 0.5;
                        let got = march_of(&u, &|s| parallax_depth_from(&u, [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], [height(Vec2::new(u0, v) + s); 7]), view_at(elevation)).x;
                        first_crossing_at(u0, elevation, u.parallax.x, sunk).is_none_or(|want| (got - want).abs() > 1.5 / 256.0)
                    })
                    .count();
                assert_eq!(misses, 0, "{depth} at 200 %, {elevation} degrees: pixels whose hit is not where the ray meets the surface");
            }
        }
    }

    #[test]
    fn the_ground_pack_covers_every_named_texture_and_the_default_once() {
        let list = ground_pack_list([Some(r"Landscape\Dirt02.dds".to_string()), None, Some(r"Landscape\Dirt02.dds".to_string()), Some(r"landscape\rocks01.dds".to_string())].into_iter());
        let mut want = vec![DEFAULT_DIFFUSE.to_string(), r"Landscape\Dirt02.dds".to_string(), r"landscape\rocks01.dds".to_string()];
        want.sort();
        assert_eq!(list, want, "each named texture once, a record without one left out, the default added");
        assert_eq!(ground_pack_list(std::iter::empty()), [DEFAULT_DIFFUSE.to_string()], "a load order without LTEX still covers the default ground");
    }

    #[test]
    fn the_ground_cover_counts_the_height_mapped_folded_share_and_what_hides_it() {
        let cells = (QUAD_SIDE * QUAD_SIDE) as u16;
        let layer = |o: Option<f32>| alpha_grid(&Layer { quadrant: 0, texture: Some(1), layer: 0, base: false, alpha: o.map_or_else(Vec::new, |o| (0..cells).map(|p| (p, o)).collect()) });
        let (full, half, none) = (|_: i16, _: u32| layer(Some(1.0)), |_: i16, _: u32| layer(Some(0.5)), |_: i16, _: u32| layer(None));
        // Two folded layers, both with height maps, the top one painted fully: all of it.
        assert_eq!(cover_shares(&[half(0, 1), full(1, 2)], 2, 0b11, 3.0, 4.0), (1.0, 0.0, 0.0));
        // Only the lower one has a height map: the top one hides it.
        assert_eq!(cover_shares(&[half(0, 1), full(1, 2)], 2, 0b01, 3.0, 4.0), (0.0, 0.0, 0.0));
        // A half-painted top layer without a height map over a full one with: half of it.
        assert_eq!(cover_shares(&[full(0, 1), half(1, 2)], 2, 0b01, 3.0, 4.0), (0.5, 0.0, 0.0));
        // A layer past the folded ones (drawn on its own, unshifted) painted fully hides it all.
        assert_eq!(cover_shares(&[full(0, 1), full(1, 2)], 1, 0b1, 3.0, 4.0), (1.0, 0.0, 1.0));
        // Unpainted layers and the base alone: nothing to move.
        assert_eq!(cover_shares(&[none(0, 1)], 1, 0b1, 3.0, 4.0), (0.0, 0.0, 0.0));
        // The base's part, where it has a height map (#3846): what the layers leave.
        assert_eq!(cover_shares(&[half(0, 1)], 1, 0b1 | 1 << BASE_HEIGHT, 3.0, 4.0), (0.5, 0.5, 0.0));
        assert_eq!(cover_shares(&[], 0, 1 << BASE_HEIGHT, 3.0, 4.0), (0.0, 1.0, 0.0));
        assert_eq!(cover_shares(&[], 0, 0, 3.0, 4.0), (0.0, 0.0, 0.0));
        // Between vertices the opacity is interpolated.
        let ramp = alpha_grid(&Layer { quadrant: 0, texture: Some(1), layer: 0, base: false, alpha: vec![(0, 0.0), (1, 1.0), (QUAD_SIDE as u16, 0.0), (QUAD_SIDE as u16 + 1, 1.0)] });
        assert_eq!(opacity_at(&ramp, 0.25, 0.5), 0.25);
        // On the stored triangles, not bilinear: one corner painted (north-west) is seen only
        // in the north-west triangle of its square.
        let corner = alpha_grid(&Layer { quadrant: 0, texture: Some(1), layer: 0, base: false, alpha: vec![(QUAD_SIDE as u16, 1.0)] });
        assert_eq!((opacity_at(&corner, 0.75, 0.25), opacity_at(&corner, 0.25, 0.75)), (0.0, 0.5), "bilinear would give 0.1875 for both");
        for (r, c) in [(0usize, 0usize), (3, 7), (15, 15), (16, 16)] {
            let w = stored_weights(r * 4 + 1, c * 4 + 3, 4, QUAD_SIDE);
            let want: f32 = w.iter().map(|&(k, w)| w * corner[k]).sum();
            assert!((opacity_at(&corner, c as f32 + 0.75, r as f32 + 0.25) - want).abs() < 1e-6, "the meshes' rule at ({r}, {c})");
        }
        let c = GroundCover { grid: (1, 2), quadrant: 3, folded: 6, with_heights: 6, over: 2, material: true, base_height: false, height_share: 0.8, layer_share: 0.8, over_cover: 0.25 };
        assert!((c.shifted() - 0.6).abs() < 1e-6);
        // The base's part counts for what moves, not for the layers' (#3846).
        let based = GroundCover { base_height: true, height_share: 1.0, ..c.clone() };
        assert!((based.shifted() - 0.75).abs() < 1e-6 && (based.layers_shifted() - 0.6).abs() < 1e-6);
        assert!(based.describe().contains("6 folded layers (6 with height maps, the base too), 2 drawn over them; shifted share 0.75"), "{}", based.describe());
        assert_eq!(GroundCover { material: false, ..c.clone() }.shifted(), 0.0, "no folded material: the march never runs");
        assert!(c.describe().contains("6 folded layers (6 with height maps), 2 drawn over them; shifted share 0.60"), "{}", c.describe());
    }

    #[test]
    fn the_parallax_switch_flips_only_the_materials_with_height_maps() {
        use crate::graphics::{Graphics, Preset};
        let mut app = App::new();
        app.insert_resource(Graphics::preset(Preset::Vanilla));
        app.insert_resource(Assets::<TerrainMaterial>::default());
        app.add_systems(Update, sync_parallax);
        let image = Handle::<Image>::default();
        let mapped = TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, tile: 256.0, height0: Some(image), parallax_depths: [0.04; 6], ..default() } };
        let plain = TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, ..default() } };
        let a = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(mapped);
        let b = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(plain);
        app.update();
        let ext = |app: &App, h: &Handle<TerrainMaterial>| app.world().resource::<Assets<TerrainMaterial>>().get(h).unwrap().extension.clone();
        assert!(!TerrainLayersKey::from(&ext(&app, &a)).parallax && !TerrainLayersKey::from(&ext(&app, &b)).parallax, "off by default");
        assert!(!Graphics::preset(Preset::Enhanced).terrain_parallax, "and in the enhanced preset");
        app.world_mut().resource_mut::<Graphics>().terrain_parallax = true;
        app.update();
        assert!(TerrainLayersKey::from(&ext(&app, &a)).parallax, "a material with a height map takes the march");
        assert!(!ext(&app, &b).parallax, "one without is not touched (its key cannot change)");
        app.world_mut().resource_mut::<Graphics>().terrain_parallax = false;
        app.update();
        assert!(!TerrainLayersKey::from(&ext(&app, &a)).parallax);
        assert!(!parallax_wanted(None));
    }

    /// #3486: a layer's alpha height takes the layer's height slot and depth and says so, and
    /// goes again, the authored ones beside it untouched; the bake copy holds neither.
    #[test]
    fn an_alpha_height_fills_a_layers_slot_and_goes_with_the_switch() {
        let mut images = Assets::<Image>::default();
        let (authored, alpha) = (images.add(Image::default()), images.add(Image::default()));
        let mut l = TerrainLayers { count: 3, tile: 256.0, texture_repeat: 256.0, height1: Some(authored.clone()), parallax: true, ..default() };
        l.parallax_depths[1] = 0.08;
        l.set_alpha_height(2, Some((alpha.clone(), nvf_assets::ALPHA_HEIGHT_DEPTH)));
        assert_eq!((l.height_bits(), l.alpha_heights, l.parallax_depths[1], l.parallax_depths[2]), (0b110, 0b100, 0.08, nvf_assets::ALPHA_HEIGHT_DEPTH));
        assert_eq!((l.height1.clone(), l.height2.clone()), (Some(authored.clone()), Some(alpha)));
        assert!(TerrainLayersKey::from(&l).parallax);
        l.set_alpha_height(2, None);
        assert_eq!((l.height_bits(), l.alpha_heights, l.parallax_depths[2], l.height2.is_none()), (0b010, 0, 0.0, true));
        assert_eq!(l.height1, Some(authored));
        // Alone it is enough for the march, and nothing is left without it.
        let mut only = TerrainLayers { count: 1, tile: 256.0, texture_repeat: 256.0, parallax: true, ..default() };
        only.set_alpha_height(0, Some((images.add(Image::default()), nvf_assets::ALPHA_HEIGHT_DEPTH)));
        assert!(TerrainLayersKey::from(&only).parallax);
        only.set_alpha_height(0, None);
        assert!(!TerrainLayersKey::from(&only).parallax && !only.holds_heights());
    }

    /// #3486, the switch over materials in place: on, a layer without a height takes its
    /// diffuse's alpha (an authored one beside it untouched) and the material marches; off, it
    /// lets go; a layer whose alpha does not vary stays flat; the edits are all noted. #7343:
    /// anti-tiling leaves them, and the march, as they are (#5135 took them while it applied).
    #[test]
    fn the_parallax_switch_gives_and_takes_the_alpha_heights_in_place() {
        use crate::graphics::Graphics;
        let dir = std::env::temp_dir().join(format!("nvf-alpha-heights-{}", std::process::id()));
        let land = dir.join("textures").join("landscape");
        std::fs::create_dir_all(&land).unwrap();
        // A 8x4 DXT5 of two blocks whose alphas are 200 and 200 - `by`.
        let dds = |by: u8| {
            let mut b = vec![0u8; 128];
            b[..4].copy_from_slice(b"DDS ");
            for (at, v) in [(4, 124u32), (8, 0x1007), (12, 4), (16, 8), (76, 32), (80, 4), (108, 0x1000)] {
                b[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
            b[84..88].copy_from_slice(b"DXT5");
            for a in [200, 200 - by] {
                b.extend_from_slice(&[a, a, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]);
            }
            b
        };
        std::fs::write(land.join("deep.dds"), dds(100)).unwrap();
        std::fs::write(land.join("flat.dds"), dds(0)).unwrap();
        // A DXT1, and a DXT5 with an authored set that has no height.
        let mut plain = dds(0);
        plain[84..88].copy_from_slice(b"DXT1");
        plain.truncate(128 + 16);
        std::fs::write(land.join("plain.dds"), plain).unwrap();
        std::fs::write(land.join("coloured.dds"), dds(100)).unwrap();
        let pbr = dir.join("textures").join("pbr").join("landscape");
        std::fs::create_dir_all(&pbr).unwrap();
        std::fs::write(pbr.join("coloured_orm.dds"), dds(0)).unwrap();
        let mut app = App::new();
        app.init_resource::<Assets<TerrainMaterial>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<NifMaterial>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<bevy::mesh::skinning::SkinnedMeshInverseBindposes>>()
            .init_resource::<nvf_assets::TextureCache>()
            .init_resource::<nvf_assets::ModelCache>()
            .init_resource::<TerrainCache>()
            .insert_resource(TerrainSettings { tile: 256.0 })
            .init_resource::<AlphaHeightSync>()
            .init_resource::<ParallaxEdits>()
            .insert_resource(nvf_assets::GameData::new(std::sync::Arc::new(fnv_vfs::Vfs::open(&dir, &[]).unwrap()), std::sync::Arc::new(fnv_nif::Schema::default())))
            .insert_resource(Graphics { terrain_parallax: false, ..Graphics::preset(crate::graphics::Preset::Vanilla) });
        app.add_systems(Update, (sync_anti_tiling, (sync_parallax, alpha_heights_system()).chain()));
        let authored = app.world_mut().resource_mut::<Assets<Image>>().add(Image::default());
        let mut e = TerrainLayers { count: 3, tile: 256.0, texture_repeat: 256.0, height0: Some(authored.clone()), ..default() };
        e.parallax_depths[0] = 0.08;
        let both = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(TerrainMaterial { base: default(), extension: e });
        let alone = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(TerrainMaterial { base: default(), extension: TerrainLayers { count: 2, tile: 256.0, texture_repeat: 256.0, ..default() } });
        // A quadrant of its base alone (#3846).
        let base = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(TerrainMaterial { base: default(), extension: TerrainLayers { texture_repeat: 256.0, ..default() } });
        let path = |p: &str| format!("landscape\\{p}.dds");
        {
            let mut cache = app.world_mut().resource_mut::<TerrainCache>();
            cache.folded.insert((None, vec![path("set"), path("deep"), path("flat")], true), both.clone());
            cache.folded.insert((None, vec![path("flat"), path("deep")], true), alone.clone());
            cache.folded.insert((Some(path("deep")), Vec::new(), false), base.clone());
        }
        let state = |app: &App, h: &Handle<TerrainMaterial>| {
            let e = &app.world().resource::<Assets<TerrainMaterial>>().get(h).unwrap().extension;
            (e.height_bits(), e.alpha_heights, TerrainLayersKey::from(e).parallax)
        };
        let set = |app: &mut App, on: bool| {
            app.world_mut().resource_mut::<Graphics>().terrain_parallax = on;
            app.world_mut().resource_mut::<ParallaxEdits>().0.clear();
            for _ in 0..8 {
                app.update();
            }
        };
        set(&mut app, false);
        assert_eq!((state(&app, &both), state(&app, &alone)), ((0b001, 0, false), (0, 0, false)), "off: nothing read");
        for _ in 0..2 {
            set(&mut app, true);
            assert_eq!((state(&app, &both), state(&app, &alone)), ((0b011, 0b010, true), (0b010, 0b010, true)));
            assert_eq!(state(&app, &base), (1 << BASE_HEIGHT, 1 << BASE_HEIGHT, true), "the base's alpha");
            assert_eq!((app.world().resource::<ParallaxEdits>().0[&both.id()], app.world().resource::<ParallaxEdits>().0[&alone.id()]), (2, 1), "each edit noted: the flip and the height, the height alone");
            assert_eq!(app.world().resource::<Assets<TerrainMaterial>>().get(&both).unwrap().extension.height0, Some(authored.clone()));
            set(&mut app, false);
            assert_eq!((state(&app, &both), state(&app, &alone)), ((0b001, 0, false), (0, 0, false)), "and gone again");
            assert_eq!(state(&app, &base), (0, 0, false));
        }
        // Which bases alone take the folded material (#3846): a BC3 diffuse without a set does,
        // varying alpha or not; a DXT1 one does not, nor a BC3 one whose set has no height, nor
        // none. Whatever the switch.
        use bevy::ecs::system::RunSystemOnce;
        for on in [true, false] {
            set(&mut app, on);
            app.world_mut().resource_mut::<TerrainCache>().base_marches.clear();
            let found = app
                .world_mut()
                .run_system_once(|mut tm: TerrainMaterials, mut assets: ModelCtx| {
                    let mut ctx = TerrainCtx { tm: &mut tm, assets: &mut assets };
                    ["deep", "flat", "plain", "coloured", "missing"].map(|p| ctx.base_may_march(Some(&format!("landscape\\{p}.dds"))))
                })
                .unwrap();
            assert_eq!(found, [true, true, false, false, false], "switch {on}");
        }
        assert_eq!(app.world().resource::<TerrainCache>().base_marches.len(), 5);
        // #7343: the march runs under anti-tiling too (over its taps), so anti-tiling neither
        // takes the alpha heights nor stops the march: the loaded materials keep theirs and
        // march, anti-tiled, and a new material reads them, with anti-tiling on and off again
        // (#5135 let them go where anti-tiling applied, when no march ran there).
        let anti_tiling = |app: &mut App, on: bool| {
            app.world_mut().resource_mut::<Graphics>().terrain_anti_tiling = on;
            for _ in 0..8 {
                app.update();
            }
        };
        let alpha_of = |app: &mut App, p: &str| {
            let p = path(p);
            app.world_mut()
                .run_system_once(move |mut tm: TerrainMaterials, mut assets: ModelCtx| TerrainCtx { tm: &mut tm, assets: &mut assets }.alpha_height(&p).is_some())
                .unwrap()
        };
        let anti_tiled = |app: &App, h: &Handle<TerrainMaterial>| TerrainLayersKey::from(&app.world().resource::<Assets<TerrainMaterial>>().get(h).unwrap().extension).anti_tiling;
        let marching = ((0b011, 0b010, true), (0b010, 0b010, true), (1 << BASE_HEIGHT, 1 << BASE_HEIGHT, true));
        set(&mut app, true);
        assert_eq!((state(&app, &both), state(&app, &alone), state(&app, &base)), marching);
        anti_tiling(&mut app, true);
        assert!(anti_tiled(&app, &both) && anti_tiled(&app, &alone) && anti_tiled(&app, &base), "anti-tiling applies to them");
        assert_eq!((state(&app, &both), state(&app, &alone), state(&app, &base)), marching, "anti-tiled: the alpha heights kept, and marched");
        assert!(alpha_of(&mut app, "deep"), "a new material reads them under anti-tiling");
        anti_tiling(&mut app, false);
        assert!(!anti_tiled(&app, &alone));
        assert_eq!((state(&app, &both), state(&app, &alone), state(&app, &base)), marching, "anti-tiling off: as they were");
        assert!(alpha_of(&mut app, "deep"));
        // #7342: a material given its alpha heights takes the Terrain parallax depth's factor
        // with them (the depth's own sync, not run here, passes over one without a height map).
        // #7403: and the contrast's part, likewise. Under anti-tiling too (#7343): the heights
        // let go with the parallax switch and given again with anti-tiling on.
        set(&mut app, false);
        assert_eq!(state(&app, &alone), (0, 0, false));
        app.insert_resource(TerrainParallaxDepth(1.5));
        app.insert_resource(TerrainParallaxContrast(0.5));
        anti_tiling(&mut app, true);
        set(&mut app, true);
        assert!(anti_tiled(&app, &alone));
        assert_eq!(state(&app, &alone), (0b010, 0b010, true));
        assert_eq!(app.world().resource::<Assets<TerrainMaterial>>().get(&alone).unwrap().extension.parallax_depth, TerrainParallaxDepth(1.5));
        assert_eq!(app.world().resource::<Assets<TerrainMaterial>>().get(&alone).unwrap().extension.parallax_contrast, TerrainParallaxContrast(0.5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #5135: the cache lets go of the landscape materials only it holds (no drawn cell, no
    /// pending height sync), the folded ones too, and its census counts the folded ones with
    /// their images.
    #[test]
    fn the_terrain_cache_lets_go_of_materials_no_cell_holds() {
        let (mut folded, mut separate, mut images) = (Assets::<TerrainMaterial>::default(), Assets::<NifMaterial>::default(), Assets::<Image>::default());
        let (diffuse, height) = (images.add(Image::default()), images.add(Image::default()));
        let mut folded_with = |height: Option<Handle<Image>>| folded.add(TerrainMaterial { base: default(), extension: TerrainLayers { count: 1, diffuse0: Some(diffuse.clone()), height0: height, ..default() } });
        let (alone, drawn, pending) = (folded_with(None), folded_with(None), folded_with(Some(height.clone())));
        let (base_alone, base_drawn, layer_alone) = (separate.add(NifMaterial::default()), separate.add(NifMaterial::default()), separate.add(NifMaterial::default()));
        let mut cache = TerrainCache::default();
        let key = |k: &str| (None, vec![k.to_string()], true);
        cache.folded.insert(key("alone"), alone);
        cache.folded.insert(key("drawn"), drawn.clone());
        cache.folded.insert(key("pending"), pending.clone());
        cache.base.insert(Some("alone".into()), base_alone);
        cache.base.insert(Some("drawn".into()), base_drawn.clone());
        cache.layer.insert(("alone".into(), 0), layer_alone);
        // A drawn cell's mesh wears its materials; the height sync holds the ones it has still to ask about.
        let worn = (MeshMaterial3d(drawn), MeshMaterial3d(base_drawn));
        let mut sync = AlphaHeightSync::default();
        sync.pending.push((None, vec!["pending".into()], pending));
        let census = |cache: &TerrainCache| {
            let s = cache.share(&separate, &folded);
            (s.entries, s.idle, s.images.len())
        };
        assert_eq!(census(&cache), (6, 3, 2), "the folded ones counted, with their diffuse and height map");
        assert_eq!(cache.release_unheld(), 3);
        assert_eq!(census(&cache), (3, 0, 2));
        assert!(cache.folded.contains_key(&key("drawn")) && cache.folded.contains_key(&key("pending")) && !cache.folded.contains_key(&key("alone")));
        assert_eq!((cache.base.len(), cache.layer.len()), (1, 0));
        drop((worn, sync));
        assert_eq!(cache.release_unheld(), 3, "the cell gone and the sync done: let go too");
        assert_eq!(census(&cache), (0, 0, 0));
    }

    /// #7343: the alpha heights are wanted whenever parallax is asked for, anti-tiling or not,
    /// as [`TerrainLayersKey`]'s march runs (over the anti-tiling taps where anti-tiling
    /// applies); #5135 left them out there, when no march ran under it.
    #[test]
    fn alpha_heights_are_wanted_only_where_the_march_can_run() {
        use crate::graphics::{Graphics, Preset};
        assert!(!alpha_heights_wanted(None), "no settings: none");
        for (parallax, anti_tiling, repeat) in [(true, false, 256.0), (true, true, 256.0), (true, true, 0.0), (true, true, f32::NAN), (false, true, 256.0), (false, false, 256.0), (false, true, 0.0)] {
            let graphics = Graphics { terrain_parallax: parallax, terrain_anti_tiling: anti_tiling, ..Graphics::preset(Preset::Vanilla) };
            let key = TerrainLayersKey::from(&TerrainLayers { count: 1, anti_tiling, texture_repeat: repeat, parallax, height_base: Some(Handle::default()), base_depth: 0.03, ..default() });
            assert_eq!(key.parallax, parallax, "the key marches whenever parallax is on: {parallax} {anti_tiling} {repeat}");
            assert_eq!(alpha_heights_wanted(Some(&graphics)), key.parallax, "the key's march: {parallax} {anti_tiling} {repeat}");
        }
    }

    #[test]
    fn parallax_moves_every_read_by_one_shift_and_none_head_on() {
        // The shader's text: the coordinate moved once before the surface set-up (not on the
        // anti-tiled path, whose place is the world's: its own march moves its taps, #7343,
        // `the_anti_tiled_march_is_the_plain_march_over_the_frozen_taps`); the march's step proportional to the view
        // vector's tangent part (none head-on), along the view's own ray; each layer's depth
        // its own over the common scale, a missing map and the base adding none; the weights
        // worked out once at the plain place and shared by the march and the drawn blend; the
        // drawn reads at the moved place with the plain place's gradients.
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        let shift = terrain.find("        let parallax_delta = parallax_shift(").expect("the coordinate moved");
        let setup = terrain.find("    @if(TERRAIN_PARALLAX && !TERRAIN_ANTI_TILING) var pbr_input = terrain_pbr_begin(in, is_front, standard_material(in.instance_index));").expect("parallax's own set-up");
        assert!(shift < setup, "before the surface set-up reads the base");
        assert!(terrain.contains("    @if(!TERRAIN_ANTI_TILING && !TERRAIN_PARALLAX) var pbr_input = pbr_input_from_standard_material(in, is_front);"), "Bevy's set-up without it");
        assert!(!terrain.contains("fp.uv +="), "the anti-tiled place is not moved: the two never meet");
        assert!(terrain.contains("    @if(TERRAIN_ANTI_TILING) let fp = terrain_footprint("));
        assert!(terrain.contains("    let Vt = parallax_tangent_view(V, tbn);"));
        assert!(terrain.contains("    let denom = sqrt(steepness * steepness + PARALLAX_GRAZING_K * sin2 * sin2);"));
        assert!(terrain.contains("    var delta = values.x * fade * layer_depth * Vt.xy * vec2(1.0, -1.0) / denom;"));
        assert!(terrain.contains("    for (var i = 0u; i < PARALLAX_RELIEF_STEPS; i += 1u) {"), "the relief search after the layers");
        assert!(terrain.contains("    let V = calculate_view(world, view.clip_from_view[3].w == 1.0);"), "the view's own ray (orthographic views too)");
        assert!(terrain.contains("            depth += w[k + 1u] * scale[k] * (1.0 - parallax_contrast_height(layer_height(k, instance_index, uv, footprint), contrast));"));
        assert!(terrain.contains("    let scale = parallax_scales(instance_index, values.x);"));
        // One set of weights, worked out at the plain place before the shift.
        for line in [
            "            parallax_paint[k] = saturate(opacity[k]);",
            "                    let parallax_texel = layer_diffuse_antitiled(k, in.instance_index, parallax_plain_taps, parallax_plain_fp);",
            "        parallax_w = terrain_ordered_shares(parallax_paint, parallax_n);",
            "            parallax_w = terrain_height_weights(parallax_w, parallax_height, parallax_params.x);",
        ] {
            assert!(terrain.find(line).unwrap_or_else(|| panic!("{line}")) < shift, "{line}: before the shift");
        }
        assert!(terrain.contains("        let parallax_delta = parallax_shift(in.instance_index, in.uv, in.world_position, calculate_tbn_mikktspace(in.world_normal, in.world_tangent), parallax_w, parallax_n, parallax_footprint);"));
        assert!(terrain.contains("        in.uv += parallax_delta;"));
        assert!(terrain.contains("                    let share = saturate(opacity[k]);"), "the ordinary blend by the march's shares");
        assert!(terrain.contains("                let f = parallax_w;"), "the height blend by the march's weights");
        // The drawn reads: at the moved place with the plain place's gradients, base included.
        assert!(terrain.contains("            parallax_ddx = parallax_dx * exp2(view.mip_bias);"));
        assert!(terrain.contains("    @if(TERRAIN_PARALLAX && VERTEX_UVS_A) let parallax_fp = TerrainFootprint((standard_material(in.instance_index).uv_transform * vec3(in.uv, 1.0)).xy, parallax_ddx, parallax_ddy);"));
        assert!(terrain.contains("terrain_base_diffuse(in.instance_index, parallax_flags, parallax_taps, parallax_fp)"));
        assert_eq!(terrain.matches("layer_diffuse_antitiled(k, in.instance_index, parallax_taps, parallax_fp)").count(), 2, "both blend paths");
        assert!(terrain.contains("    let tap = TerrainTap(uv, mat2x2<f32>(1.0, 0.0, 0.0, 1.0), 1.0);"), "one unturned tap");
        assert!(terrain.contains("@if(TERRAIN_PARALLAX && !TERRAIN_HEIGHT_BLEND) import nvforever::terrain_weights::terrain_ordered_shares;"));
        // The march itself: none head-on, none over flat ground, some when tilted.
        let ridged = |p: Vec2| 0.6 * (0.5 - 0.5 * (p.x * 40.0).sin());
        let head_on = Vec3::new(0.0, 0.0, -1.0);
        let tilted = Vec3::new(0.6, 0.0, -0.8);
        assert_eq!(parallax_march(&ridged, head_on, 0.04), Vec2::ZERO, "none head-on");
        assert_eq!(parallax_march(&|_| 0.0, tilted, 0.04), Vec2::ZERO, "flat ground (every map missing) adds no depth: none");
        assert!(parallax_march(&ridged, tilted, 0.04).length() > 0.0, "some when tilted");
    }

    /// #7343: terrain.wesl's march under anti-tiling (`parallax_shift_taps`) is
    /// `parallax_shift` line for line but for its three depth reads, which go over the frozen
    /// taps (`parallax_depth_at_taps` at the shift, which is 0 at the first read): a change to
    /// one march fails here until it is made to both (#8229's monotonic grazing offset limiting is in both). The
    /// anti-tiled path marches over the plain taps with the drawn blend's weights once they are
    /// final, moves every tap by its rotation x the shift, and under Physical lighting (the one
    /// lighting the self-shadow is compiled for, as on the plain path) gives the self-shadow the
    /// moved taps, the weights and the drawn reads' footprint; the plain march is fenced off
    /// from it.
    #[test]
    fn the_anti_tiled_march_is_the_plain_march_over_the_frozen_taps() {
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        let body = |name: &str| -> String {
            let after = terrain.split(&format!("fn {name}(")).nth(1).unwrap_or_else(|| panic!("fn {name}"));
            let body = after.split("\n}\n").next().unwrap();
            body.split_once('\n').unwrap().1.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
        };
        let plain = body("parallax_shift");
        let want = plain
            .replace("parallax_depth_at(instance_index, uv + shift, ", "parallax_depth_at_taps(instance_index, taps, shift, ")
            .replace("parallax_depth_at(instance_index, uv, ", "parallax_depth_at_taps(instance_index, taps, shift, ");
        assert_ne!(want, plain, "the plain march's reads were found");
        let taps = body("parallax_shift_taps");
        assert_eq!(taps, want, "parallax_shift_taps must be parallax_shift with its depth reads over the taps");
        assert_eq!(taps.matches("parallax_depth_at_taps(instance_index, taps, shift, w, n, scale, footprint)").count(), 3, "the first read, the layers', the relief search's");
        assert_eq!(terrain.matches("    let sin2 = max(1.0 - steepness * steepness, 0.0);\n    let denom = sqrt(steepness * steepness + PARALLAX_GRAZING_K * sin2 * sin2);\n    var delta = values.x * fade * layer_depth * Vt.xy * vec2(1.0, -1.0) / denom;").count(), 2, "#8229's monotonic grazing offset limiting on the step: once in the plain march, once in the march over the taps");
        assert!(terrain.contains("@if(TERRAIN_PARALLAX && TERRAIN_ANTI_TILING) fn parallax_shift_taps(instance_index: u32, taps: TerrainTaps, world: vec4<f32>, tbn: mat3x3<f32>, w: array<f32, 7>, n: u32, footprint: f32) -> vec2<f32> {"), "only with both defs");
        assert!(terrain.contains("            depth += tap.weight * parallax_depth_at(instance_index, tap.uv + tap.rotation * shift, w, n, scale, footprint);"), "each tap moved by its own rotation x the shift");
        for line in [
            "            @if(!TERRAIN_PARALLAX) let taps = terrain_taps(fp.uv);",
            "            @if(TERRAIN_PARALLAX) var taps = terrain_taps(fp.uv);",
            "                let anti_footprint = 0.5 * log2(max(max(dot(fp.dx, fp.dx), dot(fp.dy, fp.dy)), 1e-12));",
            "                        taps.taps[j].uv += taps.taps[j].rotation * anti_shift;",
            "                        raw[0] = terrain_base_diffuse(in.instance_index, flags, taps, fp);",
            "                            raw[k + 1u] = layer_diffuse_antitiled(k, in.instance_index, taps, fp);",
            "                @if(NVF_PHYSICAL_PBR || (NVF_SURFACE_WEATHER && !SURFACE_BAKE)) {\n                    pom_shadow_taps = taps;\n                    pom_shadow_w = f;\n                    pom_shadow_footprint = anti_footprint;\n                }\n",
        ] {
            assert!(terrain.contains(line), "terrain.wesl: `{line}`");
        }
        let weights = terrain.find("                f = terrain_height_weights(w, height, anti_params.x);").expect("the anti-tiled height blend's weights");
        let march = terrain.find("                let anti_shift = parallax_shift_taps(in.instance_index, taps, in.world_position, tbn, f, n, anti_footprint);").expect("the anti-tiled march");
        let colour = terrain.find("            var colour_sum = vec3(0.0);").expect("the anti-tiled blend");
        assert!(weights < march && march < colour, "after the weights are final, before the colour and the normal maps are read");
        assert_eq!(terrain.matches("parallax_shift_taps(").count(), 2, "declared once, called once");
        assert!(terrain.contains("    @if(TERRAIN_PARALLAX && !TERRAIN_ANTI_TILING && VERTEX_UVS_A && VERTEX_TANGENTS) {\n        let parallax_n = min(layer_counts(in.instance_index).x, 6u);"), "the plain march only off the anti-tiled path");
        // The final tap state is shared by physical self-shadow and forward weather.
        assert!(terrain.contains("            @if(TERRAIN_PARALLAX && VERTEX_UVS_A && VERTEX_TANGENTS) {\n                let anti_footprint = "), "the anti-tiled march under the plain march's defs");
        for name in ["taps", "w", "footprint"] {
            assert_eq!(terrain.matches(&format!("    @if(TERRAIN_PARALLAX && (NVF_PHYSICAL_PBR || (NVF_SURFACE_WEATHER && !SURFACE_BAKE)) && VERTEX_UVS_A && VERTEX_TANGENTS) var pom_shadow_{name} = ")).count(), 1, "pom_shadow_{name}: declared once for physical lighting or forward weather");
        }
        // What the call passes is set in three places, each name alike: its declaration (the
        // default single tap, the base's weight, footprint 0), the plain march's block and the
        // anti-tiled march's block.
        assert_eq!(terrain.matches("pom_shadow_footprint = ").count(), 3, "pom_shadow_footprint: declared at 0, set from the plain march, set from the anti-tiled march");
        assert_eq!(terrain.matches("pom_shadow_taps = ").count(), 3, "pom_shadow_taps: declared, the plain march's one tap, the anti-tiled march's moved taps");
        assert_eq!(terrain.matches("pom_shadow_w = ").count(), 3, "pom_shadow_w: declared, the plain march's weights, the anti-tiled path's weights");
        assert_eq!(terrain.matches("anti_footprint = ").count(), 1, "the anti-tiled march's footprint worked out once, and passed to the march and the self-shadow as it is");
        // The self-shadow itself is main's: under Physical lighting only, on either path.
        assert!(terrain.contains("@if(TERRAIN_PARALLAX && NVF_PHYSICAL_PBR) fn parallax_self_shadow("), "the self-shadow is compiled under Physical lighting only");
        assert!(terrain.contains("    @if(TERRAIN_PARALLAX && NVF_PHYSICAL_PBR && VERTEX_UVS_A && VERTEX_TANGENTS) {\n        pbr_input.directional_shadow_factor *= parallax_self_shadow("), "and called under Physical lighting only");
        assert_eq!(terrain.matches("parallax_self_shadow(").count(), 2, "declared once, called once (the same call for both paths)");
        assert!(terrain.contains("        pbr_input.directional_shadow_factor *= parallax_self_shadow(in.instance_index, pom_shadow_taps, in.world_position, calculate_tbn_mikktspace(in.world_normal, in.world_tangent), pom_shadow_w, min(counts.x, 6u), pom_shadow_footprint);"));
    }

    /// A CPU statement of terrain.wesl's `parallax_shift_taps` (#7343): [`parallax_march`]
    /// over the frozen taps' blend, each tap (its place, its rotation, its weight) read at its
    /// place moved by its rotation x the shift (`parallax_depth_at_taps`; a tap of weight 0 is
    /// not read).
    fn parallax_march_taps(depth_at: &dyn Fn(Vec2) -> f32, taps: &[(Vec2, bevy::math::Mat2, f32)], vt: Vec3, scale: f32) -> Vec2 {
        parallax_march(&|s| taps.iter().filter(|t| t.2 > 0.0).map(|&(uv, r, w)| w * depth_at(uv + r * s)).sum::<f32>(), vt, scale)
    }

    /// Anti-tiling's rotation `r` of six (terrain_sampling.wesl `terrain_rotation`: columns
    /// (c, s) and (-s, c), 60 degrees apart).
    fn hex_rotation(r: usize) -> bevy::math::Mat2 {
        let h = 0.866_025_4f32;
        let (c, s) = ([1.0, 0.5, -0.5, -1.0, -0.5, 0.5][r], [0.0, h, h, 0.0, -h, -h][r]);
        bevy::math::Mat2::from_cols(Vec2::new(c, s), Vec2::new(-s, c))
    }

    /// #7343 (the issue's "Done when": one turned tap gives the turned plain shift): over one
    /// tap of weight 1, the march under anti-tiling is the plain march at the tap's place,
    /// exactly, for the unturned tap; for a tap turned by each of anti-tiling's six rotations R
    /// it is R^T x the plain march over the same height map seen along the view turned by R
    /// (each step of that march is R x a step of this one, so it reads the same depths). The
    /// two are worked out in another order of float operations, so they agree to rounding;
    /// should rounding flip one comparison of a step, both still end within a thirty-second of
    /// a step of the same crossing (at most about 1.8e-3 of a repeat here, at 12 degrees).
    #[test]
    fn one_turned_tap_gives_the_turned_plain_shift() {
        let tau = std::f32::consts::TAU;
        // A smooth height map's depth on the march's scale (one layer at the scale's depth),
        // its slope (at most 0.3 x tau x sqrt 2, about 2.7 a repeat) under the ray's.
        let field = |p: Vec2| 0.5 + 0.3 * (tau * p.x).sin() * (tau * p.y).cos();
        let place = Vec2::new(0.37, -1.21);
        for elevation in [60.0f32, 30.0, 20.0, 12.0] {
            for heading in [0.0f32, 40.0, 135.0, 250.0] {
                let (e, a) = (elevation.to_radians(), heading.to_radians());
                let vt = Vec3::new(e.cos() * a.cos(), e.cos() * a.sin(), -e.sin());
                let plain = parallax_march(&|t| field(place + t), vt, PARALLAX_SCALE);
                assert!(plain.length() > 0.01, "{elevation} {heading}: the plain march moves ({plain})");
                assert_eq!(parallax_march_taps(&field, &[(place, bevy::math::Mat2::IDENTITY, 1.0)], vt, PARALLAX_SCALE), plain, "{elevation} {heading}: the unturned tap is the plain march");
                for r in 0..6 {
                    let rot = hex_rotation(r);
                    let got = parallax_march_taps(&field, &[(place, rot, 1.0), (place + Vec2::ONE, rot, 0.0)], vt, PARALLAX_SCALE);
                    let step = rot * Vec2::new(vt.x, -vt.y);
                    let turned = Vec3::new(step.x, -step.y, vt.z);
                    let want = rot.transpose() * parallax_march(&|t| field(place + t), turned, PARALLAX_SCALE);
                    assert!((got - want).length() < 4e-3, "{elevation} {heading}, rotation {r}: {got} against {want}");
                    assert!((got.length() - want.length()).abs() < 4e-3 && got.length() > 0.01, "{elevation} {heading}, rotation {r}");
                }
            }
        }
    }

    /// #7343: a tap whose weight fades to 0 fades out of the march (no jump where anti-tiling's
    /// faint-tap rule drops it, or at a lattice edge, where a corner's weight is 0; that the
    /// taps' places and weights are continuous there is nvf_assets terrain_sampling.rs's
    /// `a_march_over_moved_taps_is_continuous_across_lattice_edges`): two taps of different
    /// rotations, the second's weight 1e-3 and then 0, march to within the relief search's
    /// reach of each other, and at 0 exactly as the first alone.
    #[test]
    fn a_tap_fading_to_nothing_fades_out_of_the_march() {
        let tau = std::f32::consts::TAU;
        let field = |p: Vec2| 0.5 + 0.3 * (tau * p.x).sin() * (tau * p.y).cos();
        let (a, b) = ((Vec2::new(0.37, -1.21), hex_rotation(1)), (Vec2::new(2.9, 0.4), hex_rotation(4)));
        let vt = view_at(30.0);
        let alone = parallax_march_taps(&field, &[(a.0, a.1, 1.0)], vt, PARALLAX_SCALE);
        assert_eq!(parallax_march_taps(&field, &[(a.0, a.1, 1.0), (b.0, b.1, 0.0)], vt, PARALLAX_SCALE), alone, "a tap of weight 0 is not read");
        let faint = parallax_march_taps(&field, &[(a.0, a.1, 0.999), (b.0, b.1, 0.001)], vt, PARALLAX_SCALE);
        assert!((faint - alone).length() < 2e-3, "{faint} against {alone}");
        let half = parallax_march_taps(&field, &[(a.0, a.1, 0.5), (b.0, b.1, 0.5)], vt, PARALLAX_SCALE);
        assert!(half.is_finite() && half.length() > 0.0, "{half}");
    }

    /// #7343 ("with anti-tiling off, exactly as before"): wherever anti-tiling does not apply
    /// (switched off, or a texture repeat that cannot place it) a material's pipeline key and
    /// uniform are the ones the rule before #7343 gave (ce696e5a98's: parallax never with
    /// anti-tiling), field for field and bit for bit; where it applies, the key only gains its
    /// parallax (with a height map, never on a bake copy) and the uniform only the parallax
    /// feature bit. No other field of the uniform follows the two switches.
    #[test]
    fn without_anti_tiling_the_key_and_the_uniform_are_as_before() {
        let image = Handle::<Image>::default();
        let before = |l: &TerrainLayers| {
            let anti_tiling = l.anti_tiling && nvf_assets::terrain_sampling::repeat_valid(l.texture_repeat);
            TerrainLayersKey { height_blend: l.height_blend, anti_tiling, surface_bake: l.surface_bake, parallax: l.parallax && !anti_tiling && !l.surface_bake && l.holds_heights() }
        };
        let features = |k: TerrainLayersKey| -> u32 { (if k.height_blend { FEATURE_HEIGHT_BLEND } else { 0 }) | (if k.anti_tiling { FEATURE_ANTI_TILING } else { 0 }) | (if k.parallax { FEATURE_PARALLAX } else { 0 }) };
        let mut seen = (0, 0);
        for parallax in [false, true] { for anti_tiling in [false, true] { for repeat in [256.0, 0.0] { for surface_bake in [false, true] { for height_blend in [false, true] { for heights in [false, true] {
            let l = TerrainLayers {
                count: 2, tile: 256.0, texture_repeat: repeat, parallax, anti_tiling, surface_bake, height_blend,
                height1: heights.then(|| image.clone()), parallax_depths: [0.0, 0.04, 0.0, 0.0, 0.0, 0.0], ..default()
            };
            let (now, old) = (TerrainLayersKey::from(&l), before(&l));
            let u = TerrainLayersUniform::from(&l);
            let case = format!("parallax {parallax}, anti-tiling {anti_tiling}, repeat {repeat}, bake {surface_bake}, height blend {height_blend}, heights {heights}");
            if old.anti_tiling {
                seen.1 += 1;
                assert_eq!(now, TerrainLayersKey { parallax: parallax && !surface_bake && heights, ..old }, "{case}");
                assert_eq!(u.counts.w, features(old) | (if now.parallax { FEATURE_PARALLAX } else { 0 }), "{case}");
            } else {
                seen.0 += 1;
                assert_eq!(now, old, "{case}: the key before #7343");
                assert_eq!(u.counts.w, features(old), "{case}: the feature bits before #7343");
            }
            let without = uniform_bits(&TerrainLayersUniform::from(&TerrainLayers { parallax: false, anti_tiling: false, height_blend: false, ..l.clone() }));
            let with = uniform_bits(&u);
            assert_eq!((with.0.truncate(), with.1), (without.0.truncate(), without.1), "{case}: only the feature bits follow the switches");
        }}}}}}
        assert_eq!(seen, (48, 16), "every case without anti-tiling applied, and with it");
    }

    /// A world with the mesh terrain blend's capture refresh as it runs in the game (after
    /// the asset events, only while `BlendOn` says so, as mesh_terrain_blend.rs runs it while
    /// active), the terrain switches before the events, and one cell captured from a folded
    /// material that holds a height map. Returns the app, the cell and the material.
    fn capture_world() -> (App, Entity, Handle<TerrainMaterial>) {
        use bevy::asset::{AssetApp, AssetPlugin};
        use crate::graphics::{Graphics, Preset};
        use crate::terrain_surface::{CaptureDraw, CapturePath, CaptureSource, SurfaceCell};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>().init_asset::<NifMaterial>().init_asset::<TerrainMaterial>()
            .insert_resource(Graphics::preset(Preset::Vanilla)).insert_resource(TerrainSettings { tile: 256.0 }).insert_resource(BlendOn(true))
            .add_systems(PostUpdate, crate::terrain_surface::refresh_captures.after(bevy::asset::AssetEventSystems).run_if(|on: Res<BlendOn>| on.0));
        add_switch_systems(&mut app);
        let diffuse = app.world_mut().resource_mut::<Assets<Image>>().add(Image::default());
        let source = TerrainMaterial { base: surface_material(Some(diffuse.clone()), None), extension: TerrainLayers { count: 1, diffuse0: Some(diffuse.clone()), height0: Some(diffuse.clone()), parallax_depths: [0.04; 6], texture_repeat: 256.0, tile: 256.0, ..default() } };
        let folded = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(source.clone());
        let mut cell = SurfaceCell {
            world: 0, grid: (0, 0), heights: vec![0.0; SIDE * SIDE], quadrants: vec![], paths: [CapturePath::HeightOnly("not-captured"); 4], content_revision: 0,
            sources: vec![CaptureSource::Folded(folded.clone())], dependencies: default(), detail: default(),
        };
        cell.capture(0, vec![(Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default()), CaptureDraw::Folded(Box::new(source)))], CapturePath::Folded { layers: 1 });
        let entity = app.world_mut().spawn(cell).id();
        // Settle: the material's Added event and the switches' first pass.
        app.update();
        app.update();
        (app, entity, folded)
    }

    #[derive(Resource)]
    struct BlendOn(bool);

    /// The tick the cell was last changed at: a remade capture moves it.
    fn cell_changed(app: &App, entity: Entity) -> bevy::ecs::change_detection::Tick {
        app.world().entity(entity).get_change_ticks::<crate::terrain_surface::SurfaceCell>().unwrap().changed
    }

    fn kept_height_blend(app: &App, entity: Entity) -> bool {
        match &app.world().get::<crate::terrain_surface::SurfaceCell>(entity).unwrap().quadrants[0].1 {
            crate::terrain_surface::CaptureDraw::Folded(m) => m.extension.height_blend,
            _ => panic!("the folded copy"),
        }
    }

    /// #3322 review: the capture refresh compares what a capture is made from, so the
    /// parallax switch's edits (dropped by the bake copy) leave it alone, and a real edit
    /// beside one in the same frame still remakes it.
    #[test]
    fn the_capture_refresh_compares_its_inputs() {
        use crate::graphics::Graphics;
        let (mut app, entity, folded) = capture_world();
        let before = cell_changed(&app, entity);
        app.world_mut().resource_mut::<Graphics>().terrain_parallax = true;
        app.update();
        app.update();
        assert!(app.world().resource::<Assets<TerrainMaterial>>().get(&folded).unwrap().extension.parallax, "the material was flipped");
        assert_eq!(cell_changed(&app, entity), before, "parallax alone: the capture untouched");
        {
            let mut g = app.world_mut().resource_mut::<Graphics>();
            g.terrain_height_blend = true;
            g.terrain_parallax = false;
        }
        app.update();
        app.update();
        assert!(kept_height_blend(&app, entity), "height blending beside a parallax edit remade the capture");
        assert_ne!(cell_changed(&app, entity), before);
    }

    /// #7342: the Terrain parallax depth row's edits reach the materials that hold a height
    /// map (switch on or off) and, like the switch's, leave the mesh terrain blend's capture
    /// alone: noted in `ParallaxEdits`, and dropped by the bake copy, so its inputs compare
    /// equal. Back at 100 % the material is as it was made.
    #[test]
    fn the_depth_rows_edits_leave_the_capture_alone() {
        let (mut app, entity, folded) = capture_world();
        let before = cell_changed(&app, entity);
        let depth = |app: &App| app.world().resource::<Assets<TerrainMaterial>>().get(&folded).unwrap().extension.parallax_depth;
        assert_eq!(depth(&app), TerrainParallaxDepth::default(), "made at 100 %");
        app.insert_resource(TerrainParallaxDepth(2.0));
        app.update();
        app.update();
        assert_eq!(depth(&app), TerrainParallaxDepth(2.0), "the material took the factor");
        assert_eq!(cell_changed(&app, entity), before, "the depth alone: the capture untouched");
        app.insert_resource(TerrainParallaxDepth::from_part(0.5));
        app.update();
        app.update();
        assert_eq!(depth(&app), TerrainParallaxDepth::default());
        assert_eq!(cell_changed(&app, entity), before);
    }

    /// #7342: the depth's sync gives the row's factor to the folded materials that hold a
    /// height map, each edit noted, and passes over one without (its uniform draws no depth).
    #[test]
    fn the_depth_row_passes_over_materials_without_height_maps() {
        let mut app = App::new();
        app.insert_resource(Assets::<TerrainMaterial>::default()).insert_resource(TerrainParallaxDepth(0.5)).init_resource::<ParallaxEdits>();
        app.add_systems(Update, sync_parallax_depth);
        let image = Handle::<Image>::default();
        let mapped = TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, tile: 256.0, height0: Some(image), parallax_depths: [0.04; 6], ..default() } };
        let plain = TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, tile: 256.0, ..default() } };
        let a = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(mapped);
        let b = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(plain);
        app.update();
        let depth = |app: &App, h: &Handle<TerrainMaterial>| app.world().resource::<Assets<TerrainMaterial>>().get(h).unwrap().extension.parallax_depth;
        assert_eq!((depth(&app, &a), depth(&app, &b)), (TerrainParallaxDepth(0.5), TerrainParallaxDepth::default()));
        assert_eq!(app.world().resource::<ParallaxEdits>().0.get(&a.id()), Some(&1), "the edit noted");
        assert!(!app.world().resource::<ParallaxEdits>().0.contains_key(&b.id()));
    }

    /// #7342 review: the depth's sync compares the factor, not the raw value: 3 then 2 (both
    /// 200 %) stamp the material once, and NaN (100 %) stamps it once, not every frame.
    #[test]
    fn the_depth_row_stamps_once_per_factor() {
        let mut app = App::new();
        app.insert_resource(Assets::<TerrainMaterial>::default()).insert_resource(TerrainParallaxDepth(3.0)).init_resource::<ParallaxEdits>();
        app.add_systems(Update, sync_parallax_depth);
        let mapped = TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, tile: 256.0, height0: Some(Handle::<Image>::default()), parallax_depths: [0.04; 6], ..default() } };
        let a = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(mapped);
        let stamped = |app: &App| (app.world().resource::<Assets<TerrainMaterial>>().get(&a).unwrap().extension.parallax_depth, app.world().resource::<ParallaxEdits>().0.get(&a.id()).copied());
        app.update();
        assert_eq!(stamped(&app), (TerrainParallaxDepth(2.0), Some(1)), "3 is given as its factor, 2");
        app.insert_resource(TerrainParallaxDepth(2.0));
        app.update();
        assert_eq!(stamped(&app), (TerrainParallaxDepth(2.0), Some(1)), "2 after 3: the same factor, no stamp");
        app.insert_resource(TerrainParallaxDepth(f32::NAN));
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(stamped(&app), (TerrainParallaxDepth(1.0), Some(2)), "NaN: 100 %, stamped once");
    }

    /// #7403: the Terrain parallax contrast row's edits, as the depth row's, reach the
    /// materials that hold a height map and leave the mesh terrain blend's capture alone
    /// (noted in `ParallaxEdits`, dropped by the bake copy). Back at 0 % the material is as it
    /// was made.
    #[test]
    fn the_contrast_rows_edits_leave_the_capture_alone() {
        let (mut app, entity, folded) = capture_world();
        let before = cell_changed(&app, entity);
        let contrast = |app: &App| app.world().resource::<Assets<TerrainMaterial>>().get(&folded).unwrap().extension.parallax_contrast;
        assert_eq!(contrast(&app), TerrainParallaxContrast::default(), "made at 0 %");
        app.insert_resource(TerrainParallaxContrast(1.0));
        app.update();
        app.update();
        assert_eq!(contrast(&app), TerrainParallaxContrast(1.0), "the material took the part");
        assert_eq!(cell_changed(&app, entity), before, "the contrast alone: the capture untouched");
        app.insert_resource(TerrainParallaxContrast::from_part(0.0));
        app.update();
        app.update();
        assert_eq!(contrast(&app), TerrainParallaxContrast::default());
        assert_eq!(cell_changed(&app, entity), before);
    }

    /// #7403: the contrast's sync gives the row's part, as its step, to the folded materials
    /// that hold a height map, each edit noted, and passes over one without; values on one
    /// step stamp once (0.31 then 0.3, both 30 %), and NaN (0 %) once, not every frame.
    #[test]
    fn the_contrast_row_stamps_materials_with_height_maps_once_per_step() {
        let mut app = App::new();
        app.insert_resource(Assets::<TerrainMaterial>::default()).insert_resource(TerrainParallaxContrast(0.31)).init_resource::<ParallaxEdits>();
        app.add_systems(Update, sync_parallax_contrast);
        let mapped = TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, tile: 256.0, height0: Some(Handle::<Image>::default()), parallax_depths: [0.04; 6], ..default() } };
        let plain = TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, tile: 256.0, ..default() } };
        let a = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(mapped);
        let b = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(plain);
        let stamped = |app: &App, h: &Handle<TerrainMaterial>| (app.world().resource::<Assets<TerrainMaterial>>().get(h).unwrap().extension.parallax_contrast, app.world().resource::<ParallaxEdits>().0.get(&h.id()).copied());
        app.update();
        assert_eq!(stamped(&app, &a), (TerrainParallaxContrast(0.3), Some(1)), "0.31 is given as its step, 30 %");
        assert_eq!(stamped(&app, &b), (TerrainParallaxContrast::default(), None), "no height map: not touched");
        app.insert_resource(TerrainParallaxContrast(0.3));
        app.update();
        assert_eq!(stamped(&app, &a), (TerrainParallaxContrast(0.3), Some(1)), "0.3 after 0.31: the same step, no stamp");
        app.insert_resource(TerrainParallaxContrast(f32::NAN));
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(stamped(&app, &a), (TerrainParallaxContrast(0.0), Some(2)), "NaN: 0 %, stamped once");
        assert_eq!(stamped(&app, &b), (TerrainParallaxContrast::default(), None));
    }

    /// #3322 review: an edit the parallax switch did not make remakes the capture even when
    /// it leaves every input as it was (a generic Modified is never second-guessed).
    #[test]
    fn a_generic_edit_remakes_the_capture_even_with_equal_inputs() {
        let (mut app, entity, folded) = capture_world();
        let before = cell_changed(&app, entity);
        {
            let mut materials = app.world_mut().resource_mut::<Assets<TerrainMaterial>>();
            let mut m = materials.get_mut(&folded).unwrap();
            // Touched mutably, nothing changed: a generic Modified with equal inputs.
            std::hint::black_box(&mut *m);
        }
        app.update();
        app.update();
        assert_ne!(cell_changed(&app, entity), before, "remade");
    }

    /// #3322 review: parallax flipped while the mesh terrain blend is off (its refresh not
    /// running), for longer than any event lives, then the blend and height blending turned
    /// on together: the height-blending edit remakes the capture (no remembered edit stands in
    /// its way).
    #[test]
    fn an_edit_after_a_blend_off_interval_still_remakes_the_capture() {
        use crate::graphics::Graphics;
        let (mut app, entity, _) = capture_world();
        app.world_mut().resource_mut::<BlendOn>().0 = false;
        app.world_mut().resource_mut::<Graphics>().terrain_parallax = true;
        for _ in 0..5 {
            app.update();
        }
        app.world_mut().resource_mut::<BlendOn>().0 = true;
        app.world_mut().resource_mut::<Graphics>().terrain_height_blend = true;
        app.update();
        app.update();
        assert!(kept_height_blend(&app, entity), "the height-blending edit reached the capture");
    }

    #[test]
    fn the_switch_flips_every_folded_material_in_place() {
        use crate::graphics::{Graphics, Preset};
        let mut app = App::new();
        app.insert_resource(Graphics::preset(Preset::Vanilla));
        app.insert_resource(Assets::<TerrainMaterial>::default());
        app.add_systems(Update, sync_height_blend);
        let material = || TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, ..default() } };
        let a = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(material());
        app.update();
        let blends = |app: &App, h: &Handle<TerrainMaterial>| app.world().resource::<Assets<TerrainMaterial>>().get(h).unwrap().extension.height_blend;
        assert!(!blends(&app, &a), "off by default");
        assert!(!Graphics::preset(Preset::Enhanced).terrain_height_blend, "and in the enhanced preset");
        app.world_mut().resource_mut::<Graphics>().terrain_height_blend = true;
        let b = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(material());
        app.update();
        assert!(blends(&app, &a) && blends(&app, &b));
        app.world_mut().resource_mut::<Graphics>().terrain_height_blend = false;
        app.update();
        assert!(!blends(&app, &a) && !blends(&app, &b));
        // Without the settings resource (a tool's world): off.
        assert!(!height_blend_wanted(None));
    }

    #[test]
    fn the_sampling_shader_is_valid_wgsl_and_reads_inside_branches() {
        use wgpu::naga;
        let validate = |source: &str| {
            let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
        };
        let helper = nvf_assets::terrain_sampling::SAMPLING_SOURCE;
        validate(helper);
        // A fragment that reads a texture through the helpers inside a branch that differs
        // between the fragments of a quad (explicit gradients allow it), with derivatives
        // taken before it, as terrain.wesl and terrain_pbr.wesl do.
        let harness = format!(
            "{helper}\n\
             @group(0) @binding(0) var tex: texture_2d<f32>;\n\
             @group(0) @binding(1) var samp: sampler;\n\
             @fragment fn harness(@location(0) world: vec3<f32>, @location(1) o: f32) -> @location(0) vec4<f32> {{\n\
                 let uv = terrain_world_uv(world, 256.0);\n\
                 let fp = TerrainFootprint(uv, dpdx(uv) * 2.0, dpdy(uv) * 2.0);\n\
                 var c = vec4<f32>(0.0);\n\
                 if o > 0.5 {{\n\
                     c = terrain_sample_diffuse(tex, samp, terrain_hex3(fp.uv), fp);\n\
                     let n = terrain_sample_normal(tex, samp, terrain_hex3(fp.uv), fp, o > 0.75, true);\n\
                     let tbn = mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));\n\
                     c += vec4<f32>(terrain_world_normal(tbn, n, o > 0.9), 0.0);\n\
                 }}\n\
                 return c;\n\
             }}\n"
        );
        validate(&harness);
        // terrain.wesl takes the helpers and the surface set-up by name, only with the switch.
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl");
        assert!(terrain.contains("@if(TERRAIN_ANTI_TILING) import nvf_assets::terrain_sampling::{"));
        assert!(terrain.contains("@if(TERRAIN_ANTI_TILING) import nvf_assets::terrain_pbr::{"));
    }

    #[test]
    fn with_anti_tiling_off_both_old_paths_stay_as_they_were() {
        // The two #2550 paths are fenced off from the anti-tiled one, not edited: their
        // conditions gain `!TERRAIN_ANTI_TILING`, and Bevy's set-up is kept for them.
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl");
        assert!(terrain.contains("        @if(!TERRAIN_HEIGHT_BLEND && !TERRAIN_ANTI_TILING) {"));
        assert!(terrain.contains("        @if(TERRAIN_HEIGHT_BLEND && !TERRAIN_ANTI_TILING) {"));
        assert!(terrain.contains("    @if(!TERRAIN_ANTI_TILING && !TERRAIN_PARALLAX) var pbr_input = pbr_input_from_standard_material(in, is_front);"));
        assert!(terrain.contains("    @if(TERRAIN_ANTI_TILING) var pbr_input = terrain_pbr_begin(in, is_front, standard_material(in.instance_index));"));
        // The anti-tiled walk is the ordered blend's (mirrored in `antitiled_walk` below)
        // and the heights come from its reads.
        for line in [
            "                if remaining == 0.0 {",
            "                if o == 0.0 {",
            "                w[k + 1u] = o * remaining;",
            "                remaining *= 1.0 - o;",
            "            if w[0] != 0.0 {",
            "                    height[0] = terrain_height(raw[0].rgb, base_reference(in.instance_index, vec2(0.5), vec2(0.0), vec2(0.0), 0.0), anti_params.y);",
            "                        height[k + 1u] = terrain_height(raw[k + 1u].rgb, layer_reference(k, in.instance_index, vec2(0.5), vec2(0.0), vec2(0.0), 0.0), anti_params.y);",
        ] {
            assert!(terrain.contains(line), "terrain.wesl: `{line}`");
        }
    }

    #[test]
    fn height_blend_skips_zero_share_diffuse_and_normal_fetches() {
        let terrain = include_str!("../../../nvf-terrain/src/terrain.wesl").replace("\r\n", "\n");
        let start = terrain.find("            @if(!TERRAIN_PARALLAX) {\n                let params = height_params").expect("height blend's plain path");
        let end = start + terrain[start..].find("        @if(TERRAIN_ANTI_TILING) {").expect("anti-tiling block");
        let block = &terrain[start..end];
        let shares = block.find("                let w = terrain_ordered_shares(paint, n);").expect("ordered shares");
        let grads = block.find("                let uv_dx = height_dx * bias_scale;").expect("scaled gradients");
        let base = block.find("                if w[0] > 0.0 && (standard.flags & STANDARD_MATERIAL_FLAGS_BASE_COLOR_TEXTURE_BIT) != 0u {\n                    let base_raw = base_diffuse(in.instance_index, uv, uv_dx, uv_dy)").expect("gated base diffuse");
        let diffuse = block.find("                    if w[k + 1u] > 0.0 {\n                        let texel = layer_diffuse_grad(k, in.instance_index, uv, uv_dx, uv_dy)").expect("gated layer diffuse");
        let weights = block.find("                let f = terrain_height_weights(w, height, params.x);").expect("height weights");
        let normal = block.find("                    if fk > 0.0 {\n                        colour += fk * (texels[k].rgb * tint * standard.base_color.rgb);").expect("gated colour and normal");
        let normal_read = block.find("layer_normal_grad(k, in.instance_index, uv, uv_dx, uv_dy)").expect("normal fetch");
        assert!(shares < grads && grads < base && base < diffuse && diffuse < weights && weights < normal && normal < normal_read);
    }

    /// CPU mirror of terrain.wesl's anti-tiled walk over the layers: the ordered shares
    /// (base at 0, layer k at k + 1) and which diffuse textures were read.
    fn antitiled_walk(opacity: [f32; 6], n: usize) -> ([f32; 7], [bool; 7]) {
        let mut w = [0.0f32; 7];
        let mut read = [false; 7];
        let mut remaining = 1.0f32;
        for k in (0..n.min(6)).rev() {
            if remaining == 0.0 {
                break;
            }
            let o = opacity[k].clamp(0.0, 1.0);
            if o == 0.0 {
                continue;
            }
            read[k + 1] = true;
            w[k + 1] = o * remaining;
            remaining *= 1.0 - o;
        }
        w[0] = remaining;
        read[0] = w[0] != 0.0;
        (w, read)
    }

    #[test]
    fn the_antitiled_walk_gives_the_ordered_shares_and_reads_only_what_can_show() {
        // Synthetic opacities: the same shares as the ordered blend, exactly.
        let mut seed = 0x2551u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for case in 0..600 {
            let n = case % 7;
            let mut opacity = [0.0f32; 6];
            for o in &mut opacity {
                *o = match (next() * 5.0) as u32 {
                    0 => 0.0,
                    1 => 1.0,
                    2 => 1e-4,
                    _ => next(),
                };
            }
            let paint = opacity.map(|o| o.clamp(0.0, 1.0));
            let (w, read) = antitiled_walk(opacity, n);
            assert_eq!(w, ordered_shares(paint, n), "case {case}");
            for k in 0..n {
                // Opacity 0: never read. A share above 0: always read.
                if opacity[k] == 0.0 {
                    assert!(!read[k + 1], "case {case}: layer {k}");
                }
                if w[k + 1] != 0.0 {
                    assert!(read[k + 1], "case {case}: layer {k}");
                }
            }
            assert_eq!(read[0], w[0] != 0.0);
            // With height blending, a texture not read has a share of 0 and keeps it.
            for depth in [MIN_DEPTH, DEPTH, 0.5, 1e6] {
                let f = height_weights(w, [0.2, -0.25, 0.25, 0.0, -0.1, 0.15, 0.05], depth);
                assert!(f.iter().all(|x| x.is_finite() && *x >= 0.0));
                assert!((f.iter().sum::<f32>() - 1.0).abs() < 1e-5);
                for i in 0..7 {
                    assert!(read[i] || f[i] == 0.0, "case {case}, depth {depth}: {i} unread but weighted");
                }
            }
        }
        // A fully covering later layer: everything under it (the base too) is not read.
        let (w, read) = antitiled_walk([0.6, 0.3, 1.0, 0.0, 0.0, 0.0], 3);
        assert_eq!(w, [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        assert_eq!(read, [false, false, false, true, false, false, false]);
        // A tiny painted share survives (exact zeros skip, no epsilon).
        let (w, read) = antitiled_walk([1e-4, 0.0, 0.0, 0.0, 0.0, 0.0], 1);
        assert!(read[1] && w[1] > 0.0 && w[1] < 1e-3);
        // Unpainted ground reads the base alone.
        assert_eq!(antitiled_walk([0.0; 6], 6).1, [true, false, false, false, false, false, false]);
    }

    #[test]
    fn anti_tiling_selects_the_pipeline_the_feature_bit_and_the_repeat() {
        let off = TerrainLayers { count: 2, texture_repeat: 256.0, ..default() };
        let on = TerrainLayers { count: 2, texture_repeat: 256.0, anti_tiling: true, ..default() };
        assert_eq!(TerrainLayersKey::from(&off), TerrainLayersKey { height_blend: false, anti_tiling: false, surface_bake: false, parallax: false });
        assert_eq!(TerrainLayersKey::from(&on), TerrainLayersKey { height_blend: false, anti_tiling: true, surface_bake: false, parallax: false });
        assert_eq!((TerrainLayersUniform::from(&off).counts.w, TerrainLayersUniform::from(&on).counts.w), (0, FEATURE_ANTI_TILING));
        let both = TerrainLayers { height_blend: true, ..on.clone() };
        assert_eq!(TerrainLayersUniform::from(&both).counts.w, FEATURE_HEIGHT_BLEND | FEATURE_ANTI_TILING);
        assert_eq!(TerrainLayersKey::from(&both), TerrainLayersKey { height_blend: true, anti_tiling: true, surface_bake: false, parallax: false });
        // The repeat travels in tile.y, also where the mesh carries the coordinate (tile 0),
        // and the folding (tile.x, the layer count) is as before.
        let carried = TerrainLayersUniform::from(&TerrainLayers { count: 9, texture_repeat: 300.0, anti_tiling: true, ..default() });
        assert_eq!((carried.tile.x, carried.tile.y, carried.counts.x), (0.0, 300.0, FOLDED_LAYERS_WITH_UV as u32));
        let worked_out = TerrainLayersUniform::from(&TerrainLayers { count: 9, tile: 256.0, texture_repeat: 256.0, ..default() });
        assert_eq!((worked_out.tile.x, worked_out.tile.y, worked_out.counts.x), (256.0, 256.0, FOLDED_LAYERS as u32));
        // A repeat that cannot place the reads keeps the ordinary pipeline.
        for bad in [0.0, -256.0, f32::NAN] {
            let l = TerrainLayers { count: 2, texture_repeat: bad, anti_tiling: true, ..default() };
            assert!(!TerrainLayersKey::from(&l).anti_tiling, "{bad}");
            assert_eq!((TerrainLayersUniform::from(&l).counts.w, TerrainLayersUniform::from(&l).tile.y), (0, 0.0), "{bad}");
        }
        // The definitions go to the main pass only (nvf_assets terrain_sampling's test has
        // the rest); height blending's are untouched.
        let main = || RenderPipelineDescriptor { fragment: Some(bevy::render::render_resource::FragmentState { shader_defs: vec!["VERTEX_UVS_A".into()], ..default() }), ..default() };
        let mut d = main();
        height_blend_def(&mut d, TerrainLayersKey { height_blend: false, anti_tiling: true, surface_bake: false, parallax: false });
        assert_eq!(d.fragment.as_ref().unwrap().shader_defs.len(), 1, "height blending's switch alone decides TERRAIN_HEIGHT_BLEND");
    }

    #[test]
    fn the_anti_tiling_switch_flips_every_folded_material_in_place() {
        use crate::graphics::{Graphics, Preset};
        let mut app = App::new();
        app.insert_resource(Graphics::preset(Preset::Vanilla));
        app.insert_resource(TerrainSettings { tile: 256.0 });
        app.insert_resource(Assets::<TerrainMaterial>::default());
        app.add_systems(Update, (sync_height_blend, sync_anti_tiling));
        let material = || TerrainMaterial { base: StandardMaterial::default(), extension: TerrainLayers { count: 1, texture_repeat: 256.0, ..default() } };
        let a = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(material());
        app.update();
        let get = |app: &App, h: &Handle<TerrainMaterial>| {
            let e = &app.world().resource::<Assets<TerrainMaterial>>().get(h).unwrap().extension;
            (e.anti_tiling, e.height_blend)
        };
        assert_eq!(get(&app, &a), (false, false), "off by default");
        assert!(!Graphics::preset(Preset::Enhanced).terrain_anti_tiling, "and in the enhanced preset");
        app.world_mut().resource_mut::<Graphics>().terrain_anti_tiling = true;
        let b = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(material());
        app.update();
        assert_eq!((get(&app, &a), get(&app, &b)), ((true, false), (true, false)), "height blending left alone");
        app.world_mut().resource_mut::<Graphics>().terrain_height_blend = true;
        app.update();
        assert_eq!(get(&app, &a), (true, true), "the two switches together");
        app.world_mut().resource_mut::<Graphics>().terrain_anti_tiling = false;
        app.update();
        assert_eq!((get(&app, &a), get(&app, &b)), ((false, true), (false, true)));
        assert!(!anti_tiling_wanted(None));
    }

    #[test]
    fn the_switch_reaches_the_landscapes_own_nif_materials_and_no_other() {
        use crate::graphics::{Graphics, Preset};
        let mut app = App::new();
        app.insert_resource(Graphics::preset(Preset::Vanilla));
        app.insert_resource(TerrainSettings { tile: 300.0 });
        app.insert_resource(Assets::<TerrainMaterial>::default());
        app.insert_resource(Assets::<NifMaterial>::default());
        app.add_systems(Update, sync_anti_tiling);
        let surface = || surface_material(None, None);
        let (base, layer, other) = {
            let mut nif = app.world_mut().resource_mut::<Assets<NifMaterial>>();
            let base = nif.add(terrain_nif_material(surface(), 300.0, false));
            let layer = nif.add(terrain_nif_material(StandardMaterial { alpha_mode: AlphaMode::Blend, depth_bias: sort_first(4.0), ..surface() }, 300.0, false));
            (base, layer, nif.add(nif_material(StandardMaterial::default())))
        };
        let on = |app: &App, h: &Handle<NifMaterial>| app.world().resource::<Assets<NifMaterial>>().get(h).unwrap().extension.anti_tiling;
        app.update();
        assert!(!on(&app, &base) && !on(&app, &layer) && !on(&app, &other));
        app.world_mut().resource_mut::<Graphics>().terrain_anti_tiling = true;
        app.update();
        assert!(on(&app, &base) && on(&app, &layer), "the landscape's materials flipped in place");
        assert!(!on(&app, &other), "a shape's material is left alone (no texture repeat)");
        // The layer keeps its blending and draw order; the key selects the separate path.
        let nif = app.world().resource::<Assets<NifMaterial>>();
        let l = nif.get(&layer).unwrap();
        assert!(matches!(l.base.alpha_mode, AlphaMode::Blend) && l.base.depth_bias == sort_first(4.0));
        assert!(nvf_assets::nif_material::NifSurfaceKey::from(&l.extension).anti_tiling);
        assert!(!nvf_assets::nif_material::NifSurfaceKey::from(&nif.get(&other).unwrap().extension).anti_tiling);
        assert_eq!(terrain_nif_material(surface(), 256.0, true).extension.terrain_repeat, 256.0);
        app.world_mut().resource_mut::<Graphics>().terrain_anti_tiling = false;
        app.update();
        assert!(!on(&app, &base) && !on(&app, &layer));
    }

    #[test]
    fn the_landscape_materials_hold_only_what_the_anti_tiled_set_up_reads() {
        // nvf_assets terrain_pbr.wesl's contract: colour, diffuse texture, normal map and
        // scalar values; nothing it would leave out.
        let image = Handle::<Image>::default();
        for m in [surface_material(Some(image.clone()), Some(image.clone())), surface_material(None, None)] {
            assert!(m.emissive_texture.is_none() && m.metallic_roughness_texture.is_none() && m.occlusion_texture.is_none() && m.depth_map.is_none());
            // (The transmission, clearcoat and anisotropy textures are not built into this
            // Bevy; their strengths are checked below.)
            assert!(m.specular_texture.is_none() && m.specular_tint_texture.is_none());
            assert_eq!((m.specular_transmission, m.diffuse_transmission, m.thickness, m.clearcoat, m.anisotropy_strength), (0.0, 0.0, 0.0, 0.0, 0.0));
            assert!(!m.unlit && !m.double_sided && m.flip_normal_map_y && matches!(m.alpha_mode, AlphaMode::Opaque));
            assert_eq!(m.uv_transform, bevy::math::Affine2::IDENTITY, "a transform would need the normal frame turned too");
            assert_eq!(m.emissive, LinearRgba::BLACK);
        }
    }

    fn triangles(mesh: &Mesh) -> Vec<[u32; 3]> {
        let Some(Indices::U32(idx)) = mesh.indices() else { panic!() };
        idx.chunks(3).map(|t| [t[0], t[1], t[2]]).collect()
    }

    /// The LAND vertex (row, column) of quadrant `q`'s detail vertex `v`.
    fn land_vertex_of(q: u8, v: usize) -> (usize, usize) {
        let half = QUAD_SIDE - 1;
        ((q as usize / 2) * half + v / QUAD_SIDE, (q as usize % 2) * half + v % QUAD_SIDE)
    }

    /// The draws a 4 × 4 surface can be drawn with (#2676): full, half, and full with two
    /// coarse sides, with the LAND stride of each.
    fn fine_draws() -> [(usize, QuadrantDraw, usize); 4] {
        let coarse = QuadrantDraw { step: 1, coarse: [true, false, true, false] };
        [(4, QuadrantDraw::FULL, 4), (4, QuadrantDraw::HALF, 2), (4, coarse, 4), (2, QuadrantDraw::FULL, 2)]
    }

    /// [design] #2149/#2661: the detail reads a drawn mesh's LAND vertices, in order, from a
    /// full 65 × 65 draw, a half 33 × 33 one and a full one with coarse sides: the LAND
    /// vertices' linear colour and the surface's normal there, with the tangents' sign.
    #[test]
    fn detail_vertices_are_the_land_vertices_of_every_drawn_level() {
        let land = hilly_land();
        for (subdiv, draw, stride) in fine_draws() {
            let s = smoothed_with(&land, fnv_world::land_surface::SmoothParams { subdiv, ..Default::default() });
            let normals = s.normals().unwrap();
            for q in 0..4u8 {
                let mesh = quadrant_mesh_drawn(&land, &s, q, draw, None, Vec2::ZERO, 256.0).unwrap();
                let qs = (QUAD_SIDE - 1) * stride + 1;
                assert_eq!(mesh.count_vertices(), qs * qs, "{subdiv} {draw:?}");
                let d = detail_vertices(&mesh).expect("a drawn grid");
                let pos = attr3(&mesh, Mesh::ATTRIBUTE_POSITION);
                assert_eq!((d.tint.len(), d.normal.len(), d.tangent.len(), d.sign), (QUAD_SIDE * QUAD_SIDE, QUAD_SIDE * QUAD_SIDE, QUAD_SIDE * QUAD_SIDE, TANGENT_SIGN));
                for v in 0..QUAD_SIDE * QUAD_SIDE {
                    let (r, c) = land_vertex_of(q, v);
                    let colour = land.colors.as_ref().unwrap()[r * SIDE + c].map(srgb_to_linear);
                    assert_eq!(d.tint[v], colour, "{subdiv} {draw:?} q{q} v{v}: tint");
                    let n = Vec3::from_array(normals[s.land_vertex(r, c)]).normalize_or(Vec3::Z);
                    assert!((Vec3::from_array(d.normal[v]) - n).abs().max_element() < 1e-6, "{subdiv} {draw:?} q{q} v{v}: normal");
                    let east = (Vec3::X - n * n.x).normalize_or(Vec3::X);
                    assert!((Vec3::from_array(d.tangent[v]) - east).abs().max_element() < 1e-6, "{subdiv} {draw:?} q{q} v{v}: tangent");
                    // The vertex read is the LAND vertex's (a coarse side moves only the
                    // vertices between them).
                    let i = (v / QUAD_SIDE) * stride * qs + (v % QUAD_SIDE) * stride;
                    assert_eq!((pos[i][0], pos[i][1], pos[i][2]), (c as f32 * SPACING, r as f32 * SPACING, s.heights()[s.land_vertex(r, c)]), "{subdiv} {draw:?} q{q} v{v}");
                }
            }
        }
    }

    /// [design] #2149/#2661: the bake's copies at the LAND grid's resolution. Drawn as
    /// stored they are the mesh itself; drawn finer (full, half, coarse-sided), the 17 × 17
    /// LAND vertices with every attribute's value there, and the triangles a mesh drawn as
    /// stored has (a layer's: those it paints).
    #[test]
    fn land_resolution_copies_keep_the_land_vertices() {
        use bevy::mesh::VertexAttributeValues as V;
        let land = hilly_land();
        let mut alpha = vec![0.0; QUAD_SIDE * QUAD_SIDE];
        alpha[5 * QUAD_SIDE + 7] = 0.4;
        alpha[12 * QUAD_SIDE + 16] = 1.0;
        alpha[13 * QUAD_SIDE + 16] = 0.25;
        let mut second = vec![0.0; QUAD_SIDE * QUAD_SIDE];
        second[QUAD_SIDE * QUAD_SIDE - 1] = 0.6;
        second[3 * QUAD_SIDE + 3] = 0.8;
        let tile = 256.0;
        let stored_surface = stored(&land);
        for q in 0..4u8 {
            // Stride 1: unchanged, byte for byte (smoothing off).
            let base = quadrant_mesh(&land, &stored_surface, q, None, Vec2::ZERO, tile).unwrap();
            let layer = quadrant_mesh(&land, &stored_surface, q, Some(&alpha), Vec2::ZERO, tile).unwrap();
            let folded = folded_mesh(&land, &stored_surface, q, &[&alpha, &second, &alpha, &second, &alpha, &second], Vec2::ZERO, tile).unwrap();
            for mesh in [&base, &layer, &folded] { assert_eq!(&land_resolution(mesh), mesh, "q{q}"); }
        }
        for (subdiv, draw, stride) in fine_draws() {
            let s = smoothed_with(&land, fnv_world::land_surface::SmoothParams { subdiv, ..Default::default() });
            let sub = drawn_sub(&s, draw);
            let (fine, fine_second) = (refine_quad(&alpha, sub), refine_quad(&second, sub));
            let qs = (QUAD_SIDE - 1) * stride + 1;
            let at = |v: usize| (v / QUAD_SIDE) * stride * qs + (v % QUAD_SIDE) * stride;
            for q in 0..4u8 {
                let base = quadrant_mesh_drawn(&land, &s, q, draw, None, Vec2::ZERO, tile).unwrap();
                let layer = quadrant_mesh_drawn(&land, &s, q, draw, Some(&fine), Vec2::ZERO, tile).unwrap();
                let folded = folded_mesh_drawn(&land, &s, q, draw, &[&fine, &fine_second, &fine, &fine_second, &fine, &fine_second], Vec2::ZERO, tile).unwrap();
                let as_stored = [
                    quadrant_mesh(&land, &stored_surface, q, None, Vec2::ZERO, tile).unwrap(),
                    quadrant_mesh(&land, &stored_surface, q, Some(&alpha), Vec2::ZERO, tile).unwrap(),
                    folded_mesh(&land, &stored_surface, q, &[&alpha, &second, &alpha, &second, &alpha, &second], Vec2::ZERO, tile).unwrap(),
                ];
                for (mesh, stored_mesh) in [&base, &layer, &folded].into_iter().zip(&as_stored) {
                    assert_eq!(mesh.count_vertices(), qs * qs);
                    let copy = land_resolution(mesh);
                    assert_eq!(copy.count_vertices(), QUAD_SIDE * QUAD_SIDE);
                    assert_eq!(copy.attributes().count(), mesh.attributes().count(), "every attribute kept");
                    for (attribute, values) in mesh.attributes() {
                        let picked = copy.attribute(*attribute).expect("the attribute");
                        let ok = match (values, picked) {
                            (V::Float32x2(a), V::Float32x2(b)) => (0..b.len()).all(|v| b[v] == a[at(v)]),
                            (V::Float32x3(a), V::Float32x3(b)) => (0..b.len()).all(|v| b[v] == a[at(v)]),
                            (V::Float32x4(a), V::Float32x4(b)) => (0..b.len()).all(|v| b[v] == a[at(v)]),
                            _ => false,
                        };
                        assert!(ok, "{subdiv} {draw:?} q{q}: {attribute:?} at the LAND vertices");
                    }
                    // The triangles of the LAND grid a mesh drawn as stored has: valid
                    // indices, the same split, a layer's painted ones only.
                    let tris = triangles(&copy);
                    assert!(tris.iter().flatten().all(|&i| (i as usize) < QUAD_SIDE * QUAD_SIDE));
                    assert_eq!(tris, triangles(stored_mesh), "{subdiv} {draw:?} q{q}");
                    // Its colours and opacities are the stored mesh's: the bake reads the same values.
                    let (Some(V::Float32x4(a)), Some(V::Float32x4(b))) = (copy.attribute(Mesh::ATTRIBUTE_COLOR), stored_mesh.attribute(Mesh::ATTRIBUTE_COLOR)) else { panic!() };
                    assert!(a.iter().zip(b).all(|(x, y)| (Vec4::from_array(*x) - Vec4::from_array(*y)).abs().max_element() < 1e-6), "{subdiv} {draw:?} q{q}: colours");
                    // So are the other channels the bake reads: both texture coordinates (a
                    // folded draw's packed opacities among them) and the tangent's fourth
                    // number, against the mesh built as stored, not the copy's own rule.
                    for uv in [Mesh::ATTRIBUTE_UV_0, Mesh::ATTRIBUTE_UV_1] {
                        match (copy.attribute(uv), stored_mesh.attribute(uv)) {
                            (Some(V::Float32x2(a)), Some(V::Float32x2(b))) => assert!(a.iter().zip(b).all(|(x, y)| (Vec2::from_array(*x) - Vec2::from_array(*y)).abs().max_element() < 1e-4), "{subdiv} {draw:?} q{q}: {uv:?}"),
                            (None, None) => {}
                            _ => panic!("{subdiv} {draw:?} q{q}: {uv:?} differs in kind"),
                        }
                    }
                    let (Some(V::Float32x4(a)), Some(V::Float32x4(b))) = (copy.attribute(Mesh::ATTRIBUTE_TANGENT), stored_mesh.attribute(Mesh::ATTRIBUTE_TANGENT)) else { panic!() };
                    assert!(a.iter().zip(b).all(|(x, y)| (x[3] - y[3]).abs() < 1e-6), "{subdiv} {draw:?} q{q}: the tangent's fourth number");
                }
            }
        }
    }

    #[test]
    fn a_layer_keeps_only_the_triangles_it_paints() {
        let land = sloped_land();
        // The base keeps every triangle.
        let base = quadrant_mesh(&land, &stored(&land), 0, None, Vec2::ZERO, 256.0).unwrap();
        assert_eq!(triangles(&base).len(), (QUAD_SIDE - 1) * (QUAD_SIDE - 1) * 2);
        // Opacity at one inner vertex: the six triangles around it.
        let mut alpha = vec![0.0; QUAD_SIDE * QUAD_SIDE];
        let v = 5 * QUAD_SIDE + 7;
        alpha[v] = 0.4;
        let layer = quadrant_mesh(&land, &stored(&land), 0, Some(&alpha), Vec2::ZERO, 256.0).unwrap();
        let tris = triangles(&layer);
        assert_eq!(tris.len(), 6);
        assert!(tris.iter().all(|t| t.contains(&(v as u32))));
        // No opacity anywhere: no mesh at all.
        assert!(quadrant_mesh(&land, &stored(&land), 0, Some(&vec![0.0; QUAD_SIDE * QUAD_SIDE]), Vec2::ZERO, 256.0).is_none());
    }

    fn base(q: u8, tex: u32) -> Layer {
        Layer { quadrant: q, texture: Some(tex), layer: -1, base: true, alpha: Vec::new() }
    }

    fn layer(q: u8, tex: u32, n: i16, alpha: &[(usize, f32)]) -> Layer {
        Layer { quadrant: q, texture: Some(tex), layer: n, base: false, alpha: alpha.iter().map(|&(p, a)| (p as u16, a)).collect() }
    }

    fn opacity(layers: &[Layer], q: u8, tex: u32, p: usize) -> Option<f32> {
        layers.iter().find(|l| !l.base && l.quadrant == q && l.texture == Some(tex)).map(|l| alpha_grid(l)[p])
    }

    const L: usize = QUAD_SIDE - 1;

    #[test]
    fn a_texture_painted_up_to_a_cell_edge_carries_over_it() {
        // Save 36 (issue #2089): the south cell's quadrant 2 paints texture 0xA along its
        // north edge; the north cell's quadrant 0 has no layer of it.
        let south = vec![base(2, 0xB), layer(2, 0xA, 0, &[(L * QUAD_SIDE + 12, 1.0), (L * QUAD_SIDE + 13, 0.5), ((L - 1) * QUAD_SIDE + 12, 0.8)])];
        let north = vec![base(0, 0xB), layer(0, 0xC, 0, &[(5 * QUAD_SIDE + 3, 0.4)])];
        let stitched = stitch_layers(&north, &[None, None, Some(south.clone()), None]);
        // A layer of 0xA over the north cell's own, painted on its south edge only.
        let added = stitched.iter().find(|l| l.texture == Some(0xA)).unwrap();
        assert_eq!((added.quadrant, added.layer, added.base), (0, 1, false));
        assert_eq!(opacity(&stitched, 0, 0xA, 12), Some(1.0));
        assert_eq!(opacity(&stitched, 0, 0xA, 13), Some(0.5));
        assert_eq!(added.alpha.len(), 2);
        // Its own layer and base are as they were.
        assert_eq!(&stitched[..2], &north[..]);
        // The south cell keeps what it paints: nothing of 0xC reaches its edge.
        assert_eq!(stitch_layers(&south, &[Some(north), None, None, None]), south);
    }

    #[test]
    fn edge_opacities_take_the_larger_side_inside_a_cell_too() {
        // Quadrant 0's east edge meets quadrant 1's west edge: 0xA disagrees on both
        // sides' rows 3 and 5; a texture that is quadrant 1's base is not added there.
        let own = vec![
            base(0, 0xB),
            base(1, 0xD),
            layer(0, 0xA, 0, &[(3 * QUAD_SIDE + L, 0.2), (5 * QUAD_SIDE + L, 0.9)]),
            layer(1, 0xA, 0, &[(3 * QUAD_SIDE, 0.6), (5 * QUAD_SIDE, 0.1)]),
            layer(0, 0xD, 1, &[(7 * QUAD_SIDE + L, 1.0)]),
        ];
        let stitched = stitch_layers(&own, &[None, None, None, None]);
        assert_eq!(opacity(&stitched, 0, 0xA, 3 * QUAD_SIDE + L), Some(0.6));
        assert_eq!(opacity(&stitched, 0, 0xA, 5 * QUAD_SIDE + L), Some(0.9));
        assert_eq!(opacity(&stitched, 1, 0xA, 3 * QUAD_SIDE), Some(0.6));
        assert_eq!(opacity(&stitched, 1, 0xA, 5 * QUAD_SIDE), Some(0.9));
        assert_eq!(opacity(&stitched, 1, 0xD, 7 * QUAD_SIDE), None);
        assert_eq!(stitched.len(), own.len());
        // Edges that agree are left alone.
        let agreed = stitch_layers(&stitched, &[None, None, None, None]);
        assert_eq!(agreed, stitched);
    }

    /// A 4x4 BC1 DDS header and one block (terrain_surface.rs tests' synthetic texture).
    fn synthetic_dds() -> Vec<u8> {
        let mut dds = vec![0u8; 136];
        dds[..4].copy_from_slice(b"DDS ");
        for (at, value) in [(4, 124u32), (8, 0x1007), (12, 4), (16, 4), (28, 1), (76, 32), (80, 4), (108, 0x1000)] { dds[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
        dds[84..88].copy_from_slice(b"DXT1");
        dds
    }

    /// The shader's reconstruction (nif_surface_bindings.wesl `terrain_triangle`,
    /// `detail_attributes`, `detail_opacity`) from the packed words: the corner records of
    /// the square's triangle and their barycentric weights.
    fn shader_mix(layout: crate::terrain_surface::HeightLayout, data: &[u8], entry: usize, q: u8, square: (usize, usize), f: Vec2, overlays: usize) -> (Vec3, Vec3, Vec3, Vec<f32>) {
        use nvf_assets::nif_surface_blend::{detail_snorm, detail_unorm, detail_vertex_word, DETAIL_VERTEX_WORDS};
        let half = QUAD_SIDE - 1;
        let local = (square.0 - half * (q as usize % 2), square.1 - half * (q as usize / 2));
        let sw = local.1 * QUAD_SIDE + local.0;
        let (vertices, weights) = if f.y > f.x {
            ([sw, sw + QUAD_SIDE + 1, sw + QUAD_SIDE], [1.0 - f.y, f.x, f.y - f.x])
        } else {
            ([sw, sw + 1, sw + QUAD_SIDE + 1], [1.0 - f.x, f.x - f.y, f.y])
        };
        let (mut tint, mut normal, mut tangent, mut opacity) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, vec![0.0; overlays]);
        for (v, w) in vertices.into_iter().zip(weights) {
            let words: Vec<u32> = (0..DETAIL_VERTEX_WORDS).map(|j| crate::terrain_surface::detail_word(layout, data, detail_vertex_word(entry, v) + j)).collect();
            tint += w * Vec3::new(detail_unorm(&words, 0), detail_unorm(&words, 1), detail_unorm(&words, 2));
            normal += w * Vec3::new(detail_snorm(&words, 3), detail_snorm(&words, 4), detail_snorm(&words, 5));
            tangent += w * Vec3::new(detail_snorm(&words, 6), detail_snorm(&words, 7), detail_snorm(&words, 8));
            for (k, o) in opacity.iter_mut().enumerate() { *o += w * detail_unorm(&words, 9 + k); }
        }
        (tint, normal, tangent, opacity)
    }

    /// Barycentric interpolation over the actual mesh triangle containing `p` (cell-local).
    fn mesh_mix(mesh: &Mesh, p: Vec2) -> Option<([u32; 3], [f32; 3])> {
        let Some(VertexAttributeValues::Float32x3(pos)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        triangles(mesh).into_iter().find_map(|t| {
            let [a, b, c] = t.map(|i| Vec2::new(pos[i as usize][0], pos[i as usize][1]));
            let d = (b - a).perp_dot(c - a);
            let wb = (p - a).perp_dot(c - a) / d;
            let wc = (b - a).perp_dot(p - a) / d;
            let wa = 1.0 - wb - wc;
            (wa >= -1e-5 && wb >= -1e-5 && wc >= -1e-5).then_some((t, [wa, wb, wc]))
        })
    }

    /// One quadrant's inputs at a fragment for the detail mirrors below: raw texels (linear
    /// rgb, alpha), the interpolated opacities, the textures' global and local height
    /// references, the vertex tint and the base material's colour. Synthetic values only.
    /// A folded overlay's raw texel, opacity and (global, local) height references.
    type FoldedInput = ([f32; 4], f32, ([f32; 3], [f32; 3]));

    struct DetailCase {
        base: Option<[f32; 4]>,
        base_reference: ([f32; 3], [f32; 3]),
        folded: Vec<FoldedInput>,
        overflow: Vec<([f32; 4], f32)>,
        tint: [f32; 3],
        base_rgb: [f32; 3],
    }

    fn mul3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
    }

    fn rgb(t: [f32; 4]) -> [f32; 3] {
        [t[0], t[1], t[2]]
    }

    /// The separately drawn overflow layers over the base draw's colour: each mixed in by
    /// saturate(opacity), white-tinted (graphics-enhanced.md §3.14: the
    /// detail's albedo approximation of their lit blend, the same for both mirrors).
    fn overflow_mix(mut colour: [f32; 3], c: &DetailCase, from: usize) -> [f32; 3] {
        for (texel, o) in &c.overflow[from..] {
            let share = o.clamp(0.0, 1.0);
            let layer = mul3(rgb(*texel), c.tint);
            for (x, l) in colour.iter_mut().zip(layer) {
                *x = *x * (1.0 - share) + l * share;
            }
        }
        colour
    }

    /// CPU mirror of nif_surface_bindings.wesl `mesh_terrain_detail`'s colour, branch for
    /// branch, driven by the quadrant's table words (nvf_assets `DetailQuadrant::words`).
    fn detail_mirror(w: &[u32], c: &DetailCase) -> [f32; 3] {
        let total = (((w[0] >> 12) & 15) as usize).min(12);
        let folded = (((w[0] >> 8) & 15) as usize).min(total);
        let (height_blend, anti) = (w[0] & 16 != 0, w[0] & 32 != 0);
        let weighted = height_blend || anti;
        let tinted = mul3(c.tint, c.base_rgb);
        let overlay = |k: usize| -> ([f32; 4], f32, bool) {
            if k < folded { (c.folded[k].0, c.folded[k].1, true) } else { (c.overflow[k - folded].0, c.overflow[k - folded].1, false) }
        };
        let mut colour = tinted;
        if !weighted {
            if w[0] & 4 != 0 {
                colour = mul3(colour, rgb(c.base.unwrap()));
            }
        } else {
            let n = folded.min(6);
            let mut raw = [[0.0f32; 4]; 7];
            raw[0] = [1.0; 4];
            let mut wt = [0.0f32; 7];
            if anti {
                let mut remaining = 1.0f32;
                for (k, l) in c.folded.iter().enumerate().take(n).rev() {
                    if remaining == 0.0 {
                        break;
                    }
                    let o = l.1.clamp(0.0, 1.0);
                    if o == 0.0 {
                        continue;
                    }
                    raw[k + 1] = l.0;
                    wt[k + 1] = o * remaining;
                    remaining *= 1.0 - o;
                }
                wt[0] = remaining;
            } else {
                // #2661 review: an overlay at opacity 0 is not read (its raw texel stays 0).
                let mut paint = [0.0f32; 6];
                for (k, l) in c.folded.iter().enumerate().take(n) {
                    let o = l.1.clamp(0.0, 1.0);
                    if o == 0.0 {
                        continue;
                    }
                    raw[k + 1] = l.0;
                    paint[k] = o;
                }
                wt = ordered_shares(paint, n);
            }
            if w[0] & 4 != 0 && (!anti || wt[0] != 0.0) {
                raw[0] = c.base.unwrap();
            }
            let mut f = wt;
            if height_blend {
                let (depth, gain) = (f32::from_bits(w[29]), f32::from_bits(w[30]));
                let local = w[0] & 64 != 0 && !anti;
                let pick = |r: ([f32; 3], [f32; 3])| if local { r.1 } else { r.0 };
                let mut h = [0.0f32; 7];
                if wt[0] != 0.0 && w[0] & 4 != 0 {
                    h[0] = terrain_height(rgb(raw[0]), pick(c.base_reference), gain);
                }
                for (k, l) in c.folded.iter().enumerate().take(n) {
                    if wt[k + 1] != 0.0 {
                        h[k + 1] = terrain_height(rgb(raw[k + 1]), pick(l.2), gain);
                    }
                }
                f = height_weights(wt, h, depth);
            }
            colour = [0.0; 3];
            for (fi, r) in f.iter().zip(&raw).take(n + 1) {
                if *fi != 0.0 {
                    for (x, v) in colour.iter_mut().zip(mul3(rgb(*r), tinted)) {
                        *x += fi * v;
                    }
                }
            }
        }
        for k in if weighted { folded } else { 0 }..total {
            // #2661 review: an opacity of exactly 0 skips the overlay.
            let (texel, o, is_folded) = overlay(k);
            let share = o.clamp(0.0, 1.0);
            if share == 0.0 {
                continue;
            }
            let layer = mul3(mul3(rgb(texel), c.tint), if is_folded { c.base_rgb } else { [1.0; 3] });
            for (x, l) in colour.iter_mut().zip(layer) {
                *x = *x * (1.0 - share) + l * share;
            }
        }
        colour
    }

    /// The near draw's colour as this module's mirrors of terrain.wesl state it: the
    /// ordinary mix chain, the height-blended path (`ordered_shares`, heights against the
    /// chosen reference, `height_weights`) or the anti-tiled walk (`antitiled_walk`, the
    /// global reference always), then the overflow layers ([`overflow_mix`]).
    fn near_mirror(c: &DetailCase, height: Option<(f32, f32, bool)>, anti: bool) -> [f32; 3] {
        let n = c.folded.len();
        let tinted = mul3(c.tint, c.base_rgb);
        let base = c.base.unwrap_or([1.0; 4]);
        let base_colour = mul3(tinted, rgb(base));
        let layer = |l: &FoldedInput| mul3(rgb(l.0), tinted);
        let colour = match (height, anti) {
            (None, false) => {
                let mut colour = base_colour;
                for l in &c.folded {
                    let share = l.1.clamp(0.0, 1.0);
                    for (x, v) in colour.iter_mut().zip(layer(l)) {
                        *x = *x * (1.0 - share) + v * share;
                    }
                }
                colour
            }
            _ => {
                let w = if anti {
                    let opacity: [f32; 6] = std::array::from_fn(|k| c.folded.get(k).map_or(0.0, |l| l.1));
                    antitiled_walk(opacity, n).0
                } else {
                    let paint: [f32; 6] = std::array::from_fn(|k| c.folded.get(k).map_or(0.0, |l| l.1.clamp(0.0, 1.0)));
                    ordered_shares(paint, n)
                };
                let f = match height {
                    None => w,
                    Some((depth, gain, local)) => {
                        let pick = |r: ([f32; 3], [f32; 3])| if local && !anti { r.1 } else { r.0 };
                        let mut h = [0.0f32; 7];
                        if w[0] > 0.0 && c.base.is_some() {
                            h[0] = terrain_height(rgb(base), pick(c.base_reference), gain);
                        }
                        for (k, l) in c.folded.iter().enumerate() {
                            if w[k + 1] > 0.0 {
                                h[k + 1] = terrain_height(rgb(l.0), pick(l.2), gain);
                            }
                        }
                        height_weights(w, h, depth)
                    }
                };
                let mut colour = base_colour.map(|x| x * f[0]);
                for (fk, l) in f[1..].iter().zip(&c.folded) {
                    for (x, v) in colour.iter_mut().zip(layer(l)) {
                        *x += fk * v;
                    }
                }
                colour
            }
        };
        overflow_mix(colour, c, 0)
    }

    /// [design] #2661 with #2550 and #2551: the mesh terrain blend's detail composes the
    /// landscape's colour as the near draw does, with neither switch, either or both, and
    /// both height references: the detail's mirror ([`detail_mirror`], driven by the table
    /// words the publication packs from `DetailFeatures`) against this module's mirrors of
    /// terrain.wesl ([`near_mirror`]). The shader's lines are kept to the mirror by
    /// mesh_blend_shader_tests.rs. Synthetic texels, opacities and references only. The
    /// texels' alpha has no part in either (#3789).
    #[test]
    fn the_mesh_blend_detail_composes_as_the_near_draw_with_and_without_the_switches() {
        use nvf_assets::nif_surface_blend::{DetailFeatures, DetailQuadrant};
        let mut seed = 0x2661u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let rgb3 = |next: &mut dyn FnMut() -> f32| [next(), next(), next()];
        let share = |next: &mut dyn FnMut() -> f32| match (next() * 5.0) as u32 { 0 => 0.0, 1 => 1.0, 2 => 1e-4, _ => next() };
        let texel = |next: &mut dyn FnMut() -> f32| [next(), next(), next(), match (next() * 4.0) as u32 { 0 => 0.0, 1 => 1.0, _ => next() }];
        let mut checked = [0usize; 4];
        for case in 0..800 {
            let n = case % (FOLDED_LAYERS + 1);
            let m = (case / 7) % 3;
            let c = DetailCase {
                base: (case % 5 != 0).then(|| { let t = texel(&mut next); [t[0], t[1], t[2], 1.0] }),
                base_reference: (rgb3(&mut next), rgb3(&mut next)),
                folded: (0..n).map(|_| (texel(&mut next), share(&mut next), (rgb3(&mut next), rgb3(&mut next)))).collect(),
                overflow: (0..m).map(|_| (texel(&mut next), share(&mut next))).collect(),
                tint: rgb3(&mut next),
                base_rgb: rgb3(&mut next),
            };
            for (switches, (height, anti)) in [(None, false), (Some((DEPTH, 8.0, false)), false), (Some((0.05, 4.0, true)), false), (None, true), (Some((DEPTH, 8.0, true)), true)].into_iter().enumerate().map(|(i, s)| (i.min(3), s)) {
                let features = DetailFeatures {
                    height_blend: height.map(|(depth, gain, local)| Vec4::new(depth, gain, if local { 1.0 } else { 0.0 }, 0.0)),
                    anti_tiling: anti,
                    overflow_anti_tiling: if anti { u32::MAX } else { 0 },
                    repeat: if anti { 256.0 } else { 0.0 },
                };
                let quadrant = DetailQuadrant {
                    base_diffuse: c.base.map(|_| 0), overlays: vec![(1, None, false); n + m], folded: n, features,
                    base_rgb: Vec3::from_array(c.base_rgb), tile: 256.0, ..default()
                };
                let words = quadrant.words();
                let detail = detail_mirror(&words, &c);
                // Height blending needs folded overlays (the words drop it without them).
                let near = near_mirror(&c, height.filter(|_| n > 0), anti);
                for (d, e) in detail.iter().zip(near) {
                    assert!((d - e).abs() < 2e-5, "case {case} switches {switches}: detail {detail:?} near {near:?}");
                }
                // #3789: whatever the texels' alpha.
                let clear = DetailCase {
                    folded: c.folded.iter().map(|l| ([l.0[0], l.0[1], l.0[2], 0.0], l.1, l.2)).collect(),
                    overflow: c.overflow.iter().map(|l| ([l.0[0], l.0[1], l.0[2], 0.0], l.1)).collect(),
                    ..c
                };
                assert_eq!((detail_mirror(&words, &clear), near_mirror(&clear, height.filter(|_| n > 0), anti)), (detail, near), "case {case}");
                checked[switches] += 1;
            }
        }
        assert!(checked.iter().all(|&k| k >= 800), "{checked:?}");
        // The anti-tiled path reads the global reference even with a local source: a
        // texel equal to its global reference but not its local one has no height there.
        let c = DetailCase {
            base: Some([0.5, 0.5, 0.5, 1.0]), base_reference: ([0.5; 3], [0.9; 3]),
            folded: vec![([0.9, 0.9, 0.9, 1.0], 0.5, ([0.9; 3], [0.1; 3]))], overflow: vec![], tint: [1.0; 3], base_rgb: [1.0; 3],
        };
        let words = |anti: bool| DetailQuadrant {
            base_diffuse: Some(0), overlays: vec![(1, None, false)], folded: 1, base_rgb: Vec3::ONE, tile: 256.0,
            features: DetailFeatures { height_blend: Some(Vec4::new(DEPTH, 8.0, 1.0, 0.0)), anti_tiling: anti, overflow_anti_tiling: 0, repeat: 256.0 }, ..default()
        }.words();
        let even = [0.7; 3];
        assert_ne!(detail_mirror(&words(false), &c), even, "local: the layer stands out against its local reference");
        let anti = detail_mirror(&words(true), &c);
        assert!(anti.iter().all(|x| (x - 0.7).abs() < 1e-6), "anti-tiled, global: both flat, an even mix ({anti:?})");
    }

    /// [design] #2661 with #2550/#2551: the detail takes the switches from the very
    /// materials drawn (terrain_surface.rs `ResolvedDetail::from_materials`): a folded base's
    /// key and uniform, a single base's and each overflow layer's NifSurface key, and one
    /// shared texture repeat for every anti-tiled read.
    #[test]
    fn the_detail_reads_the_switches_from_the_materials_drawn() {
        use crate::terrain_surface::ResolvedDetail;
        use nvf_assets::nif_surface_blend::DetailFeatures;
        let image = Handle::<Image>::default();
        let base = surface_material(Some(image.clone()), None);
        let layer = |repeat: f32, on: bool| terrain_nif_material(StandardMaterial { alpha_mode: AlphaMode::Blend, depth_bias: sort_first(4.0), ..surface_material(Some(image.clone()), None) }, repeat, on);
        let folded = |height_blend: bool, anti_tiling: bool| TerrainLayers { count: 1, diffuse0: Some(image.clone()), height_blend, anti_tiling, texture_repeat: 256.0, tile: 256.0, ..default() };
        let off = ResolvedDetail::from_materials(&base, None, Some(&folded(false, false)), &[&layer(256.0, false)], 2).unwrap();
        assert_eq!(off.features, DetailFeatures::default(), "neither switch");
        let on = folded(true, true);
        let both = ResolvedDetail::from_materials(&base, None, Some(&on), &[&layer(256.0, true)], 2).unwrap();
        assert_eq!(both.features, DetailFeatures { height_blend: Some(TerrainLayersUniform::from(&on).height), anti_tiling: true, overflow_anti_tiling: 0b10, repeat: 256.0 });
        assert_eq!(both.features.height_blend, Some(height_blend_params().uniform()), "the start-up parameters the near draw's uniform carries");
        let height_only = ResolvedDetail::from_materials(&base, None, Some(&folded(true, false)), &[&layer(256.0, false)], 2).unwrap();
        assert_eq!((height_only.features.anti_tiling, height_only.features.overflow_anti_tiling, height_only.features.repeat), (false, 0, 0.0));
        assert!(height_only.features.height_blend.is_some());
        // A single base: anti-tiling from its own key; height blending never.
        let single = terrain_nif_material(base.clone(), 256.0, true);
        let r = ResolvedDetail::from_materials(&single.base, Some(&single.extension), None, &[&layer(256.0, true)], 1).unwrap();
        assert_eq!(r.features, DetailFeatures { height_blend: None, anti_tiling: true, overflow_anti_tiling: 0b1, repeat: 256.0 });
        // Anti-tiled reads at different repeats cannot share the detail's one footprint.
        assert_eq!(ResolvedDetail::from_materials(&base, None, Some(&on), &[&layer(300.0, true)], 2).err(), Some("anti-tiling-repeat"));
        // A repeat that cannot place the reads keeps the plain reads, as the near draw does.
        let plain = ResolvedDetail::from_materials(&single.base, Some(&terrain_nif_material(base.clone(), 0.0, true).extension), None, &[], 0).unwrap();
        assert_eq!(plain.features, DetailFeatures::default());
    }

    /// [design] #2661 with #2550/#2551: the settings rows switch the detail and the colour
    /// cache while the game runs. The rows flip the source materials in place
    /// (`sync_height_blend`, `sync_anti_tiling`); their Modified events (written here as the
    /// asset system writes them for an in-place edit) make terrain_surface.rs
    /// `refresh_captures` read the detail's switches again and remake the bake copies, a
    /// folded copy with both pipeline switches beside `surface_bake`, a single-texture copy
    /// of an anti-tiled layer reading anti-tiled; and back.
    #[test]
    fn the_switches_reach_the_detail_and_the_bake_copies_while_the_game_runs() {
        use bevy::ecs::system::RunSystemOnce;
        use crate::graphics::{Graphics, Preset};
        use crate::terrain_surface::{CaptureDraw, CapturePath, CaptureSource, DetailBase, DetailCapture, SurfaceCaptureKey, SurfaceCaptureMaterial, SurfaceCell};
        let mut app = App::new();
        app.insert_resource(Graphics::preset(Preset::Vanilla)).insert_resource(TerrainSettings { tile: 256.0 })
            .init_resource::<Assets<Image>>().init_resource::<Assets<NifMaterial>>().init_resource::<Assets<TerrainMaterial>>()
            .init_resource::<Messages<AssetEvent<NifMaterial>>>().init_resource::<Messages<AssetEvent<TerrainMaterial>>>()
            .add_systems(Update, (sync_height_blend, sync_anti_tiling));
        let (diffuse, layer_diffuse) = { let mut i = app.world_mut().resource_mut::<Assets<Image>>(); (i.add(Image::default()), i.add(Image::default())) };
        let folded_material = TerrainMaterial { base: surface_material(Some(diffuse.clone()), None), extension: TerrainLayers { count: 1, diffuse0: Some(diffuse.clone()), texture_repeat: 256.0, tile: 256.0, ..default() } };
        let folded = app.world_mut().resource_mut::<Assets<TerrainMaterial>>().add(folded_material.clone());
        let layer_material = terrain_nif_material(StandardMaterial { alpha_mode: AlphaMode::Blend, ..surface_material(Some(layer_diffuse.clone()), None) }, 256.0, false);
        let layer = app.world_mut().resource_mut::<Assets<NifMaterial>>().add(layer_material.clone());
        let n = nvf_assets::nif_surface_blend::QUAD_VERTICES;
        let parts = DetailParts {
            base: DetailBase::Folded(folded.clone()), cell_local: true, opacity: vec![vec![0.5; n]; 2], overflow: vec![layer.clone()],
            vertices: Some(DetailVertices { tint: vec![[1.0; 3]; n], normal: vec![[0.0, 0.0, 1.0]; n], tangent: vec![[1.0, 0.0, 0.0]; n], sign: TANGENT_SIGN }),
        };
        let capture = parts.capture(app.world().resource::<Assets<TerrainMaterial>>(), app.world().resource::<Assets<NifMaterial>>(), 256.0);
        let mut detail: [DetailCapture; 4] = default();
        detail[0] = capture;
        let mut cell = SurfaceCell {
            world: 0, grid: (0, 0), heights: vec![0.0; SIDE * SIDE], quadrants: vec![], paths: [CapturePath::HeightOnly("not-captured"); 4], content_revision: 0,
            sources: vec![CaptureSource::Folded(folded.clone()), CaptureSource::Single(layer.clone(), true)], dependencies: default(), detail,
        };
        let mesh = || Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        cell.capture(0, vec![(mesh(), CaptureDraw::Folded(Box::new(folded_material))), (mesh(), CaptureDraw::Single(SurfaceCaptureMaterial::from_source(&layer_material, true)))], CapturePath::Folded { layers: 1 });
        let entity = app.world_mut().spawn(cell).id();
        let state = |app: &App| {
            let cell = app.world().get::<SurfaceCell>(entity).unwrap();
            let DetailCapture::Layers(d) = &cell.detail[0] else { panic!("the detail is kept") };
            let features = d.resolved.as_ref().unwrap().features;
            let CaptureDraw::Folded(copy) = &cell.quadrants[0].1 else { panic!("the folded copy first") };
            let CaptureDraw::Single(single) = &cell.quadrants[1].1 else { panic!("then the layer's") };
            (features, TerrainLayersKey::from(&copy.extension), SurfaceCaptureKey::from(single) == SurfaceCaptureKey::from(&SurfaceCaptureMaterial::from_standard(&layer_material.base, true)), single.values.anti_tiling.x)
        };
        let switch = |app: &mut App, on: bool| {
            { let mut g = app.world_mut().resource_mut::<Graphics>(); g.terrain_height_blend = on; g.terrain_anti_tiling = on; }
            app.update();
            app.world_mut().resource_mut::<Messages<AssetEvent<TerrainMaterial>>>().write(AssetEvent::Modified { id: folded.id() });
            app.world_mut().resource_mut::<Messages<AssetEvent<NifMaterial>>>().write(AssetEvent::Modified { id: layer.id() });
            app.world_mut().run_system_once(crate::terrain_surface::refresh_captures).unwrap();
        };
        let (features, key, plain_layer, repeat) = state(&app);
        assert_eq!((features, key, plain_layer, repeat), (default(), TerrainLayersKey { height_blend: false, anti_tiling: false, surface_bake: true, parallax: false }, true, 0.0), "both off at the start");
        switch(&mut app, true);
        let (features, key, plain_layer, repeat) = state(&app);
        assert_eq!(features, nvf_assets::nif_surface_blend::DetailFeatures { height_blend: Some(height_blend_params().uniform()), anti_tiling: true, overflow_anti_tiling: 0b10, repeat: 256.0 });
        assert_eq!(key, TerrainLayersKey { height_blend: true, anti_tiling: true, surface_bake: true, parallax: false }, "the folded copy bakes with the near draw's pipeline switches");
        assert!(!plain_layer && repeat == 256.0, "the layer's copy reads anti-tiled at the near draw's repeat");
        switch(&mut app, false);
        let (features, key, plain_layer, repeat) = state(&app);
        assert_eq!((features, key, plain_layer, repeat), (default(), TerrainLayersKey { height_blend: false, anti_tiling: false, surface_bake: true, parallax: false }, true, 0.0), "and back");
    }

    /// [design] Round 10a review, second round (P3): a quadrant captured (blend turned on,
    /// or a cell backfilled) while its overflow layer's material is tinted keeps the
    /// capture with its reason (`overflow-material`), so the publication refuses it, and
    /// reverting the edit (the material refresh) restores its detail.
    #[test]
    fn an_initially_rejected_overflow_capture_recovers_when_the_edit_is_reverted() {
        use bevy::ecs::system::RunSystemOnce;
        use crate::terrain_surface::{CaptureSource, CapturePath, DetailBase, DetailCapture, DetailPalette, SurfaceCell};
        let mut app = App::new();
        app.init_resource::<Assets<Image>>().init_resource::<Assets<NifMaterial>>().init_resource::<Assets<TerrainMaterial>>()
            .init_resource::<Messages<AssetEvent<NifMaterial>>>();
        let (diffuse, layer_diffuse) = { let mut i = app.world_mut().resource_mut::<Assets<Image>>(); (i.add(Image::default()), i.add(Image::default())) };
        let (base, layer) = {
            let mut m = app.world_mut().resource_mut::<Assets<NifMaterial>>();
            let base = m.add(NifMaterial { base: StandardMaterial { base_color_texture: Some(diffuse), ..default() }, extension: default() });
            let layer = m.add(NifMaterial { base: StandardMaterial { base_color_texture: Some(layer_diffuse), base_color: Color::srgb(1.0, 0.5, 0.5), alpha_mode: AlphaMode::Blend, ..default() }, extension: default() });
            (base, layer)
        };
        let n = nvf_assets::nif_surface_blend::QUAD_VERTICES;
        let parts = DetailParts {
            base: DetailBase::Single(base.clone()), cell_local: false, opacity: vec![vec![0.5; n]], overflow: vec![layer.clone()],
            vertices: Some(DetailVertices { tint: vec![[1.0; 3]; n], normal: vec![[0.0, 0.0, 1.0]; n], tangent: vec![[1.0, 0.0, 0.0]; n], sign: TANGENT_SIGN }),
        };
        let capture = parts.capture(app.world().resource::<Assets<TerrainMaterial>>(), app.world().resource::<Assets<NifMaterial>>(), 256.0);
        let DetailCapture::Layers(d) = &capture else { panic!("the capture is kept with its reason") };
        assert_eq!(d.resolved.as_ref().err(), Some(&"overflow-material"));
        let mut detail: [DetailCapture; 4] = default();
        detail[0] = capture;
        let entity = app.world_mut().spawn(SurfaceCell {
            world: 0, grid: (0, 0), heights: vec![0.0; SIDE * SIDE], quadrants: vec![], paths: [CapturePath::Fallback { layers: 1 }; 4], content_revision: 0,
            sources: vec![CaptureSource::Single(base.clone(), false), CaptureSource::Single(layer.clone(), true)], dependencies: default(), detail,
        }).id();
        let admitted = |app: &App| {
            let p = DetailPalette::assemble([app.world().get::<SurfaceCell>(entity).unwrap()], app.world().resource::<Assets<Image>>(), &[]);
            (p.admitted.iter().any(|(at, _)| *at == ((0, 0), 0)), p.refused.iter().find(|(at, _)| *at == ((0, 0), 0)).map(|(_, r)| *r))
        };
        assert_eq!(admitted(&app), (false, Some("overflow-material")), "refused with the capture's reason");
        // The tint reverted under the same handle: the material refresh restores the detail.
        app.world_mut().resource_mut::<Assets<NifMaterial>>().get_mut(&layer).unwrap().base.base_color = Color::WHITE;
        app.world_mut().resource_mut::<Messages<AssetEvent<NifMaterial>>>().write(AssetEvent::Modified { id: layer.id() });
        app.world_mut().run_system_once(crate::terrain_surface::refresh_captures).unwrap();
        assert_eq!(admitted(&app), (true, None), "layer detail once the edit is reverted");
    }

    /// [design] Round 10a: a quadrant's detail, packed and read back as the shader reads it,
    /// equals barycentric interpolation of the meshes actually drawn: the base draw's vertex
    /// colour, normal and tangent, the folded layers' opacities in their folded mesh's
    /// channels and the overflow layers' in their own meshes' vertex alpha. Both triangles,
    /// vertices, diagonals and quadrant edges, a negative cell, a stitched neighbour layer,
    /// six-layer folding and no folding, a quadrant without a base record, the 12-overlay
    /// cap (12 kept, 13 refused).
    #[test]
    fn detail_capture_reconstructs_the_drawn_triangles() {
        use bevy::ecs::system::RunSystemOnce;
        use crate::terrain_surface::{DetailCapture, DetailPalette, SurfaceCell};
        let grid = (-17, 0);
        let heights: Vec<f32> = (0..SIDE * SIDE).map(|i| ((i * 13 + i / SIDE * 7) % 59) as f32 * 2.5 - 40.0).collect();
        let normals: Vec<[i8; 3]> = (0..SIDE * SIDE).map(|i| [((i * 7) % 41) as i8 - 20, ((i * 11) % 37) as i8 - 18, 100]).collect();
        let colors: Vec<[u8; 3]> = (0..SIDE * SIDE).map(|i| [(i * 5 % 256) as u8, (i * 9 % 256) as u8, (255 - i % 256) as u8]).collect();
        let interior = |k: usize, n: usize| -> Vec<(u16, f32)> {
            (0..n).map(|j| {
                let (r, c) = (2 + (k * 3 + j * 5) % 13, 2 + (k * 7 + j * 3) % 13);
                ((r * QUAD_SIDE + c) as u16, 0.05 + ((k * 13 + j * 29) % 19) as f32 / 20.0)
            }).collect()
        };
        let mut layers = Vec::new();
        for (q, count) in [(0u8, 7usize), (1, 13), (2, 12), (3, 2)] {
            if q != 3 { layers.push(Layer { quadrant: q, texture: Some(0xB0 + u32::from(q)), layer: -1, base: true, alpha: vec![] }); }
            for k in 0..count {
                let mut alpha = interior(k, 6);
                // q0's first layer also paints its south edge (the cell edge) and a vertex.
                if q == 0 && k == 0 { alpha.extend([(3u16, 0.9), (0, 1.0)]); }
                layers.push(Layer { quadrant: q, texture: Some(0x100 + u32::from(q) * 0x20 + k as u32), layer: k as i16, base: false, alpha });
            }
        }
        // The south neighbour paints texture 0x99 along its north edge, under our q0.
        let south = vec![Layer { quadrant: 2, texture: Some(0x99), layer: 0, base: false, alpha: (0..6).map(|k| (((QUAD_SIDE - 1) * QUAD_SIDE + k * 2) as u16, 0.3 + 0.1 * k as f32)).collect() }];
        let around = [None, None, Some(south), None];
        let land = Land { heights: Some(heights), normals: Some(normals), colors: Some(colors), layers, ..default() };
        for folds in [true, false] {
            let (mut app, _files) = crate::outfits::tests::asset_fixture();
            app.insert_resource(crate::outfits::tests::empty_world_data())
                .insert_resource(TerrainSettings { tile: 256.0 })
                .init_resource::<TerrainCache>()
                .init_resource::<Assets<TerrainMaterial>>()
                .init_resource::<Assets<crate::terrain_surface::SurfaceCaptureMaterial>>();
            app.world_mut().resource_mut::<nvf_assets::TextureCache>().offer(fnv_vfs::texture_path(DEFAULT_DIFFUSE), synthetic_dds(), 0.0);
            // Every LTEX of the fixture draws the synthetic default texture.
            let ids: Vec<u32> = land.layers.iter().filter_map(|l| l.texture).chain([0x99]).collect();
            app.world_mut().resource_mut::<TerrainCache>().textures.extend(ids.into_iter().map(|id| (id, Some(DEFAULT_DIFFUSE.to_string()))));
            let cell = app.world_mut().spawn_empty().id();
            let (prep_land, prep_around) = (land.clone(), around.clone());
            app.world_mut().run_system_once(move |mut commands: Commands, world: Res<WorldData>, mut terrain: TerrainMaterials, mut models: ModelCtx| {
                let prep = prepare_land(prep_land.clone(), &prep_around, grid, 256.0);
                spawn_terrain_with(&mut commands, cell, &world, prep, &mut TerrainCtx { tm: &mut terrain, assets: &mut models }, folds, true);
            }).unwrap();
            let reference = prepare_land(land.clone(), &around, grid, 256.0);
            let surface = app.world().get::<SurfaceCell>(cell).expect("a capture");
            let images = app.world().resource::<Assets<Image>>();
            let detail = |q: usize| match &surface.detail[q] { DetailCapture::Layers(d) => d.as_ref(), DetailCapture::Colour(r) => panic!("folds={folds} q{q}: {r}") };
            // The cap: 13 overlays keep the colour cache, 12 are composed.
            assert!(matches!(surface.detail[1], DetailCapture::Colour("overlays-over-cap")), "folds={folds}");
            assert_eq!(detail(2).opacity.len(), 12);
            let q0 = quadrant_layers(&reference.layers, 0);
            assert_eq!(q0.len(), 8, "seven own layers and the stitched one");
            assert!(q0.last().is_some_and(|(_, l)| l.texture == Some(0x99)), "the stitched layer is drawn last");
            let palette = DetailPalette::assemble([surface], images, &[]);
            assert_eq!(palette.admitted.len(), 3, "folds={folds}: q0, q2, q3");
            assert_eq!((palette.palette.images.len(), palette.palette.samplers.len()), (1, 1), "one shared texture, one sampler description");
            let slot = (1, 1);
            // #2149/#2661: packed after the stored layout's heights and after the 4 x 4
            // surface's (a wider atlas): the same words, read back alike.
            use crate::terrain_surface::HeightLayout;
            let (stored, fine_layout) = (HeightLayout::STORED, HeightLayout::new(4));
            let [data, fine] = [stored, fine_layout].map(|layout| {
                let mut data = vec![0u8; layout.bytes(true)];
                for ((_, q), quadrant) in &palette.admitted {
                    crate::terrain_surface::encode_detail(layout, &mut data, crate::terrain_surface::detail_entry(slot, *q), quadrant, detail(*q as usize));
                }
                data
            });
            for q in [0u8, 2, 3] {
                let d = detail(q as usize);
                let r = d.resolved.as_ref().unwrap();
                let drawn = quadrant_layers(&reference.layers, q);
                let folded_count = if folds { drawn.len().min(FOLDED_LAYERS) } else { 0 };
                assert_eq!((r.folded, d.opacity.len(), d.cell_local, d.tangent_sign), (folded_count, drawn.len(), folds, TANGENT_SIGN), "folds={folds} q{q}");
                let words: Vec<u32> = (0..nvf_assets::nif_surface_blend::DETAIL_QUADRANT_WORDS).map(|i| crate::terrain_surface::detail_word(stored, &data, nvf_assets::nif_surface_blend::detail_quadrant_word(crate::terrain_surface::detail_entry(slot, q)) + i)).collect();
                let fine_words: Vec<u32> = (0..nvf_assets::nif_surface_blend::DETAIL_QUADRANT_WORDS).map(|i| crate::terrain_surface::detail_word(fine_layout, &fine, nvf_assets::nif_surface_blend::detail_quadrant_word(crate::terrain_surface::detail_entry(slot, q)) + i)).collect();
                assert_eq!(fine_words, words, "folds={folds} q{q}: the table entry at the 4 x 4 surface's width");
                assert_eq!(((words[0] >> 8) & 15, (words[0] >> 12) & 15, words[0] & 2 != 0), (folded_count as u32, drawn.len() as u32, folds), "folds={folds} q{q}: table counts");
                let quad = &reference.quads[q as usize];
                let base = if folds { quad.folded.as_ref().unwrap() } else { quad.base.as_ref().unwrap() };
                let attr = |name, i: u32| -> Vec3 { match base.attribute(name) {
                    Some(VertexAttributeValues::Float32x3(v)) => Vec3::from_array(v[i as usize]),
                    Some(VertexAttributeValues::Float32x4(v)) => Vec3::new(v[i as usize][0], v[i as usize][1], v[i as usize][2]),
                    _ => panic!(),
                }};
                // The reference opacity of overlay k at vertex i: a folded channel of the base
                // draw's mesh, or the overflow layer mesh's vertex alpha.
                let opacity = |k: usize, i: u32| -> f32 {
                    let i = i as usize;
                    if k < folded_count {
                        let f32x2 = |a| match base.attribute(a) { Some(VertexAttributeValues::Float32x2(v)) => v[i], _ => panic!() };
                        let Some(VertexAttributeValues::Float32x4(col)) = base.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!() };
                        let Some(VertexAttributeValues::Float32x4(tan)) = base.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
                        [col[i][3], f32x2(Mesh::ATTRIBUTE_UV_1)[0], f32x2(Mesh::ATTRIBUTE_UV_1)[1], tan[i][3].abs() - 1.0, f32x2(Mesh::ATTRIBUTE_UV_0)[0], f32x2(Mesh::ATTRIBUTE_UV_0)[1]][k]
                    } else {
                        let Some(VertexAttributeValues::Float32x4(col)) = quad.layers[&drawn[k].0].attribute(Mesh::ATTRIBUTE_COLOR) else { panic!() };
                        col[i][3]
                    }
                };
                let half = QUAD_SIDE - 1;
                let (qx, qy) = (half * (q as usize % 2), half * (q as usize / 2));
                for local in [(0usize, 0usize), (15, 15), (7, 3), (0, 15), (15, 0), (4, 11)] {
                    for f in [Vec2::new(0.25, 0.75), Vec2::new(0.75, 0.25), Vec2::splat(0.5), Vec2::ZERO, Vec2::new(0.999, 0.0), Vec2::new(0.0, 0.999), Vec2::new(0.6, 0.6)] {
                        let square = (qx + local.0, qy + local.1);
                        let p = (Vec2::new(square.0 as f32, square.1 as f32) + f) * SPACING;
                        let (corners, weights) = mesh_mix(base, p).expect("inside a drawn triangle");
                        let expect = |name| corners.iter().zip(weights).map(|(&i, w)| attr(name, i) * w).sum::<Vec3>();
                        let (tint, normal, tangent, opacities) = shader_mix(stored, &data, crate::terrain_surface::detail_entry(slot, q), q, square, f, d.opacity.len());
                        assert_eq!(shader_mix(fine_layout, &fine, crate::terrain_surface::detail_entry(slot, q), q, square, f, d.opacity.len()), (tint, normal, tangent, opacities.clone()), "folds={folds} q{q}: the records at the 4 x 4 surface's width");
                        let close = |a: Vec3, b: Vec3| (a - b).abs().max_element() < 2e-4;
                        assert!(close(tint, expect(Mesh::ATTRIBUTE_COLOR)), "folds={folds} q{q} {square:?} {f:?}: tint {tint:?}");
                        assert!(close(normal, expect(Mesh::ATTRIBUTE_NORMAL)), "folds={folds} q{q} {square:?} {f:?}: normal");
                        assert!(close(tangent, expect(Mesh::ATTRIBUTE_TANGENT)), "folds={folds} q{q} {square:?} {f:?}: tangent");
                        for (k, o) in opacities.iter().enumerate() {
                            let want: f32 = corners.iter().zip(weights).map(|(&i, w)| opacity(k, i) * w).sum();
                            assert!((o - want).abs() < 2e-4, "folds={folds} q{q} {square:?} {f:?}: overlay {k} {o} != {want}");
                        }
                    }
                }
            }
            // Interpolated normals vary across a triangle (the fixture's LAND normals differ
            // per vertex), so a tangent recomputed from the interpolated normal would not be
            // the interpolated tangent the shader reads.
            let d = detail(0);
            assert!(d.normal[0] != d.normal[1] && d.tangent[0] != d.tangent[1]);
        }
    }

    #[test]
    fn quadrants_across_each_side() {
        assert_eq!(across(0, EAST), (None, 1));
        assert_eq!(across(1, EAST), (Some(EAST), 0));
        assert_eq!(across(0, WEST), (Some(WEST), 1));
        assert_eq!(across(2, SOUTH), (None, 0));
        assert_eq!(across(0, SOUTH), (Some(SOUTH), 2));
        assert_eq!(across(3, NORTH), (Some(NORTH), 1));
        assert_eq!(across(1, NORTH), (None, 3));
        // A side's positions meet the opposite side's of the quadrant across.
        assert_eq!(edge_position(NORTH, 4), L * QUAD_SIDE + 4);
        assert_eq!(edge_position(SOUTH, 4), 4);
        assert_eq!(edge_position(EAST, 4), 4 * QUAD_SIDE + L);
        assert_eq!(edge_position(WEST, 4), 4 * QUAD_SIDE);
    }
    #[test]
    fn bc5_terrain_base_blended_and_all_folded_slots_use_normal_role() {
        use bevy::ecs::system::SystemState;
        let (_inputs, mut world) = bc5_fixture::inputs();
        world.insert_resource(TerrainSettings { tile: 256.0 });
        world.init_resource::<TerrainCache>();
        world.init_resource::<Assets<TerrainMaterial>>();
        let mut state = SystemState::<(ModelCtx, TerrainMaterials)>::new(&mut world);
        let (mut assets, mut tm) = state.get_mut(&mut world).unwrap();
        for (normal, size) in [("signed.dds", UVec2::splat(4)), ("partial.dds", UVec2::new(3, 5)), ("unsigned.dds", UVec2::splat(4))] {
            // Independent fresh material ownership for each normal; one texture cache.
            *tm.cache = TerrainCache::default();
            tm.cache.normals.insert("old.dds".into(), normal.into());
            let linear = assets.textures.get(normal, false, &assets.data, &mut assets.images, None).unwrap();
            let mut ctx = TerrainCtx { tm: &mut tm, assets: &mut assets };
            let base = ctx.base_material(Some("old.dds".into()));
            let blended = ctx.layer_material("old.dds".into(), 1).unwrap();
            let layers = vec!["old.dds".to_string(); FOLDED_LAYERS];
            let folded = ctx.folded_material(Some("old.dds".into()), &layers, 256.0).unwrap();
            let material = ctx.assets.materials.get(&base).unwrap();
            let normal_h = material.base.normal_map_texture.as_ref().unwrap().clone();
            bc5_fixture::normal(&ctx.assets.images, &normal_h, size, normal == "unsigned.dds");
            assert_ne!(normal_h, linear);
            assert!(material.base.flip_normal_map_y);
            assert_eq!(material.base.reflectance, 0.2);
            let material = ctx.assets.materials.get(&blended).unwrap();
            assert_eq!(material.base.normal_map_texture, Some(normal_h.clone()));
            assert_eq!(material.base.alpha_mode, AlphaMode::Blend);
            let material = ctx.tm.folded.get(&folded).unwrap();
            assert_eq!(material.base.normal_map_texture, Some(normal_h.clone()));
            let ext = &material.extension;
            assert_eq!(ext.count, FOLDED_LAYERS as u32);
            assert_eq!(ext.two_comp_normals, if normal == "unsigned.dds" { 0b11_1111 } else { 0 });
            for slot in [&ext.normal0, &ext.normal1, &ext.normal2, &ext.normal3, &ext.normal4, &ext.normal5] {
                assert_eq!(slot.as_ref(), Some(&normal_h));
            }
            assert_eq!(ctx.base_material(Some("old.dds".into())), base);
            assert_eq!(ctx.layer_material("old.dds".into(), 1), Some(blended));
            assert_eq!(ctx.folded_material(Some("old.dds".into()), &layers, 256.0), Some(folded));
        }
        let mut ctx = TerrainCtx { tm: &mut tm, assets: &mut assets };
        ctx.tm.cache.normals.insert("old.dds".into(), "old.dds".into());
        let old = ctx.surface(Some("old.dds"));
        assert!(old.normal_map_texture.is_some());
        let image = ctx.assets.images.get(old.normal_map_texture.as_ref().unwrap()).unwrap();
        assert_eq!(image.texture_descriptor.format, bevy::render::render_resource::TextureFormat::Bc3RgbaUnorm);
        assert_eq!(image.data.as_deref(), Some([255u8; 16].as_slice()));
        assert_eq!(old.perceptual_roughness, 0.95);
        ctx.tm.cache.normals.insert("old.dds".into(), "missing.dds".into());
        let missing = ctx.surface(Some("old.dds"));
        assert!(missing.normal_map_texture.is_none());
        assert!(missing.base_color_texture.is_some());
        assert!(ctx.surface(None).normal_map_texture.is_none());
    }

    #[test]
    fn bc5_folded_normals_are_admitted_independently_of_the_base_normal() {
        use bevy::ecs::system::SystemState;
        let (_inputs, mut world) = bc5_fixture::inputs();
        world.insert_resource(TerrainSettings { tile: 256.0 });
        world.init_resource::<TerrainCache>();
        world.init_resource::<Assets<TerrainMaterial>>();
        let mut state = SystemState::<(ModelCtx, TerrainMaterials)>::new(&mut world);
        let (mut assets, mut tm) = state.get_mut(&mut world).unwrap();
        let layers: Vec<String> = ["old.dds", "OLD.dds", "Old.dds", "oLd.dds", "olD.dds", "OLD.DDS"].into_iter().map(str::to_string).collect();
        let normals = ["signed.dds", "partial.dds", "unsigned.dds", "signed.dds", "partial.dds", "unsigned.dds"];
        for (layer, normal) in layers.iter().zip(normals) { tm.cache.normals.insert(layer.clone(), normal.into()); }
        let mut ctx = TerrainCtx { tm: &mut tm, assets: &mut assets };
        for count in [1, FOLDED_LAYERS] {
            let h = ctx.folded_material(None, &layers[..count], 256.0).unwrap();
            let material = ctx.tm.folded.get(&h).unwrap();
            assert!(material.base.normal_map_texture.is_none(), "base normal cannot stand in for a folded slot");
            let ext = &material.extension;
            assert_eq!(ext.count, count as u32);
            let slots = [&ext.normal0, &ext.normal1, &ext.normal2, &ext.normal3, &ext.normal4, &ext.normal5];
            for (i, slot) in slots.into_iter().enumerate() {
                if i < count {
                    bc5_fixture::normal(&ctx.assets.images, slot.as_ref().unwrap(), if i % 3 == 1 { UVec2::new(3, 5) } else { UVec2::splat(4) }, i % 3 == 2);
                    if i >= 3 { assert_eq!(slot, slots[i - 3]); }
                } else { assert!(slot.is_none()); }
            }
            let expected = if count == FOLDED_LAYERS { 0b10_0100 } else { 0 };
            assert_eq!(ext.two_comp_normals, expected);
            assert_eq!(TerrainLayersUniform::from(ext).counts.y >> TWO_COMP_NORMAL_BITS_SHIFT, expected);
            assert_eq!(ctx.folded_material(None, &layers[..count], 256.0), Some(h));
        }
        // The renderer removes RENDER_WORLD-only images from the main store.
        // A newly assembled terrain material must read the stored source format.
        let normal = ctx.normal("unsigned.dds").unwrap();
        ctx.assets.images.remove(normal.id()).unwrap();
        let new = ctx.folded_material(None, &layers[2..3], 256.0).unwrap();
        let ext = &ctx.tm.folded.get(&new).unwrap().extension;
        assert_eq!(ext.normal0, Some(normal));
        assert_eq!(ext.two_comp_normals, 1);
    }

    /// The LTEX a cell's read-ahead decodes are those its quadrants draw: per
    /// quadrant the last base layer (`quadrant_draws`), the default ground where a quadrant
    /// has none or its base names no LTEX, and every painted layer; each once. An earlier
    /// base layer overridden in its quadrant is not drawn and not listed.
    #[test]
    fn a_cells_read_ahead_lists_the_textures_its_quadrants_draw() {
        let layer = |quadrant: u8, texture: Option<u32>, base: bool, layer: i16| Layer { quadrant, texture, layer, base, alpha: Vec::new() };
        let layers = vec![
            layer(0, Some(0x10), true, 0),
            layer(0, Some(0x11), true, 0),
            layer(0, Some(0x20), false, 1),
            layer(0, Some(0x21), false, 0),
            layer(1, Some(0x11), true, 0),
            layer(1, Some(0x20), false, 0),
            layer(2, None, true, 0),
            layer(3, Some(0x30), false, 0),
        ];
        // Quadrant 0's later base 0x11 wins over 0x10; its layers by their order (0x21 first);
        // quadrant 2's base names none and quadrant 3 has none: the default ground, once.
        assert_eq!(drawn_texture_ids(&layers), vec![Some(0x11), Some(0x21), Some(0x20), None, Some(0x30)]);
        assert_eq!(drawn_texture_ids(&[]), vec![None], "no layers: every quadrant draws the default ground");
    }
}
