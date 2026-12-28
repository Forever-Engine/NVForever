//! Thin glue plugin bridging `nvforever` (game/play resources & host hooks) into
//! `nvf-render` without giving `nvf-render` any dependency on `nvf-play` or `nvforever`
//! (#9331).

use bevy::prelude::*;
use bevy::render::renderer::RenderDevice;
use nvf_render::seams::{
    register_host_hooks, RenderHostHooks, RenderPipBoyNative, RenderRtgiActive,
    RenderScreenModifiers, RenderSet, RenderThermalRuntime,
};
use nvf_render::sun_visibility::{material_counts, most_textures, StageCounts};
use nvf_render::world::RenderWorldView;

/// Register host callbacks once at startup (before `dlss::DlssInitPlugin` / `dlss::render_plugin`).
pub fn install_host_hooks() {
    register_host_hooks(RenderHostHooks {
        dlss_download_offered: crate::settings::dlss_download_offered,
        chosen_gpu: || crate::gpu_choice::chosen().map(|g| (g.name.clone(), g.vendor, g.device)),
        adapter_choice: crate::gpu_choice::adapter_choice,
        memory_hints_at_start: crate::memory_budget::hints_at_start,
        set_shadows: crate::sky::set_shadows,
        world_material_counts: nvforever_world_material_counts,
    });
}

fn nvforever_world_material_counts(device: &RenderDevice) -> (StageCounts, bool) {
    let terrain = material_counts::<crate::terrain::TerrainMaterial>(device);
    let (nif, nif_bindless) = material_counts::<nvf_assets::nif_material::NifMaterial>(device);
    let others = [
        nif,
        material_counts::<nvf_assets::nif_surface_blend::NifBlendMaterial>(device).0,
        material_counts::<StandardMaterial>(device).0,
        material_counts::<crate::sky::SkyMaterial>(device).0,
        material_counts::<crate::grass::GrassMaterial>(device).0,
        material_counts::<crate::grass::GrassInstancedMaterial>(device).0,
        material_counts::<crate::tree::LeafMaterial>(device).0,
        material_counts::<crate::tree::BarkMaterial>(device).0,
        material_counts::<crate::tree::BillboardMaterial>(device).0,
        material_counts::<crate::water::WaterMaterial>(device).0,
        material_counts::<crate::volumetric_clouds::CloudVolumeMaterial>(device).0,
        material_counts::<crate::distant_lights::GlowMaterial>(device).0,
    ];
    let most = |of: fn(StageCounts) -> u32| most_textures((of(terrain.0), terrain.1), &others.map(of));
    (
        StageCounts {
            textures: most(|c| c.textures),
            samplers: most(|c| c.samplers),
            uniforms: most(|c| c.uniforms),
        },
        terrain.1 && nif_bindless,
    )
}

pub struct RenderBridgePlugin;

impl Plugin for RenderBridgePlugin {
    fn build(&self, app: &mut App) {
        install_host_hooks();
        app.init_resource::<nvf_base::RenderStudioState>()
            .init_resource::<RenderWorldView>()
            .init_resource::<RenderScreenModifiers>()
            .init_resource::<RenderRtgiActive>()
            .init_resource::<RenderPipBoyNative>()
            .init_resource::<RenderThermalRuntime>()
            .add_plugins(crate::menu_pace::MenuPacePlugin)
            .add_systems(
                First,
                (
                    sync_studio_state,
                    sync_world_view,
                    sync_screen_modifiers,
                    sync_rtgi_active,
                    sync_pipboy_native,
                ),
            )
            .add_systems(
                PostUpdate,
                (
                    sync_studio_state,
                    sync_world_view,
                    sync_screen_modifiers,
                    sync_rtgi_active,
                    sync_pipboy_native,
                )
                    .before(RenderSet::UpdateSky),
            );
    }
}

fn sync_studio_state(
    creator: Option<Res<nvf_play::creator::CreatorMenu>>,
    mut out: ResMut<nvf_base::RenderStudioState>,
) {
    let in_studio = creator.as_deref().is_some_and(nvf_play::creator::CreatorMenu::in_studio);
    if out.0 != in_studio {
        out.0 = in_studio;
    }
}

fn sync_world_view(
    streamer: Option<Res<crate::world::Streamer>>,
    mut out: ResMut<RenderWorldView>,
) {
    let Some(s) = streamer else { return };
    if out.interior != s.interior {
        out.interior = s.interior;
    }
    if out.settled != s.settled {
        out.settled = s.settled;
    }
    if out.radius != s.radius {
        out.radius = s.radius;
    }
    if out.arrival != s.arrival {
        out.arrival = s.arrival;
    }
    if out.loaded.len() != s.loaded.len() || !s.loaded.keys().all(|k| out.loaded.contains(k)) {
        out.loaded.clear();
        out.loaded.extend(s.loaded.keys().copied());
    }
}

fn sync_screen_modifiers(
    screen: Option<Res<crate::imagespace::ScreenModifiers>>,
    mut out: ResMut<RenderScreenModifiers>,
) {
    let next = screen.as_deref().and_then(|s| s.hdr_pair());
    if out.hdr_active != next {
        out.hdr_active = next;
    }
}

fn sync_rtgi_active(
    rtgi: Option<Res<crate::rtgi_volume::RtgiRequest>>,
    mut out: ResMut<RenderRtgiActive>,
) {
    let active = crate::rtgi_volume::is_active(rtgi.as_deref());
    if out.0 != active {
        out.0 = active;
    }
}

fn sync_pipboy_native(
    pipboy: Option<Res<nvf_play::pipboy::PipBoy>>,
    pipboy_screen: Option<Res<nvf_play::pipboy::PipBoyScreen>>,
    native_row: Option<Res<crate::upscaler::pipboy_native::PipBoyNativeRes>>,
    mut out: ResMut<RenderPipBoyNative>,
) {
    let native = crate::upscaler::pipboy_native::wanted(
        native_row.as_deref().is_some_and(|r| r.on),
        pipboy.as_deref(),
        pipboy_screen.as_deref(),
    );
    crate::upscaler::pipboy_native::say(native);
    let screen_mark = pipboy_screen.as_deref().is_some_and(|s| s.on_model);
    if out.native != native || out.screen_mark != screen_mark {
        out.native = native;
        out.screen_mark = screen_mark;
    }
}

pub(crate) fn sync_thermal_runtime(
    thermal: Option<Res<crate::mobile_performance::ThermalRuntime>>,
    graphics: Option<Res<crate::graphics::Graphics>>,
    mut out: ResMut<RenderThermalRuntime>,
) {
    let cap = thermal.as_deref().map_or(0, |t| t.cap(0));
    // The render system checks support against the current session before applying this
    // request. The previous frame's status may be absent or describe a different backend.
    let forced_upscaler = thermal.as_deref().zip(graphics.as_deref()).and_then(|(t, g)| {
        let req = t.render_request(g.upscaler, true);
        (req != g.upscaler).then_some(req)
    });
    if out.cap != cap || out.forced_upscaler != forced_upscaler {
        out.cap = cap;
        out.forced_upscaler = forced_upscaler;
    }
}
