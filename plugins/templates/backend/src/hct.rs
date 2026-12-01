//! Palettes from one colour: the HCT colour space (hue, chroma, tone) and tonal palettes of
//! Material Color Utilities (Apache-2.0, Google; credited in `NOTICE`), written again in Rust.
//!
//! - CAM16 under the default viewing conditions gives a colour's hue and chroma; its tone is
//!   CIE L*.
//! - A colour is solved back from hue, chroma and tone by MCU's `findResultByJ` iteration (Newton
//!   steps on J until the colour's Y matches the tone). A colour outside sRGB at that chroma takes
//!   the largest chroma that stays inside, found by bisection (MCU walks the gamut's edge exactly;
//!   this keeps hue and tone and gives up a little chroma at the edge, which a palette never sees).
//! - The matrices of the solver are built here from the standard ones (sRGB to XYZ, CAM16's M16)
//!   and the viewing conditions, not copied as numbers.
//!
//! The scheme maps MCU's core palette (primary at chroma 48 or more, neutral at 4, neutral variant
//! at 8, error at hue 25 chroma 84) onto the design tokens the mockups use.

use cc_protocol::contracts::templates::TokenValue;
use std::f64::consts::PI;
use std::sync::OnceLock;

const SRGB_TO_XYZ: [[f64; 3]; 3] = [[0.41233895, 0.35762064, 0.18051042], [0.2126, 0.7152, 0.0722], [0.01932141, 0.11916382, 0.95034478]];
const M16: [[f64; 3]; 3] = [[0.401288, 0.650173, -0.051461], [-0.250268, 1.204414, 0.045854], [-0.002079, 0.048952, 0.953127]];
const WHITE: [f64; 3] = [95.047, 100.0, 108.883];

fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2], m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2], m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2]]
}

fn matmul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn inverse(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let inv = 1.0 / det;
    [
        [(m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv, (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv, (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv],
        [(m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv, (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv, (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv],
        [(m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv, (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv, (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv],
    ]
}

fn lab_f(t: f64) -> f64 {
    let e = 216.0 / 24389.0;
    let kappa = 24389.0 / 27.0;
    if t > e { t.cbrt() } else { (kappa * t + 16.0) / 116.0 }
}

fn lab_inv_f(ft: f64) -> f64 {
    let e = 216.0 / 24389.0;
    let kappa = 24389.0 / 27.0;
    let ft3 = ft * ft * ft;
    if ft3 > e { ft3 } else { (116.0 * ft - 16.0) / kappa }
}

/// Y (0..100) of an L*.
pub fn y_from_lstar(lstar: f64) -> f64 {
    100.0 * lab_inv_f((lstar + 16.0) / 116.0)
}

/// L* of a Y (0..100).
pub fn lstar_from_y(y: f64) -> f64 {
    116.0 * lab_f(y / 100.0) - 16.0
}

fn linearized(component: u8) -> f64 {
    let normalized = component as f64 / 255.0;
    let linear = if normalized <= 0.040449936 { normalized / 12.92 } else { ((normalized + 0.055) / 1.055).powf(2.4) };
    linear * 100.0
}

fn delinearized(component: f64) -> u8 {
    let normalized = (component / 100.0).clamp(0.0, 1.0);
    let encoded = if normalized <= 0.0031308 { normalized * 12.92 } else { 1.055 * normalized.powf(1.0 / 2.4) - 0.055 };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

/// The default viewing conditions of MCU and what the solver derives from them.
struct Viewing {
    n: f64,
    aw: f64,
    nbb: f64,
    ncb: f64,
    c: f64,
    nc: f64,
    fl: f64,
    z: f64,
    rgb_d: [f64; 3],
    /// The discounted, FL-scaled cone responses back to linear sRGB (0..100).
    linrgb_from_scaled: [[f64; 3]; 3],
}

fn viewing() -> &'static Viewing {
    static VIEWING: OnceLock<Viewing> = OnceLock::new();
    VIEWING.get_or_init(|| {
        let adapting_luminance = (200.0 / PI) * y_from_lstar(50.0) / 100.0;
        let background_lstar = 50.0f64;
        let surround = 2.0f64;
        let rgb_w = mul(&M16, WHITE);
        let f = 0.8 + surround / 10.0;
        let c = if f >= 0.9 { 0.59 + (0.69 - 0.59) * ((f - 0.9) * 10.0) } else { 0.525 + (0.59 - 0.525) * ((f - 0.8) * 10.0) };
        let d = (f * (1.0 - (1.0 / 3.6) * ((-adapting_luminance - 42.0) / 92.0).exp())).clamp(0.0, 1.0);
        let nc = f;
        let rgb_d = [d * (100.0 / rgb_w[0]) + 1.0 - d, d * (100.0 / rgb_w[1]) + 1.0 - d, d * (100.0 / rgb_w[2]) + 1.0 - d];
        let k = 1.0 / (5.0 * adapting_luminance + 1.0);
        let k4 = k * k * k * k;
        let k4f = 1.0 - k4;
        let fl = k4 * adapting_luminance + 0.1 * k4f * k4f * (5.0 * adapting_luminance).cbrt();
        let n = y_from_lstar(background_lstar) / WHITE[1];
        let z = 1.48 + n.sqrt();
        let nbb = 0.725 / n.powf(0.2);
        let ncb = nbb;
        let factors = [0, 1, 2].map(|i| (fl * rgb_d[i] * rgb_w[i] / 100.0).powf(0.42));
        let rgb_a = factors.map(|factor| 400.0 * factor / (factor + 27.13));
        let aw = (2.0 * rgb_a[0] + rgb_a[1] + 0.05 * rgb_a[2]) * nbb;
        let scale = [[fl / 100.0 * rgb_d[0], 0.0, 0.0], [0.0, fl / 100.0 * rgb_d[1], 0.0], [0.0, 0.0, fl / 100.0 * rgb_d[2]]];
        let scaled_from_linrgb = matmul(&scale, &matmul(&M16, &SRGB_TO_XYZ));
        let linrgb_from_scaled = inverse(&scaled_from_linrgb);
        Viewing { n, aw, nbb, ncb, c, nc, fl, z, rgb_d, linrgb_from_scaled }
    })
}

/// A colour in HCT.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hct {
    pub hue: f64,
    pub chroma: f64,
    pub tone: f64,
}

/// `#rrggbb` (or `rrggbb`, or `#rgb`) as its three bytes.
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim().trim_start_matches('#');
    if !hex.is_ascii() {
        return None;
    }
    let full: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_owned(),
        _ => return None,
    };
    let byte = |at: usize| u8::from_str_radix(&full[at..at + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

pub fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

impl Hct {
    /// CAM16 hue and chroma, and L* as tone.
    pub fn from_rgb(rgb: [u8; 3]) -> Hct {
        let vc = viewing();
        let lin = rgb.map(linearized);
        let xyz = mul(&SRGB_TO_XYZ, lin);
        let cone = mul(&M16, xyz);
        let adapted = [0, 1, 2].map(|i| {
            let d = vc.rgb_d[i] * cone[i];
            let af = (vc.fl * d.abs() / 100.0).powf(0.42);
            d.signum() * 400.0 * af / (af + 27.13)
        });
        let [r_a, g_a, b_a] = adapted;
        let a = (11.0 * r_a - 12.0 * g_a + b_a) / 11.0;
        let b = (r_a + g_a - 2.0 * b_a) / 9.0;
        let u = (20.0 * r_a + 20.0 * g_a + 21.0 * b_a) / 20.0;
        let p2 = (40.0 * r_a + 20.0 * g_a + b_a) / 20.0;
        let mut hue = b.atan2(a).to_degrees();
        if hue < 0.0 {
            hue += 360.0;
        }
        if hue >= 360.0 {
            hue -= 360.0;
        }
        let ac = p2 * vc.nbb;
        let j = 100.0 * (ac / vc.aw).max(0.0).powf(vc.c * vc.z);
        let hue_prime = if hue < 20.14 { hue + 360.0 } else { hue };
        let e_hue = 0.25 * ((hue_prime.to_radians() + 2.0).cos() + 3.8);
        let p1 = 50000.0 / 13.0 * e_hue * vc.nc * vc.ncb;
        let t = p1 * a.hypot(b) / (u + 0.305);
        let alpha = (1.64 - 0.29f64.powf(vc.n)).powf(0.73) * t.max(0.0).powf(0.9);
        let chroma = alpha * (j / 100.0).sqrt();
        Hct { hue, chroma, tone: lstar_from_y(xyz[1]) }
    }

}

/// MCU's `findResultByJ`: the linear RGB of a hue (radians), chroma and Y, or None when it falls
/// outside sRGB.
fn by_j(hue_radians: f64, chroma: f64, y: f64) -> Option<[f64; 3]> {
    let vc = viewing();
    let mut j = y.sqrt() * 11.0;
    let t_inner = 1.0 / (1.64 - 0.29f64.powf(vc.n)).powf(0.73);
    let e_hue = 0.25 * ((hue_radians + 2.0).cos() + 3.8);
    let p1 = e_hue * (50000.0 / 13.0) * vc.nc * vc.ncb;
    let (h_sin, h_cos) = hue_radians.sin_cos();
    for round in 0..5 {
        let j_normalized = j / 100.0;
        let alpha = if chroma == 0.0 || j == 0.0 { 0.0 } else { chroma / j_normalized.sqrt() };
        let t = (alpha * t_inner).powf(1.0 / 0.9);
        let ac = vc.aw * j_normalized.powf(1.0 / vc.c / vc.z);
        let p2 = ac / vc.nbb;
        let gamma = 23.0 * (p2 + 0.305) * t / (23.0 * p1 + 11.0 * t * h_cos + 108.0 * t * h_sin);
        let a = gamma * h_cos;
        let b = gamma * h_sin;
        let r_a = (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0;
        let g_a = (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0;
        let b_a = (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0;
        let scaled = [r_a, g_a, b_a].map(|adapted| {
            let abs = adapted.abs();
            let base = (27.13 * abs / (400.0 - abs)).max(0.0);
            adapted.signum() * base.powf(1.0 / 0.42)
        });
        let lin = mul(&vc.linrgb_from_scaled, scaled);
        if lin.iter().any(|c| *c < 0.0) {
            return None;
        }
        let fnj = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
        if fnj <= 0.0 {
            return None;
        }
        if round == 4 || (fnj - y).abs() < 0.002 {
            if lin.iter().any(|c| *c > 100.01) {
                return None;
            }
            return Some(lin);
        }
        j -= (fnj - y) * j / (2.0 * fnj);
    }
    None
}

fn gray(tone: f64) -> [u8; 3] {
    let y = y_from_lstar(tone);
    let v = delinearized(y);
    [v, v, v]
}

fn solve(hue: f64, chroma: f64, tone: f64) -> [u8; 3] {
    if chroma < 0.0001 || tone < 0.0001 || tone > 99.9999 {
        return gray(tone.clamp(0.0, 100.0));
    }
    let hue_radians = hue.rem_euclid(360.0).to_radians();
    let y = y_from_lstar(tone);
    if let Some(lin) = by_j(hue_radians, chroma, y) {
        return lin.map(delinearized);
    }
    // The largest chroma sRGB holds at this hue and tone.
    let (mut low, mut high) = (0.0, chroma);
    let mut best: Option<[f64; 3]> = None;
    for _ in 0..18 {
        let middle = (low + high) / 2.0;
        match by_j(hue_radians, middle, y) {
            Some(lin) => {
                best = Some(lin);
                low = middle;
            }
            None => high = middle,
        }
    }
    best.map(|lin| lin.map(delinearized)).unwrap_or_else(|| gray(tone))
}

/// One hue and chroma at any tone.
#[derive(Debug, Clone, Copy)]
pub struct Tonal {
    pub hue: f64,
    pub chroma: f64,
}

impl Tonal {
    pub fn tone(&self, tone: f64) -> String {
        hex(solve(self.hue, self.chroma, tone))
    }
}

/// The design tokens of a palette from one colour: `(light, dark)`.
pub fn palette_from(rgb: [u8; 3]) -> (Vec<TokenValue>, Vec<TokenValue>) {
    let seed = Hct::from_rgb(rgb);
    let primary = Tonal { hue: seed.hue, chroma: seed.chroma.max(48.0) };
    let neutral = Tonal { hue: seed.hue, chroma: 4.0 };
    let variant = Tonal { hue: seed.hue, chroma: 8.0 };
    let error = Tonal { hue: 25.0, chroma: 84.0 };
    let success = Tonal { hue: 145.0, chroma: 48.0 };
    let warning = Tonal { hue: 75.0, chroma: 60.0 };
    let color = |name: &str, value: String| TokenValue { name: format!("--{name}"), value, kind: "color".to_owned() };
    let light = vec![
        color("background", neutral.tone(98.0)),
        color("surface", neutral.tone(100.0)),
        color("surface-2", neutral.tone(95.0)),
        color("text", neutral.tone(10.0)),
        color("muted", variant.tone(40.0)),
        color("border", variant.tone(86.0)),
        color("accent", primary.tone(40.0)),
        color("accent-text", primary.tone(100.0)),
        color("accent-soft", primary.tone(92.0)),
        color("success", success.tone(40.0)),
        color("warning", warning.tone(45.0)),
        color("danger", error.tone(40.0)),
        color("shadow-color", neutral.tone(10.0)),
    ];
    let dark = vec![
        color("background", neutral.tone(6.0)),
        color("surface", neutral.tone(12.0)),
        color("surface-2", neutral.tone(17.0)),
        color("text", neutral.tone(92.0)),
        color("muted", variant.tone(72.0)),
        color("border", variant.tone(26.0)),
        color("accent", primary.tone(80.0)),
        color("accent-text", primary.tone(20.0)),
        color("accent-soft", primary.tone(25.0)),
        color("success", success.tone(78.0)),
        color("warning", warning.tone(80.0)),
        color("danger", error.tone(80.0)),
        color("shadow-color", neutral.tone(0.0)),
    ];
    (light, dark)
}
