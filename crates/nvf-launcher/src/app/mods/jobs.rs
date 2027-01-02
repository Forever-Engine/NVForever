//! Unified cancellable background job state and progress strip for the Mods page
//! (`#7235`, `#6923`; scan/script-check architecture co-authored with `@jojokengly`, `#10194`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, RichText};

use crate::app::scan::{self, ScanProgress};
use crate::theme;

use super::compat::ScriptScanOutcome;

/// Active off-thread mod-folder scan job.
pub(in crate::app) struct ModScanJob {
    pub rx: Receiver<scan::Scan>,
    pub progress: Arc<ScanProgress>,
    pub show_summary: bool,
    pub started: Instant,
    pub started_gen: u64,
    pub started_rows_key: u64,
    pub home_root: PathBuf,
    pub game_data: Option<PathBuf>,
    /// True only when the player clicked the Cancel button (as opposed to a mid-scan row
    /// mutation calling `cancel_mod_scan()` to restart the scan).
    pub user_cancelled: AtomicBool,
}

/// Active off-thread `fnvtool ext connections` script check job.
pub(in crate::app) struct ScriptScanJob {
    pub rx: Receiver<Result<ScriptScanOutcome, String>>,
    pub progress: Arc<ScanProgress>,
    pub started: Instant,
    pub started_fingerprint: u64,
    pub merge_into_existing: bool,
}

/// Container for all cancellable Mods page background jobs.
#[derive(Default)]
pub(in crate::app) struct ModsJobs {
    pub mod_scan: Option<ModScanJob>,
    pub script_scan: Option<ScriptScanJob>,
}

impl ModsJobs {
    /// Signals cooperative cancellation on any active mod scan.
    pub(in crate::app) fn cancel_mod_scan(&self) {
        if let Some(job) = &self.mod_scan {
            job.progress.cancel();
        }
    }

    /// Signals cooperative cancellation on any active script check.
    pub(in crate::app) fn cancel_script_scan(&self) {
        if let Some(job) = &self.script_scan {
            job.progress.cancel();
        }
    }

    /// Whether a mod-folder scan is currently running in the background.
    pub(in crate::app) fn is_scanning(&self) -> bool {
        self.mod_scan.is_some()
    }

    /// Whether a `fnvtool ext connections` script check is currently running in the background.
    pub(in crate::app) fn is_script_scanning(&self) -> bool {
        self.script_scan.is_some()
    }

    /// Renders compact progress bars with `Cancel` buttons while jobs are active.
    pub(in crate::app) fn render_progress_strip(&self, ui: &mut egui::Ui) {
        if let Some(job) = &self.mod_scan {
            draw_progress_row(ui, &job.progress, job.started, Some(&job.user_cancelled), "Cancelling mod scan…");
        }
        if let Some(job) = &self.script_scan {
            draw_progress_row(ui, &job.progress, job.started, None, "Cancelling script check…");
        }
    }
}

fn draw_progress_row(ui: &mut egui::Ui, progress: &ScanProgress, started: Instant, user_cancelled: Option<&AtomicBool>, cancel_text: &str) {
    let (done, total, phase, current) = progress.snapshot();
    let cancelled = progress.is_cancelled();
    let elapsed = started.elapsed().as_secs_f32();
    let frac = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
    let label = if cancelled {
        if user_cancelled.is_some_and(|flag| !flag.load(Ordering::Relaxed)) {
            "Restarting mod scan…".to_string()
        } else {
            cancel_text.to_string()
        }
    } else if total > 0 {
        if current.is_empty() {
            format!("{phase} ({done}/{total}) ({elapsed:.1}s)")
        } else {
            format!("{phase} ({done}/{total}) ({elapsed:.1}s) — {current}")
        }
    } else if !current.is_empty() {
        format!("{phase} ({elapsed:.1}s) — {current}")
    } else {
        format!("{phase} ({elapsed:.1}s)")
    };

    ui.horizontal(|ui| {
        let bar_w = (ui.available_width() - 96.0).clamp(80.0, 260.0);
        let bar = if total == 0 {
            egui::ProgressBar::new(0.0).animate(true).desired_width(bar_w)
        } else {
            egui::ProgressBar::new(frac).desired_width(bar_w)
        };
        ui.add(bar);
        ui.add(egui::Label::new(RichText::new(label).small().color(theme::p().weak)).truncate());
        if !cancelled && ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
            if let Some(flag) = user_cancelled {
                flag.store(true, Ordering::Relaxed);
            }
            progress.cancel();
        }
    });
    if total == 0 || !cancelled {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }
}
