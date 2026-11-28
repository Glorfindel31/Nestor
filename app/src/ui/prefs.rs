//! Display preferences: language, text scale, and whether the help overlay
//! has been dismissed.
//!
//! The accent colour used to live here too, as a `#rrggbb` string with five
//! quick-pick swatches and a free hex field behind it. It is now a constant
//! (`theme::ACCENT()`) - see that module's own doc comment for why the app
//! having one colour of its own beat letting every install pick a different
//! one.
//!
//! The web UI kept these in four separate `localStorage` keys
//! (`rustynesting-lang` / `-accent` / `-scale` / `-help-dismissed`). Here
//! they're one struct behind one `eframe::Storage` key, which is the same
//! mechanism (a small JSON blob next to the app's own data) with fewer
//! moving parts - eframe already persists it on exit and reloads it on
//! start, so there's no explicit save call to forget.
//!
//! Deliberately *not* stored here: anything about a nest. The nest config
//! lives in `config.json` (`commands::save_config`) because it's a job
//! parameter the user reasons about, not a display preference, and the
//! best-result recovery file is separate again.

#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Prefs {
    pub lang: super::i18n::Lang,
    pub scale: Scale,
    /// Which colour scheme the app wears. See `theme::Theme`. Lenient, so a
    /// scheme a newer or older build wrote falls back to the default instead
    /// of resetting every other preference with it.
    #[serde(deserialize_with = "super::theme::deserialize_lenient")]
    pub theme: super::theme::Theme,

    pub help_dismissed: bool,
    /// Draw the nest as the engine builds it, part by part.
    ///
    /// Off by default: it costs real time on a job of any size (a message
    /// and a repaint every 33ms for the whole run), and the operator who
    /// just wants the layout should not pay for the show without asking.
    pub live_view: bool,

    /// Play a finished-job chime when a nest completes. On by default: a
    /// real nest runs long enough that the operator walks away from the
    /// screen, which is the whole reason to make a noise about it.
    pub sound_on_finish: bool,

    /// Whether SAVE JOB writes each shape's geometry alongside its file
    /// path. On by default: it costs a few kilobytes and it is what makes a
    /// moved or renamed drawing - and a job file sent to someone else -
    /// still open. A drawing still at the path the job records always wins
    /// over the saved copy, so this only ever adds a fallback.
    pub project_geometry: bool,

    /// Read a DXF's `$INSUNITS` header and convert inches/cm/m to mm. On by
    /// default, because a drawing from an imperial template is the common
    /// case. Off is the way out for a metric drawing started from an
    /// imperial template: every DXF is then taken as mm, whatever its header
    /// says.
    pub dxf_read_units: bool,

    /// Warn about pieces too short to sit under both hold-down rollers.
    ///
    /// Off by default, and when off nothing about it shows anywhere: no
    /// audit issue, no canvas highlight, no bridge button, no report
    /// section. It is a property of the machine, so it lives here rather
    /// than in the job's `config.json`.
    pub rollers_on: bool,

    /// Distance between the two rollers, in mm. A piece must be at least
    /// this long along the roller axis to be pressed by both.
    pub roller_gap: f64,

    /// Whether the rollers run along X (true) or along Y (false) of the sheet.
    pub roller_along_x: bool,

    /// Currency label printed beside prices in the PDF report. A label only:
    /// switching it never changes a number.
    pub currency: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            lang: Default::default(),
            scale: Scale::Normal,
            theme: Default::default(),
            help_dismissed: false,
            live_view: false,
            sound_on_finish: true,
            project_geometry: true,
            dxf_read_units: true,
            rollers_on: false,
            roller_gap: 200.0,
            roller_along_x: true,
            currency: String::new(),
        }
    }
}

impl Prefs {
    /// The roller check's settings when it is on, `None` when it is off - so
    /// callers pass the result straight through and an off check costs nothing.
    pub fn rollers(&self) -> Option<crate::dto::RollerDto> {
        self.rollers_on.then_some(crate::dto::RollerDto { gap: self.roller_gap, along_x: self.roller_along_x })
    }
}

/// Three steps, not a free slider - matching the small/normal/large labels
/// the UI offers. Multiplies the font size of every text style
/// (`theme::apply`), which is what the web version's root font-size did.
///
/// Deliberately *not* `ctx.set_zoom_factor`: that scales stroke widths and
/// spacing along with the text, so the 2px chiselled bevel this look is
/// built on thickens and the design reads as a different design rather
/// than the same one larger.
///
/// The original 0.875/1.0/1.15 ladder was calibrated on a laptop panel and
/// is unreadable on a large high-resolution monitor; `Small` is now what
/// `Normal` used to be, so the old size is still one click away.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scale {
    Small,
    Normal,
    Large,
}

impl Scale {
    pub const ALL: [Scale; 3] = [Scale::Small, Scale::Normal, Scale::Large];

    pub fn factor(self) -> f32 {
        match self {
            Scale::Small => 1.0,
            Scale::Normal => 1.25,
            Scale::Large => 1.5,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Scale::Small => "scale_small",
            Scale::Normal => "scale_normal",
            Scale::Large => "scale_large",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prefs_file_from_before_the_fixed_accent_still_loads() {
        // The stored blob still carries `accent` for anyone who ran an older
        // build; `#[serde(default)]` plus an unknown field being ignored is
        // what keeps that from resetting language and scale to defaults.
        let json = r##"{"lang":"Vi","accent":"#e8db1f","scale":"Large","help_dismissed":true}"##;
        let p: Prefs = serde_json::from_str(json).expect("old prefs should still parse");
        assert_eq!(p.scale, Scale::Large);
        assert!(p.help_dismissed);
    }

    #[test]
    fn a_removed_theme_falls_back_without_resetting_the_rest() {
        use super::super::theme::Theme;
        for (stored, expected) in [("Cyberpunk", Theme::Oxide), ("Kawaii", Theme::Oxide), ("Terminator", Theme::Oxide), ("Matrix", Theme::Matrix), ("Fallout", Theme::Fallout)] {
            let json = format!(r#"{{"lang":"Vi","scale":"Large","theme":"{stored}"}}"#);
            let p: Prefs = serde_json::from_str(&json).expect("prefs with any theme name should parse");
            assert_eq!(p.theme, expected, "{stored}");
            assert_eq!(p.scale, Scale::Large, "{stored} reset the text size");
        }
        let round = serde_json::to_string(&Prefs { theme: Theme::Daylight, ..Default::default() }).expect("serialise");
        assert_eq!(serde_json::from_str::<Prefs>(&round).expect("parse").theme, Theme::Daylight);
    }
}
