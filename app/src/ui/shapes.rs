//! 02 ASSIGN ROLES: the shapes table.
//!
//! Every row's role / quantity / allowed angles / mirror override is a field
//! on `ShapeRow`, not a DOM node - so unlike the web version this table is
//! rebuilt from state each frame. That removes the append-only constraint,
//! the renumbering pass that existed to patch it up, and the bug where a
//! language switch left already-created rows labelled in the old language.

use egui::RichText;

use super::state::{bounds_of, MirrorRule, Role, RotRule};
use super::{canvas, shell, theme, App};

pub fn panel(app: &mut App, ui: &mut egui::Ui) {
    // With nothing imported this used to render nothing at all, so the first
    // thing a new operator saw was step 01 alone above empty space - no sign
    // that there were further steps or what they would ask for. The heading
    // stays put and says what will land here.
    if app.shapes.is_empty() {
        shell::panel_frame(ui, |ui| {
            shell::heading(app, ui, "02", "heading_roles_text");
            shell::heading_rule(ui);
            ui.label(RichText::new(app.t("roles_empty")).color(theme::DIM()));
        });
        return;
    }
    shell::panel_frame(ui, |ui| {
        ui.horizontal(|ui| {
            shell::heading(app, ui, "02", "heading_roles_text");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let name = app.t("heading_roles_text");
                let mut open = !app.shapes_collapsed;
                if shell::disclosure(ui, &mut open, name).changed() {
                    app.shapes_collapsed = !open;
                }
                let any_selected = app.shapes.iter().any(|s| s.selected);
                if ui
                    .add_enabled(any_selected && !app.controls_locked(), egui::Button::new(app.t("library_save_selected")))
                    .on_hover_text(app.t("library_save_selected_tooltip"))
                    .clicked()
                {
                    super::library::save_selected_parts(app);
                }
                if ui
                    .add_enabled(any_selected && !app.controls_locked(), egui::Button::new(RichText::new(app.t("btn_remove_selected")).color(theme::ERROR())))
                    .on_hover_text(app.t("btn_remove_selected_tooltip"))
                    .clicked()
                {
                    app.confirm_remove = true;
                }
                if ui.add_enabled(!app.controls_locked(), egui::Button::new(app.t("btn_mark_all_sheets"))).on_hover_text(app.t("btn_mark_all_sheets_tooltip")).clicked() {
                    app.shapes.iter_mut().for_each(|s| s.role = Role::Sheet);
                }
                if ui.add_enabled(!app.controls_locked(), egui::Button::new(app.t("btn_mark_all_parts"))).on_hover_text(app.t("btn_mark_all_parts_tooltip")).clicked() {
                    app.shapes.iter_mut().for_each(|s| s.role = Role::Part);
                }
            });
        });
        shell::heading_rule(ui);
        ui.label(RichText::new(app.t("roles_hint")).color(theme::DIM()).small());

        if app.shapes_collapsed {
            return;
        }
        ui.add_space(6.0);
        find_row(app, ui);
        bulk_row(app, ui);
        table(app, ui);
    });
}

/// Apply one value to every ticked row at once.
///
/// The table already had multi-select (it drives REMOVE SELECTED), but every
/// per-row value still had to be set one row at a time - so a job of eighty
/// imported parts meant eighty dropdown interactions to say the one thing
/// that was true of all of them. Grain is the case that forced this: it is a
/// property of the material, so it is almost always the same answer for the
/// whole job.
fn bulk_row(app: &mut App, ui: &mut egui::Ui) {
    let lang = app.prefs.lang;
    let selected = app.shapes.iter().filter(|s| s.selected).count();
    // Disabled rather than hidden when nothing is ticked: a control that
    // appears only once you have already done the thing it depends on is a
    // control nobody discovers.
    let enabled = selected > 0 && !app.controls_locked();

    ui.horizontal(|ui| {
        ui.label(RichText::new(super::i18n::t(lang, "bulk_label")).color(theme::DIM()).small()).on_hover_text(super::i18n::t(lang, "bulk_tooltip"));

        let mut applied = false;
        ui.add_enabled_ui(enabled, |ui| {
            shell::choice(ui, "bulk_rot", &mut app.bulk_rot, &RotRule::ALL, |r| super::i18n::t(lang, r.key()).to_string());
            let rot = app.bulk_rot;
            if ui.button(super::i18n::t(lang, "th_grain")).clicked() {
                app.shapes.iter_mut().filter(|s| s.selected).for_each(|s| s.rot = rot);
                applied = true;
            }

            shell::choice(ui, "bulk_mirror", &mut app.bulk_mirror, &MirrorRule::ALL, |m| super::i18n::t(lang, m.key()).to_string());
            let mirror = app.bulk_mirror;
            if ui.button(super::i18n::t(lang, "th_part_mirror")).clicked() {
                app.shapes.iter_mut().filter(|s| s.selected).for_each(|s| s.mirror = mirror);
                applied = true;
            }

            ui.add(shell::number(&mut app.bulk_qty, 0.2, 0..=100_000));
            let qty = app.bulk_qty;
            if ui.button(super::i18n::t(lang, "bulk_apply_qty")).clicked() {
                app.shapes.iter_mut().filter(|s| s.selected).for_each(|s| s.qty = qty);
                applied = true;
            }
        });

        if applied {
            // Said out loud because the change lands on rows that may be
            // scrolled out of sight - otherwise pressing the button looks
            // like it did nothing at all.
            let msg = super::i18n::tv(lang, "bulk_applied", &[("n", &selected.to_string())]);
            app.console.log(super::console::Kind::Plain, msg);
        }
    });
    ui.add_space(4.0);
}

/// Filter and sort, for a job with more rows than fit on screen.
///
/// **Sorting reorders `app.shapes` itself** rather than keeping a display
/// order beside it. There is nothing to preserve: `dto::expand_parts` sorts
/// the parts by decreasing area for the nest regardless, so table order is
/// presentation only - and a second ordering to keep in sync with the rows,
/// the selection and the bulk apply is a standing bug waiting to happen.
///
/// **Filtering deselects what it hides**, so "selected" always means "ticked
/// and on screen". Without that, SELECT ALL under a filter arms rows the user
/// cannot see, and REMOVE SELECTED then deletes them.
fn find_row(app: &mut App, ui: &mut egui::Ui) {
    let lang = app.prefs.lang;
    let locked = app.controls_locked();
    ui.horizontal(|ui| {
        ui.label(RichText::new(super::i18n::t(lang, "filter_label")).color(theme::DIM()).small());
        let before = app.shape_filter.clone();
        ui.add(egui::TextEdit::singleline(&mut app.shape_filter).desired_width(160.0).hint_text(super::i18n::t(lang, "filter_hint")))
            .on_hover_text(super::i18n::t(lang, "filter_tooltip"));
        if app.shape_filter != before {
            let needle = app.shape_filter.to_lowercase();
            app.shapes.iter_mut().filter(|r| !matches_filter(r, &needle)).for_each(|r| r.selected = false);
            app.select_all = false;
        }
        if !app.shape_filter.is_empty() {
            let shown = app.shapes.iter().filter(|r| matches_filter(r, &app.shape_filter.to_lowercase())).count();
            ui.label(
                RichText::new(super::i18n::tv(lang, "filter_count", &[("shown", &shown.to_string()), ("total", &app.shapes.len().to_string())]))
                    .color(theme::DIM())
                    .small(),
            );
        }

        ui.add_enabled_ui(!locked, |ui| {
            ui.label(RichText::new(super::i18n::t(lang, "sort_label")).color(theme::DIM()).small());
            if ui.button(super::i18n::t(lang, "sort_name")).on_hover_text(super::i18n::t(lang, "sort_tooltip")).clicked() {
                app.shapes.sort_by_key(|a| a.file.to_lowercase());
            }
            if ui.button(super::i18n::t(lang, "sort_size")).on_hover_text(super::i18n::t(lang, "sort_tooltip")).clicked() {
                // Biggest first: the parts that decide whether a job fits are
                // the ones worth looking at, and they are the ones the engine
                // seeds with too.
                app.shapes.sort_by(|a, b| b.area.total_cmp(&a.area));
            }
            if ui.button(super::i18n::t(lang, "sort_qty")).on_hover_text(super::i18n::t(lang, "sort_tooltip")).clicked() {
                app.shapes.sort_by(|a, b| b.qty.cmp(&a.qty));
            }
            if ui.button(super::i18n::t(lang, "sort_role")).on_hover_text(super::i18n::t(lang, "sort_tooltip")).clicked() {
                // Sheets first - they are what everything else is placed on,
                // and there are usually one or two of them among a hundred
                // parts.
                app.shapes.sort_by_key(|r| r.role != Role::Sheet);
            }
        });
    });
    ui.add_space(4.0);
}

/// Case-insensitive substring of the source name. `needle` is expected
/// already lowercased by the caller - it is compared against every row on
/// every frame.
fn matches_filter(row: &super::state::ShapeRow, needle: &str) -> bool {
    needle.is_empty() || row.file.to_lowercase().contains(needle)
}

/// Every row is as tall as its preview, so this is the height everything else
/// in the row aligns against.
const THUMBNAIL: f32 = 88.0;

/// Lays one grid cell out vertically centred.
///
/// Without it a row is as tall as its 88px thumbnail while its checkbox and
/// labels sit pinned to the top, so the tick box appears to belong to the row
/// above the text beside it. Centring reads as one row instead of two.
fn cell<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), add).inner
}

fn table(app: &mut App, ui: &mut egui::Ui) {
    let locked = app.controls_locked();
    let lang = app.prefs.lang;
    let accent = theme::ACCENT();
    // Which parts count as "closes the sheet" - computed once for the whole
    // table rather than per row, since the reference sheet is job-wide.
    let sheet_area = app.largest_sheet_area();
    let threshold = app.cfg.dominant_threshold;
    let needle = app.shape_filter.to_lowercase();
    // Read once for the whole table - `ui.input` inside the row loop would
    // ask the same question per row per frame.
    let (tab, shift_tab, shift_held) =
        ui.input(|i| (i.key_pressed(egui::Key::Tab) && !i.modifiers.shift, i.key_pressed(egui::Key::Tab) && i.modifiers.shift, i.modifiers.shift));

    // Takes whatever height is going, rather than a fixed 560px that left a
    // band of empty panel below a long list on a tall window - and still
    // scrolls when the list outgrows the space. The floor stops the table
    // collapsing to nothing on a short window.
    const MIN_TABLE_HEIGHT: f32 = 200.0;
    let available = ui.available_height().max(MIN_TABLE_HEIGHT);

    egui::ScrollArea::vertical().max_height(available).auto_shrink([false, true]).show(ui, |ui| {
        // `min_row_height` is what makes vertical centring mean anything here: a
        // grid row is otherwise only as tall as its own content, so centring a
        // checkbox in it centres it against its own height and nothing moves.
        // Every data row is as tall as its thumbnail, so that is the height to
        // align against. It also makes the header row that tall, which is a
        // little airy - a fair trade for the alignment, and the alternative
        // (relying on egui's previous-frame row sizing) was not verified.
        egui::Grid::new("shapes").striped(true).num_columns(13).spacing([8.0, 4.0]).min_row_height(THUMBNAIL).show(ui, |ui| {
            let mut select_all = app.select_all;
            if cell(ui, |ui| ui.checkbox(&mut select_all, "").on_hover_text(super::i18n::t(lang, "select_all_tooltip"))).changed() {
                app.select_all = select_all;
                // Visible rows only - see `find_row`.
                app.shapes.iter_mut().filter(|r| matches_filter(r, &needle)).for_each(|s| s.selected = select_all);
            }
            for key in ["th_index", "th_name", "th_bbox", "th_preview", "th_role", "th_qty"] {
                cell(ui, |ui| ui.label(RichText::new(super::i18n::t(lang, key)).color(theme::DIM()).small()));
            }
            cell(ui, |ui| ui.label(RichText::new(super::i18n::t(lang, "th_price")).color(theme::DIM()).small()).on_hover_text(super::i18n::t(lang, "th_price_tooltip")));
            cell(ui, |ui| ui.label(RichText::new(super::i18n::t(lang, "th_grain")).color(theme::DIM()).small()).on_hover_text(super::i18n::t(lang, "th_grain_tooltip")));
            cell(ui, |ui| ui.label(RichText::new(super::i18n::t(lang, "th_part_mirror")).color(theme::DIM()).small()).on_hover_text(super::i18n::t(lang, "th_part_mirror_tooltip")));
            cell(ui, |ui| ui.label(RichText::new(super::i18n::t(lang, "th_keep_holes")).color(theme::DIM()).small()).on_hover_text(super::i18n::t(lang, "th_keep_holes_tooltip")));
            cell(ui, |ui| ui.label(RichText::new(super::i18n::t(lang, "th_fill")).color(theme::DIM()).small()).on_hover_text(super::i18n::t(lang, "th_fill_tooltip")));
            cell(ui, |ui| ui.label(RichText::new(super::i18n::t(lang, "th_dominant")).color(theme::DIM()).small()).on_hover_text(super::i18n::t(lang, "th_dominant_tooltip")));
            ui.end_row();

            // Collected during the loop and acted on after it, because the loop
            // holds `app.shapes` borrowed mutably one row at a time - a
            // shift-click on row 40 has to reach rows 3..40, and a quantity
            // typed into one ticked row has to reach every other ticked row.
            let mut qty_ids: Vec<egui::Id> = Vec::new();
            let mut focus_qty: Option<i64> = None;
            let mut spread_qty: Option<usize> = None;
            let mut range_click: Option<usize> = None;
            let mut anchor = app.select_anchor;
            let previously_focused = app.qty_focus;
            let mut still_focused = None;

            for (visible, (index, row)) in app.shapes.iter_mut().enumerate().filter(|(_, r)| matches_filter(r, &needle)).enumerate() {
                let tick = cell(ui, |ui| ui.add_enabled_ui(!locked, |ui| ui.checkbox(&mut row.selected, "")).inner);
                if tick.clicked() {
                    // VS Code's rule: a plain click moves the anchor, a
                    // shift-click extends from it.
                    if shift_held {
                        range_click = Some(visible);
                    } else {
                        anchor = Some(visible);
                    }
                }
                cell(ui, |ui| ui.label(RichText::new((index + 1).to_string()).color(theme::DIM())));
                cell(ui, |ui| ui.label(format!("{}-{}", row.file, index + 1)));
                let b = bounds_of(&row.poly.points);
                cell(ui, |ui| ui.label(RichText::new(format!("{:.1} x {:.1}", b.w(), b.h())).color(theme::DIM())));
                canvas::thumbnail(ui, &row.poly, THUMBNAIL, None);

                cell(ui, |ui| {
                    ui.add_enabled_ui(!locked, |ui| {
                        shell::choice(ui, &format!("role{}", row.ui_id), &mut row.role, &Role::ALL, |r| super::i18n::t(lang, r.key()).to_string());
                    })
                });
                let qty = cell(ui, |ui| ui.add_enabled_ui(!locked && !row.filler, |ui| ui.add(shell::number(&mut row.qty, 0.2, 0..=100_000))).inner);
                // Tab out of a quantity lands on the next quantity, not on
                // the role dropdown three widgets later. `qty_ids.len()` is
                // this row's own index until the push below.
                if qty.has_focus() {
                    still_focused = Some(qty.id);
                }
                if previously_focused == Some(qty.id) {
                    let here = qty_ids.len() as i64;
                    if tab {
                        focus_qty = Some(here + 1);
                    } else if shift_tab {
                        focus_qty = Some(here - 1);
                    }
                }
                qty_ids.push(qty.id);
                if qty.changed() && row.selected {
                    spread_qty = Some(row.qty);
                }
                cell(ui, |ui| ui.add_enabled_ui(!locked && row.role == Role::Sheet, |ui| ui.add(shell::number(&mut row.price, 1.0, 0.0..=1e12).max_decimals(2))).inner.on_hover_text(super::i18n::t(lang, "th_price_tooltip")));
                cell(ui, |ui| {
                    ui.add_enabled_ui(!locked && row.role == Role::Part, |ui| {
                        shell::choice(ui, &format!("rot{}", row.ui_id), &mut row.rot, &RotRule::ALL, |r| super::i18n::t(lang, r.key()).to_string());
                    })
                });
                cell(ui, |ui| {
                    ui.add_enabled_ui(!locked && row.role == Role::Part, |ui| {
                        shell::choice(ui, &format!("mir{}", row.ui_id), &mut row.mirror, &MirrorRule::ALL, |m| super::i18n::t(lang, m.key()).to_string());
                    })
                });

                cell(ui, |ui| {
                    ui.add_enabled_ui(!locked && row.role == Role::Part, |ui| {
                        ui.checkbox(&mut row.no_hole_nesting, "").on_hover_text(super::i18n::t(lang, "th_keep_holes_tooltip"));
                    })
                });
                cell(ui, |ui| {
                    ui.add_enabled_ui(!locked && row.role == Role::Part, |ui| {
                        ui.checkbox(&mut row.filler, "").on_hover_text(super::i18n::t(lang, "th_fill_tooltip"));
                    })
                });

                let dominant = row.role == Role::Part && sheet_area > 0.0 && row.area >= threshold * sheet_area;
                cell(ui, |ui| {
                    if dominant {
                        ui.label(RichText::new(super::i18n::t(lang, "dominant_closes_sheet")).color(accent).small())
                    } else {
                        ui.label("")
                    }
                });
                ui.end_row();
            }

            if let Some(to) = range_click {
                let from = anchor.unwrap_or(to);
                let (lo, hi) = (from.min(to), from.max(to));
                app.shapes
                    .iter_mut()
                    .filter(|r| matches_filter(r, &needle))
                    .enumerate()
                    .filter(|(v, _)| (lo..=hi).contains(v))
                    .for_each(|(_, r)| r.selected = true);
                anchor = Some(from);
            }
            app.select_anchor = anchor;
            app.qty_focus = still_focused;

            if let Some(q) = spread_qty {
                app.shapes.iter_mut().filter(|r| r.selected).for_each(|r| r.qty = q);
            }

            // Wraps at both ends, so tabbing off the last row returns to the
            // first rather than escaping the table.
            if let (Some(target), false) = (focus_qty, qty_ids.is_empty()) {
                let id = qty_ids[target.rem_euclid(qty_ids.len() as i64) as usize];
                ui.memory_mut(|m| m.request_focus(id));
                // Land with the old value selected, so the next keystroke
                // replaces it. Without this, tabbing into a field showing 1
                // and typing 5 gives 15. The end cursor is clamped to the
                // real text length when the field renders.
                let mut state = egui::text_edit::TextEditState::default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(usize::MAX))));
                state.store(ui.ctx(), id);
            }
        });
    });
}
