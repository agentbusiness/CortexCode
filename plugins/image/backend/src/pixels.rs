//! Pictures as files and as pixels: reading, writing PNG, JPEG and WebP, resizing, cropping a
//! region and pasting it back through a soft mask, the sheet that shows a job's pictures side by
//! side. All by code, with the `image` crate (and `webp` for lossy WebP).

use crate::engine::Pixels;
use cc_protocol::contracts::image::Region;
use image::{DynamicImage, GrayImage, ImageBuffer, Luma, Rgb, RgbImage, Rgba, RgbaImage, imageops};
use std::path::Path;

pub fn to_image(pixels: &Pixels) -> Result<DynamicImage, String> {
    match pixels.channels {
        3 => RgbImage::from_raw(pixels.width, pixels.height, pixels.data.clone()).map(DynamicImage::ImageRgb8),
        4 => RgbaImage::from_raw(pixels.width, pixels.height, pixels.data.clone()).map(DynamicImage::ImageRgba8),
        _ => None,
    }
    .ok_or_else(|| "a picture's pixels do not match its size".to_owned())
}

pub fn from_image(image: &DynamicImage) -> Pixels {
    if image.color().has_alpha() {
        let rgba = image.to_rgba8();
        Pixels { width: rgba.width(), height: rgba.height(), channels: 4, data: rgba.into_raw() }
    } else {
        let rgb = image.to_rgb8();
        Pixels { width: rgb.width(), height: rgb.height(), channels: 3, data: rgb.into_raw() }
    }
}

pub fn load(path: &Path) -> Result<Pixels, String> {
    let image = image::open(path).map_err(|error| format!("{} could not be read as a picture ({error})", path.display()))?;
    Ok(from_image(&image))
}

pub fn save_png(path: &Path, pixels: &Pixels) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let partial = path.with_extension("png.part");
    to_image(pixels)?.save_with_format(&partial, image::ImageFormat::Png).map_err(|error| format!("cannot write {}: {error}", partial.display()))?;
    std::fs::rename(&partial, path).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Scaled to `width` by `height` (Lanczos).
pub fn resize(pixels: &Pixels, width: u32, height: u32) -> Result<Pixels, String> {
    if pixels.width == width && pixels.height == height {
        return Ok(pixels.clone());
    }
    let image = to_image(pixels)?;
    Ok(from_image(&image.resize_exact(width.max(1), height.max(1), imageops::FilterType::Lanczos3)))
}

/// Scaled so its longer side is at most `side`.
pub fn fit(pixels: &Pixels, side: u32) -> Result<Pixels, String> {
    let longer = pixels.width.max(pixels.height);
    if longer <= side {
        return Ok(pixels.clone());
    }
    let scale = f64::from(side) / f64::from(longer);
    resize(pixels, ((f64::from(pixels.width) * scale).round() as u32).max(1), ((f64::from(pixels.height) * scale).round() as u32).max(1))
}

/// A small preview written as PNG (the entry shows it while the picture is made).
pub fn save_preview(path: &Path, pixels: &Pixels) -> Result<(), String> {
    save_png(path, &fit(pixels, 384)?)
}

/// JPEG bytes of a view at most `side` pixels on its longer side.
pub fn jpeg(pixels: &Pixels, side: u32) -> Result<(Vec<u8>, u32, u32), String> {
    let small = fit(&pixels.rgb(), side)?;
    let mut out = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    to_image(&small)?.write_with_encoder(encoder).map_err(|error| format!("the view could not be made ({error})"))?;
    Ok((out.into_inner(), small.width, small.height))
}

/// Lossy WebP bytes (alpha kept when the picture has it).
pub fn webp(pixels: &Pixels, quality: f32) -> Vec<u8> {
    let encoder = if pixels.channels == 4 {
        webp::Encoder::from_rgba(&pixels.data, pixels.width, pixels.height)
    } else {
        webp::Encoder::from_rgb(&pixels.data, pixels.width, pixels.height)
    };
    encoder.encode(quality).to_vec()
}

/// PNG bytes.
pub fn png_bytes(pixels: &Pixels) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    to_image(pixels)?.write_to(&mut out, image::ImageFormat::Png).map_err(|error| format!("the picture could not be written ({error})"))?;
    Ok(out.into_inner())
}

/// An ICO file holding the picture at each of `sizes` (square).
pub fn ico(pixels: &Pixels, sizes: &[u32]) -> Result<Vec<u8>, String> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let mut frames = Vec::new();
    for side in sizes {
        let small = resize(&square(pixels)?, *side, *side)?;
        let rgba = to_image(&small)?.to_rgba8();
        let frame = IcoFrame::as_png(rgba.as_raw(), *side, *side, image::ExtendedColorType::Rgba8).map_err(|error| format!("an icon size could not be made ({error})"))?;
        frames.push(frame);
    }
    let mut out = Vec::new();
    IcoEncoder::new(&mut out).encode_images(&frames).map_err(|error| format!("the favicon could not be written ({error})"))?;
    Ok(out)
}

/// The middle square of the picture.
pub fn square(pixels: &Pixels) -> Result<Pixels, String> {
    let side = pixels.width.min(pixels.height);
    crop(pixels, (pixels.width - side) / 2, (pixels.height - side) / 2, side, side)
}

/// The picture scaled to cover `width` by `height` and cut to it from the middle.
pub fn cover(pixels: &Pixels, width: u32, height: u32) -> Result<Pixels, String> {
    let scale = (f64::from(width) / f64::from(pixels.width)).max(f64::from(height) / f64::from(pixels.height));
    let scaled_w = ((f64::from(pixels.width) * scale).ceil() as u32).max(width);
    let scaled_h = ((f64::from(pixels.height) * scale).ceil() as u32).max(height);
    let scaled = resize(pixels, scaled_w, scaled_h)?;
    crop(&scaled, (scaled_w - width) / 2, (scaled_h - height) / 2, width, height)
}

/// The picture inside a square of `side`, its longer side `inner` of it, on `ground`.
pub fn padded(pixels: &Pixels, side: u32, inner: f64, ground: [u8; 4]) -> Result<Pixels, String> {
    let target = (f64::from(side) * inner).round().max(1.0);
    let scale = target / f64::from(pixels.width.max(pixels.height).max(1));
    let width = ((f64::from(pixels.width) * scale).round() as u32).clamp(1, side);
    let height = ((f64::from(pixels.height) * scale).round() as u32).clamp(1, side);
    let fitted = resize(pixels, width, height)?;
    let mut canvas = RgbaImage::from_pixel(side, side, Rgba(ground));
    let top = to_image(&fitted)?.to_rgba8();
    imageops::overlay(&mut canvas, &top, i64::from((side - width) / 2), i64::from((side - height) / 2));
    Ok(from_image(&DynamicImage::ImageRgba8(canvas)))
}

/// The average colour of the picture's outer edge (a ground for padded icons).
pub fn edge_colour(pixels: &Pixels) -> [u8; 4] {
    let rgb = pixels.rgb();
    let (w, h) = (rgb.width as usize, rgb.height as usize);
    if w == 0 || h == 0 {
        return [255, 255, 255, 255];
    }
    let mut sum = [0u64; 3];
    let mut count = 0u64;
    let mut add = |x: usize, y: usize| {
        let at = (y * w + x) * 3;
        for channel in 0..3 {
            sum[channel] += u64::from(rgb.data[at + channel]);
        }
        count += 1;
    };
    for x in 0..w {
        add(x, 0);
        add(x, h - 1);
    }
    for y in 0..h {
        add(0, y);
        add(w - 1, y);
    }
    [(sum[0] / count) as u8, (sum[1] / count) as u8, (sum[2] / count) as u8, 255]
}

pub fn crop(pixels: &Pixels, x: u32, y: u32, width: u32, height: u32) -> Result<Pixels, String> {
    let image = to_image(pixels)?;
    Ok(from_image(&image.crop_imm(x, y, width.max(1), height.max(1))))
}

/// A box in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// A region as fractions, as pixels of a `width` by `height` picture (clamped inside it).
pub fn area_of(region: &Region, width: u32, height: u32) -> Area {
    let clamp = |value: f64| value.clamp(0.0, 1.0);
    let (x0, y0) = (clamp(region.x), clamp(region.y));
    let (x1, y1) = (clamp(region.x + region.w.max(0.0)), clamp(region.y + region.h.max(0.0)));
    let x = (x0 * f64::from(width)).floor() as u32;
    let y = (y0 * f64::from(height)).floor() as u32;
    let w = (((x1 - x0) * f64::from(width)).ceil() as u32).max(1).min(width - x.min(width - 1));
    let h = (((y1 - y0) * f64::from(height)).ceil() as u32).max(1).min(height - y.min(height - 1));
    Area { x: x.min(width - 1), y: y.min(height - 1), w, h }
}

/// `area` grown by `margin` of its size on each side, inside the picture: the edit sees what is
/// around the region, so what it makes fits in.
pub fn grown(area: Area, margin: f64, width: u32, height: u32) -> Area {
    let dx = (f64::from(area.w) * margin).round() as u32;
    let dy = (f64::from(area.h) * margin).round() as u32;
    let x = area.x.saturating_sub(dx);
    let y = area.y.saturating_sub(dy);
    let right = (area.x + area.w + dx).min(width);
    let bottom = (area.y + area.h + dy).min(height);
    Area { x, y, w: (right - x).max(1), h: (bottom - y).max(1) }
}

/// The size an edit is made at: the area's shape, its longer side at most `side`, both sides
/// multiples of 16 (what the models take).
pub fn model_size(width: u32, height: u32, side: u32) -> (u32, u32) {
    let longer = width.max(height).max(1);
    let scale = (f64::from(side) / f64::from(longer)).min(1.0);
    let round = |value: f64| (((value / 16.0).round() as u32).max(4)) * 16;
    (round(f64::from(width) * scale), round(f64::from(height) * scale))
}

/// A brushed mask (white: change) at the picture's size, as one value per pixel.
pub fn mask(path: &Path, width: u32, height: u32) -> Result<GrayImage, String> {
    let image = image::open(path).map_err(|error| format!("the brushed mask could not be read ({error})"))?;
    let gray = if image.color().has_alpha() {
        // A brush drawn on a transparent layer: the strokes are where it is opaque.
        let rgba = image.to_rgba8();
        ImageBuffer::from_fn(rgba.width(), rgba.height(), |x, y| {
            let Rgba([r, g, b, a]) = *rgba.get_pixel(x, y);
            let light = ((u32::from(r) + u32::from(g) + u32::from(b)) / 3) as u8;
            Luma([if a > 16 { a.max(light) } else { 0 }])
        })
    } else {
        image.to_luma8()
    };
    Ok(imageops::resize(&gray, width, height, imageops::FilterType::Triangle))
}

/// The box around a mask's white part; None when it has none.
pub fn mask_area(mask: &GrayImage) -> Option<Area> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, Luma([value])) in mask.enumerate_pixels() {
        if *value > 127 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    (x0 != u32::MAX).then(|| Area { x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1 })
}

/// A mask that is the whole of `area` (a region), soft at its border.
pub fn box_mask(width: u32, height: u32, area: Area) -> GrayImage {
    ImageBuffer::from_fn(width, height, |x, y| Luma([if x >= area.x && x < area.x + area.w && y >= area.y && y < area.y + area.h { 255 } else { 0 }]))
}

/// `patch` (covering `at` of `base`) pasted into `base` where `mask` is white, the mask's edge
/// softened by `feather` pixels so the seam does not show.
pub fn paste(base: &Pixels, patch: &Pixels, at: Area, mask: &GrayImage, feather: f32) -> Result<Pixels, String> {
    let patch = resize(patch, at.w, at.h)?;
    let soft = if feather > 0.0 { imageops::blur(mask, feather) } else { mask.clone() };
    let base_rgba = to_image(base)?.to_rgba8();
    let patch_rgba = to_image(&patch)?.to_rgba8();
    let mut out = base_rgba.clone();
    for py in 0..at.h {
        for px in 0..at.w {
            let (x, y) = (at.x + px, at.y + py);
            if x >= out.width() || y >= out.height() {
                continue;
            }
            let weight = f32::from(soft.get_pixel(x, y).0[0]) / 255.0;
            if weight <= 0.0 {
                continue;
            }
            let Rgba(new) = *patch_rgba.get_pixel(px, py);
            let Rgba(old) = *base_rgba.get_pixel(x, y);
            let mix = |a: u8, b: u8| (f32::from(a) * (1.0 - weight) + f32::from(b) * weight).round() as u8;
            out.put_pixel(x, y, Rgba([mix(old[0], new[0]), mix(old[1], new[1]), mix(old[2], new[2]), mix(old[3], new[3])]));
        }
    }
    let out = DynamicImage::ImageRgba8(out);
    Ok(if base.channels == 3 { from_image(&DynamicImage::ImageRgb8(out.to_rgb8())) } else { from_image(&out) })
}

/// The pictures side by side, two per row, each at most `cell` pixels: one picture the model
/// reads in order (left to right, then top to bottom).
pub fn sheet(pictures: &[Pixels], cell: u32) -> Result<Pixels, String> {
    let columns = if pictures.len() <= 1 { 1 } else { 2 };
    let rows = pictures.len().div_ceil(columns).max(1) as u32;
    let gap = 8u32;
    let cells: Vec<Pixels> = pictures.iter().map(|picture| fit(&picture.rgb(), cell)).collect::<Result<_, _>>()?;
    let cell_w = cells.iter().map(|cell| cell.width).max().unwrap_or(cell);
    let cell_h = cells.iter().map(|cell| cell.height).max().unwrap_or(cell);
    let width = cell_w * columns as u32 + gap * (columns as u32 + 1);
    let height = cell_h * rows + gap * (rows + 1);
    let mut canvas = RgbImage::from_pixel(width, height, Rgb([255, 255, 255]));
    for (at, picture) in cells.iter().enumerate() {
        let column = (at % columns) as u32;
        let row = (at / columns) as u32;
        let x = gap + column * (cell_w + gap) + (cell_w - picture.width) / 2;
        let y = gap + row * (cell_h + gap) + (cell_h - picture.height) / 2;
        let image = to_image(picture)?.to_rgb8();
        imageops::overlay(&mut canvas, &image, i64::from(x), i64::from(y));
    }
    Ok(from_image(&DynamicImage::ImageRgb8(canvas)))
}

/// The width and height of a picture file, read from its header.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    image::image_dimensions(path).ok()
}
