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
use crate::hull_polygon::hull;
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

/// `points`' hull, when the outline is convex (its hull covers no more area
/// than it does - a self-crossing star fails this, a turn-sign test would not).
///
/// "No more" is a millionth of the area, not zero: `clearance::prepare_part`'s
/// union leaves crossing notches far smaller than that on a padded convex
/// part, and a hull only ever contains the outline, so treating such a part
/// as convex can add clearance, never remove it.
fn convex_hull_of(points: &[Point]) -> Option<Vec<Point>> {
    let h = hull(points)?;
    let hull_area = polygon_area(&h).abs();
    (hull_area - polygon_area(points).abs() <= 1e-6 * hull_area).then_some(h)
}

/// The NFP of two convex outlines: the hull of every vertex difference,
/// moved to `b[0]` like `outer_nfp`'s. Exact, and far cheaper than Clipper
/// unioning one quad per vertex pair - measured 2026-11-28 on a 182-part
/// sheet-metal job where 158 parts are convex once padded and those unions
/// were 650 of the run's CPU-seconds.
///
/// Clipper's ring also keeps every difference point lying *along* an edge -
/// the edge-aligned positions the placer tries as candidates - so each hull
/// edge gets them back: a point on the edge with outward normal `n` is an
/// `a` vertex extreme along `n` minus a `b` vertex extreme against it, so
/// two passes over `a` and `b` find them, not a scan of every difference.
fn convex_nfp(a: &[Point], b: &[Point], a_hull: &[Point], b_hull: &[Point]) -> Option<Vec<Point>> {
    let b0 = b[0];
    let diff = |p: Point, q: Point| Point::new(p.x - q.x + b0.x, p.y - q.y + b0.y);
    let corners = hull(&a_hull.iter().flat_map(|&p| b_hull.iter().map(move |&q| diff(p, q))).collect::<Vec<_>>())?;
    let n = corners.len() as f64;
    let centre = corners.iter().fold(Point::new(0.0, 0.0), |c, p| Point::new(c.x + p.x / n, c.y + p.y / n));
    let mut nfp = Vec::with_capacity(corners.len() * 2);
    for (i, &p) in corners.iter().enumerate() {
        let q = corners[(i + 1) % corners.len()];
        let len = (q.x - p.x).hypot(q.y - p.y);
        let (ux, uy) = ((q.x - p.x) / len, (q.y - p.y) / len);
        // Outward normal (uy, -ux) or its opposite, whichever faces away
        // from the centre - not assumed from `hull`'s winding.
        let s = if (p.x - centre.x) * uy - (p.y - centre.y) * ux >= 0.0 { 1.0 } else { -1.0 };
        let along_n = |r: &Point| s * (r.x * uy - r.y * ux);
        let a_max = a.iter().map(along_n).fold(f64::MIN, f64::max);
        let b_min = b.iter().map(along_n).fold(f64::MAX, f64::min);
        let mut on_edge: Vec<(f64, Point)> = Vec::new();
        for &pa in a.iter().filter(|r| along_n(r) > a_max - 1e-9) {
            for &pb in b.iter().filter(|r| along_n(r) < b_min + 1e-9) {
                let r = diff(pa, pb);
                let t = (r.x - p.x) * ux + (r.y - p.y) * uy;
                if t > 1e-9 && t < len - 1e-9 {
                    on_edge.push((t, r));
                }
            }
        }
        on_edge.sort_by(|x, y| x.0.total_cmp(&y.0));
        on_edge.dedup_by(|x, y| x.0 - y.0 < 1e-9);
        nfp.push(p);
        nfp.extend(on_edge.into_iter().map(|(_, r)| r));
    }
    // `outer_nfp` hands back the negative-area ring; keep the same winding.
    if polygon_area(&nfp) > 0.0 {
        nfp.reverse();
    }
    Some(nfp)
}

/// `outer_nfp`, by hull when both outlines are convex, on shells when the
/// pair is heavy. The result is the set of positions of `b[0]`, so a
/// shell's own first point is mapped back to it.
fn outer_nfp_fast(a: &[Point], b: &[Point]) -> Option<Vec<Point>> {
    if let (Some(a_hull), Some(b_hull)) = (convex_hull_of(a), convex_hull_of(b)) {
        return convex_nfp(a, b, &a_hull, &b_hull);
    }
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
        // One vertex dented in, so the pair is concave and skips the hull path.
        let (mut a, b) = (disk(0.0), disk(200.0));
        a[0] = Point::new(a[0].x * 0.9, a[0].y * 0.9);
        assert!(convex_hull_of(&a).is_none());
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

    /// The hull shortcut must give Clipper's answer: same ring, same winding,
    /// same place, with `b[0]` deliberately not a hull vertex's origin.
    #[test]
    fn convex_pairs_take_the_hull_and_match_clipper() {
        let oct = |cx: f64, cy: f64, r: f64| -> Vec<Point> { (0..8).map(|i| { let t = i as f64 * std::f64::consts::FRAC_PI_4 + 0.3; Point::new(cx + r * t.cos(), cy + r * t.sin()) }).collect() };
        let a = oct(40.0, -7.0, 12.0);
        let b = vec![Point::new(13.0, 5.0), Point::new(21.0, 5.0), Point::new(21.0, 9.0), Point::new(13.0, 9.0)];
        let fast = outer_nfp_fast(&a, &b).expect("convex nfp");
        let exact = outer_nfp(&a, &b).expect("clipper nfp");
        assert!((polygon_area(&fast) - polygon_area(&exact)).abs() < 1e-4, "area {} vs {}", polygon_area(&fast), polygon_area(&exact));
        let (f, e) = (get_polygon_bounds(&fast).unwrap(), get_polygon_bounds(&exact).unwrap());
        assert!((f.x - e.x).abs() < 1e-6 && (f.y - e.y).abs() < 1e-6 && (f.width - e.width).abs() < 1e-6 && (f.height - e.height).abs() < 1e-6, "{f:?} vs {e:?}");
        // Every vertex Clipper gives is a placement candidate; none may go missing.
        for v in &exact {
            assert!(fast.iter().any(|p| (p.x - v.x).abs() < 1e-6 && (p.y - v.y).abs() < 1e-6), "candidate {v:?} lost");
        }
        // a concave outline must not take the shortcut
        let l = vec![Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 3.0), Point::new(3.0, 3.0), Point::new(3.0, 10.0), Point::new(0.0, 10.0)];
        assert!(convex_hull_of(&l).is_none());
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
