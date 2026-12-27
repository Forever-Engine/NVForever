//! The state every part of the game reads, below `nvf-play` (#9334): the play state and
//! the order of its system sets, where the player is, the simulation as a resource, the
//! pause clock, the Pip-Boy's labels.
//!
//! `nvf-play` shows each of these under the name it had there. What lives here must not
//! need `nvf-play`, and this crate must not depend on `fnv-codemod` (wasmtime): a crate
//! that needs only this state then builds beside `nvf-play`, not after it (#9331).
//! `tests/below.rs` holds that.

use bevy::prelude::*;

// Keep one tracing callsite per source location. A shared event! in the sink
// would lose module filters, file/line metadata and per-callsite interest.
use bevy::log::tracing::{self, Callsite as _, Level as LogLevel, Metadata as LogMetadata, callsite::DefaultCallsite};

#[doc(hidden)]
pub const fn log_metadata(
    site: &'static DefaultCallsite,
    name: &'static str,
    target: &'static str,
    level: LogLevel,
    file: &'static str,
    line: u32,
) -> LogMetadata<'static> {
    let fields = tracing::field::FieldSet::new(&["message"], tracing::callsite::Identifier(site));
    LogMetadata::new(name, target, level, Some(file), Some(line), Some(target), fields, tracing::metadata::Kind::EVENT)
}

#[inline(never)]
#[doc(hidden)]
pub fn log_enabled(site: &'static DefaultCallsite) -> bool {
    let meta = site.metadata();
    if !tracing::level_enabled!(*meta.level()) {
        return false;
    }
    let interest = site.interest();
    interest.is_always() || (!interest.is_never() && tracing::dispatcher::get_default(|sub| sub.enabled(meta)))
}

#[inline(never)]
#[doc(hidden)]
pub fn __nvf_log(site: &'static DefaultCallsite, args: std::fmt::Arguments<'_>) {
    let meta = site.metadata();
    let values = [Some(&args as &dyn tracing::Value)];
    let fields = meta.fields().value_set_all(&values);
    tracing::Event::dispatch(meta, &fields);
    tracing::__tracing_log!(*meta.level(), site, &fields);
}

#[doc(hidden)]
#[macro_export]
macro_rules! __nvf_plain_log {
    ($level:ident, $($arg:tt)+) => {{
        use ::bevy::log::tracing as tr;
        static META: tr::Metadata<'static> = $crate::log_metadata(
            &SITE, concat!("event ", file!(), ":", line!()), module_path!(), tr::Level::$level, file!(), line!(),
        );
        static SITE: tr::callsite::DefaultCallsite = tr::callsite::DefaultCallsite::new(&META);
        if $crate::log_enabled(&SITE) {
            $crate::__nvf_log(&SITE, format_args!($($arg)+));
        } else {
            // Like tracing's event!, only evaluate arguments for an enabled subscriber or log bridge.
            tr::__tracing_log!(tr::Level::$level, (&SITE as &dyn tr::Callsite), &META.fields().value_set_all(&[Some(&format_args!($($arg)+))]));
        }
    }};
}

#[doc(hidden)]
#[macro_export]
macro_rules! __nvf_fast_log_info {
    ($($arg:tt)+) => { $crate::__nvf_plain_log!(INFO, $($arg)+) };
}
#[doc(hidden)]
#[macro_export]
macro_rules! __nvf_fast_log_warn {
    ($($arg:tt)+) => { $crate::__nvf_plain_log!(WARN, $($arg)+) };
}
#[doc(hidden)]
#[macro_export]
macro_rules! __nvf_fast_log_debug {
    ($($arg:tt)+) => { $crate::__nvf_plain_log!(DEBUG, $($arg)+) };
}
#[doc(hidden)]
#[macro_export]
macro_rules! __nvf_fast_log_error {
    ($($arg:tt)+) => { $crate::__nvf_plain_log!(ERROR, $($arg)+) };
}

pub mod clock;
pub mod labels;
pub mod loading;
pub mod locks;
pub mod player;
pub mod sim;
pub mod space;

pub use clock::{Paused, PlayClock};
pub use sim::SimState;

/// Whether the player is in the world, in a menu (no movement or looking in menus), in
/// a conversation or behind a loading screen.
#[derive(States, Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PlayState {
    #[default]
    Playing,
    Menu,
    /// Talking to an actor (`nvf_play::dialogue`): a pausing menu like `Menu` (the player, the
    /// world and the game clock stand still, the cursor is free) with the dialogue
    /// screen's own keys; the actor's lines go on in real time.
    Dialogue,
    /// Behind a loading screen (`nvf_play::loading`): nothing happens in the world until the
    /// destination is loaded.
    Loading,
}

/// Order of the play systems within `Update`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaySet {
    /// Read input (keys, mouse).
    Input,
    /// Stream physics cells, step the world, move the player and the camera.
    Physics,
    /// Crosshair ray, prompt, activation.
    Activation,
    /// Layer 5 scripts: events, the frame's tick, their effects (`nvf_play::script`).
    Scripts,
    /// Menus.
    Ui,
    /// Bring render entities in line with the simulation.
    Sync,
}

/// Marks the `Camera3d` that is the player's eyes.
#[derive(Component)]
pub struct PlayerCamera;

/// Where the player is now: the worldspace, and the interior cell when inside one. Set
/// from `nvf_play::PlayData` at the start; physics changes it when it applies a `nvf_play::Travel`
/// (PlaySet::Physics), so later sets of the same frame see the destination.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    /// The worldspace (FormID): the one being played, or, inside an interior, the one
    /// the player last walked in.
    pub world: u32,
    pub interior: Option<u32>,
}

/// Move the player to another place: through a door into an interior (`interior:
/// Some(cell)`) or out into a worldspace (`interior: None`; `world` names it, and may
/// differ from the one being played). Render streaming and physics both follow it.
/// Activation and scripts ask for it with a `nvf_play::loading::TravelRequest`; it goes out once
/// the loading screen is up.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct Travel {
    /// The destination worldspace (FormID) for travel outdoors; `None` into an interior,
    /// or outdoors meaning the current worldspace.
    pub world: Option<u32>,
    pub interior: Option<u32>,
    /// Destination feet position, game space.
    pub feet: [f32; 3],
    /// Compass heading in degrees on arrival.
    pub heading_deg: f32,
    /// The view's pitch in degrees on arrival (negative looks down, as `Player::pitch`);
    /// `None` keeps the pitch the player had. A script's MoveTo of the player sets it to
    /// the marker's (`fnv_game` `move_ref`): the add-ons' intro slides and the ending's
    /// slides are framed for a level view, and the player cannot look there (#2710).
    pub pitch_deg: Option<f32>,
}

impl Travel {
    /// Where the player is after this travel, leaving `from`. Into an interior the
    /// worldspace stays the one left.
    pub fn destination(&self, from: Location) -> Location {
        match self.interior {
            Some(_) => Location { world: from.world, interior: self.interior },
            None => Location { world: self.world.unwrap_or(from.world), interior: None },
        }
    }
}

#[cfg(test)]
mod plain_log_tests {
    use std::sync::{Arc, Mutex};
    use bevy::log::tracing::{self, Metadata, Subscriber, subscriber::Interest};

    struct TargetCapture {
        allowed: &'static str,
        seen: Arc<Mutex<Vec<(String, tracing::Level)>>>,
    }

    impl Subscriber for TargetCapture {
        fn enabled(&self, meta: &Metadata<'_>) -> bool {
            meta.target().starts_with(self.allowed)
        }
        fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
            if self.enabled(meta) { Interest::always() } else { Interest::never() }
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let meta = event.metadata();
            self.seen.lock().unwrap().push((meta.target().to_owned(), *meta.level()));
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    mod allowed_mod {
        pub(super) fn emit() {
            crate::__nvf_fast_log_info!("allowed {}", 1);
        }
    }

    mod muted_mod {
        pub(super) fn emit(evaluated: &std::cell::Cell<bool>) {
            crate::__nvf_fast_log_info!("muted {}", {
                evaluated.set(true);
                2
            });
        }
    }

    #[test]
    fn plain_log_preserves_module_target_filtering_and_lazy_args() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sub = TargetCapture {
            allowed: concat!(module_path!(), "::allowed_mod"),
            seen: seen.clone(),
        };
        let evaluated = std::cell::Cell::new(false);
        tracing::subscriber::with_default(sub, || {
            allowed_mod::emit();
            muted_mod::emit(&evaluated);
        });
        assert!(!evaluated.get(), "disabled module callsite must not evaluate arguments");
        let events = seen.lock().unwrap();
        assert_eq!(events.len(), 1, "only the allowed module target should dispatch");
        assert!(events[0].0.ends_with("::allowed_mod"), "got target {}", events[0].0);
        assert_eq!(events[0].1, tracing::Level::INFO);
    }
}
