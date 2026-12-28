//! Read host counters once on the first schedule of each frame.
use bevy::prelude::*;
use nvf_diagnostics::frame_parts::{LastFrame, Parts, Reading};
use std::time::Duration;

pub fn plugin(app: &mut App) {
    app.init_resource::<LastFrame>()
        .add_systems(First, read.after(crate::stream_pace::follow));
}

fn read(
    streamer: Option<Res<crate::world::Streamer>>,
    pace: Option<Res<crate::stream_pace::StreamPace>>,
    mut before: Local<Option<Reading>>,
    mut last: ResMut<LastFrame>,
) {
    let now = Reading::now(
        streamer.map_or(0, |s| s.stats.cells_loaded),
        crate::readahead::clock().0,
        crate::profile::process_cpu_secs(),
    );
    if let Some(before) = before.as_ref() {
        last.0 = Parts::finish(
            before,
            &now,
            pace.map_or(Duration::ZERO, |p| p.last_spent()),
        );
    }
    *before = Some(now);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    /// The frame before this one, read in `First`, whatever the frame's work was.
    #[test]
    fn a_long_update_is_the_next_frames_last_frame() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<crate::stream_pace::StreamPace>()
            .add_systems(First, crate::stream_pace::follow)
            .add_plugins(plugin);
        app.add_systems(
            Update,
            |mut slept: Local<bool>, pace: Res<crate::stream_pace::StreamPace>| {
                if !std::mem::replace(&mut *slept, true) {
                    std::thread::sleep(ms(40));
                    pace.spent(ms(30));
                }
            },
        );
        app.update();
        app.update();
        let last = &app.world().resource::<LastFrame>().0;
        assert!(last.ms() >= 40.0, "{}", last.ms());
        assert_eq!(last.streaming, ms(30));
        app.update();
        assert_eq!(
            app.world().resource::<LastFrame>().0.streaming,
            Duration::ZERO
        );
    }
}
