//! `RasterFonts`: the fonts burn-in draws with (ADR 0058): the system's,
//! found through fontconfig's files as fontdb reads them, and the
//! video's attachments, shaped by cosmic-text into glyph outlines.
//! Sizes follow libass: an ASS font size is the height of the font's
//! OS/2 Windows ascent plus descent, as in VSFilter.

use std::collections::HashMap;

use cosmic_text::Attrs;
use cosmic_text::Buffer;
use cosmic_text::Command;
use cosmic_text::Family;
use cosmic_text::FontSystem;
use cosmic_text::Metrics;
use cosmic_text::Shaping;
use cosmic_text::Style;
use cosmic_text::SwashCache;
use cosmic_text::Weight;
use cosmic_text::Wrap;
use cosmic_text::fontdb::Database;
use tiny_skia::Path;
use tiny_skia::PathBuilder;
use ttf_parser::Face;

use crate::ass_text::RunStyle;
use crate::font_aliases::FontAliases;

/// Where a font's text sits, per pixel of ASS font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceMetrics {
    /// Em size per ASS size (the em over the Windows ascent and
    /// descent).
    pub em_per_size: f64,
    /// The share of the height above the baseline.
    pub ascent_ratio: f64,
}

/// A piece of text shaped at a size.
#[derive(Debug, Clone)]
pub struct ShapedText {
    /// Its advance (pixels).
    pub width: f64,
    /// Its glyphs' outlines, the baseline's start at the origin and y
    /// down; `None` for text without ink (spaces).
    pub path: Option<Path>,
}

/// The font system and what was learned about its faces.
pub struct RasterFonts {
    system: FontSystem,
    glyphs: SwashCache,
    aliases: FontAliases,
    /// The installed family each named family resolved to (`None`:
    /// cosmic-text's own fallback).
    families: HashMap<String, Option<String>>,
    metrics: HashMap<String, FaceMetrics>,
}

/// Metrics for a face that gives none.
const PLAIN_METRICS: FaceMetrics = FaceMetrics {
    em_per_size: 0.85,
    ascent_ratio: 0.8,
};

/// Faces to draw with, before a font system is made of them: cheap to
/// clone, the font files' data shared rather than copied, so that the
/// burn-ins of one playback load their fonts once.
#[derive(Debug, Clone)]
pub struct FontFaces {
    database: Database,
    aliases: FontAliases,
}

impl FontFaces {
    /// The system's fonts (slow: reads every font file's tables once).
    #[must_use]
    pub fn system() -> Self {
        let mut database = Database::new();
        database.load_system_fonts();
        Self {
            database,
            aliases: FontAliases::from_system(),
        }
    }

    /// No fonts but those added (for tests).
    #[must_use]
    pub fn empty() -> Self {
        Self {
            database: Database::new(),
            aliases: FontAliases::default(),
        }
    }

    /// Adds a font file's faces (an attachment); they win over system
    /// faces of the same family.
    pub fn add_font(&mut self, data: Vec<u8>) {
        self.database.load_font_data(data);
    }
}

impl RasterFonts {
    /// The system's fonts (slow: reads every font file's tables once).
    pub fn new() -> Self {
        Self::from_faces(FontFaces::system())
    }

    /// No fonts but those added (for tests).
    pub fn empty() -> Self {
        Self::from_faces(FontFaces::empty())
    }

    /// A font system drawing with `faces`.
    #[must_use]
    pub fn from_faces(faces: FontFaces) -> Self {
        let FontFaces { database, aliases } = faces;
        Self {
            system: FontSystem::new_with_locale_and_db("en-US".to_owned(), database),
            glyphs: SwashCache::new(),
            aliases,
            families: HashMap::new(),
            metrics: HashMap::new(),
        }
    }

    /// Adds a font file's faces (an attachment); they win over system
    /// faces of the same family.
    pub fn add_font(&mut self, data: Vec<u8>) {
        self.system.db_mut().load_font_data(data);
        self.families.clear();
        self.metrics.clear();
    }

    /// Whether there is any font to draw with (cosmic-text cannot shape
    /// without one: text then draws as nothing).
    pub fn has_fonts(&self) -> bool {
        !self.system.db().is_empty()
    }

    /// The metrics of the face `style` draws with.
    pub fn metrics(&mut self, style: &RunStyle) -> FaceMetrics {
        let key = format!("{}|{}|{}", style.font_name, style.weight, style.italic);
        if let Some(metrics) = self.metrics.get(&key) {
            return *metrics;
        }
        let metrics = self.measure_face(style).unwrap_or(PLAIN_METRICS);
        self.metrics.insert(key, metrics);
        metrics
    }

    /// Shapes `text` in `style` with an em of `em_size` pixels and
    /// `spacing` pixels after each character (`\fsp`).
    pub fn shape(
        &mut self,
        style: &RunStyle,
        em_size: f64,
        spacing: f64,
        text: &str,
    ) -> ShapedText {
        if !self.has_fonts() {
            return ShapedText {
                width: 0.0,
                path: None,
            };
        }
        #[expect(clippy::cast_possible_truncation, reason = "font sizes in f32")]
        let size = em_size.max(0.01) as f32;
        #[expect(clippy::cast_possible_truncation, reason = "spacing in f32")]
        let tracking = (spacing / em_size.max(0.01)) as f32;
        let family = self.family(style);
        let attrs = attrs(style, family.as_deref()).letter_spacing(tracking);
        let mut buffer = Buffer::new(&mut self.system, Metrics::new(size, size));
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.system, false);
        let mut width = 0.0;
        let mut builder = PathBuilder::new();
        for run in buffer.layout_runs() {
            width = f64::from(run.line_w);
            for glyph in run.glyphs {
                let key = glyph.physical((0.0, 0.0), 1.0).cache_key;
                let x = glyph.x + glyph.font_size * glyph.x_offset;
                let y = -glyph.font_size * glyph.y_offset;
                if let Some(commands) = self.glyphs.get_outline_commands(&mut self.system, key) {
                    add_outline(&mut builder, commands, x, y);
                }
            }
        }
        ShapedText {
            width,
            path: builder.finish(),
        }
    }

    /// The installed family `style`'s family resolves to (fontconfig's
    /// aliases, then its sans serif).
    fn family(&mut self, style: &RunStyle) -> Option<String> {
        let named = style.font_name.trim_start_matches('@');
        if let Some(family) = self.families.get(named) {
            return family.clone();
        }
        let database = self.system.db();
        let installed = |family: &str| {
            database.faces().any(|face| {
                face.families
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(family))
            })
        };
        let family = self.aliases.resolve(named, &installed);
        self.families.insert(named.to_owned(), family.clone());
        family
    }

    /// Reads the OS/2 and hhea metrics of the face `style` resolves to.
    fn measure_face(&mut self, style: &RunStyle) -> Option<FaceMetrics> {
        if !self.has_fonts() {
            return None;
        }
        let family = self.family(style);
        let attrs = attrs(style, family.as_deref());
        let mut buffer = Buffer::new(&mut self.system, Metrics::new(100.0, 100.0));
        buffer.set_text("H", &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.system, false);
        let id = buffer.layout_runs().next()?.glyphs.first()?.font_id;
        self.system.db().with_face_data(id, |data, index| {
            let face = Face::parse(data, index).ok()?;
            let units = f64::from(face.units_per_em());
            let (ascent, descent) = match face.tables().os2 {
                Some(os2) if os2.windows_ascender() > 0 => (
                    f64::from(os2.windows_ascender()),
                    f64::from(os2.windows_descender()).abs(),
                ),
                _ => (
                    f64::from(face.ascender()),
                    f64::from(face.descender()).abs(),
                ),
            };
            let height = ascent + descent;
            (height > 0.0 && units > 0.0).then(|| FaceMetrics {
                em_per_size: units / height,
                ascent_ratio: ascent / height,
            })
        })?
    }
}

impl Default for RasterFonts {
    fn default() -> Self {
        Self::new()
    }
}

/// cosmic-text's attributes for `style`.
fn attrs<'a>(style: &RunStyle, family: Option<&'a str>) -> Attrs<'a> {
    let family = family.map_or(Family::SansSerif, Family::Name);
    let slant = if style.italic {
        Style::Italic
    } else {
        Style::Normal
    };
    Attrs::new()
        .family(family)
        .weight(Weight(style.weight))
        .style(slant)
}

/// Appends a glyph's outline (y up, from swash) at `x`, `y` (y down).
fn add_outline(builder: &mut PathBuilder, commands: &[Command], x: f32, y: f32) {
    for command in commands {
        match *command {
            Command::MoveTo(point) => builder.move_to(x + point.x, y - point.y),
            Command::LineTo(point) => builder.line_to(x + point.x, y - point.y),
            Command::QuadTo(control, point) => {
                builder.quad_to(x + control.x, y - control.y, x + point.x, y - point.y);
            }
            Command::CurveTo(first, second, point) => builder.cubic_to(
                x + first.x,
                y - first.y,
                x + second.x,
                y - second.y,
                x + point.x,
                y - point.y,
            ),
            Command::Close => builder.close(),
        }
    }
}
