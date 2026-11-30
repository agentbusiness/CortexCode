//! A Figma file (`.fig`), or what Figma puts on the clipboard, as screens of real HTML and CSS.
//!
//! A `.fig` file is a zip that holds `canvas.fig` (and the file's images under `images/`); an
//! older one is that `canvas.fig` alone. Figma's clipboard HTML carries the same bytes as base64
//! between `(figma)` and `(/figma)`. `canvas.fig` is "fig-kiwi": after the eight letters and a
//! version come chunks, each a length and that many bytes, compressed with deflate or zstd. The
//! first chunk is a schema in Kiwi's own binary form (the names and types of every field), the
//! second a message written to that schema. Nothing about Figma's fields is built in here beyond
//! their names: the schema in the file says how to read the file.
//!
//! The message's `nodeChanges` are the document's nodes, each with the node it stands in. Every
//! top-level frame of every page becomes one screen:
//!
//! - frames, groups, rectangles, ellipses and lines: boxes; a frame with auto layout is a flex
//!   row or column with its spacing, padding and alignment, any other holds its children at
//!   their own place;
//! - text with its font, size, weight, line height, spacing, alignment and colour;
//! - vector shapes (vectors, stars, polygons, boolean operations) as inline SVG, from the
//!   outlines the file holds;
//! - solid, gradient and image fills, strokes, corner radii, shadows, blurs, opacity;
//! - an instance as its component's tree with the instance's overrides; every component as a
//!   part of the project.
//!
//! What has no form in HTML is left out and said (widgets, connectors, sticky notes, slices,
//! shapes without an outline).

use crate::html::{escape_attr, escape_text};
use crate::pen::{Converted, ConvertedScreen};
use cc_protocol::contracts::design::Part;
use cc_protocol::RpcError;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;

// ---- Kiwi ----

/// A decoded Kiwi value.
#[derive(Debug, Clone)]
enum K {
    Bool(bool),
    Num(f64),
    Text(String),
    Bytes(Vec<u8>),
    List(Vec<K>),
    Map(HashMap<String, K>),
}

impl K {
    fn get(&self, name: &str) -> Option<&K> {
        match self {
            K::Map(fields) => fields.get(name),
            _ => None,
        }
    }

    fn text(&self) -> Option<&str> {
        match self {
            K::Text(text) => Some(text),
            _ => None,
        }
    }

    fn num(&self) -> Option<f64> {
        match self {
            K::Num(number) => Some(*number),
            _ => None,
        }
    }

    fn flag(&self) -> Option<bool> {
        match self {
            K::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    fn list(&self) -> &[K] {
        match self {
            K::List(items) => items,
            _ => &[],
        }
    }
}

struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bytes<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let byte = *self.data.get(self.at).ok_or("the data ends in the middle of a value")?;
        self.at += 1;
        Ok(byte)
    }

    fn var_uint(&mut self) -> Result<u32, String> {
        let mut value = 0u32;
        let mut shift = 0;
        loop {
            let byte = self.byte()?;
            value |= u32::from(byte & 127).checked_shl(shift).unwrap_or(0);
            shift += 7;
            if byte & 128 == 0 || shift >= 35 {
                return Ok(value);
            }
        }
    }

    fn var_int(&mut self) -> Result<i32, String> {
        let value = self.var_uint()?;
        Ok(if value & 1 == 1 { !(value >> 1) as i32 } else { (value >> 1) as i32 })
    }

    fn var_uint64(&mut self) -> Result<u64, String> {
        let mut value = 0u64;
        let mut shift = 0;
        loop {
            let byte = self.byte()?;
            // The ninth byte carries eight bits.
            if byte & 128 == 0 || shift >= 56 {
                return Ok(value | (u64::from(byte) << shift));
            }
            value |= u64::from(byte & 127) << shift;
            shift += 7;
        }
    }

    /// Kiwi's float: one zero byte for 0, else four bytes with the bits rotated.
    fn float(&mut self) -> Result<f64, String> {
        if self.data.get(self.at) == Some(&0) {
            self.at += 1;
            return Ok(0.0);
        }
        let raw = self.data.get(self.at..self.at + 4).ok_or("the data ends in the middle of a number")?;
        self.at += 4;
        let bits = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        Ok(f64::from(f32::from_bits((bits << 23) | (bits >> 9))))
    }

    fn string(&mut self) -> Result<String, String> {
        let start = self.at;
        while *self.data.get(self.at).ok_or("the data ends in the middle of a text")? != 0 {
            self.at += 1;
        }
        let text = String::from_utf8_lossy(&self.data[start..self.at]).into_owned();
        self.at += 1;
        Ok(text)
    }
}

struct Field {
    name: String,
    /// Below zero: a built-in type (`-1` bool, `-2` byte, `-3` int, `-4` uint, `-5` float,
    /// `-6` string, `-7` int64, `-8` uint64); else the place of a definition.
    kind: i32,
    array: bool,
    /// A message field's number; an enum value's number.
    value: u32,
}

struct Definition {
    name: String,
    /// 0 enum, 1 struct, 2 message.
    kind: u8,
    fields: Vec<Field>,
}

fn schema(data: &[u8]) -> Result<Vec<Definition>, String> {
    let mut bytes = Bytes { data, at: 0 };
    let count = bytes.var_uint()?;
    let mut definitions = Vec::new();
    for _ in 0..count {
        let name = bytes.string()?;
        let kind = bytes.byte()?;
        let field_count = bytes.var_uint()?;
        let mut fields = Vec::new();
        for _ in 0..field_count {
            fields.push(Field { name: bytes.string()?, kind: bytes.var_int()?, array: bytes.byte()? & 1 == 1, value: bytes.var_uint()? });
        }
        definitions.push(Definition { name, kind, fields });
    }
    Ok(definitions)
}

fn value(bytes: &mut Bytes, definitions: &[Definition], kind: i32, depth: usize) -> Result<K, String> {
    if depth > 200 {
        return Err("the data is nested deeper than a design is".to_owned());
    }
    Ok(match kind {
        -1 => K::Bool(bytes.byte()? != 0),
        -2 => K::Num(f64::from(bytes.byte()?)),
        -3 => K::Num(f64::from(bytes.var_int()?)),
        -4 => K::Num(f64::from(bytes.var_uint()?)),
        -5 => K::Num(bytes.float()?),
        -6 => K::Text(bytes.string()?),
        -7 => {
            let raw = bytes.var_uint64()?;
            let signed = if raw & 1 == 1 { !(raw >> 1) as i64 } else { (raw >> 1) as i64 };
            K::Num(signed as f64)
        }
        -8 => K::Num(bytes.var_uint64()? as f64),
        index => {
            let definition = definitions.get(usize::try_from(index).map_err(|_| "the schema names a type it does not have")?).ok_or("the schema names a type it does not have")?;
            match definition.kind {
                0 => {
                    let number = bytes.var_uint()?;
                    match definition.fields.iter().find(|field| field.value == number) {
                        Some(field) => K::Text(field.name.clone()),
                        None => K::Num(f64::from(number)),
                    }
                }
                1 => {
                    let mut fields = HashMap::with_capacity(definition.fields.len());
                    for field in &definition.fields {
                        fields.insert(field.name.clone(), field_value(bytes, definitions, field, depth)?);
                    }
                    K::Map(fields)
                }
                _ => {
                    let mut fields = HashMap::new();
                    loop {
                        let number = bytes.var_uint()?;
                        if number == 0 {
                            break;
                        }
                        let field = definition.fields.iter().find(|field| field.value == number).ok_or_else(|| format!("`{}` has a field {number} its schema does not name", definition.name))?;
                        fields.insert(field.name.clone(), field_value(bytes, definitions, field, depth)?);
                    }
                    K::Map(fields)
                }
            }
        }
    })
}

fn field_value(bytes: &mut Bytes, definitions: &[Definition], field: &Field, depth: usize) -> Result<K, String> {
    if !field.array {
        return value(bytes, definitions, field.kind, depth + 1);
    }
    let count = bytes.var_uint()? as usize;
    // An array of bytes is the bytes themselves.
    if field.kind == -2 {
        let raw = bytes.data.get(bytes.at..bytes.at + count).ok_or("the data ends in the middle of a blob")?;
        bytes.at += count;
        return Ok(K::Bytes(raw.to_vec()));
    }
    let mut items = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        items.push(value(bytes, definitions, field.kind, depth + 1)?);
    }
    Ok(K::List(items))
}

/// One chunk as its bytes: zstd when it starts with zstd's mark, else deflate with or without
/// its zlib header.
fn inflate(chunk: &[u8]) -> Result<Vec<u8>, String> {
    if chunk.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        return zstd::stream::decode_all(chunk).map_err(|error| format!("a zstd chunk does not unpack ({error})"));
    }
    let mut out = Vec::new();
    if flate2::read::DeflateDecoder::new(chunk).read_to_end(&mut out).is_ok() && !out.is_empty() {
        return Ok(out);
    }
    out.clear();
    flate2::read::ZlibDecoder::new(chunk).read_to_end(&mut out).map_err(|error| format!("a chunk does not unpack ({error})"))?;
    Ok(out)
}

/// `canvas.fig` (or a clipboard buffer) as its message.
fn message(data: &[u8]) -> Result<K, String> {
    if data.len() < 12 || !(data.starts_with(b"fig-kiwi") || data.starts_with(b"fig-jam.") || data.starts_with(b"fig-deck")) {
        return Err("it does not start as a Figma document does".to_owned());
    }
    let mut at = 12;
    let mut chunks = Vec::new();
    while at + 4 <= data.len() && chunks.len() < 2 {
        let size = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
        let chunk = data.get(at + 4..at + 4 + size).ok_or("a chunk is longer than the file")?;
        chunks.push(inflate(chunk)?);
        at += 4 + size;
    }
    let [schema_bytes, message_bytes] = &chunks[..] else { return Err("it holds no schema and message".to_owned()) };
    let definitions = schema(schema_bytes)?;
    let root = definitions.iter().position(|definition| definition.name == "Message" && definition.kind == 2).ok_or("its schema has no Message")?;
    value(&mut Bytes { data: message_bytes, at: 0 }, &definitions, root as i32, 0)
}

// ---- the document ----

fn number_text(number: f64) -> String {
    let rounded = (number * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded}") }
}

fn px(number: f64) -> String {
    if number.abs() < 0.005 { "0".to_owned() } else { format!("{}px", number_text(number)) }
}

fn guid(value: Option<&K>) -> Option<String> {
    let value = value?;
    Some(format!("{}:{}", value.get("sessionID")?.num()? as u64, value.get("localID")?.num()? as u64))
}

/// A node as an instance shows it: the node's own fields under the overrides that name it.
#[derive(Clone)]
struct View<'a> {
    node: &'a K,
    over: Vec<&'a K>,
}

impl<'a> View<'a> {
    fn get(&self, name: &str) -> Option<&'a K> {
        // Each override is copied out of the list first, so what it gives lives as long as the document.
        let node: &'a K = self.node;
        self.over.iter().find_map(|over| {
            let over: &'a K = *over;
            over.get(name)
        }).or_else(|| node.get(name))
    }

    fn num(&self, name: &str) -> Option<f64> {
        self.get(name).and_then(K::num)
    }

    fn text(&self, name: &str) -> Option<&'a str> {
        self.get(name).and_then(K::text)
    }

    fn flag(&self, name: &str) -> bool {
        self.get(name).and_then(K::flag).unwrap_or(false)
    }
}

/// An override of an instance: the nodes it goes down through, and the fields it sets.
type Override<'a> = (Vec<String>, &'a K);

#[derive(Default)]
struct LeftOut {
    shapes: usize,
    pictures: usize,
    other: BTreeMap<String, usize>,
}

struct Fig<'a> {
    nodes: HashMap<String, &'a K>,
    children: HashMap<String, Vec<String>>,
    blobs: &'a [K],
    /// An image's hash (hex) -> its file among the assets.
    images: &'a HashMap<String, String>,
    left: LeftOut,
}

fn rgba(colour: Option<&K>, opacity: f64) -> Option<String> {
    let colour = colour?;
    let channel = |name: &str| (colour.get(name).and_then(K::num).unwrap_or(0.0) * 255.0).round().clamp(0.0, 255.0);
    let alpha = (colour.get("a").and_then(K::num).unwrap_or(1.0) * opacity).clamp(0.0, 1.0);
    Some(if alpha >= 0.999 { format!("rgb({}, {}, {})", channel("r"), channel("g"), channel("b")) } else { format!("rgba({}, {}, {}, {})", channel("r"), channel("g"), channel("b"), number_text(alpha)) })
}

/// The six numbers of a 2 x 3 matrix (`m00 m01 m02 / m10 m11 m12`).
fn matrix(value: Option<&K>) -> Option<[f64; 6]> {
    let value = value?;
    let cell = |name: &str| value.get(name).and_then(K::num);
    Some([cell("m00")?, cell("m01")?, cell("m02")?, cell("m10")?, cell("m11")?, cell("m12")?])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A paint's stops as CSS (`colour position%`).
fn stops(paint: &K, opacity: f64) -> Vec<String> {
    paint.get("stops").map(K::list).unwrap_or(&[]).iter().filter_map(|stop| Some(format!("{} {}%", rgba(stop.get("color"), opacity)?, number_text(stop.get("position").and_then(K::num).unwrap_or(0.0) * 100.0)))).collect()
}

impl<'a> Fig<'a> {
    /// The visible paints of a list as background layers, the top one first; a single solid
    /// paint is the background colour.
    fn background(&mut self, paints: Option<&K>, width: f64, height: f64, out: &mut Vec<(String, String)>) {
        let visible: Vec<&K> = paints.map(K::list).unwrap_or(&[]).iter().filter(|paint| paint.get("visible").and_then(K::flag) != Some(false)).collect();
        let mut layers: Vec<(String, &str)> = Vec::new();
        let mut solid = None;
        // Figma lists paints bottom first.
        for (at, paint) in visible.iter().enumerate() {
            let opacity = paint.get("opacity").and_then(K::num).unwrap_or(1.0);
            match paint.get("type").and_then(K::text).unwrap_or("SOLID") {
                "SOLID" => {
                    if let Some(shade) = rgba(paint.get("color"), opacity) {
                        if at == 0 {
                            solid = Some(shade);
                        } else {
                            layers.push((format!("linear-gradient({shade}, {shade})"), "auto"));
                        }
                    }
                }
                "GRADIENT_LINEAR" => {
                    // The paint's transform takes the node's box to the gradient's own line from
                    // (0, 0.5) to (1, 0.5): its inverse gives where that line lies in the box.
                    let angle = matrix(paint.get("transform")).and_then(|[a, b, _, c, d, _]| {
                        let det = a * d - b * c;
                        (det.abs() > 1e-9).then(|| {
                            let (dx, dy) = (d / det * width, -c / det * height);
                            dx.atan2(-dy).to_degrees()
                        })
                    });
                    let list = stops(paint, opacity);
                    if list.len() >= 2 {
                        layers.push((format!("linear-gradient({}deg, {})", number_text(angle.unwrap_or(180.0)), list.join(", ")), "auto"));
                    }
                }
                "GRADIENT_RADIAL" | "GRADIENT_DIAMOND" => {
                    let list = stops(paint, opacity);
                    if list.len() >= 2 {
                        layers.push((format!("radial-gradient({})", list.join(", ")), "auto"));
                    }
                }
                "GRADIENT_ANGULAR" => {
                    let list = stops(paint, opacity);
                    if list.len() >= 2 {
                        layers.push((format!("conic-gradient({})", list.join(", ")), "auto"));
                    }
                }
                "IMAGE" => {
                    let hash = paint.get("image").and_then(|image| image.get("hash")).and_then(|hash| if let K::Bytes(bytes) = hash { Some(hex(bytes)) } else { None });
                    match hash.and_then(|hash| self.images.get(&hash)) {
                        Some(file) => {
                            let size = match paint.get("imageScaleMode").and_then(K::text).unwrap_or("FILL") {
                                "FIT" => "contain",
                                "STRETCH" => "100% 100%",
                                "TILE" => "auto",
                                _ => "cover",
                            };
                            layers.push((format!("url(\"assets/{file}\")"), size));
                        }
                        None => self.left.pictures += 1,
                    }
                }
                _ => {}
            }
        }
        if let Some(shade) = solid {
            out.push(("background-color".to_owned(), shade));
        }
        if !layers.is_empty() {
            layers.reverse();
            out.push(("background-image".to_owned(), layers.iter().map(|(image, _)| image.as_str()).collect::<Vec<_>>().join(", ")));
            out.push(("background-size".to_owned(), layers.iter().map(|(_, size)| *size).collect::<Vec<_>>().join(", ")));
            out.push(("background-position".to_owned(), "center".to_owned()));
            out.push(("background-repeat".to_owned(), "no-repeat".to_owned()));
        }
    }

    /// The first visible solid paint of a list.
    fn paint(paints: Option<&K>) -> Option<String> {
        paints.map(K::list).unwrap_or(&[]).iter().filter(|paint| paint.get("visible").and_then(K::flag) != Some(false)).find_map(|paint| {
            let solid = paint.get("type").and_then(K::text).unwrap_or("SOLID") == "SOLID";
            let first_stop = || paint.get("stops").map(K::list).unwrap_or(&[]).first().and_then(|stop| stop.get("color"));
            rgba(if solid { paint.get("color") } else { first_stop() }, paint.get("opacity").and_then(K::num).unwrap_or(1.0))
        })
    }

    /// A blob of path commands as SVG path data: 0 closes, 1 moves, 2 draws a line, 3 a quadratic
    /// and 4 a cubic curve, each followed by its points as 32-bit floats.
    fn path_data(&self, geometry: &K) -> Option<String> {
        let index = geometry.get("commandsBlob")?.num()? as usize;
        let K::Bytes(bytes) = self.blobs.get(index)?.get("bytes")? else { return None };
        let mut out = String::new();
        let mut at = 0;
        while at < bytes.len() {
            let (letter, count) = match bytes[at] {
                0 => ('Z', 0),
                1 => ('M', 2),
                2 => ('L', 2),
                3 => ('Q', 4),
                4 => ('C', 6),
                _ => break,
            };
            at += 1;
            let numbers = bytes.get(at..at + count * 4)?;
            at += count * 4;
            out.push(letter);
            for (place, raw) in numbers.chunks_exact(4).enumerate() {
                if place > 0 {
                    out.push(' ');
                }
                out.push_str(&number_text(f64::from(f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))));
            }
        }
        (!out.is_empty()).then_some(out)
    }

    fn effects(view: &View, out: &mut Vec<(String, String)>) {
        let mut shadows = Vec::new();
        for effect in view.get("effects").map(K::list).unwrap_or(&[]).iter().filter(|effect| effect.get("visible").and_then(K::flag) != Some(false)) {
            let radius = effect.get("radius").and_then(K::num).unwrap_or(0.0);
            let kind = effect.get("type").and_then(K::text).unwrap_or("");
            match kind {
                "DROP_SHADOW" | "INNER_SHADOW" => {
                    let offset = |axis: &str| effect.get("offset").and_then(|offset| offset.get(axis)).and_then(K::num).unwrap_or(0.0);
                    let shade = rgba(effect.get("color"), 1.0).unwrap_or_else(|| "rgba(0, 0, 0, 0.25)".to_owned());
                    shadows.push(format!("{}{} {} {} {} {shade}", if kind == "INNER_SHADOW" { "inset " } else { "" }, px(offset("x")), px(offset("y")), px(radius), px(effect.get("spread").and_then(K::num).unwrap_or(0.0))));
                }
                // Figma's blur radius is twice the standard deviation CSS takes.
                "FOREGROUND_BLUR" | "LAYER_BLUR" => out.push(("filter".to_owned(), format!("blur({})", px(radius / 2.0)))),
                "BACKGROUND_BLUR" => out.push(("backdrop-filter".to_owned(), format!("blur({})", px(radius / 2.0)))),
                _ => {}
            }
        }
        if !shadows.is_empty() {
            out.push(("box-shadow".to_owned(), shadows.join(", ")));
        }
    }

    /// One node as markup. `over`: the overrides of the instances it is drawn in. `in_flow`:
    /// its parent lays it out (auto layout); else it stands at its own place. `root`: it is the
    /// screen itself, at the top left.
    fn render(&mut self, id: &str, over: &[Override<'a>], parent_row: Option<bool>, root: bool, depth: usize) -> String {
        let Some(node) = self.nodes.get(id).copied() else { return String::new() };
        if depth > 96 {
            return String::new();
        }
        // The overrides that name this node are its own; the others go on to what is inside.
        let own: Vec<&'a K> = over.iter().filter(|(path, _)| path.len() == 1 && path[0] == id).map(|(_, fields)| *fields).collect();
        let mut below: Vec<Override<'a>> = over.iter().filter(|(path, _)| path.len() > 1 && path[0] == id).map(|(path, fields)| (path[1..].to_vec(), *fields)).collect();
        let view = View { node, over: own };
        if view.get("visible").and_then(K::flag) == Some(false) {
            return String::new();
        }
        let kind = view.text("type").unwrap_or("");
        let (width, height) = (view.get("size").and_then(|size| size.get("x")).and_then(K::num).unwrap_or(0.0), view.get("size").and_then(|size| size.get("y")).and_then(K::num).unwrap_or(0.0));
        let mut declarations: Vec<(String, String)> = Vec::new();

        // Its place and size in its parent.
        let own_matrix = matrix(view.get("transform")).unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let absolute = !root && (parent_row.is_none() || view.text("stackPositioning") == Some("ABSOLUTE"));
        if absolute {
            declarations.push(("position".to_owned(), "absolute".to_owned()));
            declarations.push(("left".to_owned(), px(own_matrix[2])));
            declarations.push(("top".to_owned(), px(own_matrix[5])));
        } else if root {
            declarations.push(("position".to_owned(), "relative".to_owned()));
        }
        let turned = (own_matrix[0] - 1.0).abs() > 1e-4 || own_matrix[1].abs() > 1e-4 || own_matrix[3].abs() > 1e-4 || (own_matrix[4] - 1.0).abs() > 1e-4;
        if turned && !root {
            declarations.push(("transform".to_owned(), format!("matrix({}, {}, {}, {}, 0, 0)", own_matrix[0], own_matrix[3], own_matrix[1], own_matrix[4])));
            declarations.push(("transform-origin".to_owned(), "0 0".to_owned()));
        }
        // An auto-layout frame that hugs what it holds has no size of its own along that side.
        let row = match view.text("stackMode") {
            Some("HORIZONTAL") => Some(true),
            Some("VERTICAL") => Some(false),
            _ => None,
        };
        let hugs = |sizing: &str| view.text(sizing).is_some_and(|mode| mode.starts_with("RESIZE_TO_FIT"));
        let (hug_width, hug_height) = match row {
            Some(true) => (hugs("stackPrimarySizing"), hugs("stackCounterSizing")),
            Some(false) => (hugs("stackCounterSizing"), hugs("stackPrimarySizing")),
            None => (false, false),
        };
        let grows = !absolute && view.num("stackChildPrimaryGrow").is_some_and(|grow| grow > 0.0);
        let stretches = !absolute && view.text("stackChildAlignSelf") == Some("STRETCH");
        let text_auto = if kind == "TEXT" { view.text("textAutoResize").unwrap_or("NONE") } else { "" };
        for (side, length, hug, main_axis) in [("width", width, hug_width || text_auto == "WIDTH_AND_HEIGHT", parent_row == Some(true)), ("height", height, hug_height || text_auto == "WIDTH_AND_HEIGHT" || text_auto == "HEIGHT", parent_row == Some(false))] {
            if grows && main_axis {
                declarations.push(("flex".to_owned(), "1 1 0".to_owned()));
                declarations.push((format!("min-{side}"), "0".to_owned()));
            } else if stretches && !main_axis && parent_row.is_some() {
                declarations.push(("align-self".to_owned(), "stretch".to_owned()));
            } else if !hug {
                declarations.push((side.to_owned(), px(length)));
                if main_axis {
                    declarations.push(("flex-shrink".to_owned(), "0".to_owned()));
                }
            }
        }
        if let Some(opacity) = view.num("opacity").filter(|opacity| *opacity < 0.999) {
            declarations.push(("opacity".to_owned(), number_text(opacity)));
        }
        let label = view.text("name").map(|name| format!(" data-name=\"{}\"", escape_attr(name))).unwrap_or_default();
        let style = |declarations: &[(String, String)]| escape_attr(&declarations.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("; "));

        match kind {
            "TEXT" => {
                declarations.push(("margin".to_owned(), "0".to_owned()));
                if let Some(shade) = Self::paint(view.get("fillPaints")) {
                    declarations.push(("color".to_owned(), shade));
                }
                if let Some(size) = view.num("fontSize") {
                    declarations.push(("font-size".to_owned(), px(size)));
                }
                if let Some(font) = view.get("fontName") {
                    if let Some(family) = font.get("family").and_then(K::text).filter(|family| !family.is_empty()) {
                        declarations.push(("font-family".to_owned(), format!("\"{}\", sans-serif", family.replace('"', ""))));
                    }
                    // The weight is in the style's name (`Semi Bold Italic`).
                    let style_name = font.get("style").and_then(K::text).unwrap_or("").to_ascii_lowercase().replace([' ', '-'], "");
                    let weight = [("thin", 100), ("hairline", 100), ("extralight", 200), ("ultralight", 200), ("light", 300), ("medium", 500), ("semibold", 600), ("demibold", 600), ("extrabold", 800), ("ultrabold", 800), ("bold", 700), ("black", 900), ("heavy", 900)].iter().find(|(word, _)| style_name.contains(word)).map(|(_, weight)| *weight);
                    if let Some(weight) = weight {
                        declarations.push(("font-weight".to_owned(), weight.to_string()));
                    }
                    if style_name.contains("italic") || style_name.contains("oblique") {
                        declarations.push(("font-style".to_owned(), "italic".to_owned()));
                    }
                }
                if let Some(line) = view.get("lineHeight") {
                    let number = line.get("value").and_then(K::num).unwrap_or(0.0);
                    match line.get("units").and_then(K::text).unwrap_or("") {
                        "PIXELS" if number > 0.0 => declarations.push(("line-height".to_owned(), px(number))),
                        "PERCENT" if number > 0.0 => declarations.push(("line-height".to_owned(), format!("{}%", number_text(number)))),
                        "RAW" if number > 0.0 => declarations.push(("line-height".to_owned(), number_text(number))),
                        _ => {}
                    }
                }
                if let Some(spacing) = view.get("letterSpacing") {
                    let number = spacing.get("value").and_then(K::num).unwrap_or(0.0);
                    if number != 0.0 {
                        let percent = spacing.get("units").and_then(K::text) == Some("PERCENT");
                        declarations.push(("letter-spacing".to_owned(), if percent { format!("{}em", number_text(number / 100.0)) } else { px(number) }));
                    }
                }
                match view.text("textAlignHorizontal") {
                    Some("CENTER") => declarations.push(("text-align".to_owned(), "center".to_owned())),
                    Some("RIGHT") => declarations.push(("text-align".to_owned(), "right".to_owned())),
                    Some("JUSTIFIED") => declarations.push(("text-align".to_owned(), "justify".to_owned())),
                    _ => {}
                }
                match view.text("textCase") {
                    Some("UPPER") => declarations.push(("text-transform".to_owned(), "uppercase".to_owned())),
                    Some("LOWER") => declarations.push(("text-transform".to_owned(), "lowercase".to_owned())),
                    Some("TITLE") => declarations.push(("text-transform".to_owned(), "capitalize".to_owned())),
                    _ => {}
                }
                match view.text("textDecoration") {
                    Some("UNDERLINE") => declarations.push(("text-decoration".to_owned(), "underline".to_owned())),
                    Some("STRIKETHROUGH") => declarations.push(("text-decoration".to_owned(), "line-through".to_owned())),
                    _ => {}
                }
                let characters = view.get("textData").and_then(|data| data.get("characters")).and_then(K::text).unwrap_or("");
                declarations.push(("white-space".to_owned(), (if text_auto == "WIDTH_AND_HEIGHT" { "pre" } else { "pre-wrap" }).to_owned()));
                format!("<p{label} style=\"{}\">{}</p>", style(&declarations), escape_text(characters))
            }
            "VECTOR" | "STAR" | "REGULAR_POLYGON" | "BOOLEAN_OPERATION" | "LINE" if kind != "LINE" || view.get("strokeGeometry").is_some_and(|geometry| !geometry.list().is_empty()) => {
                let mut shapes = String::new();
                let fill = Self::paint(view.get("fillPaints"));
                let stroke = Self::paint(view.get("strokePaints"));
                for (geometry, shade) in [("fillGeometry", &fill), ("strokeGeometry", &stroke)] {
                    let Some(shade) = shade else { continue };
                    for outline in view.get(geometry).map(K::list).unwrap_or(&[]) {
                        if let Some(data) = self.path_data(outline) {
                            let rule = if outline.get("windingRule").and_then(K::text) == Some("ODD") { "evenodd" } else { "nonzero" };
                            shapes.push_str(&format!("<path d=\"{data}\" fill=\"{}\" fill-rule=\"{rule}\" />", escape_attr(shade)));
                        }
                    }
                }
                if shapes.is_empty() {
                    self.left.shapes += 1;
                    return String::new();
                }
                declarations.push(("overflow".to_owned(), "visible".to_owned()));
                format!("<svg xmlns=\"http://www.w3.org/2000/svg\"{label} viewBox=\"0 0 {} {}\" style=\"{}\">{shapes}</svg>", number_text(width.max(1.0)), number_text(height.max(1.0)), style(&declarations))
            }
            "FRAME" | "GROUP" | "SECTION" | "SYMBOL" | "INSTANCE" | "RECTANGLE" | "ROUNDED_RECTANGLE" | "ELLIPSE" | "LINE" | "COMPONENT_SET" => {
                if kind == "LINE" {
                    let weight = view.num("strokeWeight").unwrap_or(1.0);
                    declarations.retain(|(name, _)| name != "height");
                    declarations.push(("border-top".to_owned(), format!("{} solid {}", px(weight), Self::paint(view.get("strokePaints")).unwrap_or_else(|| "currentColor".to_owned()))));
                } else {
                    self.background(view.get("fillPaints"), width, height, &mut declarations);
                    if let Some(shade) = Self::paint(view.get("strokePaints")) {
                        let weight = view.num("strokeWeight").unwrap_or(1.0);
                        if view.flag("borderStrokeWeightsIndependent") {
                            for (side, field) in [("top", "borderTopWeight"), ("right", "borderRightWeight"), ("bottom", "borderBottomWeight"), ("left", "borderLeftWeight")] {
                                if let Some(weight) = view.num(field).filter(|weight| *weight > 0.0) {
                                    declarations.push((format!("border-{side}"), format!("{} solid {shade}", px(weight))));
                                }
                            }
                            declarations.push(("box-sizing".to_owned(), "border-box".to_owned()));
                        } else if weight > 0.0 {
                            // A stroke outside the box does not take room, as an outline does not.
                            if view.text("strokeAlign") == Some("OUTSIDE") {
                                declarations.push(("outline".to_owned(), format!("{} solid {shade}", px(weight))));
                            } else {
                                declarations.push(("border".to_owned(), format!("{} solid {shade}", px(weight))));
                                declarations.push(("box-sizing".to_owned(), "border-box".to_owned()));
                            }
                        }
                    }
                }
                if kind == "ELLIPSE" {
                    declarations.push(("border-radius".to_owned(), "50%".to_owned()));
                } else if view.flag("rectangleCornerRadiiIndependent") {
                    let corner = |name: &str| px(view.num(name).unwrap_or(0.0));
                    declarations.push(("border-radius".to_owned(), format!("{} {} {} {}", corner("rectangleTopLeftCornerRadius"), corner("rectangleTopRightCornerRadius"), corner("rectangleBottomRightCornerRadius"), corner("rectangleBottomLeftCornerRadius"))));
                } else if let Some(radius) = view.num("cornerRadius").filter(|radius| *radius > 0.0) {
                    declarations.push(("border-radius".to_owned(), px(radius)));
                }
                Self::effects(&view, &mut declarations);
                // A frame cuts off what stands outside it, unless that is turned off; a group does not.
                let frame_like = matches!(kind, "FRAME" | "SYMBOL" | "INSTANCE" | "COMPONENT_SET");
                if frame_like && !view.flag("frameMaskDisabled") && !view.flag("resizeToFit") {
                    declarations.push(("overflow".to_owned(), "hidden".to_owned()));
                }
                if let Some(row) = row {
                    declarations.push(("display".to_owned(), "flex".to_owned()));
                    declarations.push(("flex-direction".to_owned(), (if row { "row" } else { "column" }).to_owned()));
                    if let Some(gap) = view.num("stackSpacing").filter(|gap| *gap != 0.0) {
                        declarations.push(("gap".to_owned(), px(gap)));
                    }
                    let left = view.num("stackHorizontalPadding").unwrap_or(0.0);
                    let top = view.num("stackVerticalPadding").unwrap_or(0.0);
                    let right = view.num("stackPaddingRight").unwrap_or(left);
                    let bottom = view.num("stackPaddingBottom").unwrap_or(top);
                    if left != 0.0 || top != 0.0 || right != 0.0 || bottom != 0.0 {
                        declarations.push(("padding".to_owned(), format!("{} {} {} {}", px(top), px(right), px(bottom), px(left))));
                        declarations.push(("box-sizing".to_owned(), "border-box".to_owned()));
                    }
                    declarations.push((
                        "justify-content".to_owned(),
                        match view.text("stackPrimaryAlignItems").unwrap_or("MIN") {
                            "CENTER" => "center",
                            "MAX" => "flex-end",
                            "SPACE_BETWEEN" | "SPACE_EVENLY" => "space-between",
                            _ => "flex-start",
                        }
                        .to_owned(),
                    ));
                    declarations.push((
                        "align-items".to_owned(),
                        match view.text("stackCounterAlignItems").unwrap_or("MIN") {
                            "CENTER" => "center",
                            "MAX" => "flex-end",
                            "STRETCH" => "stretch",
                            "BASELINE" => "baseline",
                            _ => "flex-start",
                        }
                        .to_owned(),
                    ));
                    if view.text("stackWrap") == Some("WRAP") {
                        declarations.push(("flex-wrap".to_owned(), "wrap".to_owned()));
                    }
                }
                if !absolute && !root && !declarations.iter().any(|(name, _)| name == "position") {
                    // Children placed by hand are placed in this box.
                    declarations.push(("position".to_owned(), "relative".to_owned()));
                }

                // An instance shows its component's children, with its own overrides.
                let (holder, child_over) = if kind == "INSTANCE" {
                    let data = view.get("symbolData");
                    let symbol = data.and_then(|data| guid(data.get("symbolID")));
                    for source in [data.and_then(|data| data.get("symbolOverrides")), view.get("derivedSymbolData")] {
                        for entry in source.map(K::list).unwrap_or(&[]) {
                            let path: Vec<String> = entry.get("guidPath").and_then(|path| path.get("guids")).map(K::list).unwrap_or(&[]).iter().filter_map(|step| guid(Some(step))).collect();
                            if !path.is_empty() {
                                below.push((path, entry));
                            }
                        }
                    }
                    (symbol.unwrap_or_default(), below)
                } else {
                    (id.to_owned(), below)
                };
                let child_ids = self.children.get(&holder).cloned().unwrap_or_default();
                let mut inner = String::new();
                for child in &child_ids {
                    inner.push_str(&self.render(child, &child_over, row, false, depth + 1));
                }
                format!("<div{label} style=\"{}\">{inner}</div>", style(&declarations))
            }
            other => {
                *self.left.other.entry(if other.is_empty() { "untyped".to_owned() } else { other.to_ascii_lowercase().replace('_', " ") }).or_insert(0) += 1;
                String::new()
            }
        }
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {many}") }
}

/// A picture file's ending, from its first bytes.
fn picture_ending(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        "jpg"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
        "webp"
    } else if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        "svg"
    } else {
        "bin"
    }
}

/// A decoded document as screens, parts and notes.
fn convert(title: &str, root: &K, images: &HashMap<String, String>, source: &str) -> Result<Converted, String> {
    let changes = root.get("nodeChanges").map(K::list).unwrap_or(&[]);
    if changes.is_empty() {
        return Err("it holds no layers".to_owned());
    }
    let mut nodes: HashMap<String, &K> = HashMap::new();
    let mut placed: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for node in changes {
        let Some(id) = guid(node.get("guid")) else { continue };
        if node.get("phase").and_then(K::text) == Some("REMOVED") {
            continue;
        }
        if let Some(parent) = node.get("parentIndex").and_then(|index| guid(index.get("guid"))) {
            let position = node.get("parentIndex").and_then(|index| index.get("position")).and_then(K::text).unwrap_or("").to_owned();
            placed.entry(parent).or_default().push((position, id.clone()));
        }
        nodes.insert(id, node);
    }
    // Children stand in the order of their position texts.
    let children: HashMap<String, Vec<String>> = placed
        .into_iter()
        .map(|(parent, mut list)| {
            list.sort();
            (parent, list.into_iter().map(|(_, id)| id).collect())
        })
        .collect();
    let blobs = root.get("blobs").map(K::list).unwrap_or(&[]);
    let mut fig = Fig { nodes, children, blobs, images, left: LeftOut::default() };

    // Pages are the canvases; what stands directly on a page (or in a section on it) is a screen.
    let mut pages: Vec<(&String, &&K)> = fig.nodes.iter().filter(|(_, node)| node.get("type").and_then(K::text) == Some("CANVAS") && node.get("internalOnly").and_then(K::flag) != Some(true)).collect();
    pages.sort_by(|a, b| a.0.cmp(b.0));
    let page_ids: Vec<String> = pages.into_iter().map(|(id, _)| id.clone()).collect();
    let mut tops: Vec<String> = Vec::new();
    for page in &page_ids {
        for child in fig.children.get(page).cloned().unwrap_or_default() {
            match fig.nodes.get(&child).and_then(|node| node.get("type")).and_then(K::text) {
                Some("SECTION") => tops.extend(fig.children.get(&child).cloned().unwrap_or_default()),
                _ => tops.push(child),
            }
        }
    }
    let mut screens = Vec::new();
    for id in &tops {
        let Some(node) = fig.nodes.get(id).copied() else { continue };
        if !matches!(node.get("type").and_then(K::text), Some("FRAME" | "SYMBOL" | "INSTANCE" | "COMPONENT_SET")) || node.get("visible").and_then(K::flag) == Some(false) {
            continue;
        }
        let markup = fig.render(id, &[], None, true, 0);
        if markup.is_empty() {
            continue;
        }
        let side = |axis: &str| node.get("size").and_then(|size| size.get(axis)).and_then(K::num).filter(|side| *side >= 1.0).map(|side| side.round() as u32);
        screens.push(ConvertedScreen {
            name: node.get("name").and_then(K::text).filter(|name| !name.is_empty()).map(str::to_owned).unwrap_or_else(|| format!("Screen {}", screens.len() + 1)),
            html: format!("<body style=\"margin: 0\">{markup}</body>"),
            css: String::new(),
            width: side("x"),
            height: side("y"),
        });
    }
    if screens.is_empty() {
        return Err("it holds no frame at the top of a page, so there is no screen to make".to_owned());
    }

    // Every component, as a part with its markup.
    let mut components: Vec<String> = fig.nodes.iter().filter(|(_, node)| node.get("type").and_then(K::text) == Some("SYMBOL")).map(|(id, _)| id.clone()).collect();
    components.sort();
    let mut parts: Vec<Part> = Vec::new();
    for id in components {
        let name = fig.nodes.get(&id).and_then(|node| node.get("name")).and_then(K::text).unwrap_or("Component").to_owned();
        if parts.iter().any(|part| part.name == name) {
            continue;
        }
        let markup = fig.render(&id, &[], None, true, 0);
        if !markup.is_empty() {
            parts.push(Part { name, source: source.to_owned(), html: Some(markup) });
        }
    }

    let mut items = Vec::new();
    if fig.left.shapes > 0 {
        items.push(plural(fig.left.shapes, "shape without an outline in the file", "shapes without an outline in the file"));
    }
    for (kind, count) in &fig.left.other {
        items.push(format!("{} of the kind `{kind}`", plural(*count, "layer", "layers")));
    }
    let mut notes = Vec::new();
    if !items.is_empty() {
        notes.push(format!("Not converted, because they have no form in HTML: {}.", items.join(", ")));
    }
    if fig.left.pictures > 0 {
        notes.push(format!("{} whose file is not in the design {} left empty.", plural(fig.left.pictures, "picture fill", "picture fills"), if fig.left.pictures == 1 { "was" } else { "were" }));
    }
    Ok(Converted { title: title.to_owned(), screens, tokens: Vec::new(), parts, notes, assets_dir: None })
}

fn refused(path: &Path, reason: &str) -> RpcError {
    RpcError::invalid_params(format!("{} could not be read as a Figma file: {reason}. Export the frames from Figma as SVG, or paste them, then import those.", path.display()))
}

/// Convert a `.fig` file. `scratch` is a folder of this run's own for the file's pictures (they
/// become the mockup's assets).
pub fn convert_file(path: &Path, bytes: &[u8], scratch: &Path) -> Result<Converted, RpcError> {
    let title = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).filter(|stem| !stem.is_empty()).unwrap_or_else(|| "Imported design".to_owned());
    let source = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "design.fig".to_owned());
    let mut images: HashMap<String, String> = HashMap::new();
    let mut assets_dir = None;
    let canvas: Vec<u8> = if bytes.starts_with(b"PK") {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|error| refused(path, &format!("its archive does not open ({error})")))?;
        let mut canvas = Vec::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| refused(path, &format!("its archive does not open ({error})")))?;
            // An entry whose name cannot be read is none of the files looked for.
            let Ok(name) = entry.name().map(|name| name.to_string()) else { continue };
            if name == "canvas.fig" {
                entry.read_to_end(&mut canvas).map_err(|error| refused(path, &format!("its canvas does not unpack ({error})")))?;
            } else if let Some(hash) = name.strip_prefix("images/").filter(|hash| !hash.is_empty() && hash.chars().all(|ch| ch.is_ascii_alphanumeric())) {
                let mut picture = Vec::new();
                if entry.read_to_end(&mut picture).is_err() || picture.is_empty() {
                    continue;
                }
                let dir = scratch.join("assets");
                std::fs::create_dir_all(&dir).map_err(|error| RpcError::internal(format!("cannot create {}: {error}", dir.display())))?;
                let file = format!("{hash}.{}", picture_ending(&picture));
                std::fs::write(dir.join(&file), &picture).map_err(|error| RpcError::internal(format!("cannot write {}: {error}", dir.join(&file).display())))?;
                images.insert(hash.to_ascii_lowercase(), file);
                assets_dir = Some(dir);
            }
        }
        if canvas.is_empty() {
            return Err(refused(path, "its archive holds no canvas.fig"));
        }
        canvas
    } else {
        bytes.to_vec()
    };
    let root = message(&canvas).map_err(|reason| refused(path, &reason))?;
    let mut converted = convert(&title, &root, &images, &source).map_err(|reason| refused(path, &reason))?;
    converted.assets_dir = assets_dir;
    Ok(converted)
}

/// The Figma document a clipboard HTML carries (`<!--(figma)BASE64(/figma)-->`); None when the
/// page is not Figma's clipboard.
pub fn clipboard_buffer(html: &str) -> Option<Vec<u8>> {
    let start = html.find("(figma)")? + "(figma)".len();
    let end = start + html[start..].find("(/figma)")?;
    crate::browser::base64_decode(html[start..end].trim()).filter(|bytes| !bytes.is_empty())
}

/// Convert what Figma put on the clipboard.
pub fn convert_clipboard(path: &Path, buffer: &[u8]) -> Result<Converted, RpcError> {
    let title = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).filter(|stem| !stem.is_empty()).unwrap_or_else(|| "Pasted from Figma".to_owned());
    let root = message(buffer).map_err(|reason| refused(path, &reason))?;
    convert(&title, &root, &HashMap::new(), "Figma clipboard").map_err(|reason| refused(path, &reason))
}
