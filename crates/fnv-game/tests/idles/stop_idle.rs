use super::{fixture, game, FormId, IDLE_SIT, IDLE_WAKE};
use fnv_game::idles::IdlePov;

#[test]
fn stop_idle_without_form_queues_actor_stop_and_with_form_carries_target_idle() {
    let f = fixture();
    let mut g = game(&f);

    // Without an idle form, StopIdle queues an actor-wide stop `(actor, None)`.
    let warnings = g.run_source("PlayerREF.StopIdle", Default::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(std::mem::take(&mut g.gaps.idle_stops), vec![(FormId::PLAYER_REF, None)]);

    // With a specific idle form, StopIdle carries `(actor, Some(idle))` to the engine
    // so only a matching active/waiting idle is stopped and unrelated idles stay intact.
    g.set_idle_playing(FormId::PLAYER_REF, Some(FormId(IDLE_SIT)));
    let warnings = g.run_source("PlayerREF.StopIdle LooseWake", Default::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(std::mem::take(&mut g.gaps.idle_stops), vec![(FormId::PLAYER_REF, Some(FormId(IDLE_WAKE)))]);

    // When LooseWake is a pending same-frame request while LooseSit is playing, StopIdle LooseWake
    // clears only LooseWake's pending request and forwards `(actor, Some(IDLE_WAKE))`.
    g.set_idle_playing(FormId::PLAYER_REF, Some(FormId(IDLE_SIT)));
    g.run_source("PlayerREF.PlayIdleEx LooseWake", Default::default()).unwrap();
    assert_eq!(g.pending_idle_request(FormId::PLAYER_REF), Some(FormId(IDLE_WAKE)));
    g.run_source("PlayerREF.StopIdle LooseWake", Default::default()).unwrap();
    assert_eq!(g.pending_idle_request(FormId::PLAYER_REF), None);
    assert_eq!(std::mem::take(&mut g.gaps.idle_stops), vec![(FormId::PLAYER_REF, Some(FormId(IDLE_WAKE)))]);

    // Stopping LooseSit while LooseWake is pending keeps LooseWake pending and forwards `(actor, Some(IDLE_SIT))`.
    g.run_source("PlayerREF.PlayIdleEx LooseWake", Default::default()).unwrap();
    g.run_source("PlayerREF.StopIdle LooseSit", Default::default()).unwrap();
    assert_eq!(g.pending_idle_request(FormId::PLAYER_REF), Some(FormId(IDLE_WAKE)));
    assert_eq!(std::mem::take(&mut g.gaps.idle_stops), vec![(FormId::PLAYER_REF, Some(FormId(IDLE_SIT)))]);

    // ForceStopIdle preserves no-arg actor-wide stop and POV-scoped (1 = Third, 2 = First) queues.
    g.run_source("PlayerREF.ForceStopIdle", Default::default()).unwrap();
    assert_eq!(std::mem::take(&mut g.gaps.idle_stops), vec![(FormId::PLAYER_REF, None)]);
    assert_eq!(g.pending_idle_request(FormId::PLAYER_REF), None);
    g.run_source("PlayerREF.ForceStopIdle 1\nPlayerREF.ForceStopIdle 2", Default::default()).unwrap();
    assert!(g.gaps.idle_stops.is_empty());
    assert_eq!(std::mem::take(&mut g.gaps.idle_stop_pov), vec![(FormId::PLAYER_REF, IdlePov::Third), (FormId::PLAYER_REF, IdlePov::First)]);
}
