//! `SubtitleStyle`: how text subtitles look, jellyfin-web 10.11.11's
//! subtitle appearance (`subtitleappearancehelper`): the font, weight,
//! text and background colours, shadow and line position. Kept in the
//! browser beside our text size, one key each, every value one of a
//! fixed list (so nothing stored reaches the page's CSS unchecked). The
//! player sets them as CSS variables on the subtitle layer; with none
//! set, the theme's own look stays. ASS and SSA tracks keep their own
//! styles.

use std::ops::RangeInclusive;

/// The keys.
pub const FONT_KEY: &str = "foxden-subtitle-font";
pub const WEIGHT_KEY: &str = "foxden-subtitle-weight";
pub const COLOR_KEY: &str = "foxden-subtitle-color";
pub const BACKGROUND_KEY: &str = "foxden-subtitle-background";
pub const SHADOW_KEY: &str = "foxden-subtitle-shadow";
pub const POSITION_KEY: &str = "foxden-subtitle-position";

/// A choice: the stored value, the label's string key and the CSS it
/// stands for ("" for the theme's own).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleChoice {
    pub value: &'static str,
    pub label: &'static str,
    css: &'static str,
}

const fn choice(value: &'static str, label: &'static str, css: &'static str) -> StyleChoice {
    StyleChoice { value, label, css }
}

/// jellyfin-web's fonts (the default is the theme's).
pub const FONTS: [StyleChoice; 7] = [
    choice("", "Default", ""),
    choice("typewriter", "Typewriter", "\"Courier New\",monospace"),
    choice(
        "print",
        "Print",
        "Georgia,\"Times New Roman\",Arial,Helvetica,serif",
    ),
    choice(
        "console",
        "Console",
        "Consolas,\"Lucida Console\",Menlo,Monaco,monospace",
    ),
    choice(
        "cursive",
        "Cursive",
        "\"Lucida Handwriting\",\"Brush Script MT\",\"Segoe Script\",cursive,sans-serif",
    ),
    choice(
        "casual",
        "Casual",
        "Gabriola,\"Segoe Print\",\"Comic Sans MS\",Chalkboard,\"Short Stack\",sans-serif",
    ),
    choice(
        "smallcaps",
        "SmallCaps",
        "\"Copperplate Gothic\",\"Copperplate Gothic Bold\",Copperplate,sans-serif",
    ),
];

/// The weights ("normal" is the theme's medium weight).
pub const WEIGHTS: [StyleChoice; 2] = [
    choice("normal", "Normal", ""),
    choice("bold", "Bold", "700"),
];

/// jellyfin-web's text colours (white is the theme's).
pub const COLORS: [StyleChoice; 10] = [
    choice("#ffffff", "SubtitleWhite", ""),
    choice("#d3d3d3", "SubtitleLightGray", "#d3d3d3"),
    choice("#808080", "SubtitleGray", "#808080"),
    choice("#ffff00", "SubtitleYellow", "#ffff00"),
    choice("#008000", "SubtitleGreen", "#008000"),
    choice("#00ffff", "SubtitleCyan", "#00ffff"),
    choice("#0000ff", "SubtitleBlue", "#0000ff"),
    choice("#ff00ff", "SubtitleMagenta", "#ff00ff"),
    choice("#ff0000", "SubtitleRed", "#ff0000"),
    choice("#000000", "SubtitleBlack", "#000000"),
];

/// The backgrounds: the theme's translucent box, none, solid black or
/// white.
pub const BACKGROUNDS: [StyleChoice; 4] = [
    choice("", "Default", ""),
    choice("transparent", "None", "transparent"),
    choice("#000000", "SubtitleBlack", "#000000"),
    choice("#ffffff", "SubtitleWhite", "#ffffff"),
];

/// jellyfin-web's shadows (its default drop shadow is the theme's).
pub const SHADOWS: [StyleChoice; 5] = [
    choice("", "DropShadow", ""),
    choice("none", "None", "none"),
    choice(
        "raised",
        "Raised",
        "-0.04em -0.04em #fff,0 -0.04em #fff,-0.04em 0 #fff,0.04em 0.04em #000,0 0.04em #000,0.04em 0 #000",
    ),
    choice(
        "depressed",
        "Depressed",
        "0.04em 0.04em #fff,0 0.04em #fff,0.04em 0 #fff,-0.04em -0.04em #000,0 -0.04em #000,-0.04em 0 #000",
    ),
    choice(
        "uniform",
        "Uniform",
        "#000 0 0.03em,#000 0 -0.03em,#000 0 0.05em,#000 0 -0.05em,#000 0.03em 0,#000 -0.03em 0,#000 0.03em 0.03em,#000 -0.03em 0.03em,#000 0.03em -0.03em,#000 -0.03em -0.03em,#000 0.05em 0,#000 -0.05em 0",
    ),
];

/// The line positions: negative counts up from the bottom, the others
/// down from the top (jellyfin-web's slider); -3 is the theme's place.
pub const POSITIONS: RangeInclusive<i32> = -16..=16;
const DEFAULT_POSITION: i32 = -3;
/// The height of a line, in `em` (jellyfin-web's).
const LINE_HEIGHT: f64 = 1.35;

/// The viewer's choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtitleStyle {
    font: StyleChoice,
    weight: StyleChoice,
    color: StyleChoice,
    background: StyleChoice,
    shadow: StyleChoice,
    position: i32,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font: FONTS[0],
            weight: WEIGHTS[0],
            color: COLORS[0],
            background: BACKGROUNDS[0],
            shadow: SHADOWS[0],
            position: DEFAULT_POSITION,
        }
    }
}

impl SubtitleStyle {
    /// The choices kept under `stored`; an unknown value is the default.
    pub fn from_stored(stored: impl Fn(&str) -> Option<String>) -> Self {
        let pick = |key: &str, choices: &[StyleChoice]| {
            let value = stored(key)?;
            choices.iter().find(|choice| choice.value == value).copied()
        };
        let defaults = Self::default();
        Self {
            font: pick(FONT_KEY, &FONTS).unwrap_or(defaults.font),
            weight: pick(WEIGHT_KEY, &WEIGHTS).unwrap_or(defaults.weight),
            color: pick(COLOR_KEY, &COLORS).unwrap_or(defaults.color),
            background: pick(BACKGROUND_KEY, &BACKGROUNDS).unwrap_or(defaults.background),
            shadow: pick(SHADOW_KEY, &SHADOWS).unwrap_or(defaults.shadow),
            position: stored(POSITION_KEY)
                .and_then(|value| value.trim().parse::<i32>().ok())
                .filter(|position| POSITIONS.contains(position))
                .unwrap_or(defaults.position),
        }
    }

    /// The layer's CSS variables (`--subtitle-*`); empty for the theme's
    /// look.
    pub fn css_variables(&self) -> String {
        let mut css = String::new();
        let mut set = |name: &str, value: &str| {
            if !value.is_empty() {
                css.push_str(&format!("--subtitle-{name}:{value};"));
            }
        };
        set("font", self.font.css);
        if self.font.value == "smallcaps" {
            set("variant", "small-caps");
        }
        set("weight", self.weight.css);
        set("color", self.color.css);
        set("background", self.background.css);
        set("shadow", self.shadow.css);
        if self.position < 0 {
            // Lines above the theme's place (-3), never below the edge.
            let lines = f64::from(-self.position - 3) * LINE_HEIGHT;
            if self.position != DEFAULT_POSITION {
                set("bottom", &format!("max(0px, calc(7% + {lines:.2}em))"));
            }
        } else {
            let lines = f64::from(self.position) * LINE_HEIGHT;
            set("top", &format!("calc(4% + {lines:.2}em)"));
            set("bottom", "auto");
        }
        css
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_stored_keeps_the_themes_look() {
        assert_eq!(SubtitleStyle::from_stored(|_| None).css_variables(), "");
    }

    #[test]
    fn stored_choices_become_variables_and_odd_ones_are_ignored() {
        let stored = |key: &str| {
            match key {
                FONT_KEY => Some("smallcaps"),
                WEIGHT_KEY => Some("bold"),
                COLOR_KEY => Some("#ffff00"),
                BACKGROUND_KEY => Some("red;}body{display:none"),
                SHADOW_KEY => Some("none"),
                POSITION_KEY => Some("-5"),
                _ => None,
            }
            .map(str::to_owned)
        };
        let css = SubtitleStyle::from_stored(stored).css_variables();
        for expected in [
            "--subtitle-variant:small-caps;",
            "--subtitle-weight:700;",
            "--subtitle-color:#ffff00;",
            "--subtitle-shadow:none;",
            "--subtitle-bottom:max(0px, calc(7% + 2.70em));",
        ] {
            assert!(css.contains(expected), "{expected}: {css}");
        }
        assert!(!css.contains("background"), "{css}");
        let top = SubtitleStyle::from_stored(|key| (key == POSITION_KEY).then(|| "2".to_owned()));
        assert_eq!(
            top.css_variables(),
            "--subtitle-top:calc(4% + 2.70em);--subtitle-bottom:auto;"
        );
    }
}
