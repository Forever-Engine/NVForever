//! Shared layer slots for seamless doors and volumetric lighting.

use bevy::prelude::*;

/// A place's layer slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Slot {
    #[default]
    A,
    B,
    C,
}

impl Slot {
    pub const ALL: [Slot; 3] = [Slot::A, Slot::B, Slot::C];

    /// (place, water, decal) layers.
    pub const fn layers(self) -> (usize, usize, usize) {
        match self {
            Slot::A => (0, 1, 12),
            Slot::B => (5, 6, 24),
            Slot::C => (27, 32, 33),
        }
    }

    pub const fn place(self) -> usize {
        self.layers().0
    }
}

/// On the two world roots: the slot of the place under it.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceRoot {
    pub slot: Slot,
}

/// The slots of the current and staged places (mirrors the roots' [`PlaceRoot`]).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlaceSlots {
    pub current: Slot,
    pub staged: Option<Slot>,
}

/// Layer for the poker table outside the world.
pub const POKER_LAYER: usize = 11;
