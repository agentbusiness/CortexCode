//! A picture traced as SVG with `vtracer` (MIT or Apache-2.0): flat colour regions fitted with
//! curves. A picture with few colours (an icon, a logo, a drawing) traces cleanly; a photograph
//! becomes a poster-like drawing. The picture is scaled to at most 1024 pixels first: tracing time
//! grows with the pixels and the curves gain nothing from more.

use crate::engine::Pixels;
use crate::pixels;

/// The SVG text. Blocking: run it on a blocking thread.
pub fn run(picture: &Pixels) -> Result<String, String> {
    let small = pixels::fit(picture, 1024)?;
    let rgba = pixels::to_image(&small)?.to_rgba8();
    let image = vtracer::ColorImage { pixels: rgba.into_raw(), width: small.width as usize, height: small.height as usize };
    let config = vtracer::Config::from_preset(vtracer::Preset::Poster);
    let pipeline = config.build().map_err(|error| format!("the tracing could not start ({error})"))?;
    pipeline.to_svg(&image).map_err(|error| format!("the picture could not be traced ({error})"))
}
