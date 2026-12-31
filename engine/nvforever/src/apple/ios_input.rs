//! [documented] Physical iPad input uses Apple's GameController framework (ios_input.m).
//! Feed the normal Bevy input messages so the game's existing bindings still apply.
//! The bounded event queue is tested directly on desktop hosts; the UIKit plugin is built
//! only for UIKit (`apple/mod.rs`, build.rs).

#[cfg(any(uikit, test))]
const MAX_EVENTS: usize = 4096;
#[cfg(any(uikit, test))]
type RawEvent = (u32, u32, f32, f32);
#[cfg(any(uikit, test))]
const RELEASE_ALL: RawEvent = (4, 0, 0.0, 0.0);

fn is_continuous(kind: u32) -> bool {
    matches!(kind, 2 | 3 | 5)
}

fn is_discrete(kind: u32) -> bool {
    matches!(kind, 0 | 1)
}

#[derive(Default)]
struct EventQueue {
    events: Vec<RawEvent>,
}

impl EventQueue {
    const fn new() -> Self {
        Self { events: Vec::new() }
    }

    fn push(&mut self, event: RawEvent) {
        let (kind, _, x, y) = event;
        if is_continuous(kind) && (!x.is_finite() || !y.is_finite()) {
            return;
        }
        if self.events.len() < MAX_EVENTS {
            self.events.push(event);
            return;
        }
        if is_continuous(kind) {
            return;
        }
        if kind == 4 {
            if self.events.last().copied() != Some(RELEASE_ALL) {
                self.events.clear();
                self.events.push(RELEASE_ALL);
            }
            return;
        }
        if is_discrete(kind) {
            if let Some(pos) = self.events.iter().position(|e| is_continuous(e.0)) {
                self.events.remove(pos);
            } else {
                self.events.clear();
                self.events.push(RELEASE_ALL);
            }
            self.events.push(event);
        }
    }

    fn drain(&mut self) -> Vec<RawEvent> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(uikit)]
mod native {
    use super::EventQueue;
    use bevy::input::keyboard::{Key, KeyboardInput, NativeKey};
    use bevy::input::mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel};
    use bevy::input::touch::TouchPhase;
    use bevy::input::{ButtonState, InputSystems};
    use bevy::prelude::*;
    use bevy::window::{CursorMoved, PrimaryWindow};
    use std::sync::Mutex;

    static EVENTS: Mutex<EventQueue> = Mutex::new(EventQueue::new());

    unsafe extern "C" {
        fn nvf_ios_input_poll(callback: extern "C" fn(u32, u32, f32, f32), capture: bool, hide_pointer: bool);
        fn nvf_ios_input_send_held();
    }

    extern "C" fn receive(kind: u32, code: u32, x: f32, y: f32) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            EVENTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((kind, code, x, y));
        }));
    }

    #[derive(Default)]
    struct Held {
        keys: Vec<KeyCode>,
        buttons: Vec<MouseButton>,
        drawable: Option<UVec2>,
        focused: bool,
    }

    pub struct IosInputPlugin;

    impl Plugin for IosInputPlugin {
        fn build(&self, app: &mut App) {
            app.add_systems(PreUpdate, poll.before(InputSystems));
        }
    }

    // Exclusive systems run on the main thread, as UIKit requires.
    fn poll(world: &mut World, mut held: Local<Held>) {
        let Some((entity, focused)) = world
            .query_filtered::<(Entity, &Window), With<PrimaryWindow>>()
            .single(world)
            .ok()
            .map(|(entity, window)| (entity, window.focused))
        else {
            return;
        };
        let window = world.get::<Window>(entity).unwrap();
        let drawable = window.resolution.physical_size();
        if held.drawable != Some(drawable) {
            info!("iPad drawable: {}x{}, logical {}x{}", drawable.x, drawable.y, window.width(), window.height());
            bevy::winit::WINIT_WINDOWS.with_borrow(|windows| {
                use winit::platform::ios::WindowExtIOS;
                if let Some(window) = windows.get_window(entity) {
                    window.set_prefers_status_bar_hidden(true);
                }
            });
            held.drawable = Some(drawable);
        }
        let capture = focused && world.get_resource::<nvf_play::player::IosMouseCapture>().is_some_and(|c| c.0);
        // The game hides the system pointer as on the desktop (the player's `grab_cursor`).
        let hide_pointer = world.get::<bevy::window::CursorOptions>(entity).is_some_and(|c| !c.visible);
        // SAFETY: main thread; the callback has static lifetime and only queues events.
        unsafe {
            nvf_ios_input_poll(receive, capture, hide_pointer);
            // Back in focus: controls released when it went and still held now count again.
            if focused && !held.focused {
                nvf_ios_input_send_held();
            }
        }
        held.focused = focused;
        let events = EVENTS.lock().unwrap_or_else(|e| e.into_inner()).drain();
        if !focused {
            release(world, entity, &mut held);
            return;
        }
        for (kind, code, x, y) in events {
            let state = if x != 0.0 { ButtonState::Pressed } else { ButtonState::Released };
            match kind {
                0 => {
                    if let Some(key) = key_code(code) {
                        let repeat = held.keys.contains(&key) && state == ButtonState::Pressed;
                        held.keys.retain(|k| *k != key);
                        if state == ButtonState::Pressed {
                            held.keys.push(key);
                        }
                        keyboard(world, entity, key, state, repeat);
                    }
                }
                1 => {
                    let button = match code {
                        0 => MouseButton::Left,
                        1 => MouseButton::Right,
                        _ => MouseButton::Middle,
                    };
                    held.buttons.retain(|b| *b != button);
                    if state == ButtonState::Pressed {
                        held.buttons.push(button);
                    }
                    world.write_message(MouseButtonInput { button, state, window: entity });
                }
                2 => {
                    world.write_message(MouseMotion { delta: Vec2::new(x, y) });
                }
                3 => {
                    let mut window = world.get_mut::<Window>(entity).unwrap();
                    let position = Vec2::new(x, y);
                    let delta = window.cursor_position().map(|old| position - old);
                    window.set_cursor_position(Some(position));
                    world.write_message(CursorMoved { window: entity, position, delta });
                }
                4 => release(world, entity, &mut held),
                5 => {
                    world.write_message(MouseWheel {
                        window: entity,
                        unit: MouseScrollUnit::Line,
                        x,
                        y,
                        phase: TouchPhase::Moved,
                    });
                }
                _ => {}
            }
        }
    }

    fn keyboard(world: &mut World, window: Entity, key_code: KeyCode, state: ButtonState, repeat: bool) {
        // Layout-aware text still comes from UIKit/winit; do not inject duplicate characters.
        world.write_message(KeyboardInput {
            key_code,
            logical_key: Key::Unidentified(NativeKey::Unidentified),
            state,
            text: None,
            repeat,
            window,
        });
    }

    fn release(world: &mut World, window: Entity, held: &mut Held) {
        for key in held.keys.drain(..) {
            keyboard(world, window, key, ButtonState::Released, false);
        }
        for button in held.buttons.drain(..) {
            world.write_message(MouseButtonInput {
                button,
                state: ButtonState::Released,
                window,
            });
        }
    }

    fn key_code(code: u32) -> Option<KeyCode> {
        use KeyCode::*;
        const LETTERS: [KeyCode; 26] = [
            KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
        ];
        const DIGITS: [KeyCode; 10] = [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9];
        const SPECIAL: [KeyCode; 44] = [
            Escape,
            Tab,
            Space,
            Enter,
            Backspace,
            ShiftLeft,
            ShiftRight,
            ControlLeft,
            ControlRight,
            AltLeft,
            AltRight,
            CapsLock,
            Backquote,
            ArrowUp,
            ArrowDown,
            ArrowLeft,
            ArrowRight,
            F1,
            F2,
            F3,
            F4,
            F5,
            F6,
            F7,
            F8,
            F9,
            F10,
            F11,
            F12,
            Minus,
            Equal,
            BracketLeft,
            BracketRight,
            Backslash,
            Semicolon,
            Quote,
            Comma,
            Period,
            Slash,
            Home,
            End,
            PageUp,
            PageDown,
            Delete,
        ];
        match code {
            65..=90 => LETTERS.get((code - 65) as usize).copied(),
            48..=57 => DIGITS.get((code - 48) as usize).copied(),
            256.. => SPECIAL.get((code - 256) as usize).copied(),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn physical_controls_hold_release_and_cancel_without_sticking() {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, bevy::input::InputPlugin, IosInputPlugin));
            app.add_message::<CursorMoved>();
            let window = app.world_mut().spawn((PrimaryWindow, Window::default())).id();
            receive(0, b'W' as u32, 1.0, 0.0);
            receive(0, b'A' as u32, 1.0, 0.0);
            receive(1, 1, 1.0, 0.0);
            app.update();
            assert!(app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::KeyW));
            assert!(app.world().resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Right));
            app.update();
            assert!(app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::KeyW));
            receive(0, b'W' as u32, 0.0, 0.0);
            app.update();
            let keys = app.world().resource::<ButtonInput<KeyCode>>();
            assert!(!keys.pressed(KeyCode::KeyW));
            assert!(keys.pressed(KeyCode::KeyA));
            receive(2, 0, 7.0, -3.0);
            receive(3, 0, 23.0, 37.0);
            app.update();
            assert_eq!(app.world().resource::<bevy::input::mouse::AccumulatedMouseMotion>().delta, Vec2::new(7.0, -3.0));
            assert_eq!(app.world().get::<Window>(window).unwrap().cursor_position(), Some(Vec2::new(23.0, 37.0)));
            receive(4, 0, 0.0, 0.0);
            app.update();
            assert!(!app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::KeyA));
            assert!(!app.world().resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Right));
            receive(0, b'D' as u32, 1.0, 0.0);
            app.update();
            app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
            app.update();
            assert!(!app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::KeyD));
            receive(0, b'W' as u32, 1.0, 0.0);
            app.update();
            app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
            app.update();
            assert!(!app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::KeyW));
        }
    }
}

#[cfg(uikit)]
pub use native::IosInputPlugin;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn continuous_flood_stays_bounded_fifo() {
        let mut queue = EventQueue::new();
        for i in 0..(MAX_EVENTS + 500) {
            let kind = match i % 3 {
                0 => 2,
                1 => 3,
                _ => 5,
            };
            queue.push((kind, 0, i as f32, -(i as f32)));
        }
        let drained = queue.drain();
        assert_eq!(drained.len(), MAX_EVENTS);
        assert_eq!(drained.first().copied(), Some((2, 0, 0.0, 0.0)));
        assert_eq!(
            drained.last().copied(),
            Some((
                match (MAX_EVENTS - 1) % 3 {
                    0 => 2,
                    1 => 3,
                    _ => 5,
                },
                0,
                (MAX_EVENTS - 1) as f32,
                -((MAX_EVENTS - 1) as f32),
            ))
        );
    }

    #[test]
    fn full_queue_still_delivers_synthetic_release() {
        let mut queue = EventQueue::new();
        for i in 0..MAX_EVENTS {
            queue.push((2, 0, i as f32, 0.0));
        }
        queue.push(RELEASE_ALL);
        assert_eq!(queue.drain(), vec![RELEASE_ALL]);

        // If the queue already ends with RELEASE_ALL at capacity, it keeps the trailing barrier
        // without exceeding MAX_EVENTS.
        for i in 0..(MAX_EVENTS - 1) {
            queue.push((0, (i % 26) as u32 + b'A' as u32, 1.0, 0.0));
        }
        queue.push(RELEASE_ALL);
        queue.push(RELEASE_ALL);
        let drained = queue.drain();
        assert_eq!(drained.len(), MAX_EVENTS);
        assert_eq!(drained.last().copied(), Some(RELEASE_ALL));
    }

    #[test]
    fn discrete_releases_survive_continuous_overflow() {
        let mut queue = EventQueue::new();
        for i in 0..MAX_EVENTS {
            queue.push((2, 0, i as f32, 1.0));
        }
        let key_up = (0, b'W' as u32, 0.0, 0.0);
        let mouse_up = (1, 0, 0.0, 0.0);
        queue.push(key_up);
        queue.push(mouse_up);

        let drained = queue.drain();
        assert_eq!(drained.len(), MAX_EVENTS);
        assert_eq!(drained[0], (2, 0, 2.0, 1.0));
        assert_eq!(drained[MAX_EVENTS - 2], key_up);
        assert_eq!(drained[MAX_EVENTS - 1], mouse_up);
    }

    #[test]
    fn discrete_only_overflow_inserts_release_barrier_and_preserves_order() {
        let mut queue = EventQueue::new();
        for i in 0..MAX_EVENTS {
            queue.push((0, (i % 26) as u32 + b'A' as u32, 1.0, 0.0));
        }
        let key_up = (0, b'W' as u32, 0.0, 0.0);
        let key_down = (0, b'A' as u32, 1.0, 0.0);
        let motion = (2, 0, 3.0, -4.0);
        queue.push(key_up);
        queue.push(key_down);
        queue.push(motion);

        assert_eq!(queue.drain(), vec![RELEASE_ALL, key_up, key_down, motion]);
    }

    #[test]
    fn non_finite_continuous_coordinates_are_rejected_and_finite_preserved() {
        let mut queue = EventQueue::new();
        for kind in [2, 3, 5] {
            for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                queue.push((kind, 0, bad, 0.0));
                queue.push((kind, 0, 0.0, bad));
                queue.push((kind, 0, bad, bad));
            }
        }
        assert!(queue.drain().is_empty());

        let finite = [
            (0, b'W' as u32, 1.0, 0.0),
            (2, 0, 4.5, -2.25),
            (3, 0, 128.0, 256.0),
            (5, 0, -1.0, 3.0),
        ];
        for event in finite {
            queue.push(event);
        }
        assert_eq!(queue.drain(), finite);
    }

    #[test]
    fn poisoned_mutex_recovers_and_preserves_queue() {
        let events = Mutex::new(EventQueue::new());
        let first = (0, b'W' as u32, 1.0, 0.0);
        let second = (0, b'W' as u32, 0.0, 0.0);

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut guard = events.lock().unwrap_or_else(|e| e.into_inner());
            guard.push(first);
            panic!("simulated panic while holding queue lock");
        }));

        assert!(events.is_poisoned());
        events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(second);
        let drained = events.lock().unwrap_or_else(|e| e.into_inner()).drain();
        assert_eq!(drained, vec![first, second]);
    }
}
