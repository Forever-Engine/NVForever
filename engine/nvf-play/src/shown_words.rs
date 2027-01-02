//! Hands the running code mods' words (`fnv_game::shown_words`; docs/codemods/api-0.4.md,
//! "Shown words") to the fonts (`fnv_util::shown_words`). A load gives the game a new state,
//! which knows of no mod until its mods have started: the words stay over the loading screen
//! and the main menu, and go once a game has run without them for a moment [design].

use crate::loading::Loading;
use crate::script::ScriptState;
use bevy::prelude::*;
use bevy::time::Real;
use fnv_util::shown_words;

/// How long a game runs with no mod's words before the last ones go, seconds.
const LINGER: f32 = 1.0;

pub struct ShownWordsPlugin;

impl Plugin for ShownWordsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, sync.in_set(crate::PlaySet::Input));
    }
}

/// What to do with the words shown before.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// Show the game's mods' own.
    Take,
    Keep,
    Clear,
}

/// `waited`: how long the game has had none, seconds; `held`: whether nothing is known of the
/// mods yet (no game, or a loading screen is up).
fn step(any: bool, held: bool, waited: &mut f32, dt: f32) -> Step {
    if any || held {
        *waited = 0.0;
        return if any { Step::Take } else { Step::Keep };
    }
    *waited += dt;
    if *waited >= LINGER {
        Step::Clear
    } else {
        Step::Keep
    }
}

fn sync(script: Option<Res<ScriptState>>, loading: Option<Res<Loading>>, time: Option<Res<Time<Real>>>, mut waited: Local<f32>) {
    let words = script.as_ref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game.gaps.shown_words);
    let any = words.is_some_and(|w| w.rules().next().is_some());
    let held = words.is_none() || loading.is_some_and(|l| l.active());
    let rules = match step(any, held, &mut waited, time.map_or(0.0, |t| t.delta_secs())) {
        Step::Keep => return,
        Step::Clear => Vec::new(),
        Step::Take => {
            let Some(words) = words.filter(|w| !shown_words::are(w.rules())) else { return };
            words.rules().cloned().collect()
        }
    };
    let n = rules.len();
    if shown_words::set(rules) {
        info!("shown words: {n} replacements from code mods");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_stay_over_a_load_and_go_with_the_mod() {
        let mut waited = 0.0;
        assert_eq!(step(true, false, &mut waited, 0.5), Step::Take);
        // A load: no mod yet, the screen up for long.
        for _ in 0..10 {
            assert_eq!(step(false, true, &mut waited, 0.5), Step::Keep);
        }
        // The game runs and its mod starts in time.
        assert_eq!(step(false, false, &mut waited, 0.5), Step::Keep);
        assert_eq!(step(true, false, &mut waited, 0.5), Step::Take);
        // The mod is switched off.
        assert_eq!(step(false, false, &mut waited, 0.5), Step::Keep);
        assert_eq!(step(false, false, &mut waited, 0.5), Step::Clear);
    }
}
