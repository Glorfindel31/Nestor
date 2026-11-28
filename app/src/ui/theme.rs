//! Colour schemes, type and edges.
//!
//! **One look, several colour schemes.** Every scheme shares the same type
//! (JetBrains Mono, embedded), the same hard 1px hairline edges, no corner
//! radius, no shadow and no animation. A scheme changes colours and nothing
//! else, so a layout checked in one is checked in all of them.
//!
//! This replaced six "worlds" (MATRIX, TERMINATOR, KAWAII, FALLOUT,
//! CYBERPUNK alongside the default) that each swapped typeface, edge shape
//! and motion as well. On a production tool that multiplied every visual
//! decision by six, two of them failed text contrast, and three drew cut,
//! drill and etch as brightness steps of one colour - weakening the canvas's
//! one job. See `docs/UX-PLAN.md` section A.
//!
//! **Every scheme fills the same colour roles** and has to pass the contrast
//! test at the bottom of this file. The schemes earn their place by a working
//! condition: NESTOR for normal indoor use, DAYLIGHT for a bright shop or
//! glare on a laptop by the machine, HIGH CONTRAST for low vision or a poor
//! panel; AMBER and PHOSPHOR keep two of the old worlds' colours.

use super::i18n::Lang;
use egui::Color32;
use std::sync::atomic::{AtomicUsize, Ordering};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Which colour scheme the app is wearing.
///
/// The variant names are storage keys - serde writes them into the saved
/// preferences - which is why NESTOR is still `Oxide`, AMBER `Fallout` and
/// PHOSPHOR `Matrix`: users of those three keep their choice. A stored name
/// that no longer exists (`Terminator`, `Kawaii`, `Cyberpunk`) falls back to
/// the default through `deserialize_lenient` instead of failing the whole
/// preferences file.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Theme {
    #[default]
    Oxide,
    Daylight,
    Contrast,
    Fallout,
    Matrix,
}

impl Theme {
    /// Every scheme, in picker order.
    pub const ALL: [Theme; 5] = [Theme::Oxide, Theme::Daylight, Theme::Contrast, Theme::Fallout, Theme::Matrix];

    /// The i18n key of the name shown in the picker.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Theme::Oxide => "scheme_nestor",
            Theme::Daylight => "scheme_daylight",
            Theme::Contrast => "scheme_contrast",
            Theme::Fallout => "scheme_amber",
            Theme::Matrix => "scheme_phosphor",
        }
    }
}

/// `#[serde(deserialize_with)]` for `Prefs::theme`: any name this build does
/// not know is the default scheme, never a parse error that would also reset
/// language and text size.
pub fn deserialize_lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Theme, D::Error> {
    let name = <String as serde::Deserialize>::deserialize(d)?;
    Ok(Theme::ALL.into_iter().find(|t| format!("{t:?}") == name).unwrap_or_default())
}

/// How layers are coloured on the sheet: cut/drill/etch as three pinned hues,
/// everything else hashed into a hue that never lands in `reserved` - the
/// bands the chrome's own signal colours own, so a part outline can never
/// accidentally say "press this" or "this is wrong".
///
/// Bands must sit inside 1..359 degrees: `canvas::spread_outside` walks them
/// in order and does not wrap through zero.
#[derive(Clone, Copy, Debug)]
pub struct Canvas {
    pub reserved: &'static [(f32, f32)],
    /// Scales the pinned operations' saturation and value, so a light ground
    /// darkens all three together.
    pub sat: f32,
    pub val: f32,
    /// Hues for cut, drill and etch, in that order.
    pub ops: [f32; 3],
}

/// One colour scheme. Every scheme fills every role.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub face: Color32,
    pub face_hi: Color32,
    /// The canvas ground the sheet is drawn on.
    pub well: Color32,
    pub line: Color32,
    pub line_strong: Color32,
    pub text: Color32,
    pub dim: Color32,
    /// "Press this" / forward progress.
    pub accent: Color32,
    /// "This is fine" - a verified result, a good sheet.
    pub ok: Color32,
    /// "Look at this" - a result with something to check, not a failure.
    pub warn: Color32,
    /// "This is wrong" / destructive.
    pub error: Color32,
    /// Drives `Visuals::dark_mode`, which egui uses to derive a handful of
    /// colours this struct does not name.
    pub dark: bool,
    pub canvas: Canvas,
}

const OPS: [f32; 3] = [193.0, 142.0, 272.0];

/// The schemes, in `Theme::ALL` order.
pub const PALETTES: [Palette; 5] = [
    // NESTOR - the product's own colours: blue-grey ground, one orange accent.
    // Danger moved to a red-pink so it no longer shares the accent's hue.
    Palette {
        bg: rgb(0x0a, 0x0e, 0x13),
        panel: rgb(0x13, 0x1c, 0x24),
        face: rgb(0x1c, 0x28, 0x33),
        face_hi: rgb(0x26, 0x34, 0x3f),
        well: rgb(0x00, 0x00, 0x00),
        line: rgb(0x33, 0x43, 0x4f),
        line_strong: rgb(0x4a, 0x5e, 0x6d),
        text: rgb(0xff, 0xff, 0xff),
        dim: rgb(0x8b, 0x98, 0xa3),
        accent: rgb(0xf4, 0x83, 0x3f),
        ok: rgb(0x3f, 0xd6, 0xa0),
        warn: rgb(0xf5, 0xc5, 0x42),
        error: rgb(0xff, 0x4d, 0x6d),
        dark: true,
        canvas: Canvas { reserved: &[(1.0, 52.0), (335.0, 359.0)], sat: 0.78, val: 1.0, ops: OPS },
    },
    // DAYLIGHT - for a bright workshop. The canvas stays white: on a light
    // ground a black sheet would be the heaviest object on screen. Layer
    // colours are darkened so a cut line reads on white without leaning in.
    Palette {
        bg: rgb(0xe6, 0xe9, 0xed),
        panel: rgb(0xf7, 0xf8, 0xfa),
        face: rgb(0xe2, 0xe6, 0xea),
        face_hi: rgb(0xd3, 0xd9, 0xdf),
        well: rgb(0xff, 0xff, 0xff),
        line: rgb(0xb4, 0xbd, 0xc6),
        line_strong: rgb(0x78, 0x86, 0x93),
        text: rgb(0x10, 0x17, 0x1f),
        dim: rgb(0x48, 0x53, 0x5e),
        accent: rgb(0xc2, 0x41, 0x0c),
        ok: rgb(0x15, 0x80, 0x3d),
        warn: rgb(0x9a, 0x5b, 0x00),
        error: rgb(0xbe, 0x12, 0x3c),
        dark: false,
        // `val` is *linear* light (egui's `Hsva`), so 0.30 here is a mid
        // tone on screen - 0.62 measured 2:1 against white.
        canvas: Canvas { reserved: &[(1.0, 48.0), (335.0, 359.0)], sat: 0.85, val: 0.30, ops: OPS },
    },
    // HIGH CONTRAST - black and white, one saturated accent. Every text role
    // is at least 7:1.
    Palette {
        bg: rgb(0x00, 0x00, 0x00),
        panel: rgb(0x00, 0x00, 0x00),
        face: rgb(0x1a, 0x1a, 0x1a),
        face_hi: rgb(0x33, 0x33, 0x33),
        well: rgb(0x00, 0x00, 0x00),
        line: rgb(0x9a, 0x9a, 0x9a),
        line_strong: rgb(0xff, 0xff, 0xff),
        text: rgb(0xff, 0xff, 0xff),
        dim: rgb(0xd4, 0xd4, 0xd4),
        accent: rgb(0xff, 0xe6, 0x00),
        ok: rgb(0x4d, 0xff, 0x88),
        warn: rgb(0xff, 0x8c, 0x00),
        error: rgb(0xff, 0x6b, 0x6b),
        dark: true,
        canvas: Canvas { reserved: &[(1.0, 64.0), (335.0, 359.0)], sat: 0.70, val: 1.0, ops: [193.0, 142.0, 280.0] },
    },
    // AMBER - the old FALLOUT world's colours, as a scheme only.
    Palette {
        bg: rgb(0x0d, 0x0b, 0x06),
        panel: rgb(0x17, 0x11, 0x0a),
        face: rgb(0x23, 0x1a, 0x0d),
        face_hi: rgb(0x32, 0x25, 0x12),
        well: rgb(0x05, 0x04, 0x00),
        line: rgb(0x4c, 0x3a, 0x14),
        line_strong: rgb(0x7d, 0x60, 0x1e),
        text: rgb(0xff, 0xb6, 0x42),
        dim: rgb(0xb0, 0x84, 0x3a),
        accent: rgb(0xff, 0xc9, 0x4a),
        ok: rgb(0xa5, 0xe0, 0x5a),
        warn: rgb(0xff, 0x8c, 0x1a),
        error: rgb(0xff, 0x40, 0x40),
        dark: true,
        canvas: Canvas { reserved: &[(1.0, 60.0), (335.0, 359.0)], sat: 0.78, val: 1.0, ops: OPS },
    },
    // PHOSPHOR - the old MATRIX world's colours, as a scheme only. Drill
    // moves to orange: the default green would sit on the accent's hue.
    Palette {
        bg: rgb(0x00, 0x00, 0x00),
        panel: rgb(0x02, 0x0a, 0x05),
        face: rgb(0x06, 0x17, 0x0b),
        face_hi: rgb(0x0b, 0x27, 0x13),
        well: rgb(0x00, 0x00, 0x00),
        line: rgb(0x0e, 0x3d, 0x1d),
        line_strong: rgb(0x1c, 0x6d, 0x33),
        text: rgb(0xb6, 0xff, 0xc6),
        dim: rgb(0x4a, 0xa0, 0x62),
        accent: rgb(0x00, 0xff, 0x41),
        ok: rgb(0xc8, 0xff, 0x4d),
        warn: rgb(0xff, 0xd2, 0x3f),
        error: rgb(0xff, 0x1f, 0x3d),
        dark: true,
        canvas: Canvas { reserved: &[(115.0, 155.0), (335.0, 359.0)], sat: 0.78, val: 1.0, ops: [193.0, 30.0, 285.0] },
    },
];

/// The active scheme, as an index into `PALETTES`.
///
/// An atomic rather than anything behind a lock: every colour accessor below
/// is called many times a frame from the UI thread, and `Palette` is `Copy`
/// with no allocation anywhere in it.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// The live palette. Everything else in this module reads through it.
#[must_use]
pub fn palette() -> &'static Palette {
    &PALETTES[ACTIVE.load(Ordering::Relaxed) % PALETTES.len()]
}

/// The scheme in force - only tests need to ask (to restore it after
/// switching), the app always knows from `Prefs::theme`.
#[cfg(test)]
#[must_use]
pub fn active() -> Theme {
    Theme::ALL[ACTIVE.load(Ordering::Relaxed) % Theme::ALL.len()]
}

/// Serialises the tests that switch scheme: the active palette is
/// process-global and `cargo test` runs a module's tests in parallel. Any
/// test that calls `set` must hold this. Poisoning is ignored so one failing
/// test does not cascade.
#[cfg(test)]
pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Switches scheme. Call `apply` afterwards - this only moves the pointer.
pub fn set(theme: Theme) {
    let index = Theme::ALL.iter().position(|t| *t == theme).unwrap_or(0);
    ACTIVE.store(index, Ordering::Relaxed);
}

// The colour roles, as functions over the live palette. SHOUTING_CASE
// because they were consts once and ~130 call sites read them that way.
#[allow(non_snake_case)]
mod roles {
    use super::{palette, Color32};
    macro_rules! role {
        ($($name:ident => $field:ident),* $(,)?) => {
            $(
                #[inline]
                #[must_use]
                pub fn $name() -> Color32 {
                    palette().$field
                }
            )*
        };
    }
    role! {
        BG => bg,
        PANEL => panel,
        WELL => well,
        LINE => line,
        LINE_STRONG => line_strong,
        TEXT => text,
        DIM => dim,
        ACCENT => accent,
        OK => ok,
        WARN => warn,
        ERROR => error,
    }
}
pub use roles::{ACCENT, BG, DIM, ERROR, LINE, LINE_STRONG, OK, PANEL, TEXT, WARN, WELL};

/// JetBrains Mono's (ascent - descent) / units_per_em, for the one `apply`
/// call that happens before egui has a font atlas.
const ROW_RATIO: f32 = 1.320;

/// Applies the active palette, widget styling and text metrics.
///
/// `fonts_ready` is false only for the call from `App::new`, which happens
/// before egui has a font atlas - see the button-metrics block below.
///
/// Re-run this after `set` to restyle a live `Context`; it is cheap (it
/// clones and stores a `Style`).
pub fn apply(ctx: &egui::Context, text_scale: f32, fonts_ready: bool) {
    let p = palette();
    let mut style = (*ctx.style()).clone();
    // No animation anywhere: widget states snap.
    style.animation_time = 0.0;

    let v = &mut style.visuals;
    v.dark_mode = p.dark;
    v.panel_fill = p.bg;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.well;
    v.faint_bg_color = p.panel;
    v.code_bg_color = p.face;
    // Deliberately *not* `override_text_color`: each state sets its own
    // `fg_stroke`, and explicit `RichText::color` calls still win over both.
    v.override_text_color = None;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.error;
    v.warn_fg_color = p.warn;
    v.window_stroke = egui::Stroke::new(1.0_f32, p.line_strong);
    // Every edge is a drawn hairline; a shadow would be the one simulated
    // depth cue in the design.
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow::NONE;
    v.window_corner_radius = egui::CornerRadius::ZERO;
    v.menu_corner_radius = egui::CornerRadius::ZERO;
    // Every edge the same weight regardless of stacking.
    v.window_highlight_topmost = false;
    // Selection (selected toggles, highlighted text): a translucent accent
    // under the normal text colour. A solid accent put white text on orange
    // at ~2.6:1; at a third strength the text keeps its own contrast in every
    // scheme, dark or light.
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = egui::Stroke::new(1.0_f32, p.text);
    // The caret in the text colour rather than egui's default blue.
    v.text_cursor.stroke = egui::Stroke::new(2.0_f32, p.text);

    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = egui::CornerRadius::ZERO;
        // No grow-on-hover: a control that changes size under the pointer
        // also shifts the hairline.
        w.expansion = 0.0;
    }

    v.widgets.noninteractive.bg_fill = p.panel;
    v.widgets.noninteractive.weak_bg_fill = p.panel;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, p.line);
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, p.text);

    v.widgets.inactive.bg_fill = p.face;
    v.widgets.inactive.weak_bg_fill = p.face;
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, p.line);
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, p.text);

    // Hover lights the border, not the fill.
    v.widgets.hovered.bg_fill = p.face_hi;
    v.widgets.hovered.weak_bg_fill = p.face_hi;
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, p.accent);
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, p.text);

    // Pressed: the accent floods the fill and its own hairline.
    //
    // `fg_stroke` must stay `p.text`: egui derives
    // `Visuals::strong_text_color()` from `widgets.active`, so anything set
    // here repaints every `.strong()` label in the app. Setting it to white
    // for a light palette once turned every heading white-on-white.
    //
    // On a light palette the accent has to go *darker* under the pointer:
    // `gamma_multiply` lifts a light colour toward the ground and the pressed
    // state disappears.
    let pressed = if p.dark { p.accent.gamma_multiply(0.55) } else { p.accent.gamma_multiply(0.82) };
    v.widgets.active.bg_fill = pressed;
    v.widgets.active.weak_bg_fill = pressed;
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, p.accent);
    v.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, p.text);

    v.widgets.open.bg_fill = p.face_hi;
    v.widgets.open.weak_bg_fill = p.face_hi;
    v.widgets.open.bg_stroke = egui::Stroke::new(1.0_f32, p.line_strong);
    v.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, p.text);

    // One family for the whole UI. The layout was built on fixed-width
    // columns, so every text style resolves to monospace.
    style.text_styles.values_mut().for_each(|f| f.family = egui::FontFamily::Monospace);

    // Text size per style rather than `ctx.set_zoom_factor`, which would
    // thicken the hairlines too. Small is floored at 10.5 so helper lines
    // stay readable at the Small text size (they were 9px).
    for (style_name, base) in [
        (egui::TextStyle::Small, 10.5_f32),
        (egui::TextStyle::Body, 12.5),
        (egui::TextStyle::Button, 12.5),
        (egui::TextStyle::Monospace, 12.0),
        (egui::TextStyle::Heading, 18.0),
    ] {
        if let Some(font) = style.text_styles.get_mut(&style_name) {
            font.size = base * text_scale;
        }
    }

    // Buttons, 10% taller than egui's default box. The default padding is
    // 4x1 around the label, so the tenth comes off the box height, split
    // between the two edges, and the same absolute amount goes on the sides.
    // Derived from the button text size so it tracks the TEXT SIZE preference.
    const BUTTON_GROWTH: f32 = 1.10;
    let button_font = egui::FontId::new(12.5 * text_scale, egui::FontFamily::Monospace);
    let line = if fonts_ready { ctx.fonts(|f| f.row_height(&button_font)) } else { 12.5 * text_scale * ROW_RATIO };
    let base = (line + 2.0).max(18.0);
    let grown = base * BUTTON_GROWTH;
    style.spacing.button_padding = egui::vec2(4.0 + (grown - base) / 2.0, (grown - line) / 2.0);
    style.spacing.interact_size.y = grown;

    ctx.set_style(style);
}

/// Installs JetBrains Mono, embedded in the binary, as the whole UI's type.
///
/// **Embedded rather than read off the system** because egui's built-in
/// monospace (Hack) has no Vietnamese coverage, and Vietnamese is a product
/// requirement. JetBrains Mono carries the whole Vietnamese repertoire.
///
/// **No bundled face carries CJK glyphs**, so Japanese, Korean and Chinese
/// get a face borrowed from the operating system, appended as the last
/// fallback (see `cjk_paths`). Embedding Noto CJK instead would cost roughly
/// 20MB per script on every binary. Returns `false` when `lang` itself needs
/// CJK and no such font could be found - the caller says so out loud.
///
/// Call on startup and on a language change: `ctx.set_fonts` rebuilds the
/// whole glyph atlas, so it must *not* be folded into `apply`.
#[must_use]
pub fn install_fonts(ctx: &egui::Context, lang: Lang) -> bool {
    const FACES: [(&str, &[u8]); 2] = [
        ("jetbrains", include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf")),
        ("jetbrains_bold", include_bytes!("../../assets/fonts/JetBrainsMono-Bold.ttf")),
    ];

    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in FACES {
        fonts.font_data.insert(name.to_owned(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    }
    for family in [egui::FontFamily::Monospace, egui::FontFamily::Proportional] {
        fonts.families.entry(family).or_default().insert(0, "jetbrains".to_owned());
    }

    // A real bold face, as its own family: `RichText::strong()` only swaps
    // the *colour* in egui. `heavy()` is the family that actually is bold.
    fonts.families.insert(heavy(), vec!["jetbrains_bold".to_owned(), "jetbrains".to_owned()]);

    // Last in every family, so they only ever supply glyphs JetBrains Mono
    // lacks. All three are loaded, not just the current language's: the
    // language picker spells every language in its own script, so 日本語 must
    // render while the app is still in English. `lang`'s own face goes first
    // because Japanese and Chinese draw some shared characters differently.
    //
    // ponytail: reads up to ~46MB of system fonts at startup on Windows.
    // If that ever shows up as launch latency, the upgrade is to load the
    // picker's handful of glyphs from a subset and the rest on demand.
    let mut missing = false;
    for face in [lang, Lang::Ja, Lang::Ko, Lang::Zh] {
        let name = match face {
            Lang::Ja => "cjk_ja",
            Lang::Ko => "cjk_ko",
            Lang::Zh => "cjk_zh",
            _ => continue,
        };
        if fonts.font_data.contains_key(name) {
            continue;
        }
        match cjk_paths(face).iter().find_map(|path| std::fs::read(path).ok()) {
            Some(bytes) => {
                fonts.font_data.insert(name.to_owned(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
                for list in fonts.families.values_mut() {
                    list.push(name.to_owned());
                }
            }
            None => missing |= face == lang,
        }
    }

    ctx.set_fonts(fonts);
    !missing
}

/// Where to look for a system font carrying `lang`'s script, best first.
/// `.ttc` collections are read at index 0, the regular weight in each.
fn cjk_paths(lang: Lang) -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        match lang {
            Lang::Ja => &[r"C:\Windows\Fonts\YuGothM.ttc", r"C:\Windows\Fonts\meiryo.ttc", r"C:\Windows\Fonts\msgothic.ttc"],
            Lang::Ko => &[r"C:\Windows\Fonts\malgun.ttf", r"C:\Windows\Fonts\gulim.ttc", r"C:\Windows\Fonts\batang.ttc"],
            _ => &[r"C:\Windows\Fonts\msyh.ttc", r"C:\Windows\Fonts\simhei.ttf", r"C:\Windows\Fonts\simsun.ttc"],
        }
    } else if cfg!(target_os = "macos") {
        match lang {
            Lang::Ja => &["/System/Library/Fonts/Hiragino Sans GB.ttc", "/Library/Fonts/Arial Unicode.ttf"],
            Lang::Ko => &["/System/Library/Fonts/AppleSDGothicNeo.ttc", "/System/Library/Fonts/Supplemental/AppleGothic.ttf", "/Library/Fonts/Arial Unicode.ttf"],
            _ => &["/System/Library/Fonts/PingFang.ttc", "/System/Library/Fonts/Hiragino Sans GB.ttc", "/Library/Fonts/Arial Unicode.ttf"],
        }
    } else {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
        ]
    }
}

/// The bold family - see `install_fonts`. Use it wherever `.strong()` was
/// meant to make something *look* heavier rather than merely brighter.
#[must_use]
pub fn heavy() -> egui::FontFamily {
    egui::FontFamily::Name("heavy".into())
}

/// One hard border, drawn inside the rect so it never overlaps a neighbour.
/// Width is the only weight hierarchy: 1px "this box contains things", 2px
/// "this thing is selected".
pub fn hairline(painter: &egui::Painter, rect: egui::Rect, color: Color32, width: f32) {
    painter.rect_stroke(rect, 0.0, egui::Stroke::new(width, color), egui::StrokeKind::Inside);
}

/// WCAG relative-luminance contrast ratio between two opaque colours.
#[cfg(test)]
pub fn contrast(a: Color32, b: Color32) -> f32 {
    fn lum(c: Color32) -> f32 {
        let ch = |v: u8| {
            let s = f32::from(v) / 255.0;
            if s <= 0.039_28 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
    }
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gate every scheme passes: the check that would have caught the old
    /// TERMINATOR (DIM 2.8:1) and KAWAII (DIM 3.7:1) worlds.
    #[test]
    fn every_scheme_meets_contrast() {
        for (t, p) in Theme::ALL.iter().zip(PALETTES.iter()) {
            for (gname, ground) in [("bg", p.bg), ("panel", p.panel), ("face", p.face)] {
                for (rname, role) in [("text", p.text), ("dim", p.dim)] {
                    let c = contrast(role, ground);
                    assert!(c >= 4.5, "{t:?}: {rname} on {gname} is {c:.2}:1");
                }
            }
            for (rname, role) in [("accent", p.accent), ("ok", p.ok), ("warn", p.warn), ("error", p.error)] {
                let c = contrast(role, p.panel);
                assert!(c >= 3.0, "{t:?}: {rname} on panel is {c:.2}:1");
            }
        }
        // HIGH CONTRAST's own promise.
        let hc = &PALETTES[2];
        for role in [hc.text, hc.dim, hc.accent, hc.ok, hc.warn, hc.error] {
            assert!(contrast(role, hc.panel) >= 7.0);
        }
    }

    /// The four signals must be four colours, not one accent wearing four
    /// names - the old OK == ACCENT problem.
    #[test]
    fn signal_roles_are_distinct() {
        for (t, p) in Theme::ALL.iter().zip(PALETTES.iter()) {
            let s = [p.accent, p.ok, p.warn, p.error];
            for i in 0..s.len() {
                for j in i + 1..s.len() {
                    assert_ne!(s[i], s[j], "{t:?}: signal roles {i} and {j} are the same colour");
                }
            }
        }
    }

    #[test]
    fn reserved_bands_stay_inside_the_wheel() {
        for p in &PALETTES {
            for (lo, hi) in p.canvas.reserved {
                assert!(*lo >= 1.0 && *hi <= 359.0 && lo < hi);
            }
        }
    }
}
