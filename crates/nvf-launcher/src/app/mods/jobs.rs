//! Unified cancellable background job state and progress strip for the Mods page
//! (`#7235`, `#6923`; scan architecture co-authored with `@jojokengly`, `#10194`).

use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, RichText};

use crate::app::scan::{self, ScanProgress};
use crate::theme;

/// Active off-thread mod-folder scan job.
pub(in crate::app) struct ModScanJob {
    pub rx: Receiver<scan::Scan>,
    pub progress: Arc<ScanProgress>,
    pub show_summary: bool,
    pub started: Instant,
    pub started_gen: u64,
    pub started_rows_key: u64,
}

/// Container for all cancellable Mods page background jobs.
///
/// Commit 4 adds `script_scan` alongside `mod_scan` so both share cooperative cancellation
/// (`Arc<AtomicBool>`) and a single progress strip with a `Cancel` button.
#[derive(Default)]
pub(in crate::app) struct ModsJobs {
    pub mod_scan: Option<ModScanJob>,
}

impl ModsJobs {
    /// Signals cooperative cancellation on any active mod scan.
    pub(in crate::app) fn cancel_mod_scan(&self) {
        if let Some(job) = &self.mod_scan {
            job.progress.cancel();
        }
    }

    /// Whether a mod-folder scan is currently running in the background.
    pub(in crate::app) fn is_scanning(&self) -> bool {
        self.mod_scan.is_some()
    }

    /// Renders a compact progress bar with a `Cancel` button while a mod scan is active.
    pub(in crate::app) fn render_progress_strip(&self, ui: &mut egui::Ui) {
        let Some(job) = &self.mod_scan else { return };
        let (done, total, phase, current) = job.progress.snapshot();
        let cancelled = job.progress.is_cancelled();
        let frac = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
        let label = if cancelled {
            "Cancelling mod scan…".to_string()
        } else if total > 0 {
            if current.is_empty() {
                format!("{phase} ({done}/{total})")
            } else {
                format!("{phase} ({done}/{total}) — {current}")
            }
        } else if !current.is_empty() {
            format!("{phase} — {current}")
        } else {
            phase
        };

        ui.horizontal(|ui| {
            let bar_w = (ui.available_width() - 96.0).clamp(80.0, 260.0);
            ui.add(egui::ProgressBar::new(frac).desired_width(bar_w));
            ui.add(egui::Label::new(RichText::new(label).small().color(theme::p().weak)).truncate());
            if !cancelled && ui.add(theme::button(theme::Kind::Regular, "Cancel")).clicked() {
                job.progress.cancel();
            }
        });
    }
}
