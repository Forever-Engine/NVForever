//! Exercise the real application parser alongside the extracted benchmark driver.
use crate::benchmark::{presets, sweep, Overlay, Process, QualityArg, SettingsSource};
use crate::{graphics::Preset, Args};
use clap::{Parser, ValueEnum};

#[test]
fn benchmark_parser_enforces_mode_and_presets() {
    let parse = |opts: &[&str]| {
        let line = std::iter::once("nvforever")
            .chain(opts.iter().copied())
            .map(String::from)
            .collect();
        Args::try_parse_from(crate::with_default_mode(line))
    };
    let args = parse(&["--benchmark=all", "--benchmark-presets", "vanilla,enhanced"]).unwrap();
    assert!(!args.play && !args.menu);
    assert_eq!(
        presets(&(&args).into()).unwrap(),
        [Preset::Vanilla, Preset::Enhanced]
    );
    assert_eq!(args.benchmark_process, None);
    let duplicate = parse(&[
        "--benchmark",
        "all",
        "--benchmark-presets",
        "vanilla,vanilla",
    ])
    .unwrap();
    assert!(presets(&(&duplicate).into()).is_err());
    assert!(parse(&["--benchmark", "all", "--auto-fly", "4000"]).is_err());
    assert!(
        !parse(&["--benchmark-compare", "left.json", "right.json"])
            .unwrap()
            .play
    );
    let shared = parse(&["--benchmark", "all", "--benchmark-process", "shared"]).unwrap();
    assert_eq!(shared.benchmark_process, Some(Process::Shared));
    // Without a mode on the line (the default mode adds --play, which --benchmark conflicts
    // with, and clap then drops the requirement), the option needs --benchmark.
    assert!(Args::try_parse_from(["nvforever", "--benchmark-process", "shared"]).is_err());
    assert!(parse(&["--benchmark", "all", "--benchmark-process", "warm"]).is_err());
    // #5090: the upload is asked for on a benchmark run only.
    assert!(
        parse(&["--benchmark", "all", "--benchmark-upload"])
            .unwrap()
            .benchmark_upload
    );
    assert!(!parse(&["--benchmark", "all"]).unwrap().benchmark_upload);
    assert!(Args::try_parse_from(["nvforever", "--benchmark-upload"]).is_err());
    // The look's source: flags unless asked; stored needs --benchmark like the others.
    assert_eq!(args.benchmark_settings, None);
    let stored = parse(&["--benchmark", "all", "--benchmark-settings", "stored"]).unwrap();
    assert_eq!(stored.benchmark_settings, Some(SettingsSource::Stored));
    let flags = parse(&["--benchmark", "all", "--benchmark-settings=flags"]).unwrap();
    assert_eq!(flags.benchmark_settings, Some(SettingsSource::Flags));
    assert!(parse(&["--benchmark", "all", "--benchmark-settings", "ini"]).is_err());
    assert!(Args::try_parse_from(["nvforever", "--benchmark-settings", "stored"]).is_err());
    // #5086: the overlay is on unless asked off; the option needs --benchmark too.
    assert_eq!(args.benchmark_overlay, None);
    assert_eq!(args.benchmark_overlay.unwrap_or_default(), Overlay::On);
    let off = parse(&["--benchmark", "all", "--benchmark-overlay", "off"]).unwrap();
    assert_eq!(off.benchmark_overlay, Some(Overlay::Off));
    let on = parse(&["--benchmark", "all", "--benchmark-overlay=on"]).unwrap();
    assert_eq!(on.benchmark_overlay, Some(Overlay::On));
    assert!(parse(&["--benchmark", "all", "--benchmark-overlay", "graph"]).is_err());
    assert!(Args::try_parse_from(["nvforever", "--benchmark-overlay", "off"]).is_err());
}

/// #5085: `--benchmark-quality` takes one preset by the names the Quality row shows,
/// `veryhigh` as `very-high`, and needs `--benchmark`.
#[test]
fn benchmark_parser_requires_a_benchmark_for_quality() {
    let parse = |opts: &[&str]| {
        let line = std::iter::once("nvforever")
            .chain(opts.iter().copied())
            .map(String::from)
            .collect();
        Args::try_parse_from(crate::with_default_mode(line))
    };
    assert_eq!(
        parse(&["--benchmark", "all"]).unwrap().benchmark_quality,
        None
    );
    let very = parse(&["--benchmark", "all", "--benchmark-quality", "very-high"]).unwrap();
    let alias = parse(&["--benchmark", "all", "--benchmark-quality=veryhigh"]).unwrap();
    assert_eq!(very.benchmark_quality, Some(QualityArg::VeryHigh));
    assert_eq!(alias.benchmark_quality, very.benchmark_quality);
    assert!(parse(&["--benchmark", "all", "--benchmark-quality", "ultra"]).is_err());
    assert!(
        parse(&["--benchmark", "all", "--benchmark-quality", "low,high"]).is_err(),
        "one preset a run"
    );
    assert!(Args::try_parse_from(["nvforever", "--benchmark-quality", "low"]).is_err());
    // Each value: its own name on the command line, and the Quality row's name and file
    // (quality.rs), so a renamed preset fails here.
    let all = [
        QualityArg::Low,
        QualityArg::Medium,
        QualityArg::High,
        QualityArg::VeryHigh,
        QualityArg::SteamDeck,
    ];
    for q in all {
        let parsed = parse(&["--benchmark", "all", "--benchmark-quality", q.arg()]).unwrap();
        assert_eq!(parsed.benchmark_quality, Some(q));
        assert_eq!(q.to_possible_value().unwrap().get_name(), q.arg());
    }
}

#[test]
fn benchmark_parser_enforces_sweep_conflicts() {
    use sweep::{Baseline, Mode};
    let parse = |opts: &[&str]| {
        let line = std::iter::once("nvforever")
            .chain(opts.iter().copied())
            .map(String::from)
            .collect();
        crate::Args::try_parse_from(crate::with_default_mode(line))
    };
    let bare = parse(&["--benchmark-sweep", "--benchmark-sweep-plan"]).unwrap();
    assert_eq!(
        bare.benchmark_sweep,
        Some(Mode::Short),
        "short when given bare"
    );
    assert!(
        bare.benchmark_sweep_plan && !bare.play && !bare.menu,
        "a mode of its own"
    );
    assert_eq!(bare.benchmark_sweep_baseline, None);
    let long = parse(&[
        "--benchmark-sweep",
        "long",
        "--benchmark-sweep-baseline",
        "stored",
    ])
    .unwrap();
    assert_eq!(long.benchmark_sweep, Some(Mode::Long));
    assert_eq!(long.benchmark_sweep_baseline, Some(Baseline::Stored));
    assert_eq!(
        parse(&["--benchmark-sweep=long"]).unwrap().benchmark_sweep,
        Some(Mode::Long)
    );
    assert!(parse(&["--benchmark-sweep", "medium"]).is_err());
    assert!(parse(&["--benchmark-sweep", "--benchmark-sweep-baseline", "ini"]).is_err());
    assert!(parse(&["--benchmark-sweep", "--play"]).is_err());
    // What --benchmark refuses is refused here, by the option typed, not in the child.
    for given in [
        &["--cell", "Goodsprings"][..],
        &["--world", "WastelandNV"],
        &["--hour", "12"],
        &["--run-seconds", "20"],
        &["--weather", "NVWastelandClear"],
    ] {
        let line: Vec<&str> = ["--benchmark-sweep", "--benchmark-sweep-plan"]
            .into_iter()
            .chain(given.iter().copied())
            .collect();
        let refused = parse(&line)
            .err()
            .unwrap_or_else(|| panic!("{given:?} taken with the sweep"));
        assert_eq!(
            refused.kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{given:?}"
        );
    }
    // Without a mode on the line the default mode's --play makes clap drop `requires`
    // (main.rs refuses them itself); on the bare line clap's own rule holds.
    assert!(crate::Args::try_parse_from(["nvforever", "--benchmark-sweep-plan"]).is_err());
    assert!(
        crate::Args::try_parse_from(["nvforever", "--benchmark-sweep-baseline", "stored"]).is_err()
    );
    // The long run is planned only: measuring it is refused before any process starts.
    let measure = parse(&["--benchmark-sweep", "long"]).unwrap();
    let refused = sweep::run(&(&measure).into(), &[]).unwrap_err();
    assert!(refused.contains("long is not measured yet"), "{refused}");
    let out = parse(&["--benchmark-sweep", "--benchmark-out", "somewhere"]).unwrap();
    assert!(
        out.benchmark_out.is_some(),
        "--benchmark-out goes with a sweep"
    );
    let with_scene = parse(&[
        "--benchmark-sweep",
        "--benchmark-sweep-plan",
        "--benchmark",
        "all",
    ])
    .unwrap();
    assert!(sweep::run(&(&with_scene).into(), &[])
        .unwrap_err()
        .contains("leave out --benchmark"));
    let limited = parse(&["--benchmark-sweep", "--benchmark-sweep-rows", "bloom,fog"]).unwrap();
    assert_eq!(limited.benchmark_sweep_rows, ["bloom", "fog"]);
    // A key the sweep does not take is refused before any process starts.
    let misspelt = parse(&["--benchmark-sweep", "--benchmark-sweep-rows", "bloom,blom"]).unwrap();
    let refused = sweep::run(&(&misspelt).into(), &[]).unwrap_err();
    assert!(
        refused.starts_with("--benchmark-sweep-rows: blom is no row the sweep takes"),
        "{refused}"
    );
}

#[test]
fn scene_overrides_follow_the_scene_and_are_undone_for_the_next() {
    crate::benchmark::graphics_tests::scene_overrides_follow_the_scene_and_are_undone_for_the_next(crate::graphics::Graphics::preset(Preset::Enhanced));
}

#[test]
fn stored_settings_leave_the_players_rows_standing_in_every_scene() {
    crate::benchmark::graphics_tests::stored_settings_leave_the_players_rows_standing_in_every_scene(crate::graphics::Graphics::preset(Preset::Enhanced));
}
