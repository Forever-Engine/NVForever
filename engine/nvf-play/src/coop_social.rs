//! Shared co-op social wire format and Caravan seed helper kept in `nvf-play` so sibling
//! game modules (`caravan`) stay decoupled from `nvf-play-coop`.

pub mod wire;

/// The seed both games of a session deal Caravan from: the session's nonce, spread.
pub fn caravan_seed(nonce: u16) -> u64 {
    (nonce as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xC0A7_CA2A
}

use crate::menu::model::{self, Row};
use fnv_sim::{FormId, World};
use wire::Units;

/// A row for `count` of `item`, as the barter menu lists a stack.
pub fn row_of(world: &World<'_>, item: u32, units: Units, count: u16) -> Row {
    let forms = world.forms;
    let id = FormId(item);
    let it = forms.item(id);
    Row {
        item: id,
        at: units.at,
        name: model::modded_name(model::display_name(world, id), units.mods),
        count: count as i32,
        weight: it.as_ref().and_then(|i| i.weight),
        value: it.as_ref().and_then(|i| i.worth()),
        kind: it.as_ref().map(|i| i.kind),
        equipped: false,
        quest: false,
        condition: units.at,
        icon: world.item_icon(id),
        price: None,
        bartered: false,
        loaded: false,
        dim: false,
        mods: units.mods,
        mods_value: forms.mods_value(id, units.mods),
        folder: None,
        reference: None,
        live: false,
        source: None,
        ysi: None,
    }
}
