//! Probes: what a CORRECT DXF importer returns for ELLIPSE, messy LINE chaining
//! and awkward SPLINEs. Several are expected to FAIL against the current
//! importer. A failure is a finding; never weaken an assertion to make it pass.
mod probe_common;
use probe_common::*;

use dxf::entities::*;
use dxf::{Drawing, Point as DxfPoint, Vector};
use std::f64::consts::PI;

const SQUARE_AREA: f64 = 5000.0; // the 100 x 50 base rectangle R

/// One LINE per (x1, y1, x2, y2) on layer CUT.
fn lines(d: &mut Drawing, pts: &[(f64, f64, f64, f64)]) {
    for &(x1, y1, x2, y2) in pts {
        d.add_entity(ent(
            "CUT",
            EntityType::Line(Line {
                p1: DxfPoint::new(x1, y1, 0.0),
                p2: DxfPoint::new(x2, y2, 0.0),
                ..Default::default()
            }),
        ));
    }
}

/// The four LINEs of R = 100 x 50 at the origin, in order.
fn base_lines() -> Vec<(f64, f64, f64, f64)> {
    vec![(0.0, 0.0, 100.0, 0.0), (100.0, 0.0, 100.0, 50.0), (100.0, 50.0, 0.0, 50.0), (0.0, 50.0, 0.0, 0.0)]
}

fn ellipse(cx: f64, cy: f64, ax: f64, ay: f64, ratio: f64, start: f64, end: f64) -> Entity {
    ent(
        "CUT",
        EntityType::Ellipse(Ellipse {
            center: DxfPoint::new(cx, cy, 0.0),
            major_axis: Vector::new(ax, ay, 0.0),
            normal: Vector::new(0.0, 0.0, 1.0),
            minor_axis_ratio: ratio,
            start_parameter: start,
            end_parameter: end,
        }),
    )
}

/// Import succeeded, or panic with the probe name so the failure is named.
fn ok(name: &str, r: Result<Vec<PolygonDto>, String>) -> Vec<PolygonDto> {
    match r {
        Ok(v) => v,
        Err(e) => panic!("PROBE {name}: import returned Err: {e}"),
    }
}

fn assert_close(what: &str, got: f64, want: f64, tol: f64) {
    assert!((got - want).abs() <= tol, "{what}: got {got:.3}, want {want:.3} +/- {tol:.3}");
}

fn total_root_area(roots: &[PolygonDto]) -> f64 {
    roots.iter().map(area).sum()
}

/// Shared check for the chaining group: one closed profile of area `want`.
fn expect_single_profile(name: &str, roots: &[PolygonDto], want: f64, tol: f64) {
    assert_eq!(roots.len(), 1, "PROBE {name}: expected 1 root, got {}", roots.len());
    assert_close(&format!("{name} root area"), area(&roots[0]), want, tol);
}

// ---------------------------------------------------------------- ELLIPSE

#[test]
fn ellipse_hole_in_plate() {
    let name = "ellipse_hole_in_plate";
    let mut d = new_drawing();
    d.add_entity(rect("CUT", 0.0, 0.0, 100.0, 50.0));
    d.add_entity(ellipse(50.0, 25.0, 20.0, 0.0, 0.5, 0.0, 2.0 * PI));
    let roots = ok(name, import_drawing(&d, name));
    assert_eq!(roots.len(), 1, "PROBE {name}: expected 1 root, got {}", roots.len());
    assert_eq!(roots[0].children.len(), 1, "PROBE {name}: expected 1 hole, got {}", roots[0].children.len());
    let want = PI * 20.0 * 10.0;
    assert_close(&format!("{name} hole area"), area(&roots[0].children[0]), want, want * 0.01);
}

#[test]
fn rotated_ellipse_part() {
    let name = "rotated_ellipse_part";
    let mut d = new_drawing();
    d.add_entity(ellipse(0.0, 0.0, 10.0, 10.0, 0.4, 0.0, 2.0 * PI));
    let roots = ok(name, import_drawing(&d, name));
    assert_eq!(roots.len(), 1, "PROBE {name}: expected 1 root, got {}", roots.len());
    // a = |major| = sqrt(200), b = 0.4 a, so area = pi a b = pi * 200 * 0.4.
    let want = PI * 200.0 * 0.4;
    assert_close(&format!("{name} area"), area(&roots[0]), want, want * 0.01);
}

#[test]
fn half_ellipse_chained_with_line() {
    let name = "half_ellipse_chained_with_line";
    let mut d = new_drawing();
    d.add_entity(ellipse(0.0, 0.0, 20.0, 0.0, 0.5, 0.0, PI));
    lines(&mut d, &[(-20.0, 0.0, 20.0, 0.0)]);
    let roots = ok(name, import_drawing(&d, name));
    let want = PI * 20.0 * 10.0 / 2.0;
    assert_eq!(roots.len(), 1, "PROBE {name}: expected 1 root, got {}", roots.len());
    assert_close(&format!("{name} area"), area(&roots[0]), want, want * 0.01);
}

// ---------------------------------------------------------------- CHAINING

#[test]
fn duplicated_lines() {
    let name = "duplicated_lines";
    let mut d = new_drawing();
    let mut l = base_lines();
    l.extend(base_lines());
    lines(&mut d, &l);
    let roots = ok(name, import_drawing(&d, name));
    expect_single_profile(name, &roots, SQUARE_AREA, 0.5);
    // The second copy of the outline must not become a hole in the first:
    // that is a part with zero material.
    assert_eq!(roots[0].children.len(), 0, "PROBE {name}: the duplicate outline came back as a hole");
}

#[test]
fn overlapping_collinear_split_edge() {
    let name = "overlapping_collinear_split_edge";
    let mut d = new_drawing();
    lines(
        &mut d,
        &[
            (0.0, 0.0, 60.0, 0.0),
            (40.0, 0.0, 100.0, 0.0),
            (100.0, 0.0, 100.0, 50.0),
            (100.0, 50.0, 0.0, 50.0),
            (0.0, 50.0, 0.0, 0.0),
        ],
    );
    let roots = ok(name, import_drawing(&d, name));
    expect_single_profile(name, &roots, SQUARE_AREA, 0.5);
}

#[test]
fn zero_length_line_at_corner() {
    let name = "zero_length_line_at_corner";
    let mut d = new_drawing();
    let mut l = base_lines();
    l.push((100.0, 0.0, 100.0, 0.0));
    lines(&mut d, &l);
    let roots = ok(name, import_drawing(&d, name));
    expect_single_profile(name, &roots, SQUARE_AREA, 0.5);
}

#[test]
fn endpoint_noise_below_tolerance() {
    // Each line carries its own endpoints; shared corners differ by at most
    // ~0.03 mm between the two lines that meet there (TOL is 0.1).
    let name = "endpoint_noise_below_tolerance";
    let mut d = new_drawing();
    lines(
        &mut d,
        &[
            (0.0, 0.0, 100.03, 0.02),
            (99.98, -0.02, 99.98, 50.03),
            (100.02, 49.98, 0.02, 49.97),
            (-0.03, 50.02, 0.01, -0.02),
        ],
    );
    let roots = ok(name, import_drawing(&d, name));
    expect_single_profile(name, &roots, SQUARE_AREA, 3.0); // jitter alone moves the area ~1.3
}

#[test]
fn gap_just_above_tolerance() {
    // Top line stops 0.15 mm short of the left line's top end. A drafting slip
    // a user expects healed, so this asserts a healed result.
    let name = "gap_just_above_tolerance";
    let mut d = new_drawing();
    lines(
        &mut d,
        &[
            (0.0, 0.0, 100.0, 0.0),
            (100.0, 0.0, 100.0, 50.0),
            (100.0, 50.0, 0.15, 50.0),
            (0.0, 0.0, 0.0, 50.0),
        ],
    );
    let roots = ok(name, import_drawing(&d, name));
    assert_eq!(roots.len(), 1, "PROBE {name}: expected 1 root, got {}", roots.len());
    assert_close(&format!("{name} area"), area(&roots[0]), SQUARE_AREA, 0.5);
}

#[test]
fn t_junction_two_cells() {
    // Middle line splits R into two 50 x 50 cells. Either one 5000 mm2 profile
    // or two 2500 mm2 profiles is acceptable; the total area must be 5000.
    let name = "t_junction_two_cells";
    let mut d = new_drawing();
    lines(
        &mut d,
        &[
            (0.0, 0.0, 50.0, 0.0),
            (50.0, 0.0, 100.0, 0.0),
            (100.0, 0.0, 100.0, 50.0),
            (100.0, 50.0, 50.0, 50.0),
            (50.0, 50.0, 0.0, 50.0),
            (0.0, 50.0, 0.0, 0.0),
            (50.0, 0.0, 50.0, 50.0),
        ],
    );
    let roots = ok(name, import_drawing(&d, name));
    assert_close(&format!("{name} total area"), total_root_area(&roots), SQUARE_AREA, 0.5);
    assert!(
        (1..=2).contains(&roots.len()),
        "PROBE {name}: expected 1..=2 roots, got {}",
        roots.len()
    );
}

#[test]
fn common_line_two_parts() {
    // Two 50 x 50 squares, shared edge drawn once in the middle of the list.
    let name = "common_line_two_parts";
    let mut d = new_drawing();
    lines(
        &mut d,
        &[
            (0.0, 0.0, 50.0, 0.0),
            (50.0, 0.0, 100.0, 0.0),
            (100.0, 0.0, 100.0, 50.0),
            (100.0, 50.0, 50.0, 50.0),
            (50.0, 50.0, 0.0, 50.0),
            (0.0, 50.0, 0.0, 0.0),
            (50.0, 0.0, 50.0, 50.0),
        ],
    );
    let roots = ok(name, import_drawing(&d, name));
    assert_eq!(roots.len(), 2, "PROBE {name}: expected 2 roots, got {}", roots.len());
    for (i, r) in roots.iter().enumerate() {
        assert_close(&format!("{name} root {i} area"), area(r), 2500.0, 0.5);
    }
}

#[test]
fn shuffled_reversed_many_segments() {
    // 72-gon, radius 50, as 72 LINEs: every odd edge reversed, then the list
    // shuffled by a permutation (k * 37 mod 72, gcd(37, 72) = 1).
    let name = "shuffled_reversed_many_segments";
    let n = 72usize;
    let r = 50.0;
    let v: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            let t = 2.0 * PI * i as f64 / n as f64;
            (r * t.cos(), r * t.sin())
        })
        .collect();
    let mut segs: Vec<(f64, f64, f64, f64)> = (0..n)
        .map(|i| {
            let (a, b) = (v[i], v[(i + 1) % n]);
            if i % 2 == 1 {
                (b.0, b.1, a.0, a.1)
            } else {
                (a.0, a.1, b.0, b.1)
            }
        })
        .collect();
    let shuffled: Vec<_> = (0..n).map(|k| segs[(k * 37) % n]).collect();
    segs = shuffled;
    let mut d = new_drawing();
    lines(&mut d, &segs);
    let roots = ok(name, import_drawing(&d, name));
    let want = 0.5 * n as f64 * r * r * (2.0 * PI / n as f64).sin();
    expect_single_profile(name, &roots, want, 0.5);
}

// ---------------------------------------------------------------- SPLINE

fn circle_points(n: usize, r: f64) -> Vec<DxfPoint> {
    (0..n)
        .map(|i| {
            let t = 2.0 * PI * i as f64 / n as f64;
            DxfPoint::new(r * t.cos(), r * t.sin(), 0.0)
        })
        .collect()
}

#[test]
fn fit_point_only_closed_spline() {
    let name = "fit_point_only_closed_spline";
    let mut d = new_drawing();
    let mut s = Spline {
        degree_of_curve: 3,
        fit_points: circle_points(8, 10.0),
        ..Default::default()
    };
    s.set_is_closed(true);
    d.add_entity(ent("CUT", EntityType::Spline(s)));
    let roots = ok(name, import_drawing(&d, name));
    assert_eq!(roots.len(), 1, "PROBE {name}: expected 1 root, got {}", roots.len());
    let want = PI * 100.0;
    assert_close(&format!("{name} area"), area(&roots[0]), want, want * 0.05);
}

#[test]
fn periodic_unclamped_spline() {
    // 8 control points on r=10, first 3 repeated at the end (11 total),
    // uniform knots 0..=14 (15 values = 11 + degree 3 + 1).
    let name = "periodic_unclamped_spline";
    let mut cps = circle_points(8, 10.0);
    let head: Vec<DxfPoint> = cps[..3].to_vec();
    cps.extend(head);
    let knots: Vec<f64> = (0..=14).map(|k| k as f64).collect();
    let mut d = new_drawing();
    let mut s = Spline {
        degree_of_curve: 3,
        knot_values: knots,
        control_points: cps,
        ..Default::default()
    };
    s.set_is_closed(true);
    s.set_is_periodic(true);
    d.add_entity(ent("CUT", EntityType::Spline(s)));
    let roots = ok(name, import_drawing(&d, name));
    assert_eq!(roots.len(), 1, "PROBE {name}: expected 1 root, got {}", roots.len());
    let a = area(&roots[0]);
    let full = PI * 100.0;
    assert!(
        a >= 0.6 * full && a <= 1.05 * full,
        "PROBE {name}: area {a:.2} outside [{:.2}, {:.2}]",
        0.6 * full,
        1.05 * full
    );
}

#[test]
fn open_degree2_spline_closed_by_line() {
    // Quadratic Bezier (0,0) -> (20,0) with apex 10 high: area between curve
    // and chord = 2/3 * 20 * 10.
    let name = "open_degree2_spline_closed_by_line";
    let mut d = new_drawing();
    let s = Spline {
        degree_of_curve: 2,
        knot_values: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        control_points: vec![
            DxfPoint::new(0.0, 0.0, 0.0),
            DxfPoint::new(10.0, 20.0, 0.0),
            DxfPoint::new(20.0, 0.0, 0.0),
        ],
        ..Default::default()
    };
    d.add_entity(ent("CUT", EntityType::Spline(s)));
    lines(&mut d, &[(20.0, 0.0, 0.0, 0.0)]);
    let roots = ok(name, import_drawing(&d, name));
    expect_single_profile(name, &roots, 2.0 / 3.0 * 20.0 * 10.0, 4.0); // inscribed tessellation at TOL runs ~2 short
}
