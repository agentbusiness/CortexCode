//! A pen.dev design file (`.pen`) as screens of real HTML and CSS.
//!
//! A `.pen` file is JSON: a `version`, `variables` (with values per theme), `themes`, `imports`
//! of other `.pen` files and a tree of `children`. Each top-level frame becomes one screen:
//!
//! - `frame`, `group`, `rectangle`, `ellipse`: boxes. A frame's `layout` (`horizontal`,
//!   `vertical`) is a flex row or column with its `gap`, `padding`, `justifyContent` and
//!   `alignItems`; without one its children stand at their `x` and `y`. A size is a number of
//!   pixels, `fill_container` (grow to the parent) or `fit_content` (as large as what it holds).
//! - `text`: a paragraph with its font, size, weight, line height, spacing, alignment and colour.
//! - `path`, `polygon`: inline SVG. `icon`: the icon as text of its icon font's name, sized as
//!   the icon was (the board's icon picker replaces it with the project's own set).
//! - fills (a colour, a linear, radial or angular gradient, an image), strokes, corner radii,
//!   shadows, blurs, opacity and rotation as the CSS they are.
//! - a `$name` value is the variable `name`: a custom property (`--name`), declared on the root
//!   with its default value and, for each other theme, under `[data-<axis>="<value>"]`.
//! - a node with `reusable: true` is a component: registered as a part of the project. A `ref`
//!   is an instance of one: the component's tree with the instance's own properties on its root
//!   and its `descendants` overrides applied to the nodes their `/` paths name.
//!
//! What has no form in HTML is left out and said: script nodes, browser layers, shader and mesh
//! fills, notes, layers outside every frame.

use crate::html::{escape_attr, escape_text};
use cc_protocol::contracts::design::{Part, Token, token_kinds};
use cc_protocol::RpcError;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// One screen a design file gave.
pub struct ConvertedScreen {
    pub name: String,
    pub html: String,
    pub css: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// What a design file gave: screens, the tokens and parts it declares, and what was left out.
#[derive(Default)]
pub struct Converted {
    pub title: String,
    pub screens: Vec<ConvertedScreen>,
    pub tokens: Vec<Token>,
    pub parts: Vec<Part>,
    /// Plain sentences.
    pub notes: Vec<String>,
    /// A folder whose files are the screens' assets (`assets/<name>` in their markup).
    pub assets_dir: Option<PathBuf>,
}

fn number_text(number: f64) -> String {
    let rounded = (number * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded}") }
}

fn px(number: f64) -> String {
    if number == 0.0 { "0".to_owned() } else { format!("{}px", number_text(number)) }
}

/// A variable's name as a custom property: `color.primary` -> `--color-primary`.
fn property_name(variable: &str) -> String {
    let mut out = String::from("--");
    for ch in variable.trim_start_matches('$').chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// What could not be converted, counted by kind.
#[derive(Default)]
struct LeftOut {
    scripts: usize,
    browsers: usize,
    shaders: usize,
    notes: usize,
    loose: usize,
    unknown_refs: usize,
    unknown_kinds: BTreeMap<String, usize>,
    unread_imports: Vec<String>,
}

struct Pen<'a> {
    folder: &'a Path,
    /// Reusable nodes by id, of this file and of the files it imports.
    components: HashMap<String, Value>,
    left: LeftOut,
    /// Image files the design names, copied beside the screens: source path -> asset name.
    assets: Vec<(PathBuf, String)>,
}

fn text_of<'v>(node: &'v Value, names: &[&str]) -> Option<&'v str> {
    names.iter().find_map(|name| node.get(*name).and_then(Value::as_str)).filter(|text| !text.is_empty())
}

fn number_of(node: &Value, names: &[&str]) -> Option<f64> {
    names.iter().find_map(|name| node.get(*name).and_then(Value::as_f64))
}

/// A number of pixels, or a variable.
fn length(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => number.as_f64().map(px),
        Value::String(text) if text.starts_with('$') => Some(format!("var({})", property_name(text))),
        Value::String(text) => text.trim().parse::<f64>().ok().map(px).or_else(|| (text.ends_with("px") || text.ends_with('%')).then(|| text.clone())),
        _ => None,
    }
}

/// A colour as CSS: a hex or CSS colour, a variable, or an object that holds one.
fn colour(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if text.starts_with('$') => Some(format!("var({})", property_name(text))),
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        Value::Object(object) => {
            if object.get("enabled").and_then(Value::as_bool) == Some(false) {
                return None;
            }
            ["color", "value", "hex"].iter().find_map(|name| object.get(*name)).and_then(colour)
        }
        _ => None,
    }
}

/// How a node is sized along one side.
enum Size {
    Fixed(String),
    Fill,
    Fit,
}

fn size_of(value: Option<&Value>) -> Size {
    match value {
        Some(Value::Number(number)) => Size::Fixed(px(number.as_f64().unwrap_or(0.0))),
        Some(Value::String(text)) => {
            // `fill_container(240)` carries the size it had when it was drawn.
            let word = text.split('(').next().unwrap_or("").trim().to_ascii_lowercase();
            match word.as_str() {
                "fill_container" | "fill" | "stretch" => Size::Fill,
                "fit_content" | "fit" | "hug" | "auto" | "" => Size::Fit,
                _ => length(&Value::String(text.clone())).map(Size::Fixed).unwrap_or(Size::Fit),
            }
        }
        _ => Size::Fit,
    }
}

/// How a parent lays its children out.
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Row,
    Column,
    /// Children stand at their own `x` and `y`.
    Free,
}

fn layout_of(node: &Value, kind: &str) -> Layout {
    match text_of(node, &["layout", "direction", "layoutMode"]).map(str::to_ascii_lowercase).as_deref() {
        Some("horizontal" | "row") => Layout::Row,
        Some("vertical" | "column") => Layout::Column,
        Some(_) => Layout::Free,
        // A frame arranges what it holds unless its children are placed; a group never does.
        None if kind == "frame" => {
            let placed = node.get("children").and_then(Value::as_array).is_some_and(|children| children.iter().any(|child| number_of(child, &["x"]).is_some_and(|x| x != 0.0) || number_of(child, &["y"]).is_some_and(|y| y != 0.0)));
            if placed { Layout::Free } else { Layout::Row }
        }
        None => Layout::Free,
    }
}

/// The four sides of a padding or a corner radius: one number, two (`[vertical, horizontal]`),
/// or four.
fn sides(value: &Value) -> Option<String> {
    match value {
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(length).collect();
            (!parts.is_empty() && parts.len() == items.len()).then(|| parts.join(" "))
        }
        other => length(other),
    }
}

fn gradient(object: &Map<String, Value>) -> Option<String> {
    let stops: Vec<String> = object
        .get("colors")
        .or_else(|| object.get("stops"))?
        .as_array()?
        .iter()
        .filter_map(|stop| {
            let shade = colour(stop)?;
            Some(match stop.get("position").and_then(Value::as_f64) {
                Some(position) => format!("{shade} {}%", number_text(if position <= 1.0 { position * 100.0 } else { position })),
                None => shade,
            })
        })
        .collect();
    if stops.len() < 2 {
        return None;
    }
    let kind = object.get("gradientType").or_else(|| object.get("kind")).and_then(Value::as_str).unwrap_or("linear").to_ascii_lowercase();
    let rotation = object.get("rotation").and_then(Value::as_f64).unwrap_or(0.0);
    Some(match kind.as_str() {
        "radial" => format!("radial-gradient({})", stops.join(", ")),
        "angular" | "conic" => format!("conic-gradient(from {}deg, {})", number_text(rotation), stops.join(", ")),
        // In a design tool 0 degrees runs left to right; in CSS it runs bottom to top.
        _ => format!("linear-gradient({}deg, {})", number_text(rotation + 90.0), stops.join(", ")),
    })
}

impl Pen<'_> {
    /// An image the design names, as an address the screen can load: a web or data address as
    /// it is, a file beside the design as an asset of the mockup.
    fn image(&mut self, address: &str) -> String {
        if address.contains("://") || address.starts_with("data:") {
            return address.to_owned();
        }
        let source = self.folder.join(address);
        if !source.is_file() {
            return address.to_owned();
        }
        if let Some((_, name)) = self.assets.iter().find(|(known, _)| *known == source) {
            return format!("assets/{name}");
        }
        let base: String = source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default().chars().map(|ch| if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') { ch } else { '-' }).collect();
        let base = base.trim_start_matches('.').to_owned();
        let name = if self.assets.iter().any(|(_, known)| *known == base) || base.is_empty() { format!("{}-{base}", self.assets.len() + 1) } else { base };
        self.assets.push((source, name.clone()));
        format!("assets/{name}")
    }

    /// A fill as background declarations: every fill of a list, the first on top.
    fn background(&mut self, fill: &Value, out: &mut Vec<(String, String)>) {
        let fills: Vec<&Value> = match fill {
            Value::Array(items) => items.iter().collect(),
            Value::Null => Vec::new(),
            other => vec![other],
        };
        let mut images: Vec<String> = Vec::new();
        let mut sizes: Vec<String> = Vec::new();
        let mut solid: Option<String> = None;
        for fill in fills {
            let object = fill.as_object();
            if object.is_some_and(|object| object.get("enabled").and_then(Value::as_bool) == Some(false)) {
                continue;
            }
            match object.and_then(|object| object.get("type")).and_then(Value::as_str).map(str::to_ascii_lowercase).as_deref() {
                Some("gradient" | "linear_gradient" | "radial_gradient" | "angular_gradient") => {
                    if let Some(written) = object.and_then(gradient) {
                        images.push(written);
                        sizes.push("auto".to_owned());
                    }
                }
                Some("image") => {
                    if let Some(address) = object.and_then(|object| ["url", "src", "image"].iter().find_map(|name| object.get(*name)).and_then(Value::as_str)) {
                        images.push(format!("url(\"{}\")", self.image(address).replace('"', "%22")));
                        let mode = object.and_then(|object| object.get("mode").or_else(|| object.get("scaleMode"))).and_then(Value::as_str).unwrap_or("fill").to_ascii_lowercase();
                        sizes.push(match mode.as_str() {
                            "fit" | "contain" => "contain".to_owned(),
                            "stretch" => "100% 100%".to_owned(),
                            "tile" | "repeat" => "auto".to_owned(),
                            _ => "cover".to_owned(),
                        });
                    }
                }
                Some("shader" | "mesh_gradient" | "mesh" | "noise") => self.left.shaders += 1,
                _ => {
                    // The lowest colour is the background colour; one above it is a flat layer.
                    if let Some(shade) = colour(fill) {
                        if solid.is_none() && images.is_empty() {
                            solid = Some(shade);
                        } else {
                            images.push(format!("linear-gradient({shade}, {shade})"));
                            sizes.push("auto".to_owned());
                        }
                    }
                }
            }
        }
        if let Some(shade) = solid {
            out.push(("background-color".to_owned(), shade));
        }
        if !images.is_empty() {
            out.push(("background-image".to_owned(), images.join(", ")));
            out.push(("background-size".to_owned(), sizes.join(", ")));
            out.push(("background-position".to_owned(), "center".to_owned()));
            out.push(("background-repeat".to_owned(), "no-repeat".to_owned()));
        }
    }

    /// The first plain colour of a fill (a text's colour, a shape's paint).
    fn paint(&mut self, fill: Option<&Value>) -> Option<String> {
        match fill? {
            Value::Array(items) => items.iter().find_map(colour),
            Value::Object(object) if matches!(object.get("type").and_then(Value::as_str), Some("shader" | "mesh_gradient" | "mesh" | "noise")) => {
                self.left.shaders += 1;
                None
            }
            other => colour(other),
        }
    }

    fn stroke(&mut self, node: &Value, out: &mut Vec<(String, String)>) {
        let Some(stroke) = node.get("stroke").filter(|stroke| !stroke.is_null()) else { return };
        let shade = match stroke {
            Value::Object(object) => self.paint(object.get("fill").or_else(|| object.get("color"))),
            other => colour(other),
        };
        let Some(shade) = shade else { return };
        let thickness = stroke.get("thickness").or_else(|| stroke.get("width")).or_else(|| node.get("strokeThickness")).or_else(|| node.get("strokeWidth"));
        match thickness {
            // A thickness per side.
            Some(Value::Object(per_side)) => {
                for side in ["top", "right", "bottom", "left"] {
                    if let Some(width) = per_side.get(side).and_then(length).filter(|width| width != "0") {
                        out.push((format!("border-{side}"), format!("{width} solid {shade}")));
                    }
                }
            }
            other => {
                let width = other.and_then(length).unwrap_or_else(|| "1px".to_owned());
                if width != "0" {
                    out.push(("border".to_owned(), format!("{width} solid {shade}")));
                }
            }
        }
        out.push(("box-sizing".to_owned(), "border-box".to_owned()));
    }

    fn effects(&self, node: &Value, out: &mut Vec<(String, String)>) {
        let effects: Vec<&Value> = match node.get("effect").or_else(|| node.get("effects")) {
            Some(Value::Array(items)) => items.iter().collect(),
            Some(Value::Null) | None => Vec::new(),
            Some(other) => vec![other],
        };
        let mut shadows = Vec::new();
        for effect in effects {
            if effect.get("enabled").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let radius = || number_of(effect, &["blur", "radius"]).unwrap_or(0.0);
            match effect.get("type").and_then(Value::as_str).unwrap_or("shadow").to_ascii_lowercase().as_str() {
                "blur" | "layer_blur" => out.push(("filter".to_owned(), format!("blur({})", px(radius())))),
                "background_blur" => out.push(("backdrop-filter".to_owned(), format!("blur({})", px(radius())))),
                _ => {
                    let offset = |axis: &str| effect.get("offset").and_then(|offset| offset.get(axis)).and_then(Value::as_f64).or_else(|| number_of(effect, &[if axis == "x" { "offsetX" } else { "offsetY" }])).unwrap_or(0.0);
                    let inner = matches!(text_of(effect, &["shadowType"]), Some("inner" | "inset")) || effect.get("type").and_then(Value::as_str) == Some("inner_shadow");
                    let shade = effect.get("color").and_then(colour).unwrap_or_else(|| "rgba(0, 0, 0, 0.25)".to_owned());
                    shadows.push(format!("{}{} {} {} {} {shade}", if inner { "inset " } else { "" }, px(offset("x")), px(offset("y")), px(radius()), px(number_of(effect, &["spread"]).unwrap_or(0.0))));
                }
            }
        }
        if !shadows.is_empty() {
            out.push(("box-shadow".to_owned(), shadows.join(", ")));
        }
    }

    /// The declarations every kind of node has: its size and place in its parent, opacity,
    /// rotation.
    fn common(&self, node: &Value, parent: Layout, out: &mut Vec<(String, String)>) {
        let sized = [("width", size_of(node.get("width")), parent == Layout::Row), ("height", size_of(node.get("height")), parent == Layout::Column)];
        for (side, size, main_axis) in sized {
            match size {
                Size::Fixed(length) => {
                    out.push((side.to_owned(), length));
                    if main_axis {
                        out.push(("flex-shrink".to_owned(), "0".to_owned()));
                    }
                }
                Size::Fill if main_axis => {
                    out.push(("flex".to_owned(), "1 1 0".to_owned()));
                    out.push((format!("min-{side}"), "0".to_owned()));
                }
                Size::Fill if parent == Layout::Free => out.push((side.to_owned(), "100%".to_owned())),
                Size::Fill => out.push(("align-self".to_owned(), "stretch".to_owned())),
                Size::Fit => {}
            }
        }
        if parent == Layout::Free {
            out.push(("position".to_owned(), "absolute".to_owned()));
            out.push(("left".to_owned(), px(number_of(node, &["x"]).unwrap_or(0.0))));
            out.push(("top".to_owned(), px(number_of(node, &["y"]).unwrap_or(0.0))));
        }
        if let Some(opacity) = number_of(node, &["opacity"]).filter(|opacity| *opacity < 1.0) {
            out.push(("opacity".to_owned(), number_text(opacity)));
        }
        if let Some(rotation) = number_of(node, &["rotation"]).filter(|rotation| *rotation != 0.0) {
            out.push(("transform".to_owned(), format!("rotate({}deg)", number_text(rotation))));
        }
    }

    /// An instance as the tree it stands for: the component's node with the instance's own
    /// properties on its root and its `descendants` overrides on the nodes they name.
    fn instance(&mut self, node: &Value, depth: usize) -> Option<Value> {
        let target = text_of(node, &["ref", "componentId", "component"])?;
        // A component of an imported file may be named with the import in front (`lib/button`).
        let component = self.components.get(target).or_else(|| self.components.get(target.rsplit('/').next().unwrap_or(target))).cloned();
        let Some(mut tree) = component.filter(|_| depth < 24) else {
            self.left.unknown_refs += 1;
            return None;
        };
        if let (Some(tree), Some(own)) = (tree.as_object_mut(), node.as_object()) {
            for (key, value) in own {
                if !matches!(key.as_str(), "type" | "ref" | "componentId" | "component" | "descendants" | "reusable") {
                    tree.insert(key.clone(), value.clone());
                }
            }
            tree.remove("reusable");
        }
        if let Some(overrides) = node.get("descendants").and_then(Value::as_object) {
            for (path, change) in overrides {
                let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
                self.override_at(&mut tree, &segments, change, depth);
            }
        }
        Some(tree)
    }

    /// Apply one override to the node a path names under `tree`. Each segment is the id of a
    /// node below the one before it; a segment that is itself an instance is resolved first.
    fn override_at(&mut self, tree: &mut Value, segments: &[&str], change: &Value, depth: usize) {
        let Some((first, rest)) = segments.split_first() else {
            // A change that names a kind of node replaces the node (a slot is filled).
            if change.get("type").is_some() && tree.is_object() {
                *tree = change.clone();
            } else if let (Some(target), Some(change_object)) = (tree.as_object_mut(), change.as_object()) {
                for (key, value) in change_object {
                    target.insert(key.clone(), value.clone());
                }
            }
            return;
        };
        let Some(children) = tree.get_mut("children").and_then(Value::as_array_mut) else { return };
        for child in children.iter_mut() {
            if child.get("id").and_then(Value::as_str) == Some(*first) {
                // The path goes on inside an instance: its tree is needed first.
                if !rest.is_empty()
                    && child.get("type").and_then(Value::as_str) == Some("ref")
                    && let Some(resolved) = self.instance(child, depth + 1)
                {
                    *child = resolved;
                }
                self.override_at(child, rest, change, depth);
                return;
            }
        }
        // Not a direct child: the id may stand deeper.
        for child in children.iter_mut() {
            if child.get("children").is_some() {
                self.override_at(child, segments, change, depth);
            }
        }
    }

    fn element(tag: &str, declarations: &[(String, String)], node: &Value, inner: &str) -> String {
        let style = declarations.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("; ");
        let label = text_of(node, &["name"]).map(|name| format!(" data-name=\"{}\"", escape_attr(name))).unwrap_or_default();
        let style = if style.is_empty() { String::new() } else { format!(" style=\"{}\"", escape_attr(&style)) };
        format!("<{tag}{label}{style}>{inner}</{tag}>")
    }

    /// One node as markup; empty for what has no form in HTML.
    fn render(&mut self, node: &Value, parent: Layout, depth: usize) -> String {
        if node.get("enabled").and_then(Value::as_bool) == Some(false) || node.get("visible").and_then(Value::as_bool) == Some(false) || depth > 64 {
            return String::new();
        }
        let kind = node.get("type").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
        let mut declarations: Vec<(String, String)> = Vec::new();
        match kind.as_str() {
            "ref" | "instance" => match self.instance(node, depth) {
                Some(tree) => self.render(&tree, parent, depth + 1),
                None => String::new(),
            },
            "frame" | "group" | "rectangle" | "ellipse" | "variants" | "line" => {
                self.common(node, parent, &mut declarations);
                let layout = layout_of(node, &kind);
                match layout {
                    Layout::Row | Layout::Column => {
                        declarations.push(("display".to_owned(), "flex".to_owned()));
                        declarations.push(("flex-direction".to_owned(), (if layout == Layout::Row { "row" } else { "column" }).to_owned()));
                        if let Some(gap) = node.get("gap").and_then(length).filter(|gap| gap != "0") {
                            declarations.push(("gap".to_owned(), gap));
                        }
                        let justify = match text_of(node, &["justifyContent", "justify"]).unwrap_or("start").to_ascii_lowercase().as_str() {
                            "center" => "center",
                            "end" => "flex-end",
                            "space_between" | "space-between" => "space-between",
                            "space_around" | "space-around" => "space-around",
                            "space_evenly" | "space-evenly" => "space-evenly",
                            _ => "flex-start",
                        };
                        let align = match text_of(node, &["alignItems", "align"]).unwrap_or("start").to_ascii_lowercase().as_str() {
                            "center" => "center",
                            "end" => "flex-end",
                            "stretch" => "stretch",
                            "baseline" => "baseline",
                            _ => "flex-start",
                        };
                        declarations.push(("justify-content".to_owned(), justify.to_owned()));
                        declarations.push(("align-items".to_owned(), align.to_owned()));
                        if node.get("wrap").and_then(Value::as_bool) == Some(true) {
                            declarations.push(("flex-wrap".to_owned(), "wrap".to_owned()));
                        }
                    }
                    // Placed children are placed in this box.
                    Layout::Free if parent != Layout::Free => declarations.push(("position".to_owned(), "relative".to_owned())),
                    Layout::Free => {}
                }
                if let Some(padding) = node.get("padding").and_then(sides).filter(|padding| padding != "0") {
                    declarations.push(("padding".to_owned(), padding));
                    declarations.push(("box-sizing".to_owned(), "border-box".to_owned()));
                }
                if kind == "line" {
                    let shade = self.paint(node.get("stroke").and_then(|stroke| stroke.get("fill")).or_else(|| node.get("fill"))).unwrap_or_else(|| "currentColor".to_owned());
                    declarations.push(("border-top".to_owned(), format!("{} solid {shade}", node.get("stroke").and_then(|stroke| stroke.get("thickness")).and_then(length).unwrap_or_else(|| "1px".to_owned()))));
                } else {
                    if let Some(fill) = node.get("fill") {
                        self.background(fill, &mut declarations);
                    }
                    self.stroke(node, &mut declarations);
                }
                if kind == "ellipse" {
                    declarations.push(("border-radius".to_owned(), "50%".to_owned()));
                } else if let Some(radius) = node.get("cornerRadius").or_else(|| node.get("radius")).and_then(sides).filter(|radius| radius != "0") {
                    declarations.push(("border-radius".to_owned(), radius));
                }
                if node.get("clip").and_then(Value::as_bool) == Some(true) || node.get("clipContent").and_then(Value::as_bool) == Some(true) {
                    declarations.push(("overflow".to_owned(), "hidden".to_owned()));
                }
                self.effects(node, &mut declarations);
                let children: Vec<Value> = node.get("children").and_then(Value::as_array).cloned().unwrap_or_default();
                // A set of variants shows as its first one.
                let shown = if kind == "variants" { children.into_iter().take(1).collect() } else { children };
                let inner: String = shown.iter().map(|child| self.render(child, layout, depth + 1)).collect();
                Self::element("div", &declarations, node, &inner)
            }
            "text" => {
                self.common(node, parent, &mut declarations);
                declarations.push(("margin".to_owned(), "0".to_owned()));
                if let Some(shade) = self.paint(node.get("fill").or_else(|| node.get("color"))) {
                    declarations.push(("color".to_owned(), shade));
                }
                if let Some(family) = node.get("fontFamily") {
                    match family {
                        Value::String(text) if text.starts_with('$') => declarations.push(("font-family".to_owned(), format!("var({})", property_name(text)))),
                        Value::String(text) if !text.is_empty() => declarations.push(("font-family".to_owned(), format!("\"{}\", sans-serif", text.replace('"', "")))),
                        _ => {}
                    }
                }
                if let Some(size) = node.get("fontSize").and_then(length) {
                    declarations.push(("font-size".to_owned(), size));
                }
                match node.get("fontWeight") {
                    Some(Value::Number(weight)) => declarations.push(("font-weight".to_owned(), weight.to_string())),
                    Some(Value::String(weight)) if weight.starts_with('$') => declarations.push(("font-weight".to_owned(), format!("var({})", property_name(weight)))),
                    Some(Value::String(weight)) if !weight.is_empty() => declarations.push(("font-weight".to_owned(), weight.to_ascii_lowercase())),
                    _ => {}
                }
                if text_of(node, &["fontStyle"]).is_some_and(|style| style.eq_ignore_ascii_case("italic")) {
                    declarations.push(("font-style".to_owned(), "italic".to_owned()));
                }
                // A line height up to 4 is a multiple of the text size; above, pixels.
                if let Some(line) = number_of(node, &["lineHeight"]) {
                    declarations.push(("line-height".to_owned(), if line <= 4.0 { number_text(line) } else { px(line) }));
                }
                if let Some(spacing) = number_of(node, &["letterSpacing"]).filter(|spacing| *spacing != 0.0) {
                    declarations.push(("letter-spacing".to_owned(), px(spacing)));
                }
                if let Some(align) = text_of(node, &["textAlign", "textAlignHorizontal"]) {
                    declarations.push(("text-align".to_owned(), align.to_ascii_lowercase().replace("justified", "justify")));
                }
                let content = match node.get("content").or_else(|| node.get("text")).or_else(|| node.get("characters")) {
                    Some(Value::String(text)) => text.clone(),
                    // Runs of styled text: their words, in order.
                    Some(Value::Array(runs)) => runs.iter().filter_map(|run| run.as_str().or_else(|| text_of(run, &["content", "text"]))).collect::<Vec<_>>().join(""),
                    _ => String::new(),
                };
                if content.contains('\n') {
                    declarations.push(("white-space".to_owned(), "pre-wrap".to_owned()));
                } else if matches!(size_of(node.get("width")), Size::Fit) {
                    declarations.push(("white-space".to_owned(), "nowrap".to_owned()));
                }
                Self::element("p", &declarations, node, &escape_text(&content))
            }
            "path" | "polygon" | "vector" => {
                self.common(node, parent, &mut declarations);
                let (width, height) = (number_of(node, &["width"]).unwrap_or(24.0), number_of(node, &["height"]).unwrap_or(24.0));
                let fill = self.paint(node.get("fill")).unwrap_or_else(|| "none".to_owned());
                let stroke = match node.get("stroke") {
                    Some(Value::Object(stroke)) => self.paint(stroke.get("fill").or_else(|| stroke.get("color"))).map(|shade| {
                        format!(" stroke=\"{}\" stroke-width=\"{}\"", escape_attr(&shade), number_text(stroke.get("thickness").and_then(Value::as_f64).unwrap_or(1.0)))
                    }),
                    _ => None,
                }
                .unwrap_or_default();
                let shape = if let Some(geometry) = text_of(node, &["geometry", "path", "d"]) {
                    format!("<path d=\"{}\" fill=\"{}\"{stroke} />", escape_attr(geometry), escape_attr(&fill))
                } else {
                    // A regular polygon with its first corner at the top.
                    let corners = number_of(node, &["polygonCount", "pointCount", "sides"]).unwrap_or(3.0).max(3.0) as usize;
                    let points: Vec<String> = (0..corners)
                        .map(|corner| {
                            let angle = std::f64::consts::TAU * corner as f64 / corners as f64 - std::f64::consts::FRAC_PI_2;
                            format!("{},{}", number_text(width / 2.0 + width / 2.0 * angle.cos()), number_text(height / 2.0 + height / 2.0 * angle.sin()))
                        })
                        .collect();
                    format!("<polygon points=\"{}\" fill=\"{}\"{stroke} />", points.join(" "), escape_attr(&fill))
                };
                let style = declarations.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("; ");
                format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\" style=\"{}\">{shape}</svg>", number_text(width), number_text(height), number_text(width), number_text(height), escape_attr(&style))
            }
            "icon" | "icon_font" => {
                self.common(node, parent, &mut declarations);
                let size = number_of(node, &["width", "size", "fontSize"]).unwrap_or(24.0);
                let name = text_of(node, &["iconFontName", "icon", "name"]).unwrap_or("icon");
                declarations.push(("display".to_owned(), "inline-block".to_owned()));
                declarations.push(("font-size".to_owned(), px(size)));
                declarations.push(("line-height".to_owned(), "1".to_owned()));
                declarations.push(("overflow".to_owned(), "hidden".to_owned()));
                if let Some(family) = text_of(node, &["iconFontFamily", "set", "library"]) {
                    declarations.push(("font-family".to_owned(), format!("\"{}\"", family.replace('"', ""))));
                }
                if let Some(shade) = self.paint(node.get("fill").or_else(|| node.get("color"))) {
                    declarations.push(("color".to_owned(), shade));
                }
                let style = declarations.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("; ");
                format!("<span data-icon=\"{}\" aria-label=\"{}\" style=\"{}\">{}</span>", escape_attr(name), escape_attr(name), escape_attr(&style), escape_text(name))
            }
            "script" => {
                self.left.scripts += 1;
                String::new()
            }
            "browser" => {
                self.left.browsers += 1;
                String::new()
            }
            "note" | "sticky" | "sticky_note" => {
                self.left.notes += 1;
                String::new()
            }
            other => {
                *self.left.unknown_kinds.entry(if other.is_empty() { "untyped".to_owned() } else { other.to_owned() }).or_insert(0) += 1;
                String::new()
            }
        }
    }
}

/// Every reusable node of a tree, by its id.
fn collect_components(node: &Value, out: &mut HashMap<String, Value>) {
    if node.get("reusable").and_then(Value::as_bool) == Some(true)
        && let Some(id) = node.get("id").and_then(Value::as_str)
    {
        out.entry(id.to_owned()).or_insert_with(|| node.clone());
    }
    for child in node.get("children").and_then(Value::as_array).into_iter().flatten() {
        collect_components(child, out);
    }
}

fn variable_kind(declared: Option<&str>, name: &str, value: &str) -> &'static str {
    match declared.unwrap_or("") {
        "color" => token_kinds::COLOR,
        "string" | "font" if crate::styles::kind_of(name, value) == token_kinds::FONT => token_kinds::FONT,
        _ => crate::styles::kind_of(name, value),
    }
}

/// A variable's value as CSS: a colour or text as written, a number as pixels unless the
/// variable is a weight, an opacity or a line height.
fn variable_css(name: &str, value: &Value) -> Option<String> {
    match value {
        Value::String(text) if text.starts_with('$') => Some(format!("var({})", property_name(text))),
        Value::String(text) => Some(text.clone()).filter(|text| !text.trim().is_empty()),
        Value::Number(number) => {
            let number = number.as_f64()?;
            let lower = name.to_ascii_lowercase();
            let bare = ["weight", "opacity", "line", "leading", "ratio", "scale", "z-index", "zindex"].iter().any(|word| lower.contains(word));
            Some(if bare { number_text(number) } else { px(number) })
        }
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// The file's variables as a stylesheet and as tokens: the default theme's values on the root,
/// every other theme's under `[data-<axis>="<value>"]`.
fn variables(file: &str, root: &Value) -> (String, Vec<Token>) {
    let Some(declared) = root.get("variables").and_then(Value::as_object) else { return (String::new(), Vec::new()) };
    // The first value of each theme axis is its default.
    let defaults: HashMap<&str, &str> = root
        .get("themes")
        .and_then(Value::as_object)
        .map(|themes| themes.iter().filter_map(|(axis, values)| values.as_array()?.first()?.as_str().map(|first| (axis.as_str(), first))).collect())
        .unwrap_or_default();
    let mut on_root: Vec<(String, String)> = Vec::new();
    let mut themed: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut tokens = Vec::new();
    for (name, variable) in declared {
        let property = property_name(name);
        let kind = variable.get("type").and_then(Value::as_str);
        let values = variable.get("value").unwrap_or(variable);
        let mut default: Option<String> = None;
        match values {
            Value::Array(per_theme) => {
                for entry in per_theme {
                    let Some(written) = variable_css(name, entry.get("value").unwrap_or(entry)) else { continue };
                    let theme: Vec<(&str, &str)> = entry.get("theme").and_then(Value::as_object).map(|theme| theme.iter().filter_map(|(axis, value)| value.as_str().map(|value| (axis.as_str(), value))).collect()).unwrap_or_default();
                    let is_default = theme.iter().all(|(axis, value)| defaults.get(axis) == Some(value));
                    if is_default && default.is_none() {
                        default = Some(written);
                    } else if !theme.is_empty() {
                        let selector: String = theme.iter().map(|(axis, value)| format!("[data-{}=\"{}\"]", axis.to_ascii_lowercase().replace(|ch: char| !ch.is_ascii_alphanumeric(), "-"), value.replace('"', ""))).collect();
                        themed.entry(selector).or_default().push((property.clone(), written));
                    }
                }
            }
            other => default = variable_css(name, other),
        }
        if let Some(value) = default {
            tokens.push(Token { kind: variable_kind(kind, name, &value).to_owned(), name: property.clone(), value: value.clone(), source: file.to_owned() });
            on_root.push((property, value));
        }
    }
    let mut css = String::new();
    if !on_root.is_empty() {
        css.push_str(":root {\n");
        for (name, value) in &on_root {
            css.push_str(&format!("  {name}: {value};\n"));
        }
        css.push_str("}\n");
    }
    for (selector, declarations) in &themed {
        css.push_str(&format!("{selector} {{\n"));
        for (name, value) in declarations {
            css.push_str(&format!("  {name}: {value};\n"));
        }
        css.push_str("}\n");
    }
    (css, tokens)
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {many}") }
}

/// Convert a `.pen` file. `scratch` is a folder of this run's own for the image files the design
/// names (they become the mockup's assets).
pub fn convert(path: &Path, text: &str, scratch: &Path) -> Result<Converted, RpcError> {
    let root: Value = serde_json::from_str(text).map_err(|error| RpcError::invalid_params(format!("{} is not a .pen file: it does not parse as JSON ({error}). Export the design from pen.dev again, then import that file.", path.display())))?;
    // The layers stand under `children` (under a `document` in some versions of the format).
    let children = root.get("children").or_else(|| root.get("document").and_then(|document| document.get("children"))).and_then(Value::as_array).filter(|children| !children.is_empty()).ok_or_else(|| {
        RpcError::invalid_params(format!("{} holds no layers (no `children`). Open it in pen.dev, add a frame, then import it again.", path.display()))
    })?;
    let file = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "design.pen".to_owned());
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut pen = Pen { folder, components: HashMap::new(), left: LeftOut::default(), assets: Vec::new() };
    for child in children {
        collect_components(child, &mut pen.components);
    }
    // Components of the files this one imports (a map of names to paths, or a list of paths).
    let imported: Vec<String> = match root.get("imports") {
        Some(Value::Object(imports)) => imports.values().filter_map(|import| import.as_str().or_else(|| text_of(import, &["path", "file", "src"]))).map(str::to_owned).collect(),
        Some(Value::Array(imports)) => imports.iter().filter_map(|import| import.as_str().or_else(|| text_of(import, &["path", "file", "src"]))).map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    for import in imported {
        match std::fs::read_to_string(folder.join(&import)).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
            Some(library) => {
                collect_components(&library, &mut pen.components);
                if let Some(document) = library.get("document") {
                    collect_components(document, &mut pen.components);
                }
            }
            None => pen.left.unread_imports.push(import),
        }
    }

    let (sheet, tokens) = variables(&file, &root);
    // Screens: the top-level frames that are not components; a file of components only shows them.
    let is_frame = |node: &&Value| node.get("type").and_then(Value::as_str) == Some("frame");
    let reusable = |node: &&Value| node.get("reusable").and_then(Value::as_bool) == Some(true);
    let mut frames: Vec<&Value> = children.iter().filter(is_frame).filter(|node| !reusable(node)).collect();
    if frames.is_empty() {
        frames = children.iter().filter(is_frame).collect();
    }
    if frames.is_empty() {
        return Err(RpcError::invalid_params(format!("{} holds no frame at its top level, so there is no screen to make. Put the design in a frame in pen.dev, then import it again.", path.display())));
    }
    pen.left.loose = children.iter().filter(|node| !is_frame(node) && !matches!(node.get("type").and_then(Value::as_str), Some("note" | "script" | "browser"))).count();
    for node in children.iter().filter(|node| !is_frame(node)) {
        match node.get("type").and_then(Value::as_str) {
            Some("note") => pen.left.notes += 1,
            Some("script") => pen.left.scripts += 1,
            Some("browser") => pen.left.browsers += 1,
            _ => {}
        }
    }

    let mut screens = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        // The frame is the screen: it stands at the top left, whatever its place on the canvas.
        let mut placed = (*frame).clone();
        if let Some(object) = placed.as_object_mut() {
            object.remove("x");
            object.remove("y");
        }
        let markup = pen.render(&placed, Layout::Column, 0);
        let side = |name: &str| frame.get(name).and_then(Value::as_f64).filter(|side| *side >= 1.0).map(|side| side.round() as u32);
        screens.push(ConvertedScreen {
            name: text_of(frame, &["name"]).map(str::to_owned).unwrap_or_else(|| format!("Screen {}", index + 1)),
            html: format!("<body style=\"margin: 0\">{markup}</body>"),
            css: sheet.clone(),
            width: side("width"),
            height: side("height"),
        });
    }

    // Components: every reusable node, as a part with its markup.
    let mut components: Vec<(String, Value)> = pen.components.iter().map(|(id, node)| (id.clone(), node.clone())).collect();
    components.sort_by(|a, b| a.0.cmp(&b.0));
    let mut parts: Vec<Part> = Vec::new();
    for (id, node) in components {
        let name = text_of(&node, &["name"]).unwrap_or(&id).to_owned();
        if parts.iter().any(|part| part.name == name) {
            continue;
        }
        let mut alone = node.clone();
        if let Some(object) = alone.as_object_mut() {
            object.remove("x");
            object.remove("y");
        }
        let markup = pen.render(&alone, Layout::Column, 0);
        if !markup.is_empty() {
            parts.push(Part { name, source: file.clone(), html: Some(markup) });
        }
    }

    // The image files the design names, gathered for the mockup's assets.
    let assets_dir = if pen.assets.is_empty() {
        None
    } else {
        let dir = scratch.join("assets");
        std::fs::create_dir_all(&dir).map_err(|error| RpcError::internal(format!("cannot create {}: {error}", dir.display())))?;
        for (source, name) in &pen.assets {
            std::fs::copy(source, dir.join(name)).map_err(|error| RpcError::internal(format!("cannot copy {}: {error}", source.display())))?;
        }
        Some(dir)
    };

    let left = &pen.left;
    let mut items = Vec::new();
    if left.scripts > 0 {
        items.push(plural(left.scripts, "script node", "script nodes"));
    }
    if left.browsers > 0 {
        items.push(plural(left.browsers, "browser layer", "browser layers"));
    }
    if left.shaders > 0 {
        items.push(plural(left.shaders, "shader or mesh fill", "shader and mesh fills"));
    }
    if left.notes > 0 {
        items.push(plural(left.notes, "note", "notes"));
    }
    if left.loose > 0 {
        items.push(plural(left.loose, "layer outside every frame", "layers outside every frame"));
    }
    for (kind, count) in &left.unknown_kinds {
        items.push(format!("{} of the kind `{kind}`", plural(*count, "layer", "layers")));
    }
    let mut notes = Vec::new();
    if !items.is_empty() {
        notes.push(format!("Not converted, because they have no form in HTML: {}.", items.join(", ")));
    }
    if left.unknown_refs > 0 {
        notes.push(format!("{} of a component this file does not hold {} left out.", plural(left.unknown_refs, "instance", "instances"), if left.unknown_refs == 1 { "was" } else { "were" }));
    }
    if !left.unread_imports.is_empty() {
        notes.push(format!("The imported {} {} could not be read, so {} components are missing.", if left.unread_imports.len() == 1 { "file" } else { "files" }, left.unread_imports.join(", "), if left.unread_imports.len() == 1 { "its" } else { "their" }));
    }
    let title = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).filter(|stem| !stem.is_empty()).unwrap_or_else(|| "Imported design".to_owned());
    Ok(Converted { title, screens, tokens, parts, notes, assets_dir })
}
