//! Upscaler glue in `nvforever`: Pip-Boy native overlay and corner-message notice.
//! Core upscaler selection, prep, scale, and SGSR2 live in `nvf_render::upscaler` (#9331).

use bevy::prelude::*;

pub(crate) mod pipboy_native;
pub use nvf_render::upscaler::*;

/// Puts [`missing_files_notice`] in the corner messages once, at the first frame with an
/// upscaler status (after [`follow_request`]); the corner shows it once play begins, as the
/// HDR line at the start (`hdr::announce`). The choice is the row's, not one lowered by the
/// thermal policy or the governor.
pub fn announce_missing_files(mut done: Local<bool>, graphics: Res<crate::graphics::Graphics>, status: Option<Res<UpscalerStatus>>, messages: Option<ResMut<nvf_play::corner_messages::CornerMessages>>) {
    if *done {
        return;
    }
    let Some(status) = status else { return };
    *done = true;
    let Some(text) = missing_files_notice(graphics.upscaler, &status) else { return };
    info!("upscaler: notice shown: {text}");
    if let Some(mut m) = messages {
        m.push(nvf_play::script_events::Note { text: text.to_string(), seconds: Some(10.0), ..Default::default() });
    }
}
