//! Port of `background.js`'s `getInnerNfp` dispatch: the three-fast-path
//! priority chain for computing where a part `b` can be placed inside a
//! container `a` (sheet, or a hole another part is nesting inside).
//!
//! **The general fallback is a Minkowski difference, not an orbit.** The
//! Electron app reached a buggy native addon through a "frame trick"; the
//! first port orbited `b` inside `a` (`nfp::no_fit_polygon`, `inside: true`)
//! instead. That was correct but cost ~6.7s per call on `curvy.dxf` (a
//! 303-point part against a 207-point hole) - 95% of that job's run. Now:
//! `b` fits at a position exactly when its reference point `b[0]` is inside
//! `a` and its outline does not touch `a`'s. `clipper::contact_band` is the
//! set of positions where the outlines touch, so the fit region is `a` minus
//! that band (minus each of `a`'s own holes as an obstacle, as before). A
//! `b` whose outline clears `a`'s and whose `b[0]` is inside `a` is wholly
//! inside, because a connected shape cannot be partly in and partly out
//! without its outline crossing. One limit: an exact fit (a region of zero
//! area) comes back as no fit, where the orbit could return a single point.

use clipper2::FillRule;

use crate::circular_nfp::fast_fit_disk;
use crate::clipper::{contact_band, difference_polygons, outer_nfp};
use crate::dxf_import::{tessellate_circle, LayeredPolygon};
use crate::nfp::no_fit_polygon_rectangle;
use crate::point::Point;
use crate::polygon::{get_polygon_bounds, polygon_area};

/// Port of `getInnerNfp`'s dispatch logic (minus the DB cache lookup/insert,
/// which is `nesting`'s job, not `geometry`'s - see Phase 5's `NfpCache`).
/// Returns the valid placement region(s) for `b`'s reference point such that
/// `b` fits entirely inside `a`, or `None` if it can't fit at all.
pub fn inner_nfp(a: &LayeredPolygon, b: &LayeredPolygon, curve_tolerance: f64) -> Option<Vec<Vec<Point>>> {
    // Fast path 1: both a circular hole and a circular part, with no
    // sub-features of a's own - exact closed-form disk math (Phase 1,
    // circular_nfp.rs). Deliberately not applied when b is non-circular
    // (see circular_nfp.rs's doc comment for why that's only ever a
    // conservative approximation, not exact, and out of scope for now).
    if a.children.is_empty() {
        // `b.points.first()` as part of the pattern, not a raw `b.points[0]`
        // index: `LayeredPolygon`'s fields are all `pub`, nothing stops a
        // caller from constructing one with `is_circle: Some(_)` but empty
        // `points` (a data-integrity inconsistency, not a type-level
        // impossibility) - falling through to the rectangle/general fallback
        // below (both already guard on point count) beats an unchecked
        // index panic on that degenerate input.
        if let (Some(a_circle), Some(b_circle), Some(&b0)) = (a.is_circle, b.is_circle, b.points.first()) {
            return fast_fit_disk(
                Point::new(a_circle.cx, a_circle.cy),
                a_circle.r,
                b0,
                Point::new(b_circle.cx, b_circle.cy),
                b_circle.r,
            )
            .map(|fit| vec![tessellate_circle(fit.cx, fit.cy, fit.r, curve_tolerance)]);
        }
    }

    // Fast path 2: a is (approximately) an axis-aligned rectangle with no
    // holes of its own - exact for ANY shape of b, since a rectangle is
    // convex (if b's bbox stays inside a's, all of b does too). Checked via
    // area rather than a per-point check (matches the original): the
    // spacing-offset step can leave extra collinear points along a
    // still-rectangular sheet's edges, which a strict per-vertex check
    // would wrongly reject.
    if a.children.is_empty() {
        if let Some(bounds) = get_polygon_bounds(&a.points) {
            let a_area = polygon_area(&a.points).abs();
            let bbox_area = bounds.width * bounds.height;
            if bbox_area > 0.0 && (a_area - bbox_area).abs() < 0.001 * bbox_area {
                return no_fit_polygon_rectangle(&a.points, &b.points);
            }
        }
    }

    // General fallback: `a` minus every position where the outlines touch,
    // minus every position where `b` would sit over one of `a`'s holes. See
    // the module doc for why that is exactly the fit region.
    let mut obstacles = contact_band(&a.points, &b.points)?;
    obstacles.extend(a.children.iter().filter_map(|hole| outer_nfp(&hole.points, &b.points)));
    match difference_polygons(std::slice::from_ref(&a.points), &obstacles, FillRule::NonZero) {
        Ok(fit) if !fit.is_empty() => Some(fit),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circular_nfp::Circle;

    fn square_layered(x: f64, y: f64, size: f64) -> LayeredPolygon {
        LayeredPolygon::new(vec![ Point::new(x, y), Point::new(x + size, y), Point::new(x + size, y + size), Point::new(x, y + size), ], "0".into(), None)
    }

    #[test]
    fn circular_fast_path_fires_for_two_circles_with_no_holes() {
        let a = LayeredPolygon::new(crate::dxf_import::tessellate_circle(0.0, 0.0, 10.0, 0.01), "0".into(), Some(Circle { cx: 0.0, cy: 0.0, r: 10.0 }));
        let b = LayeredPolygon::new(crate::dxf_import::tessellate_circle(0.0, 0.0, 4.0, 0.01), "0".into(), Some(Circle { cx: 0.0, cy: 0.0, r: 4.0 }));

        let result = inner_nfp(&a, &b, 0.01).expect("small circle should fit inside big circle");
        assert_eq!(result.len(), 1);
        // valid region should be a disk of radius 10-4=6
        let area = polygon_area(&result[0]).abs();
        let expected = std::f64::consts::PI * 6.0 * 6.0;
        assert!((area - expected).abs() / expected < 0.02, "area was {area}");
    }

    #[test]
    fn rectangular_fast_path_fires_for_a_plain_rectangle_container() {
        let a = square_layered(0.0, 0.0, 20.0);
        let b = square_layered(0.0, 0.0, 4.0);

        let result = inner_nfp(&a, &b, 0.1).expect("small square should fit inside big square");
        assert_eq!(result.len(), 1);
        let bounds = get_polygon_bounds(&result[0]).unwrap();
        // valid positions for b[0]: a 16x16 square (20-4 in each dimension)
        assert!((bounds.width - 16.0).abs() < 1e-6, "width was {}", bounds.width);
        assert!((bounds.height - 16.0).abs() < 1e-6, "height was {}", bounds.height);
    }

    #[test]
    fn general_fallback_fires_when_container_has_holes() {
        // A 20x20 square container with a 4x4 hole in the middle - forces the
        // general fallback (fast path 2 requires NO holes).
        let hole = LayeredPolygon::new(vec![ Point::new(8.0, 8.0), Point::new(12.0, 8.0), Point::new(12.0, 12.0), Point::new(8.0, 12.0), ], "DRILL".into(), None);
        let mut a = square_layered(0.0, 0.0, 20.0);
        a.children.push(hole);
        let b = square_layered(0.0, 0.0, 2.0);

        let result = inner_nfp(&a, &b, 0.1).expect("small square should fit somewhere inside the container");
        assert!(!result.is_empty());
    }

    fn l_shape(size: f64, arm: f64) -> Vec<Point> {
        vec![Point::new(0.0, 0.0), Point::new(size, 0.0), Point::new(size, arm), Point::new(arm, arm), Point::new(arm, size), Point::new(0.0, size)]
    }

    fn total_area(regions: &[Vec<Point>]) -> f64 {
        regions.iter().map(|r| polygon_area(r)).sum::<f64>().abs()
    }

    /// Worked by hand: a 2x2 square's corner inside a 20-wide L with 10-wide
    /// arms ranges over [0,18]x[0,8] and [0,8]x[0,18], overlapping in 8x8.
    #[test]
    fn general_fallback_gives_the_exact_region_in_a_concave_container() {
        let a = LayeredPolygon::new(l_shape(20.0, 10.0), "0".into(), None);
        let b = square_layered(0.0, 0.0, 2.0);
        let fit = inner_nfp(&a, &b, 0.1).expect("fits");
        assert!((total_area(&fit) - (18.0 * 8.0 * 2.0 - 64.0)).abs() < 1e-6, "area {}", total_area(&fit));
    }

    /// The orbit this replaced, as the reference: a concave part inside a
    /// concave container must give the same fit region either way.
    #[test]
    fn general_fallback_matches_the_orbiting_nfp() {
        let mut a_pts = l_shape(30.0, 14.0);
        let mut b_pts: Vec<Point> = l_shape(6.0, 2.0).iter().map(|p| Point::new(p.x + 3.0, p.y + 4.0)).collect();
        let a = LayeredPolygon::new(a_pts.clone(), "0".into(), None);
        let b = LayeredPolygon::new(b_pts.clone(), "0".into(), None);
        let new = inner_nfp(&a, &b, 0.1).expect("fits");
        let old = crate::nfp::no_fit_polygon(&mut a_pts, &mut b_pts, true, true).expect("orbit fits");
        assert!((total_area(&new) - total_area(&old)).abs() < 1e-6, "minkowski {} vs orbit {}", total_area(&new), total_area(&old));
    }

    #[test]
    fn oversized_part_does_not_fit_anywhere() {
        let a = square_layered(0.0, 0.0, 10.0);
        let b = square_layered(0.0, 0.0, 20.0);
        assert!(inner_nfp(&a, &b, 0.1).is_none());
    }
}
