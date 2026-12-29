//! Race and sex changes on screen (`fnv_game::appearance`, docs/spec-notes/
//! appearance-changes.md): an actor that AgeRace or SexChange changed is drawn again with
//! its new race and sex.
//!
//! - The changes are kept for the resolver (`ActorWorld::changes`): every body drawn from
//!   then on has them, an actor drawn later (its cell loaded) included. The table is
//!   rebuilt from the game every [`RESYNC_FRAMES`] frames, so a loaded game's changes
//!   reach it too.
//! - **An NPC on screen** is drawn anew at once: a resident (`residents.rs`) by the
//!   residents where its walker stands, else spawned again where its cell drew it
//!   (`resurrect::respawn`). One not drawn needs nothing.
//! - **The player**: its body is rebuilt when the change differs from the one it was built
//!   with (`player_body.rs`); with SexChange's reset the character creator's look becomes
//!   the race's first starting face for the new sex (`nvf_play::creator::preset_look`)
//!   and is kept as the player's look (`fnv_game::chargen::apply_look`).
//!
//! - **MatchFaceGeometry** (Fallout 3's): the NPC's face morphs are kept for the
//!   resolver too (`ActorWorld::faces`, [`face_morphs`]) and it is drawn anew as for a
//!   race change; the resolver morphs the face as it draws it.
//!
//! - **Creature skeletons and model lists** (SetCRESkeletonModel, ToggleCreatureModel):
//!   kept for the resolver (`ActorWorld::creature_models`), so a creature drawn after the
//!   call (its cell loaded) has its new skeleton, parts and animation folder; one already
//!   drawn keeps its body (docs/spec-notes/actors.md §10.7).
//!
//! One log line per change (`appearance: …`; the smoke tests `agerace-sexchange-npc` and
//! `sexchange-player-reset` read them).

use fnv_extender::traits::*;
use crate::actors::ActorWorld;
use crate::limbs::ActorRig;
use crate::world::WorldData;
use bevy::prelude::*;
use fnv_actor::Change;
use fnv_game::Game;
use fnv_sim::FormId;
use nvf_assets::actor::{ActorCtx, ActorParts};
use nvf_assets::model::ModelCtx;
use nvf_play::script::{with_world, Runtime, ScriptState};
use nvf_play::sim::SimState;
use nvf_play::RefVisual;

/// Effective `EYES` form for a displayed actor, resolved through `ActorWorld::resolve`
/// so `Look` overrides, `BaseCopyFaceGenFrom` substitutions, appearance changes, and
/// NPC templates all contribute accurately [design].
fn effective_eyes(aw: &ActorWorld, rig: &ActorRig, reference: u32) -> Option<FormId> {
    aw.resolve(rig.base, reference).ok().and_then(|app| app.eyes)
}

/// Keep `ActorWorld::eye_meshes` in sync with ITR's `SetEyeMesh` / `ClearEyeMesh`
/// session table and return the `EYES` FormIds whose mapping was added, changed, or
/// cleared so already-displayed actors using those eyes can be refreshed [design].
fn sync_eye_meshes(g: &Game, aw: &ActorWorld) -> std::collections::HashSet<FormId> {
    let mut changed = std::collections::HashSet::new();
    if let Ok(mut target) = aw.eye_meshes.lock() {
        if *target != g.other.itr.eye_meshes {
            for (k, v) in &g.other.itr.eye_meshes {
                if target.get(k) != Some(v) {
                    changed.insert(*k);
                }
            }
            for k in target.keys() {
                if !g.other.itr.eye_meshes.contains_key(k) {
                    changed.insert(*k);
                }
            }
            *target = g.other.itr.eye_meshes.clone();
        }
    }
    changed
}

pub struct AppearancePlugin;

impl Plugin for AppearancePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, show_changes.after(nvf_play::PlaySet::Activation).before(crate::residents::drive));
    }
}

/// The change `actor` has in the game now, for the resolver: the player's race and sex
/// come from `PlayerState::look` once the character creator has given one, while
/// `SetPCYoung` (`young`) applies both before and after character creation.
fn change_of(g: &Game, actor: FormId) -> Change {
    if actor == FormId::PLAYER_REF {
        if g.player.look.is_some() {
            return Change { race: None, female: None, young: g.player.young };
        }
        return Change { race: g.player.race, female: g.player.female, young: g.player.young };
    }
    g.extra.get(&actor).map_or_else(Change::default, |e| Change { race: e.race, female: e.female, young: false })
}

/// The face morphs `actor` has in the game now, for the resolver: a source's base from
/// the game's world, so a person a script created lends its face too (#10501; the player's
/// base for the player). Call it with the played world in the game ([`with_played`]).
pub(crate) fn face_morphs(g: &Game, actor: FormId) -> Vec<crate::actors::FaceMorph> {
    let Some(e) = g.extra.get(&actor) else { return Vec::new() };
    e.face_matches
        .iter()
        .filter_map(|m| {
            let source_base = fnv_game::functions::base_of(g, m.source)?.0;
            Some(crate::actors::FaceMorph { source_base, source_ref: m.source.0, percent: m.percent, fggs: m.fggs.clone(), fgga: m.fgga.clone() })
        })
        .collect()
}

/// `f` on the game with the played world in it. Between scripts the game holds a world of
/// its own, without the references scripts created and the places actors went to
/// (`nvf_play::script::with_world`). The two are only swapped, so the played world does not
/// count as changed. Shared with `crate::resurrect`.
pub(crate) fn with_played<R>(rt: &mut Runtime, sim: Option<&mut SimState>, f: impl FnOnce(&mut Game) -> R) -> R {
    match sim {
        Some(sim) => with_world(rt, sim, |rt| f(&mut rt.game)),
        None => f(&mut rt.game),
    }
}

/// What [`show_changes`] reads of a changed actor in the played world.
struct Changed {
    /// Its base's name, and its race's now.
    name: String,
    race: String,
    female: bool,
    morphs: Vec<crate::actors::FaceMorph>,
    /// Its MatchFaceGeometry calls for the log: how far, and the source with its base.
    lent: String,
    /// Where it stands and how it is turned; none when neither the world nor the data
    /// files have it.
    at: Option<([f32; 3], [f32; 3])>,
    present: bool,
}

impl Changed {
    fn read(g: &Game, actor: FormId) -> Changed {
        Changed {
            name: g.data.name(fnv_game::functions::base_of(g, actor).unwrap_or(actor)),
            race: g.actor_race(actor).map_or_else(|| "none".to_string(), |r| g.data.name(r)),
            female: g.actor_female(actor),
            morphs: face_morphs(g, actor),
            lent: g.extra.get(&actor).map_or_else(String::new, |e| {
                let one = |m: &fnv_game::appearance::FaceMatch| {
                    let from = fnv_game::functions::base_of(g, m.source).map_or_else(|| "no base: left out".to_string(), |b| g.data.name(b));
                    format!("{:.0}% of {} ({from})", m.percent, m.source)
                };
                e.face_matches.iter().map(one).collect::<Vec<_>>().join(", then ")
            }),
            at: g.world.peek(actor).map(|s| (s.pos, s.rot)).or_else(|| g.world.placed.get(actor).map(|p| (p.pos, p.rot))),
            present: g.present(actor),
        }
    }
}

/// Every actor's face morphs the game holds now, for the resolver.
fn all_faces(g: &Game) -> std::collections::HashMap<u32, Vec<crate::actors::FaceMorph>> {
    g.extra.iter().filter(|(_, e)| !e.face_matches.is_empty()).map(|(r, _)| (r.0, face_morphs(g, *r))).collect()
}

/// Frames between rebuilds of `ActorWorld::changes` from the game [design: cheap, and
/// soon enough for a loaded game's actors, which are drawn after the load].
const RESYNC_FRAMES: u32 = 120;

/// Every change the game holds now, for the resolver.
fn all_changes(g: &Game) -> std::collections::HashMap<u32, Change> {
    let refs = g.extra.keys().copied().chain(std::iter::once(FormId::PLAYER_REF));
    refs.map(|r| (r.0, change_of(g, r))).filter(|(_, c)| !c.is_none()).collect()
}

/// The creature skeletons and model lists scripts changed ([`ActorWorld::
/// creature_models`]), checked every frame so a creature drawn just after the call has
/// them (a handful of creature bases at most; a creature already drawn keeps its body
/// until it is drawn again, actors.md §10.7). The list is built again only when
/// `Game::creature_model_stamp` moved since it was last taken: building it walks every
/// weapon-model override, about 0.5 ms a frame with a large load order [observed: Tracy, 250 plugins].
fn sync_creature_models(g: &Game, aw: &ActorWorld) {
    use std::sync::atomic::Ordering::Relaxed;
    let stamp = g.creature_model_stamp();
    if aw.creature_models_stamp.load(Relaxed) == stamp {
        return;
    }
    let now: fnv_actor::CreatureModelChanges = g
        .creature_model_changes()
        .into_iter()
        .map(|(f, c)| (f, fnv_actor::CreatureModelChange { skeleton: c.skeleton, models: c.models }))
        .collect();
    if let Ok(mut m) = aw.creature_models.lock() {
        if *m != now {
            info!("appearance: {} creature bases take a skeleton or model list from a script (SetCRESkeletonModel, ToggleCreatureModel)", now.len());
            *m = now;
        }
        aw.creature_models_stamp.store(stamp, Relaxed);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_changes(
    mut commands: Commands,
    script: Option<ResMut<ScriptState>>,
    actor_world: Option<Res<ActorWorld>>,
    mut sim: Option<ResMut<SimState>>,
    mut residents: Option<ResMut<crate::residents::Residents>>,
    world: Res<WorldData>,
    creator: Option<Res<nvf_play::creator::CreatorData>>,
    mut parts: ResMut<ActorParts>,
    mut models: ModelCtx,
    roots: Query<(Entity, &RefVisual, &ChildOf, &ActorRig)>,
    transforms: Query<&Transform>,
    mut since_sync: Local<Option<u32>>,
    mut refresh: Option<ResMut<nvf_play::script_draw::ModelRefresh>>,
) {
    let Some(mut script) = script else { return };
    let Some(rt) = script.rt.as_mut() else { return };
    let Some(aw) = actor_world else { return };
    let mut spawn_stats = crate::actors::ActorStats::default();
    sync_creature_models(&rt.game, &aw);
    let changed_eyes = sync_eye_meshes(&rt.game, &aw);
    // The changes of a loaded game (or of scripts run before the actors were read).
    let due = since_sync.is_none_or(|n| n >= RESYNC_FRAMES);
    *since_sync = Some(if due { 0 } else { since_sync.unwrap_or(0) + 1 });
    if due {
        let now = all_changes(&rt.game);
        if let Ok(mut changes) = aw.changes.lock() {
            if *changes != now {
                *changes = now;
            }
        }
        let faces = with_played(rt, sim.as_mut().map(|s| s.bypass_change_detection()), |g| all_faces(g));
        if let Ok(mut f) = aw.faces.lock() {
            if *f != faces {
                *f = faces;
            }
        }
        let bases: std::collections::HashMap<u32, u32> = rt.game.face_from_base.iter().map(|(t, s)| (t.0, s.0)).collect();
        if let Ok(mut b) = aw.face_bases.lock() {
            if *b != bases {
                info!("appearance: {} NPC bases take another's look (BaseCopyFaceGenFrom)", bases.len());
                *b = bases;
            }
        }
    }
    let mut changes = rt.game.take_appearance_changes();
    if !changed_eyes.is_empty() {
        // Ensure face_bases is up to date before resolving effective eyes (e.g. BaseCopyFaceGenFrom).
        let bases: std::collections::HashMap<u32, u32> = rt.game.face_from_base.iter().map(|(t, s)| (t.0, s.0)).collect();
        if let Ok(mut b) = aw.face_bases.lock() {
            if *b != bases {
                *b = bases;
            }
        }
        let mut queued: std::collections::HashSet<u32> = changes.iter().map(|c| c.actor.0).collect();
        for (_, visual, _, rig) in &roots {
            let uses_changed = effective_eyes(&aw, rig, visual.0).is_some_and(|e| changed_eyes.contains(&e));
            if uses_changed && queued.insert(visual.0) {
                changes.push(fnv_game::appearance::AppearanceChange { actor: FormId(visual.0), reset: false });
            }
        }
    }
    if let Some(batch) = refresh.as_ref() {
        // Only actual ActorRig owners may consume a general reference refresh.
        let mut queued = std::collections::HashSet::new();
        changes.retain(|c| !batch.requested(c.actor.0) || queued.insert(c.actor.0));
        if batch.ids().next().is_some() {
            for (_, visual, _, _) in &roots {
                if batch.requested(visual.0) && queued.insert(visual.0) {
                    changes.push(fnv_game::appearance::AppearanceChange { actor: FormId(visual.0), reset: false });
                }
            }
        }
    }
    for c in changes {
        let id = c.actor.0;
        let Changed { name, race, female, morphs, lent, at, present } = with_played(rt, sim.as_mut().map(|s| s.bypass_change_detection()), |g| Changed::read(g, c.actor));
        let sex = if female { "female" } else { "male" };
        if !lent.is_empty() {
            info!("appearance: {} ({name}) has its face moved: {lent}", c.actor);
        }
        let g = &mut rt.game;
        if c.actor == FormId::PLAYER_REF && c.reset {
            // SexChange's reset: the race's first starting face for the new sex.
            if let Some(data) = creator.as_deref() {
                let start = g.player.look.as_ref().map(nvf_play::creator::actor_look).or_else(|| data.0.player.clone());
                if let Some(mut start) = start {
                    start.race = g.actor_race(c.actor).unwrap_or(start.race);
                    start.female = g.actor_female(c.actor);
                    let look = nvf_play::creator::preset_look(data, start);
                    fnv_game::chargen::apply_look(g, nvf_play::creator::game_look(&look));
                    info!("appearance: the player's face reset to the first starting face of {race} {sex}");
                }
            }
        }
        let change = change_of(g, c.actor);
        if let Ok(mut changes) = aw.changes.lock() {
            if change.is_none() {
                changes.remove(&id);
            } else {
                changes.insert(id, change);
            }
        }
        if let Ok(mut faces) = aw.faces.lock() {
            if morphs.is_empty() {
                faces.remove(&id);
            } else {
                faces.insert(id, morphs);
            }
        }
        if c.actor == FormId::PLAYER_REF {
            info!("appearance: the player is now {race} {sex}; the body is rebuilt");
            continue;
        }
        let Some((e, _, parent, _)) = roots.iter().find(|r| r.1 .0 == id) else {
            info!("appearance: {} ({name}) is now {race} {sex}, not drawn: drawn so when its cell is", c.actor);
            continue;
        };
        let requested = refresh.as_deref_mut().filter(|b| b.requested(id));
        if let (Some(batch), Some(resident)) = (requested, residents.as_deref_mut()) {
            let replaced = resident.refresh_body(id, e, |base, creature, scale| {
                let mut pose = *transforms.get(e).ok()?;
                // The creature builder applies its own base scale on top of the reference.
                pose.scale = Vec3::splat(scale);
                let mut ctx = ActorCtx { cache: &mut parts, models: &mut models };
                if creature {
                    crate::actors::spawn_creature_body(&mut commands, parent.parent(), pose.compute_affine(), id, base, &aw, &mut ctx, &mut spawn_stats, false)
                } else {
                    crate::actors::spawn_body(&mut commands, parent.parent(), pose.compute_affine(), pose.translation, id, base, &aw, sim.as_deref().map(|s| &s.world), &mut ctx, &mut spawn_stats, false)
                }
            });
            if let Some(ok) = replaced {
                if ok {
                    commands.entity(e).try_despawn();
                    batch.replaced.insert(id);
                }
                continue;
            }
        } else if residents.as_deref_mut().is_some_and(|r| r.redraw(&mut commands, id)) {
            info!("appearance: {} ({name}) is now {race} {sex}: drawn anew by the residents", c.actor);
            continue;
        }
        let Some(state) = at else { continue };
        let hidden = !present;
        let mut ctx = ActorCtx { cache: &mut parts, models: &mut models };
        let drawn = crate::resurrect::respawn(&mut commands, e, parent.parent(), id, state, hidden, &aw, sim.as_deref().map(|s| &s.world), &world, &mut ctx, &transforms, &mut spawn_stats);
        if drawn == Some(true) {
            if let Some(batch) = refresh.as_deref_mut().filter(|b| b.requested(id)) {
                batch.replaced.insert(id);
            }
        }
        let how = match drawn {
            Some(true) => "drawn anew",
            Some(false) => "could not be drawn",
            None => "kept (no placement to draw it again from)",
        };
        info!("appearance: {} ({name}) is now {race} {sex}: {how}", c.actor);
    }
    crate::profile::actor_spawns(spawn_stats.equipment_spawns, spawn_stats.record_spawns);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outfits::tests::{empty_world_data, game, spawn_fixture, OTHER};
    use fnv_game::appearance::{AppearanceChange, FaceMatch};

    /// #10501: a person a script created lends its face, in the state the game is in between
    /// scripts: the created references are in the simulation's world, not in the game's.
    #[test]
    fn a_created_person_lends_its_face_to_another() {
        let (mut app, old, _files) = spawn_fixture(false);
        let w = app.world_mut();
        let id = FormId(w.get::<ActorRig>(old).unwrap().reference);
        let mut sim = w.resource_mut::<SimState>();
        let source = sim.world.place(OTHER, None, [0.0; 3], [0.0; 3], 1).unwrap();
        let mut g = game(fnv_sim::World::new(sim.forms, sim.refs, Default::default()));
        assert!(g.world.peek(id).is_none() && g.world.peek(source).is_none(), "the case is the one meant");
        g.extra.entry(id).or_default().face_matches.push(FaceMatch { source, percent: 100.0, fggs: vec![], fgga: vec![] });
        g.appearance_changes.push(AppearanceChange { actor: id, reset: false });
        assert!(face_morphs(&g, id).is_empty(), "the game's own world has no created source");
        let mut script = ScriptState::over_plugins(&[]);
        script.rt.as_mut().unwrap().game = g;
        let rt = script.rt.as_mut().unwrap();
        let read = with_played(rt, Some(&mut *sim), |g| Changed::read(g, id));
        assert_eq!(read.name, rt.game.data.name(OTHER), "the log names the created actor's base");
        assert!(read.at.is_some() && read.present, "and it is where the played world has it");
        assert!(sim.world.peek(source).is_some() && rt.game.world.peek(source).is_none(), "the worlds are swapped back");
        app.insert_resource(empty_world_data()).insert_resource(script).add_systems(Update, show_changes);
        // The first run takes every change (as after a load) and the call's own.
        app.update();
        let lent = |app: &App| app.world().resource::<ActorWorld>().faces.lock().unwrap().get(&id.0).cloned();
        let want = vec![crate::actors::FaceMorph { source_base: OTHER.0, source_ref: source.0, percent: 100.0, fggs: vec![], fgga: vec![] }];
        assert_eq!(lent(&app).as_ref(), Some(&want));
        // The later rebuilds of the table keep it.
        for _ in 0..=RESYNC_FRAMES {
            app.update();
        }
        assert_eq!(lent(&app), Some(want));
    }

    #[test]
    fn itr_eye_mesh_sync_reports_set_update_and_clear_for_displayed_actor_refresh() {
        let (mut app, old_a, _files) = spawn_fixture(false);
        let eyes_raw = FormId(0xE100);
        let eyes_target = FormId(0xE200);
        let eyes_ctrl = FormId(0xE300);
        let source_base = FormId(0x9099);
        let ctrl_base = FormId(0x909A);

        let (id_a, parent) = {
            let w = app.world();
            (FormId(w.get::<ActorRig>(old_a).unwrap().reference), w.get::<ChildOf>(old_a).unwrap().parent())
        };

        // Configure OTHER with raw eyes_raw, source_base with eyes_target (copied onto OTHER
        // via BaseCopyFaceGenFrom), and ctrl_base with unaffected eyes_ctrl.
        {
            let mut aw = app.world_mut().resource_mut::<ActorWorld>();
            let base_npc = aw.actors.npcs.get(&OTHER).unwrap().clone();
            aw.actors.npcs.get_mut(&OTHER).unwrap().eyes = Some(eyes_raw);
            let mut src_npc = base_npc.clone();
            src_npc.id = source_base;
            src_npc.eyes = Some(eyes_target);
            aw.actors.npcs.insert(source_base, src_npc);
            let mut ctrl_npc = base_npc;
            ctrl_npc.id = ctrl_base;
            ctrl_npc.eyes = Some(eyes_ctrl);
            aw.actors.npcs.insert(ctrl_base, ctrl_npc);
            for eid in [eyes_raw, eyes_target, eyes_ctrl] {
                aw.actors.eyes.insert(eid, fnv_actor::records::Eyes {
                    edid: Some(format!("TestEyes{:X}", eid.0)),
                    name: None,
                    texture: Some("textures\\characters\\eyes\\eye.dds".into()),
                    choosable: Default::default(),
                });
            }
        }

        // Spawn an unaffected control actor alongside actor A.
        let id_ctrl = FormId(0x7001);
        let old_ctrl = app.world_mut().spawn((
            ActorRig {
                reference: id_ctrl.0,
                base: ctrl_base.0,
                body: ctrl_base.0,
                skeleton: String::new(),
                skel: std::sync::Arc::new(nvf_assets::actor::PreparedSkeleton::default()),
                nodes: Vec::new(),
                base_scale: 1.0,
            },
            RefVisual(id_ctrl.0),
            Transform::IDENTITY,
            ChildOf(parent),
        )).id();

        let sim_forms = app.world().resource::<SimState>().forms;
        let sim_refs = app.world().resource::<SimState>().refs;
        let mut g = game(fnv_sim::World::new(sim_forms, sim_refs, Default::default()));
        g.face_from_base.insert(OTHER, source_base);
        let mut script = ScriptState::over_plugins(&[]);
        script.rt.as_mut().unwrap().game = g;
        app.insert_resource(empty_world_data())
            .insert_resource(script)
            .add_systems(Update, show_changes);

        // Baseline frame: syncs face_bases ({OTHER -> source_base}); no eye overrides yet.
        app.update();
        assert_eq!(effective_eyes(app.world().resource::<ActorWorld>(), app.world().get::<ActorRig>(old_a).unwrap(), id_a.0), Some(eyes_target));
        assert_eq!(effective_eyes(app.world().resource::<ActorWorld>(), app.world().get::<ActorRig>(old_ctrl).unwrap(), id_ctrl.0), Some(eyes_ctrl));

        // Seed an un-synced female change on BOTH actors without pushing appearance_changes
        // (since_sync < RESYNC_FRAMES, so only actors actually dispatched through show_changes'
        // eye-refresh queue will have aw.changes updated).
        {
            let mut s = app.world_mut().resource_mut::<ScriptState>();
            let g = &mut s.rt.as_mut().unwrap().game;
            g.extra.entry(id_a).or_default().female = Some(true);
            g.extra.entry(id_ctrl).or_default().female = Some(true);
        }

        let delivered = |app: &App, target: FormId| -> bool {
            app.world().resource::<ActorWorld>().changes.lock().unwrap().contains_key(&target.0)
        };
        let clear_delivered = |app: &App| {
            app.world().resource::<ActorWorld>().changes.lock().unwrap().clear();
        };

        // 1. SetEyeMesh on eyes_target: actor A (matching via BaseCopyFaceGenFrom effective eyes)
        //    is refreshed by show_changes; unaffected control actor is untouched.
        {
            let mut s = app.world_mut().resource_mut::<ScriptState>();
            s.rt.as_mut().unwrap().game.other.itr.eye_meshes.insert(eyes_target, ("custom\\eye_l.nif".into(), "custom\\eye_r.nif".into()));
        }
        app.update();
        assert_eq!(
            app.world().resource::<ActorWorld>().eye_meshes.lock().unwrap().get(&eyes_target).cloned(),
            Some(("custom\\eye_l.nif".into(), "custom\\eye_r.nif".into()))
        );
        assert!(delivered(&app, id_a), "matching displayed actor (via copied appearance) must receive refresh on SetEyeMesh");
        assert!(!delivered(&app, id_ctrl), "unaffected control actor must not receive refresh");
        clear_delivered(&app);

        // 2. Unchanged repeat frame: deduplicated (neither actor refreshes).
        app.update();
        assert!(!delivered(&app, id_a), "unchanged frame must not re-refresh");
        assert!(!delivered(&app, id_ctrl));

        // 3. Updating paths on eyes_target refreshes actor A again, not control.
        {
            let mut s = app.world_mut().resource_mut::<ScriptState>();
            s.rt.as_mut().unwrap().game.other.itr.eye_meshes.insert(eyes_target, ("custom\\eye_l2.nif".into(), "custom\\eye_r2.nif".into()));
        }
        app.update();
        assert!(delivered(&app, id_a), "changed eye mesh paths must refresh matching actor");
        assert!(!delivered(&app, id_ctrl));
        clear_delivered(&app);

        // 4. Clearing eyes_target removes ActorWorld entry and refreshes actor A again.
        {
            let mut s = app.world_mut().resource_mut::<ScriptState>();
            s.rt.as_mut().unwrap().game.other.itr.eye_meshes.remove(&eyes_target);
        }
        app.update();
        assert!(!app.world().resource::<ActorWorld>().eye_meshes.lock().unwrap().contains_key(&eyes_target));
        assert!(delivered(&app, id_a), "ClearEyeMesh must refresh matching displayed actor");
        assert!(!delivered(&app, id_ctrl));
    }
}
