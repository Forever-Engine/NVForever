//! [design] The mesh terrain blend's bounded 3x3 unlit colour atlas (#2661), using
//! terrain.rs's prepared meshes and materials; nothing is captured, baked or allocated
//! while the blend is off (`mesh_terrain_blend.rs`: the settings row or the test aid;
//! [`SurfaceBakePlugin`] says what runs then).
//! Heights cover every prepared cell; colour validity is per quadrant.
//! A quadrant's colour is its whole near-terrain stack: the base draw (folded or not)
//! and then every blended layer draw over it, as flat unlit copies with the near draws'
//! textures, alpha and draw order (terrain.rs `spawn_terrain_with`). A folded base (only
//! where the GPU has bindless textures, `TerrainMaterials::folds`) is copied with its
//! [`TerrainMaterial`] (terrain.wesl `SURFACE_BAKE`); every other base and every layer
//! with the single-texture [`SurfaceCaptureMaterial`] (terrain_capture.wesl), whose
//! material group binds one texture. The bake publishes only after every copy, opaque
//! and blended, has drawn in one frame. The atlas is 512 (default), 1024 or 2048 texels
//! per cell side (the settings row: 512 since round 10b; the test aid chooses), checked
//! against the device's texture limit.
//! Round 10a: with the detail capability a publication also packs, after the heights,
//! each admitted quadrant's near-draw description (its layer images in a per-publication
//! palette, prepared vertex attributes and opacities: [`QuadrantDetail`], [`DetailPalette`]),
//! which the blend shader samples directly near the camera (graphics-enhanced.md §3.14).
//! Round 10b: the colour atlas has a mip chain down to one texel per cell
//! ([`colour_levels`]). The bake camera draws into a single-level bake target; the render
//! world's assembly (`assemble_atlas`) then copies the retained cells at every level from
//! the previous publication and the baked cells' level 0 from the bake target, and filters
//! each baked cell's lower levels from its own texels only (terrain_surface_mips.wgsl),
//! before the receipt.

use crate::terrain::TerrainMaterial;
use crate::world::game_to_bevy;
use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::render::Extract;
use bevy::render::sync_world::RenderEntity;
use bevy::render::render_phase::{CachedRenderPipelinePhaseItem, DrawFunctions, RenderCommand, RenderCommandResult, RenderCommandState, PhaseItem, TrackedRenderPass};
use bevy::core_pipeline::core_3d::{Opaque3d, Transparent3d};
use bevy::ecs::{query::ROQueryItem, system::SystemParamItem};
use std::{collections::{HashMap, HashSet}, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}}};
use bevy::render::render_resource::AsBindGroup;
use bevy::render::render_resource::Extent3d;
use bevy::render::render_resource::RenderPipelineDescriptor;
use bevy::render::render_resource::SpecializedMeshPipelineError;
use bevy::render::render_resource::TextureFormat;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::MaterialPipeline;
use bevy::pbr::MaterialPipelineKey;
use bevy::shader::ShaderRef;
use nvf_assets::nif_surface_blend::{PALETTE_IMAGES, PALETTE_SAMPLERS};

pub fn lock_or_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub use nvf_assets::nif_surface_blend::{GRID, HeightLayout, DEFAULT_RESOLUTION, RESOLUTIONS};
/// Texels across the 3x3-cell colour atlas.
pub fn atlas_width(resolution: u32) -> u32 { 3 * resolution }
/// [design] A resolution the aid accepts and the device can hold as one atlas texture.
pub fn resolution_supported(resolution: u32, max_texture_dimension_2d: u32) -> bool {
    RESOLUTIONS.contains(&resolution) && atlas_width(resolution) <= max_texture_dimension_2d
}
/// [design] #2149/#2661: the height atlas's rows, the heights' and, with landscape detail,
/// the detail words' after them.
pub fn height_atlas_rows(layout: HeightLayout, detail: bool) -> usize {
    if detail { layout.rows() + layout.detail_rows() } else { layout.rows() }
}
/// [design] #2149/#2661: a height atlas of `layout` the device can hold as one texture.
pub fn height_atlas_supported(layout: HeightLayout, detail: bool, max_texture_dimension_2d: u32) -> bool {
    layout.width().max(height_atlas_rows(layout, detail)) <= max_texture_dimension_2d as usize
}
/// [design] Round 10b: the colour atlas's mip levels, from `resolution` texels per cell side
/// down to one texel per cell. Every level is a 3 by 3 grid of whole cells (the resolutions
/// are powers of two), and no level below one texel per cell exists, so no texel of any
/// level covers two cells.
pub fn colour_levels(resolution: u32) -> u32 { resolution.ilog2() + 1 }
/// Colour atlas storage in bytes (RGBA16F, every level), CPU copies, the bake's single-level
/// target and render intermediates aside.
pub fn colour_bytes(resolution: u32) -> u64 {
    (0..colour_levels(resolution)).map(|level| u64::from(atlas_width(resolution) >> level).pow(2) * 8).sum()
}
/// `bytes` in MiB, rounded to the nearest (the mip chain is a few bytes short of 4/3 of level 0).
pub fn mib(bytes: u64) -> u64 { (bytes + (1 << 19)) >> 20 }
pub const BAKE_LAYER: usize = 16;
const INVALID_HEIGHT: f32 = -f32::MAX;

/// [design] How a quadrant's colour is captured: its base draw, folded (bindless) or not
/// (fallback, non-bindless), with `layers` blended layer draws over it; or not at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturePath { Folded { layers: usize }, Fallback { layers: usize }, HeightOnly(&'static str) }
impl CapturePath {
    pub fn label(self) -> String {
        let with = |name: &str, layers: usize| if layers == 0 { name.to_string() } else { format!("{name}+{layers}-layers") };
        match self {
            Self::Folded { layers } => with("folded", layers), Self::Fallback { layers } => with("fallback", layers),
            Self::HeightOnly(reason) => format!("height-only:{reason}"),
        }
    }
    fn colour_valid(self) -> bool { !matches!(self, Self::HeightOnly(_)) }
}

pub const CAPTURE_SHADER: &str = "embedded://nvforever/terrain_capture.wesl";

/// [design] The unlit capture of one landscape draw that is not a folded base: a fallback
/// or non-bindless base, or a blended layer (terrain_capture.wesl). One diffuse texture,
/// one sampler, one uniform: its material group fits a GPU without bindless textures,
/// where [`TerrainMaterial`]'s (six standard and the layers' textures) does not.
/// Registered in every run behind the blend's gate ([`SurfaceBakePlugin`]), drawn only
/// while the blend bakes; no prepass, no shadows.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
#[bind_group_data(SurfaceCaptureKey)]
pub struct SurfaceCaptureMaterial {
    #[uniform(0)]
    pub values: SurfaceCaptureUniform,
    /// The source's diffuse texture; `None` samples white (the fallback image), and the
    /// uniform's flag ignores it then.
    #[texture(1)]
    #[sampler(2)]
    pub diffuse: Option<Handle<Image>>,
    /// A layer copy: alpha blended over the copies before it, without depth writes.
    pub layer: bool,
    /// The source material's depth bias: sort order plus rasteriser bias (`sort_first`).
    pub depth_bias: f32,
}

pub use nvf_shader_types::SurfaceCaptureUniform;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceCaptureKey { pub layer: bool, pub raster_bias: i32, anti_tiling: bool }
impl From<&SurfaceCaptureMaterial> for SurfaceCaptureKey {
    fn from(m: &SurfaceCaptureMaterial) -> Self {
        Self { layer: m.layer, raster_bias: nvf_assets::nif_material::raster_bias(m.depth_bias as i32), anti_tiling: m.values.anti_tiling.x > 0.0 }
    }
}

impl SurfaceCaptureMaterial {
    /// [design] The capture of a near draw with the landscape NIF material `source`: its
    /// StandardMaterial's values ([`Self::from_standard`]) and, with terrain anti-tiling on
    /// that material (#2551, `NifSurfaceKey::anti_tiling`), the same anti-tiled read of its
    /// diffuse texture at the same world lattice (terrain_capture.wesl `TERRAIN_ANTI_TILING`,
    /// nvf_assets terrain_pbr.wesl `terrain_pbr_standard`).
    pub fn from_source(source: &nvf_assets::NifMaterial, layer: bool) -> Self {
        let mut capture = Self::from_standard(&source.base, layer);
        if nvf_assets::nif_material::NifSurfaceKey::from(&source.extension).anti_tiling {
            capture.values.anti_tiling.x = source.extension.terrain_repeat;
        }
        capture
    }

    /// The capture of a near draw with `source` (terrain.rs `surface`, `layer_material`),
    /// read plainly.
    pub fn from_standard(source: &StandardMaterial, layer: bool) -> Self {
        let colour = LinearRgba::from(source.base_color);
        let t = source.uv_transform;
        Self {
            values: SurfaceCaptureUniform {
                colour: Vec4::new(colour.red, colour.green, colour.blue, colour.alpha),
                uv_axes: Vec4::new(t.matrix2.x_axis.x, t.matrix2.x_axis.y, t.matrix2.y_axis.x, t.matrix2.y_axis.y),
                uv_offset_flags: Vec4::new(t.translation.x, t.translation.y, f32::from(u8::from(source.base_color_texture.is_some())), f32::from(u8::from(layer))),
                anti_tiling: Vec4::ZERO,
            },
            diffuse: source.base_color_texture.clone(),
            layer,
            depth_bias: source.depth_bias,
        }
    }
}

impl Material for SurfaceCaptureMaterial {
    fn fragment_shader() -> ShaderRef { CAPTURE_SHADER.into() }
    fn alpha_mode(&self) -> AlphaMode { if self.layer { AlphaMode::Blend } else { AlphaMode::Opaque } }
    /// Orders layer copies as the near layers are ordered (the transparent sort).
    fn depth_bias(&self) -> f32 { self.depth_bias }
    fn enable_prepass() -> bool { false }
    fn enable_shadows() -> bool { false }
    fn specialize(_: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, _: &MeshVertexBufferLayoutRef, key: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        // [design] The rasteriser gets only its own part of the bias, as NifSurface's
        // specialize gives the near layer (`raster_bias`).
        if let Some(depth_stencil) = descriptor.depth_stencil.as_mut() {
            depth_stencil.bias.constant = key.bind_group_data.raster_bias;
        }
        // [design] #2551: an anti-tiled source's capture reads its diffuse texture anti-tiled.
        if key.bind_group_data.anti_tiling {
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader_defs.push("TERRAIN_ANTI_TILING".into());
            }
        }
        Ok(())
    }
}

/// [design] One bake copy's material: a folded base with its own material, or the
/// single-texture capture of any other draw.
#[derive(Clone, Debug)]
pub enum CaptureDraw { Folded(Box<TerrainMaterial>), Single(SurfaceCaptureMaterial) }

/// [design] A folded base's bake copy: the unlit surface bake (terrain.wesl `SURFACE_BAKE`
/// returns the base colour only), no scorch, no fog. Round 10a review (second round):
/// without the normal maps, which that colour never reads, so a removed normal map (a
/// detail dependency, which masks and rebakes the cell) cannot keep the copy from being
/// prepared and the replacement's receipt from ever arriving. #3322: without the height maps
/// and parallax for the same reason; the bake keeps the unshifted surface (#7342: so the
/// parallax depth's factor goes back to its default too, and #7403's contrast).
fn bake_copy(material: &mut TerrainMaterial) {
    let e = &mut material.extension;
    e.surface_bake = true;
    e.burn = None;
    for normal in [&mut e.normal0, &mut e.normal1, &mut e.normal2, &mut e.normal3, &mut e.normal4, &mut e.normal5] { *normal = None; }
    for height in [&mut e.height0, &mut e.height1, &mut e.height2, &mut e.height3, &mut e.height4, &mut e.height5] { *height = None; }
    e.parallax = false;
    e.parallax_depths = [0.0; crate::terrain::FOLDED_LAYERS];
    e.alpha_heights = 0;
    e.height_base = None;
    e.base_depth = 0.0;
    e.parallax_depth = crate::terrain::TerrainParallaxDepth::default();
    e.parallax_contrast = crate::terrain::TerrainParallaxContrast::default();
    material.base.fog_enabled = false;
    material.base.normal_map_texture = None;
}

/// [design] The bake root's transform: game space to Bevy's, moved to the publication's
/// south-west cell (`origin`), under which each slot `s` lies at `s` x 4096 game units.
pub fn bake_root(origin: (i32, i32)) -> Transform {
    game_to_bevy() * Transform::from_xyz(origin.0 as f32 * 4096.0, origin.1 as f32 * 4096.0, 0.0)
}

/// [design] A new reconstruction gets a new input revision, including stitched inputs.
pub fn capture_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
pub enum CaptureSource { Folded(Handle<TerrainMaterial>), Single(Handle<nvf_assets::NifMaterial>, bool) }

/// [design] Round 10a: what one quadrant's near draw is made of, for direct sampling of
/// its layer textures at a mesh fragment (nif_surface_bindings.wesl `mesh_terrain_detail`):
/// the base draw's source material (a folded `TerrainMaterial` or the single base
/// material), the separately drawn overflow layers' materials in drawing order, and the
/// prepared vertex attributes of the very meshes drawn (terrain.rs `terrain_draws`):
/// linear vertex colour, normalized vertex normal and tangent (game space), and one
/// opacity grid per drawn overlay (the folded ones, then the overflow ones).
#[derive(Clone, Debug)]
pub struct QuadrantDetail {
    pub base: DetailBase,
    pub overflow: Vec<Handle<nvf_assets::NifMaterial>>,
    /// The base draw's texture coordinate is the place in the cell over the repeat (a
    /// six-layer folded draw), not the place in the world.
    pub cell_local: bool,
    /// World units per texture repeat the meshes were built for.
    pub tile: f32,
    pub tint: Vec<[f32; 3]>,
    pub normal: Vec<[f32; 3]>,
    pub tangent: Vec<[f32; 3]>,
    /// The tangents' handedness (terrain.rs `TANGENT_SIGN`, from the mesh drawn).
    pub tangent_sign: f32,
    pub opacity: Vec<Vec<f32>>,
    /// The textures and values read from the source materials, or why they cannot serve
    /// (a source material no longer matching the prepared layers, or an overflow layer the
    /// detail does not reproduce): the quadrant then keeps the colour cache with that
    /// reason, and a later material edit reads them again (`refresh_captures`).
    pub resolved: Result<ResolvedDetail, &'static str>,
}

#[derive(Clone, Debug)]
pub enum DetailBase { Folded(Handle<TerrainMaterial>), Single(Handle<nvf_assets::NifMaterial>) }

/// [design] The near draw's surface inputs: the base's diffuse and normal map, colour and
/// texture-coordinate transform (the base `StandardMaterial`, terrain.rs `surface`), and
/// each drawn overlay's diffuse and normal map, folded ones first.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedDetail {
    pub base_diffuse: Option<Handle<Image>>,
    pub base_normal: Option<Handle<Image>>,
    pub base_rgb: Vec3,
    pub uv: bevy::math::Affine2,
    pub overlays: Vec<(Handle<Image>, Option<Handle<Image>>)>,
    pub folded: usize,
    /// Normal maps are read with green pointing down the image (`flip_normal_map_y`).
    pub flip_y: bool,
    /// Height blending and anti-tiling as these materials have them now (#2550, #2551).
    pub features: nvf_assets::nif_surface_blend::DetailFeatures,
}

impl ResolvedDetail {
    /// From the base draw's material and the overflow layers' materials.
    /// `unresolved-materials` when an overlay has no diffuse texture (the near draw would
    /// not have drawn it), an overflow layer reads its normal map the other way up from the
    /// base, or the overlays do not match the `layers` opacity grids prepared.
    /// `overflow-material` (round 10a review) when an overflow layer's own material has a
    /// colour other than opaque white, or a texture-coordinate transform other than the
    /// base's: the detail composes overflow layers with white at full alpha through the
    /// base's transform (nif_surface_bindings.wesl `mesh_terrain_detail`), while the near
    /// draw uses each layer's own values. terrain.rs `layer_material` makes them white with
    /// the default transform, so only a later material edit (or a base transform edit)
    /// reaches this.
    ///
    /// [design] #2550/#2551: the features are read from the same materials, as their
    /// pipelines select them: a folded base's `TerrainLayersKey` (height blending, with its
    /// uniform's depth, gain and source; anti-tiling), a single base's and each overflow
    /// layer's `NifSurfaceKey::anti_tiling` (`base_surface`, the overflow materials'
    /// extensions). Every anti-tiled draw of the quadrant must share one texture repeat,
    /// since the detail reads them all at one lattice place (`anti-tiling-repeat`
    /// otherwise; terrain.rs gives them all `TerrainSettings::tile`).
    pub fn from_materials(base: &StandardMaterial, base_surface: Option<&nvf_assets::nif_material::NifSurface>, folded: Option<&crate::terrain::TerrainLayers>, overflow: &[&nvf_assets::NifMaterial], layers: usize) -> Result<Self, &'static str> {
        const UNRESOLVED: &str = "unresolved-materials";
        let mut overlays = Vec::new();
        let mut features = nvf_assets::nif_surface_blend::DetailFeatures::default();
        let mut repeats = Vec::new();
        if let Some(e) = folded {
            let pairs = [(&e.diffuse0, &e.normal0), (&e.diffuse1, &e.normal1), (&e.diffuse2, &e.normal2), (&e.diffuse3, &e.normal3), (&e.diffuse4, &e.normal4), (&e.diffuse5, &e.normal5)];
            for (d, n) in pairs.into_iter().take(e.count as usize) { overlays.push((d.clone().ok_or(UNRESOLVED)?, n.clone())); }
            let key = crate::terrain::TerrainLayersKey::from(e);
            features.height_blend = key.height_blend.then(|| crate::terrain::TerrainLayersUniform::from(e).height);
            if key.anti_tiling { features.anti_tiling = true; repeats.push(e.texture_repeat); }
        } else if let Some(s) = base_surface.filter(|s| nvf_assets::nif_material::NifSurfaceKey::from(*s).anti_tiling) {
            features.anti_tiling = true;
            repeats.push(s.terrain_repeat);
        }
        let folded = overlays.len();
        for (k, material) in overflow.iter().enumerate() {
            let m = &material.base;
            if m.flip_normal_map_y != base.flip_normal_map_y { return Err(UNRESOLVED); }
            if LinearRgba::from(m.base_color) != LinearRgba::WHITE || m.uv_transform != base.uv_transform { return Err("overflow-material"); }
            overlays.push((m.base_color_texture.clone().ok_or(UNRESOLVED)?, m.normal_map_texture.clone()));
            if nvf_assets::nif_material::NifSurfaceKey::from(&material.extension).anti_tiling {
                features.overflow_anti_tiling |= 1u32.checked_shl((folded + k) as u32).unwrap_or(0);
                repeats.push(material.extension.terrain_repeat);
            }
        }
        if overlays.len() != layers { return Err(UNRESOLVED); }
        if let Some(&repeat) = repeats.first() {
            if repeats.iter().any(|r| *r != repeat) { return Err("anti-tiling-repeat"); }
            features.repeat = repeat;
        }
        let c = LinearRgba::from(base.base_color);
        Ok(Self { base_diffuse: base.base_color_texture.clone(), base_normal: base.normal_map_texture.clone(), base_rgb: Vec3::new(c.red, c.green, c.blue), uv: base.uv_transform, overlays, folded, flip_y: base.flip_normal_map_y, features })
    }
    pub fn images(&self) -> impl Iterator<Item = &Handle<Image>> {
        self.base_diffuse.iter().chain(&self.base_normal).chain(self.overlays.iter().flat_map(|(d, n)| std::iter::once(d).chain(n)))
    }
}

/// [design] A quadrant's detail capture, or why it keeps the colour cache.
#[derive(Clone, Debug)]
pub enum DetailCapture { Layers(Box<QuadrantDetail>), Colour(&'static str) }
impl Default for DetailCapture { fn default() -> Self { Self::Colour("not-captured") } }

/// [design] A flattened LAND draw belongs to the cell across page bakes.
pub struct CaptureMesh {
    pub storage: Mutex<Option<CaptureMeshStorage>>,
}

#[allow(clippy::large_enum_variant, reason = "Keep the pending mesh inline to avoid a heap allocation per capture.")]
pub enum CaptureMeshStorage {
    Cpu(Mesh),
    Gpu(Handle<Mesh>),
}

impl CaptureMesh {
    pub fn new(mesh: Mesh) -> Self {
        Self { storage: Mutex::new(Some(CaptureMeshStorage::Cpu(mesh))) }
    }

    pub fn is_unavailable(&self) -> bool {
        // An empty slot can only persist if the upload unwinds after taking the mesh.
        self.storage.is_poisoned() && self.storage.lock().unwrap_or_else(|e| e.into_inner()).is_none()
    }

    pub fn upload(&self, meshes: &mut Assets<Mesh>) -> Option<Handle<Mesh>> {
        let mut storage = self.storage.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(CaptureMeshStorage::Gpu(handle)) = &*storage {
            return Some(handle.clone());
        }
        let Some(CaptureMeshStorage::Cpu(mut source)) = storage.take() else { return None };
        source.asset_usage = RenderAssetUsages::RENDER_WORLD;
        let handle = meshes.add(source);
        *storage = Some(CaptureMeshStorage::Gpu(handle.clone()));
        Some(handle)
    }
}

#[derive(Component)]
pub struct SurfaceCell {
    pub world: u32,
    pub grid: (i32, i32),
    /// #2149/#2661: the drawn surface's own heights (`Surface::heights`, `side()` squared,
    /// row-major, rows south to north); published only when that is the run's surface
    /// ([`SurfaceCache::layout`]).
    pub heights: Vec<f32>,
    pub quadrants: Vec<(CaptureMesh, CaptureDraw)>,
    pub paths: [CapturePath; 4],
    pub content_revision: u64,
    pub sources: Vec<CaptureSource>,
    /// Diffuse dependencies recorded with the captured draw stack, never mesh hashes; with
    /// round 10a also every image a quadrant's detail reads (normal maps included).
    pub dependencies: HashSet<AssetId<Image>>,
    /// Round 10a: each quadrant's detail capture.
    pub detail: [DetailCapture; 4],
}

impl SurfaceCell {
    /// A quadrant's draws in their drawing order: its base first, then each blended layer.
    /// Each becomes a flat unlit copy; a layer copy keeps its alpha blending.
    pub fn capture(&mut self, quadrant: u8, draws: Vec<(Mesh, CaptureDraw)>, path: CapturePath) {
        for (mut flat, draw) in draws {
            if let Some(VertexAttributeValues::Float32x3(p)) = flat.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
                for v in p { v[2] = 0.0; }
            }
            let draw = match draw {
                CaptureDraw::Folded(mut material) => { bake_copy(&mut material); CaptureDraw::Folded(material) }
                single => single,
            };
            self.quadrants.push((CaptureMesh::new(flat), draw));
        }
        self.paths[quadrant as usize] = path;
        self.refresh_dependencies();
    }
    pub fn image_dependencies(&self) -> &HashSet<AssetId<Image>> { &self.dependencies }
    /// [design] The colour images the bake copies bind (each draw's diffuse; a folded copy's
    /// base diffuse and layer diffuses, its normal maps being stripped, [`bake_copy`]).
    pub fn colour_images(&self) -> impl Iterator<Item = AssetId<Image>> + '_ {
        self.quadrants.iter().flat_map(|(_, draw)| -> Vec<AssetId<Image>> {
            match draw {
                CaptureDraw::Single(m) => m.diffuse.iter().map(Handle::id).collect(),
                CaptureDraw::Folded(m) => {
                    let e = &m.extension;
                    [&m.base.base_color_texture, &e.diffuse0, &e.diffuse1, &e.diffuse2, &e.diffuse3, &e.diffuse4, &e.diffuse5].into_iter().flatten().map(Handle::id).collect()
                }
            }
        })
    }
    pub fn refresh_dependencies(&mut self) {
        let mut images: HashSet<_> = self.colour_images().collect();
        // [design] Round 10a: the detail's images too (normal maps, and through their
        // assets the samplers), so their edits and removals invalidate the cell.
        for d in &self.detail {
            if let DetailCapture::Layers(d) = d { images.extend(d.resolved.iter().flat_map(ResolvedDetail::images).map(Handle::id)); }
        }
        self.dependencies = images;
    }
    pub fn colour_mask(&self) -> u32 {
        self.paths.iter().enumerate().fold(0, |mask, (q, path)| mask | (u32::from(path.colour_valid()) << q))
    }
}

#[derive(Clone, Default)]
pub struct PublishedSurface {
    pub colour: Handle<Image>,
    pub height: Handle<Image>,
    pub origin: (i32, i32),
    pub cells: usize,
    pub resolution: u32,
    pub revision: u64,
    /// Enabled-only mask in this publication's original coordinates.
    pub coverage: u32,
    pub keys: Vec<CellKey>,
    /// #2149/#2661: how its height atlas is packed (every clone's shader follows it).
    pub layout: HeightLayout,
    /// Round 10a: the layer images and samplers its detail quadrants sample (empty without
    /// landscape detail), bound by every enabled clone of this publication.
    pub palette: nvf_assets::nif_surface_blend::TerrainPalette,
    /// The quadrants whose layer detail this publication supplies (grid, quadrant).
    pub detail: Vec<((i32, i32), u8)>,
    /// Which palette entries each admitted quadrant reads, for [`Self::live_palette`].
    pub palette_use: PaletteUse,
}

/// One admitted quadrant's cell, palette images read and the palette samplers it samples.
pub type QuadrantReads = ((i32, i32), Vec<u16>, Vec<u16>);
/// [design] Round 10a review: the publication's whole palette and which entries each
/// admitted quadrant reads (its images, the samplers it actually samples), with each
/// palette image's own sampler description as a palette sampler number (`None`: not one
/// of the palette's).
#[derive(Clone, Debug, Default)]
pub struct PaletteUse {
    pub full: nvf_assets::nif_surface_blend::TerrainPalette,
    pub quadrants: Vec<QuadrantReads>,
    own_sampler: Vec<Option<u16>>,
}

impl PublishedSurface {
    /// [design] Round 10a review: the palette its clones bind while `coverage` (this
    /// publication's coordinates) is enabled. Entries only masked cells' quadrants read
    /// become `None` (the fallback; their numbers stay reserved, so the height atlas's
    /// numbers keep their meaning), and a sampler still read takes as its representative
    /// an image a covered quadrant reads with that description. So a masked cell's images
    /// (e.g. one removed from `Assets<Image>`, which masks every cell depending on it, see
    /// `update_cache`) are never needed again: rebuilding a retained clone for a coverage
    /// update cannot wait for an image that is gone (Bevy drops the old prepared material
    /// before preparing the new one).
    ///
    /// [design] Round 10a review (second round): a sampler counts as read only by the
    /// quadrants that sample it ([`DetailPalette::usage`]; a textureless quadrant samples
    /// none), and a sampler without a live representative image binds the fallback, never
    /// the publication's original representative (which may be the removed image).
    pub fn live_palette(&self, coverage: u32) -> nvf_assets::nif_surface_blend::TerrainPalette {
        let u = &self.palette_use;
        let (mut images, mut samplers) = (vec![false; u.full.images.len()], vec![false; u.full.samplers.len()]);
        for (grid, read, sampled) in &u.quadrants {
            let slot = (grid.0 - self.origin.0, grid.1 - self.origin.1);
            if !(0..3).contains(&slot.0) || !(0..3).contains(&slot.1) || coverage & (1 << (slot.1 * 3 + slot.0)) == 0 { continue; }
            for &i in read { if let Some(b) = images.get_mut(i as usize) { *b = true; } }
            for &j in sampled { if let Some(b) = samplers.get_mut(j as usize) { *b = true; } }
        }
        let representative = |j: usize| u.own_sampler.iter().zip(&images).position(|(own, &live)| live && *own == Some(j as u16)).and_then(|i| u.full.images[i].clone());
        nvf_assets::nif_surface_blend::TerrainPalette {
            images: u.full.images.iter().zip(&images).map(|(h, &live)| h.clone().filter(|_| live)).collect(),
            samplers: samplers.iter().enumerate().map(|(j, &live)| if live { representative(j) } else { None }).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellKey { pub grid: (i32, i32), pub entity: Entity, pub revision: u64, pub changed: u32, pub images: Vec<(AssetId<Image>, u64)> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request { pub epoch: u64, pub origin: (i32, i32), pub cells: Vec<CellKey> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt { pub epoch: u64, pub request: u64, pub destination: AssetId<Image>, pub source_revision: u64 }

/// A retained cell's level-0 rectangle corners in the previous and the new atlas.
#[derive(Clone)]
pub struct CellCopy { pub source: (u32, u32), pub destination: (u32, u32) }

/// [design] Round 10b: what the render world's assembly writes into a replacement's fresh
/// atlas (`destination`) once the bake camera has drawn every copy in one frame: the
/// retained `cells` copied from the previous publication (`source`) at every level, the
/// `baked` cells' level 0 (corners of their level-0 rectangles) copied from the
/// single-level bake target (`bake`), then those cells' lower levels filtered from their own
/// texels. A copy-only replacement has no bake target and nothing baked.
#[derive(Clone)]
pub struct Transfers {
    pub source: Option<Handle<Image>>,
    pub destination: Handle<Image>,
    pub cells: Vec<CellCopy>,
    pub bake: Option<Handle<Image>>,
    pub baked: Vec<(u32, u32)>,
    pub resolution: u32,
}

pub fn colour_rectangle(grid: (i32, i32), origin: (i32, i32), resolution: u32) -> (u32, u32) {
    ((grid.0 - origin.0) as u32 * resolution, (2 - (grid.1 - origin.1)) as u32 * resolution)
}
pub fn retained_mask(publication: &PublishedSurface, current: &[CellKey]) -> u32 {
    publication.keys.iter().filter(|k| current.contains(k)).fold(0, |mask, k| {
        mask | (1 << ((k.grid.1 - publication.origin.1) * 3 + k.grid.0 - publication.origin.0))
    })
}

pub struct BakeJob {
    pub root: Entity,
    pub publication: PublishedSurface,
    pub report: String,
    pub receipt: Receipt,
    pub copied: usize,
    pub baked: usize,
}
/// [design] Round 10a review: the longest the replacement guard waits for the front's
/// materials to settle (frames in a row) before it starts the replacement anyway. Far
/// above every settlement a working publication needs, including the 120-frame
/// readiness delay aid and the crossing aid's held readiness (seconds at most).
pub const SETTLE_FRAMES: u32 = 1800;

// [design] One production height representation: the coefficients of both terrain
// triangles, encoded losslessly. WGSL only selects the triangle and evaluates its plane.
// #2149/#2661: the triangles are the drawn surface's (`layout`'s squares, `HeightLayout`),
// the slopes per surface square.
pub fn height_planes(a: f32, east: f32, north: f32, ne: f32) -> [[f32; 3]; 2] {
    [[a, east - a, ne - east], [a, ne - north, north - a]]
}
pub fn height_index(layout: HeightLayout, slot: (i32, i32), square: (usize, usize), triangle: usize, coefficient: usize) -> usize {
    let x = slot.0 as usize * layout.tile_width() + square.0 * 6 + triangle * 3 + coefficient;
    let y = slot.1 as usize * layout.tile_height() + square.1;
    (y * layout.width() + x) * 4
}
/// The byte index of texel `texel` of `slot`'s metadata row, the row after its squares
/// (0 the residency mask, 1 the colour mask, 2 the detail mask).
fn metadata_index(layout: HeightLayout, slot: (i32, i32), texel: usize) -> usize {
    ((slot.1 as usize * layout.tile_height() + layout.grid()) * layout.width() + slot.0 as usize * layout.tile_width() + texel) * 4
}
fn put_metadata(layout: HeightLayout, data: &mut [u8], slot: (i32, i32), texel: usize, value: u32) {
    let at = metadata_index(layout, slot, texel);
    data[at..at + 4].copy_from_slice(&(value as f32).to_le_bytes());
}
pub fn metadata(layout: HeightLayout, data: &[u8], slot: (i32, i32), texel: usize) -> u32 {
    let at = metadata_index(layout, slot, texel);
    f32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as u32
}
pub fn residency_mask(slot: (i32, i32), resident: &HashSet<(i32, i32)>) -> u32 {
    let mut mask = 0;
    for y in -1..=1 {
        for x in -1..=1 {
            if resident.contains(&(slot.0 + x, slot.1 + y)) { mask |= 1 << ((y + 1) * 3 + x + 1); }
        }
    }
    mask
}
fn encode_residency(layout: HeightLayout, data: &mut [u8], slot: (i32, i32), resident: &HashSet<(i32, i32)>) {
    put_metadata(layout, data, slot, 0, residency_mask(slot, resident));
}
pub fn encode_colour_mask(layout: HeightLayout, data: &mut [u8], slot: (i32, i32), mask: u32) {
    put_metadata(layout, data, slot, 1, mask);
}

#[derive(Debug, PartialEq, Eq)]
pub enum LookupStatus { OutOfRange, InvalidHeight, RejectedFootprint, InvalidColourQuadrant, Success }

pub fn colour_mask(layout: HeightLayout, data: &[u8], slot: (i32, i32)) -> u32 {
    metadata(layout, data, slot, 1)
}
fn colour_valid(layout: HeightLayout, data: &[u8], slot: (i32, i32), quadrant: u32) -> bool {
    colour_mask(layout, data, slot) & (1 << quadrant) != 0
}
/// [design] #2149/#2661, the shader's `terrain_square` of the ground: the surface square of
/// `layout` under `local` (LAND squares from the cell's south-west corner, the shader's
/// `local`), the fraction within it and the triangle (1 above the square's south-west to
/// north-east diagonal).
pub fn ground_square(layout: HeightLayout, local: Vec2) -> (UVec2, Vec2, usize) {
    let fine = local * layout.sub() as f32;
    let square = fine.floor().as_uvec2().min(UVec2::splat(layout.grid() as u32 - 1));
    let f = fine - square.as_vec2();
    (square, f, usize::from(f.y > f.x))
}
fn checked_slot(origin: (i32, i32), point: Vec2) -> Option<((i32, i32), (i32, i32))> {
    if !point.is_finite() { return None; }
    let cell = fnv_world::cell_of(point.x, point.y);
    let slot = (cell.0.checked_sub(origin.0)?, cell.1.checked_sub(origin.1)?);
    ((0..3).contains(&slot.0) && (0..3).contains(&slot.1)).then_some((cell, slot))
}
/// [design] The shader's ground under game-space `point` (`mesh_terrain_lookup`): the
/// fraction within the ground square and its triangle's plane coefficients `a`, `dx`, `dy`;
/// `None` outside the atlas or without heights there.
pub fn ground_plane(layout: HeightLayout, data: &[u8], origin: (i32, i32), point: Vec2) -> Option<(Vec2, [f32; 3])> {
    let (cell, slot) = checked_slot(origin, point)?;
    let local = point / fnv_world::land::SPACING - Vec2::new(cell.0 as f32, cell.1 as f32) * GRID as f32;
    let (square, f, triangle) = ground_square(layout, local);
    let coefficient = |c| {
        let at = height_index(layout, slot, (square.x as usize, square.y as usize), triangle, c);
        f32::from_le_bytes(data[at..at + 4].try_into().unwrap())
    };
    (coefficient(0) > -1e30).then(|| (f, [coefficient(0), coefficient(1), coefficient(2)]))
}
// [design] CPU publication probe, with the same precedence/footprint as the shader.
// This classifies uploaded bytes; it does not assert that GPU bindings are correct.
pub fn lookup_status(layout: HeightLayout, data: &[u8], origin: (i32, i32), point: Vec2, resolution: u32) -> LookupStatus {
    lookup_covered_status(layout, data, origin, point, resolution, 0x1ff)
}
pub fn covered(slot: (i32, i32), coverage: u32) -> bool {
    (0..3).contains(&slot.0) && (0..3).contains(&slot.1) && coverage & (1 << (slot.1 * 3 + slot.0)) != 0
}
/// The lookup of a fragment whose colour read takes level 0 alone (a level of detail of 0
/// or less: a close or face-on view), as [`lookup_level_status`].
pub fn lookup_covered_status(layout: HeightLayout, data: &[u8], origin: (i32, i32), point: Vec2, resolution: u32, coverage: u32) -> LookupStatus {
    lookup_level_status(layout, data, origin, point, resolution, coverage, 0.0)
}
/// [design] Round 10b: the lookup of a fragment whose colour read has level of detail `lod`
/// (the shader's `terrain_colour_lod`). The read takes the levels around it
/// ([`colour_read_levels`]), each the bilinear footprint at the fragment's position across
/// valid neighbouring cells ([`colour_read_taps`], round 10b review), so the colour footprint
/// is valid when every own-cell tap either level with a share reads lies in a captured
/// quadrant; neighbouring taps that are not covered and captured get no weight. The cell's
/// own live coverage is part of the height check before it.
pub fn lookup_level_status(layout: HeightLayout, data: &[u8], origin: (i32, i32), point: Vec2, resolution: u32, coverage: u32, lod: f32) -> LookupStatus {
    let Some((cell, slot)) = checked_slot(origin, point) else { return LookupStatus::OutOfRange };
    let local = point / 4096.0 - Vec2::new(cell.0 as f32, cell.1 as f32);
    let square = (local * layout.grid() as f32).floor().as_uvec2().min(UVec2::splat(layout.grid() as u32 - 1));
    let at = height_index(layout, slot, (square.x as usize, square.y as usize), 0, 0);
    if !covered(slot, coverage) || f32::from_le_bytes(data[at..at + 4].try_into().unwrap()) < -1e30 { return LookupStatus::InvalidHeight; }
    let quadrant = u32::from(local.x >= 0.5) + 2 * u32::from(local.y >= 0.5);
    if !colour_valid(layout, data, slot, quadrant) { return LookupStatus::InvalidColourQuadrant; }
    let atlas = (point / 4096.0 - Vec2::new(origin.0 as f32, origin.1 as f32)) / 3.0;
    let uv = Vec2::new(atlas.x, 1.0 - atlas.y);
    let (low, high, share) = colour_read_levels(resolution, lod);
    let valid = colour_read_taps(layout, data, coverage, slot, uv, resolution, low).is_some()
        && (share <= 0.0 || high == low || colour_read_taps(layout, data, coverage, slot, uv, resolution, high).is_some());
    if valid { LookupStatus::Success } else { LookupStatus::RejectedFootprint }
}
/// [design] Round 10b: the levels a colour read at level of detail `lod` takes, as the
/// shader's `terrain_colour_mips`: `lod` clamped to the atlas's levels, the level below it,
/// the one above (the last level stays the last) and the upper level's share.
pub fn colour_read_levels(resolution: u32, lod: f32) -> (u32, u32, f32) {
    let last = colour_levels(resolution) - 1;
    let lod = lod.clamp(0.0, last as f32);
    let low = lod.floor() as u32;
    (low, (low + 1).min(last), lod - low as f32)
}
/// [design] Round 10b review, as the shader's `terrain_colour_taps`: at a level with `size`
/// texels per cell side, the bilinear footprint of the atlas coordinate `uv`: its first
/// (north-west) tap in that level's atlas texels (the atlas's rows run north to south, the
/// bake camera's reversed Y) and the fraction towards the next column and row. Not clamped:
/// it crosses cell edges into the neighbour's adjacent texels.
pub fn colour_read_footprint(uv: Vec2, size: u32) -> (IVec2, Vec2) {
    let p = uv * 3.0 * size as f32 - Vec2::splat(0.5);
    let first = p.floor();
    (first.as_ivec2(), p - first)
}
/// The cell slot of the atlas texel `tap` at a level with `size` texels per cell side;
/// `None` outside the atlas.
pub fn colour_tap_slot(tap: IVec2, size: u32) -> Option<(i32, i32)> {
    let size = size as i32;
    if tap.cmplt(IVec2::ZERO).any() || tap.cmpge(IVec2::splat(3 * size)).any() { return None; }
    Some((tap.x / size, 2 - tap.y / size))
}
/// [design] Round 10b review, as the shader's `terrain_colour_tap_valid`: whether the texel
/// `tap` can be read: inside the atlas, its cell live-covered and the texel in a captured
/// quadrant of that cell. A texel of a level with two or more texels per cell side covers
/// level-0 texels of one quadrant only (each level halves whole quadrants), the quadrant its
/// own position names; the last level's one texel covers all four, so it needs all four.
pub fn colour_tap_valid(layout: HeightLayout, data: &[u8], coverage: u32, tap: IVec2, size: u32) -> bool {
    let Some(slot) = colour_tap_slot(tap, size) else { return false };
    if !covered(slot, coverage) { return false; }
    let mask = colour_mask(layout, data, slot);
    if size <= 1 { return mask & 0xf == 0xf; }
    let t = tap - IVec2::new(slot.0, 2 - slot.1) * size as i32;
    let half = size as i32 / 2;
    mask & (1 << (u32::from(t.x >= half) + 2 * u32::from(t.y < half))) != 0
}
/// One level's bilinear read: each tap's atlas texel and its weight, in the order (0, 0),
/// (1, 0), (0, 1), (1, 1) from the first tap.
pub type ColourTaps = [(IVec2, f32); 4];
/// [design] Round 10b review, as the shader's `terrain_colour_taps` and
/// `terrain_colour_level`: the read of cell `slot`'s fragment at `level`. Each level is
/// filtered per cell, but the 3 by 3 atlas puts neighbouring cells' texels side by side, so
/// the read is the plain bilinear footprint ([`colour_read_footprint`]), crossing a cell edge
/// into the neighbour's adjacent texels. A tap that cannot be read ([`colour_tap_valid`])
/// gets weight 0 and the others are renormalized; where a whole neighbouring column or row
/// is missing that is the read clamped to the fragment's own cell, and at the last level
/// (texels at the cells' centres) it interpolates between the centres of valid neighbours.
/// The weights depend on the position and the taps' validity only, not on which cell the
/// fragment is in, so both sides of an edge between valid cells read the same value. `None`
/// (the footprint rejected) when no tap is the own cell's or one of the own cell's taps
/// lies in an uncaptured quadrant.
pub fn colour_read_taps(layout: HeightLayout, data: &[u8], coverage: u32, slot: (i32, i32), uv: Vec2, resolution: u32, level: u32) -> Option<ColourTaps> {
    let size = resolution >> level;
    let (first, f) = colour_read_footprint(uv, size);
    let mut taps = [(IVec2::ZERO, 0.0); 4];
    let mut own = false;
    let along = |share: f32, next: bool| if next { share } else { 1.0 - share };
    for (i, tap) in taps.iter_mut().enumerate() {
        let offset = IVec2::new(i as i32 % 2, i as i32 / 2);
        let texel = first + offset;
        let valid = colour_tap_valid(layout, data, coverage, texel, size);
        if colour_tap_slot(texel, size) == Some(slot) {
            if !valid { return None; }
            own = true;
        }
        let weight = along(f.x, offset.x == 1) * along(f.y, offset.y == 1);
        *tap = (texel, if valid { weight } else { 0.0 });
    }
    let total: f32 = taps.iter().map(|t| t.1).sum();
    if !own || total <= 0.0 { return None; }
    for tap in &mut taps { tap.1 /= total; }
    Some(taps)
}

/// [design] Round 10a's end of the publication line: whether the publication supplies
/// layer detail, the palette's use, the admitted quadrants' count and each quadrant that
/// keeps the colour cache with its reason (a publication can be mixed). Without the
/// capability: ` detail=colour detail-reason=capability`.
pub fn detail_log(detail: Option<&DetailPalette>) -> String {
    let Some(d) = detail else { return " detail=colour detail-reason=capability".into() };
    let refused: Vec<_> = d.refused.iter().map(|((g, q), r)| format!("({}, {}):q{q}:{r}", g.0, g.1)).collect();
    format!(" detail={} palette-images={} palette-samplers={} detail-quadrants={} colour-quadrants=[{}]",
        if d.admitted.is_empty() { "colour" } else { "layers" }, d.palette.images.len(), d.palette.samplers.len(), d.admitted.len(), refused.join(";"))
}
pub fn publication_log(generation: u64, origin: (i32, i32), resident: &[String], excluded: &[String], probe: &str, assets: (AssetId<Image>, AssetId<Image>), resolution: u32) -> String {
    format!("mesh terrain blend: publication generation={generation} origin=({}, {}) resident=[{}] excluded=[{}] {probe} colour={:?} height={:?} resolution={resolution}", origin.0, origin.1, resident.join(";"), excluded.join(";"), assets.0, assets.1)
}
/// [design] The ground triangle's game-space normal under `point`, from the uploaded
/// coefficients (the `normal` view's colour there is 0.5 + 0.5 n); `None` without heights.
pub fn probe_normal(layout: HeightLayout, data: &[u8], origin: (i32, i32), point: Vec2) -> Option<Vec3> {
    ground_plane(layout, data, origin, point).map(|(_, [_, dx, dy])| nvf_assets::nif_surface_blend::terrain_game_normal(layout, dx, dy))
}
pub fn publication_probe(layout: HeightLayout, data: &[u8], origin: (i32, i32), point: Vec2, resolution: u32) -> String {
    let cell = fnv_world::cell_of(point.x, point.y);
    let slot = (cell.0.saturating_sub(origin.0), cell.1.saturating_sub(origin.1));
    let local = point / fnv_world::land::SPACING - Vec2::new(cell.0 as f32, cell.1 as f32) * GRID as f32;
    // The ground's square and triangle (surface squares, `layout.grid()` a side).
    let (square, _, triangle) = ground_square(layout, local);
    let in_bounds = checked_slot(origin, point);
    let height_bytes = if let Some((_, valid_slot)) = in_bounds {
        let at = height_index(layout, valid_slot, (square.x as usize, square.y as usize), triangle, 0);
        data.get(at..at + 4).map_or_else(|| "none".to_string(), |bytes| format!("{bytes:?}"))
    } else {
        "none".to_string()
    };
    let normal = probe_normal(layout, data, origin, point).map_or("none".to_string(), |n| format!("({:.3}, {:.3}, {:.3})", n.x + 0.0, n.y + 0.0, n.z + 0.0));
    // [design] Round 10a: the probe cell's detail mask (the colour classification above is
    // the colour cache's; the layers are checked separately, as in the shader).
    let detail = in_bounds.map_or(0, |(_, valid_slot)| detail_mask(layout, data, valid_slot));
    format!("probe-cell={cell:?} probe-slot={slot:?} probe-game-xy={point:?} probe-square={square:?} probe-triangle={triangle} probe-height-bytes={height_bytes} probe-status={:?} probe-normal={normal} probe-detail-mask={detail:#x}", lookup_status(layout, data, origin, point, resolution))
}
/// [design] #2149/#2661: a cell's surface `heights` (`layout.side()` squared, row-major,
/// rows south to north: `Surface::heights`) as both triangles' planes of each surface square
/// (the diagonal `grid_triangles` draws), in `slot`'s tile: one pass over the squares,
/// each tile row's planes written in place.
pub fn encode_height_cell(layout: HeightLayout, data: &mut [u8], slot: (i32, i32), heights: &[f32]) {
    let (grid, side) = (layout.grid(), layout.side());
    assert_eq!(heights.len(), side * side, "a cell's heights are its surface's ({side} x {side})");
    for y in 0..grid {
        let at = height_index(layout, slot, (0, y), 0, 0);
        let (south, north) = (&heights[y * side..(y + 1) * side], &heights[(y + 1) * side..(y + 2) * side]);
        for (x, out) in data[at..at + grid * 24].as_chunks_mut::<24>().0.iter_mut().enumerate() {
            let planes = height_planes(south[x], south[x + 1], north[x], north[x + 1]);
            for (texel, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(planes.as_flattened()) {
                texel.copy_from_slice(&value.to_le_bytes());
            }
        }
    }
}
pub fn encode_surface_cell(layout: HeightLayout, data: &mut [u8], slot: (i32, i32), cell: &SurfaceCell, resident: &HashSet<(i32, i32)>) {
    encode_height_cell(layout, data, slot, &cell.heights);
    encode_residency(layout, data, slot, resident);
    encode_colour_mask(layout, data, slot, cell.colour_mask());
    encode_detail_mask(layout, data, slot, 0);
}
/// [design] The height atlas of `layout` with `rows` rows: the heights' and, with landscape
/// detail, the detail words' after them (zero: no quadrant entry is valid).
pub fn empty_height_atlas_rows(layout: HeightLayout, rows: usize) -> Vec<u8> {
    let mut heights = vec![0; layout.width() * rows * 4];
    for h in heights[..layout.width() * layout.rows() * 4].as_chunks_mut::<4>().0 { h.copy_from_slice(&INVALID_HEIGHT.to_le_bytes()); }
    heights
}

// [design] Round 10a: a cell's four-bit mask of the quadrants whose layer detail this
// publication supplies, beside the residency and colour masks (texel 2 of the metadata row).
pub fn encode_detail_mask(layout: HeightLayout, data: &mut [u8], slot: (i32, i32), mask: u32) {
    put_metadata(layout, data, slot, 2, mask);
}
pub fn detail_mask(layout: HeightLayout, data: &[u8], slot: (i32, i32)) -> u32 {
    metadata(layout, data, slot, 2)
}
/// Detail word `word` sits after the layout's height rows (nif_surface_blend.rs notes).
fn put_word(layout: HeightLayout, data: &mut [u8], word: usize, value: u32) {
    let at = (layout.rows() * layout.width() + word) * 4;
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
/// The detail table's entry number of quadrant `q` of `slot` (slot-major, as the shader).
pub fn detail_entry(slot: (i32, i32), q: u8) -> usize { (slot.1 as usize * 3 + slot.0 as usize) * 4 + q as usize }
/// [design] One admitted quadrant's table entry and vertex records.
pub fn encode_detail(layout: HeightLayout, data: &mut [u8], entry: usize, quadrant: &nvf_assets::nif_surface_blend::DetailQuadrant, detail: &QuadrantDetail) {
    use nvf_assets::nif_surface_blend::{detail_quadrant_word, detail_vertex_word, detail_vertex_words, QUAD_VERTICES};
    for (i, w) in quadrant.words().into_iter().enumerate() { put_word(layout, data, detail_quadrant_word(entry) + i, w); }
    let mut opacity = Vec::with_capacity(detail.opacity.len());
    for v in 0..QUAD_VERTICES {
        opacity.clear();
        opacity.extend(detail.opacity.iter().map(|grid| grid[v]));
        let words = detail_vertex_words(detail.tint[v], detail.normal[v], detail.tangent[v], &opacity);
        for (i, w) in words.into_iter().enumerate() { put_word(layout, data, detail_vertex_word(entry, v) + i, w); }
    }
}

/// [design] StandardMaterial's two-component normal map rule (vendored bevy_pbr
/// `pbr_material.rs`, `as_bind_group_shader_type`): the image's format is a two-channel one.
fn two_component(image: &Image) -> bool {
    matches!(image.texture_descriptor.format, TextureFormat::Rg8Unorm | TextureFormat::Rg16Unorm | TextureFormat::Bc5RgUnorm | TextureFormat::EacRg11Unorm
        | TextureFormat::Astc { channel: wgpu::AstcChannel::Unorm, .. })
}

/// [design] Round 10a review: whether the detail's samplers are the ones the near draw
/// reads with. The detail reads every diffuse and overlay normal map with one sampler, the
/// base diffuse image's (the first overlay's without a base texture), and the base normal
/// map with its own. The near draw reads the folded overlays with the base's diffuse
/// sampler too (terrain.wesl), but a textureless base binds Bevy's fallback image and so
/// its fallback sampler, which need not match any layer image's (with anisotropic
/// filtering off the configured fallback is 1x while texture.rs gives landscape textures
/// their own description), and each separately drawn overflow layer reads its diffuse and
/// normal map with those images' own samplers. So a quadrant whose folded overlays sit on
/// a textureless base, or whose overflow layer has a diffuse or normal image with a
/// description other than the detail's diffuse one, is not reproduced (`sampler-mismatch`,
/// the colour cache). The palette format stays as it is (no per-layer samplers). Every
/// image is loaded (checked first).
fn samplers_reproduced(r: &ResolvedDetail, images: &Assets<Image>) -> bool {
    if r.base_diffuse.is_none() && r.folded > 0 { return false; }
    let sampler = |h: &Handle<Image>| images.get(h).map(|i| &i.sampler);
    let Some(diffuse) = r.base_diffuse.as_ref().or(r.overlays.first().map(|(d, _)| d)).and_then(sampler) else { return true };
    r.overlays.iter().skip(r.folded).all(|(d, n)| sampler(d) == Some(diffuse) && n.as_ref().is_none_or(|n| sampler(n) == Some(diffuse)))
}

/// [design] Round 10a: one publication's palette ([`PALETTE_IMAGES`] images and
/// [`PALETTE_SAMPLERS`] sampler descriptions at most) and the quadrants it admits, in a
/// deterministic order: quadrants the previous publication admitted for unchanged cells
/// first, then the rest by grid and quadrant. A quadrant is admitted whole or keeps the
/// colour cache, with the reason. Samplers are shared by description: a palette sampler
/// stands for every image whose `ImageSampler` equals its representative's (texture.rs
/// gives landscape textures one description).
/// A quadrant of a cell: its grid and quadrant number.
pub type QuadrantAt = ((i32, i32), u8);
#[derive(Default)]
pub struct DetailPalette {
    pub palette: nvf_assets::nif_surface_blend::TerrainPalette,
    sampler_keys: Vec<bevy::image::ImageSampler>,
    pub admitted: Vec<(QuadrantAt, nvf_assets::nif_surface_blend::DetailQuadrant)>,
    pub refused: Vec<(QuadrantAt, &'static str)>,
}
impl DetailPalette {
    pub fn assemble<'a>(cells: impl IntoIterator<Item = &'a SurfaceCell>, images: &Assets<Image>, retained: &[((i32, i32), u8)]) -> Self {
        let mut order: Vec<(&SurfaceCell, u8)> = cells.into_iter().flat_map(|c| (0..4u8).map(move |q| (c, q))).collect();
        order.sort_by_key(|(c, q)| (!retained.contains(&(c.grid, *q)), c.grid, *q));
        let mut out = Self::default();
        for (cell, q) in order {
            match &cell.detail[q as usize] {
                DetailCapture::Colour(reason) => out.refused.push(((cell.grid, q), reason)),
                DetailCapture::Layers(d) => match out.admit(d, images) {
                    Ok(quadrant) => out.admitted.push(((cell.grid, q), quadrant)),
                    Err(reason) => out.refused.push(((cell.grid, q), reason)),
                },
            }
        }
        out
    }
    /// [design] Round 10a review: which entries each admitted quadrant reads and each
    /// image's own sampler description, for [`PublishedSurface::live_palette`]. A quadrant
    /// samples its diffuse sampler only with a base diffuse or an overlay, its normal
    /// sampler only with a base normal map (nif_surface_bindings.wesl
    /// `mesh_terrain_detail`); a textureless quadrant samples none, so the zero its table
    /// words hold for both keeps no sampler alive.
    pub fn usage(&self, images: &Assets<Image>) -> PaletteUse {
        let quadrants = self.admitted.iter().map(|((grid, _), q)| {
            let read = q.base_diffuse.iter().chain(&q.base_normal).copied().chain(q.overlays.iter().flat_map(|(d, n, _)| std::iter::once(*d).chain(*n))).collect();
            let diffuse = (q.base_diffuse.is_some() || !q.overlays.is_empty()).then_some(q.diffuse_sampler);
            let sampled = diffuse.into_iter().chain(q.base_normal.map(|_| q.normal_sampler)).collect();
            (*grid, read, sampled)
        }).collect();
        let own_sampler = self.palette.images.iter().map(|h| {
            let image = images.get(h.as_ref()?)?;
            self.sampler_keys.iter().position(|k| *k == image.sampler).map(|j| j as u16)
        }).collect();
        PaletteUse { full: self.palette.clone(), quadrants, own_sampler }
    }
    pub fn image(&self, h: &Handle<Image>, tentative: &mut Vec<Handle<Image>>) -> u16 {
        let at = self.palette.images.iter().map(Option::as_ref).chain(tentative.iter().map(Some)).position(|i| i == Some(h)).unwrap_or_else(|| { tentative.push(h.clone()); self.palette.images.len() + tentative.len() - 1 });
        at as u16
    }
    pub fn sampler(&self, image: &Image, h: &Handle<Image>, tentative: &mut Vec<(Handle<Image>, bevy::image::ImageSampler)>) -> u16 {
        let at = self.sampler_keys.iter().chain(tentative.iter().map(|(_, k)| k)).position(|k| *k == image.sampler)
            .unwrap_or_else(|| { tentative.push((h.clone(), image.sampler.clone())); self.sampler_keys.len() + tentative.len() - 1 });
        at as u16
    }
    fn admit(&mut self, d: &QuadrantDetail, images: &Assets<Image>) -> Result<nvf_assets::nif_surface_blend::DetailQuadrant, &'static str> {
        let r = d.resolved.as_ref().map_err(|reason| *reason)?;
        let loaded = |h: &Handle<Image>| images.get(h).ok_or("image-not-loaded");
        for h in r.images() { loaded(h)?; }
        if !samplers_reproduced(r, images) { return Err("sampler-mismatch"); }
        let (mut tentative, mut samplers) = (Vec::new(), Vec::new());
        let base_diffuse = r.base_diffuse.as_ref().map(|h| self.image(h, &mut tentative));
        let base_normal = r.base_normal.as_ref().map(|h| self.image(h, &mut tentative));
        let mut overlays = Vec::with_capacity(r.overlays.len());
        for (diffuse, normal) in &r.overlays {
            let two = normal.as_ref().map(|n| loaded(n).map(two_component)).transpose()?.unwrap_or(false);
            overlays.push((self.image(diffuse, &mut tentative), normal.as_ref().map(|n| self.image(n, &mut tentative)), two));
        }
        // The base diffuse sampler reads every diffuse and overlay normal map (terrain.wesl);
        // without a base texture the first overlay's stands in.
        let diffuse_rep = r.base_diffuse.as_ref().or(r.overlays.first().map(|(d, _)| d));
        let diffuse_sampler = match diffuse_rep { Some(h) => self.sampler(loaded(h)?, h, &mut samplers), None => 0 };
        let normal_sampler = match &r.base_normal { Some(h) => self.sampler(loaded(h)?, h, &mut samplers), None => diffuse_sampler };
        if self.palette.images.len() + tentative.len() > PALETTE_IMAGES { return Err("palette-images-full"); }
        if self.sampler_keys.len() + samplers.len() > PALETTE_SAMPLERS { return Err("palette-samplers-full"); }
        self.palette.images.extend(tentative.into_iter().map(Some));
        for (h, key) in samplers { self.palette.samplers.push(Some(h)); self.sampler_keys.push(key); }
        let base_two_component = r.base_normal.as_ref().map(|n| loaded(n).map(two_component)).transpose()?.unwrap_or(false);
        let t = r.uv;
        Ok(nvf_assets::nif_surface_blend::DetailQuadrant {
            cell_local: d.cell_local, base_diffuse, base_normal, diffuse_sampler, normal_sampler, overlays, folded: r.folded,
            base_two_component, flip_y: r.flip_y, base_rgb: r.base_rgb,
            uv: [t.matrix2.x_axis.x, t.matrix2.x_axis.y, t.matrix2.y_axis.x, t.matrix2.y_axis.y, t.translation.x, t.translation.y],
            tile: d.tile, tangent_sign: d.tangent_sign, features: r.features,
        })
    }
}

// [design] Receipts follow DrawMaterial's successful direct draw, not merely readiness
// or a fence. Every frame starts empty, so incomplete frames cannot accumulate to success.
#[derive(Component, Clone)]
pub struct BakeView {
    pub receipt: Receipt,
    pub height: Handle<Image>,
    pub resources_ready: Arc<AtomicBool>,
    pub transfers: Transfers,
    pub expected: HashSet<Entity>,
    pub complete: Arc<AtomicBool>,
    pub drawn: Arc<Mutex<HashSet<Entity>>>,
    pub submitted: Arc<Mutex<Option<Receipt>>>,
}

/// The bake cameras' views into the render world (what `ExtractComponentPlugin` does, but
/// gated). A view leaves with its camera: the bake camera is only ever despawned.
pub fn extract_bake_views(mut commands: Commands, views: Extract<Query<(RenderEntity, &BakeView)>>) {
    for (entity, view) in &views {
        commands.entity(entity).insert(view.clone());
    }
}

/// A bake view is in the render world (the receipt and span systems run only then).
pub fn any_bake_view(views: Query<(), With<BakeView>>) -> bool {
    !views.is_empty()
}

/// The render world's note that the receipts wrap the draw functions now.
#[derive(Resource)]
pub struct BakeReceiptsInstalled;

/// [design] A bake view is in the render world and the receipts are not installed yet:
/// the blend bakes for the first time since the gate opened (a run that never turns the
/// blend on keeps Bevy's own draw functions).
pub fn first_bake_view(views: Query<(), With<BakeView>>, installed: Option<Res<BakeReceiptsInstalled>>) -> bool {
    installed.is_none() && !views.is_empty()
}

/// Both phases' receipts, once (before the bake's passes are recorded; `DrawFunctions`
/// prepares each function when its phase renders), and round 10b's mip pipeline.
pub fn install_bake_receipts(world: &mut World) {
    set_draw_material::<Opaque3d, (bevy::pbr::DrawMaterial, BakeReceipt)>(world);
    set_draw_material::<Transparent3d, (bevy::pbr::DrawMaterial, BakeReceipt)>(world);
    let mips = MipPipeline::new(world.resource::<bevy::render::renderer::RenderDevice>().wgpu_device());
    world.insert_resource(mips);
    world.insert_resource(BakeReceiptsInstalled);
}

/// [design] The gate closed (no bake view, no blend or capture material left): both
/// phases get a new `DrawMaterial` command of Bevy's own, what bevy_pbr's
/// `add_render_command::<P, DrawMaterial>` installs, so an idle run draws as main does;
/// round 10b's mip pipeline is dropped.
pub fn uninstall_bake_receipts(world: &mut World) {
    set_draw_material::<Opaque3d, bevy::pbr::DrawMaterial>(world);
    set_draw_material::<Transparent3d, bevy::pbr::DrawMaterial>(world);
    world.remove_resource::<MipPipeline>();
    world.remove_resource::<BakeReceiptsInstalled>();
}

// [design] Base copies draw in Opaque3d, layer copies (alpha blended) in Transparent3d;
// while installed, both phases' DrawMaterial carries the receipt. The function keeps
// DrawMaterial's id, so prepared materials need no change either way.
fn set_draw_material<P: CachedRenderPipelinePhaseItem, C>(world: &mut World)
where
    C: RenderCommand<P> + Send + Sync + 'static,
    C::Param: bevy::ecs::system::ReadOnlySystemParam,
{
    let command = RenderCommandState::<P, C>::new(world);
    let functions = world.resource::<DrawFunctions<P>>();
    let mut functions = functions.write();
    let id = functions.id::<bevy::pbr::DrawMaterial>();
    functions.draw_functions[id.0 as usize] = Box::new(command);
}

/// The GPU time span's name (Tracy's GPU zone and the `--log-frame-times` list, graphics.rs).
pub const BAKE_SPAN: &str = "nvf_mesh_terrain_bake";
/// What the bake's span systems read: the render context, the view being drawn and the
/// bake views.
pub type BakeSpanParams = (bevy::render::renderer::RenderContext<'static, 'static>, Option<Res<'static, bevy::render::renderer::CurrentView>>, Query<'static, 'static, (), With<BakeView>>);

/// [design] A GPU time span around a bake view's whole draw ([`BAKE_SPAN`]; recorded only
/// with the render diagnostics on: `--log-frame-times`, a Tracy build). The span opens
/// before the view's first pass and closes after its last, so the bake's own passes nest
/// in it. Both ends are exclusive systems: the executor runs those on its scope's thread,
/// and the recorder pairs a span's end with the newest span still open on the same thread
/// (bevy_render `diagnostic/internal.rs`). Each end writes its timestamp into a command
/// encoder of its own, finished and queued at that system's place in the render order
/// (`RenderContext::add_command_buffer`), never into the render context's encoder: with
/// `NVF_PLAY_TEST_PROFILE_ENCODERS=1` asking for that encoder opens an automatic
/// `enc:<system>` span first, which the begin would nest inside and the context's drop
/// would close in its place (#2661 round 8). So neither system opens an `enc:` span, every
/// pass system in between opens and closes its own, and the end closes the bake span with
/// encoder profiling on or off. Any other view, or no recorder: nothing.
pub fn bake_span_begin(world: &mut World, state: &mut bevy::ecs::system::SystemState<BakeSpanParams>) {
    bake_span(world, state, true);
}
pub fn bake_span_end(world: &mut World, state: &mut bevy::ecs::system::SystemState<BakeSpanParams>) {
    bake_span(world, state, false);
}
fn bake_span(world: &mut World, state: &mut bevy::ecs::system::SystemState<BakeSpanParams>, begin: bool) {
    use bevy::render::diagnostic::RecordDiagnostics;
    {
        let Ok((mut ctx, view, bakes)) = state.get_mut(world) else { return };
        if !view.is_some_and(|v| bakes.contains(v.0)) { return; }
        let Some(recorder) = ctx.diagnostic_recorder() else { return };
        let mut encoder = ctx.render_device().create_command_encoder(&bevy::render::render_resource::CommandEncoderDescriptor { label: Some(BAKE_SPAN) });
        if begin {
            recorder.begin_time_span(&mut encoder, BAKE_SPAN.into());
        } else {
            recorder.end_time_span(&mut encoder);
        }
        ctx.add_command_buffer(encoder.finish());
    }
    state.apply(world);
}
pub fn reset_receipts(views: Query<&BakeView>, mut cameras: ResMut<bevy::render::camera::SortedCameras>) {
    // Freeze successful generations before another view pass can clear their target.
    cameras.0.retain(|camera| !views.get(camera.entity).is_ok_and(|view| view.complete.load(Ordering::Acquire)));
    for view in &views { lock_or_recover(&view.drawn).clear(); }
}
/// [design] Round 10b: the compute pipeline that filters a baked cell's lower colour levels
/// (terrain_surface_mips.wgsl). Created when the first bake view reaches the render world
/// (`install_bake_receipts`) and dropped when the gate closes (`uninstall_bake_receipts`),
/// so a run that never turns the blend on never compiles it.
#[derive(Resource)]
pub struct MipPipeline { pub layout: wgpu::BindGroupLayout, pub pipeline: wgpu::ComputePipeline }

/// The mip filter's source (terrain_surface_mips.wgsl).
pub const MIP_SHADER: &str = include_str!("terrain_surface_mips.wgsl");
/// [design] terrain_surface_mips.wgsl's workgroup side and its uniform's cell capacity.
pub const MIP_WORKGROUP: u32 = 8;
pub const MIP_CELLS: usize = 9;

/// [design] The mip filter's uniform: each cell's atlas column and row (top row 0, the bake's
/// reversed Y) in a `vec4<u32>`, then the cell count: terrain_surface_mips.wgsl `Cells`.
pub fn mip_cells(baked: &[(u32, u32)], resolution: u32) -> [u32; MIP_CELLS * 4 + 4] {
    let mut words = [0; MIP_CELLS * 4 + 4];
    let cells = &baked[..baked.len().min(MIP_CELLS)];
    for (i, &(x, y)) in cells.iter().enumerate() { words[i * 4] = x / resolution; words[i * 4 + 1] = y / resolution; }
    words[MIP_CELLS * 4] = cells.len() as u32;
    words
}
/// [design] One mip pass's workgroups: the level's texels per cell side in x and y, one
/// layer of workgroups per baked cell in z.
pub fn mip_workgroups(resolution: u32, level: u32, cells: u32) -> (u32, u32, u32) {
    let side = (resolution >> level).div_ceil(MIP_WORKGROUP);
    (side, side, cells)
}

impl MipPipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("mesh terrain colour mips"), source: wgpu::ShaderSource::Wgsl(MIP_SHADER.into()) });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh terrain colour mips"),
            entries: &[
                entry(0, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }),
                entry(1, wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: TextureFormat::Rgba16Float, view_dimension: wgpu::TextureViewDimension::D2 }),
                entry(2, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("mesh terrain colour mips"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("mesh terrain colour mips"), layout: Some(&pipeline_layout), module: &module,
            entry_point: Some("downsample"), compilation_options: default(), cache: None,
        });
        Self { layout, pipeline }
    }

    /// [design] Records, after `encoder`'s copies, one compute pass per level below 0: each
    /// writes level `k` of the `baked` cells (corners of their level-0 rectangles) as the
    /// linear mean of the 2 by 2 texels of level `k - 1` under each texel, every block inside
    /// its own cell (cells are whole at every level), so no cell's levels read another's.
    pub fn record(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, atlas: &wgpu::Texture, baked: &[(u32, u32)], resolution: u32) {
        use wgpu::util::DeviceExt;
        let words = mip_cells(baked, resolution);
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let cells = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("mesh terrain colour mip cells"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM });
        let level_view = |level| atlas.create_view(&wgpu::TextureViewDescriptor { label: Some("mesh terrain colour level"), base_mip_level: level, mip_level_count: Some(1), ..default() });
        for level in 1..colour_levels(resolution) {
            let (source, destination) = (level_view(level - 1), level_view(level));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mesh terrain colour mips"), layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&source) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&destination) },
                    wgpu::BindGroupEntry { binding: 2, resource: cells.as_entire_binding() },
                ],
            });
            let (x, y, z) = mip_workgroups(resolution, level, words[MIP_CELLS * 4]);
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("mesh terrain colour mips"), timestamp_writes: None });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(x, y, z);
        }
    }
}

/// [design] Round 10b: copies one cell's rectangle at `level` (corners given at level 0)
/// from one texture to another.
pub fn copy_cell(encoder: &mut wgpu::CommandEncoder, from: (&wgpu::Texture, (u32, u32)), to: (&wgpu::Texture, (u32, u32)), level: u32, resolution: u32) {
    let mut src = from.0.as_image_copy();
    src.mip_level = level; src.origin.x = from.1 .0 >> level; src.origin.y = from.1 .1 >> level;
    let mut dst = to.0.as_image_copy();
    dst.mip_level = level; dst.origin.x = to.1 .0 >> level; dst.origin.y = to.1 .1 >> level;
    let side = resolution >> level;
    encoder.copy_texture_to_texture(src, dst, Extent3d { width: side, height: side, depth_or_array_layers: 1 });
}
/// [design] Every planned bake draw, and nothing else, drew in this frame (the drawn set is
/// emptied every frame, so partial frames cannot add up). A copy-only view plans none.
pub fn draws_ready(expected: &HashSet<Entity>, drawn: &HashSet<Entity>) -> bool { expected == drawn }
/// [design] The receipt, once the assembly's submission (copies and mip passes) is queued
/// and the view's GPU images exist.
pub fn submit_receipts(views: Query<&BakeView>) {
    for view in &views {
        if view.resources_ready.load(Ordering::Acquire) && view.complete.load(Ordering::Acquire) {
            *lock_or_recover(&view.submitted) = Some(view.receipt);
        }
    }
}
pub struct BakeReceipt;
impl<P: PhaseItem> RenderCommand<P> for BakeReceipt {
    type Param = ();
    type ViewQuery = Option<&'static BakeView>;
    type ItemQuery = ();
    fn render<'w>(item: &P, view: ROQueryItem<'w, '_, Self::ViewQuery>, _: Option<()>, _: SystemParamItem<'w, '_, Self::Param>, _: &mut TrackedRenderPass<'w>) -> RenderCommandResult {
        if let Some(view) = view {
            // NoAutomaticBatching + NoIndirectDrawing: one successful indexed draw
            // represents this exact quadrant, with no indirect culling ambiguity.
            lock_or_recover(&view.drawn).insert(item.main_entity().id());
        }
        RenderCommandResult::Success
    }
}

pub type CapturedInput = ((i32, i32), Entity, u64);
pub fn stitched_dependents(inputs: &mut HashMap<Entity, u64>, captures: impl Iterator<Item = CapturedInput>) -> HashSet<(i32, i32)> {
    let mut stitched = HashSet::new();
    for (grid, entity, revision) in captures {
        // First residency does not change the LAND records the neighbours already
        // stitched from WorldData. Only reconstruction of a known input dirties them.
        if inputs.insert(entity, revision).is_some_and(|previous| previous != revision) {
            for offset in [(-1, 0), (1, 0), (0, -1), (0, 1)] { stitched.insert((grid.0 + offset.0, grid.1 + offset.1)); }
        }
    }
    stitched
}

/// [design] Capture sources are retained separately from their unlit clones. Edits to
/// source materials refresh those clones and dependencies before a new request is keyed.
/// Diffuse image modifications are versioned per dependency in update_cache.
pub fn refresh_captures(
    mut cells: Query<&mut SurfaceCell>,
    folded: Res<Assets<TerrainMaterial>>,
    ordinary: Res<Assets<nvf_assets::NifMaterial>>,
    folded_events: Option<Res<Messages<AssetEvent<TerrainMaterial>>>>,
    ordinary_events: Option<Res<Messages<AssetEvent<nvf_assets::NifMaterial>>>>,
    parallax_edits: Option<Res<crate::terrain::ParallaxEdits>>,
    mut cursors: Local<CaptureEvents>,
) {
    // Each changed folded material, and whether something other than this frame's parallax
    // flips changed it (a removal, or more Modified events than the flips made).
    let mut modified: HashMap<AssetId<TerrainMaterial>, u32> = HashMap::new();
    let mut removed: HashSet<AssetId<TerrainMaterial>> = HashSet::new();
    if let Some(events) = folded_events.as_ref() {
        for event in cursors.folded.read(events) {
            match event {
                AssetEvent::Modified { id } => *modified.entry(*id).or_default() += 1,
                AssetEvent::Removed { id } => { removed.insert(*id); }
                _ => {}
            }
        }
    }
    let flips = |id: &AssetId<TerrainMaterial>| parallax_edits.as_deref().and_then(|p| p.0.get(id)).copied().unwrap_or(0);
    let generic: HashSet<AssetId<TerrainMaterial>> = modified.iter().filter(|(id, n)| **n > flips(id)).map(|(id, _)| *id).chain(removed.iter().copied()).collect();
    let folded_changed: HashSet<AssetId<TerrainMaterial>> = modified.keys().copied().chain(removed.iter().copied()).collect();
    let ordinary_changed: HashSet<_> = ordinary_events.as_ref().map(|e| cursors.ordinary.read(e).filter_map(modified_asset).collect()).unwrap_or_default();
    for mut cell in &mut cells {
        // Component edits/replacement also refresh the derived dependency list. Preserve
        // the producer's change tick; this bookkeeping is not another content edit.
        if cell.is_changed() { cell.bypass_change_detection().refresh_dependencies(); }
        let dirty = cell.sources.iter().any(|s| match s { CaptureSource::Folded(h) => folded_changed.contains(&h.id()), CaptureSource::Single(h, _) => ordinary_changed.contains(&h.id()) });
        if !dirty { continue; }
        // #3322 review: the terrain parallax switch's own edits (and nothing else this frame)
        // leave the cell untouched when what it is made from compares equal (the bake copy
        // drops the switch, the detail never reads it); any other edit remakes it as before.
        let parallax_only = cell.sources.iter().all(|s| match s {
            CaptureSource::Folded(h) => !generic.contains(&h.id()),
            CaptureSource::Single(h, _) => !ordinary_changed.contains(&h.id()),
        });
        if parallax_only && captured_inputs_unchanged(&cell, &folded, &ordinary) { continue; }
        let sources = cell.sources.clone();
        let mut missing = false;
        for (source, (_, draw)) in sources.iter().zip(&mut cell.quadrants) {
            *draw = match source {
                CaptureSource::Folded(h) => {
                    let Some(m) = folded.get(h) else { missing = true; continue };
                    let mut m = m.clone();
                    bake_copy(&mut m);
                    CaptureDraw::Folded(Box::new(m))
                }
                CaptureSource::Single(h, layer) => {
                    let Some(m) = ordinary.get(h) else { missing = true; continue };
                    CaptureDraw::Single(SurfaceCaptureMaterial::from_source(m, *layer))
                }
            };
        }
        if missing { cell.paths = [CapturePath::HeightOnly("missing-source-material"); 4]; cell.quadrants.clear(); cell.sources.clear(); }
        // [design] Round 10a: the detail's textures and values come from the same source
        // materials; read them again. A source gone sends the quadrant to the colour cache
        // for good; an edit the detail cannot follow (layers no longer matching, or, round
        // 10a review, an overflow layer's colour, alpha or texture transform, or the base's
        // transform, `overflow-material`) keeps the capture with the reason, so the
        // publication refuses it (`DetailPalette::admit`) until an edit makes it
        // reproducible again.
        for d in &mut cell.detail {
            let DetailCapture::Layers(detail) = &mut *d else { continue };
            if missing { *d = DetailCapture::Colour("missing-source-material"); continue; }
            detail.resolved = resolve_detail(&detail.base, &detail.overflow, detail.opacity.len(), &folded, &ordinary);
        }
        cell.refresh_dependencies();
        // This is a source edit, not a LAND reconstruction; Changed catches it without
        // propagating a false stitched-LAND reconstruction to its neighbours.
    }
}
/// [design] A quadrant's detail resolved against its source materials as they are now
/// (capture, terrain.rs `DetailParts::capture`, and material refresh): the reasons of
/// [`ResolvedDetail::from_materials`], or `unresolved-materials` when a source material
/// is not in its assets.
pub fn resolve_detail(base: &DetailBase, overflow: &[Handle<nvf_assets::NifMaterial>], layers: usize, folded: &Assets<TerrainMaterial>, ordinary: &Assets<nvf_assets::NifMaterial>) -> Result<ResolvedDetail, &'static str> {
    const UNRESOLVED: &str = "unresolved-materials";
    let overflow: Vec<&nvf_assets::NifMaterial> = overflow.iter().map(|h| ordinary.get(h)).collect::<Option<_>>().ok_or(UNRESOLVED)?;
    match base {
        DetailBase::Folded(h) => { let m = folded.get(h).ok_or(UNRESOLVED)?; ResolvedDetail::from_materials(&m.base, None, Some(&m.extension), &overflow, layers) }
        DetailBase::Single(h) => { let m = ordinary.get(h).ok_or(UNRESOLVED)?; ResolvedDetail::from_materials(&m.base, Some(&m.extension), None, &overflow, layers) }
    }
}
/// Whether a cell's capture would come out the same from its source materials as they are
/// now: every bake copy as it is kept (compared whole, by its debug form: every field, every
/// texture handle) and every detail's resolution [design, #3322 review: compared inputs, not
/// remembered edits, so no edit is ever taken for another].
fn captured_inputs_unchanged(cell: &SurfaceCell, folded: &Assets<TerrainMaterial>, ordinary: &Assets<nvf_assets::NifMaterial>) -> bool {
    let draws = cell.sources.iter().zip(&cell.quadrants).all(|(source, (_, kept))| {
        let fresh = match source {
            CaptureSource::Folded(h) => folded.get(h).map(|m| {
                let mut m = m.clone();
                bake_copy(&mut m);
                CaptureDraw::Folded(Box::new(m))
            }),
            CaptureSource::Single(h, layer) => ordinary.get(h).map(|m| CaptureDraw::Single(SurfaceCaptureMaterial::from_source(m, *layer))),
        };
        fresh.is_some_and(|f| format!("{f:?}") == format!("{kept:?}"))
    });
    draws && cell.detail.iter().all(|d| match d {
        DetailCapture::Layers(detail) => resolve_detail(&detail.base, &detail.overflow, detail.opacity.len(), folded, ordinary) == detail.resolved,
        _ => true,
    })
}

fn modified_asset<A: Asset>(event: &AssetEvent<A>) -> Option<AssetId<A>> {
    match event { AssetEvent::Modified { id } | AssetEvent::Removed { id } => Some(*id), _ => None }
}
#[derive(Default)]
pub struct CaptureEvents {
    pub folded: bevy::ecs::message::MessageCursor<AssetEvent<TerrainMaterial>>,
    ordinary: bevy::ecs::message::MessageCursor<AssetEvent<nvf_assets::NifMaterial>>,
}

/// [design] Test aid only. Counts every main frame after an initially prepared retained
/// witness exists. It checks coherent CPU bytes and prepared material acknowledgements;
/// screenshots remain necessary to judge the actual rendered contact.
#[derive(Resource)]
pub struct ContinuityProbe {
    /// The crossing sequence the probe drives (`NVF_PLAY_TEST_MESH_BLEND_CROSSING`).
    pub crossing: Option<Crossing>,
    pub start: f64, pub duration: f64, pub done: bool, pub armed: bool,
    pub witnesses: Vec<(Entity, CellKey, Vec2)>,
    pub camera: Option<(i32, i32)>, pub colour: Option<AssetId<Image>>, pub request: u64,
    pub selected: Option<(i32, i32)>, pub direction: Option<(i32, i32)>, pub previous_pending: bool, pub recentres: u64, pub pending_reversals: u64,
    pub frames: u64, pub transitions: u64, pub pending: u64, pub retained: u64, pub pending_retained: u64, pub unwitnessed_pending: u64, pub replacements: u64,
    pub unpublished: u64, pub missing_enabled: u64, pub missing_prepared: u64, pub failures: u64,
    pub copied: usize, pub baked: usize,
}

/// [design] Test aid only (round 10a, the round-9b review's two notes):
/// `NVF_PLAY_TEST_MESH_BLEND_CROSSING=<y>:<z>:<delay>/<x>[,<delay>/<x>...]` (with the
/// continuity probe) puts the player's feet at game `(x, y, z)` step by step, on the
/// probe's own world clock and only after it armed: a step is due `delay` world seconds
/// after the previous step (after arming for the first), and every step after the first
/// also waits until the probe has seen, in a frame after the previous step, the selected
/// centre in the previous target's cell (its recentre) and pending work in the current
/// frame. So each reversal lands on a distinct later frame while a replacement is pending,
/// never in the same frame as the step before it. A step still waiting 10 world seconds
/// after it was due goes anyway and counts as a timeout. The staging go-to before arming
/// stays with `NVF_PLAY_TEST_GOTO`.
///
/// Round 10a review (P3): the replacement a step starts could settle before a later step
/// with a long delay came due, and that step would then wait for pending work that never
/// came, up to its timeout. So, until the next step is issued, the materials first seen
/// after a step are held unacknowledged ([`Crossing::hold`], mesh_terrain_blend.rs
/// `acknowledgeable`): that step's replacement stays pending until the driver has issued
/// the step after it, whatever its delay; retained clones, seen before, are never held, and
/// nothing is held after the last step or the probe's summary.
pub struct Crossing {
    pub y: f32, pub z: f32,
    pub steps: Vec<(f64, f32)>,
    pub next: usize,
    /// World seconds of the previous step (of arming, before the first).
    pub last_at: f64,
    pub last_frame: u64,
    pub last_target: Option<(i32, i32)>,
    pub timeouts: u64,
}
impl Crossing {
    const TIMEOUT: f64 = 10.0;
    pub fn parse(value: &str) -> Option<Self> {
        let mut parts = value.splitn(3, ':');
        let (y, z) = (parts.next()?.parse::<f32>().ok()?, parts.next()?.parse::<f32>().ok()?);
        let steps: Option<Vec<_>> = parts.next()?.split(',').map(|s| {
            let (delay, x) = s.split_once('/')?;
            let (delay, x) = (delay.trim().parse::<f64>().ok()?, x.trim().parse::<f32>().ok()?);
            (delay.is_finite() && delay >= 0.0 && x.is_finite()).then_some((delay, x))
        }).collect();
        let steps = steps.filter(|s| !s.is_empty())?;
        (y.is_finite() && z.is_finite()).then_some(Self { y, z, steps, next: 0, last_at: 0.0, last_frame: 0, last_target: None, timeouts: 0 })
    }
    /// Whether step `next` goes now: due, and (after the first) the previous step's
    /// recentre seen in a later probed frame with work pending now, or timed out. `None`:
    /// not yet; `Some(gated)`: go, `gated` false for a timeout.
    pub fn ready(&self, now: f64, frame: u64, selected: Option<(i32, i32)>, pending: bool) -> Option<bool> {
        let &(delay, _) = self.steps.get(self.next)?;
        let due = self.last_at + delay;
        if now < due { return None; }
        let seen = self.last_target.is_none_or(|target| frame > self.last_frame && selected == Some(target) && pending);
        if seen { Some(true) } else if now > due + Self::TIMEOUT { Some(false) } else { None }
    }
    /// The readiness hold after the steps issued so far (mesh_terrain_blend.rs
    /// `acknowledgeable`): the last step's number while another step follows, so the
    /// materials its replacement makes stay pending until that next step is issued; 0
    /// after the last step, so the sequence settles.
    pub fn hold(&self) -> u64 {
        if self.next < self.steps.len() { self.next as u64 } else { 0 }
    }
}
pub type ProbeShapes<'w, 's> = Query<'w, 's, (Entity, &'static nvf_assets::nif_surface_blend::BlendShape, &'static GlobalTransform, Option<&'static MeshMaterial3d<nvf_assets::nif_surface_blend::NifBlendMaterial>>)>;
