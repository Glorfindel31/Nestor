//! DXF entity -> polygon-tree conversion (replaces SVG import per the scope
//! change recorded in docs/PORT_STATUS.md). Does the same shape of work
//! `svgparser.js` did for SVG - closed-profile detection, parent/hole
//! containment nesting, `.isCircle` metadata for the circular-hole NFP fast
//! path (see circular_nfp.rs) - just against DXF entities instead of an SVG
//! DOM, via the `dxf` crate.
//!
//! Supported, one entity to one profile (`entity_to_polygon`): `LWPOLYLINE`
//! and the older `POLYLINE`, both closed and both including bulge/arc
//! segments, `CIRCLE`, full-sweep `ARC` (treated as a circle, same as
//! SVG's isCircle handling for a `<circle>`-equivalent full arc), closed
//! `SPLINE` (control net or fit points only) and full `ELLIPSE`.
//!
//! Supported across entities (`entities_to_polygons_chained`): a profile that
//! only becomes closed once loose `LINE`s, partial `ARC`s and open polylines
//! (and partial ellipses, open splines) are walked end to end. That is a
//! planar-graph face search over what the per-entity pass rejected - overlaps
//! and T-junctions noded, duplicates dropped, gaps under `HEAL_RADIUS`
//! closed - so it is a second pass rather than another match arm - see
//! `chain_edges`.
//!
//! Supported before either (`expand_inserts`): `INSERT` block references,
//! including nested blocks and the `MINSERT` array form. Block bodies live in
//! `Drawing::blocks()`, not `Drawing::entities()`, so this needs the whole
//! drawing rather than an entity iterator. The same pass takes each entity's
//! OCS to world (a `-Z` extrusion is a mirror), applies `$INSUNITS`, and
//! leaves out what never reaches a cutter (paper space, hidden, layers off).
//! `import_drawing` runs the lot and returns an `ImportReport` of everything
//! left out or changed.
//!
//! Still not supported: entities in a tilted plane, 3D polylines and
//! polyface meshes - all rejected deliberately rather than flattened onto
//! XY, and counted in the report. A `SPLINE` imports
//! (see below) but has no arc form, so it exports as its tessellation - a
//! bulge cannot describe it. A ring produced by chaining *does* now carry a
//! `real_boundary`, rebuilt from the arcs among its segments (`Edge::real`),
//! so its curves export as true arcs.
//!
//! **`TEXT`/`MTEXT` are carried through, not converted to profiles**: these
//! entities have no closed boundary (nothing to nest against), so they don't
//! become `LayeredPolygon` nodes themselves - they're attached to whichever
//! profile's boundary contains their insertion point (`attach_texts`, reusing
//! the exact same containment logic `build_polygon_tree` already uses for
//! hole nesting) and carried in that node's own `texts` field. This is what
//! makes a part's engraved label/part-number move and rotate correctly with
//! it through nesting - `rotate_layered_polygon`/`shift_layered_polygon`
//! transform `texts` right alongside `points`/`children`, and
//! `dxf_export::add_node` writes them back out on export. A text entity
//! whose insertion point falls outside every profile (no containing shape at
//! all) is dropped - there's no "ownerless floating annotation" concept
//! anywhere else in this pipeline for it to attach to.

use dxf::entities::{Entity, EntityType};
use dxf::{Drawing, Point as DxfPoint};

use crate::circular_nfp::Circle;
use crate::point::Point;
use crate::polygon::{point_in_polygon, polygon_area};

/// One `TEXT`/`MTEXT` entity, reduced to the fields that matter for
/// nesting: where it sits and how it's oriented (both of which must move
/// with whatever part it's attached to), its content, and its height (font
/// size scales with the drawing, not with the part's rotation, so it's
/// carried through unchanged). `is_multiline` records which DXF entity type
/// it came from, so export can round-trip it as the same kind rather than
/// silently converting every text to a single-line `TEXT`; DXF-specific
/// formatting beyond that (columns, background fill, text style) isn't
/// preserved - a real simplification, not a bug, matching this module's
/// existing "reduce to what nesting needs" approach for circles.
#[derive(Clone, Debug, PartialEq)]
pub struct TextAnnotation {
    pub position: Point,
    /// Degrees. Note this is already normalized to DXF `TEXT`'s convention
    /// even for text parsed from an `MTEXT` entity - see `entity_to_text`'s
    /// doc comment for the radians-vs-degrees quirk between the two.
    pub rotation_deg: f64,
    pub height: f64,
    pub value: String,
    pub is_multiline: bool,
}

/// One original LWPOLYLINE vertex, kept verbatim (not tessellated) so a
/// rounded-corner part can be written back out on export as a real arc
/// instead of a many-sided polygon approximation. `bulge` is DXF's own
/// `tan(included_angle / 4)` encoding of the arc from this vertex to the
/// next (`0.0` for a plain straight segment) - see `tessellate_bulge`'s
/// doc comment for the convention. A chord-relative ratio, so it's
/// invariant under rotation/translation: only `point` needs transforming
/// in `rotate_layered_polygon`/`shift_layered_polygon`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RealVertex {
    pub point: Point,
    pub bulge: f64,
}

/// A closed profile extracted from one or more DXF entities, tagged with its
/// source layer and (for holes) nested children. Mirrors the `.children` /
/// `.isCircle` shape `svgparser.js` produced for SVG polygons.
#[derive(Clone, Debug, PartialEq)]
pub struct LayeredPolygon {
    pub points: Vec<Point>,
    pub layer: String,
    pub is_circle: Option<Circle>,
    pub children: Vec<LayeredPolygon>,
    /// Text/label entities whose insertion point falls inside this specific
    /// node's boundary - see `attach_texts`.
    pub texts: Vec<TextAnnotation>,
    /// The original (untessellated) LWPOLYLINE vertex/bulge list this node
    /// came from, if it came from one - lets `dxf_export` write a real arc
    /// back out on export instead of `points`' tessellated approximation.
    /// `None` for anything without a real boundary to retain: a bare
    /// circle/full-sweep arc (those have `is_circle` instead, which export
    /// checks first), an SVG-imported shape (no DXF-bulge equivalent),
    /// unsupported entity types, or a hand-built shape from the UI.
    /// Nothing in `nesting` ever reads this - it only exists to survive
    /// the round trip from import to export unpadded and untouched.
    pub real_boundary: Option<Vec<RealVertex>>,
}

impl LayeredPolygon {
    /// The single constructor. `children`/`texts`/`real_boundary` start
    /// empty; a caller that needs them fills them in afterwards.
    pub fn new(points: Vec<Point>, layer: String, is_circle: Option<Circle>) -> Self {
        LayeredPolygon {
            points,
            layer,
            is_circle,
            children: Vec::new(),
            texts: Vec::new(),
            real_boundary: None,
        }
    }
}

/// Port of `background.js`'s `rotatePolygon`, extended to a `LayeredPolygon`
/// (points + recursive children, same as the original recursing into
/// `polygon.children`). Carries `isCircle` metadata through rotation (center
/// rotates, radius is invariant) - without this, a rotated circular hole/part
/// loses its fast-path eligibility in `inner_nfp`'s circular-disk dispatch.
pub fn rotate_layered_polygon(poly: &LayeredPolygon, degrees: f64) -> LayeredPolygon {
    let angle = degrees * std::f64::consts::PI / 180.0;
    let (sin, cos) = angle.sin_cos();
    let points = poly
        .points
        .iter()
        .map(|p| Point::new(p.x * cos - p.y * sin, p.x * sin + p.y * cos))
        .collect();
    let children = poly.children.iter().map(|c| rotate_layered_polygon(c, degrees)).collect();
    let is_circle = poly.is_circle.map(|c| Circle {
        cx: c.cx * cos - c.cy * sin,
        cy: c.cx * sin + c.cy * cos,
        r: c.r,
    });
    // Text rotates the same way a circle's center does (position) plus its
    // own rotation angle accumulates - a label glued to a part must end up
    // reading in the same direction relative to the part, no matter how
    // many times the part itself gets rotated during placement search.
    let texts = poly
        .texts
        .iter()
        .map(|t| TextAnnotation {
            position: Point::new(t.position.x * cos - t.position.y * sin, t.position.x * sin + t.position.y * cos),
            rotation_deg: (t.rotation_deg + degrees).rem_euclid(360.0),
            height: t.height,
            value: t.value.clone(),
            is_multiline: t.is_multiline,
        })
        .collect();
    let real_boundary = poly.real_boundary.as_ref().map(|verts| {
        verts
            .iter()
            .map(|v| RealVertex { point: Point::new(v.point.x * cos - v.point.y * sin, v.point.x * sin + v.point.y * cos), bulge: v.bulge })
            .collect()
    });

    LayeredPolygon {
        points,
        layer: poly.layer.clone(),
        is_circle,
        children,
        texts,
        real_boundary,
    }
}

/// Port of `background.js`'s `shiftPolygon`: translates a polygon (and its
/// holes) by `(dx, dy)`. Non-destructive, same as the original. **Disclosed
/// non-bit-for-bit divergence**: the original has no `.isCircle` handling at
/// all and its shifted output silently loses circle metadata; this version
/// translates `is_circle`'s center along with the points instead (a real
/// circle's center really should move with it). Harmless today - nothing
/// downstream of this function reads `is_circle` on its result - but if a
/// future caller ever re-feeds a shifted polygon back into the circular-hole
/// NFP fast path, it'll see live metadata where the original would not have.
pub fn shift_layered_polygon(poly: &LayeredPolygon, dx: f64, dy: f64) -> LayeredPolygon {
    let points = poly.points.iter().map(|p| Point::new(p.x + dx, p.y + dy)).collect();
    let children = poly.children.iter().map(|c| shift_layered_polygon(c, dx, dy)).collect();
    let is_circle = poly.is_circle.map(|c| Circle { cx: c.cx + dx, cy: c.cy + dy, r: c.r });
    let texts = poly
        .texts
        .iter()
        .map(|t| TextAnnotation { position: Point::new(t.position.x + dx, t.position.y + dy), ..t.clone() })
        .collect();
    let real_boundary = poly.real_boundary.as_ref().map(|verts| verts.iter().map(|v| RealVertex { point: Point::new(v.point.x + dx, v.point.y + dy), bulge: v.bulge }).collect());

    LayeredPolygon {
        points,
        layer: poly.layer.clone(),
        is_circle,
        children,
        texts,
        real_boundary,
    }
}

/// Reflects a part across the Y axis (`x -> -x`) - the "flip it over"
/// variant the nest may place instead of the original when the material has
/// no good side (see `nesting::dispatch`'s rotation-gene decoding for how a
/// run opts into it). Not a rotation: no rotation angle produces a
/// reflection, which is exactly why a mirrored variant can fit where none of
/// the rotations do.
///
/// Point order is reversed, not just negated: a reflection alone flips
/// winding direction, and the Clipper2 `NonZero` fill rule downstream reads
/// an outline's winding relative to its holes' - flipping every ring's
/// winding but keeping the point order would silently change what counts as
/// material. Reversing restores the original winding.
pub fn mirror_layered_polygon(poly: &LayeredPolygon) -> LayeredPolygon {
    let points = poly.points.iter().rev().map(|p| Point::new(-p.x, p.y)).collect();
    let children = poly.children.iter().map(mirror_layered_polygon).collect();
    let is_circle = poly.is_circle.map(|c| Circle { cx: -c.cx, cy: c.cy, r: c.r });
    // ponytail: label geometry is mirrored along with the part (position
    // and baseline direction), which is what physically happens to an
    // engraved label on a flipped part - the glyphs are not re-laid-out to
    // read left-to-right again.
    let texts = poly
        .texts
        .iter()
        .map(|t| TextAnnotation { position: Point::new(-t.position.x, t.position.y), rotation_deg: (180.0 - t.rotation_deg).rem_euclid(360.0), ..t.clone() })
        .collect();
    // `bulge` is a *signed* arc encoding (`tan(angle/4)`, positive = CCW)
    // attached to the segment leaving each vertex, so the reversal above
    // has to move it as well as flip it: reflecting negates the sign,
    // traversing the segment backwards negates it again (net: unchanged),
    // and the segment that used to leave vertex `src` now leaves the vertex
    // that follows it in the reversed list - i.e. each reversed vertex
    // inherits its *predecessor's* bulge.
    let real_boundary = poly.real_boundary.as_ref().map(|verts| {
        let n = verts.len();
        (0..n)
            .map(|j| {
                let src = n - 1 - j;
                RealVertex { point: Point::new(-verts[src].point.x, verts[src].point.y), bulge: verts[(src + n - 1) % n].bulge }
            })
            .collect()
    });

    LayeredPolygon { points, layer: poly.layer.clone(), is_circle, children, texts, real_boundary }
}

/// Port of `background.js`'s `polygonMaterialArea`: polygon area minus the
/// area of its holes, clamped to non-negative (matches `Math.max(0, ...)`).
pub fn polygon_material_area(poly: &LayeredPolygon) -> f64 {
    let mut area = polygon_area(&poly.points).abs();
    for child in &poly.children {
        area -= polygon_area(&child.points).abs();
    }
    area.max(0.0)
}

/// Minimum angular step per tessellated arc segment, regardless of how loose
/// `curve_tolerance` is - keeps degenerate/huge-tolerance inputs from
/// collapsing an arc to a single chord.
const MIN_ARC_SEGMENTS: u32 = 2;
/// Upper bound on tessellation segments for one arc/circle, so a tiny
/// `curve_tolerance` on a huge-radius circle can't runaway-allocate.
const MAX_ARC_SEGMENTS: u32 = 720;

/// Ceiling on the chord error as a fraction of the arc's own radius. A flat
/// `curve_tolerance` is a sane budget for a 200mm curve and a disaster for a
/// 2mm fillet: at the 0.3mm default, a 3mm rounded corner is allowed 10% of
/// its radius in error and collapses to two chords. Capping the tolerance at
/// 2% of the radius (~7 segments on a 90 degree corner, whatever its size)
/// makes the budget scale with the feature instead of the drawing.
pub(crate) const MAX_RELATIVE_SAGITTA: f64 = 0.02;

/// The max angular step (radians) that keeps the chord-to-arc sagitta error
/// within `tolerance` for the given `radius` (basic circular chord-error
/// bound: error ~= r*(1 - cos(dtheta/2))). The tolerance actually applied is
/// the tighter of `tolerance` and `MAX_RELATIVE_SAGITTA * radius`, so small
/// curves are never flattened by a budget meant for big ones.
fn arc_step_angle(radius: f64, tolerance: f64) -> f64 {
    let r = radius.abs().max(1e-9);
    let tol = tolerance.min(MAX_RELATIVE_SAGITTA * r);
    let ratio = (1.0 - (tol / r)).clamp(-1.0, 1.0);
    (2.0 * ratio.acos()).max(0.001)
}

pub(crate) fn segment_count(total_angle: f64, radius: f64, tolerance: f64) -> u32 {
    let step = arc_step_angle(radius, tolerance);
    let n = (total_angle.abs() / step).ceil() as u32;
    n.clamp(MIN_ARC_SEGMENTS, MAX_ARC_SEGMENTS)
}

/// Tessellates a full circle into a closed polygon, starting at angle 0
/// (matching the plan's "circle tessellation always starts on the boundary"
/// invariant that `circular_nfp`'s fast path depends on).
pub fn tessellate_circle(cx: f64, cy: f64, r: f64, tolerance: f64) -> Vec<Point> {
    let n = segment_count(2.0 * std::f64::consts::PI, r, tolerance);
    (0..n)
        .map(|i| {
            let theta = 2.0 * std::f64::consts::PI * (i as f64) / (n as f64);
            Point::new(cx + r * theta.cos(), cy + r * theta.sin())
        })
        .collect()
}

/// Converts a DXF LWPOLYLINE bulge segment (from `p0` to `p1`) into the
/// intermediate points of its arc, excluding both endpoints (the caller
/// already has them). `bulge` is `tan(included_angle / 4)`; positive = CCW,
/// negative = CW, by DXF convention.
fn tessellate_bulge(p0: Point, p1: Point, bulge: f64, tolerance: f64) -> Vec<Point> {
    if bulge == 0.0 {
        return Vec::new();
    }

    let dx = p1.x - p0.x;
    let dy = p1.y - p0.y;
    let chord = dx.hypot(dy);
    if chord < 1e-12 {
        return Vec::new();
    }

    let theta = 4.0 * bulge.atan(); // signed included angle
    let sagitta = bulge * chord / 2.0; // exact identity: sagitta = tan(theta/4) * chord/2
    let radius = (sagitta * sagitta + (chord / 2.0) * (chord / 2.0)) / (2.0 * sagitta);

    let ux = dx / chord;
    let uy = dy / chord;
    let nx = -uy; // perpendicular, 90 deg CCW from chord direction
    let ny = ux;

    let mx = (p0.x + p1.x) / 2.0;
    let my = (p0.y + p1.y) / 2.0;
    let cx = mx + nx * (radius - sagitta);
    let cy = my + ny * (radius - sagitta);

    let start_angle = (p0.y - cy).atan2(p0.x - cx);
    let n = segment_count(theta, radius, tolerance);

    (1..n)
        .map(|i| {
            let a = start_angle + theta * (i as f64) / (n as f64);
            Point::new(cx + radius.abs() * a.cos(), cy + radius.abs() * a.sin())
        })
        .collect()
}

/// Builds a `LayeredPolygon::real_boundary` list straight off the same
/// vertex slice `lwpolyline_to_points` tessellates, so it's automatically
/// consistent with whatever closed-loop handling (e.g.
/// `closes_itself_by_duplicate_point`) the caller already applied to that
/// slice - no separate dedup logic needed here.
fn real_boundary_from_vertices(verts: &[dxf::LwPolylineVertex]) -> Vec<RealVertex> {
    verts.iter().map(|v| RealVertex { point: Point::new(v.x, v.y), bulge: v.bulge }).collect()
}

/// The older `POLYLINE`/`VERTEX` entity pair, reduced to the same
/// `(point, bulge)` list an `LWPOLYLINE` gives us. The `dxf` crate has
/// already re-assembled the trailing `VERTEX` entities and their `SEQEND`
/// into `Polyline`'s own vertex list by the time we see it, so there is no
/// entity-stream state machine to write here - the two entity types differ
/// only in how their vertices are spelled, and every consumer below works on
/// `RealVertex` so neither needs its own tessellation path.
fn polyline_real_vertices(poly: &dxf::entities::Polyline) -> Vec<RealVertex> {
    poly.vertices().map(|v| RealVertex { point: Point::new(v.location.x, v.location.y), bulge: v.bulge }).collect()
}

fn lwpolyline_to_points(verts: &[RealVertex], is_closed: bool, tolerance: f64) -> Vec<Point> {
    let mut points = Vec::with_capacity(verts.len());
    let n = verts.len();

    for i in 0..n {
        let p0 = verts[i].point;
        points.push(p0);

        // only emit the arc between this vertex and the next if there IS a
        // next vertex to connect to (the last vertex only connects onward
        // when the polyline is closed, wrapping back to vertex 0)
        let has_next = i + 1 < n || is_closed;
        if has_next && verts[i].bulge != 0.0 {
            let p1 = verts[if i + 1 < n { i + 1 } else { 0 }].point;
            points.extend(tessellate_bulge(p0, p1, verts[i].bulge, tolerance));
        }
    }

    points
}

/// True if `poly`'s DXF closed flag is unset but its own vertex list already
/// closes itself by repeating the first vertex's coordinates as the last -
/// a real-world export quirk (confirmed against
/// github.com/christianp/aperiodic-monotile's `hat-monotile.dxf`: a tool
/// that emits an "open" polyline but duplicates the first point at the end
/// instead of setting the closed bit and omitting the duplicate). The
/// duplicate point itself must still be dropped before treating the loop as
/// closed - see the `entity_to_polygon` call site.
fn closes_itself_by_duplicate_point(verts: &[RealVertex]) -> bool {
    match (verts.first(), verts.last()) {
        (Some(first), Some(last)) if verts.len() >= 4 => {
            (first.point.x - last.point.x).abs() < 1e-9 && (first.point.y - last.point.y).abs() < 1e-9
        }
        _ => false,
    }
}

/// Shared tail of every polyline-shaped entity arm: turn a `(point, bulge)`
/// list plus its closed flag into a closed profile, or `None` if it isn't
/// one. Keeps `LWPOLYLINE` and the older `POLYLINE` on literally the same
/// code path rather than two near-copies that can drift.
fn polyline_profile(verts: &[RealVertex], is_closed: bool, layer: String, tolerance: f64) -> Option<LayeredPolygon> {
    // Drop the redundant closing vertex (identical to the first) before
    // treating the loop as closed - otherwise it'd produce a zero-length
    // final edge back to vertex 0.
    let verts = if !is_closed && closes_itself_by_duplicate_point(verts) { &verts[..verts.len() - 1] } else { verts };
    if !is_closed && !closes_itself_by_duplicate_point(verts) && verts.len() == verts.len() {
        // fall through - the caller decides; see `entity_to_polygon`.
    }
    let points = lwpolyline_to_points(verts, true, tolerance);
    if points.len() < 3 {
        return None;
    }
    Some(LayeredPolygon { real_boundary: Some(verts.to_vec()), ..LayeredPolygon::new(points, layer, None) })
}

/// Samples a DXF `SPLINE` into points.
///
/// **Why this is here rather than a crate.** A DXF spline is a clamped,
/// possibly rational B-spline: control points, a knot vector, and optional
/// weights. Evaluating one is de Boor's algorithm, which is the twenty lines
/// below - and nothing else in a NURBS library would be used. The `dxf` crate
/// parses the fields and stops there.
///
/// Real CAD files lean on this constantly. Anything drawn with a freehand or
/// fitted curve exports as `SPLINE`, and without this such a file imports as
/// no geometry at all rather than as a bad approximation of some.
///
/// Rational splines (a `weight_values` list of the right length) are handled
/// in homogeneous coordinates; the far more common non-rational case skips
/// that entirely.
#[must_use]
pub fn tessellate_spline(spline: &dxf::entities::Spline, tolerance: f64) -> Vec<Point> {
    // A spline drawn "by fit points" may be saved with only the points it
    // passes through and no control net at all - AutoCAD does this.
    if spline.control_points.is_empty() && spline.fit_points.len() >= 2 {
        let fit: Vec<Point> = spline.fit_points.iter().map(|p| Point::new(p.x, p.y)).collect();
        return interpolate_fit_points(&fit, spline.is_closed() || spline.is_periodic(), tolerance);
    }
    let degree = spline.degree_of_curve.max(1) as usize;
    let control: Vec<Point> = spline.control_points.iter().map(|p| Point::new(p.x, p.y)).collect();
    let knots = &spline.knot_values;
    // A valid clamped B-spline has exactly `points + degree + 1` knots. Junk
    // that does not satisfy that cannot be evaluated, and guessing at a repair
    // would invent geometry the drawing does not contain.
    if control.len() <= degree || knots.len() != control.len() + degree + 1 {
        return Vec::new();
    }
    let weights: Option<&Vec<f64>> = (spline.weight_values.len() == control.len()).then_some(&spline.weight_values);

    // The curve only exists over `knots[degree] ..= knots[n]`; the repeated
    // knots either side are the clamping.
    let (lo, hi) = (knots[degree], knots[control.len()]);
    if !(hi > lo) {
        return Vec::new();
    }

    // One sample budget per knot span, from how far that span's control
    // points wander - a nearly straight span needs two points, a tight curl
    // needs many. `segment_count` on the span's own polygon length against
    // `tolerance` is the same sagitta rule the arc and bulge tessellators use.
    let mut points: Vec<Point> = Vec::new();
    for span in degree..control.len() {
        let (a, b) = (knots[span], knots[span + 1]);
        if b <= a {
            continue; // repeated knot: no parameter range, no samples
        }
        let reach: f64 = control[span - degree..=span].windows(2).map(|w| w[0].distance_to(w[1])).sum();
        let steps = segment_count(1.0, reach, tolerance).max(2);
        for i in 0..steps {
            let t = a + (b - a) * (i as f64) / (steps as f64);
            points.push(de_boor(t, degree, &control, knots, weights));
        }
    }
    points.push(de_boor(hi, degree, &control, knots, weights));
    points.dedup_by(|a, b| a.within_distance(*b, 1e-9));
    points
}

/// One point on a B-spline, by de Boor's algorithm.
fn de_boor(t: f64, degree: usize, control: &[Point], knots: &[f64], weights: Option<&Vec<f64>>) -> Point {
    // The span `t` falls in: the last index whose knot is still <= t, clamped
    // so the very end of the curve evaluates on the final span rather than
    // running off the end of the array.
    let last = control.len() - 1;
    let mut span = degree;
    for k in degree..control.len() {
        if t >= knots[k] {
            span = k;
        }
    }
    span = span.min(last);

    // Work in homogeneous coordinates so a rational spline needs no separate
    // path: a non-rational one is simply every weight = 1.
    let w = |i: usize| weights.map_or(1.0, |v| v[i]);
    let mut d: Vec<(f64, f64, f64)> = (0..=degree)
        .map(|j| {
            let i = span + j - degree;
            let wi = w(i);
            (control[i].x * wi, control[i].y * wi, wi)
        })
        .collect();

    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let i = span + j - degree;
            let denom = knots[i + degree + 1 - r] - knots[i];
            let alpha = if denom.abs() < 1e-12 { 0.0 } else { (t - knots[i]) / denom };
            let (p, q) = (d[j - 1], d[j]);
            d[j] = (p.0 + (q.0 - p.0) * alpha, p.1 + (q.1 - p.1) * alpha, p.2 + (q.2 - p.2) * alpha);
        }
    }

    let (x, y, weight) = d[degree];
    if weight.abs() < 1e-12 {
        Point::new(x, y)
    } else {
        Point::new(x / weight, y / weight)
    }
}

/// A smooth curve through `fit`, for a fit-point-only spline. Centripetal
/// Catmull-Rom, not the exact cubic AutoCAD solves for: it passes through
/// every fit point and cannot overshoot or cusp on uneven spacing, and the
/// difference between the two is far inside a cutting tolerance.
/// A closed curve comes back without its first point repeated.
fn interpolate_fit_points(fit: &[Point], closed: bool, tolerance: f64) -> Vec<Point> {
    let mut p = fit.to_vec();
    p.dedup_by(|a, b| a.within_distance(*b, 1e-9));
    if closed && p.len() > 2 && p[0].within_distance(p[p.len() - 1], 1e-9) {
        p.pop();
    }
    let n = p.len();
    if n < 2 {
        return p;
    }
    // Past an open end, mirror the neighbour through the endpoint, so the end
    // segment leaves along its own chord.
    let at = |i: isize| -> Point {
        if closed {
            p[i.rem_euclid(n as isize) as usize]
        } else if i < 0 {
            Point::new(2.0 * p[0].x - p[1].x, 2.0 * p[0].y - p[1].y)
        } else if i as usize >= n {
            Point::new(2.0 * p[n - 1].x - p[n - 2].x, 2.0 * p[n - 1].y - p[n - 2].y)
        } else {
            p[i as usize]
        }
    };
    let segments = if closed { n } else { n - 1 };
    let mut out = Vec::new();
    for i in 0..segments as isize {
        let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        let steps = segment_count(std::f64::consts::FRAC_PI_2, p1.distance_to(p2), tolerance).max(4);
        for k in 0..steps {
            out.push(catmull_rom(p0, p1, p2, p3, k as f64 / steps as f64));
        }
    }
    if !closed {
        out.push(p[n - 1]);
    }
    out
}

/// One point on the centripetal Catmull-Rom segment from `p1` to `p2`
/// (Barry-Goldman pyramid), `u` in `0..=1`.
fn catmull_rom(p0: Point, p1: Point, p2: Point, p3: Point, u: f64) -> Point {
    let knot = |a: Point, b: Point| a.distance_to(b).sqrt().max(1e-9);
    let (t0, t1) = (0.0, knot(p0, p1));
    let t2 = t1 + knot(p1, p2);
    let t3 = t2 + knot(p2, p3);
    let t = t1 + (t2 - t1) * u;
    let lerp = |a: Point, b: Point, ta: f64, tb: f64| {
        let w = (t - ta) / (tb - ta);
        Point::new(a.x + (b.x - a.x) * w, a.y + (b.y - a.y) * w)
    };
    let (a1, a2, a3) = (lerp(p0, p1, t0, t1), lerp(p1, p2, t1, t2), lerp(p2, p3, t2, t3));
    let (b1, b2) = (lerp(a1, a2, t0, t2), lerp(a2, a3, t1, t3));
    lerp(b1, b2, t1, t2)
}

/// Samples a DXF `ELLIPSE`, returning the points and whether it is a full
/// loop (closed, no repeated end point) or an arc (both ends included).
///
/// Centre and major axis are world coordinates; the minor axis is
/// `normal x major` scaled by the ratio, and the parameter runs
/// counter-clockwise about the normal - so a `-Z` ellipse runs clockwise in
/// the XY plane, which is all the OCS handling an ellipse needs.
fn tessellate_ellipse(ellipse: &dxf::entities::Ellipse, tolerance: f64) -> (Vec<Point>, bool) {
    let (mx, my) = (ellipse.major_axis.x, ellipse.major_axis.y);
    let a = mx.hypot(my);
    let ratio = ellipse.minor_axis_ratio.abs();
    if a < 1e-12 || ratio < 1e-12 {
        return (Vec::new(), false);
    }
    let s = if ellipse.normal.z < 0.0 { -1.0 } else { 1.0 };
    let (nx, ny) = (-s * my * ratio, s * mx * ratio);
    let tau = std::f64::consts::TAU;
    let mut sweep = (ellipse.end_parameter - ellipse.start_parameter).rem_euclid(tau);
    let full = sweep < 1e-9 || tau - sweep < 1e-9;
    if full {
        sweep = tau;
    }
    // In parameter space the chord error is bounded by |second derivative| <= a,
    // so budget against the major radius - with the relative cap taken from
    // the minor one, so a thin ellipse is not flattened at its tight ends.
    let b = a * ratio;
    let n = segment_count(sweep, a.max(b), tolerance.min(MAX_RELATIVE_SAGITTA * a.min(b)));
    let count = if full { n } else { n + 1 };
    let (cx, cy) = (ellipse.center.x, ellipse.center.y);
    let points = (0..count)
        .map(|i| {
            let t = ellipse.start_parameter + sweep * (i as f64) / (n as f64);
            let (sin, cos) = t.sin_cos();
            Point::new(cx + cos * mx + sin * nx, cy + cos * my + sin * ny)
        })
        .collect();
    (points, full)
}

/// Whether a sampled spline comes back to where it started.
///
/// The `is_closed` flag is the documented way to say so and real files do not
/// always set it - LibreCAD writes `flags 4096` on a closed loop, which is not
/// any documented spline flag - so the geometry is the authority and the flag
/// is a hint.
fn spline_is_closed(spline: &dxf::entities::Spline, points: &[Point]) -> bool {
    if spline.is_closed() || spline.is_periodic() {
        return true;
    }
    matches!((points.first(), points.last()), (Some(a), Some(b)) if a.within_distance(*b, 1e-6) && points.len() > 2)
}

/// True if an ARC's angular sweep is a full circle (some DXF exporters
/// represent circles as a 0-360 degree ARC rather than a CIRCLE entity).
fn arc_is_full_circle(arc: &dxf::entities::Arc) -> bool {
    let sweep = (arc.end_angle - arc.start_angle).rem_euclid(360.0);
    sweep < 1e-6 || (360.0 - sweep) < 1e-6
}

/// Converts one DXF entity into a closed profile, if it represents one.
/// Returns `None` for entity types that aren't (yet) supported, or that
/// aren't closed (e.g. an open LWPOLYLINE or a partial ARC) - see the module
/// doc comment for what's deliberately not handled yet.
pub fn entity_to_polygon(entity: &Entity, curve_tolerance: f64) -> Option<LayeredPolygon> {
    let layer = entity.common.layer.clone();

    match &entity.specific {
        EntityType::LwPolyline(poly) => polyline_profile(&real_boundary_from_vertices(&poly.vertices), poly.is_closed(), layer, curve_tolerance),
        // The older POLYLINE entity, same treatment - see
        // `polyline_real_vertices`. 3D polylines and polyface/polygon meshes
        // share the entity type but are not planar profiles, so they're
        // rejected outright rather than silently flattened onto XY.
        EntityType::Polyline(poly) if !poly.is_3d_polyline() && !poly.is_3d_polygon_mesh() && !poly.is_polyface_mesh() => {
            polyline_profile(&polyline_real_vertices(poly), poly.is_closed(), layer, curve_tolerance)
        }
        // A spline that comes back to its own start is a profile in its own
        // right; one that does not is an edge for `entity_to_edge` to chain.
        EntityType::Spline(spline) => {
            let mut points = tessellate_spline(spline, curve_tolerance);
            if !spline_is_closed(spline, &points) {
                return None;
            }
            // Drop the duplicated closing point: every consumer here treats a
            // point list as implicitly closed, and keeping it would leave a
            // zero-length final edge.
            if matches!((points.first(), points.last()), (Some(a), Some(b)) if a.within_distance(*b, 1e-6)) {
                points.pop();
            }
            if points.len() < 3 {
                return None;
            }
            Some(LayeredPolygon::new(points, layer, None))
        }
        EntityType::Circle(circle) => {
            let points = tessellate_circle(circle.center.x, circle.center.y, circle.radius, curve_tolerance);
            let meta = Circle {
                cx: circle.center.x,
                cy: circle.center.y,
                r: circle.radius,
            };
            Some(LayeredPolygon::new(points, layer, Some(meta)))
        }
        EntityType::Arc(arc) if arc_is_full_circle(arc) => {
            let points = tessellate_circle(arc.center.x, arc.center.y, arc.radius, curve_tolerance);
            let meta = Circle {
                cx: arc.center.x,
                cy: arc.center.y,
                r: arc.radius,
            };
            Some(LayeredPolygon::new(points, layer, Some(meta)))
        }
        EntityType::Ellipse(ellipse) => match tessellate_ellipse(ellipse, curve_tolerance) {
            (points, true) if points.len() >= 3 => Some(LayeredPolygon::new(points, layer, None)),
            _ => None,
        },
        _ => None,
    }
}

/// One open, already-tessellated edge waiting to be chained into a closed
/// ring - a `LINE`'s two endpoints, a partial `ARC`'s tessellated sweep, or
/// an open polyline that never closed itself. Carries `layer` because
/// chaining is per-layer (see `chain_edges`).
#[derive(Clone, Debug)]
struct Edge {
    points: Vec<Point>,
    /// The same run of geometry in its *unflattened* form: one vertex per
    /// real corner, each carrying the bulge of the segment that leaves it.
    /// An `ARC` is two vertices and a bulge here while `points` holds its
    /// whole tessellation, which is what lets a ring chained out of loose
    /// segments export as real arcs instead of as a fan of chords.
    ///
    /// Always the same run in the same direction as `points`, with the same
    /// first and last vertex - `chain_edges` keeps the two in step, and
    /// export trusts them to describe the same closed profile.
    real: Vec<RealVertex>,
    layer: String,
}

impl Edge {
    /// A straight edge: the sparse form is just its endpoints.
    fn straight(points: Vec<Point>, layer: String) -> Edge {
        let real = points.iter().map(|&point| RealVertex { point, bulge: 0.0 }).collect();
        Edge { points, real, layer }
    }

    fn start(&self) -> Point {
        self.points[0]
    }

    fn end(&self) -> Point {
        self.points[self.points.len() - 1]
    }

    /// Walking an edge backwards moves each bulge onto the vertex the
    /// segment now *leaves* (its old far end) and flips its sign, since a
    /// bulge is signed by the direction of travel. The new tail keeps no
    /// bulge: nothing leaves it yet.
    fn reversed(&self) -> Edge {
        let n = self.real.len();
        let real = (0..n)
            .map(|j| {
                let src = n - 1 - j;
                let bulge = if src == 0 { 0.0 } else { -self.real[src - 1].bulge };
                RealVertex { point: self.real[src].point, bulge }
            })
            .collect();
        Edge { points: self.points.iter().rev().copied().collect(), real, layer: self.layer.clone() }
    }
}

/// Tessellates a partial (non-full-circle) ARC into an open point list,
/// endpoints included. DXF arcs always sweep counter-clockwise from
/// `start_angle` to `end_angle`, both in degrees.
fn arc_to_points(arc: &dxf::entities::Arc, tolerance: f64) -> Vec<Point> {
    let start = arc.start_angle.to_radians();
    let sweep = (arc.end_angle - arc.start_angle).rem_euclid(360.0).to_radians();
    let n = segment_count(sweep, arc.radius, tolerance);
    (0..=n)
        .map(|i| {
            let theta = start + sweep * (i as f64) / (n as f64);
            Point::new(arc.center.x + arc.radius * theta.cos(), arc.center.y + arc.radius * theta.sin())
        })
        .collect()
}

/// An open polyline is just a many-point edge - a real profile is often
/// drawn as two or three open polylines meeting end to end, not only as
/// bare LINEs.
fn open_polyline_edge(verts: &[RealVertex], is_closed: bool, layer: String, tolerance: f64) -> Option<Edge> {
    if is_closed || closes_itself_by_duplicate_point(verts) || verts.len() < 2 {
        return None; // already a closed profile (or too short to be an edge)
    }
    Some(Edge { points: lwpolyline_to_points(verts, false, tolerance), real: verts.to_vec(), layer })
}

/// The open edge an entity contributes to the chaining pass, if any.
/// Deliberately only the cases `entity_to_polygon` itself rejects - anything
/// that already converts to a closed profile on its own never reaches here
/// (see `entities_to_polygons_chained`).
fn entity_to_edge(entity: &Entity, curve_tolerance: f64) -> Option<Edge> {
    let layer = entity.common.layer.clone();
    match &entity.specific {
        EntityType::Line(line) => {
            let a = Point::new(line.p1.x, line.p1.y);
            let b = Point::new(line.p2.x, line.p2.y);
            if a.within_distance(b, 1e-9) {
                return None; // zero-length line: no direction, nothing to chain
            }
            Some(Edge::straight(vec![a, b], layer))
        }
        EntityType::Arc(arc) if !arc_is_full_circle(arc) => {
            let points = arc_to_points(arc, curve_tolerance);
            // The whole arc as one bulge segment: `bulge` is tan(sweep/4) by
            // DXF definition, and a DXF arc always sweeps counter-clockwise
            // (positive) from `start_angle`, so the sign is never in doubt.
            let sweep = (arc.end_angle - arc.start_angle).rem_euclid(360.0).to_radians();
            let real = vec![
                RealVertex { point: points[0], bulge: (sweep / 4.0).tan() },
                RealVertex { point: points[points.len() - 1], bulge: 0.0 },
            ];
            Some(Edge { points, real, layer })
        }
        EntityType::Spline(spline) => {
            let points = tessellate_spline(spline, curve_tolerance);
            // A closed spline is already a profile - `entity_to_polygon` took
            // it - and offering it here as well would let the chainer emit the
            // same ring twice.
            // No bulge form for a spline - its sparse vertices *are* its
            // tessellation, honestly flat rather than a wrong arc.
            (points.len() >= 2 && !spline_is_closed(spline, &points)).then(|| Edge::straight(points, layer))
        }
        EntityType::LwPolyline(poly) => open_polyline_edge(&real_boundary_from_vertices(&poly.vertices), poly.is_closed(), layer, curve_tolerance),
        EntityType::Polyline(poly) if !poly.is_3d_polyline() && !poly.is_3d_polygon_mesh() && !poly.is_polyface_mesh() => {
            open_polyline_edge(&polyline_real_vertices(poly), poly.is_closed(), layer, curve_tolerance)
        }
        EntityType::Ellipse(ellipse) => match tessellate_ellipse(ellipse, curve_tolerance) {
            (points, false) if points.len() >= 2 => Some(Edge::straight(points, layer)),
            _ => None,
        },
        _ => None,
    }
}

/// What an import left out or changed. Every one of these used to be silent,
/// and a part that quietly loses a hole, or a file that quietly imports
/// nothing, reads to the user as "the app can't open my DXF".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportReport {
    /// Entity kinds nothing here turns into geometry (`3DSOLID`, `REGION`,
    /// a 3D polyline...), and how many of each were dropped.
    pub unsupported: std::collections::BTreeMap<String, usize>,
    /// Left out on purpose because it never reaches a cutter: paper space,
    /// invisible entities, layers switched off, DEFPOINTS.
    pub hidden: usize,
    /// Planar entities drawn in a plane other than XY - dropped, not flattened.
    pub tilted: usize,
    /// Loose edges that closed into no outline, even after healing.
    pub open_edges: usize,
    /// Gaps between loose edges closed with a straight segment, and the widest.
    pub healed_gaps: usize,
    pub widest_heal: f64,
    /// Outlines or edges drawn more than once; the copies were dropped.
    pub duplicates: usize,
    /// The `$INSUNITS` unit the drawing was converted to millimetres from,
    /// when it was not millimetres or unitless.
    pub converted_from: Option<&'static str>,
}

impl ImportReport {
    /// Nothing the user needs to hear about. `hidden` alone does not count:
    /// leaving out a title block is the import working, not a warning.
    pub fn is_clean(&self) -> bool {
        self.unsupported.is_empty() && self.tilted == 0 && self.open_edges == 0 && self.healed_gaps == 0 && self.duplicates == 0 && self.converted_from.is_none()
    }
}

/// Endpoint gaps up to this many millimetres are closed with a straight
/// segment - a drafting slip, not a design. Every heal is reported, so a
/// wrong one is visible rather than silently fabricated material.
const HEAL_RADIUS: f64 = 1.0;

/// Joins open edges into closed rings: the case where a profile only exists
/// once its `LINE`/`ARC`/open-polyline pieces are walked end to end. Real CAD
/// files export profiles this way constantly, and every one of those entities
/// is individually meaningless to `entity_to_polygon`.
///
/// The edges are a planar graph, and the profiles are its faces:
///
/// 1. endpoints within `epsilon` are one node;
/// 2. a straight edge passing through a dangling node is split there - that
///    is what an overlap (`0-60` and `40-100` along one side) or a T-junction
///    looks like before it is noded;
/// 3. an edge drawn twice between the same two nodes is kept once;
/// 4. dangling ends within `HEAL_RADIUS` of each other are joined, closest
///    pair first;
/// 5. edges still hanging off a dead end are pruned - an unclosed chain is
///    not a profile;
/// 6. each bounded face is traced by always taking the next edge clockwise
///    from the one just arrived along.
///
/// So two parts drawn with one shared (common-line) edge come back as two
/// parts, and a rectangle with a line across it as two cells.
///
/// **Chaining never crosses layers.** Layer identity has to survive import
/// (cut/etch/drill are different operations), so a `CUT` line and a `DRILL`
/// arc that happen to share an endpoint are not two halves of one ring.
///
/// `epsilon` is the endpoint-join radius. It is derived from
/// `curve_tolerance` (see `entities_to_polygons_chained`), **not** from
/// `polygon::TOL`: 1e-9 is a float-noise tolerance, while real CAD endpoints
/// that are meant to coincide routinely differ by far more than that after a
/// round trip through another tool.
fn chain_edges(edges: Vec<Edge>, epsilon: f64, report: &mut ImportReport) -> Vec<LayeredPolygon> {
    let mut by_layer: std::collections::BTreeMap<String, Vec<Edge>> = std::collections::BTreeMap::new();
    for edge in edges {
        by_layer.entry(edge.layer.clone()).or_default().push(edge);
    }
    by_layer.into_values().flat_map(|edges| chain_layer(edges, epsilon, report)).collect()
}

/// Snaps points to shared nodes: a grid of `epsilon` cells, so each lookup
/// checks nine cells instead of every node.
struct Nodes {
    points: Vec<Point>,
    grid: std::collections::HashMap<(i64, i64), Vec<usize>>,
    epsilon: f64,
}

impl Nodes {
    fn cell(&self, p: Point) -> (i64, i64) {
        ((p.x / self.epsilon).floor() as i64, (p.y / self.epsilon).floor() as i64)
    }

    fn id(&mut self, p: Point) -> usize {
        let (cx, cy) = self.cell(p);
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(ids) = self.grid.get(&(cx + dx, cy + dy)) {
                    if let Some(&id) = ids.iter().find(|&&id| self.points[id].within_distance(p, self.epsilon)) {
                        return id;
                    }
                }
            }
        }
        self.points.push(p);
        self.grid.entry((cx, cy)).or_default().push(self.points.len() - 1);
        self.points.len() - 1
    }
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    if len2 < 1e-24 {
        return p.distance_to(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    p.distance_to(Point::new(a.x + t * dx, a.y + t * dy))
}

/// One edge of the graph: its two node ids and its geometry, running from
/// `from` to `to`, with both end points snapped onto their nodes.
struct GraphEdge {
    from: usize,
    to: usize,
    edge: Edge,
}

fn degrees(graph: &[GraphEdge], nodes: usize) -> Vec<usize> {
    let mut deg = vec![0; nodes];
    for g in graph {
        deg[g.from] += 1;
        deg[g.to] += 1;
    }
    deg
}

fn chain_layer(edges: Vec<Edge>, epsilon: f64, report: &mut ImportReport) -> Vec<LayeredPolygon> {
    let mut rings = Vec::new();
    let mut nodes = Nodes { points: Vec::new(), grid: std::collections::HashMap::new(), epsilon };
    let mut graph: Vec<GraphEdge> = Vec::new();

    // 1. Nodes. An edge that comes back to its own start is a ring already.
    for mut edge in edges {
        if edge.points.len() >= 4 && edge.start().within_distance(edge.end(), epsilon) {
            rings.push(ring_from_walk(edge));
            continue;
        }
        let (from, to) = (nodes.id(edge.start()), nodes.id(edge.end()));
        if from == to {
            continue; // zero-length, or too short to be a ring
        }
        let last = edge.points.len() - 1;
        edge.points[0] = nodes.points[from];
        edge.points[last] = nodes.points[to];
        edge.real[0].point = nodes.points[from];
        let last_real = edge.real.len() - 1;
        edge.real[last_real].point = nodes.points[to];
        graph.push(GraphEdge { from, to, edge });
    }

    // 2. Node straight edges at the dangling ends lying on them.
    // ponytail: only two-point (LINE) edges are split, and only at dangling
    // nodes - that is every overlap and T-junction a drawing makes by
    // accident. A curve passing through a node, or a crossing at two
    // degree-2 nodes, is left alone.
    let mut deg = degrees(&graph, nodes.points.len());
    for d in 0..nodes.points.len() {
        if deg[d] != 1 {
            continue;
        }
        let p = nodes.points[d];
        let hit = graph.iter().position(|g| {
            g.from != d && g.to != d && g.edge.points.len() == 2 && {
                let (a, b) = (nodes.points[g.from], nodes.points[g.to]);
                distance_to_segment(p, a, b) < epsilon && !p.within_distance(a, epsilon) && !p.within_distance(b, epsilon)
            }
        });
        if let Some(i) = hit {
            let g = graph.swap_remove(i);
            let layer = g.edge.layer.clone();
            graph.push(GraphEdge { from: g.from, to: d, edge: Edge::straight(vec![nodes.points[g.from], p], layer.clone()) });
            graph.push(GraphEdge { from: d, to: g.to, edge: Edge::straight(vec![p, nodes.points[g.to]], layer) });
            deg[d] += 2;
        }
    }

    // 3. The same edge drawn twice. Same node pair and the same path between
    // them - compared by the mean of its points, which two halves of a circle
    // between the same two nodes do not share.
    let mean = |e: &Edge| {
        let n = e.points.len() as f64;
        Point::new(e.points.iter().map(|p| p.x).sum::<f64>() / n, e.points.iter().map(|p| p.y).sum::<f64>() / n)
    };
    let mut unique: Vec<GraphEdge> = Vec::with_capacity(graph.len());
    for g in graph {
        let key = (g.from.min(g.to), g.from.max(g.to));
        let m = mean(&g.edge);
        if unique.iter().any(|u| (u.from.min(u.to), u.from.max(u.to)) == key && mean(&u.edge).within_distance(m, epsilon)) {
            report.duplicates += 1;
        } else {
            unique.push(g);
        }
    }
    let mut graph = unique;

    // 4. Heal: join dangling ends within HEAL_RADIUS, closest pair first.
    let deg = degrees(&graph, nodes.points.len());
    let dangling: Vec<usize> = (0..nodes.points.len()).filter(|&n| deg[n] == 1).collect();
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (i, &a) in dangling.iter().enumerate() {
        for &b in &dangling[i + 1..] {
            let gap = nodes.points[a].distance_to(nodes.points[b]);
            if gap <= HEAL_RADIUS {
                pairs.push((gap, a, b));
            }
        }
    }
    pairs.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut joined = vec![false; nodes.points.len()];
    for (gap, a, b) in pairs {
        if joined[a] || joined[b] {
            continue;
        }
        joined[a] = true;
        joined[b] = true;
        let layer = graph[0].edge.layer.clone();
        graph.push(GraphEdge { from: a, to: b, edge: Edge::straight(vec![nodes.points[a], nodes.points[b]], layer) });
        report.healed_gaps += 1;
        report.widest_heal = report.widest_heal.max(gap);
    }

    // 5. Prune dead ends until none are left.
    loop {
        let deg = degrees(&graph, nodes.points.len());
        let before = graph.len();
        graph.retain(|g| deg[g.from] > 1 && deg[g.to] > 1);
        if graph.len() == before {
            break;
        }
        report.open_edges += before - graph.len();
    }

    // 6. Faces. Half-edge `2k` runs edge k forwards, `2k + 1` backwards.
    let direction = |h: usize| {
        let pts = &graph[h / 2].edge.points;
        let (a, b) = if h % 2 == 0 { (pts[0], pts[1]) } else { (pts[pts.len() - 1], pts[pts.len() - 2]) };
        (b.y - a.y).atan2(b.x - a.x)
    };
    let tail = |h: usize| if h % 2 == 0 { graph[h / 2].from } else { graph[h / 2].to };
    let mut leaving: Vec<Vec<usize>> = vec![Vec::new(); nodes.points.len()];
    for h in 0..graph.len() * 2 {
        leaving[tail(h)].push(h);
    }
    for list in &mut leaving {
        list.sort_by(|&x, &y| direction(x).total_cmp(&direction(y)));
    }
    // Arriving along `h`, leave by the edge next clockwise from the way back.
    let next = |h: usize| {
        let back = h ^ 1;
        let list = &leaving[tail(back)];
        let i = list.iter().position(|&x| x == back).expect("every half-edge leaves its own tail");
        list[(i + list.len() - 1) % list.len()]
    };

    let mut seen = vec![false; graph.len() * 2];
    for start in 0..graph.len() * 2 {
        if seen[start] {
            continue;
        }
        let mut walk: Option<Edge> = None;
        let mut h = start;
        while !seen[h] {
            seen[h] = true;
            let edge = &graph[h / 2].edge;
            let oriented = if h % 2 == 0 { edge.clone() } else { edge.reversed() };
            match walk.as_mut() {
                None => walk = Some(oriented),
                Some(w) => {
                    // Skip the shared endpoint itself, keep the rest. The
                    // walk's tail carries no bulge (nothing left it yet), and
                    // the vertex being skipped is the one holding the bulge of
                    // the segment about to be appended - so hand it over.
                    if let Some(joint) = w.real.last_mut() {
                        joint.bulge = oriented.real[0].bulge;
                    }
                    w.points.extend_from_slice(&oriented.points[1..]);
                    w.real.extend_from_slice(&oriented.real[1..]);
                }
            }
            h = next(h);
        }
        let Some(walk) = walk else { continue };
        // Clockwise faces are the outside of a component. A sliver thinner
        // than the join radius is two copies of one curve, not a part.
        // `polygon_area` is negative for counter-clockwise, which bounded faces are.
        let area = -polygon_area(&walk.points[..walk.points.len() - 1]);
        let perimeter: f64 = walk.points.windows(2).map(|w| w[0].distance_to(w[1])).sum();
        if area > epsilon * perimeter / 2.0 && walk.points.len() >= 4 {
            rings.push(ring_from_walk(walk));
        }
    }
    rings
}

/// A walk that ends on its own start, as a ring. Drops the duplicated
/// closing point - a `LayeredPolygon` never repeats its first vertex - from
/// both representations, which end on the same vertex by construction.
fn ring_from_walk(mut walk: Edge) -> LayeredPolygon {
    walk.points.pop();
    walk.real.pop();
    let ring = LayeredPolygon::new(std::mem::take(&mut walk.points), walk.layer.clone(), None);
    // Only worth carrying when it actually says something the tessellation
    // doesn't. A ring of pure straight segments is already described exactly
    // by its own points.
    let curved = walk.real.iter().any(|v| v.bulge != 0.0);
    LayeredPolygon { real_boundary: curved.then(|| std::mem::take(&mut walk.real)), ..ring }
}

/// `entities_to_polygons`, plus a second pass that chains whatever it
/// rejected (loose `LINE`s, partial `ARC`s, open polylines) into closed
/// rings. `import_drawing` is what a whole-drawing caller wants; this stays
/// for callers that already hold the entities.
pub fn entities_to_polygons_chained<'a>(entities: impl Iterator<Item = &'a Entity>, curve_tolerance: f64) -> Vec<LayeredPolygon> {
    let entities: Vec<&Entity> = entities.collect();
    profiles(&entities, curve_tolerance, &mut ImportReport::default())
}

/// Both passes, counting what neither could use.
fn profiles(entities: &[&Entity], curve_tolerance: f64, report: &mut ImportReport) -> Vec<LayeredPolygon> {
    let mut polygons = Vec::new();
    let mut leftovers = Vec::new();
    for entity in entities {
        if let Some(polygon) = entity_to_polygon(entity, curve_tolerance) {
            polygons.push(polygon);
        } else if let Some(edge) = entity_to_edge(entity, curve_tolerance) {
            leftovers.push(edge);
        } else if let Some(kind) = unsupported_kind(&entity.specific) {
            *report.unsupported.entry(kind).or_default() += 1;
        }
    }
    polygons.extend(chain_edges(leftovers, curve_tolerance, report));
    polygons
}

/// The name to report an entity under when nothing here could use it, or
/// `None` when it is a kind this module reads (and only failed for being
/// degenerate) or one that is annotation, never a profile.
fn unsupported_kind(entity: &EntityType) -> Option<String> {
    match entity {
        EntityType::Line(_)
        | EntityType::Arc(_)
        | EntityType::Circle(_)
        | EntityType::LwPolyline(_)
        | EntityType::Spline(_)
        | EntityType::Ellipse(_)
        | EntityType::Text(_)
        | EntityType::MText(_)
        | EntityType::Insert(_) => None,
        EntityType::Polyline(p) if p.is_3d_polyline() || p.is_3d_polygon_mesh() || p.is_polyface_mesh() => Some("3D POLYLINE".to_string()),
        EntityType::Polyline(_) => None,
        other => {
            // ponytail: the variant's name off its Debug form - forty match
            // arms for a log line is not worth it.
            let debug = format!("{other:?}");
            let name: String = debug.chars().take_while(|c| c.is_alphanumeric()).collect();
            const ANNOTATION: [&str; 11] = ["Dimension", "Viewport", "ModelPoint", "Leader", "Attribute", "Hatch", "Image", "Wipeout", "Tolerance", "Ray", "XLine"];
            (!ANNOTATION.iter().any(|a| name.contains(a))).then(|| name.to_uppercase())
        }
    }
}

/// Millimetres per drawing unit for a `$INSUNITS` value, with the unit's
/// symbol, or `None` for millimetres, unitless and the astronomical ones.
fn mm_per_unit(units: dxf::enums::Units) -> Option<(f64, &'static str)> {
    use dxf::enums::Units as U;
    Some(match units {
        U::Inches => (25.4, "in"),
        U::Feet => (304.8, "ft"),
        U::Miles => (1_609_344.0, "mi"),
        U::Centimeters => (10.0, "cm"),
        U::Meters => (1000.0, "m"),
        U::Kilometers => (1e6, "km"),
        U::Microinches => (2.54e-5, "µin"),
        U::Mils => (0.0254, "mil"),
        U::Yards => (914.4, "yd"),
        U::Angstroms => (1e-7, "Å"),
        U::Nanometers => (1e-6, "nm"),
        U::Microns => (1e-3, "µm"),
        U::Decimeters => (100.0, "dm"),
        U::Decameters => (1e4, "dam"),
        U::Hectometers => (1e5, "hm"),
        U::USSurveyFeet => (1200.0 / 3937.0 * 1000.0, "US survey ft"),
        U::USSurveyInch => (100.0 / 3937.0 * 1000.0, "US survey in"),
        U::USSurveyYard => (3600.0 / 3937.0 * 1000.0, "US survey yd"),
        U::USSurveyMile => (6_336_000.0 / 3937.0 * 1000.0, "US survey mi"),
        _ => return None,
    })
}

/// A ring equal to one already kept - the same outline drawn twice, which as
/// a parent and its own hole would be a part with no material at all.
/// Equal means every vertex of each lies within `tolerance` of the other's
/// boundary, so two tessellations of one circle still match.
fn drop_duplicate_rings(flat: Vec<LayeredPolygon>, tolerance: f64, report: &mut ImportReport) -> Vec<LayeredPolygon> {
    let near = |p: &[Point], q: &[Point]| {
        p.iter().all(|&v| (0..q.len()).any(|i| distance_to_segment(v, q[i], q[(i + 1) % q.len()]) <= tolerance))
    };
    let mut kept: Vec<(LayeredPolygon, crate::polygon::Bounds)> = Vec::with_capacity(flat.len());
    for poly in flat {
        let Some(b) = crate::polygon::get_polygon_bounds(&poly.points) else {
            kept.push((poly, crate::polygon::Bounds { x: 0.0, y: 0.0, width: 0.0, height: 0.0 }));
            continue;
        };
        let same_box = |k: &crate::polygon::Bounds| {
            (k.x - b.x).abs() <= tolerance && (k.y - b.y).abs() <= tolerance && (k.width - b.width).abs() <= tolerance && (k.height - b.height).abs() <= tolerance
        };
        if kept.iter().any(|(k, kb)| same_box(kb) && near(&poly.points, &k.points) && near(&k.points, &poly.points)) {
            report.duplicates += 1;
        } else {
            kept.push((poly, b));
        }
    }
    kept.into_iter().map(|(p, _)| p).collect()
}

/// Beyond this many millimetres from the origin, a drawing is moved back to
/// it. Survey/site drawings sit millions of mm out; f64 keeps up with that,
/// but rotating a shape about the origin out there (orientation
/// normalisation, the nest's own rotations) does not.
const FAR_FROM_ORIGIN: f64 = 1e6;

/// Moves the whole drawing, together, so its lower-left corner is at the
/// origin - only when it is `FAR_FROM_ORIGIN`. Relative positions are kept,
/// and a whole-millimetre shift keeps the subtraction exact.
fn recentre_if_far(tree: Vec<LayeredPolygon>) -> Vec<LayeredPolygon> {
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    for p in tree.iter().flat_map(|r| r.points.iter()) {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
    }
    if !min_x.is_finite() || min_x.abs().max(min_y.abs()) <= FAR_FROM_ORIGIN {
        return tree;
    }
    let (dx, dy) = (-min_x.round(), -min_y.round());
    tree.iter().map(|r| shift_layered_polygon(r, dx, dy)).collect()
}

/// The whole DXF import: blocks expanded, hidden geometry left out, units
/// converted to millimetres (when `read_units`), profiles found and chained,
/// duplicates dropped, holes nested, texts attached - plus a report of
/// everything that was left out or changed on the way.
pub fn import_drawing(drawing: &Drawing, curve_tolerance: f64, read_units: bool) -> (Vec<LayeredPolygon>, ImportReport) {
    let mut report = ImportReport::default();
    let mut root = Affine::IDENTITY;
    if let Some((k, symbol)) = read_units.then(|| mm_per_unit(drawing.header.default_drawing_units)).flatten() {
        root = Affine::scale(k);
        report.converted_from = Some(symbol);
    }
    // `expand` first: a block reference carries only a block *name*, and
    // block bodies aren't in `drawing.entities()` at all, so anything drawn
    // inside a block is invisible to every pass below until it's been
    // expanded into real model-space geometry.
    let entities = expand(drawing, curve_tolerance, root, &mut report);
    let refs: Vec<&Entity> = entities.iter().collect();
    let flat = profiles(&refs, curve_tolerance, &mut report);
    let flat = drop_duplicate_rings(flat, 2.0 * curve_tolerance, &mut report);
    let texts = entities_to_texts(entities.iter());
    let mut tree = build_polygon_tree(flat);
    attach_texts(&mut tree, texts);
    (recentre_if_far(tree), report)
}

/// A 2x3 affine transform, just enough for `INSERT` expansion.
/// Deliberately local and minimal rather than a general matrix type in
/// `geometry` - the plan dropped the Electron app's `matrix.ts` outright, and
/// two call sites don't justify bringing it back. (`svg_import` has its own
/// private equivalent for the same reason.)
#[derive(Clone, Copy, Debug)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Affine {
    const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
    /// An entity's object coordinate system when its extrusion is `(0,0,-1)`:
    /// DXF's arbitrary-axis rule gives OCS x = world -x, OCS y = world y. A
    /// part saved from the back (SolidWorks/Fusion flat patterns) is this.
    const MIRROR_X: Affine = Affine { a: -1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn scale(k: f64) -> Affine {
        Affine { a: k, d: k, ..Affine::IDENTITY }
    }

    /// Negative when the transform mirrors: arcs then sweep the other way and
    /// every bulge changes sign.
    fn det(self) -> f64 {
        self.a * self.d - self.b * self.c
    }

    /// The most this transform stretches any length - what a tolerance in
    /// output units has to be divided by to hold in input units.
    fn max_scale(self) -> f64 {
        self.a.hypot(self.b).max(self.c.hypot(self.d))
    }

    /// Where a direction at `degrees` points after the linear part of `self`.
    /// Covers rotation and mirroring alike, which a summed rotation angle
    /// cannot: a mirror reflects an angle, it does not add to it.
    fn angle_deg(self, degrees: f64) -> f64 {
        let (s, c) = degrees.to_radians().sin_cos();
        (self.b * c + self.d * s).atan2(self.a * c + self.c * s).to_degrees()
    }

    /// `self` applied after `inner` - i.e. `self * inner`.
    fn then(self, inner: Affine) -> Affine {
        Affine {
            a: self.a * inner.a + self.c * inner.b,
            b: self.b * inner.a + self.d * inner.b,
            c: self.a * inner.c + self.c * inner.d,
            d: self.b * inner.c + self.d * inner.d,
            e: self.a * inner.e + self.c * inner.f + self.e,
            f: self.b * inner.e + self.d * inner.f + self.f,
        }
    }

    fn apply(self, p: DxfPoint) -> DxfPoint {
        DxfPoint::new(self.a * p.x + self.c * p.y + self.e, self.b * p.x + self.d * p.y + self.f, p.z)
    }

    /// The scale this transform applies to a radius. A non-uniform INSERT
    /// scale would turn a circle into an ellipse, which no `Circle`/`Arc`
    /// entity can represent - see `transform_entity` for how that case is
    /// handled instead of silently picking one axis.
    fn uniform_scale(self) -> Option<f64> {
        let sx = self.a.hypot(self.b);
        let sy = self.c.hypot(self.d);
        // Equal column lengths are not enough: a rotate-stretch-rotate chain
        // of nested INSERTs can shear while keeping them equal, and a sheared
        // circle is an ellipse all the same.
        let orthogonal = (self.a * self.c + self.b * self.d).abs() < 1e-9 * sx * sy;
        if (sx - sy).abs() < 1e-9 && orthogonal {
            Some(sx)
        } else {
            None
        }
    }
}

/// How deep nested `INSERT`s are followed before giving up. Blocks
/// referencing each other (directly or in a cycle) is malformed but does
/// occur in the wild, and without a cap it is an infinite loop, not an error.
const MAX_INSERT_DEPTH: usize = 8;

/// Applies `xf` to one entity's geometry, returning the transformed copy.
/// Only the entity kinds this module actually consumes are transformed;
/// anything else is passed through untouched so it gets dropped downstream
/// exactly as it would have been anyway.
///
/// `ELLIPSE` and `SPLINE` leave as LWPOLYLINEs: they are tessellated here, in
/// their own units, and the points transformed. That is exact for any affine
/// `xf` (mirror, shear, unit scale) where transforming the curve's own
/// parameters is not, and it means nothing downstream needs an arm for them.
fn transform_entity(entity: &Entity, xf: Affine, curve_tolerance: f64) -> Entity {
    let mut out = entity.clone();
    let flip = xf.det() < 0.0;
    // A curve tessellated *before* `xf` stretches with it, so its budget has
    // to shrink by the same factor to still hold in output units.
    let local_tol = curve_tolerance / xf.max_scale().max(1e-12);

    out.specific = match &entity.specific {
        EntityType::Line(line) => {
            let mut l = line.clone();
            l.p1 = xf.apply(line.p1.clone());
            l.p2 = xf.apply(line.p2.clone());
            EntityType::Line(l)
        }
        // A bulge is signed by turning direction, which a mirror reverses.
        EntityType::LwPolyline(poly) => {
            let mut p = poly.clone();
            for v in &mut p.vertices {
                let t = xf.apply(DxfPoint::new(v.x, v.y, 0.0));
                v.x = t.x;
                v.y = t.y;
                if flip {
                    v.bulge = -v.bulge;
                }
            }
            EntityType::LwPolyline(p)
        }
        EntityType::Polyline(poly) => {
            let mut p = poly.clone();
            for v in p.vertices_mut() {
                v.location = xf.apply(v.location.clone());
                if flip {
                    v.bulge = -v.bulge;
                }
            }
            EntityType::Polyline(p)
        }
        EntityType::Circle(circle) => match xf.uniform_scale() {
            Some(scale) => {
                let mut c = circle.clone();
                c.center = xf.apply(circle.center.clone());
                c.radius = circle.radius * scale;
                EntityType::Circle(c)
            }
            // Non-uniform scale turns the circle into an ellipse. Rather than
            // emit a wrong circle, tessellate it into an LWPOLYLINE and
            // transform the points - the shape stays right, it just loses its
            // `is_circle` fast-path metadata.
            None => tessellated_as_polyline(&tessellate_circle(circle.center.x, circle.center.y, circle.radius, local_tol), xf, true),
        },
        EntityType::Arc(arc) => match xf.uniform_scale() {
            Some(scale) => {
                let mut a = arc.clone();
                a.center = xf.apply(arc.center.clone());
                a.radius = arc.radius * scale;
                // An arc always sweeps counter-clockwise from start to end. A
                // mirror turns that sweep clockwise, so the reflected *end* is
                // where the counter-clockwise sweep now begins.
                let (s, e) = (xf.angle_deg(arc.start_angle), xf.angle_deg(arc.end_angle));
                (a.start_angle, a.end_angle) = if flip { (e, s) } else { (s, e) };
                EntityType::Arc(a)
            }
            None => {
                let pts = if arc_is_full_circle(arc) {
                    tessellate_circle(arc.center.x, arc.center.y, arc.radius, local_tol)
                } else {
                    arc_to_points(arc, local_tol)
                };
                tessellated_as_polyline(&pts, xf, arc_is_full_circle(arc))
            }
        },
        EntityType::Ellipse(ellipse) => {
            let (pts, full) = tessellate_ellipse(ellipse, local_tol);
            if pts.len() < 2 {
                return out;
            }
            tessellated_as_polyline(&pts, xf, full)
        }
        EntityType::Spline(spline) => {
            let mut pts = tessellate_spline(spline, local_tol);
            let closed = spline_is_closed(spline, &pts);
            if closed && matches!((pts.first(), pts.last()), (Some(a), Some(b)) if pts.len() > 1 && a.within_distance(*b, 1e-6)) {
                pts.pop();
            }
            if pts.len() < 2 {
                return out;
            }
            tessellated_as_polyline(&pts, xf, closed)
        }
        EntityType::Text(text) => {
            let mut t = text.clone();
            t.location = xf.apply(text.location.clone());
            t.rotation = xf.angle_deg(text.rotation);
            t.text_height *= xf.uniform_scale().unwrap_or(1.0);
            EntityType::Text(t)
        }
        EntityType::MText(text) => {
            let mut t = text.clone();
            t.insertion_point = xf.apply(text.insertion_point.clone());
            t.rotation_angle = xf.angle_deg(text.rotation_angle.to_degrees()).to_radians();
            t.initial_text_height *= xf.uniform_scale().unwrap_or(1.0);
            EntityType::MText(t)
        }
        other => other.clone(),
    };
    out
}

/// Wraps already-tessellated points as an LWPOLYLINE with `xf` applied - the
/// escape hatch for curves a non-uniform INSERT scale can't keep as curves.
fn tessellated_as_polyline(points: &[Point], xf: Affine, closed: bool) -> EntityType {
    let mut poly = dxf::entities::LwPolyline {
        vertices: points
            .iter()
            .map(|p| {
                let t = xf.apply(DxfPoint::new(p.x, p.y, 0.0));
                dxf::LwPolylineVertex { x: t.x, y: t.y, bulge: 0.0, ..Default::default() }
            })
            .collect(),
        ..Default::default()
    };
    poly.set_is_closed(closed);
    EntityType::LwPolyline(poly)
}

/// Whether an entity's own coordinates are mirrored (`Some(true)`), already
/// world XY (`Some(false)`), or drawn in a tilted plane (`None`).
///
/// CIRCLE, ARC, (LW)POLYLINE, TEXT and INSERT store their geometry in an
/// object coordinate system set by their extrusion vector; LINE, SPLINE and
/// ELLIPSE are always in world coordinates. Only `(0,0,+-1)` lies in the XY
/// plane - anything else is a 3D drawing, and flattening it onto XY would
/// invent a shape the drawing does not contain.
fn ocs_mirrored(entity: &EntityType) -> Option<bool> {
    let n = match entity {
        EntityType::Circle(c) => &c.normal,
        EntityType::Arc(a) => &a.normal,
        EntityType::LwPolyline(p) => &p.extrusion_direction,
        EntityType::Polyline(p) => &p.normal,
        EntityType::Text(t) => &t.normal,
        EntityType::Insert(i) => &i.extrusion_direction,
        // World coordinates, but its parameter runs around its normal, so a
        // tilted one is still not a planar profile. A -Z one is handled by
        // `tessellate_ellipse`.
        EntityType::Ellipse(e) => &e.normal,
        _ => return Some(false),
    };
    let len = (n.x * n.x + n.y * n.y + n.z * n.z).sqrt();
    if len < 1e-12 {
        return Some(false); // no extrusion written: the default, +Z
    }
    if n.x.abs() > 1e-6 * len || n.y.abs() > 1e-6 * len {
        return None;
    }
    Some(n.z < 0.0 && !matches!(entity, EntityType::Ellipse(_)))
}

/// Expands every `INSERT` in a drawing's model space into the block's own
/// entities, transformed into place. Model-space entities that aren't
/// `INSERT`s pass through unchanged.
///
/// This needs the whole `Drawing`, not an entity iterator, because block
/// bodies live in `drawing.blocks()` and are **not** part of
/// `drawing.entities()` - an INSERT on its own carries only a block *name*.
///
/// Handles MINSERT (the `column_count` x `row_count` array form) by emitting
/// one transformed copy per cell, and nested INSERTs by recursing, capped at
/// `MAX_INSERT_DEPTH`. Also where everything that never reaches a cutter is
/// left out - see `Expander::visit`.
pub fn expand_inserts(drawing: &Drawing, curve_tolerance: f64) -> Vec<Entity> {
    expand(drawing, curve_tolerance, Affine::IDENTITY, &mut ImportReport::default())
}

fn expand(drawing: &Drawing, curve_tolerance: f64, root: Affine, report: &mut ImportReport) -> Vec<Entity> {
    let off = drawing.layers().filter(|l| !l.is_layer_on).map(|l| l.name.trim().to_ascii_uppercase()).collect();
    let mut expander = Expander { drawing, curve_tolerance, off, out: Vec::new(), report };
    for entity in drawing.entities() {
        expander.visit(entity, root, None, 0);
    }
    expander.out
}

struct Expander<'a> {
    drawing: &'a Drawing,
    curve_tolerance: f64,
    /// Layers switched off, upper-cased - DXF layer names are case-insensitive.
    off: Vec<String>,
    out: Vec<Entity>,
    report: &'a mut ImportReport,
}

impl Expander<'_> {
    fn visit(&mut self, entity: &Entity, xf: Affine, insert_layer: Option<&str>, depth: usize) {
        // DXF's layer-0 inheritance rule: geometry drawn on layer "0" inside a
        // block takes the layer of the INSERT that placed it. Anything drawn
        // on a named layer keeps that layer. Getting this wrong silently moves
        // a block's cut lines onto the wrong operation. Trimmed, because a
        // stray trailing space is never part of what the user meant.
        let own = entity.common.layer.trim();
        let layer = match insert_layer {
            Some(parent) if own == "0" => parent,
            _ => own,
        }
        .to_string();

        // Never reaches the cutter, so never a part: the title block and
        // viewports of paper space, hidden entities, layers switched off, and
        // DEFPOINTS (AutoCAD's never-plotted construction layer). A paper
        // space frame left in swallows every real part as one of its holes.
        let upper = layer.to_ascii_uppercase();
        if (depth == 0 && entity.common.is_in_paper_space) || !entity.common.is_visible || upper == "DEFPOINTS" || self.off.contains(&upper) {
            self.report.hidden += 1;
            return;
        }
        let Some(mirrored) = ocs_mirrored(&entity.specific) else {
            self.report.tilted += 1;
            return;
        };
        // The entity's own coordinates are in its OCS; take them to world
        // first, then through whatever placed it.
        let xf = if mirrored { xf.then(Affine::MIRROR_X) } else { xf };

        let EntityType::Insert(insert) = &entity.specific else {
            // Plain geometry. At depth 0 with the identity transform this is a
            // clone-only no-op, which is what keeps a drawing with no blocks in
            // it behaving exactly as it did before this pass existed.
            let mut out = transform_entity(entity, xf, self.curve_tolerance);
            out.common.layer = layer;
            self.out.push(out);
            return;
        };

        if depth >= MAX_INSERT_DEPTH {
            return; // cyclic or absurdly nested blocks - drop rather than hang
        }
        let drawing = self.drawing;
        let Some(block) = drawing.blocks().find(|b| b.name == insert.name) else {
            return; // dangling block reference: nothing to draw
        };

        let (sx, sy) = (insert.x_scale_factor, insert.y_scale_factor);
        let (sin, cos) = insert.rotation.to_radians().sin_cos();
        // Column/row spacing is measured in the INSERT's own rotated frame, same
        // as AutoCAD's MINSERT.
        for col in 0..insert.column_count.max(1) {
            for row in 0..insert.row_count.max(1) {
                let ox = insert.column_spacing * col as f64;
                let oy = insert.row_spacing * row as f64;
                // base_point removal, then scale, then rotate, then place.
                let local = Affine {
                    a: cos * sx,
                    b: sin * sx,
                    c: -sin * sy,
                    d: cos * sy,
                    e: insert.location.x + cos * ox - sin * oy - (cos * sx * block.base_point.x - sin * sy * block.base_point.y),
                    f: insert.location.y + sin * ox + cos * oy - (sin * sx * block.base_point.x + cos * sy * block.base_point.y),
                };
                let combined = xf.then(local);
                for inner in &block.entities {
                    self.visit(inner, combined, Some(&layer), depth + 1);
                }
            }
        }
    }
}

/// Converts every closed-profile-capable entity in `entities` into a flat
/// list of `LayeredPolygon`s (no parent/hole nesting yet - see
/// `build_polygon_tree`).
pub fn entities_to_polygons<'a>(
    entities: impl Iterator<Item = &'a Entity>,
    curve_tolerance: f64,
) -> Vec<LayeredPolygon> {
    entities
        .filter_map(|e| entity_to_polygon(e, curve_tolerance))
        .collect()
}

/// Converts one `TEXT`/`MTEXT` entity into a `TextAnnotation`, if it is one.
///
/// **DXF rotation-unit quirk, load-bearing, easy to get backwards**: `TEXT`'s
/// group code 50 (`rotation`) is in **degrees**, but `MTEXT`'s group code 50
/// (`rotation_angle`) is in **radians** - same group code, different unit,
/// per the DXF reference. `TextAnnotation::rotation_deg` always normalizes to
/// degrees regardless of source entity, so every other function in this
/// module (`rotate_layered_polygon`, export) can treat rotation uniformly
/// without needing to know which entity type a given text came from.
fn entity_to_text(entity: &Entity) -> Option<TextAnnotation> {
    match &entity.specific {
        EntityType::Text(text) => Some(TextAnnotation {
            position: Point::new(text.location.x, text.location.y),
            rotation_deg: text.rotation,
            height: text.text_height,
            value: text.value.clone(),
            is_multiline: false,
        }),
        EntityType::MText(mtext) => Some(TextAnnotation {
            position: Point::new(mtext.insertion_point.x, mtext.insertion_point.y),
            rotation_deg: mtext.rotation_angle.to_degrees(),
            height: mtext.initial_text_height,
            value: mtext.text.clone(),
            is_multiline: true,
        }),
        _ => None,
    }
}

/// Extracts every `TEXT`/`MTEXT` entity in `entities` - the counterpart to
/// `entities_to_polygons` for the entity kinds that carry no closed profile
/// of their own. Attach the result to a built polygon tree via
/// `attach_texts`.
pub fn entities_to_texts<'a>(entities: impl Iterator<Item = &'a Entity>) -> Vec<TextAnnotation> {
    entities.filter_map(entity_to_text).collect()
}

/// True if every point of `candidate` lies inside-or-on `container`'s
/// boundary (containment test used to build the parent/hole tree).
///
/// **Whole-polygon, not just the first point** - real CAD-exported cutouts
/// routinely share a coincident vertex or a touching edge with their parent
/// (LibreCAD/Onshape snapping, tangent-arc drill holes, etc.). Testing only
/// `candidate`'s first point meant a hole whose *first* vertex happened to
/// land exactly on the parent's boundary got rejected as "not contained" and
/// was promoted to a standalone root/part - confirmed against a real 137-loop
/// fixture where exactly the loops touching their parent's boundary escaped
/// this way. `point_in_polygon` returns `None` for "on the boundary /
/// coincident vertex" (ambiguous, not "outside") - this treats that as
/// contained (touching but not crossing), only `Some(false)` (strictly
/// outside) disqualifies a candidate.
fn contains(container: &[Point], candidate: &[Point]) -> bool {
    // `LayeredPolygon`'s fields are all `pub`, so a degenerate (empty-points)
    // entry is a valid `Vec<LayeredPolygon>` for a caller to hand the public
    // `build_polygon_tree` - an empty candidate trivially can't be "inside"
    // anything, no need to look at `container` at all.
    if candidate.is_empty() {
        return false;
    }
    let zero = Point::new(0.0, 0.0);
    candidate.iter().all(|&p| point_in_polygon(p, container, zero, None) != Some(false))
}

fn area_of(points: &[Point]) -> f64 {
    polygon_area(points).abs()
}

/// Finds the tightest (smallest-area) node in `nodes` (searched depth-first)
/// that contains `poly`, returning the path of child indices from `nodes`
/// down to it. `nodes` must already be free of any polygon smaller than
/// `poly` (see `build_polygon_tree`'s largest-to-smallest insertion order),
/// so "deepest match" is also "tightest match." Returns indices rather than
/// a reference so the caller can do a single mutable descent afterward -
/// recursing on `&mut` with a "try deeper, else use this node" fallback hits
/// a real borrow-checker limitation (the recursive call's lifetime pins the
/// whole subtree even on the path that doesn't use it).
fn find_container_path(nodes: &[LayeredPolygon], poly: &[Point]) -> Vec<usize> {
    match nodes.iter().position(|n| contains(&n.points, poly)) {
        Some(idx) => {
            let mut path = vec![idx];
            path.extend(find_container_path(&nodes[idx].children, poly));
            path
        }
        None => Vec::new(),
    }
}

fn get_mut_by_path<'a>(nodes: &'a mut [LayeredPolygon], path: &[usize]) -> &'a mut LayeredPolygon {
    let (&first, rest) = path.split_first().expect("path must be non-empty");
    let node = &mut nodes[first];
    if rest.is_empty() {
        node
    } else {
        get_mut_by_path(&mut node.children, rest)
    }
}

/// Builds the parent/hole tree for a flat set of closed profiles via
/// containment (mirrors `svgparser.js`'s parent/hole detection). Polygons
/// are nested arbitrarily deep - a hole containing a smaller "island" shape
/// becomes that island's parent, same as nested SVG paths.
pub fn build_polygon_tree(mut flat: Vec<LayeredPolygon>) -> Vec<LayeredPolygon> {
    // largest-area first, so every already-placed node is a valid (non-too-small) candidate parent
    flat.sort_by(|a, b| area_of(&b.points).total_cmp(&area_of(&a.points)));

    let mut roots: Vec<LayeredPolygon> = Vec::new();
    for poly in flat {
        let path = find_container_path(&roots, &poly.points);
        if path.is_empty() {
            roots.push(poly);
        } else {
            get_mut_by_path(&mut roots, &path).children.push(poly);
        }
    }
    roots
}

/// Attaches each text to whichever node in `roots` most tightly contains its
/// insertion point - reuses `find_container_path`'s exact containment/depth
/// logic (a single-point "candidate" is a degenerate case it already handles
/// correctly, since `contains` only ever reads the candidate's first point).
/// A text whose insertion point falls outside every profile is dropped - see
/// the module doc comment for why.
pub fn attach_texts(roots: &mut [LayeredPolygon], texts: Vec<TextAnnotation>) {
    for text in texts {
        let path = find_container_path(roots, std::slice::from_ref(&text.position));
        if !path.is_empty() {
            get_mut_by_path(roots, &path).texts.push(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dxf::entities::{Arc, Circle as DxfCircle, EntityCommon, LwPolyline};
    use dxf::{LwPolylineVertex, Point as DxfPoint};
    use crate::polygon::get_polygon_bounds;

    /// `Edge::reversed` is the one place a bulge has to be *rewritten* rather
    /// than carried: walking a segment the other way moves it onto the vertex
    /// the segment now leaves and flips its sign. Get either half wrong and
    /// the chained ring still exports a valid DXF, just bulging the wrong way
    /// or on the wrong corner - and `chained.dxf` happens never to walk an
    /// edge backwards, so nothing else here would notice.
    ///
    /// The check is that the sparse form still re-tessellates to the same
    /// curve the reversed points describe, which is exactly what export
    /// relies on.
    #[test]
    fn reversing_an_edge_keeps_its_arcs_pointing_the_same_way() {
        let arc = Arc { center: DxfPoint::new(0.0, 0.0, 0.0), radius: 10.0, start_angle: 0.0, end_angle: 90.0, ..Default::default() };
        let forward = entity_to_edge(&entity("CUT", EntityType::Arc(arc)), 0.05).expect("a partial arc is an edge");
        assert!(forward.real.iter().any(|v| v.bulge != 0.0), "the arc must survive as a bulge, or this proves nothing");

        let back = forward.reversed();
        assert_eq!(back.points, forward.points.iter().rev().copied().collect::<Vec<_>>());

        // Re-tessellating the reversed sparse form must land on the reversed
        // tessellation - same curve, same side, same order.
        let rebuilt = lwpolyline_to_points(&back.real, false, 0.05);
        assert_eq!(rebuilt.len(), back.points.len(), "reversed sparse form tessellates to a different number of points");
        for (a, b) in rebuilt.iter().zip(&back.points) {
            assert!(a.within_distance(*b, 1e-9), "reversed arc rebuilt at {a:?}, but the points say {b:?}");
        }
    }

    /// A small fillet must not be flattened by a tolerance sized for the
    /// whole drawing: the chord error stays within `MAX_RELATIVE_SAGITTA` of
    /// the arc's own radius, however loose `curve_tolerance` is.
    #[test]
    fn tessellation_error_stays_relative_to_the_arc_radius() {
        for radius in [0.5, 2.0, 3.0, 25.0, 500.0] {
            for tolerance in [0.05, 0.3, 5.0] {
                let n = segment_count(std::f64::consts::FRAC_PI_2, radius, tolerance);
                let step = std::f64::consts::FRAC_PI_2 / f64::from(n);
                let sagitta = radius * (1.0 - (step / 2.0).cos());
                assert!(
                    sagitta <= radius * MAX_RELATIVE_SAGITTA + 1e-9,
                    "r={radius} tol={tolerance}: {n} segments leave a {sagitta}mm error, over {}% of the radius",
                    MAX_RELATIVE_SAGITTA * 100.0
                );
            }
        }
    }

    fn entity(layer: &str, specific: EntityType) -> Entity {
        Entity {
            common: EntityCommon {
                layer: layer.to_string(),
                ..Default::default()
            },
            specific,
        }
    }

    #[test]
    fn circle_entity_tessellates_and_carries_is_circle_metadata() {
        let e = entity(
            "CUT",
            EntityType::Circle(DxfCircle {
                center: DxfPoint::new(5.0, 5.0, 0.0),
                radius: 3.0,
                ..Default::default()
            }),
        );

        let poly = entity_to_polygon(&e, 0.01).expect("circle should convert");
        assert_eq!(poly.layer, "CUT");
        let circle = poly.is_circle.expect("circle metadata expected");
        assert_eq!(circle, Circle { cx: 5.0, cy: 5.0, r: 3.0 });

        let area = polygon_area(&poly.points).abs();
        let expected = std::f64::consts::PI * 3.0 * 3.0;
        // an inscribed polygon under-approximates a circle's area by construction;
        // a tight curve_tolerance (0.01) should keep that error under 1%
        assert!((area - expected).abs() / expected < 0.01);
    }

    #[test]
    fn full_sweep_arc_is_treated_as_a_circle() {
        let e = entity(
            "0",
            EntityType::Arc(Arc {
                center: DxfPoint::new(0.0, 0.0, 0.0),
                radius: 2.0,
                start_angle: 0.0,
                end_angle: 360.0,
                ..Default::default()
            }),
        );

        let poly = entity_to_polygon(&e, 0.1).expect("full-sweep arc should convert");
        assert!(poly.is_circle.is_some());
    }

    #[test]
    fn partial_arc_is_not_a_closed_profile() {
        let e = entity(
            "0",
            EntityType::Arc(Arc {
                center: DxfPoint::new(0.0, 0.0, 0.0),
                radius: 2.0,
                start_angle: 0.0,
                end_angle: 90.0,
                ..Default::default()
            }),
        );
        assert!(entity_to_polygon(&e, 0.1).is_none());
    }

    #[test]
    fn open_lwpolyline_is_not_a_closed_profile() {
        let mut poly = LwPolyline {
            vertices: vec![
                LwPolylineVertex { x: 0.0, y: 0.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 10.0, y: 0.0, bulge: 0.0, ..Default::default() },
            ],
            ..Default::default()
        };
        poly.set_is_closed(false);
        let e = entity("0", EntityType::LwPolyline(poly));
        assert!(entity_to_polygon(&e, 0.1).is_none());
    }

    /// The real-world export quirk confirmed against
    /// github.com/christianp/aperiodic-monotile's `hat-monotile.dxf`: closed
    /// bit unset, but the first vertex's coordinates are manually repeated
    /// as the last. Must still convert, and the duplicate must not survive
    /// into the output (a triangle has 3 points, not 4).
    #[test]
    fn open_lwpolyline_that_repeats_its_first_point_is_still_closed() {
        let mut poly = LwPolyline {
            vertices: vec![
                LwPolylineVertex { x: 0.0, y: 0.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 10.0, y: 0.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 5.0, y: 10.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 0.0, y: 0.0, bulge: 0.0, ..Default::default() },
            ],
            ..Default::default()
        };
        poly.set_is_closed(false);
        let e = entity("0", EntityType::LwPolyline(poly));
        let converted = entity_to_polygon(&e, 0.1).expect("should convert despite the unset closed bit");
        assert_eq!(converted.points.len(), 3, "the duplicated closing point must be dropped");
    }

    #[test]
    fn closed_rectangular_lwpolyline_converts_with_no_bulge() {
        let mut poly = LwPolyline {
            vertices: vec![
                LwPolylineVertex { x: 0.0, y: 0.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 10.0, y: 0.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 10.0, y: 5.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 0.0, y: 5.0, bulge: 0.0, ..Default::default() },
            ],
            ..Default::default()
        };
        poly.set_is_closed(true);
        let e = entity("PROFILE", EntityType::LwPolyline(poly));

        let converted = entity_to_polygon(&e, 0.1).expect("closed rectangle should convert");
        assert_eq!(converted.layer, "PROFILE");
        assert_eq!(converted.points.len(), 4);
        assert!((polygon_area(&converted.points).abs() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn bulge_segment_tessellates_a_half_circle_with_correct_area_contribution() {
        // A closed "D" shape: straight line from (-1,0) to (1,0), then a bulge=1
        // (180 degree, i.e. semicircular) arc back from (1,0) to (-1,0) - bulge=1
        // means the included angle is 4*atan(1) = 180 degrees exactly.
        let mut poly = LwPolyline {
            vertices: vec![
                LwPolylineVertex { x: -1.0, y: 0.0, bulge: 0.0, ..Default::default() },
                LwPolylineVertex { x: 1.0, y: 0.0, bulge: 1.0, ..Default::default() },
            ],
            ..Default::default()
        };
        poly.set_is_closed(true);
        let e = entity("0", EntityType::LwPolyline(poly));

        let converted = entity_to_polygon(&e, 0.001).expect("D-shape should convert");
        let area = polygon_area(&converted.points).abs();
        // half-disk of radius 1: area = pi/2
        assert!((area - std::f64::consts::FRAC_PI_2).abs() < 0.01, "area was {area}");
    }

    /// Regression test for a sign bug in `tessellate_bulge`'s center
    /// calculation: a non-180-degree bulge (e.g. a quarter-circle rounded
    /// corner, very common on real cut profiles) was computed around the
    /// *wrong* center - the other circle of the same radius that also
    /// happens to pass through both endpoints, curving inward instead of
    /// outward. The bulge=1 (exact semicircle) test above didn't catch this
    /// because that case is sign-degenerate (sagitta == radius in
    /// magnitude, so the sign error multiplies by zero either way).
    #[test]
    fn quarter_circle_bulge_tessellates_around_the_correct_center() {
        // bulge = tan(90deg / 4) = tan(22.5deg): a CCW quarter-circle arc
        // from (1,0) to (0,1), which must be centered at the origin (not at
        // (1,1), the wrong center the sign bug produced).
        let bulge = (std::f64::consts::FRAC_PI_8).tan();
        let mut poly = LwPolyline {
            vertices: vec![
                LwPolylineVertex { x: 1.0, y: 0.0, bulge, ..Default::default() },
                LwPolylineVertex { x: 0.0, y: 1.0, bulge: 0.0, ..Default::default() },
            ],
            ..Default::default()
        };
        poly.set_is_closed(true);
        let e = entity("0", EntityType::LwPolyline(poly));

        let converted = entity_to_polygon(&e, 0.001).expect("quarter-circle profile should convert");
        for p in &converted.points {
            let dist_from_origin = (p.x * p.x + p.y * p.y).sqrt();
            assert!((dist_from_origin - 1.0).abs() < 0.01, "point {p:?} isn't on the unit circle (dist {dist_from_origin})");
        }
    }

    /// A `SPLINE` whose answer is known by construction: the standard
    /// four-arc cubic B-spline circle. Its area has to come out as pi r
    /// squared, which nothing about the evaluator could fake.
    #[test]
    fn a_spline_circle_encloses_the_area_a_circle_should() {
        const R: f64 = 100.0;
        // The standard control polygon for a circle as four cubic Bezier
        // quarter-arcs, with knot multiplicity 3 at each join and the first
        // point repeated to close - the same 13-point/17-knot structure
        // LibreCAD writes, which is what makes this a real check on the
        // evaluator rather than on a hand-rolled approximation. (Two
        // half-circle segments, the tempting shortcut, is a poor enough fit
        // to be 1.8% out on area on its own.)
        const K: f64 = 0.552_284_749_830_793_4; // 4/3 * (sqrt(2) - 1)
        let c = |x: f64, y: f64| dxf::Point::new(x * R, y * R, 0.0);
        let control = vec![
            c(1.0, 0.0), c(1.0, K), c(K, 1.0), c(0.0, 1.0),
            c(-K, 1.0), c(-1.0, K), c(-1.0, 0.0),
            c(-1.0, -K), c(-K, -1.0), c(0.0, -1.0),
            c(K, -1.0), c(1.0, -K), c(1.0, 0.0),
        ];
        let knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 3.0, 3.0, 3.0, 4.0, 4.0, 4.0, 4.0];
        let spline = dxf::entities::Spline { degree_of_curve: 3, control_points: control, knot_values: knots, ..Default::default() };

        let points = tessellate_spline(&spline, 0.01);
        assert!(points.len() > 20, "expected a real tessellation, got {}", points.len());
        let area = crate::polygon::polygon_area(&points).abs();
        let expected = std::f64::consts::PI * R * R;
        assert!(
            (area - expected).abs() / expected < 0.005,
            "a spline circle of radius {R} should enclose {expected:.0}, got {area:.0}"
        );
    }

    /// Degree 1 is a polyline in spline clothing, so the curve must pass
    /// exactly through every control point - the cheapest possible check that
    /// de Boor is indexing its knot spans correctly rather than merely
    /// producing something smooth.
    #[test]
    fn a_degree_one_spline_is_its_own_control_polygon() {
        let spline = dxf::entities::Spline {
            degree_of_curve: 1,
            control_points: vec![dxf::Point::new(0.0, 0.0, 0.0), dxf::Point::new(10.0, 0.0, 0.0), dxf::Point::new(10.0, 5.0, 0.0)],
            knot_values: vec![0.0, 0.0, 1.0, 2.0, 2.0],
            ..Default::default()
        };
        let points = tessellate_spline(&spline, 0.1);
        for corner in [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 5.0)] {
            assert!(points.iter().any(|p| p.within_distance(corner, 1e-6)), "control point {corner:?} missing from {points:?}");
        }
        for p in &points {
            let on_first = p.y.abs() < 1e-6 && (0.0..=10.0).contains(&p.x);
            let on_second = (p.x - 10.0).abs() < 1e-6 && (0.0..=5.0).contains(&p.y);
            assert!(on_first || on_second, "degree 1 must stay on the control polygon, got {p:?}");
        }
    }

    /// A knot vector that does not match the control points is not a spline
    /// this can evaluate. It must decline rather than panic or, worse, invent
    /// a shape - some exporter's malformed entity is not material.
    #[test]
    fn a_spline_with_an_impossible_knot_vector_is_declined_not_guessed_at() {
        let bad = dxf::entities::Spline {
            degree_of_curve: 3,
            control_points: vec![dxf::Point::new(0.0, 0.0, 0.0), dxf::Point::new(1.0, 1.0, 0.0)],
            knot_values: vec![0.0, 1.0],
            ..Default::default()
        };
        assert!(tessellate_spline(&bad, 0.1).is_empty());
        assert!(tessellate_spline(&dxf::entities::Spline::default(), 0.1).is_empty());
    }

    /// **The file this was written for.** `CURVY.dxf` is two closed cubic
    /// splines and nothing else - no polylines, no arcs - and before this the
    /// importer found no geometry in it at all. The small one sits inside the
    /// big one, so it has to come back as a hole rather than a second part.
    #[test]
    fn a_drawing_made_only_of_splines_imports_as_a_profile_with_its_hole() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/curvy.dxf");
        let drawing = dxf::Drawing::load_file(path).expect("fixture should parse");
        let tree = build_polygon_tree(entities_to_polygons(drawing.entities(), 0.02));

        assert_eq!(tree.len(), 1, "one outer profile, not two loose shapes");
        let shape = &tree[0];
        assert_eq!(shape.children.len(), 1, "the inner spline is a hole in the outer one");

        let bounds = crate::polygon::get_polygon_bounds(&shape.points).expect("has points");
        assert!((bounds.width - 477.7).abs() < 1.0, "width {:.2}", bounds.width);
        assert!((bounds.height - 327.0).abs() < 1.0, "height {:.2}", bounds.height);

        // The hole is a circle drawn as a spline: 99.33mm across encloses
        // 7750mm2, and a tessellation that is wrong in any interesting way
        // will not land on that.
        let hole = crate::polygon::polygon_area(&shape.children[0].points).abs();
        assert!((hole - 7750.0).abs() < 40.0, "the round hole should enclose ~7750mm2, got {hole:.0}");
        assert!(polygon_material_area(shape) < crate::polygon::polygon_area(&shape.points).abs(), "the hole must be subtracted from the material area");
    }

    /// `real_boundary` exists so a rounded-corner part can be written back
    /// out on export as a real arc instead of `points`' tessellated
    /// approximation - it must carry the exact original vertex/bulge list,
    /// independent of `curve_tolerance` (a loose tolerance still needs the
    /// real geometry retained for a caller that wants it).
    #[test]
    fn closed_lwpolyline_with_a_bulge_retains_its_real_boundary() {
        let bulge = (std::f64::consts::FRAC_PI_8).tan();
        let mut poly = LwPolyline {
            vertices: vec![
                LwPolylineVertex { x: 1.0, y: 0.0, bulge, ..Default::default() },
                LwPolylineVertex { x: 0.0, y: 1.0, bulge: 0.0, ..Default::default() },
            ],
            ..Default::default()
        };
        poly.set_is_closed(true);
        let e = entity("0", EntityType::LwPolyline(poly));

        let converted = entity_to_polygon(&e, 0.001).expect("quarter-circle profile should convert");
        let real_boundary = converted.real_boundary.expect("closed LWPOLYLINE should retain its real boundary");
        assert_eq!(real_boundary.len(), 2);
        assert_eq!(real_boundary[0].point, Point::new(1.0, 0.0));
        assert!((real_boundary[0].bulge - bulge).abs() < 1e-12);
        assert_eq!(real_boundary[1].point, Point::new(0.0, 1.0));
        assert_eq!(real_boundary[1].bulge, 0.0);
    }

    #[test]
    fn rotate_and_shift_move_real_boundary_points_but_leave_bulge_unchanged() {
        let bulge = 0.5;
        let mut poly = LwPolyline {
            vertices: vec![
                LwPolylineVertex { x: 1.0, y: 0.0, bulge, ..Default::default() },
                LwPolylineVertex { x: 0.0, y: 1.0, bulge: 0.0, ..Default::default() },
            ],
            ..Default::default()
        };
        poly.set_is_closed(true);
        let e = entity("0", EntityType::LwPolyline(poly));
        let converted = entity_to_polygon(&e, 0.1).expect("should convert");

        let rotated = rotate_layered_polygon(&converted, 90.0);
        let rb = rotated.real_boundary.expect("rotation must preserve real_boundary");
        assert!((rb[0].point.x - 0.0).abs() < 1e-9, "x was {}", rb[0].point.x);
        assert!((rb[0].point.y - 1.0).abs() < 1e-9, "y was {}", rb[0].point.y);
        assert_eq!(rb[0].bulge, bulge, "bulge is chord-relative, must be unchanged by rotation");

        let shifted = shift_layered_polygon(&converted, 10.0, 20.0);
        let sb = shifted.real_boundary.expect("shift must preserve real_boundary");
        assert!((sb[0].point.x - 11.0).abs() < 1e-9);
        assert!((sb[0].point.y - 20.0).abs() < 1e-9);
        assert_eq!(sb[0].bulge, bulge, "bulge is chord-relative, must be unchanged by translation");
    }

    #[test]
    fn build_polygon_tree_nests_a_hole_and_an_island_inside_it() {
        // Outer 20x20 square, a 10x10 hole square inside it, and a 2x2 island inside the hole.
        let outer = LayeredPolygon::new(
            vec![
                Point::new(0.0, 0.0),
                Point::new(20.0, 0.0),
                Point::new(20.0, 20.0),
                Point::new(0.0, 20.0),
            ],
            "CUT".into(),
            None,
        );
        let hole = LayeredPolygon::new(
            vec![
                Point::new(5.0, 5.0),
                Point::new(15.0, 5.0),
                Point::new(15.0, 15.0),
                Point::new(5.0, 15.0),
            ],
            "DRILL".into(),
            None,
        );
        let island = LayeredPolygon::new(
            vec![
                Point::new(9.0, 9.0),
                Point::new(11.0, 9.0),
                Point::new(11.0, 11.0),
                Point::new(9.0, 11.0),
            ],
            "CUT".into(),
            None,
        );

        let tree = build_polygon_tree(vec![island, outer, hole]);

        assert_eq!(tree.len(), 1, "only the outer square should be a root");
        let root = &tree[0];
        assert_eq!(root.children.len(), 1, "hole should nest directly under the outer square");
        let nested_hole = &root.children[0];
        assert_eq!(nested_hole.layer, "DRILL");
        assert_eq!(nested_hole.children.len(), 1, "island should nest under the hole, not the outer square");
        assert_eq!(nested_hole.children[0].layer, "CUT");
    }

    fn square_layered(x: f64, y: f64, size: f64, layer: &str) -> LayeredPolygon {
        LayeredPolygon::new(
            vec![Point::new(x, y), Point::new(x + size, y), Point::new(x + size, y + size), Point::new(x, y + size)],
            layer.to_string(),
            None,
        )
    }

    #[test]
    fn text_entity_converts_with_degrees_rotation_unchanged() {
        let e = entity(
            "LABEL",
            EntityType::Text(dxf::entities::Text {
                location: DxfPoint::new(3.0, 4.0, 0.0),
                value: "PART-42".to_string(),
                rotation: 90.0,
                text_height: 2.5,
                ..Default::default()
            }),
        );

        let text = entity_to_text(&e).expect("TEXT should convert");
        assert_eq!(text.value, "PART-42");
        assert_eq!(text.position, Point::new(3.0, 4.0));
        assert_eq!(text.rotation_deg, 90.0, "TEXT's own rotation is already in degrees - no conversion should happen");
        assert_eq!(text.height, 2.5);
        assert!(!text.is_multiline);
    }

    #[test]
    fn mtext_entity_converts_radians_rotation_to_degrees() {
        // MTEXT's group code 50 is in RADIANS, unlike TEXT's - this is the
        // load-bearing quirk entity_to_text's doc comment calls out.
        let e = entity(
            "LABEL",
            EntityType::MText(dxf::entities::MText {
                insertion_point: DxfPoint::new(1.0, 2.0, 0.0),
                text: "HELLO".to_string(),
                rotation_angle: std::f64::consts::FRAC_PI_2, // 90 degrees, in radians
                initial_text_height: 5.0,
                ..Default::default()
            }),
        );

        let text = entity_to_text(&e).expect("MTEXT should convert");
        assert_eq!(text.value, "HELLO");
        assert!((text.rotation_deg - 90.0).abs() < 1e-9, "rotation_deg was {}", text.rotation_deg);
        assert!(text.is_multiline);
    }

    #[test]
    fn non_text_entity_does_not_convert() {
        let e = entity("0", EntityType::Circle(DxfCircle { center: DxfPoint::origin(), radius: 1.0, ..Default::default() }));
        assert!(entity_to_text(&e).is_none());
    }

    #[test]
    fn attach_texts_attaches_to_the_tightest_containing_shape() {
        // Outer 20x20 square with a 4x4 part inside it - a text sitting
        // inside the small part must attach there, not to the outer square,
        // even though both contain the text's position.
        let mut roots = vec![square_layered(0.0, 0.0, 20.0, "SHEET")];
        roots[0].children.push(square_layered(2.0, 2.0, 4.0, "CUT"));

        let text = TextAnnotation { position: Point::new(3.0, 3.0), rotation_deg: 0.0, height: 1.0, value: "X".into(), is_multiline: false };
        attach_texts(&mut roots, vec![text]);

        assert!(roots[0].texts.is_empty(), "text belongs to the inner part, not the outer sheet");
        assert_eq!(roots[0].children[0].texts.len(), 1, "text should attach to the smaller containing part");
        assert_eq!(roots[0].children[0].texts[0].value, "X");
    }

    #[test]
    fn attach_texts_drops_a_text_with_no_containing_shape() {
        let mut roots = vec![square_layered(0.0, 0.0, 10.0, "CUT")];
        let text = TextAnnotation { position: Point::new(500.0, 500.0), rotation_deg: 0.0, height: 1.0, value: "LOST".into(), is_multiline: false };

        attach_texts(&mut roots, vec![text]); // must not panic

        assert!(roots[0].texts.is_empty());
    }

    #[test]
    fn rotate_layered_polygon_rotates_the_attached_texts_position_and_angle() {
        let mut poly = square_layered(-1.0, -1.0, 2.0, "CUT"); // centered on origin
        poly.texts.push(TextAnnotation { position: Point::new(1.0, 0.0), rotation_deg: 0.0, height: 1.0, value: "T".into(), is_multiline: false });

        let rotated = rotate_layered_polygon(&poly, 90.0);

        let text = &rotated.texts[0];
        assert!(text.position.x.abs() < 1e-9, "x was {}", text.position.x);
        assert!((text.position.y - 1.0).abs() < 1e-9, "y was {}", text.position.y);
        assert!((text.rotation_deg - 90.0).abs() < 1e-9, "a part's own rotation should accumulate onto the text's rotation");
    }

    #[test]
    fn shift_layered_polygon_shifts_the_attached_texts_position_only() {
        let mut poly = square_layered(0.0, 0.0, 10.0, "CUT");
        poly.texts.push(TextAnnotation { position: Point::new(1.0, 1.0), rotation_deg: 45.0, height: 1.0, value: "T".into(), is_multiline: false });

        let shifted = shift_layered_polygon(&poly, 5.0, -2.0);

        let text = &shifted.texts[0];
        assert_eq!(text.position, Point::new(6.0, -1.0));
        assert_eq!(text.rotation_deg, 45.0, "shifting must not touch rotation");
    }

    /// The only non-obvious part of `mirror_layered_polygon`: a reversed
    /// bulge list must still describe the same physical arcs, mirrored. Both
    /// a wrong sign and a wrong index shift produce a plausible-looking
    /// polygon that bulges the wrong way on export, which no area/bounds
    /// check would catch.
    #[test]
    fn mirroring_preserves_arcs_and_winding() {
        let v = vec![
            RealVertex { point: Point::new(0.0, 0.0), bulge: 0.4 },
            RealVertex { point: Point::new(10.0, 3.0), bulge: -0.2 },
        ];
        let mut poly = LayeredPolygon::new(vec![Point::new(0.0, 0.0), Point::new(10.0, 3.0), Point::new(10.0, 0.0)], "0".into(), None);
        poly.real_boundary = Some(v.clone());
        let m = mirror_layered_polygon(&poly);

        // Winding survives (reflection alone would flip the sign).
        assert!((polygon_area(&poly.points) - polygon_area(&m.points)).abs() < 1e-9);

        // Every arc of the mirrored boundary is the mirror image of the
        // original arc it came from, traversed backwards.
        let mb = m.real_boundary.unwrap();
        for j in 0..mb.len() {
            let k = (j + 1) % mb.len();
            let got = tessellate_bulge(mb[j].point, mb[k].point, mb[j].bulge, 0.01);
            let src = mb.len() - 1 - j;
            let src_next = (src + 1) % v.len();
            let expected: Vec<Point> =
                tessellate_bulge(v[src_next].point, v[(src_next + 1) % v.len()].point, v[src_next].bulge, 0.01).iter().rev().map(|p| Point::new(-p.x, p.y)).collect();
            assert_eq!(got.len(), expected.len());
            for (a, b) in got.iter().zip(&expected) {
                assert!((a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9, "arc {j}: {a:?} != {b:?}");
            }
        }
    }

    // --- POLYLINE (the older entity) -----------------------------------

    fn polyline_entity(layer: &str, verts: &[(f64, f64, f64)], closed: bool) -> Entity {
        let mut poly = dxf::entities::Polyline::default();
        poly.set_is_closed(closed);
        poly.__vertices_and_handles = verts
            .iter()
            .map(|&(x, y, bulge)| {
                let v = dxf::entities::Vertex { location: DxfPoint::new(x, y, 0.0), bulge, ..Default::default() };
                (v, dxf::Handle::empty())
            })
            .collect();
        entity(layer, EntityType::Polyline(poly))
    }

    #[test]
    fn closed_polyline_converts_the_same_as_the_equivalent_lwpolyline() {
        let square = [(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, 0.0), (0.0, 10.0, 0.0)];
        let from_polyline = entity_to_polygon(&polyline_entity("CUT", &square, true), 0.1).expect("closed POLYLINE is a profile");

        let mut lw = LwPolyline {
            vertices: square.iter().map(|&(x, y, bulge)| LwPolylineVertex { x, y, bulge, ..Default::default() }).collect(),
            ..Default::default()
        };
        lw.set_is_closed(true);
        let from_lwpolyline = entity_to_polygon(&entity("CUT", EntityType::LwPolyline(lw)), 0.1).expect("closed LWPOLYLINE is a profile");

        assert_eq!(from_polyline.points, from_lwpolyline.points);
        assert_eq!(from_polyline.layer, "CUT");
        assert_eq!(from_polyline.real_boundary, from_lwpolyline.real_boundary);
    }

    #[test]
    fn polyline_bulge_survives_into_real_boundary_and_tessellation() {
        // Half-disc: straight edge back along the bottom, semicircular top.
        let verts = [(0.0, 0.0, 1.0), (10.0, 0.0, 0.0)];
        let poly = entity_to_polygon(&polyline_entity("0", &verts, true), 0.01).expect("closed POLYLINE is a profile");

        let boundary = poly.real_boundary.as_ref().expect("a POLYLINE keeps its bulge list for real-arc export");
        assert_eq!(boundary.len(), 2);
        assert_eq!(boundary[0].bulge, 1.0);

        // Area of a d=10 half disc, within tessellation error.
        let expected = std::f64::consts::PI * 25.0 / 2.0;
        assert!((polygon_area(&poly.points).abs() - expected).abs() < 0.5, "got {}", polygon_area(&poly.points).abs());
    }

    #[test]
    fn three_dimensional_polylines_are_rejected_rather_than_flattened() {
        let mut poly = dxf::entities::Polyline::default();
        poly.set_is_closed(true);
        poly.set_is_3d_polyline(true);
        poly.__vertices_and_handles = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]
            .iter()
            .map(|&(x, y)| {
                let v = dxf::entities::Vertex { location: DxfPoint::new(x, y, 5.0), ..Default::default() };
                (v, dxf::Handle::empty())
            })
            .collect();
        assert!(entity_to_polygon(&entity("0", EntityType::Polyline(poly)), 0.1).is_none());
    }

    // --- LINE / ARC chaining -------------------------------------------

    fn line(layer: &str, from: (f64, f64), to: (f64, f64)) -> Entity {
        entity(
            layer,
            EntityType::Line(dxf::entities::Line {
                p1: DxfPoint::new(from.0, from.1, 0.0),
                p2: DxfPoint::new(to.0, to.1, 0.0),
                ..Default::default()
            }),
        )
    }

    #[test]
    fn four_scrambled_lines_chain_into_one_square_ring() {
        // Deliberately out of order, and two of them drawn "backwards" - a
        // real drawing has no guaranteed entity order or edge direction.
        let entities = vec![
            line("CUT", (10.0, 10.0), (10.0, 0.0)), // right edge, reversed
            line("CUT", (0.0, 0.0), (10.0, 0.0)),   // bottom
            line("CUT", (0.0, 10.0), (0.0, 0.0)),   // left, reversed
            line("CUT", (10.0, 10.0), (0.0, 10.0)), // top
        ];
        let rings = entities_to_polygons_chained(entities.iter(), 0.1);
        assert_eq!(rings.len(), 1, "the four edges form exactly one ring");
        assert_eq!(rings[0].layer, "CUT");
        assert_eq!(rings[0].points.len(), 4, "a square ring has 4 vertices, with no repeated closing point");
        assert!((polygon_area(&rings[0].points).abs() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn lines_and_partial_arcs_chain_into_one_slot_profile() {
        // A 20x10 slot: two straight flanks plus a semicircular cap at each
        // end. Area = 10x20 rectangle + a d=10 circle.
        let arc = |layer: &str, cx: f64, start: f64, end: f64| {
            entity(
                layer,
                EntityType::Arc(Arc {
                    center: DxfPoint::new(cx, 0.0, 0.0),
                    radius: 5.0,
                    start_angle: start,
                    end_angle: end,
                    ..Default::default()
                }),
            )
        };
        // DXF arcs always sweep CCW from start to end, so the right-hand cap
        // is 270 -> 90 (through 0 degrees) and the left-hand one is 90 -> 270
        // (through 180). Swapping those would carve the caps *into* the slot.
        let entities = [line("CUT", (0.0, 5.0), (20.0, 5.0)),
            arc("CUT", 20.0, 270.0, 90.0),
            line("CUT", (20.0, -5.0), (0.0, -5.0)),
            arc("CUT", 0.0, 90.0, 270.0)];
        let rings = entities_to_polygons_chained(entities.iter(), 0.01);
        assert_eq!(rings.len(), 1);
        let expected = 20.0 * 10.0 + std::f64::consts::PI * 25.0;
        assert!((polygon_area(&rings[0].points).abs() - expected).abs() < 1.0, "got {}", polygon_area(&rings[0].points).abs());
    }

    #[test]
    fn endpoints_within_the_join_radius_chain_but_a_real_gap_does_not() {
        // The top edge stops `gap` short of the top-left corner.
        let nearly = |gap: f64| {
            vec![
                line("0", (0.0, 0.0), (10.0, 0.0)),
                line("0", (10.0, 0.0), (10.0, 10.0)),
                line("0", (10.0, 10.0), (gap, 10.0)),
                line("0", (0.0, 10.0), (0.0, 0.0)),
            ]
        };
        // Sloppy CAD endpoints well inside the tolerance still close.
        assert_eq!(entities_to_polygons_chained(nearly(0.05).iter(), 0.1).len(), 1);
        // So does a drafting slip under HEAL_RADIUS - reported, see
        // `small_gaps_are_healed_and_reported`.
        assert_eq!(entities_to_polygons_chained(nearly(0.5).iter(), 0.1).len(), 1);
        // A genuine gap does not - and the open chain is dropped, not
        // fabricated into a ring.
        assert!(entities_to_polygons_chained(nearly(5.0).iter(), 0.1).is_empty());
    }

    #[test]
    fn a_line_overshooting_a_corner_still_closes_the_square() {
        // The left edge runs 5 past the top-left corner: the square is closed
        // by what is drawn, and the overshoot is a dead end that is pruned.
        let entities = vec![
            line("0", (0.0, 0.0), (10.0, 0.0)),
            line("0", (10.0, 0.0), (10.0, 10.0)),
            line("0", (10.0, 10.0), (0.0, 10.0)),
            line("0", (0.0, 15.0), (0.0, 0.0)),
        ];
        let mut report = ImportReport::default();
        let refs: Vec<&Entity> = entities.iter().collect();
        let rings = profiles(&refs, 0.1, &mut report);
        assert_eq!(rings.len(), 1);
        assert!((polygon_area(&rings[0].points).abs() - 100.0).abs() < 1e-9);
        assert_eq!(report.open_edges, 1, "the 5mm overshoot");
    }

    #[test]
    fn small_gaps_are_healed_and_reported() {
        let entities = vec![
            line("0", (0.0, 0.0), (10.0, 0.0)),
            line("0", (10.0, 0.0), (10.0, 10.0)),
            line("0", (10.0, 10.0), (0.4, 10.0)),
            line("0", (0.0, 10.0), (0.0, 0.0)),
        ];
        let mut report = ImportReport::default();
        let refs: Vec<&Entity> = entities.iter().collect();
        assert_eq!(profiles(&refs, 0.1, &mut report).len(), 1);
        assert_eq!(report.healed_gaps, 1);
        assert!((report.widest_heal - 0.4).abs() < 1e-9);
        assert!(!report.is_clean());
    }

    #[test]
    fn chaining_never_joins_edges_across_layers() {
        // Two squares sharing every coordinate, drawn on different layers -
        // if chaining ignored layers, these eight edges would produce garbage
        // instead of two clean rings.
        let mut entities = Vec::new();
        for layer in ["CUT", "DRILL"] {
            entities.push(line(layer, (0.0, 0.0), (10.0, 0.0)));
            entities.push(line(layer, (10.0, 0.0), (10.0, 10.0)));
            entities.push(line(layer, (10.0, 10.0), (0.0, 10.0)));
            entities.push(line(layer, (0.0, 10.0), (0.0, 0.0)));
        }
        let rings = entities_to_polygons_chained(entities.iter(), 0.1);
        assert_eq!(rings.len(), 2);
        let mut layers: Vec<&str> = rings.iter().map(|r| r.layer.as_str()).collect();
        layers.sort_unstable();
        assert_eq!(layers, vec!["CUT", "DRILL"]);
        for ring in &rings {
            assert!((polygon_area(&ring.points).abs() - 100.0).abs() < 1e-9);
        }
    }

    #[test]
    fn a_lone_partial_arc_still_is_not_a_profile() {
        let arc = entity(
            "0",
            EntityType::Arc(Arc {
                center: DxfPoint::new(0.0, 0.0, 0.0),
                radius: 5.0,
                start_angle: 0.0,
                end_angle: 90.0,
                ..Default::default()
            }),
        );
        assert!(entity_to_polygon(&arc, 0.1).is_none(), "one quarter arc is not a closed shape on its own");
        let entities = [arc];
        assert!(entities_to_polygons_chained(entities.iter(), 0.1).is_empty(), "and chaining must not invent a chord to close it");
    }

    // --- INSERT / block expansion --------------------------------------

    fn square_block(drawing: &mut Drawing, name: &str, layer: &str, size: f64) {
        let mut block = dxf::Block { name: name.to_string(), ..Default::default() };
        let mut poly = LwPolyline {
            vertices: [(0.0, 0.0), (size, 0.0), (size, size), (0.0, size)]
                .iter()
                .map(|&(x, y)| LwPolylineVertex { x, y, ..Default::default() })
                .collect(),
            ..Default::default()
        };
        poly.set_is_closed(true);
        block.entities.push(entity(layer, EntityType::LwPolyline(poly)));
        drawing.add_block(block);
    }

    fn insert(name: &str, layer: &str, at: (f64, f64), rotation: f64, scale: f64) -> Entity {
        entity(
            layer,
            EntityType::Insert(dxf::entities::Insert {
                name: name.to_string(),
                location: DxfPoint::new(at.0, at.1, 0.0),
                rotation,
                x_scale_factor: scale,
                y_scale_factor: scale,
                z_scale_factor: scale,
                ..Default::default()
            }),
        )
    }

    #[test]
    fn inserts_expand_into_transformed_copies_of_their_block() {
        let mut drawing = Drawing::new();
        square_block(&mut drawing, "PART", "CUT", 10.0);
        drawing.add_entity(insert("PART", "CUT", (100.0, 0.0), 0.0, 1.0));
        drawing.add_entity(insert("PART", "CUT", (0.0, 50.0), 90.0, 2.0));

        let expanded = expand_inserts(&drawing, 0.1);
        let rings = entities_to_polygons_chained(expanded.iter(), 0.1);
        assert_eq!(rings.len(), 2, "each INSERT places one copy of the block");

        let mut areas: Vec<f64> = rings.iter().map(|r| polygon_area(&r.points).abs()).collect();
        areas.sort_by(f64::total_cmp);
        assert!((areas[0] - 100.0).abs() < 1e-6, "unscaled copy keeps its area");
        assert!((areas[1] - 400.0).abs() < 1e-6, "the 2x copy is 4x the area");

        // The unrotated copy really is where the INSERT put it.
        let placed = rings.iter().find(|r| (polygon_area(&r.points).abs() - 100.0).abs() < 1e-6).unwrap();
        let bounds = get_polygon_bounds(&placed.points).unwrap();
        assert!((bounds.x - 100.0).abs() < 1e-6, "got x {}", bounds.x);
    }

    #[test]
    fn block_geometry_on_layer_zero_inherits_the_inserts_layer() {
        let mut drawing = Drawing::new();
        square_block(&mut drawing, "ON_ZERO", "0", 10.0);
        square_block(&mut drawing, "ON_NAMED", "ETCH", 10.0);
        drawing.add_entity(insert("ON_ZERO", "CUT", (0.0, 0.0), 0.0, 1.0));
        drawing.add_entity(insert("ON_NAMED", "CUT", (100.0, 0.0), 0.0, 1.0));

        let expanded = expand_inserts(&drawing, 0.1);
        let layers: Vec<&str> = expanded.iter().map(|e| e.common.layer.as_str()).collect();
        assert!(layers.contains(&"CUT"), "layer-0 block geometry takes the INSERT's layer, got {layers:?}");
        assert!(layers.contains(&"ETCH"), "geometry on a named layer keeps it, got {layers:?}");
    }

    #[test]
    fn minsert_arrays_expand_to_one_copy_per_grid_cell() {
        let mut drawing = Drawing::new();
        square_block(&mut drawing, "PART", "CUT", 5.0);
        let mut ins = insert("PART", "CUT", (0.0, 0.0), 0.0, 1.0);
        if let EntityType::Insert(i) = &mut ins.specific {
            i.column_count = 2;
            i.row_count = 3;
            i.column_spacing = 20.0;
            i.row_spacing = 20.0;
        }
        drawing.add_entity(ins);

        let rings = entities_to_polygons_chained(expand_inserts(&drawing, 0.1).iter(), 0.1);
        assert_eq!(rings.len(), 6, "a 2x3 MINSERT is six copies");
        // Six distinct positions, not six copies stacked on each other.
        let mut corners: Vec<(i64, i64)> = rings
            .iter()
            .map(|r| {
                let b = get_polygon_bounds(&r.points).unwrap();
                (b.x.round() as i64, b.y.round() as i64)
            })
            .collect();
        corners.sort_unstable();
        corners.dedup();
        assert_eq!(corners.len(), 6);
    }

    #[test]
    fn a_self_referencing_block_terminates_instead_of_hanging() {
        let mut drawing = Drawing::new();
        let mut block = dxf::Block { name: "LOOP".to_string(), ..Default::default() };
        let mut poly = LwPolyline {
            vertices: [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)].iter().map(|&(x, y)| LwPolylineVertex { x, y, ..Default::default() }).collect(),
            ..Default::default()
        };
        poly.set_is_closed(true);
        block.entities.push(entity("0", EntityType::LwPolyline(poly)));
        block.entities.push(insert("LOOP", "0", (1.0, 1.0), 0.0, 1.0));
        drawing.add_block(block);
        drawing.add_entity(insert("LOOP", "CUT", (0.0, 0.0), 0.0, 1.0));

        // The real assertion is that this returns at all.
        let expanded = expand_inserts(&drawing, 0.1);
        assert!(expanded.len() <= MAX_INSERT_DEPTH, "recursion is capped, got {}", expanded.len());
    }
}
