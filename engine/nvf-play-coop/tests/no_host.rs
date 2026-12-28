//! `nvf-play-coop` sits above `nvf-play` and below `nvforever`:
//! - `nvf-play-coop` has ZERO dependency path to `nvforever`
//! - `nvf-play` has ZERO dependency path to `nvf-play-coop`
//! Verified directly from the engine workspace's `Cargo.lock`.

use std::collections::{BTreeMap, BTreeSet};

fn packages(lock: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut name = String::new();
    let mut in_deps = false;
    for line in lock.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            in_deps = false;
        } else if let Some(n) = line.strip_prefix("name = \"") {
            name = n.trim_end_matches('"').to_owned();
            out.entry(name.clone()).or_default();
        } else if line == "dependencies = [" {
            in_deps = true;
        } else if line == "]" {
            in_deps = false;
        } else if in_deps {
            let dep = line
                .trim_matches(|c| c == '"' || c == ',')
                .split(' ')
                .next()
                .unwrap_or_default();
            out.entry(name.clone()).or_default().push(dep.to_owned());
        }
    }
    out
}

fn reachable(packages: &BTreeMap<String, Vec<String>>, from: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![from.to_owned()];
    while let Some(p) = todo.pop() {
        for dep in packages.get(&p).into_iter().flatten() {
            if seen.insert(dep.clone()) {
                todo.push(dep.clone());
            }
        }
    }
    seen
}

#[test]
fn nvf_play_coop_stays_off_nvforever_and_above_nvf_play() {
    let lock =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock")).unwrap();
    let packages = packages(&lock);
    assert!(
        packages.contains_key("nvf-play-coop")
            && packages.contains_key("nvf-play")
            && packages.contains_key("nvforever"),
        "the lock file was not read"
    );

    let under_coop = reachable(&packages, "nvf-play-coop");
    assert!(
        under_coop.contains("nvf-play") && under_coop.contains("nvf-coop"),
        "nvf-play-coop dependencies were not read: {under_coop:?}"
    );
    assert!(
        !under_coop.contains("nvforever"),
        "nvf-play-coop must not depend on nvforever"
    );

    let under_play = reachable(&packages, "nvf-play");
    assert!(
        under_play.contains("nvf-base") && under_play.contains("bevy"),
        "nvf-play dependencies were not read: {under_play:?}"
    );
    assert!(
        !under_play.contains("nvf-play-coop"),
        "nvf-play must not depend on nvf-play-coop"
    );

    // Canary: verify the reader sees `nvf-play-coop` under `nvforever`.
    assert!(
        reachable(&packages, "nvforever").contains("nvf-play-coop"),
        "nvforever must depend on nvf-play-coop"
    );
}
