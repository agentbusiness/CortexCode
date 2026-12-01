//! `design.compare.run`: the built page against a screen, part by part.
//!
//! Both are opened in background tabs at the screen's size (`browser.open {background: true,
//! width, height}`) and measured by the browser (`browser.measure {attr: "data-cx"}`), whose
//! answer is taken exactly as it comes:
//!
//! - `parts`: every element that carries the attribute, with its `box`, its `styles` (a fixed
//!   list of computed styles) and, when it stands inside another part, that part as `parent`.
//!   `text` is there only for a part that holds no other part. A part that is in the page but
//!   not drawn has a box of zeros.
//! - `overflow`: the parts that spill out of their box or the page; `overlap`: pairs of sibling
//!   parts whose boxes cover each other; `fonts_ready`: whether the page's fonts had loaded.
//!
//! The host compares, in the order a person sees a difference:
//!
//! 1. a part of the screen that the built page lacks, or holds without showing it;
//! 2. where a part sits (also: inside which part);
//! 3. how large it is;
//! 4. what it says;
//! 5. its colours, then its type, then its spacing and layout;
//! 6. parts only the built page has, overflow and overlap.
//!
//! What only follows from another difference is left out: a part moved with its parent, an
//! inherited style that differs because the parent's does, a part inside a missing part.
//!
//! The comparison runs at every width the mockup has a screen for: a screen with the same name
//! and a width after it (`Reports · 390`, `Reports @768px`, `Reports (mobile)`) is that screen at
//! that width, compared against the same built page opened that wide. A screen that shows a
//! state (`Reports · hover`, `Menu · open`) is compared only for the presence and the text of
//! its parts, because the built page is not in that state when it is opened; the result says so.
//!
//! Each difference is one plain sentence; the model gets them one at a time. Its `source` is the
//! element's exact place (`file:line:col`) when the built page is stamped (`data-cx-src`, a
//! preview started with the stamping plugin); else the
//! place of the part's `data-cx` in the project's files, looked for first in the files the memory
//! plugin's search names for the screen and the part, then in the project's other markup files;
//! a part that is not written with its id anywhere gets the place of the component the built
//! page draws it in.

use crate::browser;
use crate::color;
use crate::html::{Document, collapse, label};
use crate::service::Core;
use crate::store::ScreenRecord;
use crate::styles;
use cc_protocol::contracts::design::{CompareParams, CompareResult, Difference};
use cc_protocol::{RpcError, codes};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// A part's box may be off by this many CSS pixels.
const BOX_PX: f64 = 2.0;
/// Two colours this far apart (CIEDE2000) look the same.
const COLOUR_DELTA: f64 = 2.0;

/// How two values of a style are held to each other.
#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Colour,
    /// One colour per side.
    Colours,
    /// Lengths, each within this many pixels (`normal` is 0).
    Lengths(f64),
    Weight,
    /// The first family that is named.
    Family,
    /// A plain number within this much.
    Number(f64),
    /// The same word (`start` is `left`, `end` is `right`).
    Word,
    /// Whether the part is laid out as a row, a grid or neither, or is not there at all.
    Layout,
}

/// The ranks differences are ordered by.
const MISSING: u8 = 0;
const POSITION: u8 = 1;
const SIZE: u8 = 2;
const TEXT: u8 = 3;
const COLOUR: u8 = 4;
const TYPE: u8 = 5;
const SPACING: u8 = 6;
const EXTRA: u8 = 7;
const SPILL: u8 = 8;

/// The styles the browser measures, each with its rule and its rank.
const STYLES: &[(&str, Rule, u8)] = &[
    ("color", Rule::Colour, COLOUR),
    ("background-color", Rule::Colour, COLOUR),
    ("border-color", Rule::Colours, COLOUR),
    ("opacity", Rule::Number(0.05), COLOUR),
    ("font-size", Rule::Lengths(1.0), TYPE),
    ("font-weight", Rule::Weight, TYPE),
    ("font-family", Rule::Family, TYPE),
    ("line-height", Rule::Lengths(2.0), TYPE),
    ("letter-spacing", Rule::Lengths(0.5), TYPE),
    ("text-align", Rule::Word, TYPE),
    ("border-radius", Rule::Lengths(1.0), SPACING),
    ("border-top-width", Rule::Lengths(1.0), SPACING),
    ("padding-top", Rule::Lengths(2.0), SPACING),
    ("padding-right", Rule::Lengths(2.0), SPACING),
    ("padding-bottom", Rule::Lengths(2.0), SPACING),
    ("padding-left", Rule::Lengths(2.0), SPACING),
    ("margin-top", Rule::Lengths(2.0), SPACING),
    ("margin-right", Rule::Lengths(2.0), SPACING),
    ("margin-bottom", Rule::Lengths(2.0), SPACING),
    ("margin-left", Rule::Lengths(2.0), SPACING),
    ("gap", Rule::Lengths(2.0), SPACING),
    ("display", Rule::Layout, SPACING),
    ("flex-direction", Rule::Word, SPACING),
    ("justify-content", Rule::Word, SPACING),
    ("align-items", Rule::Word, SPACING),
];
/// Styles a part takes from its parent: a difference the parent also has is the parent's.
const INHERITED: &[&str] = &["color", "font-size", "font-weight", "font-family", "line-height", "letter-spacing", "text-align"];
/// Styles that say something only for a part laid out as a row or a grid.
const OF_LAYOUT: &[&str] = &["flex-direction", "justify-content", "align-items", "gap"];

/// One part as the browser measured it.
#[derive(Debug, Clone, Default)]
struct Measured {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// Its own text; None for a part that holds other parts.
    text: Option<String>,
    styles: HashMap<String, String>,
    /// The part it stands in, on that page.
    parent: Option<String>,
}

impl Measured {
    /// A part that is in the page but not drawn is measured as a box of zeros.
    fn drawn(&self) -> bool {
        self.w > 0.0 || self.h > 0.0
    }
}

/// One page as the browser measured it.
#[derive(Debug, Default)]
struct Measure {
    order: Vec<String>,
    parts: HashMap<String, Measured>,
    overflow: HashSet<String>,
    overlap: HashSet<(String, String)>,
    fonts_ready: bool,
}

fn measure_of(value: &Value) -> Measure {
    let mut measure = Measure { fonts_ready: value.get("fonts_ready").and_then(Value::as_bool).unwrap_or(true), ..Measure::default() };
    for item in value.get("parts").and_then(Value::as_array).into_iter().flatten() {
        let Some(part) = item.get("part").and_then(Value::as_str).filter(|part| !part.is_empty()) else { continue };
        let side = |name: &str| item.get("box").and_then(|b| b.get(name)).and_then(Value::as_f64).unwrap_or(0.0);
        let styles = item
            .get("styles")
            .and_then(Value::as_object)
            .map(|styles| styles.iter().filter_map(|(name, value)| value.as_str().map(|value| (name.clone(), value.trim().to_owned()))).collect())
            .unwrap_or_default();
        let measured = Measured {
            x: side("x"),
            y: side("y"),
            w: side("w"),
            h: side("h"),
            text: item.get("text").and_then(Value::as_str).map(collapse),
            styles,
            parent: item.get("parent").and_then(Value::as_str).filter(|parent| !parent.is_empty()).map(str::to_owned),
        };
        // An id written twice in a page: the first element stands for the part.
        if !measure.parts.contains_key(part) {
            measure.parts.insert(part.to_owned(), measured);
            measure.order.push(part.to_owned());
        }
    }
    measure.overflow = value.get("overflow").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    for pair in value.get("overlap").and_then(Value::as_array).into_iter().flatten() {
        let names: Vec<&str> = pair.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if let [first, second] = names[..] {
            // Unordered: (a, b) and (b, a) are one pair.
            let (first, second) = if first <= second { (first, second) } else { (second, first) };
            measure.overlap.insert((first.to_owned(), second.to_owned()));
        }
    }
    measure
}

/// What a part is called in a sentence: "the Export button", "the heading "Reports" (p4)".
struct Names<'a> {
    doc: &'a Document,
    reference: &'a Measure,
}

impl Names<'_> {
    fn kind(&self, part: &str) -> &'static str {
        let Some(element) = self.doc.element(part) else { return "part" };
        match element.name.as_str() {
            "button" => "button",
            "a" => "link",
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
            "img" | "picture" | "svg" => "image",
            "input" | "textarea" | "select" => "field",
            "label" => "label",
            "p" => "paragraph",
            "li" => "list item",
            "ul" | "ol" => "list",
            "table" => "table",
            "nav" => "navigation",
            "header" => "header",
            "footer" => "footer",
            "form" => "form",
            "body" => "screen",
            _ => "part",
        }
    }

    /// What the part says or is labelled, when that is short enough to name it.
    fn said(&self, part: &str) -> String {
        let measured = self.reference.parts.get(part).and_then(|measured| measured.text.clone()).unwrap_or_default();
        let text = if measured.is_empty() {
            // A part that holds other parts has no text of its own: its label, if it has one.
            self.doc.element(part).map(label).filter(|name| self.doc.element(part).is_some_and(|element| !name.eq_ignore_ascii_case(&element.name))).unwrap_or_default()
        } else {
            measured
        };
        if text.chars().count() <= 40 { text } else { String::new() }
    }

    /// The name with "the", for the middle of a sentence.
    fn the(&self, part: &str) -> String {
        let kind = self.kind(part);
        let text = self.said(part);
        match (kind, !text.is_empty()) {
            ("screen", _) => "the screen".to_owned(),
            ("button" | "link" | "field" | "label", true) => format!("the {text} {kind}"),
            (_, true) => format!("the {kind} \"{text}\" ({part})"),
            (_, false) => format!("the {kind} {part}"),
        }
    }

    /// The name starting a sentence.
    fn start(&self, part: &str) -> String {
        let name = self.the(part);
        format!("T{}", &name[1..])
    }
}

fn px(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0} px") } else { format!("{rounded} px") }
}

/// A CSS length in pixels (`12px`, `12`, `0`); `normal` is no extra space.
fn length(value: &str) -> Option<f64> {
    let value = value.trim();
    if value == "normal" {
        return Some(0.0);
    }
    value.trim_end_matches("px").trim().parse::<f64>().ok()
}

/// A value's words, with what stands in parentheses kept as one word (`rgb(0, 0, 0) rgb(1, 1, 1)`).
fn words(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut depth = 0usize;
    for ch in value.trim().chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if ch.is_whitespace() && depth == 0 {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// A shorthand's values as its four sides (`border-radius`, `border-color`).
fn four(value: &str) -> Vec<String> {
    let parts: Vec<String> = words(value).into_iter().filter(|part| part != "/").collect();
    match parts.len() {
        1 => vec![parts[0].clone(); 4],
        2 => vec![parts[0].clone(), parts[1].clone(), parts[0].clone(), parts[1].clone()],
        3 => vec![parts[0].clone(), parts[1].clone(), parts[2].clone(), parts[1].clone()],
        _ => parts,
    }
}

fn weight(value: &str) -> String {
    match value.trim() {
        "normal" => "400".to_owned(),
        "bold" => "700".to_owned(),
        other => other.to_owned(),
    }
}

fn first_family(value: &str) -> String {
    value.split(',').next().unwrap_or("").trim().trim_matches(['"', '\'']).to_ascii_lowercase()
}

fn word(value: &str) -> &str {
    match value.trim() {
        "start" | "flex-start" => "left",
        "end" | "flex-end" => "right",
        "normal" => "stretch",
        other => other,
    }
}

/// `flex`, `grid`, `none` or `flow`: what kind of layout a `display` is.
fn layout(display: &str) -> &'static str {
    let display = display.trim();
    if display == "none" {
        "none"
    } else if display.contains("flex") {
        "flex"
    } else if display.contains("grid") {
        "grid"
    } else {
        "flow"
    }
}

/// Whether two values of a style are the same within the rule.
fn same(property: &str, rule: Rule, expected: &str, actual: &str) -> bool {
    if expected == actual {
        return true;
    }
    match rule {
        Rule::Colour => match (color::parse(expected), color::parse(actual)) {
            (Some(first), Some(second)) => color::difference(first, second) <= COLOUR_DELTA,
            _ => false,
        },
        Rule::Colours => {
            let (first, second) = (four(expected), four(actual));
            first.len() == second.len()
                && first.iter().zip(&second).all(|(a, b)| match (color::parse(a), color::parse(b)) {
                    (Some(a), Some(b)) => color::difference(a, b) <= COLOUR_DELTA,
                    _ => a == b,
                })
        }
        Rule::Weight => weight(expected) == weight(actual),
        Rule::Family => first_family(expected) == first_family(actual),
        Rule::Number(tolerance) => match (expected.trim().parse::<f64>(), actual.trim().parse::<f64>()) {
            (Ok(a), Ok(b)) => (a - b).abs() <= tolerance,
            _ => false,
        },
        Rule::Word => word(expected) == word(actual),
        Rule::Layout => layout(expected) == layout(actual),
        Rule::Lengths(tolerance) => {
            let split = |value: &str| if property == "border-radius" { four(value) } else if property == "gap" { let parts = words(value); if parts.len() == 1 { vec![parts[0].clone(); 2] } else { parts } } else { words(value) };
            let (first, second) = (split(expected), split(actual));
            first.len() == second.len()
                && first.iter().zip(&second).all(|(a, b)| match (length(a), length(b)) {
                    (Some(a), Some(b)) => (a - b).abs() <= tolerance,
                    _ => a == b,
                })
        }
    }
}

/// How a style reads in a sentence.
fn style_words(property: &str) -> String {
    match property {
        "color" => "text colour".to_owned(),
        "background-color" => "background colour".to_owned(),
        "border-color" => "border colour".to_owned(),
        "font-size" => "text size".to_owned(),
        "font-weight" => "text weight".to_owned(),
        "font-family" => "font".to_owned(),
        "line-height" => "line height".to_owned(),
        "letter-spacing" => "letter spacing".to_owned(),
        "text-align" => "text alignment".to_owned(),
        "border-radius" => "corner radius".to_owned(),
        "border-top-width" => "border width".to_owned(),
        "display" => "layout".to_owned(),
        "flex-direction" => "direction of the row".to_owned(),
        "justify-content" => "spreading along the row".to_owned(),
        "align-items" => "alignment across the row".to_owned(),
        other => other.replace('-', " "),
    }
}

/// A difference with where it stands among the others.
struct Found {
    /// What a person sees first comes first.
    rank: u8,
    /// Within a rank: the larger, or the earlier in the page, first.
    weight: f64,
    difference: Difference,
}

fn found(rank: u8, weight: f64, part: &str, property: &str, expected: String, actual: String, text: String) -> Found {
    Found { rank, weight, difference: Difference { part: part.to_owned(), property: property.to_owned(), expected, actual, text, source: None, width: None } }
}

/// What one comparison found.
struct Compared {
    found: Vec<Found>,
    /// The parts with a difference.
    flawed: HashSet<String>,
    /// The parts both pages have.
    common: Vec<String>,
}

/// The differences between a screen and the built page. `at`: said after "than approved" and
/// the like when the comparison is not the screen's own (` at 390 px wide`, ` in the hover
/// state`), else empty. `presence_and_text`: compare only whether each part is there and what
/// it says.
fn differences(doc: &Document, reference: &Measure, built: &Measure, at: &str, presence_and_text: bool) -> Compared {
    let names = Names { doc, reference };
    let doc_parents = doc.parents();
    // The screen's structure: as measured, else as written.
    let parent_of = |part: &str| reference.parts.get(part).and_then(|measured| measured.parent.as_deref()).or_else(|| doc_parents.get(part).map(String::as_str));
    let root = doc.root_part();
    let is_root = |part: &str| root.as_deref() == Some(part);
    let mut all: Vec<Found> = Vec::new();

    // Where each page's parts are measured from: the root part, or the common parts' top left.
    let common: Vec<&String> = reference.order.iter().filter(|part| built.parts.contains_key(*part)).collect();
    let shown = |measure: &Measure| {
        let (mut x, mut y) = (f64::INFINITY, f64::INFINITY);
        for part in common.iter().filter(|part| !is_root(part.as_str())) {
            if let Some(measured) = measure.parts.get(part.as_str()).filter(|measured| measured.drawn()) {
                x = x.min(measured.x);
                y = y.min(measured.y);
            }
        }
        (x, y)
    };
    let rooted = |measure: &Measure| root.as_ref().and_then(|root| measure.parts.get(root)).filter(|root| root.drawn()).map(|root| (root.x, root.y));
    let (reference_origin, built_origin) = match (rooted(reference), rooted(built)) {
        (Some(first), Some(second)) => (first, second),
        // The built page has no root part: line the two up by the parts they share.
        _ => (shown(reference), shown(built)),
    };
    let finite = |(x, y): (f64, f64)| (if x.is_finite() { x } else { 0.0 }, if y.is_finite() { y } else { 0.0 });
    let (reference_origin, built_origin) = (finite(reference_origin), finite(built_origin));

    // How far each shared, drawn part moved, for telling a part that moved from one carried along.
    let mut moved: HashMap<&str, (f64, f64)> = HashMap::new();
    for part in &common {
        let (expected, actual) = (&reference.parts[*part], &built.parts[*part]);
        if expected.drawn() && actual.drawn() {
            let dx = (actual.x - built_origin.0) - (expected.x - reference_origin.0);
            let dy = (actual.y - built_origin.1) - (expected.y - reference_origin.1);
            moved.insert(part.as_str(), (dx, dy));
        }
    }

    let mut flawed: HashSet<String> = HashSet::new();
    for (position, part) in reference.order.iter().enumerate() {
        let part = part.as_str();
        let expected = &reference.parts[part];
        let place = -(position as f64);
        let Some(actual) = built.parts.get(part) else {
            if !is_root(part) {
                // A part inside a missing part is missing with it.
                let parent_missing = parent_of(part).is_some_and(|parent| !is_root(parent) && reference.parts.contains_key(parent) && !built.parts.contains_key(parent));
                if !parent_missing {
                    let text = format!("{} is missing from the built page{at}. Add it with data-cx=\"{part}\".", names.start(part));
                    all.push(found(MISSING, place, part, "presence", "present".to_owned(), "missing".to_owned(), text));
                }
                flawed.insert(part.to_owned());
            }
            continue;
        };
        let before = all.len();
        let parent = parent_of(part);

        // In the page but not drawn: nothing else of it can be compared.
        if expected.drawn() && !actual.drawn() && !is_root(part) {
            let parent_hidden = parent.is_some_and(|parent| reference.parts.get(parent).is_some_and(Measured::drawn) && built.parts.get(parent).is_some_and(|parent| !parent.drawn()));
            if !parent_hidden {
                let text = format!("{} is in the built page but is not shown{at}: it is hidden or has no size. Show it as the approved screen does.", names.start(part));
                all.push(found(MISSING, place, part, "presence", "shown".to_owned(), "hidden".to_owned(), text));
            }
            flawed.insert(part.to_owned());
            continue;
        }

        if let (Some(was), Some(is)) = (&expected.text, &actual.text)
            && was != is
        {
            let text = format!("{} says \"{is}\"{at} but the approved screen says \"{was}\".", names.start(part));
            all.push(found(TEXT, place, part, "text", was.clone(), is.clone(), text));
        }

        if presence_and_text || !expected.drawn() {
            if all.len() > before {
                flawed.insert(part.to_owned());
            }
            continue;
        }

        if !is_root(part) {
            // Inside another part than approved: said once, in place of how far it moved.
            let built_parent = actual.parent.as_deref();
            let reparented = match (parent, built_parent) {
                (Some(was), Some(is)) => was != is && built.parts.contains_key(was) && reference.parts.contains_key(is),
                _ => false,
            };
            if let (true, Some(was), Some(is)) = (reparented, parent, built_parent) {
                let text = format!("{} stands inside {} on the built page{at}; on the approved screen it is inside {}.", names.start(part), names.the(is), names.the(was));
                all.push(found(POSITION, place, part, "parent", was.to_owned(), is.to_owned(), text));
            } else {
                let (dx, dy) = moved.get(part).copied().unwrap_or((0.0, 0.0));
                // A part that moved exactly as its parent did was carried along.
                let carried = parent.and_then(|parent| moved.get(parent)).is_some_and(|(px, py)| (px - dx).abs() <= 1.0 && (py - dy).abs() <= 1.0 && (px.abs() > BOX_PX || py.abs() > BOX_PX));
                if !carried {
                    for (property, delta, more, less) in [("y", dy, "lower", "higher"), ("x", dx, "further right", "further left")] {
                        if delta.abs() > BOX_PX {
                            let text = format!("{} sits {} {} than approved{at}.", names.start(part), px(delta.abs()), if delta > 0.0 { more } else { less });
                            all.push(found(POSITION, delta.abs(), part, property, "0 px".to_owned(), px(delta), text));
                        }
                    }
                }
            }

            for (property, was, is, more, less) in [("width", expected.w, actual.w, "wider", "narrower"), ("height", expected.h, actual.h, "taller", "shorter")] {
                let delta = is - was;
                if delta.abs() > BOX_PX {
                    let text = format!("{} is {} {} than approved{at} ({} instead of {}).", names.start(part), px(delta.abs()), if delta > 0.0 { more } else { less }, px(is), px(was));
                    all.push(found(SIZE, delta.abs(), part, property, px(was), px(is), text));
                }
            }
        }

        let laid_out = expected.styles.get("display").is_some_and(|display| layout(display) != "flow");
        for (property, rule, rank) in STYLES {
            let (Some(was), Some(is)) = (expected.styles.get(*property), actual.styles.get(*property)) else { continue };
            if (OF_LAYOUT.contains(property) && !laid_out) || same(property, *rule, was, is) {
                continue;
            }
            // The parent differs in the same way: the difference is the parent's.
            if INHERITED.contains(property)
                && let Some(parent) = parent
                && let (Some(parent_was), Some(parent_is)) = (reference.parts.get(parent).and_then(|p| p.styles.get(*property)), built.parts.get(parent).and_then(|p| p.styles.get(*property)))
                && parent_was == was
                && parent_is == is
            {
                continue;
            }
            let weight = match rule {
                Rule::Colour => color::parse(was).zip(color::parse(is)).map(|(a, b)| color::difference(a, b)).unwrap_or(100.0),
                _ => place,
            };
            let text = format!("The {} of {} is {is}{at}; approved is {was}.", style_words(property), names.the(part));
            all.push(found(*rank, weight, part, property, was.clone(), is.clone(), text));
        }
        if all.len() > before {
            flawed.insert(part.to_owned());
        }
    }

    if !presence_and_text {
        for part in &built.order {
            let part = part.as_str();
            if reference.parts.contains_key(part) || is_root(part) {
                continue;
            }
            // A part inside another extra part comes with it.
            if built.parts[part].parent.as_deref().is_some_and(|parent| !reference.parts.contains_key(parent)) {
                continue;
            }
            let text = format!("The built page has a part {part}{at} that the approved screen does not have. Remove it, or give it the data-cx of the part it stands for.");
            all.push(found(EXTRA, 0.0, part, "presence", "absent".to_owned(), "present".to_owned(), text));
        }
        for part in reference.order.iter().filter(|part| built.parts.get(*part).is_some_and(|actual| !reference.parts[*part].drawn() && actual.drawn())) {
            let text = format!("{} shows on the built page{at}; on the approved screen it is hidden.", names.start(part));
            all.push(found(EXTRA, 0.0, part, "presence", "hidden".to_owned(), "shown".to_owned(), text));
            flawed.insert(part.clone());
        }
        for part in built.order.iter().filter(|part| built.overflow.contains(*part) && !reference.overflow.contains(*part)) {
            let text = format!("{} overflows its container on the built page{at}; on the approved screen it fits.", names.start(part));
            all.push(found(SPILL, 0.0, part, "overflow", "fits".to_owned(), "overflows".to_owned(), text));
            flawed.insert(part.clone());
        }
        let mut overlaps: Vec<&(String, String)> = built.overlap.iter().filter(|pair| !reference.overlap.contains(*pair)).collect();
        overlaps.sort();
        for (first, second) in overlaps {
            let text = format!("{} overlaps {} on the built page{at}; on the approved screen they do not touch.", names.start(first), names.the(second));
            all.push(found(SPILL, 0.0, first, "overlap", "apart".to_owned(), format!("overlaps {second}"), text));
            flawed.insert(first.clone());
        }
    }
    Compared { found: all, flawed, common: common.into_iter().cloned().collect() }
}

// ---- widths and states ----

/// Words after a screen's name that say which state it shows.
const STATES: &[&str] = &[
    "hover", "hovered", "focus", "focused", "active", "pressed", "open", "opened", "closed", "expanded", "collapsed", "disabled", "checked", "selected", "error",
    "invalid", "loading", "empty", "filled", "visited", "dragging",
];
/// Words after a screen's name that say it is the same screen at another width.
const WIDTH_WORDS: &[&str] = &["mobile", "phone", "tablet", "desktop", "laptop", "wide", "narrow", "small", "medium", "large", "sm", "md", "lg", "xl"];
/// What may stand between a screen's name and what follows it.
const SEPARATORS: &[&str] = &[" · ", " • ", " - ", " – ", " — ", " | ", " / ", " @ ", " @", ": ", ", "];

/// A screen's name taken apart.
#[derive(Debug, Default, PartialEq)]
struct ScreenName {
    /// The name without what follows it, lowercase.
    base: String,
    /// It names a width, in words or in pixels.
    at_width: bool,
    /// The width it names in pixels.
    width: Option<u32>,
    state: Option<String>,
}

/// The last thing after a screen's name: what it is, and the name before it.
fn last_suffix(name: &str) -> Option<(&str, &str)> {
    let name = name.trim_end();
    if let Some(inner) = name.strip_suffix(')')
        && let Some(open) = inner.rfind('(')
    {
        return Some((name[..open].trim_end(), inner[open + 1..].trim()));
    }
    SEPARATORS.iter().filter_map(|separator| name.rfind(separator).map(|at| (at, separator.len()))).max_by_key(|(at, _)| *at).map(|(at, len)| (name[..at].trim_end(), name[at + len..].trim()))
}

fn screen_name(name: &str) -> ScreenName {
    let mut out = ScreenName::default();
    let mut rest = name.trim();
    // At most a width and a state follow a name, in either order.
    for _ in 0..2 {
        let Some((before, suffix)) = last_suffix(rest).filter(|(before, _)| !before.is_empty()) else { break };
        let lower = suffix.to_ascii_lowercase();
        let pixels = lower.trim_start_matches('@').trim_end_matches("px").trim().parse::<u32>().ok().filter(|width| (200..=7680).contains(width));
        if STATES.contains(&lower.as_str()) && out.state.is_none() {
            out.state = Some(lower);
        } else if (pixels.is_some() || WIDTH_WORDS.contains(&lower.as_str())) && !out.at_width {
            out.at_width = true;
            out.width = pixels;
        } else {
            break;
        }
        rest = before;
    }
    out.base = rest.to_ascii_lowercase();
    out
}

/// One screen to hold the built page to.
struct Variant {
    screen_id: String,
    html: String,
    width: u32,
    height: u32,
    state: Option<String>,
    /// The screen that was asked for.
    primary: bool,
}

// ---- where a part is in the project ----

const MARKUP: &[&str] = &[".html", ".htm", ".tsx", ".jsx", ".vue", ".svelte", ".astro", ".ts", ".js", ".mjs", ".erb", ".php", ".hbs", ".ejs", ".liquid", ".twig", ".rs", ".py", ".go"];

/// The line of `text` that writes the part's id (`data-cx="p7"`, `'data-cx': 'p7'`).
fn line_with(text: &str, part: &str) -> Option<usize> {
    let needles = [
        format!("data-cx=\"{part}\""),
        format!("data-cx='{part}'"),
        format!("data-cx={{\"{part}\"}}"),
        format!("data-cx={{'{part}'}}"),
        format!("\"data-cx\": \"{part}\""),
        format!("'data-cx': '{part}'"),
        format!("dataCx=\"{part}\""),
    ];
    text.lines().position(|line| needles.iter().any(|needle| line.contains(needle.as_str()))).map(|line| line + 1)
}

/// The files the memory plugin's search names for a text, best first.
async fn searched(core: &Core, project_id: &str, text: &str) -> Vec<String> {
    let Ok(answer) = core.frame.call("memory.search", json!({ "project_id": project_id, "text": text, "limit": 12 })).await else { return Vec::new() };
    let mut paths = Vec::new();
    for hit in answer.get("hits").and_then(Value::as_array).into_iter().flatten() {
        if let Some(path) = hit.get("symbol").and_then(|symbol| symbol.get("path")).and_then(Value::as_str).filter(|path| !path.is_empty())
            && !paths.iter().any(|known| known == path)
        {
            paths.push(path.to_owned());
        }
    }
    paths
}

/// The component each part of the built page is drawn in: the nearest element at or above it
/// that the framework names (`browser.capture` gives `data-component` on a component's top
/// element).
async fn built_components(core: &Core, tab_id: &str) -> HashMap<String, String> {
    let Ok(page) = core.frame.call("browser.capture", json!({ "tab_id": tab_id })).await else { return HashMap::new() };
    let mut owner: HashMap<String, Option<String>> = HashMap::new();
    let mut out = HashMap::new();
    for node in page.get("nodes").and_then(Value::as_array).into_iter().flatten() {
        let id = |name: &str| node.get(name).map(|id| id.to_string());
        let attr = |name: &str| node.get("attrs").and_then(|attrs| attrs.get(name)).and_then(Value::as_str).filter(|value| !value.is_empty());
        // The list is in document order: a parent's component is known before its children's.
        let component = attr("data-component").map(str::to_owned).or_else(|| id("parent").and_then(|parent| owner.get(&parent).cloned().flatten()));
        if let (Some(part), Some(component)) = (attr("data-cx"), &component) {
            out.entry(part.to_owned()).or_insert_with(|| component.clone());
        }
        if let Some(id) = id("id") {
            owner.insert(id, component);
        }
    }
    out
}

/// Each part's place in the source as the built page stamps it (`data-cx-src="file:line:col"` on
/// the part, else on the nearest element above it), as `file:line:col` relative to the project.
/// Empty when the page carries no stamps.
async fn stamped_places(core: &Core, root: &str, tab_id: &str) -> HashMap<String, String> {
    let expression = format!(
        "(() => {{ const out = {{}}; for (const el of document.querySelectorAll('[data-cx]')) {{ const part = el.getAttribute('data-cx'); if (!part || out[part]) continue; \
         const at = el.hasAttribute('{attr}') ? el : el.closest('[{attr}]'); const place = at ? at.getAttribute('{attr}') : ''; if (place) out[part] = place; }} return out; }})()",
        attr = cc_protocol::contracts::design::SOURCE_ATTR
    );
    let Ok(answer) = core.frame.call("browser.eval", json!({ "tab_id": tab_id, "expression": expression })).await else { return HashMap::new() };
    let mut out = HashMap::new();
    for (part, place) in answer.get("value").and_then(Value::as_object).into_iter().flatten() {
        let Some(place) = place.as_str() else { continue };
        let mut fields = place.rsplitn(3, ':');
        let (Some(col), Some(line), Some(file)) = (fields.next(), fields.next(), fields.next()) else { continue };
        if col.parse::<u32>().is_err() || line.parse::<u32>().is_err() {
            continue;
        }
        let Some(file) = crate::live::relative_file(root, file) else { continue };
        out.insert(part.clone(), format!("{file}:{line}:{col}"));
    }
    out
}

/// Where a component is declared, as the code graph knows it.
async fn component_place(core: &Core, project_id: &str, name: &str) -> Option<String> {
    let answer = core.frame.call("memory.symbol", json!({ "project_id": project_id, "name": name })).await.ok()?;
    answer.get("matches")?.as_array()?.iter().find_map(|found| {
        let symbol = found.get("symbol")?;
        let path = symbol.get("path")?.as_str().filter(|path| !path.is_empty() && !path.contains("node_modules/"))?;
        Some(format!("{path}:{}", symbol.get("start_line").and_then(Value::as_u64).unwrap_or(1).max(1)))
    })
}

/// Where each differing part stands in the project's source. The files are looked at in the
/// order they are likely to hold it: those the memory plugin's search names for the screen and
/// for what each part says, then the project's other markup files. A part whose id no file
/// writes gets the place of the component the built page draws it in. A part that is not found
/// keeps no source.
async fn add_sources(core: &Core, project_id: &str, screen_name: &str, labels: &HashMap<String, String>, built_tab: Option<&str>, differences: &mut [Difference]) {
    if differences.is_empty() {
        return;
    }
    let Ok(root) = styles::project_root(core, project_id).await else { return };
    let mut wanted: HashMap<String, Option<String>> = differences.iter().map(|difference| (difference.part.clone(), None)).collect();
    let mut looked: HashSet<String> = HashSet::new();
    let look = |file: &str, wanted: &mut HashMap<String, Option<String>>, looked: &mut HashSet<String>| {
        if !looked.insert(file.to_owned()) || !MARKUP.iter().any(|ending| file.to_ascii_lowercase().ends_with(ending)) {
            return;
        }
        let path = Path::new(&root).join(file);
        if std::fs::metadata(&path).map(|meta| meta.len() > 2 << 20).unwrap_or(true) {
            return;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        if !text.contains("data-cx") && !text.contains("dataCx") {
            return;
        }
        for (part, place) in wanted.iter_mut().filter(|(_, place)| place.is_none()) {
            if let Some(line) = line_with(&text, part) {
                *place = Some(format!("{file}:{line}"));
            }
        }
    };

    // 0. The built page's own stamps (`data-cx-src`, a stamped development build): each part's
    //    exact place, no search.
    if let Some(tab_id) = built_tab {
        for (part, place) in stamped_places(core, &root, tab_id).await {
            if let Some(wanted) = wanted.get_mut(&part) {
                *wanted = Some(place);
            }
        }
    }
    // 1. The files the search names for the screen, then for what each part says.
    let mut queries: Vec<String> = vec![screen_name.to_owned()];
    for difference in differences.iter() {
        if let Some(label) = labels.get(&difference.part).filter(|label| !label.is_empty() && !queries.contains(label)) {
            queries.push(label.clone());
        }
    }
    for query in queries.iter().filter(|query| !query.trim().is_empty()) {
        if wanted.values().all(Option::is_some) {
            break;
        }
        for file in searched(core, project_id, query).await {
            look(&file, &mut wanted, &mut looked);
        }
    }
    // 2. The project's other markup files.
    if wanted.values().any(Option::is_none)
        && let Ok(files) = styles::project_files(core, project_id).await
    {
        for file in &files {
            if wanted.values().all(Option::is_some) {
                break;
            }
            look(file, &mut wanted, &mut looked);
        }
    }
    // 3. The component the built page draws the part in.
    if wanted.values().any(Option::is_none)
        && let Some(tab_id) = built_tab
    {
        let components = built_components(core, tab_id).await;
        let mut places: HashMap<String, Option<String>> = HashMap::new();
        for (part, place) in wanted.iter_mut().filter(|(_, place)| place.is_none()) {
            let Some(component) = components.get(part) else { continue };
            if !places.contains_key(component) {
                places.insert(component.clone(), component_place(core, project_id, component).await);
            }
            *place = places.get(component).cloned().flatten();
        }
    }
    for difference in differences {
        difference.source = wanted.get(&difference.part).cloned().flatten();
    }
}

// ---- measuring ----

/// Open a page at a size and measure it; with `picture`, take its picture too. The tab is left
/// open: the caller closes it.
async fn measured(core: &Core, url: &str, session_id: Option<&str>, width: u32, height: u32, picture: bool) -> Result<(Measure, Option<String>, String), RpcError> {
    let tab_id = browser::open(&core.frame, url, session_id, width, height).await?;
    let answer = match core.frame.call("browser.measure", json!({ "tab_id": tab_id, "attr": "data-cx" })).await {
        Ok(answer) => answer,
        Err(error) => {
            browser::close(&core.frame, &tab_id).await;
            return Err(if crate::frame::absent(&error) {
                RpcError::new(codes::UNAVAILABLE, format!("the browser cannot measure pages ({}). Update the browser plugin, then compare again.", error.message))
            } else {
                error
            });
        }
    };
    let path = if picture { browser::screenshot(&core.frame, &tab_id).await.ok() } else { None };
    Ok((measure_of(&answer), path, tab_id))
}

/// As [`measured`], with the tab closed.
async fn measured_once(core: &Core, url: &str, session_id: Option<&str>, width: u32, height: u32, picture: bool) -> Result<(Measure, Option<String>), RpcError> {
    let (measure, path, tab_id) = measured(core, url, session_id, width, height, picture).await?;
    browser::close(&core.frame, &tab_id).await;
    Ok((measure, path))
}

/// The screens to hold the built page to: the one asked for, then the screens of the same
/// version that are it at another width or in a state.
fn variants(core: &Core, mockup_id: &str, version: u32, asked: &ScreenRecord, asked_html: String, screens: &[ScreenRecord]) -> Vec<Variant> {
    let own = screen_name(&asked.screen.name);
    let mut out = vec![Variant { screen_id: asked.screen.id.clone(), html: asked_html, width: asked.screen.width, height: asked.screen.height, state: None, primary: true }];
    for other in screens.iter().filter(|other| other.screen.id != asked.screen.id && other.screen.option_of.is_none()) {
        let name = screen_name(&other.screen.name);
        if name.base != own.base || (!name.at_width && name.state.is_none()) {
            continue;
        }
        // Only what the version holds can be compared.
        let Ok(Some((html, _))) = core.files.read_screen(mockup_id, version, &other.screen.id) else { continue };
        // A state without a width of its own shows at the width of the screen asked for.
        let (width, height) = if name.at_width { (name.width.unwrap_or(other.screen.width), other.screen.height) } else { (asked.screen.width, asked.screen.height) };
        out.push(Variant { screen_id: other.screen.id.clone(), html, width, height, state: name.state, primary: false });
    }
    out
}

pub async fn run(core: &Arc<Core>, p: CompareParams) -> Result<CompareResult, RpcError> {
    let url = p.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(RpcError::invalid_params(format!("`url` is `{url}`; it must be the built page's http or https address, for example http://localhost:5173/.")));
    }
    let record = core.store.mockup(&p.mockup_id).await?;
    // The approved version is what the build is held to; before approval, the current one.
    let version = p.version.or(record.mockup.approved_version).unwrap_or(record.mockup.version);
    let (_, screen, version, html, _) = core.stored_screen(&p.mockup_id, &p.screen_id, Some(version)).await?;
    let screens = core.store.screens(&p.mockup_id, true).await?;
    let base_url = core.base_url().await?;
    let session = p.session_id.as_deref().or(record.mockup.session_id.as_deref());
    let all = variants(core, &p.mockup_id, version, &screen, html, &screens);
    let mut widths: Vec<u32> = Vec::new();
    for variant in &all {
        if !widths.contains(&variant.width) {
            widths.push(variant.width);
        }
    }
    let several = widths.len() > 1;

    let mut found_all: Vec<Found> = Vec::new();
    let mut flawed: HashSet<String> = HashSet::new();
    let mut common: Vec<String> = Vec::new();
    let mut labels: HashMap<String, String> = HashMap::new();
    let mut notes: Vec<String> = Vec::new();
    let mut fonts_late = false;
    let (mut reference_path, mut built_path, mut built_tab) = (None, None, None);
    let mut outcome: Result<Option<CompareResult>, RpcError> = Ok(None);

    for variant in &all {
        let doc = Document::parse(&variant.html);
        let reference_url = format!("{base_url}/screen/{}/{version}/{}", p.mockup_id, variant.screen_id);
        let step: Result<(Measure, Measure), RpcError> = async {
            let (reference, picture) = measured_once(core, &reference_url, session, variant.width, variant.height, variant.primary).await?;
            if variant.primary {
                reference_path = picture;
                // The built page's tab stays open: a part's component is read from it later.
                let (built, picture, tab_id) = measured(core, url, session, variant.width, variant.height, true).await?;
                built_path = picture;
                built_tab = Some(tab_id);
                Ok((reference, built))
            } else {
                let (built, _) = measured_once(core, url, session, variant.width, variant.height, false).await?;
                Ok((reference, built))
            }
        }
        .await;
        let (reference, built) = match step {
            Ok(measures) => measures,
            // A further width or state that cannot be opened is said; the screen's own comparison stands.
            Err(error) if !variant.primary => {
                notes.push(format!("Screen {} could not be compared: {}", variant.screen_id, error.message));
                continue;
            }
            Err(error) => {
                outcome = Err(error);
                break;
            }
        };
        fonts_late |= !built.fonts_ready;
        if variant.primary {
            if reference.parts.is_empty() {
                outcome = Err(RpcError::internal(format!("the screen {}/{} measured no parts. Write the screen again with the mockup tool.", p.mockup_id, p.screen_id)));
                break;
            }
            if built.parts.is_empty() {
                let text = format!("The built page at {url} has no element with a data-cx attribute. Keep each part's data-cx from the screen's HTML in the built markup.");
                let difference = Difference { part: doc.root_part().unwrap_or_default(), property: "presence".to_owned(), expected: "present".to_owned(), actual: "missing".to_owned(), text, source: None, width: None };
                outcome = Ok(Some(CompareResult { pass: false, matched: 0, differences: vec![difference], reference_path: reference_path.clone(), built_path: built_path.clone(), widths: widths.clone(), notes: Vec::new() }));
                break;
            }
        }
        let at = match (&variant.state, variant.primary || !several) {
            (Some(state), _) => format!(" in the {state} state"),
            (None, false) => format!(" at {} px wide", variant.width),
            (None, true) => String::new(),
        };
        let compared = differences(&doc, &reference, &built, &at, variant.state.is_some());
        if let Some(state) = &variant.state {
            notes.push(format!("Screen {} shows the {state} state: only the presence and the text of its parts were compared, because the built page is not in that state when it is opened.", variant.screen_id));
        }
        let names = Names { doc: &doc, reference: &reference };
        for mut item in compared.found {
            labels.entry(item.difference.part.clone()).or_insert_with(|| names.said(&item.difference.part));
            if several {
                item.difference.width = Some(variant.width);
            }
            // The screen's own differences come before those of its other widths and states.
            if !variant.primary {
                item.rank += 10;
            }
            // One difference per part and property: the first width that shows it.
            if !found_all.iter().any(|known| known.difference.part == item.difference.part && known.difference.property == item.difference.property) {
                found_all.push(item);
            }
        }
        flawed.extend(compared.flawed);
        if variant.primary {
            common = compared.common;
        }
    }

    let result = match outcome {
        Err(error) => Err(error),
        Ok(Some(early)) => Ok(early),
        Ok(None) => {
            // The most visible first; within a rank the larger (or the earlier in the page) first.
            found_all.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| b.weight.partial_cmp(&a.weight).unwrap_or(std::cmp::Ordering::Equal)));
            let mut differences: Vec<Difference> = found_all.into_iter().map(|found| found.difference).collect();
            add_sources(core, &record.mockup.project_id, &screen.screen.name, &labels, built_tab.as_deref(), &mut differences).await;
            if fonts_late {
                notes.push("The built page's fonts had not loaded after five seconds, so its text was measured in a fallback font.".to_owned());
            }
            let matched = common.iter().filter(|part| !flawed.contains(*part)).count() as u32;
            Ok(CompareResult { pass: differences.is_empty(), matched, differences, reference_path, built_path, widths, notes })
        }
    };
    if let Some(tab_id) = &built_tab {
        browser::close(&core.frame, tab_id).await;
    }
    result
}
