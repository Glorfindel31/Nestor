//! Port of `background.js`'s `getOuterNfp(A, B, inside=false, config)` - the
//! obstacle-avoidance NFP used when fitting a part around already-placed
//! parts on a sheet. Always takes the pure-JS Minkowski path (never the
//! addon/frame-trick `inside=true` branch, which `tryPlacePartOnSheet` never
//! calls) - see `crate::clipper::outer_nfp` for that half.
//!
//! The one extra piece over a plain `outer_nfp` call: A's own holes are
//! additional opportunities for B (B could nest entirely inside one of them),
//! computed per-hole via `inner_nfp` and attached as `children` - restored by
//! the caller as valid placement space after subtracting the obstacle's outer
//! NFP (which otherwise wrongly excludes those positions, since Minkowski
//! collision math only sees A's outer boundary).

use crate::clipper::{offset_round, outer_nfp};
use crate::dxf_import::LayeredPolygon;
use crate::inner_nfp::inner_nfp;
use crate::point::Point;
use crate::polygon::{get_polygon_bounds, polygon_area};
use crate::simplify::simplify;

/// How far a heavy outline is grown before its points are thinned (mm).
///
/// Clipper's Minkowski unions one quad per point pair, and its cost grows far
/// faster than that count: `curvy.dxf`'s 303-point part against itself takes
/// 11.7s. Growing both outlines by `SHELL_GROW` and dropping only points
/// within `SHELL_GROW / 2` of a chord leaves a shell that still *contains*
/// the true outline (clearance can only grow, by at most 2 x `SHELL_GROW` per
/// pair) with a fraction of the points. Measured 2026-11-28: curvy 8.0s ->
/// 1.9s, the mixed one/three/curvy job 11.6s -> 2.9s, sheets, utilisation
/// and the audit identical at margin/spacing 0/0 and 5/5.
const SHELL_GROW: f64 = 0.1;

/// Pairs below this many point products keep their exact outlines. Keeps
/// rectangles and simple profiles bit-for-bit as they were: rounding a
/// rectangle's corners would only *add* points.
const SHELL_MIN_WORK: usize = 20_000;

/// `points` grown by `SHELL_GROW` and thinned, see `SHELL_GROW`.
fn shell(points: &[Point]) -> Option<Vec<Point>> {
    let grown = offset_round(points, SHELL_GROW).into_iter().max_by(|x, y| polygon_area(x).abs().total_cmp(&polygon_area(y).abs()))?;
    Some(simplify(&grown, Some(SHELL_GROW / 2.0), true))
}

/// `outer_nfp`, on shells when the pair is heavy. The result is the set of
/// positions of `b[0]`, so a shell's own first point is mapped back to it.
fn outer_nfp_fast(a: &[Point], b: &[Point]) -> Option<Vec<Point>> {
    if a.len() * b.len() < SHELL_MIN_WORK {
        return outer_nfp(a, b);
    }
    let (Some(a_shell), Some(b_shell)) = (shell(a), shell(b)) else {
        return outer_nfp(a, b);
    };
    let mut nfp = outer_nfp(&a_shell, &b_shell)?;
    let (dx, dy) = (b[0].x - b_shell[0].x, b[0].y - b_shell[0].y);
    for p in &mut nfp {
        p.x += dx;
        p.y += dy;
    }
    Some(nfp)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObstacleNfp {
    pub outer: Vec<Point>,
    pub children: Vec<Vec<Point>>,
}

/// `a` is the stationary already-placed obstacle, `b` is the part being
/// fitted around it. Returns `None` if the underlying Minkowski difference
/// fails (degenerate input), matching `getOuterNfp`'s `null` return.
pub fn obstacle_nfp(a: &LayeredPolygon, b: &LayeredPolygon, curve_tolerance: f64) -> Option<ObstacleNfp> {
    let outer = outer_nfp_fast(&a.points, &b.points)?;

    let mut children = Vec::new();
    if !a.children.is_empty() {
        if let Some(b_bounds) = get_polygon_bounds(&b.points) {
            for hole in &a.children {
                let Some(hole_bounds) = get_polygon_bounds(&hole.points) else {
                    continue;
                };
                if hole_bounds.width > b_bounds.width && hole_bounds.height > b_bounds.height {
                    if let Some(fits) = inner_nfp(hole, b, curve_tolerance) {
                        children.extend(fits);
                    }
                }
            }
        }
    }

    Some(ObstacleNfp { outer, children })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square_layered(x: f64, y: f64, size: f64) -> LayeredPolygon {
        LayeredPolygon::new(vec![ Point::new(x, y), Point::new(x + size, y), Point::new(x + size, y + size), Point::new(x, y + size), ], "0".into(), None)
    }

    /// The shell may only ever *add* clearance: every position the exact NFP
    /// forbids, the shell's NFP must forbid too.
    #[test]
    fn a_heavy_pair_is_computed_on_a_shell_that_contains_the_exact_nfp() {
        let disk = |cx: f64| crate::dxf_import::tessellate_circle(cx, 0.0, 40.0, 0.005);
        let (a, b) = (disk(0.0), disk(200.0));
        assert!(a.len() * b.len() >= SHELL_MIN_WORK, "the fixture must take the shell path: {} pts", a.len());
        let exact = outer_nfp(&a, &b).expect("exact");
        let fast = outer_nfp_fast(&a, &b).expect("fast");
        let uncovered = crate::clipper::difference_polygons(&[exact.clone()], &[fast.clone()], clipper2::FillRule::NonZero).expect("difference");
        let leak: f64 = uncovered.iter().map(|r| polygon_area(r).abs()).sum();
        assert!(leak < 1e-6, "the shell NFP leaves {leak} mm2 of the exact NFP uncovered");
        assert!(fast.len() < exact.len(), "no points saved: {} vs {}", fast.len(), exact.len());
        // ...and grows it by no more than the documented bound.
        let (e, f) = (polygon_area(&exact).abs(), polygon_area(&fast).abs());
        let r = (e / std::f64::consts::PI).sqrt();
        assert!((f / std::f64::consts::PI).sqrt() - r <= 2.0 * SHELL_GROW + 1e-6, "grew by {}", (f / std::f64::consts::PI).sqrt() - r);
    }

    #[test]
    fn holeless_obstacle_has_no_children() {
        let a = square_layered(0.0, 0.0, 10.0);
        let b = square_layered(0.0, 0.0, 2.0);
        let result = obstacle_nfp(&a, &b, 0.1).expect("nfp should exist");
        assert!(result.children.is_empty());
        let bounds = get_polygon_bounds(&result.outer).unwrap();
        assert!((bounds.width - 12.0).abs() < 1e-6);
    }

    #[test]
    fn obstacle_with_a_hole_big_enough_for_b_gets_a_restore_region() {
        // 20x20 obstacle with a 10x10 hole in the middle - big enough for a
        // 2x2 part `b` to nest inside.
        let hole = LayeredPolygon::new(vec![ Point::new(5.0, 5.0), Point::new(15.0, 5.0), Point::new(15.0, 15.0), Point::new(5.0, 15.0), ], "DRILL".into(), None);
        let mut a = square_layered(0.0, 0.0, 20.0);
        a.children.push(hole);
        let b = square_layered(0.0, 0.0, 2.0);

        let result = obstacle_nfp(&a, &b, 0.1).expect("nfp should exist");
        assert_eq!(result.children.len(), 1);
    }

    #[test]
    fn obstacle_with_a_hole_too_small_for_b_gets_no_restore_region() {
        let hole = LayeredPolygon::new(vec![ Point::new(9.0, 9.0), Point::new(11.0, 9.0), Point::new(11.0, 11.0), Point::new(9.0, 11.0), ], "DRILL".into(), None);
        let mut a = square_layered(0.0, 0.0, 20.0);
        a.children.push(hole);
        let b = square_layered(0.0, 0.0, 5.0);

        let result = obstacle_nfp(&a, &b, 0.1).expect("nfp should exist");
        assert!(result.children.is_empty());
    }
}
