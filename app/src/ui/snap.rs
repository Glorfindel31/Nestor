//! Headless screenshots of the real window, for looking at the UI without
//! sitting in front of it.
//!
//! Each scenario drives the actual `App` (real worker threads, real engine)
//! through `egui_kittest`, then writes `target/snap/<name>.png` and
//! `<name>.tree.txt` (the AccessKit tree: every label, role and value).
//! They are views, not golden tests, so they assert only that the app
//! reached the state the picture claims to show.
//!
//! `#[ignore]`d because they need a GPU adapter (wgpu) and take seconds:
//! `cargo test -p rustynesting snap -- --ignored --test-threads=1`

use super::{state::Role, App};
use crate::dto::{PointDto, PolygonDto};
use egui_kittest::Harness;
use std::time::{Duration, Instant};

fn out_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/snap")
}

/// The window at its real launch size (`lib.rs`), with its user files in a
/// throwaway directory instead of `%APPDATA%`.
fn harness() -> Harness<'static, App> {
    harness_sized([1280.0, 700.0])
}

fn harness_sized(size: [f32; 2]) -> Harness<'static, App> {
    let home = out_dir().join("home");
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("snapshot home");
    std::env::set_var("NESTOR_HOME", &home);
    let mut h = Harness::builder().with_size(size).wgpu().build_eframe(|cc| App::new(cc));
    // First-launch help covers the middle of the window.
    h.state_mut().help_open = false;
    h.run_steps(3);
    h
}

/// Steps until `done` holds. Imports and nests run on real threads, so this
/// waits on wall-clock time, not frame count.
fn run_until(h: &mut Harness<'_, App>, what: &str, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !done(h.state()) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
    h.run_steps(3);
}

fn save(h: &mut Harness<'_, App>, name: &str) {
    let dir = out_dir();
    std::fs::create_dir_all(&dir).expect("snap dir");
    h.render().expect("render").save(dir.join(format!("{name}.png"))).expect("write png");
    std::fs::write(dir.join(format!("{name}.tree.txt")), format!("{:#?}", h.root())).expect("write tree");
}

/// `two.dxf` dropped on the window, the same path a user's drag takes.
fn import_two(h: &mut Harness<'_, App>) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/two.dxf");
    h.input_mut().dropped_files.push(egui::DroppedFile { path: Some(path), ..Default::default() });
    run_until(h, "import", |a| a.importing == 0 && !a.shapes.is_empty());
}

#[test]
#[ignore]
fn snap_empty_start() {
    let mut h = harness();
    save(&mut h, "empty_start");
}

#[test]
#[ignore]
fn snap_imported_two_dxf() {
    let mut h = harness();
    import_two(&mut h);
    save(&mut h, "imported_two_dxf");
}

#[test]
#[ignore]
fn snap_nested_result() {
    let mut h = harness();
    import_two(&mut h);
    let app = h.state_mut();
    let (w, h_) = (1220.0, 2440.0);
    let sheet = PolygonDto::new(vec![PointDto { x: 0.0, y: 0.0 }, PointDto { x: w, y: 0.0 }, PointDto { x: w, y: h_ }, PointDto { x: 0.0, y: h_ }], "SHEET".into(), None);
    app.push_shape("SHEET".into(), sheet);
    let row = app.shapes.last_mut().expect("sheet row");
    row.role = Role::Sheet;
    row.qty = 5;
    app.cfg.generations = 1;
    app.start_run();
    assert!(app.running, "nest did not start");
    run_until(&mut h, "nest", |a| !a.running && a.snapshot.is_some());
    save(&mut h, "nested_result");
    // The RESULT panel itself, which the editor covers in a headless run.
    h.state_mut().editor.open = false;
    h.run_steps(3);
    save(&mut h, "nested_result_panel");

    // Every colour scheme over the same finished nest: one look, five
    // palettes, so a layout checked once only needs its colours checked here.
    let ctx = h.ctx.clone();
    for scheme in super::theme::Theme::ALL {
        h.state_mut().set_theme(&ctx, scheme);
        h.run_steps(3);
        save(&mut h, &format!("scheme_{scheme:?}").to_lowercase());
    }
}

/// The minimum window size (`lib.rs`), after an import: 02's rows must still
/// be on screen, with nothing floating over them.
#[test]
#[ignore]
fn snap_min_size_imported() {
    let mut h = harness_sized([1024.0, 620.0]);
    import_two(&mut h);
    save(&mut h, "min_size_imported");
}

#[test]
#[ignore]
fn snap_settings_open() {
    let mut h = harness();
    h.state_mut().settings_open = true;
    h.run_steps(3);
    save(&mut h, "settings_open");
}

#[test]
#[ignore]
fn snap_settings_advanced() {
    let mut h = harness_sized([1280.0, 1400.0]);
    h.state_mut().settings_open = true;
    h.state_mut().advanced_open = true;
    h.run_steps(3);
    save(&mut h, "settings_advanced");
}

#[test]
#[ignore]
fn snap_lang_ja() {
    let mut h = harness();
    let ctx = h.ctx.clone();
    h.state_mut().set_lang(&ctx, super::i18n::Lang::Ja);
    h.run_steps(3);
    save(&mut h, "lang_ja");
}
