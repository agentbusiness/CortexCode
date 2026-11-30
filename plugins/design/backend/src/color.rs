//! Colours as the browser reports them (`rgb(...)`, `rgba(...)`, `color(srgb ...)`, hex) and how
//! far apart two of them look: CIEDE2000 over CIELAB (D65).

/// Red, green, blue (0 to 255) and alpha (0 to 1).
pub type Rgba = [f64; 4];

fn hex_digit(byte: u8) -> Option<f64> {
    (byte as char).to_digit(16).map(f64::from)
}

fn hex(text: &str) -> Option<Rgba> {
    let digits: Vec<f64> = text.bytes().map(hex_digit).collect::<Option<_>>()?;
    match digits.len() {
        3 | 4 => {
            let channel = |at: usize| digits[at] * 17.0;
            Some([channel(0), channel(1), channel(2), if digits.len() == 4 { channel(3) / 255.0 } else { 1.0 }])
        }
        6 | 8 => {
            let channel = |at: usize| digits[at * 2] * 16.0 + digits[at * 2 + 1];
            Some([channel(0), channel(1), channel(2), if digits.len() == 8 { channel(3) / 255.0 } else { 1.0 }])
        }
        _ => None,
    }
}

/// A number with an optional `%`: the value, and whether it was a percentage.
fn number(text: &str) -> Option<(f64, bool)> {
    match text.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f64>().ok().map(|value| (value, true)),
        None => text.parse::<f64>().ok().map(|value| (value, false)),
    }
}

/// The arguments of a colour function: split at commas, slashes and spaces.
fn arguments(inner: &str) -> Vec<&str> {
    inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|part| !part.is_empty()).collect()
}

fn alpha(argument: Option<&&str>) -> Option<f64> {
    match argument {
        None => Some(1.0),
        Some(text) => number(text).map(|(value, percent)| if percent { value / 100.0 } else { value }).map(|value| value.clamp(0.0, 1.0)),
    }
}

/// A CSS colour as the browser computes it; None for anything else (a gradient, a keyword).
pub fn parse(text: &str) -> Option<Rgba> {
    let text = text.trim().to_ascii_lowercase();
    match text.as_str() {
        "transparent" => return Some([0.0, 0.0, 0.0, 0.0]),
        "black" => return Some([0.0, 0.0, 0.0, 1.0]),
        "white" => return Some([255.0, 255.0, 255.0, 1.0]),
        _ => {}
    }
    if let Some(digits) = text.strip_prefix('#') {
        return hex(digits);
    }
    let inner = text.strip_suffix(')')?;
    if let Some(inner) = inner.strip_prefix("rgba(").or_else(|| inner.strip_prefix("rgb(")) {
        let parts = arguments(inner);
        if parts.len() < 3 {
            return None;
        }
        let channel = |at: usize| number(parts[at]).map(|(value, percent)| if percent { value * 2.55 } else { value }).map(|value| value.clamp(0.0, 255.0));
        return Some([channel(0)?, channel(1)?, channel(2)?, alpha(parts.get(3))?]);
    }
    if let Some(inner) = inner.strip_prefix("color(") {
        let parts = arguments(inner);
        if parts.len() < 4 || !matches!(parts[0], "srgb" | "display-p3") {
            return None;
        }
        let channel = |at: usize| number(parts[at]).map(|(value, percent)| if percent { value * 2.55 } else { value * 255.0 }).map(|value| value.clamp(0.0, 255.0));
        return Some([channel(1)?, channel(2)?, channel(3)?, alpha(parts.get(4))?]);
    }
    None
}

fn lab(color: Rgba) -> [f64; 3] {
    let linear = |channel: f64| {
        let channel = channel / 255.0;
        if channel <= 0.04045 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (linear(color[0]), linear(color[1]), linear(color[2]));
    let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b;
    let z = (0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b) / 1.088_83;
    let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn hue(b: f64, a: f64) -> f64 {
    if a == 0.0 && b == 0.0 {
        return 0.0;
    }
    let degrees = b.atan2(a).to_degrees();
    if degrees < 0.0 { degrees + 360.0 } else { degrees }
}

/// CIEDE2000 between two opaque colours.
fn ciede2000(first: [f64; 3], second: [f64; 3]) -> f64 {
    let [l1, a1, b1] = first;
    let [l2, a2, b2] = second;
    let pow7 = |value: f64| value.powi(7);
    let c_mean = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - (pow7(c_mean) / (pow7(c_mean) + pow7(25.0))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let dl = l2 - l1;
    let dc = c2p - c1p;
    let dh_angle = if c1p * c2p == 0.0 {
        0.0
    } else {
        let difference = h2p - h1p;
        if difference > 180.0 {
            difference - 360.0
        } else if difference < -180.0 {
            difference + 360.0
        } else {
            difference
        }
    };
    let dh = 2.0 * (c1p * c2p).sqrt() * (dh_angle / 2.0).to_radians().sin();
    let l_mean = (l1 + l2) / 2.0;
    let cp_mean = (c1p + c2p) / 2.0;
    let h_mean = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * (h_mean - 30.0).to_radians().cos() + 0.24 * (2.0 * h_mean).to_radians().cos() + 0.32 * (3.0 * h_mean + 6.0).to_radians().cos()
        - 0.20 * (4.0 * h_mean - 63.0).to_radians().cos();
    let d_theta = 30.0 * (-((h_mean - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (pow7(cp_mean) / (pow7(cp_mean) + pow7(25.0))).sqrt();
    let sl = 1.0 + 0.015 * (l_mean - 50.0).powi(2) / (20.0 + (l_mean - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cp_mean;
    let sh = 1.0 + 0.015 * cp_mean * t;
    let rt = -(2.0 * d_theta).to_radians().sin() * rc;
    ((dl / sl).powi(2) + (dc / sc).powi(2) + (dh / sh).powi(2) + rt * (dc / sc) * (dh / sh)).max(0.0).sqrt()
}

/// How far apart two colours look. Two fully transparent colours are the same; a difference in
/// opacity counts as much as the same difference in lightness (0.01 of alpha as one unit).
pub fn difference(first: Rgba, second: Rgba) -> f64 {
    if first[3] == 0.0 && second[3] == 0.0 {
        return 0.0;
    }
    let opacity = (first[3] - second[3]).abs() * 100.0;
    if first[3] == 0.0 || second[3] == 0.0 {
        return opacity;
    }
    ciede2000(lab(first), lab(second)).max(opacity)
}
