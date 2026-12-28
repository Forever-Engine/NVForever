//! Wire the surface passes to the game camera and render schedule.
use bevy::prelude::*;
pub(crate) mod reflect;

pub(crate) struct SurfaceBufferPlugin;

impl Plugin for SurfaceBufferPlugin {
    fn build(&self, app: &mut App) {
        nvf_render_rt::surface_buffer::build::<crate::fly::FlyCam, crate::taa::TemporalAa, crate::upscaler::prep::PreparedUpscale, _, _, _>(
            app,
            crate::dev_aids::var,
            reflect::place_panel,
            nvf_play::save::SaveShotSystems,
            crate::sss::screen::ScreenSssPass,
            crate::fsr::capture_opaque,
            crate::hdr::hdr_expand,
        );
    }
}
