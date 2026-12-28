//! The pipeline-cache spike's check (rt_shadows.rs, aid arm `spike`): a screenshot of the primary
//! window a few seconds after the loading screen goes down with the world view's RT bindings on
//! (none is taken while they are off: a refused device says its reason instead), its pixels counted as the spike's hit
//! colour (green), its miss colour (magenta) or neither, and one line said: PASS where both make
//! up at least [`LEAST_SHARE`] of the picture. Asked again up to [`TRIES`] times while it fails
//! (pipelines still compiling), then FAIL.

use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// Seconds after the screen goes down before the first screenshot, and between tries.
const WAIT_SECS: f32 = 3.0;
const TRIES: u32 = 3;
pub(crate) use nvf_render_rt::rt_shadows::spike::*;

pub fn add(app: &mut App) {
    app.init_resource::<SpikeCheck>().add_systems(Update, check);
}

/// A screenshot on its way, with the frame's sizes and their change count when it was asked for.
type Pending = (Arc<Mutex<Option<Image>>>, (Option<[UVec2; 2]>, u64));

#[derive(Resource, Default)]
struct SpikeCheck {
    /// When the screen was last seen down (the clock starts again on a travel).
    since: Option<Instant>,
    tries: u32,
    /// The screenshot on its way, with the frame's sizes and their changes as they were when it was
    /// asked for.
    shot: Option<Pending>,
    done: bool,
}


fn check(
    mut commands: Commands,
    mut state: ResMut<SpikeCheck>,
    loading: Option<Res<nvf_play::loading::Loading>>,
    bound: Res<super::ViewBound>,
    sizes: Res<super::FrameSizes>,
) {
    if state.done {
        return;
    }
    if loading.as_deref().is_none_or(|l| l.active()) || !bound.0.load(std::sync::atomic::Ordering::Relaxed) {
        state.since = None;
        return;
    }
    if let Some((slot, asked)) = state.shot.clone() {
        let Some(image) = slot.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
        state.shot = None;
        let bgra = matches!(image.texture_descriptor.format, TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb);
        let four = image.texture_descriptor.format.block_copy_size(None) == Some(4);
        let width = image.texture_descriptor.size.width;
        // The frame's main pass and output sizes as the render world prepared them when the
        // picture was asked for (an upscaler's smaller main pass scales the squares up), held
        // against those of now and the picture's own width: a change between, and it is asked
        // for again, not judged.
        let now = *sizes.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(frame) = paired_sizes(asked, now, width) else {
            info!("rt shadows: spike: the frame's size changed while the picture was taken; taken again");
            state.since = Some(Instant::now());
            return;
        };
        let square = square_in_picture(width, frame);
        let counts = match (&image.data, four) {
            (Some(bytes), true) => classify(bytes, width, bgra, square),
            _ => Counts::default(),
        };
        state.tries += 1;
        let Counts { hit, miss, wrong, all } = counts;
        if passes(counts) || state.tries >= TRIES {
            state.done = true;
            let verdict = if passes(counts) { "PASS" } else { "FAIL" };
            info!(
                "rt shadows: spike: {hit} hit pixels (green) and {miss} miss pixels (magenta) in their squares, {wrong} in the other's, of {all} judged ({:?}, squares of {square:.1} px, try {} of {TRIES}): {verdict}",
                image.texture_descriptor.format, state.tries
            );
        }
        state.since = Some(Instant::now());
        return;
    }
    let since = *state.since.get_or_insert_with(Instant::now);
    if since.elapsed().as_secs_f32() < WAIT_SECS {
        return;
    }
    let slot = Arc::new(Mutex::new(None));
    let put = slot.clone();
    commands.spawn(Screenshot::primary_window()).observe(move |ev: On<ScreenshotCaptured>| {
        *put.lock().unwrap_or_else(PoisonError::into_inner) = Some(ev.image.clone());
    });
    let asked = *sizes.0.lock().unwrap_or_else(PoisonError::into_inner);
    state.shot = Some((slot, asked));
}
