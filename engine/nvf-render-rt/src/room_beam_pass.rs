//! Draw room beam optical depth, then compose it into the main HDR camera [design, #4698].

use bevy::render::extract_component::ExtractComponent;
use std::ops::Range;

use bevy::camera::MainPassResolutionOverride;
use bevy::core_pipeline::core_3d::{prepare_prepass_textures, Transparent3d};
use bevy::core_pipeline::prepass::ViewPrepassTextures;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::TemporalJitter;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::render_phase::ViewSortedRenderPhases;
use bevy::render::sync_world::MainEntity;
use bevy::render::render_resource::binding_types::{storage_buffer_read_only, texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BlendComponent, BlendFactor, BlendOperation, BlendState, CachedPipelineState,
    CachedRenderPipelineId, ColorTargetState, ColorWrites, Extent3d, Face, FragmentState, PipelineCache, PrimitiveState, RenderPassColorAttachment,
    RenderPassDescriptor, RenderPipelineDescriptor, ShaderStages, ShaderType, StorageBuffer, TextureDescriptor, TextureDimension, TextureFormat,
    TextureSampleType, TextureUsages, UniformBuffer, VertexState,
};
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{ExtractedView, RetainedViewEntity, ViewTarget};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::shader::ShaderCacheError;

/// One beam on the GPU (room_beam.wesl `Beam`), in Bevy world space.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub struct GpuBeam {
    /// xyz: the middle of the bright end; w: the length.
    pub a: Vec4,
    /// xyz: the section's first axis (unit); w: its half width.
    pub u: Vec4,
    /// xyz: the second axis (unit, u x v = axis); w: its half width.
    pub v: Vec4,
    /// xyz: the axis (unit, from the window into the room); w: 1 / the geometric mean of the
    /// section's full widths.
    pub axis: Vec4,
    /// xy: how the end planes lean (distance along the axis per unit of u and v); z: the start
    /// fade, a share of the length (`START_FADE`); w unused.
    pub lean: Vec4,
    /// rgb: the colour (display values) with the ambient hue mixed in; w unused.
    pub colour: Vec4,
}

/// The frame's beams on the main camera (extracted to its view; empty: both passes skip).
#[derive(Component, ExtractComponent, Clone, Debug, Default)]
#[extract_app(bevy::render::RenderApp)]
pub struct RoomBeamCamera {
    pub beams: Vec<GpuBeam>,
    /// Peak display addition, phase asymmetry, phase cap, and near fade in world units.
    pub tune: Vec4,
    pub physical: bool,
    /// Each card owns a contiguous range of shafts in `beams`.
    pub cards: Vec<(Entity, Range<usize>)>,
}


const ACCUMULATE: &str = "embedded://nvforever/room_beam.wesl";
const COMPOSE: &str = "embedded://nvforever/room_beam_compose.wesl";
/// The sums' format.
const SUM_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// Vertices a beam: the prism's 12 triangles.
const BEAM_VERTICES: u32 = 36;

/// room_beam.wesl's and room_beam_compose.wesl's `BeamView`, field for field.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub struct BeamViewUniform {
    /// Bevy world to clip for this frame's depth projection.
    pub clip_from_world: Mat4,
    /// The camera's world-from-view transform (unjittered).
    pub world_from_view: Mat4,
    /// x, y: the projection's x and y scale; z: its near plane; w: the beams this frame.
    pub proj: Vec4,
    /// The main pass's viewport: origin and size in pixels.
    pub viewport: Vec4,
    /// x: PEAK (times the switch); y: G; z: PHASECAP; w: NEAR.
    pub tune: Vec4,
    /// x: physical lighting composes in linear light; yz: projection's jitter offset.
    pub flags: Vec4,
}

/// The uniform for a view: Bevy's reverse infinite perspective (`ExtractedView::clip_from_view`,
/// including temporal jitter); `None` when the projection is not one (the shaders take its rays and depth).
pub fn beam_view_uniform(world_from_view: Mat4, clip_from_view: Mat4, origin: UVec2, render: UVec2, cam: &RoomBeamCamera) -> Option<BeamViewUniform> {
    let p = clip_from_view;
    if !p.is_finite() || p.z_axis.w != -1.0 || p.w_axis.w != 0.0 || p.z_axis.z != 0.0 || p.x_axis.x <= 0.0 || p.y_axis.y <= 0.0 || p.w_axis.z <= 0.0 {
        return None;
    }
    Some(BeamViewUniform {
        clip_from_world: p * world_from_view.inverse(),
        world_from_view,
        proj: Vec4::new(p.x_axis.x, p.y_axis.y, p.w_axis.z, cam.beams.len() as f32),
        viewport: Vec4::new(origin.x as f32, origin.y as f32, render.x.max(1) as f32, render.y.max(1) as f32),
        tune: cam.tune,
        flags: Vec4::new(u32::from(cam.physical) as f32, p.z_axis.x, p.z_axis.y, 0.0),
    })
}

/// The layouts (pass 1 with a single-sampled and a multisampled depth; pass 2) and the
/// pipelines asked for so far.
#[derive(Resource)]
pub(crate) struct BeamPipelines {
    accumulate_layouts: [BindGroupLayoutDescriptor; 2],
    compose_layout: BindGroupLayoutDescriptor,
    accumulate: HashMap<bool, CachedRenderPipelineId>,
    compose: HashMap<TextureFormat, CachedRenderPipelineId>,
    /// A pipeline's failure was logged.
    told: bool,
    /// The first draw was logged.
    told_drawn: bool,
}

impl Default for BeamPipelines {
    fn default() -> Self {
        let accumulate_layout = |multisampled: bool| {
            let depth = if multisampled { texture_depth_2d_multisampled() } else { texture_depth_2d() };
            BindGroupLayoutDescriptor::new(
                if multisampled { "room_beam_layout_multisampled" } else { "room_beam_layout" },
                &BindGroupLayoutEntries::sequential(
                    ShaderStages::VERTEX_FRAGMENT,
                    (uniform_buffer::<BeamViewUniform>(false), storage_buffer_read_only::<Vec<GpuBeam>>(false), depth),
                ),
            )
        };
        let compose_layout = BindGroupLayoutDescriptor::new(
            "room_beam_compose_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (texture_2d(TextureSampleType::Float { filterable: false }), texture_2d(TextureSampleType::Float { filterable: false }), uniform_buffer::<BeamViewUniform>(false)),
            ),
        );
        BeamPipelines { accumulate_layouts: [accumulate_layout(false), accumulate_layout(true)], compose_layout, accumulate: HashMap::default(), compose: HashMap::default(), told: false, told_drawn: false }
    }
}

/// The additive blend of pass 1 (colour and alpha summed).
fn additive() -> BlendState {
    let sum = BlendComponent { src_factor: BlendFactor::One, dst_factor: BlendFactor::One, operation: BlendOperation::Add };
    BlendState { color: sum, alpha: sum }
}

impl BeamPipelines {
    fn accumulate(&mut self, cache: &PipelineCache, assets: &AssetServer, multisampled: bool) -> CachedRenderPipelineId {
        let layout = self.accumulate_layouts[multisampled as usize].clone();
        *self.accumulate.entry(multisampled).or_insert_with(|| {
            let shader = assets.load(ACCUMULATE);
            let shader_defs: Vec<_> = if multisampled { vec!["MULTISAMPLED".into()] } else { Vec::new() };
            cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("room_beam_pipeline".into()),
                layout: vec![layout],
                vertex: VertexState { shader: shader.clone(), shader_defs: shader_defs.clone(), entry_point: Some("beam_vertex".into()), ..default() },
                primitive: PrimitiveState { cull_mode: Some(Face::Front), ..default() },
                fragment: Some(FragmentState {
                    shader,
                    shader_defs,
                    entry_point: Some("beam_fragment".into()),
                    targets: vec![Some(ColorTargetState { format: SUM_FORMAT, blend: Some(additive()), write_mask: ColorWrites::ALL })],
                    ..default()
                }),
                ..default()
            })
        })
    }

    fn compose(&mut self, cache: &PipelineCache, assets: &AssetServer, fullscreen: &FullscreenShader, format: TextureFormat) -> CachedRenderPipelineId {
        let layout = self.compose_layout.clone();
        *self.compose.entry(format).or_insert_with(|| {
            cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("room_beam_compose_pipeline".into()),
                layout: vec![layout],
                vertex: fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader: assets.load(COMPOSE),
                    entry_point: Some("beam_compose".into()),
                    targets: vec![Some(ColorTargetState { format, blend: None, write_mask: ColorWrites::ALL })],
                    ..default()
                }),
                ..default()
            })
        })
    }
}

/// The frame's buffers (one main view).
#[derive(Resource, Default)]
pub(crate) struct BeamBuffers {
    uniform: UniformBuffer<BeamViewUniform>,
    beams: StorageBuffer<Vec<GpuBeam>>,
}

/// A view with beams this frame: its pipelines, the sums' target, the beam count.
#[derive(Component)]
pub(crate) struct RoomBeamGpu {
    accumulate: CachedRenderPipelineId,
    compose: CachedRenderPipelineId,
    multisampled: bool,
    format: TextureFormat,
    sum: CachedTexture,
    count: u32,
    replaced: usize,
}

/// Retained transparent items are put back after drawing so the material queue
/// continues to own them. Only the main view's phase is edited.
#[derive(Resource, Default)]
struct RemovedCards(Vec<(RetainedViewEntity, Transparent3d)>);

fn restore_cards(mut removed: ResMut<RemovedCards>, mut phases: ResMut<ViewSortedRenderPhases<Transparent3d>>) {
    for (view, item) in removed.0.drain(..) {
        if let Some(phase) = phases.get_mut(&view) {
            phase.add_retained(item);
        }
    }
}

/// Register the passes. Render pipelines and buffers are prepared on demand.
pub fn build<M>(app: &mut App, compose: impl bevy::ecs::schedule::IntoSystemSet<M>) {
    embed!(app, "room_beam.wesl");
    embed!(app, "room_beam_compose.wesl");
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
    render_app
        .init_resource::<BeamPipelines>()
        .init_resource::<BeamBuffers>()
        .init_resource::<RemovedCards>()
        .add_systems(Render, prepare.in_set(RenderSystems::PrepareResources).after(prepare_prepass_textures))
        .add_systems(Render, restore_cards.in_set(RenderSystems::Cleanup))
        .add_systems(
            Core3d,
            room_beam_pass.after(Core3dSystems::MainPass).after(compose).before(Core3dSystems::EarlyPostProcess),
        );
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare(
    mut commands: Commands,
    (cache, assets, fullscreen): (Res<PipelineCache>, Res<AssetServer>, Res<FullscreenShader>),
    mut pipelines: ResMut<BeamPipelines>,
    mut buffers: ResMut<BeamBuffers>,
    mut textures: ResMut<TextureCache>,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    views: Query<(
        Entity, &ExtractedView, &ViewTarget, &Msaa, &RoomBeamCamera,
        Option<&MainPassResolutionOverride>, Option<&TemporalJitter>, Option<&ViewPrepassTextures>, Has<RoomBeamGpu>,
    )>,
    mut phases: ResMut<ViewSortedRenderPhases<Transparent3d>>,
    mut removed: ResMut<RemovedCards>,
    stale: Query<Entity, (With<RoomBeamGpu>, Without<RoomBeamCamera>)>,
) {
    for entity in &stale {
        commands.entity(entity).remove::<RoomBeamGpu>();
    }
    let mut active = false;
    for (entity, view, target, msaa, cam, resolution, jitter, prepass, has) in &views {
        if has {
            commands.entity(entity).remove::<RoomBeamGpu>();
        }
        let viewport = view.main_pass_viewport(resolution);
        let mut projection = view.clip_from_view;
        if let Some(jitter) = jitter {
            jitter.jitter_projection(&mut projection, viewport.zw().as_vec2());
        }
        let Some(mut uniform) = beam_view_uniform(view.world_from_view.to_matrix(), projection, viewport.xy(), viewport.zw(), cam)
            .filter(|_| !cam.beams.is_empty() && target.main_texture_format() == TextureFormat::Rgba16Float) else { continue };
        let multisampled = msaa.samples() > 1;
        // Every check `room_beam_pass` makes before it draws is made here, before the cards
        // leave the transparent phase: a frame whose cards were taken out and whose pass then
        // returned would draw neither cards nor shafts [design: jojokengly's review of #8803].
        // The depth the pass binds (a stencil-only prepass has none to read):
        if prepass.and_then(depth_multisampled) != Some(multisampled)
            || prepass.and_then(|p| p.depth_only_view()).is_none()
        {
            continue;
        }
        let format = target.main_texture_format();
        let accumulate = pipelines.accumulate(&cache, &assets, multisampled);
        let compose = pipelines.compose(&cache, &assets, &fullscreen, format);
        if ready(&cache, accumulate, &mut pipelines.told).is_none()
            || ready(&cache, compose, &mut pipelines.told).is_none()
        {
            continue;
        }
        let Some(phase) = phases.get_mut(&view.retained_view_entity) else { continue };
        let start = removed.0.len();
        let mut beams = Vec::with_capacity(cam.beams.len());
        for &(card, ref shafts) in &cam.cards {
            let key = (Entity::PLACEHOLDER, MainEntity::from(card));
            if let Some(item) = phase.items.shift_remove(&key) {
                removed.0.push((view.retained_view_entity, item));
                beams.extend_from_slice(&cam.beams[shafts.clone()]);
            }
        }
        if beams.is_empty() {
            continue;
        }
        let count = beams.len() as u32;
        uniform.proj.w = count as f32;
        active = true;
        buffers.uniform.set(uniform);
        buffers.uniform.write_buffer(&device, &queue);
        buffers.beams.set(beams);
        buffers.beams.write_buffer(&device, &queue);
        let size = target.main_texture().size();
        let sum = textures.get(
            &device,
            TextureDescriptor {
                label: Some("room_beam_sum"),
                size: Extent3d { width: size.width, height: size.height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: SUM_FORMAT,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        );
        commands.entity(entity).insert(RoomBeamGpu {
            accumulate, compose, multisampled, format, sum, count,
            replaced: removed.0.len() - start,
        });
    }
    if !active && buffers.uniform.binding().is_some() {
        *buffers = default();
    }
}

/// A pipeline ready, or `None` (still compiling, or failed: said once).
fn ready<'a>(cache: &'a PipelineCache, id: CachedRenderPipelineId, told: &mut bool) -> Option<&'a bevy::render::render_resource::RenderPipeline> {
    match cache.get_render_pipeline_state(id) {
        CachedPipelineState::Ok(_) => cache.get_render_pipeline(id),
        CachedPipelineState::Err(ShaderCacheError::ShaderNotLoaded(_) | ShaderCacheError::ShaderImportNotYetAvailable) => None,
        CachedPipelineState::Err(e) => {
            if !*told {
                *told = true;
                error!("room beam: a pipeline failed: {e}");
            }
            None
        }
        _ => None,
    }
}

/// Both passes on a view with beams: checked ready first, then the sums drawn, then the
/// target flipped and every pixel composed.
#[allow(clippy::type_complexity)]
fn room_beam_pass(
    view: ViewQuery<(&ViewTarget, &RoomBeamGpu, Option<&ViewPrepassTextures>)>,
    mut pipelines: ResMut<BeamPipelines>,
    buffers: Res<BeamBuffers>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    mut ctx: RenderContext,
) {
    let (target, gpu, prepass) = view.into_inner();
    // `prepare` took this view's cards out only after the same checks passed on this frame's
    // prepass, target and pipelines (`RoomBeamGpu` is inserted only then), so these returns
    // are guards, not a way to lose both cards and shafts.
    let Some(prepass) = prepass else { return };
    let Some(depth) = prepass.depth_only_view() else { return };
    if depth_multisampled(prepass) != Some(gpu.multisampled) || !format_matches(target, gpu.format) {
        return;
    }
    let accumulate = ready(&cache, gpu.accumulate, &mut pipelines.told);
    let compose = ready(&cache, gpu.compose, &mut pipelines.told);
    let (Some(accumulate), Some(compose), Some(uniform), Some(beams)) = (accumulate, compose, buffers.uniform.binding(), buffers.beams.binding()) else { return };
    let viewport = buffers.uniform.get().viewport;
    let accumulate_layout = cache.get_bind_group_layout(&pipelines.accumulate_layouts[gpu.multisampled as usize]);
    let group = device.create_bind_group("room_beam_bind_group", &accumulate_layout, &BindGroupEntries::sequential((uniform.clone(), beams, depth)));
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "nvf_room_beam");
    {
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("room_beam_pass"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &gpu.sum.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(viewport.x, viewport.y, viewport.z, viewport.w, 0.0, 1.0);
        pass.set_pipeline(accumulate);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..BEAM_VERTICES, 0..gpu.count);
    }
    span.end(ctx.command_encoder());
    let span = diagnostics.time_span(ctx.command_encoder(), "nvf_room_beam_compose");
    let post = target.post_process_write();
    let compose_layout = cache.get_bind_group_layout(&pipelines.compose_layout);
    let group = device.create_bind_group("room_beam_compose_bind_group", &compose_layout, &BindGroupEntries::sequential((post.source, &gpu.sum.default_view, uniform)));
    {
        let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
            label: Some("room_beam_compose_pass"),
            color_attachments: &[Some(RenderPassColorAttachment { view: post.destination, depth_slice: None, resolve_target: None, ops: wgpu::Operations::default() })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(compose);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
    span.end(ctx.command_encoder());
    if !pipelines.told_drawn {
        pipelines.told_drawn = true;
        info!("room beam: both passes drawn ({} shafts replacing {} ray cards)", gpu.count, gpu.replaced);
    }
}

pub fn format_matches(target: &ViewTarget, format: TextureFormat) -> bool {
    target.main_texture_format() == format
}

/// Whether the view's depth prepass texture is multisampled this frame. Read from the
/// texture itself: in the frame the multisampling changes (temporal anti-aliasing switched
/// on or off, `graphics.rs`) the view's `Msaa` and its prepass texture may disagree, and a
/// pass bound to the other kind of texture is a validation error that ends the run.
pub fn depth_multisampled(prepass: &ViewPrepassTextures) -> Option<bool> {
    prepass.depth.as_ref().map(|d| d.texture.texture.sample_count() > 1)
}
