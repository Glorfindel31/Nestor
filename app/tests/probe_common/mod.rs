//! Shared helpers for the `dxf_probe_*` integration tests: build or hand-write
//! a DXF, push it through the real `commands::import_dxf` entry point, and
//! print a one-line summary so a failing probe says what actually came back.
//!
//! The probes assert what a *correct* importer returns. A failure is a
//! finding about the importer, not a broken test.
#![allow(dead_code)]

use dxf::entities::{Entity, EntityCommon, EntityType, LwPolyline};
use dxf::{Drawing, LwPolylineVertex};
use geometry::point::Point;
use geometry::polygon::{get_polygon_bounds, polygon_area};
pub use rustynesting::commands::import_dxf;
pub use rustynesting::dto::PolygonDto;

/// The app's own default (`dto::default_curve_tolerance`). The chainer's
/// endpoint-join radius is this same value.
pub const TOL: f64 = 0.1;

/// `target/dxf_probes/` - every probe leaves its input file here so it can be
/// opened in CAD or fed to the `nest` CLI afterwards.
pub fn probe_dir() -> std::path::PathBuf {
    let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/dxf_probes");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `Drawing::new()` defaults to R12, which has no LWPOLYLINE/ELLIPSE/SPLINE -
/// the crate silently drops them on save and the probe imports an empty file.
pub fn new_drawing() -> Drawing {
    let mut d = Drawing::new();
    d.header.version = dxf::enums::AcadVersion::R2018;
    d
}

pub fn import_drawing(d: &Drawing, name: &str) -> Result<Vec<PolygonDto>, String> {
    let p = probe_dir().join(format!("{name}.dxf"));
    d.save_file(&p).map_err(|e| format!("dxf crate could not SAVE the probe: {e}"))?;
    let r = import_dxf(p.to_str().unwrap(), TOL);
    println!("{}", summary(name, &r));
    r
}

pub fn import_drawing_binary(d: &Drawing, name: &str) -> Result<Vec<PolygonDto>, String> {
    let p = probe_dir().join(format!("{name}.dxf"));
    d.save_file_binary(&p).map_err(|e| format!("dxf crate could not SAVE the probe: {e}"))?;
    let r = import_dxf(p.to_str().unwrap(), TOL);
    println!("{}", summary(name, &r));
    r
}

/// For hand-written files: raw bytes, so encodings and odd layouts survive.
pub fn import_bytes(bytes: &[u8], name: &str) -> Result<Vec<PolygonDto>, String> {
    let p = probe_dir().join(format!("{name}.dxf"));
    std::fs::write(&p, bytes).unwrap();
    let r = import_dxf(p.to_str().unwrap(), TOL);
    println!("{}", summary(name, &r));
    r
}

pub fn pts(p: &PolygonDto) -> Vec<Point> {
    p.points.iter().map(|q| Point::new(q.x, q.y)).collect()
}

pub fn area(p: &PolygonDto) -> f64 {
    polygon_area(&pts(p)).abs()
}

/// (x, y, width, height)
pub fn bbox(p: &PolygonDto) -> (f64, f64, f64, f64) {
    let b = get_polygon_bounds(&pts(p)).expect("a polygon with >= 3 points");
    (b.x, b.y, b.width, b.height)
}

/// Bounding-box centre - good enough to locate a hole.
pub fn centre(p: &PolygonDto) -> (f64, f64) {
    let (x, y, w, h) = bbox(p);
    (x + w / 2.0, y + h / 2.0)
}

pub fn summary(name: &str, r: &Result<Vec<PolygonDto>, String>) -> String {
    match r {
        Err(e) => format!("PROBE {name}: ERR {e}"),
        Ok(roots) => {
            let parts: Vec<String> = roots
                .iter()
                .map(|p| {
                    let (x, y, w, h) = bbox(p);
                    let kids: Vec<String> = p
                        .children
                        .iter()
                        .map(|c| {
                            let (cx, cy) = centre(c);
                            format!("{}:{:.2}@({:.2},{:.2})", c.layer, area(c), cx, cy)
                        })
                        .collect();
                    format!("[{} area={:.2} bbox=({:.2},{:.2} {:.2}x{:.2}) holes={:?}]", p.layer, area(p), x, y, w, h, kids)
                })
                .collect();
            format!("PROBE {name}: roots={} {}", roots.len(), parts.join(" "))
        }
    }
}

pub fn ent(layer: &str, specific: EntityType) -> Entity {
    Entity { common: EntityCommon { layer: layer.to_string(), ..Default::default() }, specific }
}

/// Closed LWPOLYLINE through `(x, y, bulge)` vertices.
pub fn lwpoly(layer: &str, verts: &[(f64, f64, f64)]) -> Entity {
    let mut poly = LwPolyline {
        vertices: verts.iter().map(|&(x, y, bulge)| LwPolylineVertex { x, y, bulge, ..Default::default() }).collect(),
        ..Default::default()
    };
    poly.set_is_closed(true);
    ent(layer, EntityType::LwPolyline(poly))
}

/// Closed axis-aligned rectangle, as one LWPOLYLINE.
pub fn rect(layer: &str, x0: f64, y0: f64, x1: f64, y1: f64) -> Entity {
    lwpoly(layer, &[(x0, y0, 0.0), (x1, y0, 0.0), (x1, y1, 0.0), (x0, y1, 0.0)])
}
