//! Probes: what a correct DXF importer returns for paper space, text encodings,
//! DXF versions and hand-written or odd files. A failing probe is a finding
//! about the importer, not a broken test. Assertions are never weakened.
mod probe_common;
use probe_common::*;

use dxf::entities::*;
use dxf::enums::AcadVersion;
use dxf::tables::Layer;
use dxf::{Drawing, Point as DxfPoint};

/// 5000 - pi*25 (circle) - (200 + pi*25) (slot: 20x10 rect + two half-discs).
const PART_P_AREA: f64 = 4800.0 - 50.0 * std::f64::consts::PI;

/// Standard part P: 100x50 rect, circle r=5 at (20,25), bulged slot at x 60..80.
fn part_p() -> Vec<Entity> {
    vec![
        rect("CUT", 0.0, 0.0, 100.0, 50.0),
        ent(
            "CUT",
            EntityType::Circle(Circle { center: DxfPoint::new(20.0, 25.0, 0.0), radius: 5.0, ..Default::default() }),
        ),
        lwpoly("CUT", &[(60.0, 20.0, 0.0), (80.0, 20.0, 1.0), (80.0, 30.0, 0.0), (60.0, 30.0, 1.0)]),
    ]
}

fn drawing_with(v: AcadVersion, extra: Vec<Entity>) -> Drawing {
    let mut d = Drawing::new();
    d.header.version = v;
    for e in extra {
        d.add_entity(e);
    }
    d
}

fn assert_part_p(r: &Result<Vec<PolygonDto>, String>, name: &str) {
    let roots = r.as_ref().unwrap_or_else(|_| panic!("{}", summary(name, r)));
    assert_eq!(roots.len(), 1, "{}", summary(name, r));
    let root = &roots[0];
    // Net material = outer boundary minus its holes.
    let holes: f64 = root.children.iter().map(area).sum();
    let net = area(root) - holes;
    // 6.0, not 1.0: at TOL 0.1 the circle and slot ends tessellate as
    // inscribed polygons, ~2 mm^2 short each - by design, not a finding.
    assert!((net - PART_P_AREA).abs() <= 6.0, "{}", summary(name, r));
    assert_eq!(root.children.len(), 2, "{}", summary(name, r));
}

fn assert_rect_5000(r: &Result<Vec<PolygonDto>, String>, name: &str) {
    let roots = r.as_ref().unwrap_or_else(|_| panic!("{}", summary(name, r)));
    assert_eq!(roots.len(), 1, "{}", summary(name, r));
    assert!((area(&roots[0]) - 5000.0).abs() <= 0.5, "{}", summary(name, r));
}

fn assert_single_root_layer(r: &Result<Vec<PolygonDto>, String>, name: &str, layer: &str) {
    let roots = r.as_ref().unwrap_or_else(|_| panic!("{}", summary(name, r)));
    assert_eq!(roots.len(), 1, "{}", summary(name, r));
    assert_eq!(roots[0].layer, layer, "{}", summary(name, r));
}

fn version_roundtrip(v: AcadVersion, name: &str) {
    let d = drawing_with(v, part_p());
    let r = import_drawing(&d, name);
    assert_part_p(&r, name);
}

// ---- raw DXF helpers -------------------------------------------------------

fn raw_bytes(header_vars: &str, entities: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if !header_vars.is_empty() {
        out.extend_from_slice(b"0\nSECTION\n2\nHEADER\n");
        out.extend_from_slice(header_vars.as_bytes());
        out.extend_from_slice(b"0\nENDSEC\n");
    }
    out.extend_from_slice(b"0\nSECTION\n2\nENTITIES\n");
    out.extend_from_slice(entities);
    out.extend_from_slice(b"0\nENDSEC\n0\nEOF\n");
    out
}

fn raw(header_vars: &str, entities: &str) -> Vec<u8> {
    raw_bytes(header_vars, entities.as_bytes())
}

fn raw_rect_bytes(layer: &[u8]) -> Vec<u8> {
    let mut out = b"0\nLWPOLYLINE\n8\n".to_vec();
    out.extend_from_slice(layer);
    out.extend_from_slice(b"\n90\n4\n70\n1\n10\n0\n20\n0\n10\n100\n20\n0\n10\n100\n20\n50\n10\n0\n20\n50\n");
    out
}

fn raw_rect(layer: &str) -> String {
    String::from_utf8(raw_rect_bytes(layer.as_bytes())).unwrap()
}

fn crlf(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() + 16);
    for &c in b {
        if c == b'\n' {
            out.push(b'\r');
        }
        out.push(c);
    }
    out
}

/// Pads every group-code line (even-indexed lines) to width 3, as AutoCAD does.
fn right_aligned(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .enumerate()
        .map(|(i, l)| if i % 2 == 0 { format!("{l:>3}") } else { l.to_string() })
        .collect();
    lines.join("\n") + "\n"
}

// ---- paper space / visibility ---------------------------------------------

#[test]
fn paper_space_title_block_ignored() {
    let mut border = rect("BORDER", -10.0, -10.0, 410.0, 287.0);
    border.common.is_in_paper_space = true;
    let mut ents = part_p();
    ents.push(border);
    let r = import_drawing(&drawing_with(AcadVersion::R2018, ents), "paper_space_title_block_ignored");
    assert_part_p(&r, "paper_space_title_block_ignored");
}

#[test]
fn invisible_entity_ignored() {
    let mut hidden = rect("CUT", 200.0, 0.0, 300.0, 50.0);
    hidden.common.is_visible = false;
    let mut ents = part_p();
    ents.push(hidden);
    let r = import_drawing(&drawing_with(AcadVersion::R2018, ents), "invisible_entity_ignored");
    assert_part_p(&r, "invisible_entity_ignored");
}

#[test]
fn layer_turned_off_ignored() {
    let mut d = drawing_with(AcadVersion::R2018, part_p());
    d.add_layer(Layer { name: "HIDDEN".into(), is_layer_on: false, ..Default::default() });
    d.add_entity(rect("HIDDEN", 200.0, 0.0, 300.0, 50.0));
    let r = import_drawing(&d, "layer_turned_off_ignored");
    assert_part_p(&r, "layer_turned_off_ignored");
}

// ---- text encodings --------------------------------------------------------

#[test]
fn r2018_utf8_layer_names() {
    let d = drawing_with(AcadVersion::R2018, vec![rect("DÉCOUPE_板金", 0.0, 0.0, 100.0, 50.0)]);
    let r = import_drawing(&d, "r2018_utf8_layer_names");
    assert_single_root_layer(&r, "r2018_utf8_layer_names", "DÉCOUPE_板金");
}

#[test]
fn r2000_cp1252_layer() {
    let header = "9\n$ACADVER\n1\nAC1015\n9\n$DWGCODEPAGE\n3\nANSI_1252\n";
    let bytes = raw_bytes(header, &raw_rect_bytes(b"D\xC9COUPE"));
    let r = import_bytes(&bytes, "r2000_cp1252_layer");
    assert_single_root_layer(&r, "r2000_cp1252_layer", "DÉCOUPE");
}

#[test]
fn r2000_cp1251_cyrillic_layer() {
    let header = "9\n$ACADVER\n1\nAC1015\n9\n$DWGCODEPAGE\n3\nANSI_1251\n";
    let bytes = raw_bytes(header, &raw_rect_bytes(b"\xD0\xC5\xC7\xCA\xC0"));
    let r = import_bytes(&bytes, "r2000_cp1251_cyrillic_layer");
    assert_single_root_layer(&r, "r2000_cp1251_cyrillic_layer", "РЕЗКА");
}

#[test]
fn r2000_shift_jis_layer() {
    let header = "9\n$ACADVER\n1\nAC1015\n9\n$DWGCODEPAGE\n3\nANSI_932\n";
    let bytes = raw_bytes(header, &raw_rect_bytes(b"\x90\xD8\x92\x66"));
    let r = import_bytes(&bytes, "r2000_shift_jis_layer");
    assert_single_root_layer(&r, "r2000_shift_jis_layer", "切断");
}

#[test]
fn r2000_unicode_escape_layer() {
    let header = "9\n$ACADVER\n1\nAC1015\n9\n$DWGCODEPAGE\n3\nANSI_1252\n";
    let bytes = raw_bytes(header, &raw_rect_bytes(b"\\U+5207\\U+65AD"));
    let r = import_bytes(&bytes, "r2000_unicode_escape_layer");
    assert_single_root_layer(&r, "r2000_unicode_escape_layer", "切断");
}

// ---- DXF versions (saved by the crate) -------------------------------------

// No R12/R13 round trip: LWPOLYLINE only exists from R14, so the dxf crate
// drops it on save and the probe would test the crate, not the importer.
// Real R12 files use POLYLINE/VERTEX/SEQEND - `r12_polyline_vertex_seqend`.

#[test]
fn saved_as_r14() {
    version_roundtrip(AcadVersion::R14, "saved_as_r14");
}

#[test]
fn saved_as_r2000() {
    version_roundtrip(AcadVersion::R2000, "saved_as_r2000");
}

#[test]
fn saved_as_r2004() {
    version_roundtrip(AcadVersion::R2004, "saved_as_r2004");
}

#[test]
fn saved_as_r2007() {
    version_roundtrip(AcadVersion::R2007, "saved_as_r2007");
}

#[test]
fn saved_as_r2010() {
    version_roundtrip(AcadVersion::R2010, "saved_as_r2010");
}

#[test]
fn saved_as_r2013() {
    version_roundtrip(AcadVersion::R2013, "saved_as_r2013");
}

#[test]
fn saved_as_r2018() {
    version_roundtrip(AcadVersion::R2018, "saved_as_r2018");
}

#[test]
fn binary_r2000() {
    let d = drawing_with(AcadVersion::R2000, part_p());
    let r = import_drawing_binary(&d, "binary_r2000");
    assert_part_p(&r, "binary_r2000");
}

#[test]
fn binary_r2018() {
    let d = drawing_with(AcadVersion::R2018, part_p());
    let r = import_drawing_binary(&d, "binary_r2018");
    assert_part_p(&r, "binary_r2018");
}

// ---- hand-written oddities -------------------------------------------------

#[test]
fn entities_only_no_header() {
    let r = import_bytes(&raw("", &raw_rect("CUT")), "entities_only_no_header");
    assert_rect_5000(&r, "entities_only_no_header");
}

#[test]
fn r12_polyline_vertex_seqend() {
    let mut e = String::from("0\nPOLYLINE\n8\nCUT\n66\n1\n70\n1\n");
    for (x, y) in [(0, 0), (100, 0), (100, 50), (0, 50)] {
        e += &format!("0\nVERTEX\n8\nCUT\n10\n{x}\n20\n{y}\n");
    }
    e += "0\nSEQEND\n8\nCUT\n";
    let r = import_bytes(&raw("", &e), "r12_polyline_vertex_seqend");
    assert_rect_5000(&r, "r12_polyline_vertex_seqend");
}

#[test]
fn crlf_line_endings() {
    let r = import_bytes(&crlf(&raw("", &raw_rect("CUT"))), "crlf_line_endings");
    assert_rect_5000(&r, "crlf_line_endings");
}

#[test]
fn right_aligned_group_codes() {
    let text = String::from_utf8(raw("", &raw_rect("CUT"))).unwrap();
    let r = import_bytes(right_aligned(&text).as_bytes(), "right_aligned_group_codes");
    assert_rect_5000(&r, "right_aligned_group_codes");
}

#[test]
fn utf8_bom_prefix() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend(raw("", &raw_rect("CUT")));
    let r = import_bytes(&bytes, "utf8_bom_prefix");
    assert_rect_5000(&r, "utf8_bom_prefix");
}

#[test]
fn unknown_entity_type_skipped() {
    let e = format!(
        "{}0\nACAD_PROXY_ENTITY\n8\nCUT\n90\n498\n0\nMYCUSTOMTHING\n8\n0\n10\n1\n20\n2\n",
        raw_rect("CUT")
    );
    let r = import_bytes(&raw("", &e), "unknown_entity_type_skipped");
    assert_rect_5000(&r, "unknown_entity_type_skipped");
}

#[test]
fn comment_group_999() {
    let mut bytes = b"999\nmade by a CAM tool\n".to_vec();
    bytes.extend(raw("", &raw_rect("CUT")));
    let r = import_bytes(&bytes, "comment_group_999");
    assert_rect_5000(&r, "comment_group_999");
}

#[test]
fn missing_eof() {
    let mut bytes = raw("", &raw_rect("CUT"));
    assert!(bytes.ends_with(b"0\nEOF\n"));
    bytes.truncate(bytes.len() - "0\nEOF\n".len());
    let r = import_bytes(&bytes, "missing_eof");
    assert_rect_5000(&r, "missing_eof");
}

#[test]
fn whitespace_padded_values() {
    let e = "0\nLWPOLYLINE\n8\nCUT \n90\n4\n70\n1\n10\n0\n20\n0\n10\n100  \n20\n0\n10\n100  \n20\n50\n10\n0\n20\n50\n";
    let r = import_bytes(&raw("", e), "whitespace_padded_values");
    assert_rect_5000(&r, "whitespace_padded_values");
}

#[test]
fn whitespace_padded_layer_name_is_trimmed() {
    let e = "0\nLWPOLYLINE\n8\nCUT \n90\n4\n70\n1\n10\n0\n20\n0\n10\n100\n20\n0\n10\n100\n20\n50\n10\n0\n20\n50\n";
    let r = import_bytes(&raw("", e), "whitespace_padded_layer");
    assert_single_root_layer(&r, "whitespace_padded_layer", "CUT");
}

/// The report is what turns a silent loss into something the user can act
/// on: a 3D face is named, a paper-space frame is counted as hidden.
#[test]
fn report_names_what_was_left_out() {
    let mut frame = rect("BORDER", -10.0, -10.0, 410.0, 287.0);
    frame.common.is_in_paper_space = true;
    let mut ents = part_p();
    ents.push(frame);
    ents.push(ent("CUT", EntityType::Face3D(Face3D::default())));
    let d = drawing_with(AcadVersion::R2018, ents);
    let path = probe_dir().join("report_names_what_was_left_out.dxf");
    d.save_file(&path).unwrap();
    let (shapes, report) = rustynesting::commands::import_dxf_with_report(path.to_str().unwrap(), TOL, true).unwrap();
    println!("PROBE report: {report:?}");
    assert_eq!(shapes.len(), 1);
    assert_eq!(report.hidden, 1, "{report:?}");
    assert_eq!(report.unsupported.get("FACE3D"), Some(&1), "{report:?}");
    assert!(!report.is_clean());
}
