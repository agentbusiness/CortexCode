//! Cut-outs: the subject of a picture on a transparent ground, with BiRefNet (lite) as ONNX run
//! by ONNX Runtime (`ort`) on the processor. ONNX Runtime is opened at run time from the library
//! the package ships in `ort/` beside the executable ([`runtime`]).
//!
//! Why this and not the picture engine: stable-diffusion.cpp at the vendored commit has no
//! segmentation model (no BiRefNet, BEN2 or other matting network among its model families or
//! its DGL built-ins), so a cut-out needs its own runtime. BiRefNet is MIT-licensed, published as
//! ONNX by onnx-community, and its lite variant (224 MB) runs a 1024-pixel picture in seconds on
//! the processor, so it needs no room beside the language model on the graphics processor. BEN2's
//! base model is the alternative; its ONNX export was not checked here.
//!
//! The model takes 1024x1024 RGB normalised with ImageNet's mean and deviation, and gives one
//! channel per pixel (a logit: the sigmoid of it is how much of the pixel is subject). The mask is
//! scaled back to the picture's size and becomes its alpha channel.

use crate::engine::Pixels;
use crate::pixels;
use image::{DynamicImage, GrayImage, ImageBuffer, Luma, imageops};
use std::path::Path;

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const DEVIATION: [f32; 3] = [0.229, 0.224, 0.225];

fn failed(doing: &str) -> impl Fn(ort::Error) -> String + '_ {
    move |error| format!("the cut-out model failed while {doing} ({error})")
}

/// ONNX Runtime's library as the package ships it: `ort/` beside the executable (`build.rs`).
fn runtime_library() -> Option<std::path::PathBuf> {
    let name = if cfg!(target_os = "macos") { "libonnxruntime.dylib" } else { "libonnxruntime.so" };
    std::env::current_exe().ok()?.parent().map(|dir| dir.join("ort").join(name))
}

/// Open ONNX Runtime once, from the shipped library (`ort` with `load-dynamic` links none).
fn runtime() -> Result<(), String> {
    static OPENED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    OPENED
        .get_or_init(|| {
            let library = runtime_library().filter(|path| path.is_file()).ok_or_else(|| "the cut-out runtime (ONNX Runtime) is not installed with this plugin; install the image plugin again".to_owned())?;
            let builder = ort::init_from(&library).map_err(|error| format!("the cut-out runtime could not be opened ({error})"))?;
            // `false`: an environment was already set up; it is used as it is.
            let _ = builder.commit();
            Ok(())
        })
        .clone()
}

/// The picture with its ground made transparent. Blocking: run it on a blocking thread.
pub fn run(model: &Path, picture: &Pixels, side: u32) -> Result<Pixels, String> {
    runtime()?;
    let side = if side == 0 { 1024 } else { side };
    let threads = std::thread::available_parallelism().map(|count| count.get()).unwrap_or(4).min(8);
    let mut session = ort::session::Session::builder()
        .map_err(failed("starting"))?
        .with_intra_threads(threads)
        .map_err(|error| format!("the cut-out model could not start ({error})"))?
        .commit_from_file(model)
        .map_err(failed("loading"))?;
    let input_name = session.inputs().first().map(|input| input.name().to_owned()).ok_or_else(|| "the cut-out model has no input".to_owned())?;

    let rgb = pixels::resize(&picture.rgb(), side, side)?;
    let plane = (side * side) as usize;
    let mut data = vec![0f32; 3 * plane];
    for (at, pixel) in rgb.data.chunks_exact(3).enumerate() {
        for channel in 0..3 {
            data[channel * plane + at] = (f32::from(pixel[channel]) / 255.0 - MEAN[channel]) / DEVIATION[channel];
        }
    }
    let input = ort::value::Tensor::<f32>::from_array(([1usize, 3, side as usize, side as usize], data)).map_err(failed("taking the picture"))?;
    let outputs = session.run(ort::inputs![input_name.as_str() => input]).map_err(failed("looking at the picture"))?;
    let (shape, values) = outputs[0].try_extract_tensor::<f32>().map_err(failed("reading its answer"))?;
    // [1, 1, side, side], or [1, side, side].
    let dims: Vec<i64> = shape.iter().copied().collect();
    let (height, width) = match dims.as_slice() {
        [.., h, w] if *h > 0 && *w > 0 => (*h as u32, *w as u32),
        _ => return Err(format!("the cut-out model answered in an unexpected shape {dims:?}")),
    };
    if values.len() < (width * height) as usize {
        return Err("the cut-out model answered too little".to_owned());
    }
    let mask: GrayImage = ImageBuffer::from_fn(width, height, |x, y| {
        let logit = values[(y * width + x) as usize];
        let alpha = 1.0 / (1.0 + (-logit).exp());
        Luma([(alpha * 255.0).round().clamp(0.0, 255.0) as u8])
    });
    let mask = imageops::resize(&mask, picture.width, picture.height, imageops::FilterType::Triangle);
    let mut rgba = pixels::to_image(picture)?.to_rgba8();
    for (x, y, pixel) in rgba.enumerate_pixels_mut() {
        pixel.0[3] = mask.get_pixel(x, y).0[0];
    }
    Ok(pixels::from_image(&DynamicImage::ImageRgba8(rgba)))
}
