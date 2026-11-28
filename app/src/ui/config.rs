//! CONFIGURE: the job's own settings, plus rotations and one search switch.
//!
//! Every field keeps the plain-language tooltip the web UI gave it - these
//! are job parameters a shop-floor operator sets, not developer knobs.
//!
//! **The search knobs are gone from the window** (2026-11-28). Runs and their
//! escalation, population, mutation, generations, placement type, dominant
//! threshold, cleanup, threads and seed were measured on the bench board and
//! none of them moved a sheet at any value tried, so the window ships the
//! defaults (`ConfigForm::default`) and the CLI keeps every flag. `SEARCH
//! HARDER` is the one way left to spend more time: it sets
//! `SEARCH_HARDER_GENERATIONS` generations.

use egui::RichText;

use super::state::SEARCH_HARDER_GENERATIONS;
use super::{shell, theme, App};

pub fn panel(app: &mut App, ui: &mut egui::Ui) {
    let lang = app.prefs.lang;
    fn tr(lang: super::i18n::Lang, k: &str) -> &str {
        super::i18n::t(lang, k)
    }
    let t = |k: &'static str| tr(lang, k);
    ui.add_enabled_ui(!app.controls_locked(), |ui| {
        shell::number_row(ui, t("margin_label"), t("margin_tooltip"), &mut app.cfg.margin, 0.1, 0.0..=1000.0);
        shell::number_row(ui, t("spacing_label"), t("spacing_tooltip"), &mut app.cfg.spacing, 0.1, 0.0..=1000.0);
        shell::number_row(ui, t("kerf_label"), t("kerf_tooltip"), &mut app.cfg.kerf, 0.05, 0.0..=100.0);
        shell::number_row(ui, t("rotations_label"), t("rotations_tooltip"), &mut app.cfg.rotations, 0.1, 1..=64);

        ui.add_space(6.0);
        // Mirroring is deliberately loud. A flipped part is only the same
        // part if the material has no side - no grain, no coating, no printed
        // face - and no asymmetric feature has to stay on one face. Flipping
        // one that does have a side silently produces scrap.
        ui.horizontal(|ui| {
            shell::help_bubble(ui.checkbox(&mut app.cfg.mirror, t("mirror_label")), t("mirror_label"), t("mirror_tooltip"));
            if app.cfg.mirror {
                ui.label(RichText::new(t("mirror_on_badge")).color(theme::ERROR()).strong().family(theme::heavy()));
            }
        });
        if app.cfg.mirror {
            ui.label(RichText::new(t("mirror_hint")).color(theme::ERROR()).small());
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            shell::help_bubble(ui.checkbox(&mut app.cfg.small_centre, t("small_centre_label")), t("small_centre_label"), t("small_centre_tooltip"));
        });
        if app.cfg.small_centre {
            shell::number_row(ui, t("small_size_label"), t("small_size_tooltip"), &mut app.cfg.small_size, 1.0, 1.0..=10_000.0);
        }

        // Hold-down rollers. Here beside the other small-part setting, where
        // the job is set up, though the values are the machine's and stay in
        // prefs (saved across jobs). Any change re-checks the shown result.
        ui.add_space(6.0);
        let rollers_before = (app.prefs.rollers_on, app.prefs.roller_gap, app.prefs.roller_along_x);
        ui.horizontal(|ui| {
            shell::help_bubble(ui.checkbox(&mut app.prefs.rollers_on, t("rollers_label")), t("rollers_label"), t("rollers_tooltip"));
        });
        if app.prefs.rollers_on {
            shell::number_row(ui, t("roller_gap_label"), t("roller_gap_tooltip"), &mut app.prefs.roller_gap, 1.0, 1.0..=10_000.0);
            ui.horizontal(|ui| {
                ui.add_space(shell::LABEL_W);
                ui.selectable_value(&mut app.prefs.roller_along_x, true, t("roller_axis_x"));
                ui.selectable_value(&mut app.prefs.roller_along_x, false, t("roller_axis_y"));
            });
        }
        if (app.prefs.rollers_on, app.prefs.roller_gap, app.prefs.roller_along_x) != rollers_before {
            app.request_audit("roller settings");
        }

        ui.add_space(8.0);
        let mut harder = app.cfg.generations >= SEARCH_HARDER_GENERATIONS;
        if shell::help_bubble(ui.checkbox(&mut harder, t("search_harder_label")), t("search_harder_label"), t("search_harder_tooltip")).changed() {
            app.cfg.generations = if harder { SEARCH_HARDER_GENERATIONS } else { 1 };
        }
    });
}
