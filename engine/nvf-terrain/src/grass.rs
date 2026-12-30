//! Grass: plants generated on the landscape textures that name grass types (LTEX GNAM →
//! GRAS), not placed by references. Where they stand is `fnv_world::grass::place`; this
//! module draws them, per cell quadrant and grass type, with grass.wesl, which sways the
//! plants in the wind and lowers them into the ground beyond the grass distance.
//! Facts, sources and confidence tags: docs/spec-notes/grass.md.
//!
//! Two ways of drawing, one shader (grass.wesl):
//!
//! - **Instanced** (the default, [`GrassInstancedMaterial`]): each plant is one 48-byte
//!   record ([`plant_record`]: its spot, ground normal, turn, scales, shade, whether it leans
//!   with the slope), and the model's vertices are on the GPU once per shape (`proto`, one
//!   record a vertex). A chunk of up to 256 plants of one shape is drawn with a shared index
//!   mesh made for a bucket of 16, 32, 64, 128 or 256 plants ([`bucket_mesh`]), whose only
//!   vertex attribute ([`ATTRIBUTE_GRASS_VERTEX`]) names the plant within the chunk and the
//!   model vertex. The chunk's `MeshTag` is where its block of records starts in the shape's
//!   instance buffer ([`RecordPool`]); the vertex shader reads the record and the model vertex
//!   and does what the merged meshes did on the CPU. A block goes back to its pool when the
//!   chunk's entity goes ([`GrassChunk`]'s remove hook). [design] With high-poly grass
//!   replacers (500 and more vertices a tuft) the merged meshes held tens of millions of
//!   vertices and gigabytes of GPU memory; this keeps a plant at 48 bytes.
//! - **Merged** ([`GrassMaterial`]): every plant's copy of the shape merged into one mesh per
//!   cell quadrant and grass type ([`merged_mesh`]). Kept for devices that cannot read two
//!   more storage buffers in the vertex stage or run on a GL backend ([`GrassPath`], decided
//!   once at the start and logged), for a shape of more than 65,535 vertices (that shape
//!   only), and under the test aid `NVF_GRASS_MERGED=1` (the whole run: to compare the two).
//!
//! Grass fires (`nvf_play::grass_fire`, docs/design/grass-fire.md): the patches each
//! cell's plants stand on are the fires' fuel ([`GrassCtx::spawn`]), and every grass
//! material reads the fires' burn map ([`GrassBurn`]), which blackens and then sinks the
//! plants of the patches that burn (grass.wesl, "Burning").

use bevy::asset::RenderAssetUsages;
use bevy::math::Affine3A;
use bevy::mesh::Indices;
use bevy::mesh::MeshVertexAttribute;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::mesh::PrimitiveTopology;
use bevy::mesh::VertexFormat;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline, MeshPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError};
use bevy::render::renderer::{RenderAdapter, RenderDevice};
use bevy::render::storage::ShaderBuffer;
use bevy::shader::{ShaderDefVal, ShaderRef};
use fnv_nif::scene::{mesh_data, scene_objects, Decoded, SceneObject};
use fnv_nif::NifFile;
use fnv_world::grass::Grass;
use fnv_world::grass::GrassSettings;
use fnv_world::grass::Plant;
use nvf_assets::model::ModelCtx;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

pub type GrassMaterial = ExtendedMaterial<StandardMaterial, GrassSway>;
pub type GrassInstancedMaterial = ExtendedMaterial<StandardMaterial, GrassInstanced>;

const SHADER: &str = "embedded://nvforever/grass.wesl";

/// How far a vertex with sway weight 1 moves at no wind and at full wind (game units):
/// the game's `[Grass] fGrassWindMagnitudeMin` and `fGrassWindMagnitudeMax` [documented:
/// `Fallout_default.ini`; hypothesis: what they scale, grass.md §5].
const WIND_MAGNITUDE: (f32, f32) = (5.0, 125.0);

/// The plants a chunk's block of instance records holds, smallest first: a chunk takes the
/// smallest that fits it, and a group of more plants than the largest is split ([`split`])
/// [design: powers of two, so a block wastes at most half its records and a shape needs
/// five index meshes].
pub const BUCKETS: [usize; 5] = [16, 32, 64, 128, 256];

/// The floats of one record (a plant's, or a model vertex's): three `vec4<f32>`.
pub const RECORD_FLOATS: usize = 12;
pub type Record = [f32; RECORD_FLOATS];
const RECORD_BYTES: usize = RECORD_FLOATS * 4;

/// The fewest records an instance buffer holds; it grows by doubling [design].
pub const MIN_RECORDS: usize = 256;

/// The most vertices of a shape drawn instanced: the bucket meshes' attribute keeps the
/// model vertex in 16 bits ([`ATTRIBUTE_GRASS_VERTEX`]).
const MAX_INSTANCED_VERTICES: usize = 65_535;

/// The storage buffers a shader stage must be able to read for the instanced path: Bevy's
/// own in the vertex stage (the meshes' input, the visibility ranges, and what else a view
/// binds there) and the two of [`GrassInstanced`] [design: wgpu's default limit, which the
/// D3D12, Vulkan and Metal adapters give; downlevel devices that give fewer keep the merged
/// path].
const VERTEX_STORAGE_NEEDED: u32 = 8;

const INSTANCES_LABEL: &str = "grass instances";
const PROTO_LABEL: &str = "grass model vertices";

/// The one vertex attribute of the instanced path's bucket meshes: `(plant << 16) | vertex`,
/// the plant's place within its chunk's block and the model vertex (grass.wesl
/// `GrassVertex`).
pub const ATTRIBUTE_GRASS_VERTEX: MeshVertexAttribute = MeshVertexAttribute::new("Grass_Vertex", 0x4E56_4647_7261_7376, VertexFormat::Uint32);

pub use nvf_shader_types::GrassParams;

/// The extension part of [`GrassMaterial`]: the vertex shader of the main pass and the
/// prepass (so the depth matches), and the main pass's fragment shader, which softens
/// the strands' cut-out edges where the view is multisampled (grass.wesl, "Edges").
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct GrassSway {
    #[uniform(100)]
    pub params: GrassParams,
    /// The grass fires' burn map ([`GrassBurn`]), read by the vertex and fragment shaders.
    #[texture(101)]
    pub burn: Handle<Image>,
}

/// The extension part of [`GrassInstancedMaterial`]: as [`GrassSway`], with the shape's
/// model vertices and its plants' records, which the vertex shader reads (grass.wesl
/// `GRASS_INSTANCED`).
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct GrassInstanced {
    #[uniform(100)]
    pub params: GrassParams,
    #[texture(101)]
    pub burn: Handle<Image>,
    /// One record a model vertex ([`proto_records`]), written once.
    #[storage(102, read_only, visibility(vertex))]
    pub proto: Handle<ShaderBuffer>,
    /// One record a plant ([`plant_record`]), in blocks ([`RecordPool`]).
    #[storage(103, read_only, visibility(vertex))]
    pub instances: Handle<ShaderBuffer>,
}

/// The grass fires' burn map as a texture: one texel per patch, wrapping
/// (`nvf_play::grass_fire`, module notes), copied from the fires when it changes
/// (`crate::grass_fire_fx`). All zero (nothing burnt) without fires.
#[derive(Resource)]
pub struct GrassBurn(pub Handle<Image>);

impl FromWorld for GrassBurn {
    fn from_world(world: &mut World) -> Self {
        use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
        let n = nvf_play::grass_fire::MAP as u32;
        let image = Image::new_fill(Extent3d { width: n, height: n, depth_or_array_layers: 1 }, TextureDimension::D2, &[0], TextureFormat::R8Unorm, RenderAssetUsages::default());
        GrassBurn(world.resource_mut::<Assets<Image>>().add(image))
    }
}

/// Whether grass takes the ambient occlusion in the lighting (ssao_lighting.rs) where
/// bevy_pbr's rule gives it the def (it writes depth, in the prepass with its coverage). On by
/// default; the switch to leave the swaying blades out if their shimmer in shade outweighs
/// the darker roots in pictures [engineering choice, #2897 stage two plan §4].
const GRASS_READS_AMBIENT_OCCLUSION: bool = true;

/// The pipeline changes both grass materials make: fades, canopy, edges, depth test.
fn specialize_grass(descriptor: &mut RenderPipelineDescriptor, mesh_key: MeshPipelineKey) {
    // Grass fades in and out with its cell (fade.rs).
    nvf_assets::fade_prepass(descriptor, mesh_key);
    nvf_assets::enable_foliage_canopy(descriptor);
    if nvf_assets::authored::physical_pbr()
        && nvf_assets::authored::sss_enabled()
        && !descriptor.vertex.shader_defs.contains(&"PREPASS_PIPELINE".into())
    {
        if let Some(fragment) = descriptor.fragment.as_mut() {
            if !fragment.shader_defs.contains(&"NVF_FOLIAGE_SSS".into()) {
                fragment.shader_defs.push("NVF_FOLIAGE_SSS".into());
            }
        }
    }
    if !GRASS_READS_AMBIENT_OCCLUSION {
        nvf_assets::ambient_occlusion_opt_out(descriptor);
    }
    // A multisampled view with a depth-only prepass: the prepass writes the share of
    // the pixel's samples each blade covers, and the main pass tests depth for
    // equality (nvf_assets `grass_edges`).
    if nvf_assets::grass_edges(descriptor, mesh_key) {
        return;
    }
    // Main pass of any other multisampled view: the fragment's alpha is the share of
    // the pixel's samples it covers.
    let prepass = descriptor.vertex.shader_defs.contains(&"PREPASS_PIPELINE".into());
    if !prepass && descriptor.multisample.count > 1 {
        if let Some(fragment) = descriptor.fragment.as_mut() {
            fragment.shader_defs.push("GRASS_COVERAGE".into());
            descriptor.multisample.alpha_to_coverage_enabled = true;
        }
    }
    // Without multisampling both passes test the alpha at the cutoff: the main pass
    // tests depth for equality with the prepass (left alone with alpha to coverage).
    nvf_assets::depth_equal(descriptor, mesh_key);
}

fn push_def(defs: &mut Vec<ShaderDefVal>, def: &'static str) {
    let def = ShaderDefVal::from(def);
    if !defs.contains(&def) {
        defs.push(def);
    }
}

/// The shader defs of the instanced path's pipelines (main pass, prepasses, shadows), to its
/// vertex and fragment stages: `GRASS_INSTANCED`, `GRASS_TUFT_NORMALS` where the merged path
/// gives the plants tuft normals (Physical lighting, [`merged_mesh`]), and the defs bevy_pbr
/// would have pushed for the merged meshes' attributes (POSITION, NORMAL, UV_0, UV_1, COLOR:
/// bevy_pbr render/mesh.rs `MeshPipeline::specialize`; prepass/mod.rs
/// `PrepassPipeline::specialize` pushes `VERTEX_NORMALS` only in a normal or deferred
/// prepass), so `VertexOutput` (forward_io.wesl, prepass/io.wesl) has the same fields between
/// the vertex and fragment stages in every pass as on the merged path.
pub fn instanced_defs(prepass: bool, normals_in_prepass: bool, tuft_normals: bool) -> Vec<&'static str> {
    let mut defs = vec!["GRASS_INSTANCED", "VERTEX_POSITIONS", "VERTEX_UVS", "VERTEX_UVS_A", "VERTEX_UVS_B", "VERTEX_COLORS"];
    if !prepass || normals_in_prepass {
        defs.push("VERTEX_NORMALS");
    }
    if tuft_normals {
        defs.push("GRASS_TUFT_NORMALS");
    }
    defs
}

/// The instanced path's vertex input and defs ([`instanced_defs`]); before
/// [`specialize_grass`], so a fragment stage it makes from the vertex stage's defs has them.
fn specialize_instanced(descriptor: &mut RenderPipelineDescriptor, layout: &MeshVertexBufferLayoutRef) -> Result<(), SpecializedMeshPipelineError> {
    descriptor.vertex.buffers = vec![layout.0.get_layout(&[ATTRIBUTE_GRASS_VERTEX.at_shader_location(0)])?];
    let has = |d: &'static str| descriptor.vertex.shader_defs.contains(&ShaderDefVal::from(d));
    let defs = instanced_defs(has("PREPASS_PIPELINE"), has("NORMAL_PREPASS_OR_DEFERRED_PREPASS"), nvf_assets::authored::physical_pbr());
    for def in defs {
        push_def(&mut descriptor.vertex.shader_defs, def);
        if let Some(fragment) = descriptor.fragment.as_mut() {
            push_def(&mut fragment.shader_defs, def);
        }
    }
    Ok(())
}

impl MaterialExtension for GrassSway {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn prepass_vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        specialize_grass(descriptor, key.mesh_key);
        Ok(())
    }
}

impl MaterialExtension for GrassInstanced {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn prepass_vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        specialize_instanced(descriptor, layout)?;
        specialize_grass(descriptor, key.mesh_key);
        // A fragment stage made after the defs were pushed (the fade's prepass fragment)
        // takes them too.
        if let Some(fragment) = descriptor.fragment.as_mut() {
            for def in instanced_defs(
                descriptor.vertex.shader_defs.contains(&"PREPASS_PIPELINE".into()),
                descriptor.vertex.shader_defs.contains(&"NORMAL_PREPASS_OR_DEFERRED_PREPASS".into()),
                nvf_assets::authored::physical_pbr(),
            ) {
                push_def(&mut fragment.shader_defs, def);
            }
        }
        Ok(())
    }
}

/// Grass settings from the command line.
#[derive(Resource, Clone, Copy, Debug)]
pub struct GrassConfig {
    /// Grass grows and is drawn (`--no-grass`; the settings page switches it while the
    /// game runs: off hides what has grown and grows none on the cells loaded from then
    /// on, on shows it again and grows what those cells are owed, [`GrassOwed`]).
    pub enabled: bool,
    /// Grass is fully drawn up to this distance from the camera (the game's
    /// `fGrassStartFadeDistance`) and gone `fade_range` further (`fGrassFadeRange`).
    pub fade_start: f32,
    pub fade_range: f32,
    /// Factors on the ambient light and on the sun's light for grass (grass.md §5).
    pub light: (f32, f32),
    pub generate: GrassSettings,
}

/// Which way grass is drawn in this run (module notes), decided once at the start
/// ([`choose_path`]). Merged until then.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GrassPath {
    pub instanced: bool,
}

/// Whether the instanced path can run: `Err` says why not. `merged_aid`: the test aid
/// `NVF_GRASS_MERGED=1`; `gl`: a GL backend; `vertex_storage`: the adapter reads storage
/// buffers in vertex shaders (wgpu `DownlevelFlags::VERTEX_STORAGE`); `storage_per_stage`:
/// the device's `max_storage_buffers_per_shader_stage`.
pub fn instanced_check(merged_aid: bool, gl: bool, vertex_storage: bool, storage_per_stage: u32) -> Result<(), &'static str> {
    if merged_aid {
        Err("test aid NVF_GRASS_MERGED=1")
    } else if gl {
        Err("GL backend")
    } else if !vertex_storage {
        Err("no storage buffers in vertex shaders")
    } else if storage_per_stage < VERTEX_STORAGE_NEEDED {
        Err("too few storage buffers a shader stage")
    } else {
        Ok(())
    }
}

/// Decide [`GrassPath`] from the test aid and the device, and log it.
pub fn choose_path(mut path: ResMut<GrassPath>, device: Option<Res<RenderDevice>>, adapter: Option<Res<RenderAdapter>>) {
    let aid = std::env::var("NVF_GRASS_MERGED").is_ok_and(|v| v.trim() == "1");
    let chosen = match (device, adapter) {
        (Some(device), Some(adapter)) => instanced_check(
            aid,
            adapter.get_info().backend == wgpu::Backend::Gl,
            adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::VERTEX_STORAGE),
            device.limits().max_storage_buffers_per_shader_stage,
        ),
        _ if aid => Err("test aid NVF_GRASS_MERGED=1"),
        _ => Err("no render device"),
    };
    match chosen {
        Ok(()) => info!("grass: instanced ({RECORD_BYTES} bytes a plant, each model's vertices on the GPU once)"),
        Err(why) => info!("grass: merged meshes ({why})"),
    }
    path.instanced = chosen.is_ok();
}

/// How a shape is drawn ([`GrassPath`], and its size).
pub enum ShapeDraw {
    Merged(Handle<GrassMaterial>),
    Instanced(InstancedShape),
}

/// An instanced shape's material and instance buffer; its records' pool and bucket meshes
/// are in [`GrassCache`] ([`ShapeGpu`]).
pub struct InstancedShape {
    pub material: Handle<GrassInstancedMaterial>,
    pub instances: Handle<ShaderBuffer>,
}

/// One shape of a grass model, kept on the CPU: the merged path gives every plant a
/// transformed copy; the instanced path bounds the plants with it.
pub struct GrassShape {
    pub positions: Vec<Vec3>,
    /// The tallest vertex above the shape's foot (game units, at least 6).
    pub max_height: f32,
    /// How far the vertices reach from the foot across (game units), and their lowest and
    /// highest z: the plants' bounds on the instanced path ([`plant_bounds`]).
    pub foot_radius: f32,
    pub low: f32,
    pub high: f32,
    pub uvs: Vec<[f32; 2]>,
    /// Vertex colours (linear); the alpha is the sway weight.
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub draw: ShapeDraw,
}

/// A shape's reach across and its lowest and highest z ([`GrassShape`]).
pub fn extent(positions: &[Vec3]) -> (f32, f32, f32) {
    let radius = positions.iter().fold(0.0f32, |m, p| m.max(Vec2::new(p.x, p.y).length()));
    let low = positions.iter().fold(f32::MAX, |m, p| m.min(p.z));
    let high = positions.iter().fold(f32::MIN, |m, p| m.max(p.z));
    (radius, low.min(high), high)
}

pub struct GrassModel {
    pub shapes: Vec<GrassShape>,
}

/// The pool of one instanced shape's plant records, on the CPU (uploaded by
/// [`upload_instances`]). Blocks are handed out by bucket ([`BUCKETS`]): a freed block goes to
/// its bucket's free list and is taken again first; else the pool grows at its end.
#[derive(Default)]
pub struct RecordPool {
    /// The whole buffer: the blocks, then unused records up to a power of two.
    pub records: Vec<Record>,
    /// Where the next new block starts.
    pub end: usize,
    /// Freed blocks' offsets, by bucket.
    free: [Vec<u32>; BUCKETS.len()],
    /// Plants held in records.
    pub plants: usize,
    /// The records changed since the last upload.
    pub dirty: bool,
}

impl RecordPool {
    /// A block of bucket `bucket` holding `plants` (and "no plant" records after them):
    /// its offset in records.
    pub fn allocate(&mut self, bucket: usize, plants: &[Record]) -> u32 {
        let size = BUCKETS[bucket];
        let n = plants.len().min(size);
        let offset = match self.free[bucket].pop() {
            Some(o) => o as usize,
            None => {
                let o = self.end;
                self.end += size;
                if self.end > self.records.len() {
                    self.records.resize(self.end.next_power_of_two().max(MIN_RECORDS), [0.0; RECORD_FLOATS]);
                }
                o
            }
        };
        let block = &mut self.records[offset..offset + size];
        block[..n].copy_from_slice(&plants[..n]);
        block[n..].fill([0.0; RECORD_FLOATS]);
        self.plants += n;
        self.dirty = true;
        offset as u32
    }

    /// Give a block back ([`GrassChunk`]'s remove hook).
    pub fn release(&mut self, bucket: usize, offset: u32, plants: u32) {
        self.free[bucket].push(offset);
        self.plants = self.plants.saturating_sub(plants as usize);
    }
}

/// The GPU side of an instanced shape that has plants: its records' pool and the bucket
/// meshes made so far.
pub struct ShapeGpu {
    pub instances: Handle<ShaderBuffer>,
    pub pool: RecordPool,
    buckets: [Option<Handle<Mesh>>; BUCKETS.len()],
    /// Bytes of the bucket meshes made and of the model's vertex records.
    mesh_bytes: usize,
}

impl ShapeGpu {
    pub fn new(instances: Handle<ShaderBuffer>, vertices: usize) -> Self {
        Self { instances, pool: RecordPool::default(), buckets: Default::default(), mesh_bytes: vertices * RECORD_BYTES }
    }

    /// The shape's index mesh for bucket `bucket`, made on first use.
    pub fn bucket(&mut self, bucket: usize, shape: &GrassShape, meshes: &mut Assets<Mesh>) -> Handle<Mesh> {
        if let Some(h) = &self.buckets[bucket] {
            return h.clone();
        }
        let plants = BUCKETS[bucket];
        let h = meshes.add(bucket_mesh(shape.positions.len(), &shape.indices, plants));
        self.mesh_bytes += plants * (shape.positions.len() + shape.indices.len()) * 4;
        self.buckets[bucket] = Some(h.clone());
        h
    }
}

/// Grass types, the textures that grow them and their models, loaded on first use.
#[derive(Resource, Default)]
pub struct GrassCache {
    pub types: Vec<Grass>,
    pub by_form: HashMap<u32, Option<usize>>,
    /// LTEX FormID → indices into `types`.
    pub texture_types: HashMap<u32, Vec<usize>>,
    /// Per index into `types`; `None` remembers a failure.
    pub models: HashMap<usize, Option<Arc<GrassModel>>>,
    /// The instanced shapes' records and bucket meshes, by (index into `types`, shape).
    pub instanced: HashMap<(usize, usize), ShapeGpu>,
    /// Plants in the loaded cells, and those of them near enough to be drawn.
    pub plants: usize,
    pub plants_in_range: usize,
    /// Plants generated since the start, and the time spent placing them and building
    /// their meshes (part of the cells' loading time).
    pub plants_generated: usize,
    pub build_ms: f64,
}

impl GrassCache {
    /// Grass models made (the stress census).
    pub fn models(&self) -> usize {
        self.models.values().flatten().count()
    }

    pub fn describe(&self) -> String {
        let mut s = format!("grass {} plants ({} in range, {} types)", self.plants, self.plants_in_range, self.models.values().flatten().count());
        if !self.instanced.is_empty() {
            let held: usize = self.instanced.values().map(|g| g.pool.plants).sum();
            let records: usize = self.instanced.values().map(|g| g.pool.records.len() * RECORD_BYTES).sum();
            let meshes: usize = self.instanced.values().map(|g| g.mesh_bytes).sum();
            let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
            s += &format!(", instanced: {held} plants in records, {:.1} MB instance buffers, {:.1} MB bucket meshes and model vertices", mb(records), mb(meshes));
        }
        s
    }
}

/// The block of instance records an instanced chunk draws ([`RecordPool`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: usize,
    pub shape: usize,
    pub offset: u32,
    pub bucket: usize,
    pub plants: u32,
}

/// On a cell whose grass was not grown because grass was switched off: what growing it
/// takes, once grass is switched on ([`grow_owed`]).
#[derive(Component, Clone, Copy, Debug)]
pub struct GrassOwed {
    pub land: u32,
    pub grid: (i32, i32),
    pub water: Option<f32>,
}

/// Waves per minute (GRAS wave period [documented: Construction Set wiki; hypothesis:
/// real minutes, grass.md §5]) as an angular speed in rad/s.
pub fn wave_speed(wave_period: f32) -> f32 {
    std::f32::consts::TAU * wave_period.max(0.0) / 60.0
}

/// How far a vertex with sway weight 1 moves for a wind strength of 0-1.
pub fn wind_magnitude(strength: f32) -> f32 {
    WIND_MAGNITUDE.0 + (WIND_MAGNITUDE.1 - WIND_MAGNITUDE.0) * strength.clamp(0.0, 1.0)
}

/// The storage buffers of instanced shapes made this frame, on their way into
/// `Assets<ShaderBuffer>`. [design] Their handles are reserved at once and the buffers
/// put in by [`upload_instances`] in the same frame, so the material made with them
/// never reaches the renderer before they do: a material whose buffer is missing is
/// given Bevy's one-byte placeholder, which a storage binding refuses (a validation
/// error for each such frame).
#[derive(Resource)]
pub struct GrassBuffers {
    handles: bevy::asset::AssetHandleProvider,
    pending: Vec<(Handle<ShaderBuffer>, ShaderBuffer)>,
}

impl FromWorld for GrassBuffers {
    fn from_world(world: &mut World) -> Self {
        GrassBuffers { handles: world.resource::<Assets<ShaderBuffer>>().get_handle_provider(), pending: Vec::new() }
    }
}

impl GrassBuffers {
    pub fn add(&mut self, buffer: ShaderBuffer) -> Handle<ShaderBuffer> {
        let handle = self.handles.reserve_handle().typed::<ShaderBuffer>();
        self.pending.push((handle.clone(), buffer));
        handle
    }
}

/// Copy the instance records that changed this frame to their buffers. [design] The
/// material's bind group needs no touch: a `ShaderBuffer` whose GPU buffer is made anew
/// (it grew) is listed in bevy_render's `RenderChangedShaderBuffers`, and the material
/// bind groups that hold it are made again in the same frame (vendored bevy_render
/// storage.rs `prepare_asset`, material_bind_groups.rs
/// `invalidate_bind_group_for_changed_shader_buffers_if_needed`); one of the same size is
/// written in place.
pub fn upload_instances(mut cache: ResMut<GrassCache>, mut new: ResMut<GrassBuffers>, mut buffers: ResMut<Assets<ShaderBuffer>>) {
    // The buffers of the shapes built this frame, before anything reads them.
    for (handle, buffer) in new.pending.drain(..) {
        if let Err(e) = buffers.insert(handle.id(), buffer) {
            warn!("grass: a shape's buffer was not kept: {e}");
        }
    }
    if !cache.instanced.values().any(|g| g.pool.dirty) {
        return;
    }
    for gpu in cache.instanced.values_mut().filter(|g| g.pool.dirty) {
        // A buffer not in yet (none should be: they go in above) stays dirty.
        if let Some(mut b) = buffers.get_mut(&gpu.instances) {
            *b = records_buffer(&gpu.pool.records, INSTANCES_LABEL);
            gpu.pool.dirty = false;
        }
    }
}

/// Where a model's shapes go: the materials and, on the instanced path, the taker of new buffers
/// that makes their buffers ([`load_model`]).
pub struct ShapeSink<'a> {
    pub merged: &'a mut Assets<GrassMaterial>,
    pub instanced: Option<(&'a mut Assets<GrassInstancedMaterial>, &'a mut GrassBuffers)>,
    pub params: GrassParams,
    pub burn: &'a Handle<Image>,
}

/// Model space → cell space for one plant: scaled, turned about the vertical, leaned onto
/// the slope, moved to its place.
pub fn plant_transform(p: &Plant, fit_to_slope: bool) -> Affine3A {
    let lean = if fit_to_slope { Quat::from_rotation_arc(Vec3::Z, Vec3::from_array(p.normal).normalize_or(Vec3::Z)) } else { Quat::IDENTITY };
    Affine3A::from_scale_rotation_translation(
        Vec3::new(p.scale[0], p.scale[0], p.scale[1]),
        lean * Quat::from_rotation_z(p.yaw),
        Vec3::from_array(p.position),
    )
}

/// The index of the smallest bucket that holds `n` plants ([`BUCKETS`]); `None` for none or
/// more than the largest.
pub fn bucket_for(n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    BUCKETS.iter().position(|&b| n <= b)
}

/// A group of `n` plants as instanced chunks, in the placement order: ranges of at most the
/// largest bucket, each with its bucket.
pub fn split(n: usize) -> impl Iterator<Item = (Range<usize>, usize)> {
    let max = BUCKETS[BUCKETS.len() - 1];
    (0..n).step_by(max).map(move |start| {
        let end = (start + max).min(n);
        (start..end, bucket_for(end - start).unwrap_or(BUCKETS.len() - 1))
    })
}

/// A plant's instance record (grass.wesl `GrassRecord`, the instanced vertex shader):
/// (spot in cell space xyz, [`shade_colour`] of its shade), (the ground's unit normal xyz,
/// scale across), (cos yaw, sin yaw, scale up, 1 where it leans with the slope else 0).
/// Scales of 0 both mean "no plant" (the unused end of a block).
pub fn plant_record(p: &Plant, fit_to_slope: bool) -> Record {
    let n = Vec3::from_array(p.normal).normalize_or(Vec3::Z);
    let (sin, cos) = p.yaw.sin_cos();
    [
        p.position[0],
        p.position[1],
        p.position[2],
        shade_colour(p.shade),
        n.x,
        n.y,
        n.z,
        p.scale[0],
        cos,
        sin,
        p.scale[1],
        if fit_to_slope { 1.0 } else { 0.0 },
    ]
}

/// A plant's bounds in cell space on the instanced path, without transforming the model's
/// vertices (what the merged path does, and what the instanced path saves) [design]: the
/// shape's reach across and its z range, scaled by the plant's scales, around its spot; a
/// plant that leans with the slope can turn any way, so it gets the sphere of the farthest
/// reach. Conservative: every vertex of the plant lies inside.
pub fn plant_bounds(shape: &GrassShape, p: &Plant, fit_to_slope: bool) -> (Vec3, Vec3) {
    let at = Vec3::from_array(p.position);
    let across = shape.foot_radius * p.scale[0].abs();
    let (a, b) = (shape.low * p.scale[1], shape.high * p.scale[1]);
    let (z0, z1) = (a.min(b), a.max(b));
    if fit_to_slope {
        let reach = Vec2::new(across, z0.abs().max(z1.abs())).length();
        (at - Vec3::splat(reach), at + Vec3::splat(reach))
    } else {
        (at + Vec3::new(-across, -across, z0), at + Vec3::new(across, across, z1))
    }
}

/// A shape's model vertices as records (grass.wesl `grass_proto`): (position xyz, sway
/// weight = the colour's alpha), (uv, 0, 0), (linear colour rgb, 0).
pub fn proto_records(positions: &[Vec3], uvs: &[[f32; 2]], colors: &[[f32; 4]]) -> Vec<Record> {
    positions.iter().zip(uvs).zip(colors).map(|((p, uv), c)| [p.x, p.y, p.z, c[3], uv[0], uv[1], 0.0, 0.0, c[0], c[1], c[2], 0.0]).collect()
}

/// Records as a storage buffer the render world takes (the main world keeps its own copy).
fn records_buffer(records: &[Record], label: &'static str) -> ShaderBuffer {
    let mut b = ShaderBuffer::new(records.to_vec(), RenderAssetUsages::RENDER_WORLD);
    b.label = label.into();
    b
}

/// The index mesh of a shape for a bucket of `plants`: for each plant of the block and each
/// model vertex the attribute `(plant << 16) | vertex` ([`ATTRIBUTE_GRASS_VERTEX`]), and the
/// shape's triangles once a plant. Nothing else: grass.wesl reads the rest from the records.
pub fn bucket_mesh(vertices: usize, indices: &[u32], plants: usize) -> Mesh {
    let v = vertices as u32;
    let packed: Vec<u32> = (0..plants as u32).flat_map(|o| (0..v).map(move |i| (o << 16) | i)).collect();
    let idx: Vec<u32> = (0..plants as u32).flat_map(|o| indices.iter().map(move |i| o * v + i)).collect();
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    mesh.insert_attribute(ATTRIBUTE_GRASS_VERTEX, packed);
    mesh.insert_indices(Indices::U32(idx));
    mesh
}

/// A stored colour value (display space) as a linear one. The game multiplies texture,
/// vertex colour and light in display space [hypothesis, as for the landscape's vertex
/// colours, terrain.rs]; this renderer multiplies in linear space.
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The brightness factor of a plant's shade. The factor is a display-space one
/// [hypothesis, as for the trees' dimming, tree.rs]; vertex colours multiply in linear
/// space, where the same darkening is the factor to the power 2.2.
pub fn shade_colour(shade: f32) -> f32 {
    shade.clamp(0.0, 1.0).powf(2.2)
}

/// One mesh holding a copy of `shape` for every plant (cell space), and its bounds.
///
/// Attributes: every vertex carries the landscape's normal under the plant, so the plant
/// is lit like the ground it stands on, whichever way its faces point. The models' own
/// normals are not used: most point sideways or down, which under the sun would leave
/// the plants nearly unlit, and the game's grass is evenly lit [observed; hypothesis,
/// grass.md §5]. UV_1 is (sway weight, height above the plant's foot), which grass.wesl
/// uses for the wind and the fade. The colour's alpha (the colour itself is opaque) holds
/// the way from the vertex to its plant's foot ([`pack_foot`]): the whole plant reads the
/// grass fires' burn map at its foot, so it chars and sinks as one (grass.wesl,
/// "Burning").
/// Under Physical lighting (canopy shading, part 3b of #3828's split): a tuft's normal, from
/// the ground's at its dense root out to radial at the blade tips, so tufts catch the low
/// sun's rim across their cards in place of one flat ground normal [design, tuned by eye on
/// #3828's branch]. The instanced path computes the same in grass.wesl.
pub fn grass_canopy_normal(w: Vec3, foot: Vec3, ground: Vec3, max_h: f32, max_r: f32) -> Vec3 {
    let ground = ground.normalize_or(Vec3::Z);
    let offset = w - foot;
    let height = offset.dot(ground).max(0.0);
    let horiz = offset - ground * offset.dot(ground);
    let tip = (height / max_h.max(1.0)).clamp(0.0, 1.0);
    let rad = (horiz.length() / max_r.max(1.0)).clamp(0.0, 1.0);
    let horiz_scale = 0.55 + 0.65 * tip.max(rad * 0.7);
    let up_scale = (0.85 - 0.30 * tip).max(0.40) * max_r.max(6.0);
    (horiz * horiz_scale + ground * up_scale).normalize_or(ground)
}

pub fn merged_mesh(shape: &GrassShape, plants: &[&Plant], fit_to_slope: bool) -> (Mesh, Vec3, Vec3) {
    let tuft_normals = nvf_assets::authored::physical_pbr();
    let shape_max_r = shape.foot_radius.max(4.0);
    let n = shape.positions.len() * plants.len();
    let (mut pos, mut nor, mut uv, mut uv_b, mut col) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    let mut idx = Vec::with_capacity(shape.indices.len() * plants.len());
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in plants {
        let first = pos.len() as u32;
        let t = plant_transform(p, fit_to_slope);
        let shade = shade_colour(p.shade);
        let ground = Vec3::from_array(p.normal);
        let foot = Vec3::from_array(p.position);
        let max_h = (shape.max_height * p.scale[1]).max(6.0);
        let max_r = (shape_max_r * p.scale[0]).max(4.0);
        for (i, v) in shape.positions.iter().enumerate() {
            let w = t.transform_point3(*v);
            lo = lo.min(w);
            hi = hi.max(w);
            pos.push(w.to_array());
            if tuft_normals {
                nor.push(grass_canopy_normal(w, foot, ground, max_h, max_r).to_array());
            } else {
                nor.push(p.normal);
            }
            uv.push(shape.uvs[i]);
            let c = shape.colors[i];
            uv_b.push([c[3], (w.z - p.position[2]).max(0.0)]);
            col.push([c[0] * shade, c[1] * shade, c[2] * shade, pack_foot(p.position[0] - w.x, p.position[1] - w.y)]);
        }
        idx.extend(shape.indices.iter().map(|i| first + i));
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, uv_b);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    mesh.insert_indices(Indices::U32(idx));
    (mesh, lo, hi)
}

/// The way from a vertex to its plant's foot (game x, y, units), rounded to whole units and
/// kept within ±1023, as one number: (x + 1024) × 2048 + (y + 1024), below 2²² so a 32-bit
/// float holds it exactly (grass.wesl `foot_of` unpacks it).
pub fn pack_foot(dx: f32, dy: f32) -> f32 {
    let q = |v: f32| (v.round().clamp(-1023.0, 1023.0) + 1024.0) as u32;
    (q(dx) * 2048 + q(dy)) as f32
}

/// Archive path of a GRAS model: `meshes\...`, lower case.
pub fn model_path(model: &str) -> String {
    let m = model.trim().replace('/', "\\").to_ascii_lowercase();
    let m = m.trim_start_matches('\\');
    if m.starts_with("meshes\\") {
        m.to_string()
    } else {
        format!("meshes\\{m}")
    }
}

fn affine(t: &fnv_nif::scene::Transform) -> Affine3A {
    let m = Mat3::from_cols_array(&t.rotation).transpose(); // stored row-major
    Affine3A::from_mat3_translation(m * t.scale, Vec3::from_array(t.translation))
}

/// The surface both grass materials share.
fn grass_base(image: Option<Handle<Image>>, cutoff: Option<f32>) -> StandardMaterial {
    StandardMaterial {
        base_color: if image.is_some() { Color::WHITE } else { Color::srgb(0.55, 0.5, 0.3) },
        base_color_texture: image,
        alpha_mode: AlphaMode::Mask(cutoff.unwrap_or(0.5)),
        // Both faces drawn and lit alike: the normal is the ground's, not the face's.
        cull_mode: None,
        double_sided: false,
        perceptual_roughness: 1.0,
        reflectance: 0.0,
        ..default()
    }
}

/// The shapes of a grass model with their textures. Grass models are plain triangle
/// shapes whose texture is named by a TallGrassShaderProperty and which are cut out by a
/// NiAlphaProperty alpha test [observed: grass.md §2]; the general model loader
/// (`nvf_assets::model`) reads neither that property's texture nor the vertex alpha.
pub fn load_model(path: &str, models: &mut ModelCtx, sink: &mut ShapeSink) -> Result<GrassModel, String> {
    let bytes = models.data.read(path).ok_or("not in any archive")?;
    let schema = models.data.schema.clone();
    let file = NifFile::parse(&bytes, Some(&schema)).map_err(|e| e.to_string())?;
    let dec = Decoded::new(&file, &bytes, &schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut shapes = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        // The shape and its ancestors, nearest first.
        let mut chain: Vec<&SceneObject> = vec![o];
        while let Some(&p) = chain.last().and_then(|c| c.parent).and_then(|p| by_block.get(&p)) {
            if chain.len() > 64 {
                break;
            }
            chain.push(p);
        }
        let block = |b: usize| dec.blocks[b].as_ref().ok();
        if chain.iter().any(|c| block(c.block).and_then(|s| s.int("flags")).unwrap_or(0) & 1 != 0) {
            continue; // hidden
        }
        let to_model = chain.iter().fold(Affine3A::IDENTITY, |t, c| affine(&c.transform) * t);
        let Some(data) = block(o.block).and_then(|s| s.block_ref("data")).and_then(|r| dec.get(r)) else { continue };
        let md = mesh_data(data);
        let n = md.positions.len();
        if n == 0 || md.triangles.is_empty() {
            continue;
        }
        // Properties: the nearest object that names one wins.
        let (mut texture, mut cutoff) = (None, None);
        for c in &chain {
            for &r in block(c.block).and_then(|s| s.refs("properties")).unwrap_or_default() {
                let Some(s) = dec.get(r) else { continue };
                match file.blocks[r as usize].type_name.as_str() {
                    "NiAlphaProperty" if cutoff.is_none() => {
                        let (flags, threshold) = (s.int("flags").unwrap_or(0), s.int("threshold").unwrap_or(128));
                        // Bit 9: alpha test; bits 10-12 = 4: "greater than" (nif.xml AlphaFlags).
                        let strict = (flags >> 10) & 7 == 4;
                        cutoff = (flags & 0x200 != 0).then_some((threshold as f32 + if strict { 0.5 } else { 0.0 }) / 255.0);
                    }
                    _ if texture.is_none() && dec.is_a(r as usize, "BSShaderProperty") => {
                        texture = s.text("file_name").map(str::to_string).filter(|t| !t.trim().is_empty());
                    }
                    _ => {}
                }
            }
        }
        // Grass textures are sampled clamped at their edges, not repeated.
        //
        // The grass models share one atlas (`GrassWastelandComp01.dds`, 1024 × 1024, four
        // plants), and several reach a little past it: the blade tips of `GrassWasteland02`,
        // `03` and `04` have V −0.013, −0.1 and −0.008, `GrassWasteland07` reaches U 1.23
        // [observed: `fnvtool nif decode`]. Repeated, those tips sample the far edge of the
        // atlas: its bottom rows are the dense feet of the plants below (mean alpha 66–70 of
        // 255, about 300 of 1,024 texels above alpha 100), while its top row and its left and right
        // columns are empty (alpha 0) [observed: the texture decoded from `Fallout - Textures2.bsa`].
        // So every such tip carried a small opaque triangle of blade feet, floating above the
        // plant (owner's playtest, 2026-10-12, `grasspixels`). The game shows none, which
        // clamping explains [hypothesis: the game's grass sampler clamps; the shader property
        // stores no clamp mode].
        let image = texture.as_deref().and_then(|t| models.textures.get_clamped(t, true, &models.data, &mut models.images, models.formats.as_deref()));
        if image.is_none() {
            warn!("{path}: grass texture {texture:?} not loaded");
        }
        let clean = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 };
        let colors: Vec<[f32; 4]> = if md.colors.len() == n {
            md.colors.iter().map(|c| [srgb_to_linear(clean(c[0])), srgb_to_linear(clean(c[1])), srgb_to_linear(clean(c[2])), clean(c[3])]).collect()
        } else {
            vec![[1.0, 1.0, 1.0, 0.0]; n]
        };

        let uvs = md.uv_sets.first().filter(|u| u.len() == n).cloned().unwrap_or_else(|| vec![[0.0, 0.0]; n]);
        let positions: Vec<Vec3> = md.positions.iter().map(|p| to_model.transform_point3(Vec3::from_array(*p))).collect();
        let max_height = positions.iter().fold(0.0f32, |m, p| m.max(p.z)).max(6.0);
        let (foot_radius, low, high) = extent(&positions);
        let indices: Vec<u32> = md.triangles.iter().filter(|t| t.iter().all(|&i| (i as usize) < n)).flatten().copied().collect();
        let mut shape_params = sink.params;
        shape_params.motion.w = max_height;
        shape_params.shape.x = foot_radius.max(4.0);
        let base = grass_base(image, cutoff);
        // [design] A shape too large for the bucket meshes' attribute keeps the merged path.
        let draw = match sink.instanced.as_mut().filter(|_| n <= MAX_INSTANCED_VERTICES) {
            Some((materials, buffers)) => {
                let proto = buffers.add(records_buffer(&proto_records(&positions, &uvs, &colors), PROTO_LABEL));
                let instances = buffers.add(records_buffer(&[[0.0; RECORD_FLOATS]; MIN_RECORDS], INSTANCES_LABEL));
                let material = materials.add(GrassInstancedMaterial {
                    base,
                    extension: GrassInstanced { params: shape_params, burn: sink.burn.clone(), proto, instances: instances.clone() },
                });
                ShapeDraw::Instanced(InstancedShape { material, instances })
            }
            None => ShapeDraw::Merged(sink.merged.add(GrassMaterial { base, extension: GrassSway { params: shape_params, burn: sink.burn.clone() } })),
        };
        shapes.push(GrassShape { positions, max_height, foot_radius, low, high, uvs, colors, indices, draw });
    }
    if shapes.is_empty() {
        return Err("no shapes".into());
    }
    Ok(GrassModel { shapes })
}
