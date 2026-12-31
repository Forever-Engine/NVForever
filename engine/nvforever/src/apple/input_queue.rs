//! Bounded, platform-independent queue for iPad physical input events.
//! Used by `ios_input.rs` on UIKit and tested directly on desktop hosts.

pub(crate) const MAX_EVENTS: usize = 4096;
pub(crate) type RawEvent = (u32, u32, f32, f32);
pub(crate) const RELEASE_ALL: RawEvent = (4, 0, 0.0, 0.0);

fn is_continuous(kind: u32) -> bool {
    matches!(kind, 2 | 3 | 5)
}

fn is_discrete(kind: u32) -> bool {
    matches!(kind, 0 | 1)
}

#[derive(Default)]
pub(crate) struct EventQueue {
    events: Vec<RawEvent>,
}

impl EventQueue {
    pub(crate) const fn new() -> Self {
        Self { events: Vec::new() }
    }

    pub(crate) fn push(&mut self, event: RawEvent) {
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

    pub(crate) fn drain(&mut self) -> Vec<RawEvent> {
        std::mem::take(&mut self.events)
    }
}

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
