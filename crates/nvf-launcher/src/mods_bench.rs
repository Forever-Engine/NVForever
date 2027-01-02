//! Synthetic large-mod-list measurement aid for the launcher's Mods page data path and per-frame
//! row preparation cost (MO2 parity plan X3, #7235).
//!
//! Creates an in-temp synthetic launcher home at runtime (no game data or binary art committed),
//! times the scan, conflict calculation, and per-frame row preparation stages, and cleans up on
//! drop.

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use std::collections::HashMap;

use eframe::egui;
use fnv_install::mod_order::{self, ModLine};
use fnv_install::EngineHome;

use crate::app::scan::scan;
use crate::app::{clash_notes, conflict_counts, load_mod_rows, shared_paths_text};
use crate::launch::{check_command_line, command_line_units, WINDOWS_COMMAND_LINE_MAX};
use crate::modlist;
use crate::mods_table::{self, ModRowCache, ModTableState};

/// Synthetic 24-byte `TES4` header stub (magic + zeroed header fields, zero masters) so
/// `plugins_in_tree` finds realistic `.esp` entries without shipping any game data.
const SYNTHETIC_ESP_HEADER: [u8; 24] = [
    b'T', b'E', b'S', b'4', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// Timings and counts collected by [`measure_home`].
#[derive(Clone, Debug)]
pub(crate) struct BenchReport {
    pub(crate) row_count: usize,
    pub(crate) mod_count: usize,
    pub(crate) enabled_mod_count: usize,
    pub(crate) separator_count: usize,
    pub(crate) total_files: usize,
    pub(crate) total_plugins: usize,
    pub(crate) notes_present: usize,
    pub(crate) clashing_mods: usize,
    pub(crate) clash_pairs: usize,
    pub(crate) mod_order_read: Duration,
    pub(crate) folder_scan: Duration,
    pub(crate) stage1_scan_total: Duration,
    pub(crate) stage2_clash_notes: Duration,
    pub(crate) stage3_folder_kind: Duration,
    pub(crate) stage3_conflict_counts: Duration,
    pub(crate) stage3_shared_paths: Duration,
    pub(crate) stage3_priority_col: Duration,
    pub(crate) stage3_frame_prep_total: Duration,
}

impl BenchReport {
    /// Human-readable multi-line summary for `--nocapture` output.
    pub(crate) fn format_summary(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let us_per_mod = |d: Duration| {
            if self.mod_count == 0 {
                0.0
            } else {
                d.as_secs_f64() * 1_000_000.0 / self.mod_count as f64
            }
        };
        format!(
            concat!(
                "=== Launcher Mods Page Benchmark (X3) ===\n",
                "Fixture: {} rows ({} mods, {} enabled, {} separators), {} files, {} plugins, {} notes\n",
                "Clashes: {} clashing mods, {} clash pairs\n",
                "Stage 1 (mod-order.txt + folder scan): {:.2} ms total\n",
                "  - load_mod_rows (read_dir + mod-order.txt reconcile): {:.2} ms\n",
                "  - refresh_plugin_notes folder scan:                   {:.2} ms ({:.1} us/mod)\n",
                "Stage 2 (clash_notes across enabled mods):              {:.2} ms\n",
                "Stage 3 (per-frame row prep, all visible rows):         {:.2} ms total ({:.1} us/mod)\n",
                "  - modlist::folder_kind:                               {:.2} ms\n",
                "  - conflict_counts:                                    {:.2} ms\n",
                "  - shared_paths (called per row in context menu prep): {:.2} ms\n",
                "  - priority column O(N^2) scan (when enabled):         {:.2} ms\n",
            ),
            self.row_count,
            self.mod_count,
            self.enabled_mod_count,
            self.separator_count,
            self.total_files,
            self.total_plugins,
            self.notes_present,
            self.clashing_mods,
            self.clash_pairs,
            ms(self.stage1_scan_total),
            ms(self.mod_order_read),
            ms(self.folder_scan),
            us_per_mod(self.folder_scan),
            ms(self.stage2_clash_notes),
            ms(self.stage3_frame_prep_total),
            us_per_mod(self.stage3_frame_prep_total),
            ms(self.stage3_folder_kind),
            ms(self.stage3_conflict_counts),
            ms(self.stage3_shared_paths),
            ms(self.stage3_priority_col),
        )
    }
}

/// Builds a synthetic launcher home under `root` with `mod_count` mod folders, separators every
/// 50 mods in `mod-order.txt`, loose files (unique and overlapping shared paths for real
/// `clash_notes` work), periodic `.esp` header stubs for `plugins_in_tree`, and `mod-meta`
/// notes on a subset.
pub(crate) fn build_synthetic_home(root: &Path, mod_count: usize) -> Result<(), String> {
    let mods_dir = root.join("mods");
    let meta_dir = root.join("mod-meta");
    std::fs::create_dir_all(&mods_dir).map_err(|e| format!("{}: {e}", mods_dir.display()))?;
    std::fs::create_dir_all(&meta_dir).map_err(|e| format!("{}: {e}", meta_dir.display()))?;

    let mut rows: Vec<ModLine> = Vec::with_capacity(mod_count + mod_count / 50 + 1);
    for i in 0..mod_count {
        if i % 50 == 0 {
            rows.push(ModLine::divider(format!("Group {:02}", i / 50)));
        }
        let name = format!("Mod_{i:04}");
        let on = i % 10 != 9;
        rows.push(ModLine::module(name.clone(), on));

        let folder = mods_dir.join(&name);
        let group = i / 50;

        // Unique loose files per mod across common Data subfolders.
        write_stub(&folder.join("meshes").join(&name).join("item_0.nif"), b"stub-mesh")?;
        write_stub(&folder.join("textures").join(&name).join("tex_0.dds"), b"stub-tex")?;
        write_stub(&folder.join("scripts").join(&name).join("script_0.txt"), b"stub-script")?;
        write_stub(&folder.join("config").join(&name).join("settings.ini"), b"[Main]\nval=1\n")?;

        // Overlapping shared paths within each 50-mod group and across the full list so
        // clash_notes builds multi-mod winner/loser chains.
        write_stub(
            &folder
                .join("meshes")
                .join("shared")
                .join(format!("group_{group:02}"))
                .join(format!("mesh_{}.nif", i % 3)),
            b"shared-mesh",
        )?;
        write_stub(
            &folder
                .join("textures")
                .join("shared")
                .join(format!("group_{group:02}"))
                .join(format!("tex_{}.dds", i % 4)),
            b"shared-tex",
        )?;
        write_stub(
            &folder.join("textures").join("shared").join("common").join(format!("atlas_{}.dds", i % 25)),
            b"common-tex",
        )?;
        write_stub(
            &folder.join("config").join("shared").join(format!("common_{}.ini", i % 5)),
            b"[Shared]\nval=1\n",
        )?;

        // MO2-style meta.ini at top of folder (ignored by mod_file_keys and folder_type).
        if i % 100 != 99 {
            write_stub(&folder.join("meta.ini"), b"[General]\nversion=1.0\n")?;
        }

        // Periodic synthetic .esp stub for plugins_in_tree.
        if i % 4 == 0 {
            write_stub(&folder.join(format!("{name}.esp")), &SYNTHETIC_ESP_HEADER)?;
        }

        // Periodic mod-meta/<mod>/note.txt.
        if i % 5 == 0 {
            write_stub(&meta_dir.join(&name).join("note.txt"), b"Synthetic mod note for benchmark.\n")?;
        }
    }

    let order_text = mod_order::modlist_text(&rows);
    let order_path = root.join("mod-order.txt");
    std::fs::write(&order_path, order_text).map_err(|e| format!("{}: {e}", order_path.display()))?;
    Ok(())
}

fn write_stub(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Measures the three Mods page data stages against an existing launcher home at `root`
/// (read-only: never modifies `root`).
pub(crate) fn measure_home(root: &Path) -> BenchReport {
    // Stage 1a: read mod-order.txt and reconcile with mods/ folders (the app's own code).
    let home = EngineHome::new(root.to_path_buf());
    let t0 = Instant::now();
    let mod_rows = load_mod_rows(&home);
    let mod_order_read = t0.elapsed();

    // Stage 1b: the folder scan of `App::refresh_plugin_notes` (the app's own code; the
    // synthetic home has no game, so `data_plugins` stays empty, as a scan without one).
    let t1 = Instant::now();
    let names: Vec<String> = mod_rows.iter().filter(|r| !r.separator).map(|r| r.name.clone()).collect();
    let scan = scan(&home, None, &names, false);
    let folder_scan = t1.elapsed();
    let stage1_scan_total = mod_order_read + folder_scan;
    let folder_files: HashMap<String, Vec<String>> =
        scan.folders.iter().map(|(name, folder)| (name.clone(), folder.files.clone())).collect();
    let total_files = folder_files.values().map(Vec::len).sum();
    let total_plugins = scan.folders.values().map(|folder| folder.plugins.len()).sum();
    let notes_present = scan.folders.values().filter(|folder| !folder.note.is_empty()).count();
    black_box(&scan);

    // Stage 2: clash_notes across all enabled mods (`App::recompute_clashes`).
    let t2 = Instant::now();
    let clash_rows: Vec<(String, bool)> = mod_rows.iter().map(|r| (r.name.clone(), r.on)).collect();
    let clashes = clash_notes(&clash_rows, &folder_files);
    let stage2_clash_notes = t2.elapsed();

    // Stage 3: the per-row work `mods_page` does each frame for every row.
    let t3_kind = Instant::now();
    for row in &mod_rows {
        if row.separator {
            continue;
        }
        let warning = modlist::folder_kind(folder_files.get(&row.name).map(Vec::as_slice).unwrap_or(&[]));
        black_box(warning);
    }
    let stage3_folder_kind = t3_kind.elapsed();

    let t3_counts = Instant::now();
    for row in &mod_rows {
        if row.separator {
            continue;
        }
        let counts = clashes.get(&row.name).map(|notes| conflict_counts(notes)).unwrap_or((0, 0, 0, 0));
        black_box(counts);
    }
    let stage3_conflict_counts = t3_counts.elapsed();

    let t3_shared = Instant::now();
    for row in &mod_rows {
        if row.separator {
            continue;
        }
        let shared = shared_paths_text(&clashes, &row.name);
        black_box(shared);
    }
    let stage3_shared_paths = t3_shared.elapsed();

    let t3_prio = Instant::now();
    for (i, row) in mod_rows.iter().enumerate() {
        if row.separator {
            continue;
        }
        let real_at = mod_rows.iter().take(i + 1).filter(|r| !r.separator).count();
        let prio = modlist::priority(real_at.saturating_sub(1));
        black_box(prio);
    }
    let stage3_priority_col = t3_prio.elapsed();

    let stage3_frame_prep_total =
        stage3_folder_kind + stage3_conflict_counts + stage3_shared_paths + stage3_priority_col;

    let separator_count = mod_rows.iter().filter(|r| r.separator).count();
    let mod_count = mod_rows.len() - separator_count;
    let enabled_mod_count = mod_rows.iter().filter(|r| !r.separator && r.on).count();
    let clashing_mods = clashes.len();
    let clash_pairs = clashes.values().map(Vec::len).sum();

    BenchReport {
        row_count: mod_rows.len(),
        mod_count,
        enabled_mod_count,
        separator_count,
        total_files,
        total_plugins,
        notes_present,
        clashing_mods,
        clash_pairs,
        mod_order_read,
        folder_scan,
        stage1_scan_total,
        stage2_clash_notes,
        stage3_folder_kind,
        stage3_conflict_counts,
        stage3_shared_paths,
        stage3_priority_col,
        stage3_frame_prep_total,
    }
}

/// RAII temporary folder in `std::env::temp_dir()`, removed on drop.
struct TempBenchDir {
    path: PathBuf,
}

impl TempBenchDir {
    fn new(tag: &str) -> Result<Self, String> {
        let base = std::env::temp_dir();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = base.join(format!("nvf-mods-bench-{tag}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempBenchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Cached + virtualized Mods table timings collected by [`measure_virtualized_table`].
#[derive(Clone, Debug)]
pub(crate) struct CachedBenchReport {
    pub(crate) row_count: usize,
    pub(crate) rendered_rows: usize,
    pub(crate) cache_rebuild: Duration,
    pub(crate) visible_pass: Duration,
    pub(crate) run_ui_avg: Duration,
    pub(crate) frames: usize,
}

impl CachedBenchReport {
    pub(crate) fn format_summary(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        format!(
            concat!(
                "=== Virtualized Mods Table (X4a) ===\n",
                "Rows: {} total, {} rendered per frame at 1180x760\n",
                "ModRowCache::rebuild (O(N)):         {:.3} ms\n",
                "visible_indices + display_order:     {:.3} ms\n",
                "egui::Context::run_ui avg ({}f):     {:.3} ms/frame\n",
            ),
            self.row_count,
            self.rendered_rows,
            ms(self.cache_rebuild),
            ms(self.visible_pass),
            self.frames,
            ms(self.run_ui_avg),
        )
    }
}

/// Measures `ModRowCache::rebuild`, single-pass `visible_indices` + `display_order`, and the
/// average per-frame cost of headless `egui::Context::run_ui` rendering `render_virtual_table`
/// at `1180x760` (1 warmup frame + `frames` timed frames).
pub(crate) fn measure_virtualized_table(rows: &[ModLine], frames: usize) -> CachedBenchReport {
    let t_cache = Instant::now();
    let cache = ModRowCache::rebuild(rows, |i, _| {
        let tag = if i % 3 == 0 { "ui, core" } else { "textures" };
        let kind = if i % 4 == 0 { "Textures" } else { "Meshes" };
        let clash = (i % 5, i % 3);
        let compat = if i % 10 == 0 { (2u8, "Partial (DLL)") } else { (8u8, "Untested") };
        mods_table::RowCacheInput {
            joined_tags: tag.to_string(),
            folder_kind: kind,
            clash_counts: clash,
            compat_rank: compat.0,
            compat_badge: compat.1.to_string(),
            plugin_count: usize::from(i % 4 == 0),
            ..mods_table::RowCacheInput::default()
        }
    });
    let cache_rebuild = t_cache.elapsed();
    black_box(&cache);

    let t_vis = Instant::now();
    let vis = mods_table::visible_indices(rows, false, |_, _| true);
    let disp = mods_table::display_order(rows, &cache, &vis, None);
    let visible_pass = t_vis.elapsed();
    black_box(&disp);

    let ctx = egui::Context::default();
    let mut table = ModTableState::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 760.0));
    let mut rendered_rows = 0usize;

    let run_once = |ctx: &egui::Context, table: &mut ModTableState| -> usize {
        let mut count = 0usize;
        let out = ctx.run_ui(
            egui::RawInput { screen_rect: Some(screen), focused: true, ..Default::default() },
            |ui| {
                let res = mods_table::render_virtual_table(ui, "bench-virtual-table", table, &disp, None, |ui, _dp, idx, _cols| {
                    let row = &rows[idx];
                    let summary = &cache.rows[idx];
                    if row.separator {
                        ui.label(format!("{} ({})", row.name, summary.separator_group_count));
                    } else {
                        ui.label(&row.name);
                        ui.label(summary.folder_kind);
                        ui.label(&summary.joined_tags);
                        ui.label(format!("{}/{}", summary.clash_counts.0, summary.clash_counts.1));
                        ui.label(&summary.compat_badge);
                    }
                });
                count = res.rendered_range.len();
            },
        );
        out.drop_without_applying_deltas();
        count
    };

    // Warmup frame before timing.
    let _ = run_once(&ctx, &mut table);

    let timed = frames.max(1);
    let t_ui = Instant::now();
    for _ in 0..timed {
        rendered_rows = run_once(&ctx, &mut table);
    }
    let run_ui_avg = t_ui.elapsed() / timed as u32;

    CachedBenchReport {
        row_count: rows.len(),
        rendered_rows,
        cache_rebuild,
        visible_pass,
        run_ui_avg,
        frames: timed,
    }
}

/// Result of measuring Windows `CreateProcessW` 32,767-char `--mod-layer` limit for one path
/// layout profile (MO2 parity plan X0, #7235).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CmdLineThreshold {
    pub(crate) profile: &'static str,
    pub(crate) example_layer: String,
    pub(crate) max_mods: usize,
    pub(crate) units_at_max: usize,
    pub(crate) units_at_max_plus_1: usize,
    pub(crate) units_at_1800: usize,
}

impl CmdLineThreshold {
    pub(crate) fn format_row(&self) -> String {
        format!(
            "  - {:<34} max={:>4} mods (units={:>5}, +1={:>5}), @1800={:>6} units  e.g. {}",
            self.profile,
            self.max_mods,
            self.units_at_max,
            self.units_at_max_plus_1,
            self.units_at_1800,
            self.example_layer,
        )
    }
}

/// Formats `exe` and `mod_layers` into exact Windows-style UTF-16 command-line unit counts using
/// [`crate::launch::command_line_units`] and [`crate::launch::check_command_line`].
pub(crate) fn measure_windows_cmdline_thresholds() -> Vec<CmdLineThreshold> {
    let exe = Path::new(r"C:\Users\Player\AppData\Local\Programs\NVForever\nvforever.exe");
    let args: Vec<String> = Vec::new();

    let profiles: [(&'static str, &'static str, usize, bool); 4] = [
        (
            "localappdata + 30-char names",
            r"C:\Users\Player\AppData\Local\NVForever\mods",
            30,
            false,
        ),
        (
            "localappdata + 60-char names",
            r"C:\Users\Player\AppData\Local\NVForever\mods",
            60,
            false,
        ),
        (
            "short C:\\NVF + 30-char names",
            r"C:\NVF\mods",
            30,
            false,
        ),
        (
            "localappdata + Mod_0000 bench",
            r"C:\Users\Player\AppData\Local\NVForever\mods",
            0,
            true,
        ),
    ];

    profiles
        .into_iter()
        .map(|(profile, base, name_len, bench_names)| {
            let make_layer = |i: usize| -> PathBuf {
                let name = if bench_names {
                    format!("Mod_{i:04}")
                } else {
                    let prefix = format!("NexusMod_{i:04}_");
                    let pad = name_len.saturating_sub(prefix.len());
                    format!("{prefix}{}", "a".repeat(pad))
                };
                PathBuf::from(format!(r"{base}\{name}"))
            };

            let all_1800: Vec<PathBuf> = (0..1800).map(make_layer).collect();
            let mut max_mods = 0usize;
            for n in 1..=1800 {
                if check_command_line(exe, &args, &all_1800[..n], true).is_ok() {
                    max_mods = n;
                } else {
                    break;
                }
            }
            let units_at_max = command_line_units(exe, &args, &all_1800[..max_mods]);
            let units_at_max_plus_1 = command_line_units(exe, &args, &all_1800[..(max_mods + 1).min(1800)]);
            let units_at_1800 = command_line_units(exe, &args, &all_1800);

            CmdLineThreshold {
                profile,
                example_layer: all_1800[0].display().to_string(),
                max_mods,
                units_at_max,
                units_at_max_plus_1,
                units_at_1800,
            }
        })
        .collect()
}

pub(crate) fn format_x0_report(rows: &[CmdLineThreshold]) -> String {
    let mut out = format!("=== X0 Windows Command-Line Thresholds (limit = {WINDOWS_COMMAND_LINE_MAX} UTF-16 units) ===\n");
    for r in rows {
        out.push_str(&r.format_row());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_home_measures_small_list() {
        let tmp = TempBenchDir::new("small").expect("create temp bench dir");
        build_synthetic_home(tmp.path(), 12).expect("build synthetic home");
        let report = measure_home(tmp.path());

        assert_eq!(report.mod_count, 12);
        assert_eq!(report.separator_count, 1);
        assert_eq!(report.row_count, 13);
        assert_eq!(report.enabled_mod_count, 11);
        assert!(report.total_files > 0, "expected non-zero loose files");
        assert!(report.total_plugins > 0, "expected non-zero plugins");
        assert!(report.notes_present > 0, "expected non-zero mod notes");
        assert!(report.clashing_mods > 0, "expected non-zero clashing mods");
        assert!(report.clash_pairs > 0, "expected non-zero clash pairs");
    }

    #[test]
    fn virtualized_table_bench_runs_on_small_list() {
        let mut rows = Vec::new();
        for i in 0..40 {
            if i % 10 == 0 {
                rows.push(ModLine::divider(format!("Group {:02}", i / 10)));
            }
            rows.push(ModLine::module(format!("Mod_{i:04}"), true));
        }
        let report = measure_virtualized_table(&rows, 2);
        assert_eq!(report.row_count, 44);
        assert!(report.rendered_rows > 0 && report.rendered_rows <= 44);
        assert!(report.format_summary().contains("Virtualized Mods Table"));
    }

    #[test]
    fn x0_windows_command_line_thresholds_are_deterministic() {
        let rows = measure_windows_cmdline_thresholds();
        assert_eq!(rows.len(), 4);
        for r in &rows {
            assert!(r.max_mods > 0 && r.max_mods < 1800, "unexpected max_mods for {}: {}", r.profile, r.max_mods);
            assert!(r.units_at_max <= WINDOWS_COMMAND_LINE_MAX, "units_at_max exceeded limit for {}", r.profile);
            assert!(r.units_at_max_plus_1 > WINDOWS_COMMAND_LINE_MAX, "units_at_max_plus_1 did not exceed limit for {}", r.profile);
            assert!(r.units_at_1800 > WINDOWS_COMMAND_LINE_MAX, "1800 mods should exceed Windows limit for {}", r.profile);
        }
        // Short custom path supports strictly more mods than default %LOCALAPPDATA% with 30-char names.
        assert!(rows[2].max_mods > rows[0].max_mods);
        // 30-char names support strictly more mods than 60-char names at the same base path.
        assert!(rows[0].max_mods > rows[1].max_mods);
        // Synthetic Mod_0000 names fit strictly more mods than 30-char names at the same base path.
        assert!(rows[3].max_mods > rows[0].max_mods);
    }

    #[test]
    #[ignore = "1,836-row virtualized table & X0 report; run with -- --ignored measure_1836_virtualized_table --nocapture"]
    fn measure_1836_virtualized_table() {
        let tmp = TempBenchDir::new("1836-virt").expect("create temp bench dir");
        build_synthetic_home(tmp.path(), 1800).expect("build 1800-mod synthetic home");
        let legacy = measure_home(tmp.path());
        println!("{}", legacy.format_summary());

        let home = EngineHome::new(tmp.path().to_path_buf());
        let rows = load_mod_rows(&home);
        let virt = measure_virtualized_table(&rows, 20);
        println!("{}", virt.format_summary());

        let x0 = measure_windows_cmdline_thresholds();
        println!("{}", format_x0_report(&x0));

        assert_eq!(rows.len(), 1836);
        assert!(virt.rendered_rows < 80, "expected virtualized window < 80 rows, got {}", virt.rendered_rows);
    }

    #[test]
    #[ignore = "large synthetic 1,800-mod benchmark; run with -- --ignored measure_1800_mod_list --nocapture"]
    fn measure_1800_mod_list() {
        if let Some(custom) = std::env::var_os("NVF_MODS_BENCH_HOME").filter(|v| !v.is_empty()) {
            let root = PathBuf::from(custom);
            println!("Measuring existing home (read-only): {}", root.display());
            let report = measure_home(&root);
            println!("{}", report.format_summary());
            assert!(report.mod_count > 0, "expected at least one mod in NVF_MODS_BENCH_HOME");
            return;
        }

        let tmp = TempBenchDir::new("1800").expect("create temp bench dir");
        let t_build = Instant::now();
        build_synthetic_home(tmp.path(), 1800).expect("build 1800-mod synthetic home");
        let build_time = t_build.elapsed();
        println!("Built 1,800-mod synthetic home in {:.2} ms at {}", build_time.as_secs_f64() * 1000.0, tmp.path().display());

        let report = measure_home(tmp.path());
        println!("{}", report.format_summary());

        assert_eq!(report.mod_count, 1800);
        assert_eq!(report.separator_count, 36);
        assert!(report.total_files > 0);
        assert!(report.total_plugins > 0);
        assert!(report.clashing_mods > 0);
    }
}
