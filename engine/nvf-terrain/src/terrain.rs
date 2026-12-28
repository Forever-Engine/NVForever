//! Terrain: one mesh per LAND quadrant for the base texture, plus one alpha-blended copy
//! per additional texture layer whose vertex alpha is the layer's opacity.
//!
//! This multi-pass layering is an interim technique with Bevy's standard material; a
//! single-pass splatting shader replaces it once the layer rules are confirmed against
//! in-game screenshots (docs/design/layer3.md). Facts used: docs/spec-notes/world.md §3.
//! Hypotheses here, each to be checked against screenshots:
//! - VTXT positions index the 17 × 17 quadrant grid row by row, rows south → north;
//! - layers draw in ascending `layer` order over the quadrant's base texture;
//! - the normal map (TXST TX01) is a tangent-space map in the frame of the texture
//!   coordinates: red towards +u (east), green towards +v (north), [`TANGENT_SIGN`];
//!   its alpha (a specular mask on NIF shapes) and the LTEX specular exponent are unused;
//! - each grid square is split along its south-west → north-east diagonal;
//! - a quadrant without BTXT, or a layer with a null texture, uses the INI default
//!   ([`DEFAULT_DIFFUSE`]); drawing such quadrants untextured left hard-edged patches.
//!
//! Measured [observed, world.md §3 "Texture repeat"]: textures repeat every 256 world
//! units ([`TerrainSettings::tile`]) with u = x / 256 and v = y / 256, v growing northwards.
//!
//! # The surface: stored or smoothed
//!
//! The meshes are built over the cell's landscape surface (`fnv_world::land_surface`): the
//! LAND grid as stored, or smoothed (#2149, on by default, `nvf_play::smooth_terrain`),
//! each grid square then cut into `subdiv` × `subdiv` squares (4 by default) on a smooth
//! detail patch (thresholds 2:6, bound 8 by default), the same surface the collision is
//! built on. Smoothed, the normals are the
//! surface's own; the vertex colours and the layers' opacities are interpolated on the
//! stored triangles, so the paint lies where it did [design, #2149]. Stored, the meshes are
//! what they always were (VNML normals, the record's colours and opacities).
//!
//! # One draw for the base and its first layers
//!
//! Each blended layer is a second lighting of the ground under it: at Goodsprings a
//! ground triangle carries 2.2 painted layers on average, so the ground was lit 3.2 times
//! [observed 2026-11-10: 50 cells, 102,400 base triangles, 224,778 painted layer
//! triangles; docs/design/frame-rate-audit.md §9]. Where the GPU has bindless textures
//! ([`TerrainMaterials::folds`]), a quadrant's first [`folded_layers`] layers are folded
//! into its base instead: one opaque mesh ([`folded_mesh`]) that carries the layers'
//! opacities at each vertex, with a [`TerrainMaterial`] holding their textures, whose
//! shader (terrain.wesl) blends the surface colour and the normal in the layers' order
//! and lights the result once. That is [`FOLDED_LAYERS`] layers, every layer of every
//! quadrant seen (up to 6), when the texture repeat divides the cell: the texture
//! coordinate is then the vertex's place in the cell over the repeat, which the shader
//! works out itself, and its slot carries two more opacities. Otherwise it is
//! [`FOLDED_LAYERS_WITH_UV`], and a quadrant's later layers keep their blended draws over
//! it, in the same order as before (at Goodsprings the fifth and sixth layers are 15 % of
//! the painted triangles and cost 0.18 ms a frame at 2560 x 1440 [observed 2026-11-10]).
//!
//! What differs in the picture: the layers' *surfaces* are blended and then lit, where
//! their *lit colours* were blended. The two agree where a layer is fully opaque or
//! absent; in between, the bumps of two normal maps are mixed before the light falls on
//! them [engineering choice: the interim technique above was to be replaced by this].
//! Without bindless textures (a material would need eight more textures than such a GPU
//! can bind beside the standard ones) every layer keeps its blended draw.
//!
//! # Height blending
//!
//! [design, #2550; docs/design/graphics-enhanced.md §3.12] The settings switch Terrain
//! height blending (`Graphics::terrain_height_blend`, off by default and in both presets)
//! gives the folded material's pipeline `TERRAIN_HEIGHT_BLEND` ([`TerrainLayersKey`]):
//! terrain.wesl then turns the ordered blend into a weight for the base and each folded
//! layer and competes within a depth of the highest share-plus-height score. Height is
//! raw decoded texel brightness less a global or local reference, so a layer comes
//! in through its bright stones and clumps first (terrain_weights.wesl, mirrored on
//! the CPU in the tests). A share of 0 stays 0 and a sole contributor keeps 1: fully painted
//! and unpainted ground looks as without it. The switch flips the materials in place
//! ([`sync_height_blend`]); new materials take the current setting. Start-up test aid
//! `NVF_PLAY_TEST_HEIGHT_BLEND=depth:gain[:source]` configures it without enabling it:
//! defaults `0.10:8:global` (the user's choice from in-game comparisons, 2026-11-15); `local` subtracts a coarser mip at the same UV. Equal heights
//! sharpen unequal shares too; colour and normals use the same resulting weights.
//!
//! Only the folded draw is weighted: a quadrant's later layers that keep their blended
//! draws (past [`folded_layers`]), and every layer where the GPU has no bindless textures,
//! blend as before. Their coverage over the folded result is unchanged, but height does not
//! compete across that draw boundary.
//!
//! # Heights from a diffuse's alpha
//!
//! [design, #3486; docs/spec-notes/pbr-materials.md "Heights from a ground pack's diffuse
//! alpha"] The ground packs made for the original's terrain parallax shaders keep a height map
//! in the landscape diffuse's alpha (DXT5). While Terrain parallax is on
//! ([`alpha_heights_wanted`]; with anti-tiling too, since the march runs under it, #7343;
//! #5135 left them out under anti-tiling while no march ran there), a folded layer or base whose
//! diffuse the authored index knows no set for takes that alpha as its height map
//! (nvf_assets `TextureCache::alpha_height`: the alpha's blocks copied to a BC4 texture), at
//! one depth for every pack. From there it is a height map like any other: same slot, same
//! march, same blend. The two switches give them to the materials and take them away in place
//! ([`sync_alpha_heights`]); their images then go with the texture cache's usual grace.
//!
//! # Anti-tiling
//!
//! [design, #2551; docs/design/graphics-enhanced.md §3.13] The settings switch Terrain
//! anti-tiling (`Graphics::terrain_anti_tiling`, off by default and in both presets, not an
//! effect of the Enhanced effects row) gives the folded material's pipeline
//! `TERRAIN_ANTI_TILING` ([`TerrainLayersKey`], nvf_assets `terrain_sampling::anti_tiling_defs`):
//! every texture of the quadrant (the base's and the folded layers', diffuse and normal map)
//! is read at up to three offset and rotated places (Hex3) by a hash of a lattice
//! four repeats on a side laid over the world, and the reads are blended, so the 256-unit
//! repeat no longer shows as a grid (nvf_assets terrain_sampling.wesl and terrain_pbr.wesl).
//! The lattice hangs on world coordinates, so neighbouring quadrants and cells read the
//! same place the same way. Reads take explicit gradients from the plain coordinate
//! (scaled by the view's mip bias), so the hash borders cause no mip jumps. The layers are
//! walked last to first and a texture is read only where its share can be above 0; with
//! height blending on too, the heights come from the same reads. The switch flips the
//! materials in place ([`sync_anti_tiling`]); new materials take the current setting. The
//! texture repeat travels in the material ([`TerrainLayers::texture_repeat`]), also where
//! the mesh carries the coordinate (a repeat that does not divide the cell).
//!
//! The landscape's own NIF materials get the same reads ([`TerrainCtx::base_material`],
//! [`TerrainCtx::layer_material`]: their texture repeat and the switch in
//! `NifSurface::terrain_repeat` and `anti_tiling`; nvf_assets nif_material.rs "Landscape
//! anti-tiling"): a quadrant's base without folded layers, the layers past
//! [`folded_layers`] drawn blended over the folded result, and every layer where the GPU has
//! no bindless textures. Their order, blending and depth bias are as before, and the same
//! world lattice lines them up with the folded draw under them.
//!
//! Not anti-tiled: the depth prepass and the shadows (same depth either way), the normal
//! prepass's normals (screen-space passes that read them keep the plain reads), and the
//! distant LOD terrain's baked textures. Height blending stays within the folded draw.
//!
//! # Parallax
//!
//! [design, #3322; docs/spec-notes/pbr-materials.md "Terrain layers: parallax"] The settings
//! switch Terrain parallax (`Graphics::terrain_parallax`, off by default and in both presets;
//! it needs the run's Authored materials state) gives a folded material that holds at least
//! one height map the pipeline `TERRAIN_PARALLAX` ([`TerrainLayersKey`]). The height maps are
//! authored sets' `_p`, found by each folded layer's diffuse path as a NIF
//! shape's diffuse finds its set (nvf_assets `TextureCache::authored_height`), and loaded
//! with the material whenever the run's Authored materials state is on, so the switch flips
//! the materials in place ([`sync_parallax`]) as height blending does; only materials that
//! hold a height map are edited, noted for the frame ([`ParallaxEdits`]), and the mesh
//! terrain blend does not recapture for those edits alone when what its captures are made
//! from compares equal (the bake copy drops the switch). terrain.wesl marches once over the
//! blended depth, each layer's ordered share of the painted opacity
//! x its own set's depth x (1 - its height), on one step grid for every quadrant
//! ([`PARALLAX_SCALE`]), then reads every texture at the one shifted coordinate, the layers
//! blended by the march's own shares; the march fades out
//! between [`PARALLAX_FADE`]'s distances, well inside the loaded cells. The base is marched as
//! a layer is, by its share and its own height map (#3846); a quadrant without painted layers
//! whose base has one (or may have, [`TerrainCtx::base_may_march`]) is drawn by the folded
//! material with no layers for it, so nothing jumps at its edge. A layer or base without a
//! height map adds no depth (flat at the surface), so the shift falls to nothing where those
//! with height maps fade out, and a layer moves as far on both sides of a quadrant edge
//! whatever else either quadrant holds. With anti-tiling on too, whose offset and turned
//! reads take their place from the world (so a shift of the texture coordinate would move
//! nothing drawn), the march is terrain.wesl's `parallax_shift_taps` (#7343): the same steps
//! over the anti-tiling taps and weights taken once at the plain place, each tap moved by its
//! own rotation x the shift, so the height it marches is the taps' blend the colour shows;
//! then every tap moves, and the diffuses, normal maps and (under Physical lighting, the one
//! the self-shadow is drawn under, as on the plain path) the self-shadow read at the moved taps.
//! Each step costs the live taps' count (1 to 3) x the plain march's height reads. The key
//! needs nothing new for it ([`TerrainLayersKey`]'s two switches select the variant), and
//! without anti-tiling the shader and the uniform are as they were. Only the
//! folded draw's main pass moves its texture coordinates: the depth prepass, the shadows,
//! the collision, the blended layer draws past [`folded_layers`], the separate landscape
//! materials (GPUs without bindless textures), the surface bake of the mesh terrain blend
//! and the distant LOD keep the unshifted surface. A material without a height map keeps the
//! old pipeline, so without a pack the switch changes nothing.
//!
//! [design, #7342] The settings row Terrain parallax depth ([`TerrainParallaxDepth`], 0 to
//! 200 %, 100 % by default) draws every height source's depth at that part of its own: the
//! materials that hold a height map take its factor in place ([`sync_parallax_depth`], noted
//! in [`ParallaxEdits`] as the switch's flips are; the bake copy drops it), and
//! [`TerrainLayersUniform::from`] multiplies each depth by it and the march's scale and most
//! layers by max(1, it), so every material keeps the one step grid and above 100 % the march
//! takes more steps, each about as long as at 100 % (at 200 %: 1.6 % longer at a view 20
//! degrees above the ground, 7 % at 45; longer only toward head-on, where the whole shift is
//! short, as the step count's mix with the view's steepness has it; terrain.wesl's code unchanged).
//! At 100 % the uniform is the one without the row, field for field. The self-shadow under
//! Physical lighting reaches as far as the scaled relief, by the same values.
//!
//! [design, #7403] The settings row Terrain parallax contrast ([`TerrainParallaxContrast`], 0
//! to 100 %, 0 % by default) reshapes every height the march reads before its depth is taken:
//! a height h (1 the top, 0 the deepest) is read as 1 - (1 - h)^(1 + 2 s), s the row's part,
//! so the tops widen and stay at the surface, the cracks reach their full depth over a shorter
//! distance, and no place is drawn deeper than at 0 % (the curve never lowers a height). The
//! materials that hold a height map take it in place ([`sync_parallax_contrast`], as the
//! depth's), sent in the uniform's `tile.z`, 0 at the default, so the uniform at 0 % is the one
//! without the row and terrain.wesl's `parallax_contrast_height` returns the height as read.
//! The drawn march, its relief search and the self-shadow read the same reshaped heights
//! (terrain.wesl `parallax_depth_at` is their one reader); height blending's weights, worked
//! from the diffuses' colours, do not.

use crate::world::WorldData;
use fnv_esm::{LoadOrder, Schema as EsmSchema};
use bevy::asset::uuid_handle;
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;
use fnv_world::land::{land_texture, load_land, Land, LandParts, Layer, DEFAULT_DIFFUSE, DEFAULT_NORMAL, QUAD_SIDE, SIDE};
use fnv_world::land_surface::{block_of, load_heights, LandIds, QuadrantDraw, Surface, SurfaceSpec};
use nvf_assets::{nif_material, NifMaterial};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Resource)]
pub struct TerrainSettings {
    /// World units per texture repeat (256 in the game [observed, see module docs]).
    pub tile: f32,
}

/// The landscape's texture paths and materials, made once and shared by the cells; the
/// materials no drawn cell holds are let go of ([`release_terrain_materials`]).
#[derive(Resource, Default)]
pub struct TerrainCache {
    /// LTEX FormID → diffuse texture path.
    pub textures: HashMap<u32, Option<String>>,
    /// Diffuse texture path → normal map path (the LTEX's TXST TX01).
    pub normals: HashMap<String, String>,
    pub base: HashMap<Option<String>, Handle<NifMaterial>>,
    pub layer: HashMap<(String, usize), Handle<NifMaterial>>,
    /// Base texture and folded layer textures → the material of a folded quadrant.
    pub folded: HashMap<(Option<String>, Vec<String>, bool), Handle<TerrainMaterial>>,
    /// Quadrants drawn with their first layers folded in, and the layers folded.
    pub folded_quadrants: usize,
    pub folded_layers: usize,
    /// Layers drawn blended over a folded quadrant (past [`folded_layers`]), so far.
    pub overflow_layers: usize,
    /// Quadrants without painted layers drawn by the folded material (#3846), so far.
    pub marched_bases: usize,
    /// Folded materials made with at least one layer's authored height map (module notes,
    /// "Parallax"; not the base's), so far.
    pub parallax_materials: usize,
    /// Folded materials made with at least one height from a diffuse's alpha, so far.
    pub alpha_height_materials: usize,
    pub alpha_height_textures: HashSet<String>,
    /// What [`TerrainCtx::base_may_march`] found, by diffuse path.
    pub base_marches: HashMap<String, bool>,
    pub quadrants_without_base: usize,
    pub layers: usize,
    /// Cells drawn on the smoothed surface and on the stored one (#2149).
    pub smoothed_cells: usize,
    pub stored_cells: usize,
    /// 4 × 4 near's quadrant levels (#2676, `crate::terrain_lod`); `None` unless the run
    /// chose it (made when its first cell spawns).
    pub lod: Option<crate::terrain_lod::TerrainLod>,
}

impl TerrainCache {
    /// The landscape materials held, for the stress census: the separate ones and the folded
    /// ones, with the images each samples.
    pub fn share(&self, materials: &Assets<NifMaterial>, folded: &Assets<TerrainMaterial>) -> nvf_assets::release::CacheShare {
        let mut s = nvf_assets::release::CacheShare::default();
        for h in self.base.values().chain(self.layer.values()) {
            s.material(materials, h, 1);
        }
        for h in self.folded.values() {
            s.entries += 1;
            s.idle += usize::from(!nvf_assets::release::held_beyond(h, 1));
            if let Some(m) = folded.get(h) {
                s.images.extend(m.base.base_color_texture.iter().chain(&m.base.normal_map_texture).chain(m.extension.images()).map(Handle::id));
            }
        }
        s
    }

    /// Let go of the landscape materials only this cache holds (no drawn cell, no pending
    /// height sync, no capture of the mesh terrain blend); the number let go. A cell drawn
    /// later makes its own again; their images then go with the texture cache's usual grace.
    pub fn release_unheld(&mut self) -> usize {
        use nvf_assets::release::retain_held;
        retain_held(&mut self.base, 1) + retain_held(&mut self.layer, 1) + retain_held(&mut self.folded, 1)
    }
}

/// Every [`SWEEP_SECS`](nvf_assets::release::SWEEP_SECS) of real time, the landscape
/// materials no drawn cell holds any longer let go of ([`TerrainCache::release_unheld`]), as
/// the other material caches do (texture_swap.rs `release_swapped`, emittance.rs
/// `release_copies`). Without it every visited worldspace's landscape textures, and a ground
/// pack's height maps, stayed for the session [design, #5135]. On a travel trim's frames at
/// once, whatever the timer (`TravelTrim::sweep_due`, #5439).
pub fn release_terrain_materials(
    time: Option<Res<Time<Real>>>,
    cache: Option<ResMut<TerrainCache>>,
    trim: Option<Res<nvf_assets::release::TravelTrim>>,
    mut since: Local<f32>,
) {
    let (Some(time), Some(mut cache)) = (time, cache) else { return };
    if nvf_assets::release::TravelTrim::sweep_due(&mut since, time.delta_secs(), trim.as_deref()) {
        cache.release_unheld();
    }
}

/// The layers of a quadrant folded into its base's draw (module notes, "One draw for the
/// base and its first layers") when the shader works the texture coordinate out, and when
/// the mesh has to carry it.
pub const FOLDED_LAYERS: usize = 6;
pub const FOLDED_LAYERS_WITH_UV: usize = 4;

/// The base's place after the layers' in [`TerrainLayers::height_bits`] and
/// [`TerrainLayers::alpha_heights`], and its index in terrain.wesl's `layer_height` (#3846).
pub const BASE_HEIGHT: usize = FOLDED_LAYERS;

/// The layers' bits of those, without the base's.
pub const LAYER_BITS: u32 = (1 << FOLDED_LAYERS) - 1;

/// How many layers a quadrant folds with textures repeating every `tile` units: all
/// [`FOLDED_LAYERS`] when a cell holds a whole number of repeats (16 at the game's 256),
/// since the texture coordinate of a vertex is then its place in the cell over `tile`,
/// but for whole repeats.
pub fn folded_layers(tile: f32) -> usize {
    if tile > 0.0 && (fnv_world::CELL_SIZE / tile).fract() == 0.0 {
        FOLDED_LAYERS
    } else {
        FOLDED_LAYERS_WITH_UV
    }
}

/// The landscape material of a quadrant whose first layers are folded into the base:
/// the base's StandardMaterial with the layers' textures (terrain.wesl).
pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, TerrainLayers>;

const SHADER: &str = "embedded://nvforever/terrain.wesl";
pub const SURFACE_BAKE_SHADER: Handle<Shader> = uuid_handle!("6da97f8c-732c-4697-b345-9a8ac21c2661");

/// The folded layers' textures, in the layers' order, and how many there are. The values
/// and texture indices sit in bindless tables beside StandardMaterial's, as NifSurface's
/// do (nvf_assets nif_material.rs "Bindless"), so quadrants still draw in one batch.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
#[data(50, TerrainLayersUniform, binding_array(101))]
#[cfg_attr(apple_metal, bindless(index_table(range(50..71), binding(100))))]
#[cfg_attr(not(apple_metal), bindless(limit(512), index_table(range(50..71), binding(100))))]
#[bind_group_data(TerrainLayersKey)]
pub struct TerrainLayers {
    /// [design] Dedicated unlit surface capture of a folded base, terrain_surface.rs
    /// (every other landscape draw is captured with its `SurfaceCaptureMaterial`).
    pub surface_bake: bool,
    /// Layers held (at most [`FOLDED_LAYERS`]).
    pub count: u32,
    /// Height blending (module notes, "Height blending"): selects the pipeline
    /// ([`TerrainLayersKey`]).
    pub height_blend: bool,
    /// Anti-tiling (module notes, "Anti-tiling"): selects the pipeline
    /// ([`TerrainLayersKey`]) when [`texture_repeat`](Self::texture_repeat) can place it.
    pub anti_tiling: bool,
    /// World units per texture repeat, always (anti-tiling's coordinate), also where the
    /// mesh carries the texture coordinate and [`tile`](Self::tile) is 0.
    pub texture_repeat: f32,
    /// World units per texture repeat when the shader works the texture coordinate out
    /// (the mesh's first texture coordinate then holds the fifth and sixth opacities);
    /// 0 when the mesh carries it.
    pub tile: f32,
    /// Parallax (module notes, "Parallax"): selects the pipeline ([`TerrainLayersKey`]) when
    /// the material holds a height map ([`TerrainLayers::holds_heights`]).
    pub parallax: bool,
    /// Each layer's depth in texture-coordinate units, its height map's set's (0 for a layer
    /// without one) [design, #3322: kept per layer, so a layer moves as far wherever it lies].
    pub parallax_depths: [f32; FOLDED_LAYERS],
    /// The base's depth (0 without a height map, #3846).
    pub base_depth: f32,
    /// The Terrain parallax depth row's factor ([`TerrainParallaxDepth`]) as this material was
    /// made with or last given it ([`sync_parallax_depth`]): every depth above is drawn at it
    /// ([`TerrainLayersUniform::from`]); 1, the default, draws each source's own depth
    /// [design, #7342].
    pub parallax_depth: TerrainParallaxDepth,
    /// The Terrain parallax contrast row's part ([`TerrainParallaxContrast`]) as this material
    /// was made with or last given it ([`sync_parallax_contrast`]): every height the march
    /// reads is reshaped by it (the uniform's `tile.z`); 0, the default, reads each height as
    /// it is [design, #7403].
    pub parallax_contrast: TerrainParallaxContrast,
    /// Bit k set when layer k's height map, bit [`BASE_HEIGHT`] when the base's, is its
    /// diffuse's alpha (module notes, "Heights from
    /// a diffuse's alpha"); none while the switch is off ([`sync_alpha_heights`]).
    pub alpha_heights: u32,
    /// Bit `k` (`0..6`) set when layer `k`'s normal map is a two-component format
    /// (`Bc5RgUnorm` or `Rg8Unorm`), packed into `counts.y` at [`TWO_COMP_NORMAL_BITS_SHIFT`].
    pub two_comp_normals: u32,
    #[texture(51)]
    pub diffuse0: Option<Handle<Image>>,
    #[texture(52)]
    pub normal0: Option<Handle<Image>>,
    #[texture(53)]
    pub diffuse1: Option<Handle<Image>>,
    #[texture(54)]
    pub normal1: Option<Handle<Image>>,
    #[texture(55)]
    pub diffuse2: Option<Handle<Image>>,
    #[texture(56)]
    pub normal2: Option<Handle<Image>>,
    #[texture(57)]
    pub diffuse3: Option<Handle<Image>>,
    #[texture(58)]
    pub normal3: Option<Handle<Image>>,
    #[texture(59)]
    pub diffuse4: Option<Handle<Image>>,
    #[texture(60)]
    pub normal4: Option<Handle<Image>>,
    #[texture(61)]
    pub diffuse5: Option<Handle<Image>>,
    #[texture(62)]
    pub normal5: Option<Handle<Image>>,
    /// The grass fires' burn map (`crate::grass::GrassBurn`): burnt ground is drawn
    /// scorched (terrain.wesl "Scorch"). `None`: no fires, nothing scorched.
    #[texture(63)]
    pub burn: Option<Handle<Image>>,
    /// The height maps of each folded layer's diffuse (an authored set's `_p`, module notes
    /// "Parallax", or the diffuse's alpha, "Heights from a diffuse's alpha"), in the layers'
    /// order, and the base's after them (#3846); `None` where there is none (flat for the
    /// march) and always while the run's Authored materials state is off.
    #[texture(64)]
    pub height0: Option<Handle<Image>>,
    #[texture(65)]
    pub height1: Option<Handle<Image>>,
    #[texture(66)]
    pub height2: Option<Handle<Image>>,
    #[texture(67)]
    pub height3: Option<Handle<Image>>,
    #[texture(68)]
    pub height4: Option<Handle<Image>>,
    #[texture(69)]
    pub height5: Option<Handle<Image>>,
    #[texture(70)]
    pub height_base: Option<Handle<Image>>,
}

impl TerrainLayers {
    /// The layers' height maps in the layers' order, to be changed.
    fn heights_mut(&mut self) -> [&mut Option<Handle<Image>>; FOLDED_LAYERS] {
        [&mut self.height0, &mut self.height1, &mut self.height2, &mut self.height3, &mut self.height4, &mut self.height5]
    }

    /// Layer `k` (the base for [`BASE_HEIGHT`]) takes the alpha height `height`
    /// ([`Self::alpha_heights`]), or loses it.
    pub fn set_alpha_height(&mut self, k: usize, height: Option<(Handle<Image>, f32)>) {
        let (image, depth) = height.map_or((None, 0.0), |(h, d)| (Some(h), d));
        self.alpha_heights = self.alpha_heights & !(1 << k) | u32::from(image.is_some()) << k;
        if k == BASE_HEIGHT {
            (self.height_base, self.base_depth) = (image, depth);
        } else {
            self.parallax_depths[k] = depth;
            *self.heights_mut()[k] = image;
        }
    }

    /// Whether layer `k` (the base for [`BASE_HEIGHT`]) has a height map, drawn or not.
    pub fn has_height(&self, k: usize) -> bool {
        if k == BASE_HEIGHT { self.height_base.is_some() } else { self.heights()[k].is_some() }
    }

    /// Every image the folded material samples besides its base's: the layers' diffuses,
    /// normal maps and height maps, the base's height map and the burn texture.
    pub fn images(&self) -> impl Iterator<Item = &Handle<Image>> {
        [
            &self.diffuse0, &self.normal0, &self.diffuse1, &self.normal1, &self.diffuse2, &self.normal2,
            &self.diffuse3, &self.normal3, &self.diffuse4, &self.normal4, &self.diffuse5, &self.normal5,
            &self.burn, &self.height_base,
        ]
        .into_iter()
        .chain(self.heights())
        .flatten()
    }

    /// The layers' height maps in the layers' order.
    pub fn heights(&self) -> [&Option<Handle<Image>>; FOLDED_LAYERS] {
        [&self.height0, &self.height1, &self.height2, &self.height3, &self.height4, &self.height5]
    }

    /// Bit k set when layer k has a height map, among the layers drawn (the uniform's layer
    /// count), and bit [`BASE_HEIGHT`] when the base has one.
    pub fn height_bits(&self) -> u32 {
        let most = if self.tile > 0.0 { FOLDED_LAYERS } else { FOLDED_LAYERS_WITH_UV };
        let held = self.count.min(most as u32) as usize;
        let base = u32::from(self.height_base.is_some()) << BASE_HEIGHT;
        self.heights().iter().take(held).enumerate().filter(|(_, h)| h.is_some()).fold(base, |b, (k, _)| b | 1 << k)
    }

    /// Each layer's depth as the march takes it: its own where it is drawn and has a height
    /// map, else 0.
    pub fn layer_depths(&self) -> [f32; FOLDED_LAYERS] {
        let bits = self.height_bits();
        std::array::from_fn(|k| if bits & 1 << k != 0 { self.parallax_depths[k].clamp(0.0, PARALLAX_SCALE) } else { 0.0 })
    }

    /// The base's depth as the march takes it: 0 without a height map.
    pub fn marched_base_depth(&self) -> f32 {
        if self.height_base.is_some() { self.base_depth.clamp(0.0, PARALLAX_SCALE) } else { 0.0 }
    }

    /// The march's scale: [`PARALLAX_SCALE`] when the material holds a height map, else 0.
    pub fn parallax_scale(&self) -> f32 {
        if self.holds_heights() { PARALLAX_SCALE } else { 0.0 }
    }

    /// Whether the material holds a height map the march can read (and a depth to march).
    pub fn holds_heights(&self) -> bool {
        self.marched_base_depth() > 0.0 || self.layer_depths().iter().any(|&d| d > 0.0)
    }
}

/// What terrain.wesl reads of a [`TerrainLayers`]: `counts` x the layer count, y a bit for
/// each layer that has a normal map (bits 0 to 5) and, from bit [`HEIGHT_BITS_SHIFT`], a bit
/// for each layer that has a height map ([`TerrainLayers::height_bits`]), z 1 when it has
/// the burn map, w the feature bits ([`FEATURE_HEIGHT_BLEND`], [`FEATURE_ANTI_TILING`],
/// [`FEATURE_PARALLAX`]); `tile` x [`TerrainLayers::tile`], y
/// [`TerrainLayers::texture_repeat`]; `height` the start-up (depth, gain, source ID: global 0
/// / local 1, reserved) [design, #2550]; `parallax` the march's scale
/// ([`TerrainLayers::parallax_scale`]), its most layers ([`PARALLAX_LAYERS`]) and the
/// distances its fade starts and ends at ([`PARALLAX_FADE`]), `depths_low` and
/// `depths_high` each layer's own depth ([`TerrainLayers::layer_depths`]: layers 0 to 3,
/// then 4 and 5) and the base's in `depths_high.z` [design, #3322, #3846]. The Terrain
/// parallax depth row's factor k ([`TerrainLayers::parallax_depth`]) multiplies every depth,
/// and max(1, k) the march's scale and most layers: the depths over the scale (what the
/// march works on) stay at most 1, every material keeps the one step grid (k is the same for
/// all), and above 100 % the march takes more steps rather than longer ones (#3322 round 2's
/// stepped-over ridges; module notes, "Parallax"); at k = 1 every field is what it was
/// without the row [design, #7342]. `tile.z` is the Terrain parallax contrast row's part
/// ([`TerrainParallaxContrast::strength`], 0 at its default, so the uniform is then the one
/// without that row too) [design, #7403].
#[derive(Clone, Default, ShaderType)]
pub struct TerrainLayersUniform {
    pub counts: UVec4,
    pub tile: Vec4,
    pub height: Vec4,
    pub parallax: Vec4,
    pub depths_low: Vec4,
    pub depths_high: Vec4,
}

/// Where the height-map bits start in `counts.y` ([`TerrainLayersUniform`]).
pub const HEIGHT_BITS_SHIFT: u32 = 8;

/// Where the per-layer two-component normal-map bits start in `counts.y` ([`TerrainLayersUniform`]).
pub const TWO_COMP_NORMAL_BITS_SHIFT: u32 = 16;

/// The most layers of the terrain parallax march's linear search, on a surface seen edge-on
/// (one straight down), before the relief search ([`PARALLAX_RELIEF_STEPS`]) [design, #3322
/// round 2: Bevy's default count. At 8, at the ground pack's depth 0.08 and a view 20 degrees
/// above the ground, a layer's step (about 0.039 texture repeats) was longer than the pack's
/// ridges are wide (8/256), so rays stepped over ridges and the search found the wrong wall;
/// at 16 a step is 0.020 there, and no ridge of that width is stepped over down to about 12 degrees
/// (the test `the_march_meets_the_ground_packs_ridges_where_the_ray_does`). Every step reads
/// the height maps of each layer with a share there, so its frame cost is still to measure].
pub const PARALLAX_LAYERS: f32 = 16.0;

/// The terrain parallax march's scale, in texture-coordinate units: the deepest a set's
/// height map may be (the scalar range's end), the same for every folded material, so every
/// quadrant marches on one step grid and a layer meets the same steps on both sides of a
/// quadrant edge, whatever else either quadrant holds [design, #3322 review: a grid from
/// each material's deepest layer stepped a shallow layer four times as coarsely beside a
/// deep one]. Shallower layers take fewer of the [`PARALLAX_LAYERS`] steps (the relief
/// search refines between them).
pub const PARALLAX_SCALE: f32 = nvf_assets::texture::TextureCache::AUTHORED_HEIGHT_MAX_DEPTH;

/// The distances from the camera (world units) where the terrain parallax starts to fade and
/// where it is gone [design, #3322: within the camera's own cell and its neighbours' near
/// half, well inside the loaded cells; the texture repeats every 256 units].
pub const PARALLAX_FADE: (f32, f32) = (1024.0, 2048.0);

/// The Terrain parallax depth row's value (#7342): the factor every landscape height map's
/// depth is drawn at (an authored set's `_p` at its scalars' depth, a lone `_p` at the
/// default, a ground pack's diffuse-alpha height at `nvf_assets::ALPHA_HEIGHT_DEPTH`),
/// 0..=2 (the slider's 0 to 200 %), 1 by default: each source's own depth, the picture
/// without the row. Kept apart from `Graphics`, as medium_air_demand.rs `AirStrengthSetting`
/// is, so that moving the slider does not run graphics.rs `apply`; each folded material keeps
/// its own copy ([`TerrainLayers::parallax_depth`], [`sync_parallax_depth`]) [design].
#[derive(Resource, Reflect, Clone, Copy, PartialEq, Debug)]
pub struct TerrainParallaxDepth(pub f32);

impl Default for TerrainParallaxDepth {
    fn default() -> Self {
        TerrainParallaxDepth(1.0)
    }
}

/// The Terrain parallax depth row's most (200 %) [design, #7342: the range of the precedent
/// Volumetric light strength].
pub const PARALLAX_DEPTH_MOST: f32 = 2.0;

impl TerrainParallaxDepth {
    /// The factor drawn: the value held to 0..=2 (NaN: 1).
    pub fn factor(self) -> f32 {
        if self.0.is_nan() { 1.0 } else { self.0.clamp(0.0, PARALLAX_DEPTH_MOST) }
    }

    /// The slider's part (0..=1) for this value: the factor / 2.
    pub fn part(self) -> f32 {
        self.factor() / PARALLAX_DEPTH_MOST
    }

    /// The value for a slider part (0..=1; NaN the default).
    pub fn from_part(part: f32) -> TerrainParallaxDepth {
        if part.is_nan() {
            return TerrainParallaxDepth::default();
        }
        TerrainParallaxDepth(part.clamp(0.0, 1.0) * PARALLAX_DEPTH_MOST)
    }

    /// The row's value as the page shows it: the factor in percent (0 to 200 %).
    pub fn shown(part: f32) -> String {
        format!("{:.0}%", part * PARALLAX_DEPTH_MOST * 100.0)
    }
}

/// The Terrain parallax contrast row's value (#7403): the part s (0..=1, the slider's 0 to
/// 100 % in steps of 10 %), 0 by default: each height read as it is, the picture without the
/// row. Above 0 the march reads a height h (1 the top, 0 the deepest) as
/// 1 - (1 - h)^(1 + [`PARALLAX_CONTRAST_GAIN`] x s) (terrain.wesl `parallax_contrast_height`):
/// 0 and 1 stay where they are, every height between is raised (most around the middle of the range), so
/// the tops widen at the surface and the cracks keep their full depth over a narrower floor
/// with steeper walls; nothing is drawn deeper than at 0 %. Kept apart from `Graphics` as
/// [`TerrainParallaxDepth`] is; each folded material keeps its own copy
/// ([`TerrainLayers::parallax_contrast`], [`sync_parallax_contrast`]) [design].
#[derive(Resource, Reflect, Clone, Copy, PartialEq, Debug, Default)]
pub struct TerrainParallaxContrast(pub f32);

/// The Terrain parallax contrast row's steps over its range: 10, one a 10 % step [design,
/// #7403: 11 values, more than a list's 7].
pub const PARALLAX_CONTRAST_STEPS: f32 = 10.0;

impl TerrainParallaxContrast {
    /// The part drawn: the value held to 0..=1 and taken to its nearest 10 % step, so every
    /// step is exactly the f32 nearest n / 10 and 0 % is exactly +0 (NaN: 0).
    pub fn strength(self) -> f32 {
        let s = if self.0.is_nan() { 0.0 } else { (self.0.clamp(0.0, 1.0) * PARALLAX_CONTRAST_STEPS).round() / PARALLAX_CONTRAST_STEPS };
        if s > 0.0 { s } else { 0.0 }
    }

    /// The slider's part (0..=1) for this value: the part drawn.
    pub fn part(self) -> f32 {
        self.strength()
    }

    /// The value for a slider part (0..=1, taken to its nearest step; NaN the default).
    pub fn from_part(part: f32) -> TerrainParallaxContrast {
        TerrainParallaxContrast(TerrainParallaxContrast(part).strength())
    }

    /// The row's value as the page shows it: the part in percent (0 to 100 %).
    pub fn shown(part: f32) -> String {
        format!("{:.0}%", TerrainParallaxContrast(part).strength() * 100.0)
    }
}

/// Start-up comparison parameters [design, #2550], independent of the on/off key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightBlendParams {
    pub depth: f32,
    pub gain: f32,
    pub local: bool,
}

impl Default for HeightBlendParams {
    fn default() -> Self {
        Self { depth: 0.10, gain: 8.0, local: false }
    }
}

impl HeightBlendParams {
    pub fn uniform(self) -> Vec4 {
        Vec4::new(self.depth, self.gain, if self.local { 1.0 } else { 0.0 }, 0.0)
    }
}

/// The smallest transition depth accepted (and the shader's floor) [design, #2550].
pub const MIN_DEPTH: f32 = 0.001;

/// Pure parser; invalid input falls back as a whole at the environment boundary.
pub fn parse_height_blend(value: &str) -> Result<HeightBlendParams, &'static str> {
    let fields: Vec<_> = value.split(':').collect();
    if !(2..=3).contains(&fields.len()) {
        return Err("expected depth:gain[:global|local]");
    }
    let depth: f32 = fields[0].parse().map_err(|_| "invalid depth")?;
    let gain: f32 = fields[1].parse().map_err(|_| "invalid gain")?;
    if !depth.is_finite() || depth < MIN_DEPTH {
        return Err("depth must be finite and at least 0.001");
    }
    if !gain.is_finite() || gain < 0.0 {
        return Err("gain must be finite and non-negative");
    }
    let local = match fields.get(2).copied().unwrap_or("global") {
        "global" => false,
        "local" => true,
        _ => return Err("source must be global or local"),
    };
    Ok(HeightBlendParams { depth, gain, local })
}

pub fn height_blend_params() -> &'static HeightBlendParams {
    static PARAMS: OnceLock<HeightBlendParams> = OnceLock::new();
    PARAMS.get_or_init(|| match std::env::var("NVF_PLAY_TEST_HEIGHT_BLEND") {
        Ok(value) => parse_height_blend(&value).unwrap_or_else(|why| {
            warn!("terrain: invalid NVF_PLAY_TEST_HEIGHT_BLEND ({why}); using 0.10:8:global");
            HeightBlendParams::default()
        }),
        Err(std::env::VarError::NotPresent) => HeightBlendParams::default(),
        Err(std::env::VarError::NotUnicode(_)) => {
            warn!("terrain: non-Unicode NVF_PLAY_TEST_HEIGHT_BLEND; using 0.10:8:global");
            HeightBlendParams::default()
        }
    })
}

pub fn log_height_blend_params() {
    let p = height_blend_params();
    info!("terrain: height blend parameters algorithm=depth depth={} gain={} source={} height_limit=0.25 (start-up configuration; graphics switch enables)", p.depth, p.gain, if p.local { "local" } else { "global" });
}

/// Bit of `counts.w` set while the material blends by height (the pipeline's
/// `TERRAIN_HEIGHT_BLEND` decides what is drawn; the bit records the material's state).
pub const FEATURE_HEIGHT_BLEND: u32 = 1;

/// Bit of `counts.w` set while the material is anti-tiled (as [`FEATURE_HEIGHT_BLEND`]).
pub const FEATURE_ANTI_TILING: u32 = 2;

/// Bit of `counts.w` set while the material's pipeline marches its height maps (as
/// [`FEATURE_HEIGHT_BLEND`]).
pub const FEATURE_PARALLAX: u32 = 4;

impl From<&TerrainLayers> for TerrainLayersUniform {
    fn from(l: &TerrainLayers) -> Self {
        let normals = [&l.normal0, &l.normal1, &l.normal2, &l.normal3, &l.normal4, &l.normal5];
        let normal_bits = normals.iter().enumerate().filter(|(_, n)| n.is_some()).fold(0u32, |b, (i, _)| b | 1 << i);
        let most = if l.tile > 0.0 { FOLDED_LAYERS } else { FOLDED_LAYERS_WITH_UV };
        let key = TerrainLayersKey::from(l);
        let features = if l.height_blend { FEATURE_HEIGHT_BLEND } else { 0 } | if key.anti_tiling { FEATURE_ANTI_TILING } else { 0 } | if key.parallax { FEATURE_PARALLAX } else { 0 };
        let repeat = if nvf_assets::terrain_sampling::repeat_valid(l.texture_repeat) { l.texture_repeat } else { 0.0 };
        let two_comp = (l.two_comp_normals & normal_bits) << TWO_COMP_NORMAL_BITS_SHIFT;
        let bits = normal_bits | l.height_bits() << HEIGHT_BITS_SHIFT | two_comp;
        let k = l.parallax_depth.factor();
        let grow = k.max(1.0);
        let parallax = Vec4::new(l.parallax_scale() * grow, PARALLAX_LAYERS * grow, PARALLAX_FADE.0, PARALLAX_FADE.1);
        let d = l.layer_depths().map(|d| d * k);
        TerrainLayersUniform {
            counts: UVec4::new(l.count.min(most as u32), bits, u32::from(l.burn.is_some()), features),
            tile: Vec4::new(l.tile.max(0.0), repeat, l.parallax_contrast.strength(), 0.0),
            height: height_blend_params().uniform(),
            parallax,
            depths_low: Vec4::new(d[0], d[1], d[2], d[3]),
            depths_high: Vec4::new(d[4], d[5], l.marched_base_depth() * k, 0.0),
        }
    }
}

/// The part of [`TerrainLayers`] that selects the pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TerrainLayersKey {
    pub height_blend: bool,
    /// Anti-tiling asked for and a texture repeat to place it with.
    pub anti_tiling: bool,
    /// [design] The mesh terrain blend's unlit bake copy of a folded base (#2661,
    /// terrain_surface.rs `bake_copy`): `SURFACE_BAKE`, with the two switches above as the
    /// near draw has them, so the colour cache holds what the near draw composes.
    pub surface_bake: bool,
    /// Parallax asked for and a height map to march (module notes, "Parallax"); never on a
    /// bake copy, whose colour stays the unshifted surface's. With anti-tiling too: the march
    /// then runs over the anti-tiling taps (terrain.wesl `parallax_shift_taps`) [design,
    /// #7343; from the #3322 review until then, never with anti-tiling].
    pub parallax: bool,
}

impl From<&TerrainLayers> for TerrainLayersKey {
    fn from(l: &TerrainLayers) -> Self {
        let anti_tiling = l.anti_tiling && nvf_assets::terrain_sampling::repeat_valid(l.texture_repeat);
        TerrainLayersKey { height_blend: l.height_blend, anti_tiling, surface_bake: l.surface_bake, parallax: l.parallax && !l.surface_bake && l.holds_heights() }
    }
}

/// terrain.wesl's switch for height blending, in the main pass only (the prepass and the
/// shadows draw the same depth either way).
pub fn height_blend_def(descriptor: &mut RenderPipelineDescriptor, key: TerrainLayersKey) {
    use bevy::shader::ShaderDefVal;
    if !key.height_blend || descriptor.vertex.shader_defs.contains(&ShaderDefVal::from("PREPASS_PIPELINE")) {
        return;
    }
    if let Some(fragment) = descriptor.fragment.as_mut() {
        fragment.shader_defs.push("TERRAIN_HEIGHT_BLEND".into());
    }
}

/// terrain.wesl's switch for parallax, in the main pass only: the prepass and the shadows
/// draw the unshifted surface (module notes, "Parallax"). With the key's anti-tiling too,
/// beside `TERRAIN_ANTI_TILING`: terrain.wesl then marches over the anti-tiling taps (#7343).
pub fn parallax_def(descriptor: &mut RenderPipelineDescriptor, key: TerrainLayersKey) {
    use bevy::shader::ShaderDefVal;
    if !key.parallax || key.surface_bake || descriptor.vertex.shader_defs.contains(&ShaderDefVal::from("PREPASS_PIPELINE")) {
        return;
    }
    if let Some(fragment) = descriptor.fragment.as_mut() {
        fragment.shader_defs.push("TERRAIN_PARALLAX".into());
    }
}

impl MaterialExtension for TerrainLayers {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if key.bind_group_data.surface_bake {
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader_defs.push("SURFACE_BAKE".into());
            }
        }
        // Land fades in and out with its cell (fade.rs), and is opaque.
        nvf_assets::fade_prepass(descriptor, key.mesh_key);
        nvf_assets::depth_equal(descriptor, key.mesh_key);
        height_blend_def(descriptor, key.bind_group_data);
        parallax_def(descriptor, key.bind_group_data);
        if key.bind_group_data.anti_tiling {
            nvf_assets::terrain_sampling::anti_tiling_defs(descriptor, false);
        }
        if nvf_assets::authored::physical_pbr() && !descriptor.vertex.shader_defs.contains(&bevy::shader::ShaderDefVal::from("PREPASS_PIPELINE")) {
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader_defs.push("NVF_PHYSICAL_PBR".into());
            }
        }
        // The exterior window's bounce volume (rtgi_volume.rs, #3009 exterior S3), in a view that
        // has one: the ground beside a porch as the porch.
        nvf_assets::nif_material::rtgi_ground_opt_in(descriptor, key.mesh_key, key.bind_group_data.surface_bake);
        if !key.bind_group_data.surface_bake {
            nvf_assets::nif_material::surface_weather_opt_in(descriptor);
        }
        Ok(())
    }
}

/// terrain_weights.wesl, imported by terrain.wesl as `nvforever::terrain_weights`.
pub const WEIGHTS_SHADER: Handle<bevy::shader::Shader> = bevy::asset::uuid_handle!("8ec9dd26-246b-49a1-91f0-1368b1a56604");

/// CPU preparation may beat the frame's upload budget. Keep the old material binding
/// until its replacement is in the render world's GPU image store.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[derive(Resource, Clone, Default)]
pub struct MeshNormalUploads(pub std::sync::Arc<std::sync::Mutex<HashMap<AssetId<Image>, bool>>>);

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn check_mesh_normal_uploads(
    upload: Res<MeshNormalUploads>,
    images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
) {
    for (&id, ready) in &mut *upload.0.lock().expect("terrain normal uploads") {
        *ready = images.get(id).is_some();
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn rebind_terrain_normals(
    upload: Res<MeshNormalUploads>,
    cache: Res<TerrainCache>,
    mut textures: ResMut<nvf_assets::TextureCache>,
    images: Res<Assets<Image>>,
    mut separate: ResMut<Assets<NifMaterial>>,
    mut folded: ResMut<Assets<TerrainMaterial>>,
    mut pending: Local<HashMap<AssetId<Image>, Handle<Image>>>,
) {
    pending.extend(textures.terrain_normal_replacements(&images));
    if pending.is_empty() {
        return;
    }
    let mut ready = HashMap::new();
    {
        let mut requests = upload.0.lock().expect("terrain normal uploads");
        pending.retain(|&old, replacement| {
            if *requests.entry(replacement.id()).or_default() {
                ready.insert(old, replacement.clone());
                false
            } else {
                true
            }
        });
        requests.retain(|_, done| !*done);
    }
    if ready.is_empty() {
        return;
    }
    let replace = |slot: &mut Option<Handle<Image>>| {
        let Some(normal) = slot.as_ref().and_then(|h| ready.get(&h.id())) else { return false };
        *slot = Some(normal.clone());
        true
    };
    let mut changed = 0;
    for h in cache.base.values().chain(cache.layer.values()) {
        let Some(mut m) = separate.get_mut(h) else { continue };
        if replace(&mut m.bypass_change_detection().base.normal_map_texture) {
            let _ = m.into_inner(); // Publish one Modified event for the rebound material.
            changed += 1;
        }
    }
    for h in cache.folded.values() {
        let Some(mut asset) = folded.get_mut(h) else { continue };
        let m = asset.bypass_change_detection();
        let mut rebound = replace(&mut m.base.normal_map_texture);
        let e = &mut m.extension;
        for normal in [&mut e.normal0, &mut e.normal1, &mut e.normal2, &mut e.normal3, &mut e.normal4, &mut e.normal5] {
            rebound |= replace(normal);
        }
        if rebound {
            let _ = asset.into_inner();
            changed += 1;
        }
    }
    // Let Bevy release the old GPU assets after all of their readers drop their handles.
    textures.retire_terrain_normals(&ready);
    debug!("terrain BC1 prototype: retired {} variants from the cache, rebound {changed} materials", ready.len());
}

/// The folded materials [`sync_parallax`] (and [`sync_parallax_depth`], [`sync_parallax_contrast`], [`sync_alpha_heights`])
/// edited this frame, one count per edit. The mesh
/// terrain blend's capture refresh passes over a material's Modified events only when they
/// are no more than these and the capture's inputs compare equal (terrain_surface.rs
/// `refresh_captures`); any other edit, even one that leaves the inputs as they were,
/// remakes the capture. Emptied every frame (`Last`): the edits are sent the frame they are
/// made (the switches run before the asset events) and read that frame [design, #3322
/// review].
#[derive(Resource, Default, Debug)]
pub struct ParallaxEdits(pub HashMap<AssetId<TerrainMaterial>, u32>);

/// The Terrain parallax depth row moved ([`TerrainParallaxDepth`]): the folded materials that
/// hold a height map take the new factor in place (their uniform follows; their pipeline key
/// does not change), each edit noted in [`ParallaxEdits`] as the switch's are (the bake copy
/// drops the factor, so the mesh terrain blend does not recapture for these edits alone),
/// logged with how many hold a height map and how many changed. A material without one is not
/// touched: its uniform draws no depth whatever the factor. One given an alpha height later
/// takes the factor then ([`sync_alpha_heights`]), and a new one when it is made
/// ([`TerrainCtx::folded_material`]) [design, #7342]. Values are compared, and given, as their
/// factor ([`TerrainParallaxDepth::factor`]): two values held to the same factor (3 and 2, NaN
/// and 1) are one, so they stamp no material again, and NaN does not stamp every frame.
pub fn sync_parallax_depth(depth: Option<Res<TerrainParallaxDepth>>, mut materials: ResMut<Assets<TerrainMaterial>>, mut edits: Option<ResMut<ParallaxEdits>>, mut last: Local<Option<TerrainParallaxDepth>>) {
    let want = TerrainParallaxDepth(depth.as_deref().copied().unwrap_or_default().factor());
    if *last == Some(want) {
        return;
    }
    let stale: Vec<AssetId<TerrainMaterial>> = materials.iter().filter(|(_, m)| m.extension.parallax_depth.factor() != want.0 && m.extension.holds_heights()).map(|(id, _)| id).collect();
    for id in &stale {
        if let Some(mut m) = materials.get_mut(*id) {
            m.extension.parallax_depth = want;
            if let Some(edits) = edits.as_deref_mut() {
                *edits.0.entry(*id).or_default() += 1;
            }
        }
    }
    if last.is_some() || want != TerrainParallaxDepth::default() {
        let heights = materials.iter().filter(|(_, m)| m.extension.holds_heights()).count();
        info!("terrain: parallax depth {:.0}% ({heights} folded quadrant materials with height maps, {} changed)", want.factor() * 100.0, stale.len());
    }
    *last = Some(want);
}

/// The Terrain parallax contrast row moved ([`TerrainParallaxContrast`]): as
/// [`sync_parallax_depth`], the folded materials that hold a height map take the new part in
/// place (their uniform's `tile.z` follows; their pipeline key does not change), each edit
/// noted in [`ParallaxEdits`] (the bake copy drops the part, so the mesh terrain blend does
/// not recapture for these edits alone), logged with how many hold a height map and how many
/// changed; one without a height map is not touched (the march never reads its heights), one
/// given an alpha height later takes the part then ([`sync_alpha_heights`]), and a new one
/// when it is made ([`TerrainCtx::folded_material`]). Values are compared, and given, as the
/// part drawn ([`TerrainParallaxContrast::strength`]), so values on one step (0.31 and 0.3,
/// NaN and 0) stamp no material again [design, #7403].
pub fn sync_parallax_contrast(contrast: Option<Res<TerrainParallaxContrast>>, mut materials: ResMut<Assets<TerrainMaterial>>, mut edits: Option<ResMut<ParallaxEdits>>, mut last: Local<Option<TerrainParallaxContrast>>) {
    let want = TerrainParallaxContrast(contrast.as_deref().copied().unwrap_or_default().strength());
    if *last == Some(want) {
        return;
    }
    let stale: Vec<AssetId<TerrainMaterial>> = materials.iter().filter(|(_, m)| m.extension.parallax_contrast.strength() != want.0 && m.extension.holds_heights()).map(|(id, _)| id).collect();
    for id in &stale {
        if let Some(mut m) = materials.get_mut(*id) {
            m.extension.parallax_contrast = want;
            if let Some(edits) = edits.as_deref_mut() {
                *edits.0.entry(*id).or_default() += 1;
            }
        }
    }
    if last.is_some() || want != TerrainParallaxContrast::default() {
        let heights = materials.iter().filter(|(_, m)| m.extension.holds_heights()).count();
        info!("terrain: parallax contrast {:.0}% ({heights} folded quadrant materials with height maps, {} changed)", want.strength() * 100.0, stale.len());
    }
    *last = Some(want);
}

/// A layer's height map and its depth.
pub type HeightMap = (Handle<Image>, f32);

/// Where [`sync_alpha_heights`] is: the switch it last followed and the folded materials (their
/// base's and layers' diffuse paths) still to be asked about.
#[derive(Resource, Default)]
pub struct AlphaHeightSync {
    pub last: Option<bool>,
    pub pending: Vec<(Option<String>, Vec<String>, Handle<TerrainMaterial>)>,
    pub changed: usize,
    pub textures: HashSet<String>,
}

/// The main thread's time a frame [`sync_alpha_heights`] may start another layer in (one
/// texture, whole, may go over it) [engineering policy].
pub const ALPHA_HEIGHTS_FRAME: std::time::Duration = std::time::Duration::from_millis(3);

/// The diffuse paths the ground pack test aid writes height-only sets for (nvf_assets
/// `seed_ground_pack`, #3322): every landscape texture the load order `plugins` names (each
/// LTEX's winning definition, its texture set's TX00, as [`TerrainCtx::texture_of`] reads it
/// through `land_texture`) and the default ground texture (a layer without a texture draws
/// it), so every texture a folded layer can draw has one. The LTEX records are read from a
/// load order of the plugins' own, made for this and dropped again (the aid runs before the
/// game's own is built).
pub fn ground_pack_diffuses(plugins: &[fnv_esm::Plugin], schema_dir: &std::path::Path) -> Result<Vec<String>, String> {
    let schema = EsmSchema::load_dir(schema_dir).map_err(|e| format!("{}: {e}", schema_dir.display()))?;
    let lo = LoadOrder::new(plugins).map_err(|e| e.to_string())?;
    Ok(ground_pack_list(fnv_world::land::ltex_diffuses(&lo, &schema).into_iter()))
}

/// [`ground_pack_diffuses`]' list from the LTEX records' diffuses (`None`: no texture set or
/// no TX00): the default ground texture added, sorted, without repeats.
pub fn ground_pack_list(diffuses: impl Iterator<Item = Option<String>>) -> Vec<String> {
    let mut list: Vec<String> = diffuses.flatten().chain([DEFAULT_DIFFUSE.to_string()]).collect();
    list.sort();
    list.dedup();
    list
}

/// What the folded draw's march moves at a point of the landscape, for the terrain parallax
/// readback aid (`crate::terrain_parallax_ab`, #3322): the quadrant's layers as the cell
/// draws them (its own, stitched to its neighbours', [`stitch_layers`]), the first
/// [`folded_layers`] folded into the quadrant's draw and those past them drawn on their own
/// over it (unshifted, module notes "Parallax"), and the folded material the cell made for
/// them ([`TerrainCache`]), with the height maps it holds. A CPU estimate from the painted
/// opacities [design].
#[derive(Debug, Clone, PartialEq)]
pub struct GroundCover {
    pub grid: (i32, i32),
    /// 0 south-west, 1 south-east, 2 north-west, 3 north-east.
    pub quadrant: u8,
    /// Layers folded into the quadrant's draw, those of them with a height map, and the
    /// layers drawn on their own over the folded draw.
    pub folded: usize,
    pub with_heights: usize,
    pub over: usize,
    /// Whether the quadrant has a folded material (none: drawn by the separate materials,
    /// which the march never reaches).
    pub material: bool,
    /// Whether the base has a height map (#3846).
    pub base_height: bool,
    /// The share of the folded blend at the point that has a height map, the layers' and the
    /// base's (the ordered shares, terrain_weights.wesl `terrain_ordered_shares`).
    pub height_share: f32,
    /// The height-mapped layers' part of it.
    pub layer_share: f32,
    /// How much of the folded draw the layers drawn over it hide at the point.
    pub over_cover: f32,
}

impl GroundCover {
    /// How much of what shows at the point the march moves: the height-mapped share, less
    /// what the separately drawn layers hide; 0 without a folded material.
    pub fn shifted(&self) -> f32 {
        if self.material { self.height_share * (1.0 - self.over_cover) } else { 0.0 }
    }

    /// [`Self::shifted`] of the layers' part alone.
    pub fn layers_shifted(&self) -> f32 {
        if self.material { self.layer_share * (1.0 - self.over_cover) } else { 0.0 }
    }

    pub fn describe(&self) -> String {
        format!(
            "cell ({}, {}) quadrant {}: {} folded layers ({} with height maps{}{}), {} drawn over them; shifted share {:.2} (height-mapped {:.2}, hidden by the layers over them {:.2})",
            self.grid.0,
            self.grid.1,
            self.quadrant,
            self.folded,
            self.with_heights,
            if self.base_height { ", the base too" } else { "" },
            if self.material { "" } else { "; no folded material" },
            self.over,
            self.shifted(),
            self.height_share,
            self.over_cover
        )
    }
}

/// One quadrant's layers as [`GroundCover`] reads them.
#[derive(Debug, Clone, Default)]
pub struct QuadCover {
    /// The opacity grids of the quadrant's drawn layers in drawing order ([`alpha_grid`]).
    grids: Vec<Vec<f32>>,
    /// How many of them are folded.
    pub folded: usize,
    /// The folded material's height-map bits, when there is one.
    pub bits: Option<u32>,
}

/// A cell's [`GroundCover`]s, prepared once (the layers loaded and stitched, the materials
/// looked up), for asking many points.
#[derive(Debug, Clone)]
pub struct CellCover {
    pub grid: (i32, i32),
    pub quads: [QuadCover; 4],
}

impl CellCover {
    /// `None` without landscape at grid square `grid` (or outside the worldspace).
    pub fn new(world: &WorldData, cache: &TerrainCache, materials: &Assets<TerrainMaterial>, tile: f32, grid: (i32, i32)) -> Option<CellCover> {
        let lands = world.land_ids(grid);
        let parts = LandParts { heights: false, normals: false, colors: false, layers: true };
        let land = load_land(world.lo, world.schema, lands[1][1]?, parts)?;
        let around = NEIGHBOURS.map(|(dx, dy)| lands[(dy + 1) as usize][(dx + 1) as usize].and_then(|id| load_land(world.lo, world.schema, id, parts)).map(|l| l.layers));
        let drawn = stitch_layers(&land.layers, &around);
        let most = folded_layers(tile);
        let shader_tile = if most == FOLDED_LAYERS { tile } else { 0.0 };
        // The texture a layer draws, as `TerrainCtx::texture_of` resolved it (`None`: not
        // resolved, or an LTEX without a diffuse, which keeps a quadrant from folding).
        let name = |ltex: Option<u32>| -> Option<String> {
            match ltex {
                None => Some(DEFAULT_DIFFUSE.to_string()),
                Some(id) => cache.textures.get(&id).cloned().flatten(),
            }
        };
        let quads = std::array::from_fn(|q| {
            let q = q as u8;
            let layers: Vec<&Layer> = quadrant_layers(&drawn, q).into_iter().map(|(_, l)| l).collect();
            let folded = layers.len().min(most);
            let base = drawn.iter().rev().find(|l| l.base && l.quadrant == q).and_then(|b| b.texture);
            let first: Option<Vec<String>> = layers.iter().take(most).map(|l| name(l.texture)).collect();
            let bits = first
                .and_then(|f| { let tiled = shader_tile > 0.0 && !f.is_empty(); cache.folded.get(&(name(base), f, tiled)) })
                .and_then(|h| materials.get(h))
                .map(|m| m.extension.height_bits());
            // The folded layers, then those drawn on their own over them: only the ones the
            // cell made a material for (`quadrant_draws` leaves out a layer whose texture
            // set has no diffuse or whose diffuse does not load), by their rank.
            let over = layers.iter().enumerate().skip(folded).filter(|(rank, l)| name(l.texture).is_some_and(|t| cache.layer.contains_key(&(t, *rank)))).map(|(_, l)| *l);
            QuadCover { grids: layers.iter().take(folded).copied().chain(over).map(alpha_grid).collect(), folded, bits }
        });
        Some(CellCover { grid, quads })
    }

    /// At cell-local `(x, y)` (game units from the cell's south-west corner).
    pub fn at(&self, x: f32, y: f32) -> GroundCover {
        let half = fnv_world::CELL_SIZE / 2.0;
        let (qx, qy) = (usize::from(x >= half), usize::from(y >= half));
        let q = qy * 2 + qx;
        let spacing = fnv_world::land::SPACING;
        let (u, v) = ((x - qx as f32 * half) / spacing, (y - qy as f32 * half) / spacing);
        let quad = &self.quads[q];
        let (layer_share, base_share, over_cover) = cover_shares(&quad.grids, quad.folded, quad.bits.unwrap_or(0), u, v);
        GroundCover {
            grid: self.grid,
            quadrant: q as u8,
            folded: quad.folded,
            with_heights: quad.bits.map_or(0, |b| (b & LAYER_BITS).count_ones() as usize),
            base_height: quad.bits.is_some_and(|b| b >> BASE_HEIGHT != 0),
            over: quad.grids.len() - quad.folded,
            material: quad.bits.is_some(),
            height_share: layer_share + base_share,
            layer_share,
            over_cover,
        }
    }
}

/// [`GroundCover`] at a point of the worldspace (game units); `None` without landscape there.
pub fn ground_cover(world: &WorldData, cache: &TerrainCache, materials: &Assets<TerrainMaterial>, tile: f32, x: f32, y: f32) -> Option<GroundCover> {
    let size = fnv_world::CELL_SIZE;
    let grid = ((x / size).floor() as i32, (y / size).floor() as i32);
    Some(CellCover::new(world, cache, materials, tile, grid)?.at(x - grid.0 as f32 * size, y - grid.1 as f32 * size))
}

/// An opacity grid ([`alpha_grid`]) at quadrant grid coordinates `(u, v)` (vertex steps from
/// the quadrant's south-west corner), on the stored triangles the meshes interpolate it on
/// (each grid square split along its south-west to north-east diagonal, [`stored_weights`]'s
/// rule, which [`refine_quad`] gives the drawn vertices; a point on the last row or column on
/// the square before it).
pub fn opacity_at(g: &[f32], u: f32, v: f32) -> f32 {
    let max = (QUAD_SIDE - 1) as f32;
    let (u, v) = (u.clamp(0.0, max), v.clamp(0.0, max));
    let (c, r) = ((u.floor() as usize).min(QUAD_SIDE - 2), (v.floor() as usize).min(QUAD_SIDE - 2));
    let (fx, fy) = (u - c as f32, v - r as f32);
    let a = |r: usize, c: usize| g[r * QUAD_SIDE + c];
    let (sw, se, nw, ne) = (a(r, c), a(r, c + 1), a(r + 1, c), a(r + 1, c + 1));
    if fx >= fy {
        sw * (1.0 - fx) + se * (fx - fy) + ne * fy
    } else {
        sw * (1.0 - fy) + nw * (fy - fx) + ne * fx
    }
}

/// For a quadrant's layers' opacity `grids` in drawing order, the first `folded` folded with
/// height-map bits `bits`: the height-mapped layers' ordered share of the folded blend at
/// `(u, v)`, the base's when it has a height map (else 0), and how much the layers past the
/// folded ones hide of it there.
pub fn cover_shares(grids: &[Vec<f32>], folded: usize, bits: u32, u: f32, v: f32) -> (f32, f32, f32) {
    let mut remaining = 1.0f32;
    let mut height_share = 0.0f32;
    for k in (0..folded.min(grids.len())).rev() {
        let paint = opacity_at(&grids[k], u, v);
        if bits & (1 << k) != 0 {
            height_share += paint * remaining;
        }
        remaining *= 1.0 - paint;
    }
    let through: f32 = grids.iter().skip(folded).map(|g| 1.0 - opacity_at(g, u, v)).product();
    (height_share, if bits >> BASE_HEIGHT & 1 != 0 { remaining } else { 0.0 }, 1.0 - through)
}

/// The height-map slots of a folded material (each layer's in the layers' order, up to
/// [`FOLDED_LAYERS`]; `None` for a layer without one) and each layer's depth, its set's (0
/// without a height map) [design, #3322].
pub fn layer_height_slots(layers: Vec<Option<(Handle<Image>, f32)>>) -> ([Option<Handle<Image>>; FOLDED_LAYERS], [f32; FOLDED_LAYERS]) {
    let mut slots: [Option<Handle<Image>>; FOLDED_LAYERS] = Default::default();
    let mut depths = [0.0f32; FOLDED_LAYERS];
    for ((slot, depth), height) in slots.iter_mut().zip(&mut depths).zip(layers) {
        if let Some((image, d)) = height {
            *slot = Some(image);
            *depth = d;
        }
    }
    (slots, depths)
}

/// The landscape's StandardMaterial for a diffuse texture and normal map ([`TerrainCtx::surface`]).
/// Anti-tiling's surface set-up (nvf_assets terrain_pbr.wesl) reads exactly what this holds:
/// the colour, the diffuse texture, the normal map and scalar values (the contract test).
pub fn surface_material(image: Option<Handle<Image>>, normal: Option<Handle<Image>>) -> StandardMaterial {
    StandardMaterial {
        base_color: if image.is_some() { Color::WHITE } else { Color::srgb(0.45, 0.42, 0.38) },
        base_color_texture: image,
        normal_map_texture: normal,
        // Green points down the image, as on NIF shapes (docs/spec-notes/nif.md §6
        // "Normal maps").
        flip_normal_map_y: true,
        // Also the targets of the mesh terrain blend's full shading (#2661).
        perceptual_roughness: nvf_assets::nif_surface_blend::LAND_PERCEPTUAL_ROUGHNESS,
        reflectance: nvf_assets::nif_surface_blend::LAND_REFLECTANCE,
        ..default()
    }
}

/// A landscape NIF material (a quadrant's base or a layer drawn on its own): `base` with
/// the texture repeat `repeat` (which marks it as the landscape's for [`sync_anti_tiling`])
/// and the anti-tiling switch.
pub fn terrain_nif_material(base: StandardMaterial, repeat: f32, anti_tiling: bool) -> NifMaterial {
    let mut m = nif_material(base);
    m.extension.terrain_repeat = repeat;
    m.extension.anti_tiling = anti_tiling;
    m
}

pub fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Sign (w) of the terrain's vertex tangents: the one Bevy's tangent generator gives a mesh
/// whose texture coordinates grow with x and y (checked in the tests), so the normal maps
/// are read in the same frame as on NIF shapes. With `flip_normal_map_y`, red tilts the
/// normal towards +u (east) and green towards +v (north).
pub const TANGENT_SIGN: f32 = -1.0;

/// Vertices along a quadrant's side on a surface of `sub` squares per grid square.
pub fn quad_side(sub: usize) -> usize {
    (QUAD_SIDE - 1) * sub + 1
}

/// The vertices of a grid with `side` vertices a side (the LAND's 33 or a quadrant's 17)
/// and their weights at its point (`fr`, `fc`) refined `sub` times: the stored triangle
/// (south-west → north-east split) the point lies in. A grid vertex is itself, weight 1.
pub fn stored_weights(fr: usize, fc: usize, sub: usize, side: usize) -> [(usize, f32); 3] {
    let (r, c) = (fr / sub, fc / sub);
    if fr.is_multiple_of(sub) && fc.is_multiple_of(sub) {
        let i = r * side + c;
        return [(i, 1.0), (i, 0.0), (i, 0.0)];
    }
    let (fy, fx) = ((fr % sub) as f32 / sub as f32, (fc % sub) as f32 / sub as f32);
    // A point on the last row or column lies on the square before it.
    let (r, fy) = if r == side - 1 { (r - 1, 1.0) } else { (r, fy) };
    let (c, fx) = if c == side - 1 { (c - 1, 1.0) } else { (c, fx) };
    let (sw, se, nw, ne) = (r * side + c, r * side + c + 1, (r + 1) * side + c, (r + 1) * side + c + 1);
    if fx >= fy {
        [(sw, 1.0 - fx), (se, fx - fy), (ne, fy)]
    } else {
        [(sw, 1.0 - fy), (nw, fy - fx), (ne, fx)]
    }
}

/// A quadrant's 17 × 17 grid (a layer's opacities) on the quadrant's vertices of a surface
/// of `sub` squares per grid square, interpolated on the stored triangles.
pub fn refine_quad(grid: &[f32], sub: usize) -> Vec<f32> {
    if sub == 1 {
        return grid.to_vec();
    }
    let qs = quad_side(sub);
    (0..qs * qs).map(|v| stored_weights(v / qs, v % qs, sub, QUAD_SIDE).iter().map(|&(k, w)| w * grid[k]).sum()).collect()
}

/// Squares per LAND grid square and side a quadrant of `surface` is drawn with as `draw`
/// says (#2676): the surface's own, or half of them drawn with step 2.
pub fn drawn_sub(surface: &Surface, draw: QuadrantDraw) -> usize {
    surface.sub() / surface.draw_step(draw)
}

/// [`quadrant_mesh`] drawn as `draw` says (`fnv_world::land_surface::QuadrantDraw`, #2676):
/// every surface vertex or every other one, with its coarse sides on the straight
/// segments of a coarser neighbour. `alpha` is on the drawn vertices ([`refine_quad`] by
/// [`drawn_sub`]). The colours and opacities are the stored triangles' at each drawn
/// vertex either way (a coarse side's moved vertices keep theirs: the stored triangles are
/// linear along a quadrant's side, so they are what the neighbour interpolates there).
pub fn quadrant_mesh_drawn(land: &Land, surface: &Surface, q: u8, draw: QuadrantDraw, alpha: Option<&[f32]>, cell_origin: Vec2, tile: f32) -> Option<Mesh> {
    let (sub, side) = (surface.sub(), surface.side());
    let grid = surface.drawn_quadrant(q, draw);
    let qs = grid.side;
    let n = qs * qs;
    let (mut pos, mut nor, mut uv, mut col) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    let mut tan = Vec::with_capacity(n);
    // Smoothed: the vertex colours in linear light at the LAND vertices, interpolated below.
    let linear: Option<Vec<[f32; 3]>> = if sub > 1 { land.colors.as_ref().map(|v| v.iter().map(|c| c.map(srgb_to_linear)).collect()) } else { None };
    for r in 0..qs {
        for c in 0..qs {
            let (gr, gc) = grid.surface_vertex(r, c);
            let i = gr * side + gc;
            let v = r * qs + c;
            let p = grid.positions[v];
            let (x, y) = (p[0], p[1]);
            pos.push(p);
            let normal = match &grid.normals {
                Some(nm) => Vec3::from_array(nm[v]).normalize_or(Vec3::Z),
                // As stored the surface is the LAND grid: vertex i is LAND vertex i.
                None => land
                    .normals
                    .as_ref()
                    .map(|v| Vec3::new(v[i][0] as f32, v[i][1] as f32, v[i][2] as f32).normalize_or(Vec3::Z))
                    .unwrap_or(Vec3::Z),
            };
            nor.push(normal.to_array());
            // East (the direction of +u) laid into the surface.
            let east = (Vec3::X - normal * normal.x).normalize_or(Vec3::X);
            tan.push([east.x, east.y, east.z, TANGENT_SIGN]);
            let (wx, wy) = (cell_origin.x + x, cell_origin.y + y);
            uv.push([wx / tile, wy / tile]);
            let rgb = match &linear {
                Some(lin) => stored_weights(gr, gc, sub, SIDE).iter().fold([0.0; 3], |acc, &(k, w)| [acc[0] + w * lin[k][0], acc[1] + w * lin[k][1], acc[2] + w * lin[k][2]]),
                None => land.colors.as_ref().map_or([1.0; 3], |v| v[i].map(srgb_to_linear)),
            };
            let a = alpha.map_or(1.0, |a| a[v]);
            col.push([rgb[0], rgb[1], rgb[2], a]);
        }
    }
    let mut idx = Vec::with_capacity((qs - 1) * (qs - 1) * 6);
    // A layer keeps only the triangles it paints: one whose three corners have opacity 0
    // blends to exactly what lies under it (its alpha is 0 across the triangle), so it
    // is left out [engineering choice: the same picture; most layers paint patches, and
    // drawing them over whole quadrants cost about a millisecond of blended terrain a
    // frame outdoors at 1440p, docs/design/frame-rate-audit.md, terrain texture layers,
    // #1886].
    let paints = |t: [u32; 3]| alpha.is_none_or(|a| t.iter().any(|&v| a[v as usize] > 0.0));
    for r in 0..qs - 1 {
        for c in 0..qs - 1 {
            let i = (r * qs + c) as u32;
            let (e, nn, ne) = (i + 1, i + qs as u32, i + qs as u32 + 1);
            // Counter-clockwise seen from above (+z), as the collision's triangles
            // (`Surface::triangles`).
            for t in [[i, e, ne], [i, ne, nn]] {
                if paints(t) {
                    idx.extend_from_slice(&t);
                }
            }
        }
    }
    if idx.is_empty() {
        return None;
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tan);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    mesh.insert_indices(Indices::U32(idx));
    Some(mesh)
}

/// The neighbouring cells' grid squares, in the order [`stitch_layers`] takes their
/// layers: north, east, south, west.
pub const NEIGHBOURS: [(i32, i32); 4] = [(0, 1), (1, 0), (0, -1), (-1, 0)];
pub const NORTH: usize = 0;
pub const EAST: usize = 1;
pub const SOUTH: usize = 2;
pub const WEST: usize = 3;

/// The positions along one side of a quadrant's 17 × 17 grid, west → east or south →
/// north (rows run south → north, world.md §3).
pub fn edge_position(side: usize, k: usize) -> usize {
    let last = QUAD_SIDE - 1;
    match side {
        NORTH => last * QUAD_SIDE + k,
        SOUTH => k,
        EAST => k * QUAD_SIDE + last,
        _ => k * QUAD_SIDE,
    }
}

/// The quadrant across `side` of quadrant `q` (0 south-west, 1 south-east, 2 north-west,
/// 3 north-east): in the same cell (`None`) or in the neighbouring cell on that side.
pub fn across(q: u8, side: usize) -> (Option<usize>, u8) {
    match side {
        EAST if q.is_multiple_of(2) => (None, q + 1),
        EAST => (Some(EAST), q - 1),
        WEST if q % 2 == 1 => (None, q - 1),
        WEST => (Some(WEST), q + 1),
        NORTH if q < 2 => (None, q + 2),
        NORTH => (Some(NORTH), q - 2),
        SOUTH if q >= 2 => (None, q - 2),
        _ => (Some(SOUTH), q + 2),
    }
}

/// [`folded_mesh`] drawn as `draw` says ([`quadrant_mesh_drawn`]).
pub fn folded_mesh_drawn(land: &Land, surface: &Surface, q: u8, draw: QuadrantDraw, alphas: &[&[f32]], cell_origin: Vec2, tile: f32) -> Option<Mesh> {
    use bevy::mesh::VertexAttributeValues;
    let mut mesh = quadrant_mesh_drawn(land, surface, q, draw, None, cell_origin, tile)?;
    let at = |k: usize, v: usize| alphas.get(k).map_or(0.0, |a| a[v]);
    let n = quad_side(drawn_sub(surface, draw)).pow(2);
    if let Some(VertexAttributeValues::Float32x4(col)) = mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR) {
        for (v, c) in col.iter_mut().enumerate() {
            c[3] = at(0, v);
        }
    }
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, (0..n).map(|v| [at(1, v), at(2, v)]).collect::<Vec<_>>());
    if let Some(VertexAttributeValues::Float32x4(tan)) = mesh.attribute_mut(Mesh::ATTRIBUTE_TANGENT) {
        for (v, t) in tan.iter_mut().enumerate() {
            t[3] = TANGENT_SIGN * (1.0 + at(3, v));
        }
    }
    if folded_layers(tile) == FOLDED_LAYERS {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, (0..n).map(|v| [at(4, v), at(5, v)]).collect::<Vec<_>>());
    }
    Some(mesh)
}

/// A layer's opacity over the 17 × 17 grid.
pub fn alpha_grid(l: &Layer) -> Vec<f32> {
    let mut alpha = vec![0.0f32; QUAD_SIDE * QUAD_SIDE];
    for &(p, o) in &l.alpha {
        if let Some(a) = alpha.get_mut(p as usize) {
            *a = o.clamp(0.0, 1.0);
        }
    }
    alpha
}

/// The opacity a cell's (or a neighbour's) layers give texture `tex` in quadrant `q`
/// (several layers of one texture: the most), `None` when no layer paints it there.
fn texture_grid(layers: &[Layer], q: u8, tex: Option<u32>) -> Option<Vec<f32>> {
    layers.iter().filter(|l| !l.base && l.quadrant == q && l.texture == tex).map(alpha_grid).reduce(|a, b| a.iter().zip(&b).map(|(x, y)| x.max(*y)).collect())
}

/// The texture layers a cell is drawn with: its own, stitched to the quadrants across
/// each quadrant edge, inside the cell and in the neighbouring cells (`neighbours`, by
/// side: [`NEIGHBOURS`]; `None` where there is no landscape or it is not read).
///
/// Each quadrant's layers come from its own record, so along a shared edge the two sides
/// can disagree and the ground changes texture along a straight line: at save 36 (cell
/// (−14, −17), issue #2089) the south cell paints LTEX 000357BA at up to 1.00 along its
/// north edge and the north cell has no layer of it [observed: `fnvtool world land
/// --full`; world.md §3 counts the disagreeing edges]. The rule [design; what the original
/// does at such edges is not known]: at every vertex of a shared edge a texture layer's
/// opacity is the larger of the two sides'; a quadrant with no layer of a texture its
/// neighbour paints on the edge gets one, drawn over its own layers in the neighbour's
/// order, painted on the edge only (it fades out across the next grid square). A texture
/// that is the quadrant's own base is not added (the base shows it), and bases are left
/// as they are. Both cells take the larger value from the same records, so they agree.
/// Corners shared only diagonally are not looked at.
pub fn stitch_layers(own: &[Layer], neighbours: &[Option<Vec<Layer>>; 4]) -> Vec<Layer> {
    let mut out: Vec<Layer> = own.to_vec();
    // Stitched grids of `out`'s non-base layers, by index; added layers after them.
    let mut grids: HashMap<usize, Vec<f32>> = HashMap::new();
    for q in 0..4u8 {
        let base_tex = own.iter().rev().find(|l| l.base && l.quadrant == q).and_then(|b| b.texture);
        let top = own.iter().filter(|l| l.quadrant == q).map(|l| l.layer).max().unwrap_or(-1);
        let mut added = 0i16;
        for side in [NORTH, EAST, SOUTH, WEST] {
            let (cell, q2) = across(q, side);
            let Some(theirs) = (match cell {
                None => Some(own),
                Some(c) => neighbours[c].as_deref(),
            }) else {
                continue;
            };
            let opposite = (side + 2) % 4;
            let mut their_layers: Vec<&Layer> = theirs.iter().filter(|l| !l.base && l.quadrant == q2).collect();
            their_layers.sort_by_key(|l| l.layer);
            for l in their_layers {
                let tex = l.texture;
                if tex == base_tex {
                    continue;
                }
                let their_grid = alpha_grid(l);
                let edge: Vec<(usize, f32)> = (0..QUAD_SIDE).map(|k| (edge_position(side, k), their_grid[edge_position(opposite, k)])).filter(|e| e.1 > 0.0).collect();
                if edge.is_empty() {
                    continue;
                }
                let i = match out.iter().position(|o| !o.base && o.quadrant == q && o.texture == tex) {
                    Some(i) => i,
                    None => {
                        added += 1;
                        out.push(Layer { quadrant: q, texture: tex, layer: top + added, base: false, alpha: Vec::new() });
                        out.len() - 1
                    }
                };
                let g = grids.entry(i).or_insert_with(|| texture_grid(own, q, tex).unwrap_or_else(|| vec![0.0; QUAD_SIDE * QUAD_SIDE]));
                for (p, a) in edge {
                    g[p] = g[p].max(a);
                }
            }
        }
    }
    for (i, g) in grids {
        out[i].alpha = g.iter().enumerate().filter(|(_, a)| **a > 0.0).map(|(p, a)| (p as u16, *a)).collect();
    }
    out
}

/// A quadrant's layers over its base, in drawing order, with their index in `layers`.
pub fn quadrant_layers(layers: &[Layer], q: u8) -> Vec<(usize, &Layer)> {
    let mut layers: Vec<_> = layers.iter().enumerate().filter(|(_, l)| !l.base && l.quadrant == q).collect();
    layers.sort_by_key(|(_, l)| l.layer);
    layers
}

/// One quadrant's meshes as drawn ([`build_quadrant`]): its base, the blended mesh of each
/// drawn layer (by its index in the cell's drawn layers) and its base with its first
/// [`folded_layers`] layers folded in ([`folded_mesh`]; none for a quadrant without layers).
#[derive(Default)]
pub struct QuadMeshes {
    pub base: Option<Mesh>,
    pub layers: HashMap<usize, Mesh>,
    pub folded: Option<Mesh>,
}

/// Build quadrant `q`'s meshes over `surface` as `draw` says (on a worker thread: when a
/// cell is read ahead, or when 4 × 4 near redraws a quadrant at another level,
/// `crate::terrain_lod`).
pub fn build_quadrant(land: &Land, surface: &Surface, layers: &[Layer], q: u8, draw: QuadrantDraw, origin: Vec2, tile: f32) -> QuadMeshes {
    let mut out = QuadMeshes { base: quadrant_mesh_drawn(land, surface, q, draw, None, origin, tile), ..default() };
    let quad = quadrant_layers(layers, q);
    let sub = drawn_sub(surface, draw);
    let alphas: Vec<Vec<f32>> = quad.iter().map(|(_, l)| refine_quad(&alpha_grid(l), sub)).collect();
    for ((i, _), alpha) in quad.iter().zip(&alphas) {
        if let Some(mesh) = quadrant_mesh_drawn(land, surface, q, draw, Some(alpha), origin, tile) {
            out.layers.insert(*i, mesh);
        }
    }
    if !alphas.is_empty() {
        let first: Vec<&[f32]> = alphas.iter().take(folded_layers(tile)).map(Vec::as_slice).collect();
        out.folded = folded_mesh_drawn(land, surface, q, draw, &first, origin, tile);
    }
    out
}

/// A cell's landscape, read and its quadrant meshes built (on a worker thread when it is
/// read ahead, world.rs).
pub struct TerrainPrep {
    pub grid: (i32, i32),
    /// The cell's landscape as the data has it (grass and footsteps read its layers).
    pub land: Land,
    /// The surface the meshes are built on, stored or smoothed (the collision's too).
    pub surface: Surface,
    /// The layers drawn: the land's, stitched to the neighbours' ([`stitch_layers`]).
    pub layers: Vec<Layer>,
    /// Each quadrant's meshes, and how they are drawn.
    pub quads: [QuadMeshes; 4],
    pub draw: QuadrantDraw,
    /// The cell's south-west corner (game space).
    pub origin: Vec2,
    /// The texture repeat the meshes were built for.
    pub tile: f32,
}

/// Read LAND `land_id` of grid square `grid` and build its meshes (`tile`: world units per
/// texture repeat, [`TerrainSettings::tile`]); `lands`: the LAND of the grid squares around
/// it (`fnv_world::land_surface::LandIds`), whose texture layers its own are stitched to
/// ([`NEIGHBOURS`]) and, when `spec` (`nvf_play::smooth_terrain::spec`, taken when the job
/// is made) smooths, whose heights the smoothed surface reads along its edges; every
/// quadrant drawn as `draw` says (in full, or 2 × 2 at first under 4 × 4 near:
/// `crate::terrain_lod::first_draw`). `None`: no landscape or no heights.
#[allow(clippy::too_many_arguments)]
pub fn prepare_terrain(lo: &LoadOrder, schema: &EsmSchema, land_id: u32, grid: (i32, i32), tile: f32, lands: LandIds, spec: SurfaceSpec, draw: QuadrantDraw) -> Option<TerrainPrep> {
    let land = load_land(lo, schema, land_id, LandParts::ALL)?;
    let centre = land.heights.as_ref()?;
    let surface = match spec {
        SurfaceSpec::Smoothed(params) => {
            let mut ids = lands;
            ids[1][1] = None;
            let mut around = load_heights(lo, schema, &ids, true);
            around[1][1] = Some(centre.clone());
            Surface::smoothed(&block_of(&around), params)?
        }
        SurfaceSpec::Stored => Surface::stored(centre),
    };
    let parts = LandParts { heights: false, normals: false, colors: false, layers: true };
    let around = NEIGHBOURS.map(|(dx, dy)| lands[(dy + 1) as usize][(dx + 1) as usize].and_then(|id| load_land(lo, schema, id, parts)).map(|l| l.layers));
    Some(prepare_land_on(land, surface, &around, grid, tile, draw))
}

/// [`prepare_terrain`] once the records are read: `land` with its `surface`, the
/// neighbours' layers by side ([`NEIGHBOURS`]), every quadrant drawn as `draw` says.
pub fn prepare_land_on(land: Land, surface: Surface, around: &[Option<Vec<Layer>>; 4], grid: (i32, i32), tile: f32, draw: QuadrantDraw) -> TerrainPrep {
    let layers = stitch_layers(&land.layers, around);
    let origin = Vec2::new(grid.0 as f32 * fnv_world::CELL_SIZE, grid.1 as f32 * fnv_world::CELL_SIZE);
    let quads = std::array::from_fn(|q| build_quadrant(&land, &surface, &layers, q as u8, draw, origin, tile));
    TerrainPrep { grid, land, surface, layers, quads, draw, origin, tile }
}

impl TerrainPrep {
    /// [design] The landscape textures its quadrants draw, as `quadrant_draws` asks
    /// `TerrainCtx::texture_of` for them: each quadrant's base (its last base layer's LTEX,
    /// the default ground without one) and painted layers, as (diffuse, normal) paths
    /// relative to `textures\`, each LTEX once. Read on the read pool with the cell
    /// (`world::read_ahead_cells`) so their files are decoded there, not opened on the main
    /// thread when the cell is drawn. An LTEX without a diffuse draws none and lists none.
    pub fn textures(&self, lo: &LoadOrder, schema: &EsmSchema) -> Vec<(String, Option<String>)> {
        drawn_texture_ids(&self.layers)
            .into_iter()
            .filter_map(|id| match id {
                None => Some((DEFAULT_DIFFUSE.to_string(), Some(DEFAULT_NORMAL.to_string()))),
                Some(id) => {
                    let t = land_texture(lo, schema, id)?;
                    Some((t.diffuse?, t.normal))
                }
            })
            .collect()
    }
}

/// The LTEX (`None`: the default ground) the quadrants of a cell with the drawn `layers`
/// take their textures from, each once, by quadrant: the base `quadrant_draws` picks (the
/// last base layer of the quadrant) and the painted layers (`quadrant_layers`).
pub fn drawn_texture_ids(layers: &[Layer]) -> Vec<Option<u32>> {
    let mut out: Vec<Option<u32>> = Vec::new();
    let mut push = |id: Option<u32>| {
        if !out.contains(&id) {
            out.push(id);
        }
    };
    for q in 0..4u8 {
        push(layers.iter().rev().find(|l| l.base && l.quadrant == q).and_then(|b| b.texture));
        for (_, l) in quadrant_layers(layers, q) {
            push(l.texture);
        }
    }
    out
}

/// A mesh of a cell's land (its base or a texture layer over it).
#[derive(Component)]
pub struct LandMesh;

/// The quadrant (0 south-west, 1 south-east, 2 north-west, 3 north-east) a [`LandMesh`]
/// draws, so 4 × 4 near can replace one quadrant's meshes (`crate::terrain_lod`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LandQuadrant(pub u8);

/// What a cell's quadrants are redrawn from (`crate::terrain_lod`, 4 × 4 near): its
/// landscape, surface, drawn layers, origin and texture repeat, as the cell was spawned
/// with them.
pub struct TerrainSource {
    pub land: Land,
    pub surface: Surface,
    pub layers: Vec<Layer>,
    pub origin: Vec2,
    pub tile: f32,
}

/// An empty capture of the cell at `grid`, before its quadrants' draws are added. [design]
/// #2149/#2661: the ground heights the mesh terrain blend measures against are the drawn
/// `surface`'s own (`side() * side()`, row-major: the stored LAND heights as stored, every
/// vertex of the smoothed surface where it smooths); the blend's height atlas holds that
/// surface's triangles (terrain_surface.rs `encode_height_cell`).
pub fn surface_cell(world: &WorldData, grid: (i32, i32), surface: &Surface) -> crate::terrain_surface::SurfaceCell {
    use crate::terrain_surface::{CapturePath, SurfaceCell};
    SurfaceCell {
        world: world.world, grid, heights: surface.heights().to_vec(), quadrants: Vec::new(),
        paths: [CapturePath::HeightOnly("missing-base-mesh"); 4],
        content_revision: crate::terrain_surface::capture_revision(), sources: vec![], dependencies: default(),
        detail: default(),
    }
}

/// [design] Round 10a: the vertex attributes of a base draw's mesh that the mesh terrain
/// blend's landscape detail interpolates (linear vertex colour, normal, tangent direction;
/// game space) and the tangents' handedness, read from the very mesh drawn
/// ([`quadrant_mesh_drawn`] or [`folded_mesh_drawn`], whose tangent's fourth number keeps
/// the sign of [`TANGENT_SIGN`]) at its LAND vertices. The detail holds a quadrant's
/// 17 × 17 LAND vertices: of a mesh drawn finer (#2149, #2676; a full, half or coarse-sided
/// draw) it takes the vertices that lie on them, every `stride`-th of each row and column.
/// [design] #2149/#2661, a known approximation: as stored, and for the tint and the
/// opacities always (they are linear on the LAND triangles, [`stored_weights`],
/// [`refine_quad`]), the detail interpolated over a LAND triangle is what the drawn mesh
/// has; with smoothing the normal and tangent are the surface's at the LAND vertices,
/// interpolated linearly over the LAND triangle, while the drawn mesh has the surface's
/// normal (and its tangent) at every finer vertex, so the detail's shading follows the
/// smoothed ground's curvature only from one LAND vertex to the next. `None` for a mesh
/// that is no such grid.
pub struct DetailVertices { pub tint: Vec<[f32; 3]>, pub normal: Vec<[f32; 3]>, pub tangent: Vec<[f32; 3]>, pub sign: f32 }
pub fn detail_vertices(mesh: &Mesh) -> Option<DetailVertices> {
    use bevy::mesh::VertexAttributeValues as V;
    let Some(V::Float32x3(normal)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else { return None };
    let Some(V::Float32x4(tangent)) = mesh.attribute(Mesh::ATTRIBUTE_TANGENT) else { return None };
    let Some(V::Float32x4(colour)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR) else { return None };
    let sign = tangent.first()?[3].signum();
    let qs = normal.len().isqrt();
    if qs < QUAD_SIDE || qs * qs != normal.len() || !(qs - 1).is_multiple_of(QUAD_SIDE - 1) || tangent.len() != normal.len() || colour.len() != normal.len() {
        return None;
    }
    let stride = (qs - 1) / (QUAD_SIDE - 1);
    let at = |v: usize| (v / QUAD_SIDE) * stride * qs + (v % QUAD_SIDE) * stride;
    let land = 0..QUAD_SIDE * QUAD_SIDE;
    Some(DetailVertices {
        tint: land.clone().map(|v| { let c = colour[at(v)]; [c[0], c[1], c[2]] }).collect(),
        normal: land.clone().map(|v| normal[at(v)]).collect(),
        tangent: land.map(|v| { let t = tangent[at(v)]; [t[0], t[1], t[2]] }).collect(),
        sign,
    })
}

/// [design] #2149/#2661: the mesh terrain blend's bake copy of a drawn quadrant mesh at the
/// LAND grid's resolution. Of a mesh drawn finer than the LAND grid (a row-major `qs × qs`
/// grid, `qs - 1` a multiple of 16: [`quadrant_mesh_drawn`], [`folded_mesh_drawn`], drawn
/// full, half or with coarse sides), the 17 × 17 mesh of its LAND vertices: every attribute
/// taken at those vertices (the stride [`detail_vertices`] takes), and each LAND triangle
/// (split south-west → north-east, as a mesh drawn as stored has it) wherever the drawn mesh
/// has a triangle inside it. The bake draws its copies flat and unlit, and everything it
/// reads is linear on the LAND triangles (the vertex colour and every opacity, packed
/// channels included: [`stored_weights`], [`refine_quad`]; the texture coordinate: the
/// world place over the repeat) or not read for the colour at all (the normals, the
/// tangents' direction, the heights, which the copy flattens), so the copy bakes the same
/// picture (up to float rounding in the interpolation) from about a fifteenth of the vertices at
/// the default 4 × 4. A layer's mesh keeps a LAND triangle exactly where one of its corners
/// paints, as a mesh drawn as stored does ([`quadrant_mesh_drawn`]): its opacity is linear there, so a finer
/// triangle inside it with three unpainted corners would be degenerate. A mesh at the LAND
/// grid's resolution (smoothing off), or one that is no such grid, comes back unchanged.
pub fn land_resolution(mesh: &Mesh) -> Mesh {
    use bevy::mesh::VertexAttributeValues as V;
    let n = mesh.count_vertices();
    let qs = n.isqrt();
    if qs <= QUAD_SIDE || qs * qs != n || !(qs - 1).is_multiple_of(QUAD_SIDE - 1) {
        return mesh.clone();
    }
    let Some(Indices::U32(drawn)) = mesh.indices() else { return mesh.clone() };
    let stride = (qs - 1) / (QUAD_SIDE - 1);
    let at = |v: usize| (v / QUAD_SIDE) * stride * qs + (v % QUAD_SIDE) * stride;
    let land = 0..QUAD_SIDE * QUAD_SIDE;
    let mut out = Mesh::new(mesh.primitive_topology(), mesh.asset_usage);
    for (attribute, values) in mesh.attributes() {
        let picked = match values {
            V::Float32x2(a) => V::Float32x2(land.clone().map(|v| a[at(v)]).collect()),
            V::Float32x3(a) => V::Float32x3(land.clone().map(|v| a[at(v)]).collect()),
            V::Float32x4(a) => V::Float32x4(land.clone().map(|v| a[at(v)]).collect()),
            _ => return mesh.clone(),
        };
        out.insert_attribute(*attribute, picked);
    }
    // The LAND triangle each drawn triangle lies in, from three times its centroid (whole
    // numbers): its LAND square, and whether it lies above the square's diagonal.
    let squares = QUAD_SIDE - 1;
    let s3 = 3 * stride;
    let mut kept = vec![false; squares * squares * 2];
    for t in drawn.as_chunks::<3>().0 {
        let (r, c) = t.iter().fold((0, 0), |(r, c), &v| (r + v as usize / qs, c + v as usize % qs));
        let (sr, sc) = ((r / s3).min(squares - 1), (c / s3).min(squares - 1));
        kept[(sr * squares + sc) * 2 + usize::from(r - sr * s3 > c - sc * s3)] = true;
    }
    let mut idx = Vec::with_capacity(squares * squares * 6);
    for sr in 0..squares {
        for sc in 0..squares {
            let i = (sr * QUAD_SIDE + sc) as u32;
            let (e, nn, ne) = (i + 1, i + QUAD_SIDE as u32, i + QUAD_SIDE as u32 + 1);
            // Counter-clockwise from above, as [`quadrant_mesh_drawn`]'s.
            for (k, t) in [[i, e, ne], [i, ne, nn]].into_iter().enumerate() {
                if kept[(sr * squares + sc) * 2 + k] {
                    idx.extend_from_slice(&t);
                }
            }
        }
    }
    out.insert_indices(Indices::U32(idx));
    out
}

/// [design] Round 10a: one quadrant's detail parts while its draws are made: the base
/// draw's source and vertices, whether its coordinate is cell-local, the drawn overlays'
/// opacity grids and the overflow layers' materials, in drawing order.
pub struct DetailParts {
    pub base: crate::terrain_surface::DetailBase,
    pub vertices: Option<DetailVertices>,
    pub cell_local: bool,
    pub opacity: Vec<Vec<f32>>,
    pub overflow: Vec<Handle<NifMaterial>>,
}

impl DetailParts {
    /// The capture, resolved against the materials the near draw uses; the colour cache
    /// with the reason when the vertices are missing or the overlays exceed the cap.
    /// [design] Round 10a review (second round): materials the detail cannot reproduce
    /// (`ResolvedDetail::from_materials`'s reasons, e.g. an overflow layer already tinted
    /// when the blend is turned on or a cell is backfilled) keep the capture with its
    /// `Err(reason)`, as `refresh_captures` does, so the publication refuses the quadrant
    /// with that reason and an edit back restores its detail.
    pub fn capture(self, folded: &Assets<TerrainMaterial>, ordinary: &Assets<NifMaterial>, tile: f32) -> crate::terrain_surface::DetailCapture {
        use crate::terrain_surface::{DetailCapture, QuadrantDetail};
        let Some(DetailVertices { tint, normal, tangent, sign: tangent_sign }) = self.vertices else { return DetailCapture::Colour("missing-vertex-attributes") };
        if self.opacity.len() > nvf_assets::nif_surface_blend::DETAIL_MAX_OVERLAYS { return DetailCapture::Colour("overlays-over-cap"); }
        let resolved = crate::terrain_surface::resolve_detail(&self.base, &self.overflow, self.opacity.len(), folded, ordinary);
        DetailCapture::Layers(Box::new(QuadrantDetail { base: self.base, overflow: self.overflow, cell_local: self.cell_local, tile, tint, normal, tangent, tangent_sign, opacity: self.opacity, resolved }))
    }
}

/// What [`spawn_quadrant`] spawned: the entities and the layers drawn blended over a
/// folded base.
pub struct SpawnedQuadrant {
    pub entities: Vec<Entity>,
    /// Their meshes (for the swap's readiness check, `crate::terrain_lod`).
    pub meshes: Vec<AssetId<Mesh>>,
    pub overflow: usize,
}

/// A land mesh's material: a folded quadrant's or a NIF one.
pub enum MeshMaterialAny {
    Folded(Handle<TerrainMaterial>),
    Nif(Handle<NifMaterial>),
}
