//! Sunlit caustics on submerged receivers [design, #2674].
//! One depth-based pass, only while submerged outdoors with Water effects enabled.
//! A 25-bit mask bounds the loaded cell-water planes; placed water is not included.
//! Receivers beyond this 5x5 ring are omitted. Opaque depth cannot provide shadowing or
//! material identity: this is a restrained scene-color gain. Camera fog attenuates
//! only that added gain; the scene is not fogged a second time.
//!
//! Where in the frame [design]: without a temporal upscaler, after tonemapping and
//! before the game's TAA, which smooths the pattern with the rest of the picture
//! ([`caustics_pass`]). While FSR or DLSS upscales, at its render size on the HDR picture
//! before the upscaler instead ([`caustics_before_upscaler`]), the way the ambient
//! occlusion's picture placement does it (ssao.rs `ao_before_fsr`): the upscaler then
//! accumulates the gain with the scene it lights, and the pass costs the render size's
//! pixels, not the display's. After the upscaler the gain would be drawn unsmoothed every
//! frame, from a depth that was drawn jittered at the render size and expanded by nearest
//! texels (upscaler/prep.rs). `NVF_CAUSTICS_BEFORE_UPSCALER=0` keeps the post placement
//! under an upscaler too, for comparisons.
//!
//! Jitter [design]: under TAA, FSR, DLSS or SGSR2 the depth this pass reads was drawn with
//! the view's jittered projection, so a texel shows the point the unjittered projection puts
//! a sub-pixel away. The uniform carries that shift ([`follow_jitter`], in the render world,
//! where the upscalers set this frame's offset) and the shader adds it back before
//! unprojecting, so the receivers, and the pattern on them, stay put from frame to frame.

use bevy::camera::MainPassResolutionOverride;
use bevy::core_pipeline::FullscreenShader;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::TemporalJitter;
use bevy::render::render_resource::binding_types::{sampler, texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer};
use bevy::render::render_resource::*;
use bevy::render::renderer::RenderDevice;
use bevy::render::view::ExtractedView;
use nvf_shader_types::UnderwaterCaustics;

/// The NDC shift the view's [`TemporalJitter`] gives what it draws (the vendored bevy_render:
/// camera.rs `TemporalJitter::jitter_projection`, applied by view/mod.rs
/// `prepare_view_uniforms` to the unjittered `clip_from_view` with the main pass viewport's
/// size, the render size under an upscaler). The jitter adds `shift` to the projection's
/// z column; a perspective clip w is the view's -z, so a point the unjittered projection puts
/// at `ndc` is drawn at `ndc - shift`, and the depth texel at `ndc` shows the point the
/// unjittered projection puts at `ndc + shift`. Taken from Bevy's own function, so its sign
/// and units (`offset * (2, -2) / main pass size`) follow the vendored code.
pub fn jitter_ndc(jitter: &TemporalJitter, clip_from_view: Mat4, main_pass_size: Vec2) -> Vec2 {
    let mut jittered = clip_from_view;
    jitter.jitter_projection(&mut jittered, main_pass_size.max(Vec2::ONE));
    (jittered.z_axis - clip_from_view.z_axis).truncate().truncate()
}

/// This frame's jitter shift into the uniform, before it is written (`UniformComponentPlugin`,
/// in `PrepareResources`; this system writes the component it reads, so the weakly chained
/// sets keep the order). In the render world because the upscalers set the offset there
/// (upscaler/prep.rs `prepare`, in `PrepareViews`, for FSR, DLSS and SGSR2 alike); the
/// game's TAA sets it in the main world (taa.rs `follow_camera`) and the camera extraction
/// copies it. The same shift serves both placements: before the upscaler on the depth as
/// drawn, and after tonemapping on that depth or on its nearest-texel expansion to the
/// display size (an NDC shift does not depend on the texel size it is read at).
pub fn follow_jitter(mut views: Query<(&mut UnderwaterCaustics, &ExtractedView, Option<&TemporalJitter>, Option<&MainPassResolutionOverride>)>) {
    for (mut caustics, view, jitter, resolution) in &mut views {
        let shift = jitter.map_or(Vec2::ZERO, |jitter| jitter_ndc(jitter, view.clip_from_view, view.main_pass_viewport(resolution).zw().as_vec2()));
        caustics.jitter = shift.extend(0.0).extend(0.0);
    }
}

/// Match the near-cell renderer (`world::spawn_water`), including No LOD Water
/// cells: that flag affects distant water only. This reads index metadata, not LAND.
pub fn cell_water_height(cell: &fnv_world::Cell, default_height: Option<f32>, default_type: Option<u32>) -> Option<f32> {
    cell.water_type.or(default_type)?;
    cell.water_surface(default_height)
}

/// Row-major lookup shared with the shader: floor game coordinates / CELL_SIZE
/// before subtracting the minimum cell, so negative coordinates keep their cells.
pub fn wet_index(cell: (i32, i32), origin: (i32, i32)) -> Option<usize> {
    let x = cell.0 - origin.0;
    let y = cell.1 - origin.1;
    ((0..5).contains(&x) && (0..5).contains(&y)).then_some((y * 5 + x) as usize)
}

/// Whether the gain goes into the HDR picture before a temporal upscaler while one upscales
/// ([`caustics_before_upscaler`]); `NVF_CAUSTICS_BEFORE_UPSCALER=0` keeps it after
/// tonemapping at the display size, as builds before this change did, for comparisons. Read once.
pub static BEFORE_UPSCALER: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| !std::env::var("NVF_CAUSTICS_BEFORE_UPSCALER").is_ok_and(|v| v.trim() == "0"));

#[derive(Resource)]
pub struct Pipelines {
    pub layouts: [BindGroupLayoutDescriptor; 2],
    /// Before the upscaler: the single-sampled depth and the uniform (no picture read).
    pub multiply_layout: BindGroupLayoutDescriptor,
    base: RenderPipelineDescriptor,
    pub sampler: Sampler,
    /// By the picture's format, multisampling, and whether it is the before-upscaler variant.
    pub variants: HashMap<(TextureFormat, bool, bool), CachedRenderPipelineId>,
}
#[derive(Component)]
pub struct CausticsView {
    pub pipeline: CachedRenderPipelineId,
    pub format: TextureFormat,
    pub multi: bool,
    /// The variant that multiplies the gain into the HDR picture before the upscaler, while
    /// one upscales this view ([`caustics_before_upscaler`]).
    pub before_upscaler: Option<CachedRenderPipelineId>,
}

pub fn init(mut commands: Commands, device: Res<RenderDevice>, assets: Res<AssetServer>, fullscreen: Res<FullscreenShader>) {
    let layout = |multi| {
        BindGroupLayoutDescriptor::new(
            "underwater_caustics_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    if multi { texture_depth_2d_multisampled() } else { texture_depth_2d() },
                    uniform_buffer::<UnderwaterCaustics>(true),
                    texture_2d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                ),
            ),
        )
    };
    let multiply_layout = BindGroupLayoutDescriptor::new(
        "underwater_caustics_multiply_layout",
        &BindGroupLayoutEntries::sequential(ShaderStages::FRAGMENT, (texture_depth_2d(), uniform_buffer::<UnderwaterCaustics>(true))),
    );
    commands.insert_resource(Pipelines {
        layouts: [layout(false), layout(true)],
        multiply_layout,
        base: RenderPipelineDescriptor {
            label: Some("underwater_caustics_pipeline".into()),
            vertex: fullscreen.to_vertex_state(),
            fragment: Some(FragmentState {
                shader: assets.load("embedded://nvforever/underwater_caustics.wesl"),
                entry_point: Some("fragment".into()),
                ..default()
            }),
            ..default()
        },
        sampler: device.create_sampler(&SamplerDescriptor { mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, ..default() }),
        variants: HashMap::default(),
    });
}
/// The pipeline of a variant, queued the first time it is asked for.
pub fn variant(pipelines: &mut Pipelines, cache: &PipelineCache, format: TextureFormat, multi: bool, before_upscaler: bool) -> CachedRenderPipelineId {
    let key = (format, multi, before_upscaler);
    if let Some(id) = pipelines.variants.get(&key) {
        return *id;
    }
    let mut descriptor = pipelines.base.clone();
    descriptor.layout = vec![if before_upscaler { pipelines.multiply_layout.clone() } else { pipelines.layouts[multi as usize].clone() }];
    if let Some(fragment) = descriptor.fragment.as_mut() {
        // Before the upscaler the shader returns the factor and the blend multiplies the
        // picture by it; the picture's alpha is kept.
        let blend = before_upscaler.then_some(BlendState {
            color: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::Src, operation: BlendOperation::Add },
            alpha: BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::One, operation: BlendOperation::Add },
        });
        fragment.targets = vec![Some(ColorTargetState { format, blend, write_mask: ColorWrites::ALL })];
        if multi {
            fragment.shader_defs.push("MULTISAMPLED".into());
        }
        if before_upscaler {
            fragment.shader_defs.push("BEFORE_UPSCALER".into());
            fragment.entry_point = Some("multiply".into());
        }
    }
    let id = cache.queue_render_pipeline(descriptor);
    pipelines.variants.insert(key, id);
    id
}
