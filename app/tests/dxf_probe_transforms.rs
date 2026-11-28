//! Probes: what a correct DXF importer returns for coordinate-frame and unit
//! cases (OCS-flipped entities, mirrored INSERTs, drawing units, far-offset
//! survey coordinates). Failures here are findings about the importer.
mod probe_common;
use probe_common::*;

use dxf::enums::Units;
use dxf::entities::*;
use dxf::enums::AcadVersion;
use dxf::{Drawing, Point as DxfPoint, Vector};

/// The dxf crate writes R12 by default, and R12 has no LWPOLYLINE, so every
/// rect/lwpoly probe would silently save an empty ENTITIES section. R2000 is the
/// first version that carries LWPOLYLINE.
fn new_drawing() -> Drawing {
    let mut d = Drawing::new();
    d.header.version = AcadVersion::R2000;
    d
}

fn z_up() -> Vector {
    Vector::new(0.0, 0.0, 1.0)
}

fn z_down() -> Vector {
    Vector::new(0.0, 0.0, -1.0)
}

fn circle(layer: &str, cx: f64, cy: f64, r: f64, normal: Vector) -> Entity {
    ent(
        layer,
        EntityType::Circle(Circle {
            center: DxfPoint::new(cx, cy, 0.0),
            radius: r,
            normal,
            ..Default::default()
        }),
    )
}

fn line(layer: &str, x1: f64, y1: f64, x2: f64, y2: f64) -> Entity {
    ent(
        layer,
        EntityType::Line(Line {
            p1: DxfPoint::new(x1, y1, 0.0),
            p2: DxfPoint::new(x2, y2, 0.0),
            ..Default::default()
        }),
    )
}

fn arc(layer: &str, cx: f64, cy: f64, r: f64, start: f64, end: f64, normal: Vector) -> Entity {
    ent(
        layer,
        EntityType::Arc(Arc {
            center: DxfPoint::new(cx, cy, 0.0),
            radius: r,
            start_angle: start,
            end_angle: end,
            normal,
            ..Default::default()
        }),
    )
}

/// Sets the extrusion (OCS normal) on a closed LWPOLYLINE built by `rect`/`lwpoly`.
fn with_extrusion(mut e: Entity, v: Vector) -> Entity {
    if let EntityType::LwPolyline(p) = &mut e.specific {
        p.extrusion_direction = v;
    }
    e
}

/// Runs the import and splits the summary out so assertions can quote it.
fn roots_of(name: &str, r: Result<Vec<PolygonDto>, String>) -> (String, Vec<PolygonDto>) {
    let s = summary(name, &r);
    let roots = r.unwrap_or_else(|e| panic!("{s}\nimport failed: {e}"));
    (s, roots)
}

/// Children as (area, bbox-centre), smallest area first.
fn kids(p: &PolygonDto) -> Vec<(f64, (f64, f64))> {
    let mut v: Vec<(f64, (f64, f64))> = p.children.iter().map(|c| (area(c), centre(c))).collect();
    v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    v
}

fn within(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

// 1. A circle whose OCS normal is -Z is mirrored in X. OCS (-20,10) is world (20,10).
#[test]
fn ocs_flipped_circle_is_a_hole() {
    let mut d = new_drawing();
    d.add_entity(rect("CUT", 0.0, 0.0, 100.0, 50.0));
    d.add_entity(circle("CUT", -20.0, 10.0, 5.0, z_down()));
    let (s, roots) = roots_of("ocs_flipped_circle", import_drawing(&d, "ocs_flipped_circle"));

    assert_eq!(roots.len(), 1, "{s}");
    assert_eq!(roots[0].children.len(), 1, "{s}");
    let (cx, cy) = centre(&roots[0].children[0]);
    assert!(within(cx, 20.0, 0.5) && within(cy, 10.0, 0.5), "hole centre should be (20,10), {s}");
}

// 2. A closed LWPOLYLINE in OCS with normal -Z lands at world x in [0,100].
#[test]
fn ocs_flipped_lwpolyline_lands_in_world() {
    let mut d = new_drawing();
    d.add_entity(with_extrusion(rect("CUT", -100.0, 0.0, 0.0, 50.0), z_down()));
    d.add_entity(circle("CUT", 20.0, 10.0, 5.0, z_up()));
    let (s, roots) = roots_of("ocs_flipped_lwpolyline", import_drawing(&d, "ocs_flipped_lwpolyline"));

    assert_eq!(roots.len(), 1, "{s}");
    let (x, _y, w, _h) = bbox(&roots[0]);
    assert!(within(x, 0.0, 0.5) && within(w, 100.0, 0.5), "root should span x 0..100 in world, {s}");
    assert_eq!(roots[0].children.len(), 1, "{s}");
}

// 3. A slot whose every entity is OCS-flipped (normal -Z). World slot: centres
//    (30,25) and (60,25), r=5, straight edges y=20 and y=30 for x in 30..60.
#[test]
fn ocs_flipped_arc_slot() {
    let mut d = new_drawing();
    d.add_entity(rect("CUT", 0.0, 0.0, 100.0, 50.0));
    // OCS: x negated. World angle t maps to 180-t, so the left arc's world
    // sweep 90..270 becomes OCS -90..90 (CCW), and the right arc's -90..90
    // becomes OCS 90..270. LINE endpoints are world coordinates whatever the
    // extrusion (DXF reference), so the two straight sides are not negated.
    d.add_entity(line("CUT", 30.0, 20.0, 60.0, 20.0));
    d.add_entity(line("CUT", 30.0, 30.0, 60.0, 30.0));
    d.add_entity(arc("CUT", -30.0, 25.0, 5.0, -90.0, 90.0, z_down()));
    d.add_entity(arc("CUT", -60.0, 25.0, 5.0, 90.0, 270.0, z_down()));
    let (s, roots) = roots_of("ocs_flipped_arc_slot", import_drawing(&d, "ocs_flipped_arc_slot"));

    assert_eq!(roots.len(), 1, "{s}");
    assert_eq!(roots[0].children.len(), 1, "{s}");
    let child = &roots[0].children[0];
    let expected_area = 30.0 * 10.0 + std::f64::consts::PI * 25.0;
    // 3.0: two r=5 arc ends tessellate ~2 mm^2 short at TOL, by design.
    assert!(within(area(child), expected_area, 3.0), "slot area should be ~{expected_area:.2}, {s}");
    let (cx, cy) = centre(child);
    assert!(within(cx, 45.0, 0.5) && within(cy, 25.0, 0.5), "slot centre should be (45,25), {s}");
}

// 4. An INSERT with x_scale -1 must produce the same geometry as the same
//    block drawn mirrored by hand about x=50.
#[test]
fn mirrored_insert_matches_model_space() {
    let mut block_drawing = new_drawing();
    block_drawing.add_block(dxf::Block {
        name: "B".to_string(),
        entities: vec![
            rect("0", 0.0, 0.0, 100.0, 50.0),
            circle("0", 20.0, 10.0, 4.0, z_up()),
            lwpoly("0", &[(70.0, 15.0, 0.0), (80.0, 15.0, 1.0), (80.0, 35.0, 0.0), (70.0, 35.0, 0.0)]),
        ],
        ..Default::default()
    });
    block_drawing.add_entity(ent(
        "CUT",
        EntityType::Insert(Insert {
            name: "B".to_string(),
            location: DxfPoint::new(100.0, 0.0, 0.0),
            x_scale_factor: -1.0,
            y_scale_factor: 1.0,
            z_scale_factor: 1.0,
            ..Default::default()
        }),
    ));

    let mut reference = new_drawing();
    reference.add_entity(rect("CUT", 0.0, 0.0, 100.0, 50.0));
    reference.add_entity(circle("CUT", 80.0, 10.0, 4.0, z_up()));
    reference.add_entity(lwpoly("CUT", &[(30.0, 15.0, 0.0), (20.0, 15.0, -1.0), (20.0, 35.0, 0.0), (30.0, 35.0, 0.0)]));

    let (s_ins, ins) = roots_of("mirrored_insert", import_drawing(&block_drawing, "mirrored_insert"));
    let (s_ref, rf) = roots_of("mirrored_reference", import_drawing(&reference, "mirrored_reference"));

    assert_eq!(ins.len(), 1, "insert drawing: {s_ins}");
    assert_eq!(rf.len(), 1, "reference drawing: {s_ref}");
    assert_eq!(ins[0].children.len(), 2, "insert drawing: {s_ins}");
    assert_eq!(rf[0].children.len(), 2, "reference drawing: {s_ref}");

    let a = kids(&ins[0]);
    let b = kids(&rf[0]);
    for (x, y) in a.iter().zip(b.iter()) {
        assert!(within(x.0, y.0, 0.5), "child area {:.2} vs reference {:.2}\n{s_ins}\n{s_ref}", x.0, y.0);
        assert!(
            within(x.1 .0, y.1 .0, 0.5) && within(x.1 .1, y.1 .1, 0.5),
            "child centre {:?} vs reference {:?}\n{s_ins}\n{s_ref}",
            x.1,
            y.1
        );
    }
}

// 5. Drawing units = inches: a 2in x 3in rectangle must come back as 50.8 x 76.2 mm.
#[test]
fn inch_file_is_scaled_to_mm() {
    let mut d = new_drawing();
    d.header.default_drawing_units = Units::Inches;
    d.add_entity(rect("CUT", 0.0, 0.0, 2.0, 3.0));
    let (s, roots) = roots_of("inch", import_drawing(&d, "inch"));

    assert_eq!(roots.len(), 1, "{s}");
    let (_x, _y, w, h) = bbox(&roots[0]);
    assert!(within(w, 50.8, 0.01) && within(h, 76.2, 0.01), "expected 50.8x76.2 mm, {s}");
}

// 6. Drawing units = metres: a 0.5m x 0.3m rectangle must come back as 500 x 300 mm.
#[test]
fn metre_file_is_scaled_to_mm() {
    let mut d = new_drawing();
    d.header.default_drawing_units = Units::Meters;
    d.add_entity(rect("CUT", 0.0, 0.0, 0.5, 0.3));
    let (s, roots) = roots_of("metre", import_drawing(&d, "metre"));

    assert_eq!(roots.len(), 1, "{s}");
    let (_x, _y, w, h) = bbox(&roots[0]);
    assert!(within(w, 500.0, 0.01) && within(h, 300.0, 0.01), "expected 500x300 mm, {s}");
}

// 7. Control: millimetre drawing units must pass through unchanged.
#[test]
fn mm_file_is_unchanged() {
    let mut d = new_drawing();
    d.header.default_drawing_units = Units::Millimeters;
    d.add_entity(rect("CUT", 0.0, 0.0, 2.0, 3.0));
    let (s, roots) = roots_of("mm", import_drawing(&d, "mm"));

    assert_eq!(roots.len(), 1, "{s}");
    let (_x, _y, w, h) = bbox(&roots[0]);
    assert!(within(w, 2.0, 0.01) && within(h, 3.0, 0.01), "expected 2x3 mm, {s}");
}

/// A 100x60 plate with a r=1 hole and a 2x0.5 slot, all placed at (x0,y0).
/// Shared by the two far-offset probes.
fn offset_plate_probe(name: &str, x0: f64, y0: f64) {
    let mut d = new_drawing();
    d.add_entity(rect("CUT", x0, y0, x0 + 100.0, y0 + 60.0));
    d.add_entity(circle("CUT", x0 + 20.0, y0 + 20.0, 1.0, z_up()));
    d.add_entity(rect("CUT", x0 + 50.0, y0 + 30.0, x0 + 52.0, y0 + 30.5));
    let (s, roots) = roots_of(name, import_drawing(&d, name));

    assert_eq!(roots.len(), 1, "{s}");
    assert_eq!(roots[0].children.len(), 2, "both small holes must survive, {s}");

    // Compared against the identical plate at the origin, not against pi:
    // tessellation at TOL makes the r=1 circle ~3.06 by design. What this
    // probe asks is whether the offset alone changes anything.
    let origin_name = format!("{name}_origin");
    let (s0, origin) = roots_of(&origin_name, {
        let mut d0 = new_drawing();
        d0.add_entity(rect("CUT", 0.0, 0.0, 100.0, 60.0));
        d0.add_entity(circle("CUT", 20.0, 20.0, 1.0, z_up()));
        d0.add_entity(rect("CUT", 50.0, 30.0, 52.0, 30.5));
        import_drawing(&d0, &origin_name)
    });
    let k = kids(&roots[0]);
    let k0 = kids(&origin[0]);
    for (got, want) in k.iter().zip(k0.iter()) {
        assert!(within(got.0, want.0, 1e-3), "hole area {:.6} vs {:.6} at the origin, {s} / {s0}", got.0, want.0);
    }
    assert!(within(area(&roots[0]), area(&origin[0]), 1e-3), "outer area drifted, {s} / {s0}");
}

// 8. Survey-style coordinates (a few million mm from the origin) must not
//    lose small holes to rounding.
#[test]
fn survey_coordinates_keep_small_holes() {
    offset_plate_probe("survey", 4_500_000.0, 6_800_000.0);
}

// 9. Same plate at 1e9 mm from the origin.
#[test]
fn far_far_coordinates() {
    offset_plate_probe("far", 1e9, 1e9);
}
