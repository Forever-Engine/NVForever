//! Adapters bridging `nvf-pilot` to application-owned nav, co-op, combat and batch reset state.
use bevy::prelude::*;
use nvf_pilot::seams::{self, BatchOptions, CoopSnapshot, Host, NavView, PilotNav, PilotSet};

use crate::sky::SkyState;

#[derive(Resource)]
pub struct StartSky {
    initial: SkyState,
    // The saved sky already belongs to this world. Retain it when the covered
    // reload switches the rendered world, even when the saved weather is unheld.
    destination: Option<u32>,
}

impl StartSky {
    pub fn new(initial: SkyState) -> Self {
        Self {
            initial,
            destination: None,
        }
    }

    pub fn awaiting_destination(&self) -> bool {
        self.destination.is_some()
    }

    pub fn take_destination(&mut self, world: u32) -> bool {
        self.destination.take() == Some(world)
    }
}

fn restore_sky(world: &mut World, save: &nvf_play::save::PendingLoad, destination: u32) {
    world.resource_scope(|world, sky: Mut<SkyState>| {
        let saved = save.body.engine.extra.get(crate::sky::SAVE_HOOK.key);
        let rendered = world.resource::<crate::world::WorldData>().world;
        let mut start_sky = world.resource_mut::<StartSky>();
        start_sky.destination = (rendered != destination).then_some(destination);
        sky.into_inner()
            .restore_pilot_start(&start_sky.initial, saved);
    });
}

#[derive(Resource)]
struct BatchResidentsConfig {
    clock: crate::residents::Clock,
    packages: Vec<String>,
    walk_speed: f32,
    keep_apart: bool,
}

fn batch_before_reload(world: &mut World) -> Result<(), String> {
    if let Some(mut current) = world.remove_resource::<crate::residents::Residents>() {
        current.clear_pilot_draws(world);
        let refs = world.resource::<nvf_play::sim::SimState>().refs;
        let (packages, clock, walk_speed, keep_apart) = {
            let cfg = world.resource::<BatchResidentsConfig>();
            (
                cfg.packages.clone(),
                cfg.clock,
                cfg.walk_speed,
                cfg.keep_apart,
            )
        };
        let mut fresh = crate::residents::Residents::build_with_refs(
            world.resource::<crate::world::WorldData>(),
            &packages,
            clock,
            walk_speed,
            true,
            refs,
        )?;
        fresh.set_keep_apart(keep_apart);
        world.insert_resource(fresh);
    }
    Ok(())
}

fn batch_after_reload(world: &mut World) {
    reset::<crate::npc_combat::Fighters>(world);
    reset::<crate::door_fade::DoorFades>(world);
    reset::<crate::attack_anims::AttackTravel>(world);
    reset::<crate::idles::IdleHolds>(world);
    reset::<crate::idles::PlayerIdles>(world);
    let fading = world
        .query_filtered::<Entity, With<crate::door_fade::DoorFade>>()
        .iter(world)
        .collect::<Vec<_>>();
    for entity in fading {
        world.despawn(entity);
    }
}

fn reset<T: Resource<Mutability = bevy::ecs::component::Mutable> + Default>(world: &mut World) {
    if let Some(mut value) = world.get_resource_mut::<T>() {
        *value = T::default();
    }
}

pub fn connect() {
    seams::connect(Host {
        restore_sky,
        shot_clear: crate::combat_tactics::shot_clear,
        batch_before_reload,
        batch_after_reload,
    });
}

pub fn register(app: &mut App, world: &crate::world::WorldData) {
    app.insert_resource(seams::PilotWorld { index: world.index })
        .init_resource::<PilotNav>()
        .init_resource::<CoopSnapshot>()
        .add_systems(
            Update,
            (
                publish_pilot_inputs
                    .in_set(nvf_play::PlaySet::Input)
                    .after(nvf_play::control::read_controls)
                    .before(PilotSet::Drive)
                    .before(PilotSet::StoryLog)
                    .run_if(seams::pilot_active),
                clear_pilot_nav
                    .in_set(nvf_play::PlaySet::Input)
                    .after(PilotSet::Drive)
                    .before(nvf_play::control::enforce_locks)
                    .run_if(|slot: Res<PilotNav>| slot.0.is_some()),
            ),
        );
}

pub fn install_batch(
    app: &mut App,
    manifest: crate::pilot::batch::Manifest,
    save: nvf_play::save::PendingLoad,
    start: nvf_play::PlayData,
    args: &crate::Args,
    residents: Vec<String>,
    resident_clock: crate::residents::Clock,
) -> Result<(), String> {
    app.insert_resource(BatchResidentsConfig {
        clock: resident_clock,
        packages: residents,
        walk_speed: args.npc_speed,
        keep_apart: !args.actors_pass_through,
    });
    crate::pilot::batch::install(
        app,
        manifest,
        save,
        start,
        BatchOptions {
            known: args.pilot_known.clone(),
            god: !args.pilot_no_god,
            save_load: args.pilot_save_load,
        },
    )
}

fn publish_pilot_inputs(
    nav: Option<Res<crate::nav::NavState>>,
    coop: Option<Res<crate::coop::Coop>>,
    mut nav_slot: ResMut<PilotNav>,
    mut coop_slot: ResMut<CoopSnapshot>,
) {
    nav_slot.0 = nav.map(|n| NavView::new(std::sync::Arc::clone(&n.graph)));
    *coop_slot = match coop.as_deref() {
        Some(c) => CoopSnapshot {
            is_host: c.is_host(),
            is_guest: c.is_guest(),
            guest_count: c.guest_count(),
            host_spot: c.host_spot(),
            host_foes: c.host_foes(),
        },
        None => CoopSnapshot::default(),
    };
}

fn clear_pilot_nav(mut nav_slot: ResMut<PilotNav>) {
    nav_slot.0 = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn flags_require_the_pilot_and_fast_voice_requires_silence() {
        for flag in [
            "--pilot-fast-voice",
            "--pilot-low-render",
            "--pilot-speed=2",
        ] {
            assert!(crate::Args::try_parse_from(["nvforever", "--play", flag]).is_err());
        }
        let mut args = vec![
            "nvforever",
            "--play",
            "--pilot",
            "chain.json",
            "--pilot-fast-voice",
        ];
        assert!(crate::Args::try_parse_from(args.iter().copied()).is_err());
        args.extend(["--no-voice", "--pilot-low-render", "--pilot-speed=2.5"]);
        let args = crate::Args::try_parse_from(args).unwrap();
        assert!(args.pilot_fast_voice && args.pilot_low_render);
        assert_eq!(args.pilot_speed, Some(2.5));
    }

    #[test]
    fn co_op_follower_accepts_the_pilot_launchers_speed_aids() {
        let args = crate::Args::try_parse_from([
            "nvforever",
            "--play",
            "--join",
            "127.0.0.1:47990",
            "--pilot-follow",
            "--pilot-out",
            "guest.json",
            "--pilot-minutes",
            "22",
            "--no-voice",
            "--pilot-fast-voice",
            "--pilot-low-render",
            "--pilot-speed",
            "2.5",
        ])
        .unwrap();
        assert!(args.pilot_follow && args.pilot_fast_voice && args.pilot_low_render);
        assert_eq!(args.pilot_speed, Some(2.5));
        assert_eq!(args.pilot_minutes, Some(22.0));
    }

    #[test]
    fn batch_cli_composes_with_pilot_options_and_owns_the_start_save() {
        let base = ["nvforever", "--play", "--pilot-batch", "manifest.json"];
        let args = crate::Args::try_parse_from(base.into_iter().chain([
            "--no-voice",
            "--pilot-fast-voice",
            "--pilot-low-render",
            "--pilot-speed=4",
            "--pilot-save-load",
        ]))
        .unwrap();
        assert!(args.pilot_fast_voice && args.pilot_low_render && args.pilot_save_load);
        assert_eq!(args.pilot_speed, Some(4.0));
        for conflict in [
            "--pilot=chain.json",
            "--load=other",
            "--new-game",
            "--pilot-expect=other",
            "--pilot-campaign",
            "--pilot-given",
            "--pilot-minutes=5",
            "--pilot-from=1",
            "--pilot-out=other",
            "--run-seconds=1",
        ] {
            assert!(
                crate::Args::try_parse_from(base.into_iter().chain([conflict])).is_err(),
                "{conflict}"
            );
        }
    }

    #[test]
    fn pilot_nav_slot_is_cleared_after_drive_so_graph_mut_succeeds() {
        #[derive(Resource, Default)]
        struct Observed {
            saw_nav_during_drive: bool,
        }

        let mut app = App::new();
        app.init_resource::<PilotNav>()
            .init_resource::<CoopSnapshot>()
            .init_resource::<Observed>()
            .insert_resource(crate::nav::NavState::without_graph())
            .add_systems(
                Update,
                (
                    publish_pilot_inputs.before(PilotSet::Drive),
                    (|slot: Res<PilotNav>, mut obs: ResMut<Observed>| {
                        obs.saw_nav_during_drive = slot.0.is_some();
                    })
                    .in_set(PilotSet::Drive),
                    clear_pilot_nav.after(PilotSet::Drive),
                ),
            );
        app.update();
        assert!(app.world().resource::<Observed>().saw_nav_during_drive);
        assert!(app.world().resource::<PilotNav>().0.is_none());
        assert!(app
            .world_mut()
            .resource_mut::<crate::nav::NavState>()
            .graph_mut()
            .is_some());
    }
}
