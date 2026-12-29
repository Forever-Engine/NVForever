use super::{fixture, game, FormId, IDLE_SIT, IDLE_WAKE};

#[test]
fn stop_idle_without_form_queues_actor_stop_and_with_form_matches_active_or_pending() {
    let f = fixture();
    let mut g = game(&f);

    // Without an idle form, StopIdle always queues an actor-wide stop.
    let warnings = g.run_source("PlayerREF.StopIdle", Default::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(std::mem::take(&mut g.gaps.idle_stops), vec![FormId::PLAYER_REF]);

    // With a specific idle form when no idle is playing, nothing is stopped.
    let warnings = g.run_source("PlayerREF.StopIdle LooseWake", Default::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(g.gaps.idle_stops.is_empty());

    // When a different idle is playing, StopIdle LooseWake leaves it untouched.
    g.set_idle_playing(FormId::PLAYER_REF, Some(FormId(IDLE_SIT)));
    let warnings = g.run_source("PlayerREF.StopIdle LooseWake", Default::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(g.gaps.idle_stops.is_empty(), "unrelated playing idle must not be stopped");

    // When LooseWake is playing, StopIdle LooseWake queues the actor stop.
    g.set_idle_playing(FormId::PLAYER_REF, Some(FormId(IDLE_WAKE)));
    let warnings = g.run_source("PlayerREF.StopIdle LooseWake", Default::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(std::mem::take(&mut g.gaps.idle_stops), vec![FormId::PLAYER_REF]);

    // When LooseWake is only a pending same-frame request, StopIdle LooseWake clears
    // that pending request without disturbing an unrelated playing idle.
    g.set_idle_playing(FormId::PLAYER_REF, Some(FormId(IDLE_SIT)));
    g.run_source("PlayerREF.PlayIdleEx LooseWake", Default::default()).unwrap();
    assert_eq!(g.pending_idle_request(FormId::PLAYER_REF), Some(FormId(IDLE_WAKE)));
    g.run_source("PlayerREF.StopIdle LooseWake", Default::default()).unwrap();
    assert_eq!(g.pending_idle_request(FormId::PLAYER_REF), None);
    assert!(g.gaps.idle_stops.is_empty(), "unrelated playing idle stays active when only pending match was cleared");
}
