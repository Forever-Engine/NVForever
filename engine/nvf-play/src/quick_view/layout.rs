//! Unified Hover and Master Panel Inspect layouts for Quick View (v32) [design].
//!
//! - **Hover**: compact, titleless at-a-glance card preserving the canonical segment separators
//!   and balanced top/bottom padding.
//! - **Inspect (`I`)**: unified 2-column Master Panel (`w = 740`) where every item type descends
//!   from the same canonical field order (outcomes on the left, mechanics/metadata on the right,
//!   contextual visualization spanning the bottom), trimming unchanged rows.

use super::charts::{
    accuracy_circles_diagram, armor_blocked_chart, damage_over_time_chart, segmented_bar,
    VectorLayer, AMBER, BAD, GOOD, LIGHT,
};
use super::model::{
    group_cm_at_25m, ArmorView, ConsumableKind, ConsumableView, CraftView, MiscView,
    QuickViewModel, ViewMode, WeaponCalc, WeaponView,
};
use crate::quick_loot::{ink_width, Bar, Fonts, Ink, Laid, Piece, Which};
use bevy::prelude::*;

const FRAME: f32 = 3.0;
const STUB: f32 = 16.0;
const PAD: f32 = 18.0;
const MASTER_W: f32 = 740.0;

struct Canvas<'a> {
    fonts: &'a Fonts,
    w: f32,
    row_h: f32,
    head_h: f32,
    pieces: Vec<Piece>,
    bars: Vec<Bar>,
    vectors: Vec<VectorLayer>,
}

impl<'a> Canvas<'a> {
    fn new(fonts: &'a Fonts, w: f32) -> Self {
        let small_h = fonts.small.font.size.max(18.0);
        let head_h = fonts.head.font.size.max(18.0);
        let row_h = (small_h + 10.0).max(34.0);
        let head_step = (head_h + 10.0).max(34.0);
        Self {
            fonts,
            w,
            row_h,
            head_h: head_step,
            pieces: Vec::new(),
            bars: Vec::new(),
            vectors: Vec::new(),
        }
    }

    fn face(&self, which: Which) -> &crate::interface::Face {
        match which {
            Which::Entry => &self.fonts.entry,
            Which::Title => &self.fonts.title,
            Which::Head => &self.fonts.head,
            Which::Small => &self.fonts.small,
        }
    }

    fn width_of(&self, which: Which, text: &str) -> f32 {
        ink_width(self.face(which), text)
    }

    fn fit(&self, which: Which, text: &str, max_w: f32) -> String {
        if max_w <= 8.0 {
            return String::new();
        }
        if self.width_of(which, text) <= max_w {
            return text.to_string();
        }
        let ell = "...";
        let ell_w = self.width_of(which, ell);
        let mut out = String::new();
        for ch in text.chars() {
            let mut next = out.clone();
            next.push(ch);
            if self.width_of(which, &next) + ell_w > max_w {
                break;
            }
            out = next;
        }
        if out.is_empty() { ell.into() } else { format!("{out}{ell}") }
    }

    fn left(&mut self, x: f32, y: f32, which: Which, ink: Ink, text: impl Into<String>) {
        let text = text.into();
        let width = self.width_of(which, &text);
        self.pieces.push(Piece { text, which, x, base: y, width, ink });
    }

    fn left_fit(&mut self, x: f32, y: f32, max_w: f32, which: Which, ink: Ink, text: &str) {
        let fitted = self.fit(which, text, max_w);
        self.left(x, y, which, ink, fitted);
    }

    fn right(&mut self, right_x: f32, y: f32, which: Which, ink: Ink, text: impl Into<String>) {
        let text = text.into();
        let width = self.width_of(which, &text);
        self.pieces.push(Piece { text, which, x: (right_x - width).max(PAD), base: y, width, ink });
    }

    fn center(&mut self, cx: f32, y: f32, which: Which, ink: Ink, text: impl Into<String>) {
        let text = text.into();
        let width = self.width_of(which, &text);
        let x = (cx - width * 0.5).clamp(PAD, (self.w - PAD - width).max(PAD));
        self.pieces.push(Piece { text, which, x, base: y, width, ink });
    }

    #[allow(clippy::too_many_arguments)]
    fn kv(
        &mut self,
        x0: f32,
        x1: f32,
        y: f32,
        label_which: Which,
        label_ink: Ink,
        label: &str,
        val_which: Which,
        val_ink: Ink,
        val: &str,
    ) {
        let vw = self.width_of(val_which, val);
        let avail_label = (x1 - x0 - vw - 12.0).max(24.0);
        self.left_fit(x0, y, avail_label, label_which, label_ink, label);
        self.right(x1, y, val_which, val_ink, val);
    }

    fn rule(&mut self, x0: f32, x1: f32, y: f32) {
        self.bars.push(Bar { rect: Rect::new(x0, y, x1, y + 1.5), ink: Ink::Dim });
    }

    fn vrule(&mut self, x: f32, y0: f32, y1: f32) {
        self.bars.push(Bar { rect: Rect::new(x, y0, x + 1.5, y1), ink: Ink::Dim });
    }

    fn swatch(&mut self, x: f32, y: f32, size: f32, ink: Ink) {
        self.bars.push(Bar { rect: Rect::new(x, y, x + size, y + size), ink });
    }

    /// Finish with balanced bottom height after the final `y += self.row_h` so top and bottom border padding match.
    fn finish_balanced(self, next_y: f32) -> Laid {
        let h = (next_y - self.row_h + 18.0).max(40.0);
        self.finish(h)
    }

    fn finish(self, h: f32) -> Laid {
        let w = self.w;
        let h = h.max(40.0);
        let mut bars = Vec::with_capacity(self.bars.len() + 7);
        bars.push(Bar { rect: Rect::new(0.0, 0.0, w, h), ink: Ink::CardBacking });
        bars.push(Bar { rect: Rect::new(0.0, 0.0, w, FRAME), ink: Ink::Frame });
        bars.push(Bar { rect: Rect::new(0.0, h - FRAME, w, h), ink: Ink::Frame });
        bars.push(Bar { rect: Rect::new(0.0, 0.0, FRAME, STUB.min(h)), ink: Ink::Frame });
        bars.push(Bar { rect: Rect::new(w - FRAME, 0.0, w, STUB.min(h)), ink: Ink::Frame });
        bars.push(Bar { rect: Rect::new(0.0, (h - STUB).max(0.0), FRAME, h), ink: Ink::Frame });
        bars.push(Bar { rect: Rect::new(w - FRAME, (h - STUB).max(0.0), w, h), ink: Ink::Frame });
        bars.extend(self.bars);
        Laid {
            size: Vec2::new(w, h),
            box_h: h,
            pieces: self.pieces,
            bars,
            bands: Vec::new(),
            rule: -10.0,
            lines: Vec::new(),
            icons: Vec::new(),
            vectors: self.vectors,
        }
    }
}

fn ink_for_delta(delta: f32, higher_is_better: bool) -> Ink {
    if delta.abs() < 0.05 {
        Ink::Hud
    } else if (delta > 0.0) == higher_is_better {
        Ink::Good
    } else {
        Ink::Bad
    }
}

fn fmt_num(v: f32) -> String {
    let r = (v * 10.0).round() / 10.0;
    if (r - r.round()).abs() < 0.05 {
        format!("{:.0}", r.round())
    } else {
        format!("{r:.1}")
    }
}

fn fmt_delta(d: f32, suffix: &str) -> String {
    let sign = if d > 0.0 { "+" } else { "-" };
    let mag = fmt_num(d.abs());
    let unit = if suffix == "%" { " pts" } else { suffix };
    format!("({sign}{mag}{unit})")
}

fn fmt_value_with_delta(val: f32, delta: f32, suffix: &str) -> String {
    let base = format!("{}{suffix}", fmt_num(val));
    if delta.abs() < 0.05 {
        base
    } else {
        format!("{base} {}", fmt_delta(delta, suffix))
    }
}

/// One row in the canonical Master Panel (left or right column).
struct MasterRow {
    label: String,
    val: String,
    label_ink: Ink,
    val_ink: Ink,
    /// Optional condition bar `(fill 0..1, threshold 0..1)` rendered between label and value.
    bar: Option<(f32, Option<f32>)>,
}

impl MasterRow {
    fn kv(label: impl Into<String>, val: impl Into<String>, label_ink: Ink, val_ink: Ink) -> Self {
        Self { label: label.into(), val: val.into(), label_ink, val_ink, bar: None }
    }

    fn condition(cond: f32, threshold: f32) -> Self {
        Self {
            label: "Condition".into(),
            val: format!("{:.0}%", cond * 100.0),
            label_ink: Ink::Dim,
            val_ink: Ink::Light,
            bar: Some((cond, Some(threshold))),
        }
    }
}

/// One separated segment in a Master Panel column.
struct MasterGroup {
    eyebrow: Option<String>,
    right_note: Option<String>,
    rows: Vec<MasterRow>,
}

impl MasterGroup {
    fn plain(rows: Vec<MasterRow>) -> Self {
        Self { eyebrow: None, right_note: None, rows }
    }

    fn titled(eyebrow: impl Into<String>, rows: Vec<MasterRow>) -> Self {
        Self { eyebrow: Some(eyebrow.into()), right_note: None, rows }
    }

    fn titled_note(eyebrow: impl Into<String>, note: impl Into<String>, rows: Vec<MasterRow>) -> Self {
        Self { eyebrow: Some(eyebrow.into()), right_note: Some(note.into()), rows }
    }
}

/// Render the unified 2-column Master Panel frame (`w = 740`) and return `(canvas, split_bottom_y)`.
fn render_master_shell<'a>(
    fonts: &'a Fonts,
    max_w: f32,
    title: &str,
    subtitle: &str,
    left_groups: &[MasterGroup],
    right_groups: &[MasterGroup],
) -> (Canvas<'a>, f32) {
    let w = MASTER_W.min(max_w);
    let mut c = Canvas::new(fonts, w);
    let mid = w * 0.52;
    let lx1 = mid - 16.0;
    let rx0 = mid + 16.0;

    c.kv(PAD, w - PAD, 36.0, Which::Head, Ink::CrimeTitle, title, Which::Small, Ink::Light, subtitle);
    c.rule(PAD, w - PAD, 50.0);

    // Left column (outcomes in strict canonical order with horizontal segment separators)
    let mut ly = 82.0;
    let mut first_left = true;
    for grp in left_groups {
        if grp.rows.is_empty() {
            continue;
        }
        if !first_left {
            c.rule(PAD, lx1, ly - c.row_h + 12.0);
            ly += 10.0;
        }
        first_left = false;
        if let Some(eb) = &grp.eyebrow {
            c.left(PAD, ly, Which::Head, Ink::Dim, eb);
            ly += c.head_h - 4.0;
        }
        for r in &grp.rows {
            c.kv(PAD, lx1, ly, Which::Small, r.label_ink, &r.label, Which::Small, r.val_ink, &r.val);
            ly += c.row_h;
        }
    }

    // Right column (mechanics & item metadata in strict canonical order)
    let mut ry = 82.0;
    let mut first_right = true;
    for grp in right_groups {
        if grp.rows.is_empty() {
            continue;
        }
        if !first_right {
            c.rule(rx0, w - PAD, ry - c.row_h + 12.0);
            ry += 10.0;
        }
        first_right = false;
        if let Some(eb) = &grp.eyebrow {
            if let Some(note) = &grp.right_note {
                c.kv(rx0, w - PAD, ry, Which::Head, Ink::Dim, eb, Which::Small, Ink::Dim, note);
            } else {
                c.left(rx0, ry, Which::Head, Ink::Dim, eb);
            }
            ry += c.head_h - 4.0;
        }
        for r in &grp.rows {
            if let Some((fill, thresh)) = r.bar {
                c.left(rx0, ry, Which::Small, r.label_ink, &r.label);
                let lbl_w = c.width_of(Which::Small, &r.label) + 12.0;
                let pct_w = c.width_of(Which::Small, &r.val) + 12.0;
                let bar_w = (w - PAD - rx0 - lbl_w - pct_w).max(52.0);
                c.vectors.extend(segmented_bar(
                    rx0 + lbl_w,
                    ry - 13.0,
                    bar_w,
                    13.0,
                    fill,
                    fill,
                    1.0,
                    AMBER,
                    thresh,
                ));
                c.right(w - PAD, ry, Which::Small, r.val_ink, &r.val);
            } else {
                c.kv(rx0, w - PAD, ry, Which::Small, r.label_ink, &r.label, Which::Small, r.val_ink, &r.val);
            }
            ry += c.row_h;
        }
    }

    let split_bottom = ly.max(ry) - c.row_h + 16.0;
    c.vrule(mid, 58.0, split_bottom);
    (c, split_bottom)
}

fn draw_damage_graph_block(
    c: &mut Canvas<'_>,
    top_y: f32,
    from: &WeaponCalc,
    to: Option<&WeaponCalc>,
    from_label: &str,
    to_label: Option<&str>,
) -> f32 {
    let w = c.w;
    let hdr_y = top_y + 30.0;
    c.left(PAD, hdr_y, Which::Head, Ink::Hud, "Total damage");
    let leg1_x = (w * 0.34).max(PAD + c.width_of(Which::Head, "Total damage") + 24.0);
    c.swatch(leg1_x, hdr_y - 12.0, 10.0, Ink::Hud);
    let max_leg = ((w - PAD - leg1_x) * 0.45).max(80.0);
    c.left_fit(leg1_x + 15.0, hdr_y, max_leg, Which::Small, Ink::Hud, from_label);
    if let Some(tl) = to_label {
        let leg2_x = (w * 0.66).max(leg1_x + max_leg + 24.0);
        c.swatch(leg2_x, hdr_y - 12.0, 10.0, Ink::Ice);
        c.left_fit(leg2_x + 15.0, hdr_y, (w - PAD - leg2_x - 15.0).max(60.0), Which::Small, Ink::Ice, tl);
    }

    let plot_x = 64.0;
    let plot_y = hdr_y + 26.0;
    let plot_w = (w - plot_x - PAD - 8.0).max(160.0);
    let plot_h = 104.0;
    let (layers, step) = damage_over_time_chart(plot_x, plot_y, plot_w, plot_h, from, to);
    c.vectors.extend(layers);

    for i in 0..=3 {
        let yy = plot_y + plot_h - plot_h * (i as f32) / 3.0 + 4.0;
        c.right(plot_x - 12.0, yy, Which::Small, Ink::Dim, format!("{}", i * step));
    }
    let axis_y = plot_y + plot_h + 30.0;
    for sec in [0.0f32, 2.0, 5.0, 10.0] {
        let cx = plot_x + plot_w * (sec / 10.0);
        if sec == 0.0 {
            c.left(plot_x, axis_y, Which::Small, Ink::Dim, "0s");
        } else {
            c.center(cx, axis_y, Which::Small, Ink::Light, format!("{sec:.0}s"));
        }
    }

    let mile_y = axis_y + c.row_h;
    let cols = [w * 0.19, w * 0.50, w * 0.81];
    for (idx, sec) in [2.0f32, 5.0, 10.0].into_iter().enumerate() {
        let a = from.damage_at(sec).round() as i32;
        if let Some(cand) = to {
            let b = cand.damage_at(sec).round() as i32;
            let d = b - a;
            let tone = if d > 0 { Ink::Good } else if d < 0 { Ink::Bad } else { Ink::Hud };
            let text = if d == 0 {
                format!("{sec:.0}s {a}->{b}")
            } else {
                format!("{sec:.0}s {a}->{b} ({d:+})")
            };
            c.center(cols[idx], mile_y, Which::Small, tone, text);
        } else {
            c.center(cols[idx], mile_y, Which::Small, Ink::Hud, format!("{sec:.0}s  {a}"));
        }
    }
    mile_y + 18.0
}

fn draw_armor_graph_block(c: &mut Canvas<'_>, top_y: f32, old_dt: f32, new_dt: f32) -> f32 {
    let w = c.w;
    let diff = new_dt - old_dt;
    let tone = ink_for_delta(diff, true);
    let badge = if diff.abs() < 0.05 {
        "Same protection".into()
    } else {
        format!("{}{} HP max", if diff > 0.0 { "+" } else { "" }, fmt_num(diff))
    };

    let hdr_y = top_y + 30.0;
    c.left(PAD, hdr_y, Which::Head, Ink::Hud, "Damage blocked per hit");
    let badge_w = c.width_of(Which::Small, &badge);
    let badge_x = w - PAD - badge_w;
    c.right(w - PAD, hdr_y, Which::Small, tone, &badge);

    // Compact legend placed cleanly between the title and the right-aligned badge
    let leg1_x = (PAD + c.width_of(Which::Head, "Damage blocked per hit") + 22.0).max(w * 0.36);
    let eq_lbl = format!("Equipped ({} DT)", fmt_num(old_dt));
    let new_lbl = format!("New ({} DT)", fmt_num(new_dt));
    let leg2_x = leg1_x + 14.0 + c.width_of(Which::Small, &eq_lbl) + 18.0;
    if leg2_x + 14.0 + c.width_of(Which::Small, &new_lbl) + 14.0 <= badge_x {
        c.swatch(leg1_x, hdr_y - 11.0, 9.0, Ink::Hud);
        c.left(leg1_x + 14.0, hdr_y, Which::Small, Ink::Hud, eq_lbl);
        c.swatch(leg2_x, hdr_y - 11.0, 9.0, Ink::Ice);
        c.left(leg2_x + 14.0, hdr_y, Which::Small, Ink::Ice, new_lbl);
    }

    let plot_x = 64.0;
    let plot_y = hdr_y + 26.0;
    let plot_w = (w - plot_x - PAD - 8.0).max(160.0);
    let plot_h = 98.0;
    let (layers, y_max) = armor_blocked_chart(plot_x, plot_y, plot_w, plot_h, old_dt, new_dt);
    c.vectors.extend(layers);

    let ticks = (y_max / 5.0).round() as i32;
    for i in 0..=ticks {
        let yy = plot_y + plot_h - plot_h * ((i * 5) as f32 / y_max) + 4.0;
        c.right(plot_x - 12.0, yy, Which::Small, Ink::Dim, format!("{}", i * 5));
    }
    let axis_y = plot_y + plot_h + 30.0;
    for hit in [0, 10, 20, 30, 40] {
        let cx = plot_x + plot_w * (hit as f32 / 40.0);
        if hit == 0 {
            c.left(plot_x, axis_y, Which::Small, Ink::Dim, "0");
        } else {
            c.center(cx, axis_y, Which::Small, Ink::Dim, format!("{hit}"));
        }
    }

    let bp_y = axis_y + c.row_h;
    if diff.abs() < 0.05 {
        c.center(w * 0.5, bp_y, Which::Small, Ink::Hud, "No protection difference at any hit size");
    } else {
        let start = old_dt.min(new_dt) / 0.8;
        let full = old_dt.max(new_dt) / 0.8;
        // The graph header already shows the maximum HP difference.
        let mid = w * 0.5;
        c.kv(
            PAD,
            mid - 16.0,
            bp_y,
            Which::Small,
            Ink::Dim,
            if diff < 0.0 { "Worse above" } else { "Better above" },
            Which::Small,
            Ink::Light,
            &format!("{} dmg", fmt_num(start)),
        );
        c.kv(
            mid + 16.0,
            w - PAD,
            bp_y,
            Which::Small,
            Ink::Dim,
            if diff < 0.0 { "Full loss at" } else { "Full benefit at" },
            Which::Small,
            tone,
            &format!("{} dmg", fmt_num(full)),
        );
    }
    bp_y + 18.0
}

#[allow(clippy::too_many_arguments)]
fn draw_dual_accuracy_block(
    c: &mut Canvas<'_>,
    top_y: f32,
    hip_before: f32,
    hip_after: f32,
    hip_cm_before: i32,
    hip_cm_after: i32,
    aim_before: f32,
    aim_after: f32,
    aim_cm_before: i32,
    aim_cm_after: i32,
) -> f32 {
    let w = c.w;
    let mid = w * 0.5;
    let pane_w = mid - PAD - 12.0;
    let title_y = top_y + 30.0;
    let diag_y = title_y + 16.0;
    let diag_h = 118.0;
    let lbl_y = diag_y + diag_h + 26.0;

    // Left pane: Hip fire
    c.center(PAD + pane_w * 0.5, title_y, Which::Head, Ink::Hud, "Hip fire  25 m");
    c.vectors.extend(accuracy_circles_diagram(PAD, diag_y, pane_w, diag_h, hip_before, hip_after));
    c.center(PAD + pane_w * 0.25, lbl_y, Which::Small, Ink::Hud, format!("Before {hip_cm_before} cm"));
    c.center(PAD + pane_w * 0.75, lbl_y, Which::Small, Ink::Good, format!("After {hip_cm_after} cm"));

    c.vrule(mid, top_y + 12.0, lbl_y + 8.0);

    // Right pane: Aiming
    let rx = mid + 12.0;
    c.center(rx + pane_w * 0.5, title_y, Which::Head, Ink::Hud, "Aiming  25 m");
    c.vectors.extend(accuracy_circles_diagram(rx, diag_y, pane_w, diag_h, aim_before, aim_after));
    c.center(rx + pane_w * 0.25, lbl_y, Which::Small, Ink::Hud, format!("Before {aim_cm_before} cm"));
    c.center(rx + pane_w * 0.75, lbl_y, Which::Small, Ink::Good, format!("After {aim_cm_after} cm"));

    lbl_y + 20.0
}

fn layout_weapon(v: &WeaponView, mode: ViewMode, fonts: &Fonts, max_w: f32) -> Laid {
    let cand = &v.candidate;
    let eq = v.equipped.as_ref();

    match mode {
        ViewMode::Hover => {
            let w = 290.0f32.min(max_w);
            let mut c = Canvas::new(fonts, w);
            let mut y = 34.0;
            let groups = [
                vec![
                    ("Normal", cand.normal, eq.map(|e| e.normal), ""),
                    ("Critical", cand.critical, eq.map(|e| e.critical), ""),
                    ("Sneak", cand.sneak, eq.map(|e| e.sneak), ""),
                    ("Crit chance", cand.crit_chance, eq.map(|e| e.crit_chance), "%"),
                ],
                vec![
                    ("Burst DPS", cand.burst_dps, eq.map(|e| e.burst_dps), ""),
                    ("Sustained DPS", cand.sustained_dps, eq.map(|e| e.sustained_dps), ""),
                ],
                if cand.clip_size > 0 {
                    vec![("Mag damage", cand.mag_damage, eq.map(|e| e.mag_damage), "")]
                } else {
                    Vec::new()
                },
            ];
            let mut first = true;
            for grp in groups {
                if grp.is_empty() {
                    continue;
                }
                if !first {
                    c.rule(PAD, w - PAD, y - c.row_h + 12.0);
                    y += 10.0;
                }
                first = false;
                for (label, val, old, suf) in grp {
                    let tone = old.map_or(Ink::Hud, |o| ink_for_delta(val.round() - o.round(), true));
                    let vs = format!("{}{suf}", fmt_num(val));
                    c.kv(PAD, w - PAD, y, Which::Small, Ink::Hud, label, Which::Small, tone, &vs);
                    y += c.row_h;
                }
            }
            c.finish_balanced(y)
        }
        ViewMode::Inspect => {
            let row_with_delta = |label: &str, val: f32, old: Option<f32>, suf: &str, hib: bool| {
                let d = old.map_or(0.0, |o| val.round() - o.round());
                let tone = old.map_or(Ink::Hud, |_| ink_for_delta(d, hib));
                MasterRow::kv(label, fmt_value_with_delta(val, d, suf), Ink::Hud, tone)
            };

            let mut left_groups = vec![
                MasterGroup::plain(vec![
                    row_with_delta("Normal", cand.normal, eq.map(|e| e.normal), "", true),
                    row_with_delta("Critical", cand.critical, eq.map(|e| e.critical), "", true),
                    row_with_delta("Sneak", cand.sneak, eq.map(|e| e.sneak), "", true),
                    row_with_delta("Crit chance", cand.crit_chance, eq.map(|e| e.crit_chance), "%", true),
                ]),
                MasterGroup::plain(vec![
                    row_with_delta("Burst DPS", cand.burst_dps, eq.map(|e| e.burst_dps), "", true),
                    row_with_delta("Sustained DPS", cand.sustained_dps, eq.map(|e| e.sustained_dps), "", true),
                ]),
            ];
            if cand.clip_size > 0 {
                left_groups.push(MasterGroup::plain(vec![
                    row_with_delta("Mag damage", cand.mag_damage, eq.map(|e| e.mag_damage), "", true),
                ]));
            }
            // Accuracy segment (only if spread differs from equipped, or standalone)
            let hip_d = eq.map_or(0.0, |e| cand.hip_spread_deg - e.hip_spread_deg);
            let aim_d = eq.map_or(0.0, |e| cand.aim_spread_deg - e.aim_spread_deg);
            if hip_d.abs() >= 0.01 || aim_d.abs() >= 0.01 {
                let mut acc_rows = Vec::new();
                if hip_d.abs() >= 0.01 {
                    acc_rows.push(MasterRow::kv(
                        "Hip spread",
                        format!("{:.2} deg ({hip_d:+.2})", cand.hip_spread_deg),
                        Ink::Hud,
                        ink_for_delta(hip_d, false),
                    ));
                }
                if aim_d.abs() >= 0.01 {
                    acc_rows.push(MasterRow::kv(
                        "Aim spread",
                        format!("{:.2} deg ({aim_d:+.2})", cand.aim_spread_deg),
                        Ink::Hud,
                        ink_for_delta(aim_d, false),
                    ));
                }
                left_groups.push(MasterGroup::plain(acc_rows));
            }

            let bonus_d = eq.map_or(0.0, |e| cand.crit_bonus.round() - e.crit_bonus.round());
            let bonus_str = format!(
                "+{}{}",
                fmt_num(cand.crit_bonus),
                if bonus_d.abs() >= 0.05 { format!(" {}", fmt_delta(bonus_d, "")) } else { String::new() }
            );
            let ammo_str = match &v.ammo_name {
                Some(a) if v.ammo_carried > 0 => format!("{a} ({})", v.ammo_carried),
                Some(a) => format!("{a}  No ammo"),
                None => "None".into(),
            };
            let right_groups = vec![
                MasterGroup::titled(
                    "CRITICAL",
                    vec![
                        MasterRow::kv("Base", format!("{:.0}%", cand.base_crit), Ink::Hud, Ink::Hud),
                        MasterRow::kv("Multiplier", format!("x{}", fmt_num(cand.crit_mult)), Ink::Hud, Ink::Light),
                        MasterRow::kv("Damage", bonus_str, Ink::Hud, if bonus_d.abs() < 0.05 { Ink::Hud } else { ink_for_delta(bonus_d, true) }),
                    ],
                ),
                MasterGroup::titled(
                    "WEAPON",
                    vec![
                        MasterRow::kv("Fire rate", format!("{:.1} / s", cand.fire_rate), Ink::Hud, Ink::Light),
                        MasterRow::kv("Magazine", if cand.clip_size > 0 { format!("{} rounds", cand.clip_size) } else { "Melee".into() }, Ink::Hud, Ink::Light),
                        MasterRow::kv("Reload", if cand.clip_size > 0 { format!("{:.2} s", cand.reload_time) } else { "--".into() }, Ink::Hud, Ink::Light),
                        MasterRow::kv("AP cost", format!("{:.0}", cand.ap_cost), Ink::Hud, Ink::Light),
                    ],
                ),
                MasterGroup::titled(
                    "ITEM",
                    vec![
                        MasterRow::kv("Ammo", ammo_str, Ink::Dim, Ink::Light),
                        MasterRow::kv("Weight", format!("{:.1}", v.weight), Ink::Dim, Ink::Light),
                        MasterRow::kv("Base value", format!("{} caps", v.base_value), Ink::Dim, Ink::Light),
                        MasterRow::condition(v.condition, 0.75),
                        MasterRow::kv("Requires", format!("STR {}  {} {}", v.str_req, v.skill_name, v.skill_req), Ink::Dim, Ink::Light),
                    ],
                ),
            ];

            let vs_txt = eq.map(|e| format!("vs. {}", e.name)).unwrap_or_default();
            let (mut c, split_bottom) = render_master_shell(fonts, max_w, &v.name, &vs_txt, &left_groups, &right_groups);
            let graph_top = split_bottom + 6.0;
            c.rule(PAD, c.w - PAD, graph_top);
            let bottom = if let Some(e) = eq {
                draw_damage_graph_block(&mut c, graph_top, e, Some(cand), &e.name, Some(&v.name))
            } else {
                draw_damage_graph_block(&mut c, graph_top, cand, None, &v.name, None)
            };
            c.finish(bottom)
        }
    }
}

fn layout_armor(v: &ArmorView, mode: ViewMode, fonts: &Fonts, max_w: f32) -> Laid {
    let wt_label = if v.is_headwear { "Headwear weight" } else { "Armor weight" };

    match mode {
        ViewMode::Hover => {
            // Titleless Hover in canonical Master Panel order:
            // [Crit chance] | [Burst DPS, Sustained DPS] | [Mag damage] | [Total DT] | [Bonuses] | [Weight]
            let w = 310.0f32.min(max_w);
            let mut c = Canvas::new(fonts, w);
            let mut y = 34.0;
            let mut segments: Vec<Vec<(String, String, Ink)>> = Vec::new();

            if let Some(we) = &v.with_weapon {
                let cd = we.crit_after.round() - we.crit_before.round();
                segments.push(vec![(
                    "Crit chance".into(),
                    format!("{}%", fmt_num(we.crit_after)),
                    ink_for_delta(cd, true),
                )]);
                segments.push(vec![
                    ("Burst DPS".into(), fmt_num(we.burst_after), ink_for_delta(we.burst_after.round() - we.burst_before.round(), true)),
                    ("Sustained DPS".into(), fmt_num(we.sustained_after), ink_for_delta(we.sustained_after.round() - we.sustained_before.round(), true)),
                ]);
                if we.has_mag {
                    segments.push(vec![(
                        "Mag damage".into(),
                        fmt_num(we.mag_after),
                        ink_for_delta(we.mag_after.round() - we.mag_before.round(), true),
                    )]);
                }
            }

            let mut gear_seg = vec![(
                "Total DT".into(),
                fmt_num(v.total_dt_after),
                ink_for_delta(v.total_dt_after - v.total_dt_before, true),
            )];
            for b in &v.bonuses {
                gear_seg.push((
                    b.label.clone(),
                    format!("{}{}", fmt_num(b.after), b.suffix),
                    ink_for_delta(b.after - b.before, b.higher_is_better),
                ));
            }
            gear_seg.push((
                wt_label.into(),
                fmt_num(v.slot_weight_after),
                ink_for_delta(v.slot_weight_after - v.slot_weight_before, false),
            ));
            segments.push(gear_seg);

            for (si, seg) in segments.iter().enumerate() {
                if si > 0 {
                    c.rule(PAD, w - PAD, y - c.row_h + 12.0);
                    y += 10.0;
                }
                for (lbl, val, tone) in seg {
                    c.kv(PAD, w - PAD, y, Which::Small, Ink::Hud, lbl, Which::Small, *tone, val);
                    y += c.row_h;
                }
            }
            c.finish_balanced(y)
        }
        ViewMode::Inspect => {
            // Canonical Master Panel Inspect:
            // Left: [Crit chance] | [Burst DPS, Sustained DPS] | [Mag damage] | [Total DT] | [Bonuses]
            let mut left_groups = Vec::new();
            if let Some(we) = &v.with_weapon {
                let cd = we.crit_after.round() - we.crit_before.round();
                left_groups.push(MasterGroup::plain(vec![MasterRow::kv(
                    "Crit chance",
                    fmt_value_with_delta(we.crit_after, cd, "%"),
                    Ink::Hud,
                    ink_for_delta(cd, true),
                )]));
                let bd = we.burst_after.round() - we.burst_before.round();
                let sd = we.sustained_after.round() - we.sustained_before.round();
                left_groups.push(MasterGroup::plain(vec![
                    MasterRow::kv("Burst DPS", fmt_value_with_delta(we.burst_after, bd, ""), Ink::Hud, ink_for_delta(bd, true)),
                    MasterRow::kv("Sustained DPS", fmt_value_with_delta(we.sustained_after, sd, ""), Ink::Hud, ink_for_delta(sd, true)),
                ]));
                if we.has_mag {
                    let md = we.mag_after.round() - we.mag_before.round();
                    left_groups.push(MasterGroup::plain(vec![MasterRow::kv(
                        "Mag damage",
                        fmt_value_with_delta(we.mag_after, md, ""),
                        Ink::Hud,
                        ink_for_delta(md, true),
                    )]));
                }
            }
            let dt_d = v.total_dt_after - v.total_dt_before;
            left_groups.push(MasterGroup::plain(vec![MasterRow::kv(
                "Total DT",
                fmt_value_with_delta(v.total_dt_after, dt_d, ""),
                Ink::Hud,
                ink_for_delta(dt_d, true),
            )]));
            if !v.bonuses.is_empty() {
                left_groups.push(MasterGroup::plain(
                    v.bonuses
                        .iter()
                        .map(|b| {
                            let d = b.after - b.before;
                            MasterRow::kv(
                                &b.label,
                                fmt_value_with_delta(b.after, d, b.suffix),
                                Ink::Hud,
                                ink_for_delta(d, b.higher_is_better),
                            )
                        })
                        .collect(),
                ));
            }

            // Right: [CRITICAL (if crit weapon effect)] | [SKILL CHECKS] | [ITEM]
            let mut right_groups = Vec::new();
            if let Some(we) = &v.with_weapon {
                let bd = we.base_crit_after.round() - we.base_crit_before.round();
                right_groups.push(MasterGroup::titled(
                    "CRITICAL",
                    vec![
                        MasterRow::kv("Base", fmt_value_with_delta(we.base_crit_after, bd, "%"), Ink::Hud, ink_for_delta(bd, true)),
                        MasterRow::kv("Multiplier", format!("x{}", fmt_num(we.crit_mult)), Ink::Hud, Ink::Light),
                    ],
                ));
            }
            if !v.skill_gates.is_empty() {
                let first_thr = v.skill_gates[0].threshold;
                right_groups.push(MasterGroup::titled_note(
                    "SKILL CHECKS",
                    format!("Need {first_thr}"),
                    v.skill_gates
                        .iter()
                        .map(|g| {
                            let (status, tone) = if g.before >= g.threshold {
                                ("Already met".into(), Ink::Hud)
                            } else if g.after >= g.threshold {
                                ("Now met".into(), Ink::Good)
                            } else {
                                (format!("{} short", g.threshold - g.after), Ink::Bad)
                            };
                            MasterRow::kv(format!("{} {}", g.skill_name, g.threshold), status, Ink::Light, tone)
                        })
                        .collect(),
                ));
            }
            let wt_d = v.slot_weight_after - v.slot_weight_before;
            right_groups.push(MasterGroup::titled(
                "ITEM",
                vec![
                    MasterRow::kv("Class", &v.armor_type, Ink::Hud, Ink::Light),
                    MasterRow::kv(wt_label, fmt_value_with_delta(v.slot_weight_after, wt_d, ""), Ink::Hud, ink_for_delta(wt_d, false)),
                    MasterRow::kv("Base value", format!("{} caps", v.base_value), Ink::Hud, Ink::Light),
                    MasterRow::condition(v.condition, 0.50),
                ],
            ));

            let subtitle = v.old_name.as_deref().map(|o| format!("vs. {o}")).unwrap_or_default();
            let (mut c, split_bottom) = render_master_shell(fonts, max_w, &v.name, &subtitle, &left_groups, &right_groups);
            if v.has_dt_plot {
                let plot_top = split_bottom + 6.0;
                c.rule(PAD, c.w - PAD, plot_top);
                let bottom = draw_armor_graph_block(&mut c, plot_top, v.total_dt_before, v.total_dt_after);
                c.finish(bottom)
            } else {
                c.finish(split_bottom + 14.0)
            }
        }
    }
}

fn layout_consumable(v: &ConsumableView, mode: ViewMode, fonts: &Fonts, max_w: f32) -> Laid {
    match mode {
        ViewMode::Hover => {
            // Titleless Hover with canonical segment separators and balanced top/bottom padding
            let w = 310.0f32.min(max_w);
            let mut c = Canvas::new(fonts, w);
            let mut y = 34.0;
            if let ConsumableKind::DamageChem { weapon_name, .. }
            | ConsumableKind::CritChem { weapon_name, .. }
            | ConsumableKind::AccuracyChem { weapon_name, .. } = &v.kind
            {
                c.left_fit(PAD, y, w - 2.0 * PAD, Which::Small, Ink::Light, &format!("With {weapon_name}"));
                c.rule(PAD, w - PAD, y + 12.0);
                y += c.row_h + 10.0;
            }
            let mut segments: Vec<Vec<(String, String, Ink)>> = Vec::new();

            match &v.kind {
                ConsumableKind::DamageChem { before, after, .. } => {
                    segments.push(vec![
                        ("Normal".into(), format!("{:+.0}", after.normal.round() - before.normal.round()), ink_for_delta(after.normal.round() - before.normal.round(), true)),
                        ("Critical".into(), format!("{:+.0}", after.critical.round() - before.critical.round()), ink_for_delta(after.critical.round() - before.critical.round(), true)),
                        ("Sneak".into(), format!("{:+.0}", after.sneak.round() - before.sneak.round()), ink_for_delta(after.sneak.round() - before.sneak.round(), true)),
                    ]);
                    segments.push(vec![
                        ("Burst DPS".into(), format!("{:+.0}", after.burst_dps.round() - before.burst_dps.round()), ink_for_delta(after.burst_dps.round() - before.burst_dps.round(), true)),
                        ("Sustained DPS".into(), format!("{:+.0}", after.sustained_dps.round() - before.sustained_dps.round()), ink_for_delta(after.sustained_dps.round() - before.sustained_dps.round(), true)),
                    ]);
                    if after.clip_size > 0 {
                        let md = after.mag_damage.round() - before.mag_damage.round();
                        segments.push(vec![("Mag damage".into(), format!("{md:+.0}"), ink_for_delta(md, true))]);
                    }
                }
                ConsumableKind::CritChem { before, after, .. } => {
                    let cd = after.crit_chance.round() - before.crit_chance.round();
                    segments.push(vec![("Crit chance".into(), format!("{cd:+.0} pts"), ink_for_delta(cd, true))]);
                    segments.push(vec![
                        ("Burst DPS".into(), format!("{:+.0}", after.burst_dps.round() - before.burst_dps.round()), ink_for_delta(after.burst_dps.round() - before.burst_dps.round(), true)),
                        ("Sustained DPS".into(), format!("{:+.0}", after.sustained_dps.round() - before.sustained_dps.round()), ink_for_delta(after.sustained_dps.round() - before.sustained_dps.round(), true)),
                    ]);
                    if after.clip_size > 0 {
                        let md = after.mag_damage.round() - before.mag_damage.round();
                        segments.push(vec![("Mag damage".into(), format!("{md:+.0}"), ink_for_delta(md, true))]);
                    }
                }
                ConsumableKind::AccuracyChem { hip_spread_before, hip_spread_after, aim_spread_before, aim_spread_after, .. } => {
                    let hd = hip_spread_after - hip_spread_before;
                    let ad = aim_spread_after - aim_spread_before;
                    segments.push(vec![
                        ("Hip spread".into(), format!("{hd:+.2} deg"), ink_for_delta(hd, false)),
                        ("Aim spread".into(), format!("{ad:+.2} deg"), ink_for_delta(ad, false)),
                    ]);
                }
                ConsumableKind::Healing { hp_before, hp_after, .. } => {
                    let gained = hp_after - hp_before;
                    segments.push(vec![(
                        "HP".into(),
                        format!("+{gained}"),
                        if gained > 0 { Ink::Good } else { Ink::Hud },
                    )]);
                }
                ConsumableKind::Attributes { rows, .. } => {
                    segments.push(
                        rows.iter()
                            .map(|r| {
                                let d = r.after - r.before;
                                (r.label.clone(), format!("{d:+.0}"), ink_for_delta(d, r.higher_is_better))
                            })
                            .collect(),
                    );
                }
                ConsumableKind::Generic { effects } => {
                    for eff in effects.iter().take(6) {
                        c.left_fit(PAD, y, w - 2.0 * PAD, Which::Small, Ink::Hud, eff);
                        y += c.row_h;
                    }
                }
            }

            for (si, seg) in segments.iter().enumerate() {
                if si > 0 {
                    c.rule(PAD, w - PAD, y - c.row_h + 12.0);
                    y += 10.0;
                }
                for (lbl, val, tone) in seg {
                    c.kv(PAD, w - PAD, y, Which::Small, Ink::Hud, lbl, Which::Small, *tone, val);
                    y += c.row_h;
                }
            }

            c.rule(PAD, w - PAD, y - c.row_h + 12.0);
            y += 10.0;
            if let Some(risk) = v.addiction_risk {
                c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Addiction risk", Which::Small, if risk > 0 { Ink::Bad } else { Ink::Light }, &format!("{risk}%"));
                y += c.row_h;
            }
            c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Duration", Which::Small, Ink::Light, &v.duration);
            y += c.row_h;
            c.finish_balanced(y)
        }
        ViewMode::Inspect => match &v.kind {
            ConsumableKind::DamageChem { weapon_name, normal_bonus_pct, before, after } => {
                let mut left_groups = vec![
                    MasterGroup::plain(vec![
                        MasterRow::kv("Normal", fmt_value_with_delta(after.normal, after.normal.round() - before.normal.round(), ""), Ink::Hud, ink_for_delta(after.normal.round() - before.normal.round(), true)),
                        MasterRow::kv("Critical", fmt_value_with_delta(after.critical, after.critical.round() - before.critical.round(), ""), Ink::Hud, ink_for_delta(after.critical.round() - before.critical.round(), true)),
                        MasterRow::kv("Sneak", fmt_value_with_delta(after.sneak, after.sneak.round() - before.sneak.round(), ""), Ink::Hud, ink_for_delta(after.sneak.round() - before.sneak.round(), true)),
                    ]),
                    MasterGroup::plain(vec![
                        MasterRow::kv("Burst DPS", fmt_value_with_delta(after.burst_dps, after.burst_dps.round() - before.burst_dps.round(), ""), Ink::Hud, ink_for_delta(after.burst_dps.round() - before.burst_dps.round(), true)),
                        MasterRow::kv("Sustained DPS", fmt_value_with_delta(after.sustained_dps, after.sustained_dps.round() - before.sustained_dps.round(), ""), Ink::Hud, ink_for_delta(after.sustained_dps.round() - before.sustained_dps.round(), true)),
                    ]),
                ];
                if after.clip_size > 0 {
                    let md = after.mag_damage.round() - before.mag_damage.round();
                    left_groups.push(MasterGroup::plain(vec![MasterRow::kv(
                        "Mag damage",
                        fmt_value_with_delta(after.mag_damage, md, ""),
                        Ink::Hud,
                        ink_for_delta(md, true),
                    )]));
                }
                let mut eff_rows = vec![
                    MasterRow::kv("Normal damage", format!("+{normal_bonus_pct}%"), Ink::Hud, Ink::Good),
                    MasterRow::kv("Duration", &v.duration, Ink::Hud, Ink::Light),
                ];
                if let Some(risk) = v.addiction_risk {
                    eff_rows.push(MasterRow::kv("Addiction risk", format!("{risk}%"), Ink::Hud, if risk > 0 { Ink::Bad } else { Ink::Light }));
                }
                let right_groups = vec![MasterGroup::titled("EFFECT", eff_rows)];
                let (mut c, split_bottom) = render_master_shell(fonts, max_w, &v.name, &format!("with {weapon_name}"), &left_groups, &right_groups);
                let graph_top = split_bottom + 6.0;
                c.rule(PAD, c.w - PAD, graph_top);
                let bottom = draw_damage_graph_block(&mut c, graph_top, before, Some(after), "Before", Some("After"));
                c.finish(bottom)
            }
            ConsumableKind::CritChem { weapon_name, before, after } => {
                let cd = after.crit_chance.round() - before.crit_chance.round();
                let mut left_groups = vec![
                    MasterGroup::plain(vec![MasterRow::kv("Crit chance", fmt_value_with_delta(after.crit_chance, cd, "%"), Ink::Hud, ink_for_delta(cd, true))]),
                    MasterGroup::plain(vec![
                        MasterRow::kv("Burst DPS", fmt_value_with_delta(after.burst_dps, after.burst_dps.round() - before.burst_dps.round(), ""), Ink::Hud, ink_for_delta(after.burst_dps.round() - before.burst_dps.round(), true)),
                        MasterRow::kv("Sustained DPS", fmt_value_with_delta(after.sustained_dps, after.sustained_dps.round() - before.sustained_dps.round(), ""), Ink::Hud, ink_for_delta(after.sustained_dps.round() - before.sustained_dps.round(), true)),
                    ]),
                ];
                if after.clip_size > 0 {
                    let md = after.mag_damage.round() - before.mag_damage.round();
                    left_groups.push(MasterGroup::plain(vec![MasterRow::kv("Mag damage", fmt_value_with_delta(after.mag_damage, md, ""), Ink::Hud, ink_for_delta(md, true))]));
                }
                let bd = after.base_crit.round() - before.base_crit.round();
                let mut eff_rows = vec![MasterRow::kv("Duration", &v.duration, Ink::Hud, Ink::Light)];
                if let Some(risk) = v.addiction_risk {
                    eff_rows.push(MasterRow::kv("Addiction risk", format!("{risk}%"), Ink::Hud, if risk > 0 { Ink::Bad } else { Ink::Light }));
                }
                let right_groups = vec![
                    MasterGroup::titled(
                        "CRITICAL",
                        vec![
                            MasterRow::kv("Base", fmt_value_with_delta(after.base_crit, bd, "%"), Ink::Hud, ink_for_delta(bd, true)),
                            MasterRow::kv("Multiplier", format!("x{}", fmt_num(after.crit_mult)), Ink::Hud, Ink::Light),
                        ],
                    ),
                    MasterGroup::titled("EFFECT", eff_rows),
                ];
                let (mut c, split_bottom) = render_master_shell(fonts, max_w, &v.name, &format!("with {weapon_name}"), &left_groups, &right_groups);
                let graph_top = split_bottom + 6.0;
                c.rule(PAD, c.w - PAD, graph_top);
                let bottom = draw_damage_graph_block(&mut c, graph_top, before, Some(after), "Before", Some("After"));
                c.finish(bottom)
            }
            ConsumableKind::AccuracyChem {
                weapon_name,
                hip_spread_before,
                hip_spread_after,
                hip_cm_before,
                hip_cm_after,
                aim_spread_before,
                aim_spread_after,
                aim_cm_before,
                aim_cm_after,
            } => {
                let hd = hip_spread_after - hip_spread_before;
                let hgd = hip_cm_after - hip_cm_before;
                let ad = aim_spread_after - aim_spread_before;
                let agd = aim_cm_after - aim_cm_before;
                let left_groups = vec![MasterGroup::titled(
                    "ACCURACY",
                    vec![
                        MasterRow::kv("Hip spread", format!("{hip_spread_after:.2} deg ({hd:+.2})"), Ink::Hud, ink_for_delta(hd, false)),
                        MasterRow::kv("Hip group  25 m", format!("{hip_cm_after} cm ({hgd:+} cm)"), Ink::Hud, ink_for_delta(hgd as f32, false)),
                        MasterRow::kv("Aim spread", format!("{aim_spread_after:.2} deg ({ad:+.2})"), Ink::Hud, ink_for_delta(ad, false)),
                        MasterRow::kv("Aim group  25 m", format!("{aim_cm_after} cm ({agd:+} cm)"), Ink::Hud, ink_for_delta(agd as f32, false)),
                    ],
                )];
                let mut eff_rows = vec![
                    MasterRow::kv("Weapon sway", "Eliminated", Ink::Hud, Ink::Good),
                    MasterRow::kv("Actor spread", "0 deg", Ink::Hud, Ink::Good),
                    MasterRow::kv("Duration", &v.duration, Ink::Hud, Ink::Light),
                ];
                if let Some(risk) = v.addiction_risk {
                    eff_rows.push(MasterRow::kv("Addiction risk", format!("{risk}%"), Ink::Hud, if risk > 0 { Ink::Bad } else { Ink::Light }));
                }
                let right_groups = vec![MasterGroup::titled("EFFECT", eff_rows)];
                let (mut c, split_bottom) = render_master_shell(fonts, max_w, &v.name, &format!("with {weapon_name}"), &left_groups, &right_groups);
                let diag_top = split_bottom + 6.0;
                c.rule(PAD, c.w - PAD, diag_top);
                let bottom = draw_dual_accuracy_block(
                    &mut c,
                    diag_top,
                    *hip_spread_before,
                    *hip_spread_after,
                    *hip_cm_before,
                    *hip_cm_after,
                    *aim_spread_before,
                    *aim_spread_after,
                    *aim_cm_before,
                    *aim_cm_after,
                );
                c.finish(bottom)
            }
            ConsumableKind::Healing { hp_before, hp_after, hp_max, heal_amount } => {
                let gained = hp_after - hp_before;
                let unused = (heal_amount - gained).max(0);
                let left_groups = vec![MasterGroup::plain(vec![MasterRow::kv(
                    "HP",
                    format!("{hp_after} (+{gained})"),
                    Ink::Hud,
                    if gained > 0 { Ink::Good } else { Ink::Hud },
                )])];
                let mut eff_rows = vec![
                    MasterRow::kv("Restore HP", format!("+{heal_amount} HP"), Ink::Hud, Ink::Good),
                    MasterRow::kv("Unused healing", format!("{unused} HP"), Ink::Hud, if unused > 0 { Ink::Bad } else { Ink::Hud }),
                    MasterRow::kv("Duration", &v.duration, Ink::Hud, Ink::Light),
                ];
                if let Some(risk) = v.addiction_risk {
                    eff_rows.push(MasterRow::kv("Addiction risk", format!("{risk}%"), Ink::Hud, if risk > 0 { Ink::Bad } else { Ink::Light }));
                }
                let right_groups = vec![MasterGroup::titled("EFFECT", eff_rows)];
                let (mut c, split_bottom) = render_master_shell(fonts, max_w, &v.name, "", &left_groups, &right_groups);
                let bar_top = split_bottom + 6.0;
                c.rule(PAD, c.w - PAD, bar_top);
                let hdr_y = bar_top + 30.0;
                c.kv(PAD, c.w - PAD, hdr_y, Which::Head, Ink::Hud, "Health after use", Which::Small, if gained > 0 { Ink::Good } else { Ink::Hud }, &format!("{hp_before} -> {hp_after} / {hp_max}"));
                c.vectors.extend(segmented_bar(PAD, hdr_y + 14.0, c.w - 2.0 * PAD, 18.0, *hp_before as f32, *hp_after as f32, *hp_max as f32, GOOD, None));
                c.finish(hdr_y + 52.0)
            }
            ConsumableKind::Attributes { rows, bars } => {
                let left_groups = vec![MasterGroup::plain(
                    rows.iter()
                        .map(|r| {
                            let d = r.after - r.before;
                            MasterRow::kv(&r.label, fmt_value_with_delta(r.after, d, r.suffix), Ink::Hud, ink_for_delta(d, r.higher_is_better))
                        })
                        .collect(),
                )];
                let mut eff_rows = vec![MasterRow::kv("Duration", &v.duration, Ink::Hud, Ink::Light)];
                if let Some(risk) = v.addiction_risk {
                    eff_rows.push(MasterRow::kv("Addiction risk", format!("{risk}%"), Ink::Hud, if risk > 0 { Ink::Bad } else { Ink::Light }));
                }
                let right_groups = vec![MasterGroup::titled("EFFECT", eff_rows)];
                let (mut c, split_bottom) = render_master_shell(fonts, max_w, &v.name, "", &left_groups, &right_groups);
                if bars.is_empty() {
                    c.finish(split_bottom + 14.0)
                } else {
                    let bar_top = split_bottom + 6.0;
                    c.rule(PAD, c.w - PAD, bar_top);
                    let hdr_y = bar_top + 30.0;
                    let cols = bars.len().min(2);
                    let col_w = (c.w - 2.0 * PAD - if cols == 2 { 24.0 } else { 0.0 }) / cols as f32;
                    for (i, (lbl, b, a, m)) in bars.iter().take(2).enumerate() {
                        let x0 = PAD + i as f32 * (col_w + 24.0);
                        c.kv(x0, x0 + col_w, hdr_y, Which::Small, Ink::Hud, lbl, Which::Small, Ink::Good, &format!("{} -> {}", fmt_num(*b), fmt_num(*a)));
                        c.vectors.extend(segmented_bar(x0, hdr_y + 12.0, col_w, 16.0, *b, *a, *m, GOOD, None));
                    }
                    c.finish(hdr_y + 48.0)
                }
            }
            ConsumableKind::Generic { effects } => {
                let w = 440.0f32.min(max_w);
                let mut c = Canvas::new(fonts, w);
                c.left_fit(PAD, 36.0, w - 2.0 * PAD, Which::Head, Ink::CrimeTitle, &v.name);
                c.rule(PAD, w - PAD, 50.0);
                let mut y = 82.0;
                for eff in effects.iter().take(6) {
                    c.left_fit(PAD, y, w - 2.0 * PAD, Which::Small, Ink::Hud, eff);
                    y += c.row_h;
                }
                c.rule(PAD, w - PAD, y - c.row_h + 12.0);
                y += 10.0;
                if let Some(risk) = v.addiction_risk {
                    c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Addiction risk", Which::Small, if risk > 0 { Ink::Bad } else { Ink::Light }, &format!("{risk}%"));
                    y += c.row_h;
                }
                c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Duration", Which::Small, Ink::Light, &v.duration);
                y += c.row_h;
                c.finish_balanced(y)
            }
        },
    }
}

fn layout_craft(v: &CraftView, mode: ViewMode, fonts: &Fonts, max_w: f32) -> Laid {
    let detail = mode == ViewMode::Inspect;
    let w = (if detail { 460.0f32 } else { 360.0 }).min(max_w);
    let mut c = Canvas::new(fonts, w);
    let mut y = 34.0;
    if detail {
        c.left_fit(PAD, 36.0, w - 2.0 * PAD, Which::Head, Ink::CrimeTitle, &v.name);
        c.rule(PAD, w - PAD, 50.0);
        y = 82.0;
    }
    let (status, st_ink) = if v.can_craft_after {
        ("Can craft".to_string(), Ink::Good)
    } else if let Some(sn) = &v.skill_name {
        if v.skill_have < v.skill_need {
            (format!("Need {sn} {}", v.skill_need), Ink::Bad)
        } else {
            ("Missing parts".into(), Ink::Hud)
        }
    } else {
        ("Missing parts".into(), Ink::Hud)
    };
    c.kv(PAD, w - PAD, y, Which::Small, Ink::Hud, &v.recipe_name, Which::Small, st_ink, &status);
    y += c.row_h;

    if detail {
        if let Some(sn) = &v.skill_name {
            c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Workbench", Which::Small, if v.skill_have >= v.skill_need { Ink::Hud } else { Ink::Bad }, &format!("{sn} {} / {}", v.skill_have, v.skill_need));
            y += c.row_h;
        }
        c.rule(PAD, w - PAD, y - c.row_h + 12.0);
        y += 10.0;
        for ing in &v.ingredients {
            let ink = if ing.is_target { Ink::Good } else { Ink::Hud };
            let cnt = if ing.is_target {
                format!("{} -> {} / {}", ing.owned, ing.owned + 1, ing.needed)
            } else {
                format!("{} / {}", ing.owned, ing.needed)
            };
            c.kv(PAD, w - PAD, y, Which::Small, ink, &ing.name, Which::Small, if ing.is_target { Ink::Good } else { Ink::Light }, &cnt);
            y += c.row_h;
        }
        c.rule(PAD, w - PAD, y - c.row_h + 12.0);
        y += 10.0;
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Weight", Which::Small, Ink::Light, &fmt_num(v.weight));
        y += c.row_h;
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Base value", Which::Small, Ink::Light, &format!("{} caps", v.base_value));
        y += c.row_h;
    } else {
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "In inventory", Which::Small, Ink::Good, &format!("{} -> {}", v.in_inventory, v.in_inventory + 1));
        y += c.row_h;
    }

    if v.weight > 0.0 {
        let after = v.carried_weight + v.weight;
        let over = after > v.max_weight;
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "After pickup", Which::Small, if over { Ink::Bad } else { Ink::Light }, &format!("{} / {}", fmt_num(after), fmt_num(v.max_weight)));
        y += c.row_h;
        if detail {
            let max = v.max_weight.max(after);
            c.vectors.extend(segmented_bar(PAD, y - c.row_h + 12.0, w - 2.0 * PAD, 14.0, v.carried_weight, after, max, if over { BAD } else { LIGHT }, Some(v.max_weight)));
            y += 22.0;
        }
        if over {
            c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Over limit", Which::Small, Ink::Bad, &format!("{} lb", fmt_num(after - v.max_weight)));
            y += c.row_h;
        }
    }

    c.finish_balanced(y)
}

fn layout_misc(v: &MiscView, mode: ViewMode, fonts: &Fonts, max_w: f32) -> Laid {
    let detail = mode == ViewMode::Inspect;
    let w = (if detail { 420.0f32 } else { 320.0 }).min(max_w);
    let mut c = Canvas::new(fonts, w);
    let mut y = 34.0;
    if detail {
        c.left_fit(PAD, 36.0, w - 2.0 * PAD, Which::Head, Ink::CrimeTitle, &v.name);
        c.rule(PAD, w - PAD, 50.0);
        y = 82.0;
    }
    for eff in &v.ammo_effects {
        c.left_fit(PAD, y, w - 2.0 * PAD, Which::Small, Ink::Hud, eff);
        y += c.row_h;
    }
    if detail {
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Weight", Which::Small, Ink::Light, &fmt_num(v.weight));
        y += c.row_h;
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Base value", Which::Small, Ink::Light, &format!("{} caps", v.base_value));
        y += c.row_h;
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "In inventory", Which::Small, Ink::Good, &format!("{} -> {}", v.in_inventory, v.in_inventory + 1));
        y += c.row_h;
    }
    if v.weight > 0.0 && v.base_value > 0 {
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Value per lb", Which::Small, Ink::Light, &format!("{} caps", fmt_num(v.base_value as f32 / v.weight)));
        y += c.row_h;
    }
    if v.weight > 0.0 {
        let after = v.carried_weight + v.weight;
        let over = after > v.max_weight;
        c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "After pickup", Which::Small, if over { Ink::Bad } else { Ink::Light }, &format!("{} / {}", fmt_num(after), fmt_num(v.max_weight)));
        y += c.row_h;
        if detail {
            let max = v.max_weight.max(after);
            c.vectors.extend(segmented_bar(PAD, y - c.row_h + 12.0, w - 2.0 * PAD, 14.0, v.carried_weight, after, max, if over { BAD } else { LIGHT }, Some(v.max_weight)));
            y += 22.0;
        }
        if over {
            c.kv(PAD, w - PAD, y, Which::Small, Ink::Dim, "Over limit", Which::Small, Ink::Bad, &format!("{} lb", fmt_num(after - v.max_weight)));
            y += c.row_h;
        }
    }
    c.finish_balanced(y)
}

/// Lay out a [`QuickViewModel`] in the active [`ViewMode`] (`Hover` or `Inspect`) [design].
pub fn layout_quick_view(model: &QuickViewModel, mode: ViewMode, fonts: &Fonts, max_w: f32) -> Laid {
    let _ = group_cm_at_25m;
    match model {
        QuickViewModel::Weapon(v) => layout_weapon(v, mode, fonts, max_w),
        QuickViewModel::Armor(v) => layout_armor(v, mode, fonts, max_w),
        QuickViewModel::Consumable(v) => layout_consumable(v, mode, fonts, max_w),
        QuickViewModel::Craft(v) => layout_craft(v, mode, fonts, max_w),
        QuickViewModel::Misc(v) => layout_misc(v, mode, fonts, max_w),
    }
}
