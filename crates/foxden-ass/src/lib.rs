//! ASS/SSA subtitles (ADR 0036, ADR 0058): a script read as libass reads
//! it, its override tags applied into styled runs, and the runs laid out
//! on the screen. Measuring text and drawing it are the caller's
//! (`TextMeasure`): the browser's canvas in foxden-web, or with the feature
//! `raster` cosmic-text and tiny-skia drawing RGBA bitmaps for burn-in.

mod ass_animation;
pub mod ass_collisions;
mod ass_color;
pub mod ass_fonts;
mod ass_layout;
#[cfg(feature = "raster")]
mod ass_rasterizer;
mod ass_script;
mod ass_tags;
mod ass_text;
mod ass_track;
mod ass_transform;
mod event_timeline;
#[cfg(feature = "raster")]
mod font_aliases;
#[cfg(feature = "raster")]
mod raster_canvas;
#[cfg(feature = "raster")]
mod raster_coverage;
#[cfg(feature = "raster")]
mod raster_fonts;
#[cfg(feature = "raster")]
mod raster_geometry;

pub use ass_collisions::Bounds;
pub use ass_collisions::Candidate;
pub use ass_collisions::Direction;
pub use ass_color::AssColor;
pub use ass_fonts::FontNames;
pub use ass_fonts::LineExtent;
pub use ass_layout::EventLayout;
pub use ass_layout::Line;
pub use ass_layout::Piece;
pub use ass_layout::Scale;
pub use ass_layout::TextMeasure;
#[cfg(feature = "raster")]
pub use ass_rasterizer::AssRasterizer;
#[cfg(feature = "raster")]
pub use ass_rasterizer::RasterFrame;
#[cfg(feature = "raster")]
pub use ass_rasterizer::RgbaBitmap;
pub use ass_script::AssEvent;
pub use ass_script::AssScript;
pub use ass_script::AssStyle;
pub use ass_tags::AssPiece;
pub use ass_tags::AssTag;
pub use ass_tags::BreakKind;
pub use ass_tags::ClipRect;
pub use ass_tags::ColorSlot;
pub use ass_tags::KaraokeKind;
pub use ass_tags::Point;
pub use ass_tags::TimeSpan;
pub use ass_text::EventClip;
pub use ass_text::Fade;
pub use ass_text::Karaoke;
pub use ass_text::Margins;
pub use ass_text::Placement;
pub use ass_text::Run;
pub use ass_text::RunStyle;
pub use ass_text::StyledEvent;
pub use ass_text::TextItem;
pub use ass_text::Transform;
pub use ass_track::AssTrack;
pub use ass_track::ShownEvent;
pub use ass_transform::Affine;
pub use ass_transform::Rotation;
#[cfg(feature = "raster")]
pub use raster_fonts::FontFaces;
#[cfg(feature = "raster")]
pub use raster_fonts::RasterFonts;
