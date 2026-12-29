//! Which systems are running now, and on which thread, for the stall watch (stall_watch.rs,
//! #9544). A player's game hung for good under a loading screen; the log's last line was only
//! that of the last system that logged, and the stage or render set a thread is in
//! (bevy_render `nvf_waits.rs`) holds hundreds of systems.
//!
//! Off unless `NVF_SYSTEM_MARKS` asks for it: `loads` marks while the game starts and under a
//! loading screen, `1` always. A player whose game hangs is asked to set it.
//!
//! [`install`] puts every system of the schedules it is given in a [`Marked`], which notes on
//! a [`Slot`] of its own that the system runs, or that its commands are being applied (spawns,
//! component hooks and observers run there, not in the system), with the thread and how deep
//! it is: an exclusive system that runs a schedule has that schedule's systems a step deeper.
//! [`running`] names the deepest one of each thread.
//!
//! - **What is not marked**: a system's run conditions and what Bevy itself does between two
//!   systems; systems added after [`install`]. While a condition hangs, its thread shows the
//!   system it runs under, or none.
//! - **With `loads`** ([`keep`], from the stall watch's frame) a wrapped system in play reads
//!   one flag for each run and each applying of its commands, and the stall's line says that
//!   nothing was marked ([`unmarked`]).
//! - **What marking costs**: two relaxed stores and two thread-local reads for each run and
//!   each applying of commands, no clock and no lock. Done in every frame that was 0.36 ms of
//!   12.8 in the Tops at 20:00 (12.78 ms against 12.42, the runs do not overlap), and 0.18 ms
//!   in Goodsprings at noon, inside the spread [observed: measured, remote test machine (GTX
//!   1050, i7-7700HQ, 640x360), 2026-12-29]. Names are made once, at the start. Nobody reads
//!   the marks until no frame has come for a second.
//! - **Why it is off** [design]: with `loads` the Tops still took 11.34 ms a frame in play
//!   against 11.02 with no system wrapped, five launches each, and the runs do not overlap
//!   [observed: measured, the same machine, 2026-12-29]. So the wrapper costs that much even
//!   when it marks nothing.
//! - **The change-over**: a system that marked itself takes its mark away when it ends, whatever
//!   the flag says by then, and one that began unmarked touches none. So no mark outlives its
//!   system; what began in the frame before a loading screen is not named.
//! - The names are paths of functions in this program and Bevy's: nothing of the player's.

use bevy::ecs::change_detection::{CheckChangeTicks, Tick};
use bevy::ecs::schedule::{InternedSystemSet, Schedules, SystemWithAccess};
use bevy::ecs::system::{RunSystemError, ScheduleSystem, System, SystemAccess, SystemIn, SystemStateFlags};
use bevy::ecs::world::unsafe_world_cell::UnsafeWorldCell;
use bevy::ecs::world::DeferredWorld;
use bevy::prelude::*;
use bevy::utils::prelude::DebugName;
use std::any::TypeId;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

/// When systems are marked (`NVF_SYSTEM_MARKS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// `loads`: while the game starts or loads.
    Loads,
    /// `1`
    Always,
    /// Unset: the systems are not even wrapped.
    Never,
}

impl When {
    fn of(value: Option<&str>) -> When {
        match value.map(str::trim) {
            Some("loads") => When::Loads,
            Some("1") => When::Always,
            _ => When::Never,
        }
    }

    /// Whether systems are marked, the game starting or loading or not.
    fn marks(self, loads: bool) -> bool {
        match self {
            When::Loads => loads,
            When::Always => true,
            When::Never => false,
        }
    }

    /// Why no system is named, when none is marked.
    fn unmarked(self, on: bool) -> Option<&'static str> {
        match self {
            When::Never => Some("not marked (NVF_SYSTEM_MARKS=1 marks them)"),
            _ if on => None,
            _ => Some("not marked in play (NVF_SYSTEM_MARKS=1 marks always)"),
        }
    }
}

static WHEN: LazyLock<When> = LazyLock::new(|| When::of(std::env::var("NVF_SYSTEM_MARKS").ok().as_deref()));
/// Whether a system that begins now is marked. On from the start.
static ON: AtomicBool = AtomicBool::new(true);

/// Mark the systems that begin from now on or not: `loads`, the game starts or loads.
pub fn keep(loads: bool) {
    ON.store(WHEN.marks(loads), Relaxed);
}

/// Why [`running`] names no system that began lately, when none is marked now.
pub fn unmarked() -> Option<&'static str> {
    WHEN.unmarked(ON.load(Relaxed))
}

/// Set in a slot while the system's commands are applied.
const APPLYING: u32 = 1 << 8;
/// A slot's thread (its place in [`THREADS`]) from this bit on; the depth below [`APPLYING`],
/// from 1 (0: the system does not run).
const THREAD_SHIFT: u32 = 9;

/// A marked system: its name for the log, and whether it runs.
struct Slot {
    schedule: String,
    name: String,
    now: AtomicU32,
}

static SLOTS: Mutex<Vec<Arc<Slot>>> = Mutex::new(Vec::new());
/// The threads that ran a marked system, by name.
static THREADS: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    static THREAD: u32 = {
        let mut threads = THREADS.lock().unwrap_or_else(PoisonError::into_inner);
        let name = std::thread::current().name().unwrap_or("a thread").to_string();
        threads.push(match name.as_str() {
            "main" => "main thread".to_string(),
            "Render thread" => "render thread".to_string(),
            _ => name,
        });
        threads.len() as u32 - 1
    };
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// A system inside until dropped, by a panic too.
struct Inside<'a>(&'a Slot);

impl Slot {
    /// Marked until the guard is dropped, or nothing while the marks are off.
    #[inline]
    fn mark(&self, what: u32) -> Option<Inside<'_>> {
        ON.load(Relaxed).then(|| self.enter(what))
    }

    fn enter(&self, what: u32) -> Inside<'_> {
        let depth = DEPTH.get() + 1;
        DEPTH.set(depth);
        self.now.store(depth.min(APPLYING - 1) | what | THREAD.with(|t| t << THREAD_SHIFT), Relaxed);
        Inside(self)
    }
}

impl Drop for Inside<'_> {
    fn drop(&mut self) {
        self.0.now.store(0, Relaxed);
        DEPTH.set(DEPTH.get() - 1);
    }
}

/// The deepest marked system of each thread that runs one: `main thread in PostUpdate:
/// <system>`, or `… applying the commands of <system>`.
pub fn running() -> Vec<String> {
    let slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let threads = THREADS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut deepest: Vec<Option<(u32, String)>> = vec![None; threads.len()];
    for slot in slots.iter() {
        let now = slot.now.load(Relaxed);
        let depth = now & (APPLYING - 1);
        let thread = (now >> THREAD_SHIFT) as usize;
        if depth == 0 || thread >= threads.len() || deepest[thread].as_ref().is_some_and(|(d, _)| *d >= depth) {
            continue;
        }
        let what = if now & APPLYING != 0 { "applying the commands of " } else { "" };
        deepest[thread] = Some((depth, format!("{} in {}: {what}{}", threads[thread], slot.schedule, slot.name)));
    }
    deepest.into_iter().flatten().map(|(_, line)| line).collect()
}

/// A system that notes when it runs, while [`ON`]; everything else is the system's own.
struct Marked {
    system: ScheduleSystem,
    slot: Arc<Slot>,
}

impl System for Marked {
    type In = ();
    type Out = ();

    fn name(&self) -> DebugName {
        self.system.name()
    }

    fn system_type(&self) -> TypeId {
        self.system.system_type()
    }

    fn flags(&self) -> SystemStateFlags {
        self.system.flags()
    }

    unsafe fn run_unsafe(&mut self, input: SystemIn<'_, Self>, world: UnsafeWorldCell) -> Result<(), RunSystemError> {
        let _inside = self.slot.mark(0);
        // SAFETY: the caller keeps `System::run_unsafe`'s rules for the access `initialize`
        // gave, which is the wrapped system's own; this touches nothing of the world.
        unsafe { self.system.run_unsafe(input, world) }
    }

    fn apply_deferred(&mut self, world: &mut World) {
        let _inside = self.slot.mark(APPLYING);
        self.system.apply_deferred(world);
    }

    fn queue_deferred(&mut self, world: DeferredWorld) {
        self.system.queue_deferred(world);
    }

    fn initialize(&mut self, world: &mut World) -> SystemAccess {
        self.system.initialize(world)
    }

    fn check_change_tick(&mut self, check: CheckChangeTicks) {
        self.system.check_change_tick(check);
    }

    fn default_system_sets(&self) -> Vec<InternedSystemSet> {
        self.system.default_system_sets()
    }

    fn get_last_run(&self) -> Tick {
        self.system.get_last_run()
    }

    fn set_last_run(&mut self, last_run: Tick) {
        self.system.set_last_run(last_run);
    }
}

/// [`wrap`] the systems of `world` when `NVF_SYSTEM_MARKS` asks for marks. How many were.
pub fn install(world: &mut World) -> usize {
    if *WHEN == When::Never {
        return 0;
    }
    wrap(world)
}

/// Wrap every system of `world`'s schedules, before any of them has run (a schedule that has
/// is left as it is). How many were.
fn wrap(world: &mut World) -> usize {
    let Some(mut schedules) = world.get_resource_mut::<Schedules>() else { return 0 };
    let mut slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let before = slots.len();
    for (_, schedule) in schedules.iter_mut() {
        let label = format!("{:?}", schedule.label());
        let systems = &mut schedule.graph_mut().systems;
        if systems.is_initialized() {
            continue;
        }
        let keys: Vec<_> = systems.iter().map(|(key, ..)| key).collect();
        for key in keys {
            let Some(node) = systems.get_mut(key) else { continue };
            let slot = Arc::new(Slot { schedule: label.clone(), name: node.name().to_string(), now: AtomicU32::new(0) });
            // Out of its node for the moment it takes to put it in the new one.
            let old = std::mem::replace(node, SystemWithAccess::new(Box::new(IntoSystem::into_system(|| {}))));
            *node = SystemWithAccess::new(Box::new(Marked { system: Box::new(old), slot: slot.clone() }));
            slots.push(slot);
        }
    }
    slots.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};

    #[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
    struct Outer;
    #[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
    struct Inner;
    #[derive(Resource, Default)]
    struct Seen(Vec<String>);
    #[derive(Component)]
    struct Spawned;

    /// For the tests that need the marks on or change them: one flag for the process.
    static FLAG: Mutex<()> = Mutex::new(());

    /// The flag to one test, on, and on again after it.
    struct Flag {
        _held: std::sync::MutexGuard<'static, ()>,
    }

    fn flag() -> Flag {
        let held = FLAG.lock().unwrap_or_else(PoisonError::into_inner);
        ON.store(true, Relaxed);
        Flag { _held: held }
    }

    impl Drop for Flag {
        fn drop(&mut self) {
            ON.store(true, Relaxed);
        }
    }

    /// This thread's line only: other tests run marked systems beside this one.
    fn here() -> Vec<String> {
        let me = std::thread::current().name().unwrap().to_string();
        running().into_iter().filter(|l| l.starts_with(&format!("{me} in "))).collect()
    }

    fn looks(mut seen: ResMut<Seen>, mut commands: Commands) {
        seen.0.extend(here());
        commands.queue(|world: &mut World| {
            let line = here();
            world.resource_mut::<Seen>().0.extend(line);
            world.spawn(Spawned);
        });
    }

    fn runs_inner(world: &mut World) {
        world.run_schedule(Inner);
        let line = here();
        world.resource_mut::<Seen>().0.extend(line);
    }

    #[derive(Resource, Default)]
    struct Order(Vec<&'static str>);

    /// Both schedules on one thread, as the game's (main.rs `SingleThreadedSchedulesPlugin`).
    fn world_with_schedules() -> World {
        let mut world = World::new();
        let mut schedules = Schedules::default();
        for mut schedule in [Schedule::new(Outer), Schedule::new(Inner)] {
            schedule.set_executor(SingleThreadedExecutor::new());
            schedules.insert(schedule);
        }
        world.insert_resource(schedules);
        world.init_resource::<Seen>();
        world.init_resource::<Order>();
        world
    }

    #[test]
    fn the_deepest_system_of_a_thread_is_named_and_whether_its_commands_are_applied() {
        let _flag = flag();
        let mut world = world_with_schedules();
        let mut schedules = world.resource_mut::<Schedules>();
        schedules.add_systems(Outer, runs_inner);
        schedules.add_systems(Inner, looks);
        assert_eq!(wrap(&mut world), 2);
        world.run_schedule(Outer);
        let me = std::thread::current().name().unwrap().to_string();
        let path = "nvforever::system_marks::tests";
        let seen = &world.resource::<Seen>().0;
        assert_eq!(
            *seen,
            [
                format!("{me} in Inner: {path}::looks"),
                format!("{me} in Inner: applying the commands of {path}::looks"),
                format!("{me} in Outer: {path}::runs_inner"),
            ],
            "the system, its commands, and the one around them again once they ended"
        );
        assert!(here().is_empty(), "nothing runs any more");
        assert_eq!(world.query::<&Spawned>().iter(&world).count(), 1, "the commands were applied");
    }

    /// `Outer` runs `Inner` and looks after it; `Inner`'s one system turns the marks to `to`
    /// and looks, and so do its commands.
    fn turned_inside(from: bool, to: bool) -> (World, Vec<String>) {
        let mut world = world_with_schedules();
        let mut schedules = world.resource_mut::<Schedules>();
        schedules.add_systems(Outer, runs_inner);
        schedules.add_systems(Inner, move |mut seen: ResMut<Seen>, mut commands: Commands| {
            ON.store(to, Relaxed);
            seen.0.push(here().join(" + "));
            commands.queue(|world: &mut World| {
                let line = here().join(" + ");
                world.resource_mut::<Seen>().0.push(line);
            });
        });
        wrap(&mut world);
        ON.store(from, Relaxed);
        world.run_schedule(Outer);
        let seen = std::mem::take(&mut world.resource_mut::<Seen>().0);
        (world, seen)
    }

    #[test]
    fn marks_turned_off_leave_no_name_behind() {
        let _flag = flag();
        let (mut world, seen) = turned_inside(true, false);
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen[0].contains(" in Inner: "), "it runs and is marked still: {seen:?}");
        assert!(seen[1].contains(" in Outer: "), "its mark is gone, its commands get none, the one around them still runs: {seen:?}");
        assert!(seen[2].contains(" in Outer: "), "{seen:?}");
        assert!(here().is_empty(), "both took their marks away, though the marks were off by then");
        assert_eq!(DEPTH.get(), 0);
        world.run_schedule(Outer);
        assert_eq!(world.resource::<Seen>().0, ["", ""], "off: nobody is marked, and runs_inner found no line to add");
        assert_eq!(DEPTH.get(), 0);
    }

    #[test]
    fn marks_turned_on_name_what_begins_then() {
        let _flag = flag();
        let (mut world, seen) = turned_inside(false, true);
        assert_eq!(seen.len(), 2, "runs_inner began unmarked and found no line to add: {seen:?}");
        assert_eq!(seen[0], "", "it began before the marks came on");
        assert!(seen[1].contains(" in Inner: applying the commands of "), "{seen:?}");
        assert!(here().is_empty());
        assert_eq!(DEPTH.get(), 0, "who did not go in does not come out");
        world.run_schedule(Outer);
        let seen = &world.resource::<Seen>().0;
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen[0].contains(" in Inner: ") && seen[2].contains(" in Outer: "), "{seen:?}");
    }

    #[test]
    fn nothing_is_marked_unless_asked_for() {
        for (value, when) in [(None, When::Never), (Some("1"), When::Always), (Some(" loads "), When::Loads), (Some("0"), When::Never), (Some(""), When::Never)] {
            assert_eq!(When::of(value), when, "{value:?}");
        }
        assert_eq!([true, false].map(|loads| When::Loads.marks(loads)), [true, false]);
        assert_eq!([true, false].map(|loads| When::Always.marks(loads)), [true, true]);
        assert_eq!([true, false].map(|loads| When::Never.marks(loads)), [false, false]);
        assert_eq!(When::Loads.unmarked(true), None);
        assert!(When::Loads.unmarked(false).unwrap().contains("NVF_SYSTEM_MARKS=1"));
        assert!(When::Never.unmarked(true).unwrap().contains("NVF_SYSTEM_MARKS=1"));
    }

    #[test]
    fn a_marked_schedule_keeps_its_order_conditions_and_change_detection() {
        #[derive(Resource, Default)]
        struct Value(u32);
        fn first(mut o: ResMut<Order>, mut commands: Commands) {
            o.0.push("first");
            commands.spawn(Spawned);
        }
        // Sees what `first` spawned: the commands applied between them (`ApplyDeferred`).
        fn second(mut o: ResMut<Order>, spawned: Query<(), Added<Spawned>>) {
            o.0.push(if spawned.is_empty() { "second, nothing new" } else { "second" });
        }
        fn never(mut o: ResMut<Order>) {
            o.0.push("never");
        }
        fn changed(mut o: ResMut<Order>, v: Res<Value>) {
            o.0.push(if v.is_changed() { "changed" } else { "same" });
        }
        let mut world = world_with_schedules();
        world.init_resource::<Value>();
        world.resource_mut::<Schedules>().add_systems(Outer, (first, second, never.run_if(|| false), changed).chain());
        assert_eq!(wrap(&mut world), 4);
        world.run_schedule(Outer);
        world.run_schedule(Outer);
        world.resource_mut::<Value>().0 += 1;
        world.run_schedule(Outer);
        assert_eq!(world.resource::<Order>().0, ["first", "second", "changed", "first", "second", "same", "first", "second", "changed"]);
        assert_eq!(wrap(&mut world), 0, "a schedule that has run is left as it is");
    }

    #[test]
    fn a_panic_ends_the_mark() {
        let _flag = flag();
        let mut world = world_with_schedules();
        world.resource_mut::<Schedules>().add_systems(Outer, || panic!("on purpose"));
        wrap(&mut world);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| world.run_schedule(Outer)));
        assert!(run.is_err());
        assert!(here().is_empty());
        assert_eq!(DEPTH.get(), 0);
    }
}
