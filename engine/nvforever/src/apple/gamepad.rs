//! Game controllers on UIKit (iPad, iPhone): GameController's extended profile, which Xbox,
//! PlayStation and MFi controllers report (`gamepad.m`), as Bevy's raw gamepad events, so the
//! game's controller bindings and menus work as with gilrs on the desktop. gilrs has no iOS
//! backend, so main.rs leaves its plugin out there.
//! [documented: GameController/GCExtendedGamepad.h] Translate positional buttons and
//! up-positive sticks to Bevy before its InputSystems, as for other gamepad backends.
use bevy::input::gamepad::{
    GamepadAxis, GamepadButton, RawGamepadAxisChangedEvent, RawGamepadButtonChangedEvent,
    RawGamepadEvent,
};
use bevy::prelude::*;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sample {
    buttons: [f32; 16],
    axes: [f32; 4],
}

impl Sample {
    fn sanitized(self) -> Self {
        let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
        Self {
            buttons: self.buttons.map(clean),
            axes: self.axes.map(clean),
        }
    }

    fn changes(self, previous: Self, entity: Entity) -> impl Iterator<Item = RawGamepadEvent> {
        let current = self.sanitized();
        let previous = previous.sanitized();
        use GamepadAxis::*;
        use GamepadButton::*;
        let buttons = [
            South,
            East,
            West,
            North,
            LeftTrigger,
            RightTrigger,
            LeftTrigger2,
            RightTrigger2,
            Select,
            Start,
            LeftThumb,
            RightThumb,
            DPadUp,
            DPadDown,
            DPadLeft,
            DPadRight,
        ];
        let axes = [LeftStickX, LeftStickY, RightStickX, RightStickY];
        buttons
            .into_iter()
            .zip(current.buttons.into_iter().zip(previous.buttons))
            .filter(|(_, (new, old))| new != old)
            .map(move |(button, (value, _))| {
                RawGamepadEvent::Button(RawGamepadButtonChangedEvent::new(entity, button, value))
            })
            .chain(
                axes.into_iter()
                    .zip(current.axes.into_iter().zip(previous.axes))
                    .filter(|(_, (new, old))| new != old)
                    .map(move |(axis, (value, _))| {
                        RawGamepadEvent::Axis(RawGamepadAxisChangedEvent::new(entity, axis, value))
                    }),
            )
    }
}

#[cfg(uikit)]
mod native {
    use super::*;
    use bevy::ecs::system::NonSendMarker;
    use bevy::input::{
        gamepad::{GamepadConnection, GamepadConnectionEvent},
        InputSystems,
    };
    use std::{
        collections::HashMap,
        ffi::{c_char, c_void, CStr},
    };

    pub struct GamepadPlugin;

    #[derive(Component)]
    struct Disconnected;

    type Snapshot = HashMap<usize, (String, Sample)>;

    unsafe extern "C" fn receive(
        context: *mut c_void,
        id: usize,
        name: *const c_char,
        sample: *const Sample,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if context.is_null() || sample.is_null() {
                return;
            }
            // SAFETY: `nvf_apple_poll_pads` passes back `&raw mut current` from `poll`, which
            // remains uniquely borrowed on this thread for the duration of this synchronous callback.
            let snapshot = unsafe { &mut *context.cast::<Snapshot>() };
            let name = if name.is_null() {
                String::new()
            } else {
                // SAFETY: `name` is non-null and points to a NUL-terminated C string owned by
                // the C poll routine until this callback returns.
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned()
            };
            // SAFETY: `sample` was checked non-null above and points to an initialized `Sample`
            // owned by the C poll routine for the duration of this callback.
            snapshot.insert(id, (name, unsafe { *sample }.sanitized()));
        }));
    }

    unsafe extern "C" {
        fn nvf_apple_poll_pads(
            context: *mut c_void,
            receive: unsafe extern "C" fn(*mut c_void, usize, *const c_char, *const Sample),
        ) -> bool;
    }

    impl Plugin for GamepadPlugin {
        fn build(&self, app: &mut App) {
            app.add_systems(PreUpdate, poll.before(InputSystems))
                .add_systems(Last, despawn_disconnected);
        }
    }

    fn connection(world: &mut World, entity: Entity, state: GamepadConnection) {
        let event = GamepadConnectionEvent::new(entity, state);
        world.write_message(event.clone());
        world.write_message(RawGamepadEvent::Connection(event));
    }

    fn poll(
        world: &mut World,
        mut pads: Local<HashMap<usize, (Entity, Sample)>>,
        _main: NonSendMarker,
    ) {
        let mut current = Snapshot::new();
        // SAFETY: `current` stays pinned on this stack frame for the synchronous FFI call and
        // `receive` only mutates it while `nvf_apple_poll_pads` executes.
        let active = unsafe { nvf_apple_poll_pads((&raw mut current).cast(), receive) };
        pads.retain(|id, (entity, previous)| {
            if active && current.contains_key(id) {
                return true;
            }
            nvf_play::bindings::cancel_input_holds(world);
            if active {
                connection(world, *entity, GamepadConnection::Disconnected);
                world.entity_mut(*entity).insert(Disconnected);
                false
            } else {
                world.write_message_batch(Sample::default().changes(*previous, *entity));
                *previous = Sample::default();
                true
            }
        });
        for (id, (name, sample)) in current {
            let (entity, previous) = pads.entry(id).or_insert_with(|| {
                let entity = world.spawn_empty().id();
                connection(
                    world,
                    entity,
                    GamepadConnection::Connected {
                        name,
                        vendor_id: None,
                        product_id: None,
                    },
                );
                (entity, Sample::default())
            });
            world.write_message_batch(sample.changes(*previous, *entity));
            *previous = sample;
        }
    }

    fn despawn_disconnected(mut commands: Commands, pads: Query<Entity, With<Disconnected>>) {
        for entity in &pads {
            commands.entity(entity).despawn();
        }
    }
}

#[cfg(uikit)]
pub use native::GamepadPlugin;

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::{
        gamepad::{GamepadConnection, GamepadConnectionEvent},
        InputPlugin,
    };
    use nvf_play::{
        bindings::{Bindings, InputDevice},
        pad::PadPlugin,
        PlayState,
    };

    #[test]
    fn extended_profile_reaches_bevy_sticks_triggers_and_menu_confirmation() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            InputPlugin,
            bevy::state::app::StatesPlugin,
            PadPlugin,
        ))
        .insert_state(PlayState::Menu)
        .init_resource::<Bindings>()
        .init_resource::<Assets<Image>>()
        .init_resource::<nvf_play::control::PlayerControl>();
        app.world_mut().resource_mut::<Bindings>().device = InputDevice::Controller;
        let entity = app.world_mut().spawn_empty().id();
        app.world_mut().write_message(GamepadConnectionEvent::new(
            entity,
            GamepadConnection::Connected {
                name: "Xbox Wireless Controller".into(),
                vendor_id: None,
                product_id: None,
            },
        ));
        app.update();
        let initial = Sample::default();
        let mut sample = Sample::default();
        sample.buttons[0] = 1.0; // A -> South -> Enter
        sample.buttons[7] = 0.85; // right analog trigger, not the shoulder
        sample.buttons[9] = 1.0; // Menu -> Start
        sample.axes = [-0.8, 0.7, 0.6, -0.9];
        app.world_mut()
            .write_message_batch(sample.changes(initial, entity));
        app.update();
        let pad = app.world().get::<Gamepad>(entity).unwrap();
        assert!(pad.just_pressed(GamepadButton::South));
        assert!(pad.pressed(GamepadButton::Start));
        assert!(pad.get(GamepadButton::RightTrigger2).unwrap() > 0.7);
        assert!(!pad.pressed(GamepadButton::RightTrigger));
        assert!(pad.left_stick().x < 0.0 && pad.left_stick().y > 0.0);
        assert!(pad.right_stick().x > 0.0 && pad.right_stick().y < 0.0);
        assert!(app
            .world()
            .resource::<ButtonInput<KeyCode>>()
            .just_pressed(KeyCode::Enter));
        assert_eq!(sample.changes(sample, entity).count(), 0);
        app.world_mut()
            .write_message_batch(initial.changes(sample, entity));
        app.update();
        assert!(app
            .world()
            .get::<Gamepad>(entity)
            .unwrap()
            .just_released(GamepadButton::South));
    }

    #[test]
    fn non_finite_samples_normalize_to_neutral_zero() {
        let entity = Entity::from_bits(1);
        let neutral = Sample::default();

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut invalid = Sample::default();
            invalid.buttons[7] = bad;
            invalid.axes[0] = bad;

            // Neutral -> non-finite emits no events.
            assert_eq!(invalid.changes(neutral, entity).count(), 0);

            // Finite nonzero -> non-finite emits neutralizing 0.0 events.
            let mut active = Sample::default();
            active.buttons[7] = 0.85;
            active.axes[0] = -0.6;
            let events: Vec<_> = invalid.changes(active, entity).collect();
            assert_eq!(events.len(), 2);
            assert!(matches!(
                events[0],
                RawGamepadEvent::Button(ref e)
                    if e.button == GamepadButton::RightTrigger2 && e.value == 0.0
            ));
            assert!(matches!(
                events[1],
                RawGamepadEvent::Axis(ref e)
                    if e.axis == GamepadAxis::LeftStickX && e.value == 0.0
            ));

            // Repeated non-finite emits no events.
            assert_eq!(invalid.changes(invalid, entity).count(), 0);

            // Valid finite input resumes cleanly after non-finite input.
            let resumed: Vec<_> = active.changes(invalid, entity).collect();
            assert_eq!(resumed.len(), 2);
            assert!(matches!(
                resumed[0],
                RawGamepadEvent::Button(ref e)
                    if e.button == GamepadButton::RightTrigger2 && e.value == 0.85
            ));
            assert!(matches!(
                resumed[1],
                RawGamepadEvent::Axis(ref e)
                    if e.axis == GamepadAxis::LeftStickX && e.value == -0.6
            ));
        }

        // Finite values pass through sanitized() verbatim.
        let mut finite = Sample::default();
        finite.buttons[0] = 1.0;
        finite.axes = [-0.5, 0.25, 0.75, -1.0];
        let clean = finite.sanitized();
        assert_eq!(clean.buttons, finite.buttons);
        assert_eq!(clean.axes, finite.axes);
    }
}
