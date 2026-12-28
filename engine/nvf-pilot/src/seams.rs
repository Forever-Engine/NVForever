//! Data and scheduling contracts shared between `nvf-pilot` and the application host.
use bevy::prelude::*;
use fnv_nav::{NavGraph, Space};
use nvf_coop::net::Place as CoopPlace;
use nvf_play::phys::PhysState;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Scheduling sets used by the host bridge to sync transient nav/co-op views
/// around Quest Pilot systems without retaining extra `Arc<NavGraph>` references.
#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum PilotSet {
    Drive,
    StoryLog,
}

/// Read-only handle to the live navigation graph for the duration of a single
/// pilot tick (cleared immediately after [`PilotSet::Drive`] so host systems retain
/// exclusive `Arc::get_mut` access to `NavState::graph`).
#[derive(Clone)]
pub struct NavView {
    pub graph: Arc<NavGraph>,
}

impl NavView {
    pub fn new(graph: Arc<NavGraph>) -> Self {
        Self { graph }
    }

    #[cfg(test)]
    pub(crate) fn without_graph() -> Self {
        Self {
            graph: Arc::new(NavGraph::default()),
        }
    }
}

/// Transient resource populated by the host immediately before [`PilotSet::Drive`]
/// and cleared immediately after it.
#[derive(Resource, Default)]
pub struct PilotNav(pub Option<NavView>);

/// Read-only snapshot of host co-op state synced before pilot ticks and story logging.
#[derive(Resource, Default, Clone)]
pub struct CoopSnapshot {
    pub is_host: bool,
    pub is_guest: bool,
    pub guest_count: usize,
    pub host_spot: Option<(CoopPlace, [f32; 3])>,
    pub host_foes: Vec<(u32, [f32; 3], u32)>,
}

/// Run condition for host bridge systems that only need to sync while a pilot is active.
pub fn pilot_active(pilot: Option<Res<crate::pilot::Pilot>>) -> bool {
    pilot.is_some()
}

/// The host's immutable load-order index, shared across worldspace changes.
#[derive(Resource)]
pub struct PilotWorld {
    pub index: &'static fnv_world::WorldIndex,
    #[cfg(test)]
    pub(crate) lo: &'static fnv_esm::LoadOrder<'static>,
    #[cfg(test)]
    pub(crate) schema: &'static fnv_esm::Schema,
}

/// Map an indexed cell FormID to its navigation [`Space`].
pub fn space_of_cell(world: &PilotWorld, cell: u32) -> Option<Space> {
    let c = world.index.cells.get(&cell)?;
    Some(match c.world {
        Some(w) => Space::World(w),
        None => Space::Interior(c.form_id),
    })
}

/// CLI options read by `pilot::batch::install` without depending on `nvforever::Args`.
pub struct BatchOptions {
    pub known: Option<PathBuf>,
    pub god: bool,
    pub save_load: bool,
}

/// Host-supplied callbacks wired once at application startup.
pub struct Host {
    pub restore_sky: fn(&mut World, &nvf_play::save::PendingLoad, u32),
    pub shot_clear: fn(
        Option<&mut PhysState>,
        [f32; 3],
        Option<[f32; 3]>,
        [f32; 3],
        [f32; 3],
    ) -> Option<[f32; 3]>,
    pub batch_before_reload: fn(&mut World) -> Result<(), String>,
    pub batch_after_reload: fn(&mut World),
}

static HOST: OnceLock<Host> = OnceLock::new();

/// Register application host hooks before running pilot systems.
/// Android restarts reuse the same process and host hooks.
pub fn connect(hooks: Host) {
    HOST.get_or_init(|| hooks);
}

pub(crate) fn host() -> &'static Host {
    HOST.get()
        .expect("connect pilot before launching the application")
}

pub(crate) fn shot_clear(
    phys: Option<&mut PhysState>,
    eyes: [f32; 3],
    muzzle: Option<[f32; 3]>,
    chest: [f32; 3],
    head: [f32; 3],
) -> Option<[f32; 3]> {
    #[cfg(test)]
    if let Some(h) = HOST.get() {
        return (h.shot_clear)(phys, eyes, muzzle, chest, head);
    } else {
        return test_fixtures::shot_clear(phys, eyes, muzzle, chest, head);
    }
    #[cfg(not(test))]
    (host().shot_clear)(phys, eyes, muzzle, chest, head)
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    use fnv_phys::{layers, Filter, Owner};
    use fnv_sim::FormId;
    use nvf_play::phys::PhysState;

    const OTHER: FormId = FormId(3);
    const PAST_ACTORS: usize = 8;

    pub(crate) fn empty_world_data() -> super::PilotWorld {
        super::PilotWorld {
            lo: Box::leak(Box::new(fnv_esm::LoadOrder::new(&[]).unwrap())),
            schema: Box::leak(Box::new(
                fnv_esm::Schema::load_dir(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fnv"),
                )
                .unwrap(),
            )),
            index: Box::leak(Box::default()),
        }
    }

    pub(crate) fn game(world: fnv_sim::World<'static>) -> fnv_game::game::Game<'static> {
        let empty = empty_world_data();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/script/functions.json");
        let json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let table = fnv_script::FunctionTable::load(&path).unwrap();
        let data = Box::leak(Box::new(fnv_game::GameData::build(
            empty.lo,
            empty.schema,
            table,
            &json,
            world.placed,
        )));
        fnv_extender::new_game(data, world, Default::default())
    }

    pub(crate) fn placed_ref(id: u32, sig: [u8; 4]) -> fnv_sim::refs::PlacedRef {
        fnv_sim::refs::PlacedRef {
            id: FormId(id),
            sig,
            edid: None,
            base: OTHER,
            cell: None,
            stored_in: None,
            plugin: 0,
            flags: 0,
            in_persistent_group: false,
            pos: [0.0; 3],
            rot: [0.0; 3],
            scale: None,
            count: None,
            ammo: None,
            health: None,
            owner: None,
            lock: None,
            teleport: None,
            enable_parent: None,
            linked: None,
            patrol_idle: None,
            patrol_topic: None,
            merchant_container: None,
            marker_reputation: None,
            open_by_default: false,
            primitive: None,
            activate_parents: Vec::new(),
            parent_activate_only: false,
            ignored_by_sandbox: false,
            prompt: None,
            radiation: None,
            radius: None,
            encounter_zone: None,
            level_modifier: None,
            map_marker: None,
            radio: None,
        }
    }

    fn see_through() -> layers::LayerSet {
        layers::LayerSet::from_layers(&[
            layers::TRANSPARENT,
            layers::TRANSPARENT_SMALL,
            layers::TRANSPARENT_SMALL_ANIM,
            layers::INVISIBLE_WALL,
            layers::CLUTTER,
            layers::DEBRIS_SMALL,
            layers::SHELL_CASING,
        ])
    }

    fn clear_sight(phys: Option<&mut PhysState>, from: [f32; 3], to: [f32; 3]) -> bool {
        let Some(phys) = phys else { return true };
        let mut walk = Filter {
            exclude_layers: layers::object_ignores()
                .union(layers::actor_volumes())
                .union(see_through()),
            ..Default::default()
        };
        walk.exclude.extend(phys.player.as_ref().map(|c| c.key()));
        let statics = Filter {
            no_actors: true,
            ..walk.clone()
        };
        let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len < 1.0 {
            return true;
        }
        let dir = d.map(|v| v / len);
        let q = phys.world.queries();
        if q.ray(from, dir, len, &statics).is_none() {
            return true;
        }
        for _ in 0..PAST_ACTORS {
            match q.ray(from, dir, len, &walk) {
                None => return true,
                Some(h) if matches!(h.owner, Owner::Actor { .. } | Owner::Character { .. }) => {
                    walk.exclude.push(h.owner.key());
                }
                Some(_) => return false,
            }
        }
        true
    }

    pub(crate) fn shot_clear(
        mut phys: Option<&mut PhysState>,
        eyes: [f32; 3],
        muzzle: Option<[f32; 3]>,
        chest: [f32; 3],
        head: [f32; 3],
    ) -> Option<[f32; 3]> {
        [chest, head].into_iter().find(|to| {
            clear_sight(phys.as_deref_mut(), eyes, *to)
                && muzzle.is_none_or(|m| clear_sight(phys.as_deref_mut(), m, *to))
        })
    }
}
