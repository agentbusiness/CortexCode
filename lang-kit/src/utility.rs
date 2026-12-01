//! Utility classes (Tailwind): whether a project uses them, which classes conflict, and which
//! class says a CSS property's value.
//!
//! Conflicts are decided by a compact table of property groups, as Tailwind's own utilities
//! name them: two classes conflict when they set the same group under the same variants
//! (`p-4` and `p-2`, `hover:bg-red-500` and `hover:bg-brand`), and a group also clears the
//! narrower groups it covers (`p-4` clears `px-2`). A class this table does not know conflicts
//! with nothing: it is kept, and the new class goes last.
//!
//! A value becomes a class only when it is one of the project's tokens or a step of Tailwind's
//! own scales (spacing, type sizes, weights, radii, ...); any other value stays a style.

use crate::rewrite::{kebab, normalize_value, project_files};
use cc_protocol::contracts::lang::RewriteToken;
use std::path::Path;

/// The Tailwind generation a project uses: v4 configures in CSS (`@import "tailwindcss"`,
/// `@theme`), v3 in `tailwind.config.*`. The two differ in a few scales (radius names).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tailwind {
    V3,
    V4,
}

const CONFIGS: &[&str] = &["tailwind.config.js", "tailwind.config.cjs", "tailwind.config.mjs", "tailwind.config.ts", "tailwind.config.cts", "tailwind.config.mts"];

/// The version a `tailwindcss` dependency of the root `package.json` names.
fn package_version(root: &Path) -> Option<Tailwind> {
    let text = std::fs::read_to_string(root.join("package.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
    ["dependencies", "devDependencies", "peerDependencies"].iter().find_map(|section| {
        let spec = manifest.get(section)?.get("tailwindcss")?.as_str()?;
        let digits = spec.trim_start_matches(|c: char| !c.is_ascii_digit());
        Some(if digits.starts_with('4') { Tailwind::V4 } else { Tailwind::V3 })
    })
}

/// Whether the project at `root` uses Tailwind, and which: a stylesheet that imports it (v4) or
/// has `@tailwind` directives (v3), a `tailwind.config.*` at the root, or the dependency.
pub fn detect(root: &Path) -> Option<Tailwind> {
    let declared = package_version(root);
    if CONFIGS.iter().any(|name| root.join(name).is_file()) {
        return Some(declared.unwrap_or(Tailwind::V3));
    }
    for path in project_files(root, &|path| path.ends_with(".css")) {
        let Ok(text) = std::fs::read_to_string(root.join(&path)) else { continue };
        if text.contains("@import \"tailwindcss\"") || text.contains("@import 'tailwindcss'") {
            return Some(Tailwind::V4);
        }
        if text.contains("@tailwind ") {
            return Some(Tailwind::V3);
        }
    }
    declared
}

// ----- classes and their groups -----

/// A class split into its variants (`md:hover:`, kept with the colon), importance, sign and
/// utility (`bg-red-500`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Class<'a> {
    variants: &'a str,
    important: bool,
    utility: &'a str,
}

fn split(class: &str) -> Class<'_> {
    // Variants end at the last `:` outside brackets (`[&:hover]:p-2`, `bg-[url(a:b)]`).
    let mut depth = 0i32;
    let mut cut = 0usize;
    for (i, ch) in class.char_indices() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            ':' if depth == 0 => cut = i + 1,
            _ => {}
        }
    }
    let (variants, rest) = class.split_at(cut);
    let important = rest.starts_with('!') || rest.ends_with('!');
    let utility = rest.trim_start_matches('!').trim_end_matches('!');
    let utility = utility.strip_prefix('-').unwrap_or(utility);
    Class { variants, important, utility }
}

/// Utility prefixes of more than one word, longest first.
const LONG_PREFIXES: &[&str] = &[
    "rounded-tl", "rounded-tr", "rounded-br", "rounded-bl", "rounded-t", "rounded-r", "rounded-b", "rounded-l", "rounded-s", "rounded-e", "ring-offset", "line-clamp", "grid-cols",
    "grid-rows", "grid-flow", "col-span", "row-span", "space-x", "space-y", "gap-x", "gap-y", "min-w", "min-h", "max-w", "max-h", "inset-x", "inset-y", "border-x", "border-y",
    "border-t", "border-r", "border-b", "border-l", "overflow-x", "overflow-y", "translate-x", "translate-y",
];

const DISPLAY: &[&str] = &["block", "inline-block", "inline", "flex", "inline-flex", "grid", "inline-grid", "hidden", "contents", "table", "flow-root", "list-item"];
const POSITION: &[&str] = &["static", "fixed", "absolute", "relative", "sticky"];
const TEXT_SIZES: &[&str] = &["xs", "sm", "base", "lg", "xl", "2xl", "3xl", "4xl", "5xl", "6xl", "7xl", "8xl", "9xl"];
const ALIGNS: &[&str] = &["left", "center", "right", "justify", "start", "end"];
const WEIGHTS: &[&str] = &["thin", "extralight", "light", "normal", "medium", "semibold", "bold", "extrabold", "black"];
const SHADOWS: &[&str] = &["2xs", "xs", "sm", "md", "lg", "xl", "2xl", "inner", "none"];

/// An arbitrary value that is a length (`[13px]`, `[1.5rem]`, `[calc(...)]`).
fn arbitrary_length(rest: &str) -> bool {
    let Some(inner) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else { return false };
    inner.starts_with(|c: char| c.is_ascii_digit() || c == '.') || inner.starts_with("length:") || inner.starts_with("calc(")
}

fn width_value(rest: &str) -> bool {
    rest.is_empty() || rest.chars().all(|c| c.is_ascii_digit()) || arbitrary_length(rest) || rest == "px"
}

/// The property group a utility sets; None when the table does not know it.
fn group(utility: &str) -> Option<String> {
    let single = |name: &str| Some(name.to_owned());
    if DISPLAY.contains(&utility) {
        return single("display");
    }
    if POSITION.contains(&utility) {
        return single("position");
    }
    match utility {
        "visible" | "invisible" | "collapse" => return single("visibility"),
        "uppercase" | "lowercase" | "capitalize" | "normal-case" => return single("text-transform"),
        "italic" | "not-italic" => return single("font-style"),
        "underline" | "overline" | "line-through" | "no-underline" => return single("text-decoration"),
        "flex-row" | "flex-row-reverse" | "flex-col" | "flex-col-reverse" => return single("flex-direction"),
        "flex-wrap" | "flex-wrap-reverse" | "flex-nowrap" => return single("flex-wrap"),
        "flex-1" | "flex-auto" | "flex-initial" | "flex-none" => return single("flex"),
        "grow" | "grow-0" => return single("grow"),
        "shrink" | "shrink-0" => return single("shrink"),
        "rounded" => return single("rounded"),
        "border" => return single("border-w"),
        "shadow" => return single("shadow"),
        "ring" => return single("ring-w"),
        "outline" => return single("outline-w"),
        "transition" => return single("transition"),
        "truncate" => return single("text-overflow"),
        _ => {}
    }
    let (prefix, rest) = LONG_PREFIXES
        .iter()
        .find_map(|prefix| utility.strip_prefix(prefix).and_then(|rest| rest.strip_prefix('-').map(|rest| (*prefix, rest))).or_else(|| (utility == *prefix).then_some((*prefix, ""))))
        .or_else(|| utility.split_once('-'))?;
    // `text-lg/7`, `bg-red-500/50`: the modifier after `/` does not change the group.
    let bare = rest.split('/').next().unwrap_or(rest);
    let named = |name: &str| Some(name.to_owned());
    match prefix {
        "p" | "px" | "py" | "pt" | "pr" | "pb" | "pl" | "ps" | "pe" | "m" | "mx" | "my" | "mt" | "mr" | "mb" | "ml" | "ms" | "me" | "w" | "h" | "size" | "min-w" | "min-h" | "max-w"
        | "max-h" | "gap" | "gap-x" | "gap-y" | "inset" | "inset-x" | "inset-y" | "top" | "right" | "bottom" | "left" | "z" | "opacity" | "leading" | "tracking" | "order"
        | "basis" | "aspect" | "cursor" | "columns" | "line-clamp" | "grid-cols" | "grid-rows" | "grid-flow" | "col-span" | "row-span" | "whitespace" | "duration" | "ease"
        | "delay" | "scale" | "rotate" | "translate-x" | "translate-y" | "transition" => named(prefix),
        "space-x" | "space-y" => (bare != "reverse").then(|| prefix.to_owned()),
        "rounded" | "rounded-t" | "rounded-r" | "rounded-b" | "rounded-l" | "rounded-s" | "rounded-e" | "rounded-tl" | "rounded-tr" | "rounded-br" | "rounded-bl" => named(prefix),
        "text" => {
            if TEXT_SIZES.contains(&bare) || arbitrary_length(bare) {
                named("text-size")
            } else if ALIGNS.contains(&bare) {
                named("text-align")
            } else if matches!(bare, "wrap" | "nowrap" | "balance" | "pretty") {
                named("text-wrap")
            } else if matches!(bare, "ellipsis" | "clip") {
                named("text-overflow")
            } else {
                named("text-color")
            }
        }
        "font" => {
            if WEIGHTS.contains(&bare) || bare.starts_with("[length") || bare.chars().all(|c| c.is_ascii_digit()) {
                named("font-weight")
            } else {
                named("font-family")
            }
        }
        "bg" => {
            if matches!(bare, "fixed" | "local" | "scroll") {
                named("bg-attachment")
            } else if bare.starts_with("clip-") {
                named("bg-clip")
            } else if bare.starts_with("origin-") {
                named("bg-origin")
            } else if matches!(bare, "bottom" | "center" | "left" | "left-bottom" | "left-top" | "right" | "right-bottom" | "right-top" | "top") {
                named("bg-position")
            } else if bare.starts_with("repeat") || bare == "no-repeat" {
                named("bg-repeat")
            } else if matches!(bare, "auto" | "cover" | "contain") {
                named("bg-size")
            } else if bare == "none" || bare.starts_with("gradient") || bare.starts_with("linear") || bare.starts_with("radial") || bare.starts_with("conic") || bare.starts_with("[url") {
                named("bg-image")
            } else {
                named("bg-color")
            }
        }
        "border" | "border-x" | "border-y" | "border-t" | "border-r" | "border-b" | "border-l" => {
            if width_value(bare) {
                Some(format!("{prefix}-w"))
            } else if prefix == "border" && matches!(bare, "solid" | "dashed" | "dotted" | "double" | "hidden" | "none") {
                named("border-style")
            } else if prefix == "border" && matches!(bare, "collapse" | "separate") {
                named("border-collapse")
            } else if prefix == "border" && bare.starts_with("spacing") {
                None
            } else {
                Some(format!("{prefix}-color"))
            }
        }
        "shadow" => {
            if SHADOWS.contains(&bare) {
                named("shadow")
            } else {
                named("shadow-color")
            }
        }
        "ring" => {
            if width_value(bare) || bare == "inset" {
                named("ring-w")
            } else {
                named("ring-color")
            }
        }
        "ring-offset" => {
            if width_value(bare) {
                named("ring-offset-w")
            } else {
                named("ring-offset-color")
            }
        }
        "outline" => {
            if width_value(bare) {
                named("outline-w")
            } else if matches!(bare, "none" | "dashed" | "dotted" | "double" | "solid" | "hidden") {
                named("outline-style")
            } else if bare.starts_with("offset") {
                named("outline-offset")
            } else {
                named("outline-color")
            }
        }
        "justify" => {
            if let Some(more) = bare.strip_prefix("items-") {
                (!more.is_empty()).then(|| "justify-items".to_owned())
            } else if bare.starts_with("self-") {
                named("justify-self")
            } else {
                named("justify-content")
            }
        }
        "items" => named("align-items"),
        "self" => named("align-self"),
        "content" => matches!(bare, "center" | "start" | "end" | "between" | "around" | "evenly" | "baseline" | "stretch" | "normal").then(|| "align-content".to_owned()),
        "overflow" => named("overflow"),
        "overflow-x" | "overflow-y" => named(prefix),
        "object" => {
            if matches!(bare, "contain" | "cover" | "fill" | "none" | "scale-down") {
                named("object-fit")
            } else {
                named("object-position")
            }
        }
        "fill" => named("fill"),
        "stroke" => {
            if width_value(bare) {
                named("stroke-w")
            } else {
                named("stroke")
            }
        }
        "flex" => named("flex"),
        _ => None,
    }
}

/// The narrower groups a group also sets (`p` sets `px`, `pt`, ...).
fn covers(group: &str) -> &'static [&'static str] {
    match group {
        "p" => &["px", "py", "pt", "pr", "pb", "pl", "ps", "pe"],
        "px" => &["pr", "pl", "ps", "pe"],
        "py" => &["pt", "pb"],
        "m" => &["mx", "my", "mt", "mr", "mb", "ml", "ms", "me"],
        "mx" => &["mr", "ml", "ms", "me"],
        "my" => &["mt", "mb"],
        "inset" => &["inset-x", "inset-y", "top", "right", "bottom", "left"],
        "inset-x" => &["right", "left"],
        "inset-y" => &["top", "bottom"],
        "gap" => &["gap-x", "gap-y"],
        "size" => &["w", "h"],
        "rounded" => &["rounded-t", "rounded-r", "rounded-b", "rounded-l", "rounded-s", "rounded-e", "rounded-tl", "rounded-tr", "rounded-br", "rounded-bl"],
        "rounded-t" => &["rounded-tl", "rounded-tr"],
        "rounded-r" => &["rounded-tr", "rounded-br"],
        "rounded-b" => &["rounded-br", "rounded-bl"],
        "rounded-l" => &["rounded-tl", "rounded-bl"],
        "border-w" => &["border-x-w", "border-y-w", "border-t-w", "border-r-w", "border-b-w", "border-l-w"],
        "border-x-w" => &["border-r-w", "border-l-w"],
        "border-y-w" => &["border-t-w", "border-b-w"],
        "border-color" => &["border-x-color", "border-y-color", "border-t-color", "border-r-color", "border-b-color", "border-l-color"],
        _ => &[],
    }
}

/// Whether `existing` is overridden by adding `added`: the same variants and importance, and a
/// group the added class sets.
fn overridden(existing: &str, added: &str) -> Option<bool> {
    let (old, new) = (split(existing), split(added));
    if old.variants != new.variants || old.important != new.important {
        return None;
    }
    let (old_group, new_group) = (group(old.utility)?, group(new.utility)?);
    if old_group == new_group {
        return Some(true);
    }
    covers(&new_group).contains(&old_group.as_str()).then_some(false)
}

/// A class list with `add` and `remove` applied. Only the tokens change: the list's own spacing
/// stays (a removed class goes with the space before it). With `resolve`, an added utility
/// replaces the class of its group in place and clears the narrower groups it covers; a class
/// the table does not know is kept, and the new one goes last. A class already there is not
/// added again.
pub fn edit_class_list(list: &str, add: &[String], remove: &[String], resolve: bool) -> String {
    // (start, end) of each token.
    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, ch) in list.char_indices() {
        match (ch.is_whitespace(), start) {
            (true, Some(s)) => {
                tokens.push((s, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push((s, list.len()));
    }
    let text = |&(s, e): &(usize, usize)| &list[s..e];
    // What each original token becomes: kept, replaced or dropped.
    let mut fate: Vec<Option<String>> = tokens.iter().map(|t| Some(text(t).to_owned())).collect();
    for (i, token) in tokens.iter().enumerate() {
        if remove.iter().any(|r| r == text(token)) {
            fate[i] = None;
        }
    }
    let mut appended: Vec<String> = Vec::new();
    for added in add {
        let added = added.trim();
        if added.is_empty() || fate.iter().flatten().any(|kept| kept == added) || appended.iter().any(|a| a == added) {
            continue;
        }
        let mut replaced = false;
        if resolve {
            for i in 0..tokens.len() {
                let Some(current) = fate[i].clone() else { continue };
                match overridden(&current, added) {
                    Some(true) if !replaced => {
                        fate[i] = Some(added.to_owned());
                        replaced = true;
                    }
                    Some(_) => fate[i] = None,
                    None => {}
                }
            }
        }
        if !replaced {
            appended.push(added.to_owned());
        }
    }
    let lead_end = tokens.first().map(|t| t.0).unwrap_or(list.len());
    let trail_start = tokens.last().map(|t| t.1).unwrap_or(list.len());
    let mut out = String::with_capacity(list.len() + 16);
    out.push_str(&list[..lead_end.min(trail_start)]);
    let mut wrote = false;
    for (i, token) in tokens.iter().enumerate() {
        let Some(value) = &fate[i] else { continue };
        if wrote {
            // The separator that stood before this token in the list.
            let separator = &list[tokens[i - 1].1..token.0];
            out.push_str(if separator.is_empty() { " " } else { separator });
        }
        out.push_str(value);
        wrote = true;
    }
    for value in appended {
        if wrote {
            out.push(' ');
        }
        out.push_str(&value);
        wrote = true;
    }
    if !tokens.is_empty() {
        out.push_str(&list[trail_start..]);
    }
    out
}

/// The classes of `list` (no variants) that set the group a property belongs to, for taking a
/// style away (`padding` -> `p-4`).
pub fn classes_of_property(list: &str, prop: &str) -> Vec<String> {
    let Some((prefix, family)) = property(prop) else { return Vec::new() };
    let wanted: String = match family {
        Family::Display => "display".to_owned(),
        Family::Direction => "flex-direction".to_owned(),
        Family::Justify => "justify-content".to_owned(),
        Family::AlignItems => "align-items".to_owned(),
        Family::Align => "text-align".to_owned(),
        Family::Color => format!("{prefix}-color"),
        Family::FontSize => "text-size".to_owned(),
        Family::Weight => "font-weight".to_owned(),
        Family::Font => "font-family".to_owned(),
        _ => prefix.to_owned(),
    };
    list.split_whitespace()
        .filter(|class| {
            let parts = split(class);
            parts.variants.is_empty() && group(parts.utility).is_some_and(|g| g == wanted)
        })
        .map(str::to_owned)
        .collect()
}

// ----- values as classes -----

/// What kind of value a property takes, for its scale and its tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Spacing,
    Size,
    FontSize,
    Weight,
    Font,
    Leading,
    Tracking,
    Align,
    Color,
    Radius,
    Shadow,
    Opacity,
    Display,
    Direction,
    Justify,
    AlignItems,
    Z,
}

/// The utility prefix and value family of a CSS property (kebab or camel case).
fn property(prop: &str) -> Option<(&'static str, Family)> {
    let prop = kebab(prop);
    Some(match prop.as_str() {
        "padding" => ("p", Family::Spacing),
        "padding-top" => ("pt", Family::Spacing),
        "padding-right" => ("pr", Family::Spacing),
        "padding-bottom" => ("pb", Family::Spacing),
        "padding-left" => ("pl", Family::Spacing),
        "padding-inline" => ("px", Family::Spacing),
        "padding-block" => ("py", Family::Spacing),
        "padding-inline-start" => ("ps", Family::Spacing),
        "padding-inline-end" => ("pe", Family::Spacing),
        "margin" => ("m", Family::Spacing),
        "margin-top" => ("mt", Family::Spacing),
        "margin-right" => ("mr", Family::Spacing),
        "margin-bottom" => ("mb", Family::Spacing),
        "margin-left" => ("ml", Family::Spacing),
        "margin-inline" => ("mx", Family::Spacing),
        "margin-block" => ("my", Family::Spacing),
        "margin-inline-start" => ("ms", Family::Spacing),
        "margin-inline-end" => ("me", Family::Spacing),
        "gap" => ("gap", Family::Spacing),
        "row-gap" => ("gap-y", Family::Spacing),
        "column-gap" => ("gap-x", Family::Spacing),
        "top" => ("top", Family::Spacing),
        "right" => ("right", Family::Spacing),
        "bottom" => ("bottom", Family::Spacing),
        "left" => ("left", Family::Spacing),
        "inset" => ("inset", Family::Spacing),
        "width" => ("w", Family::Size),
        "height" => ("h", Family::Size),
        "min-width" => ("min-w", Family::Size),
        "min-height" => ("min-h", Family::Size),
        "max-width" => ("max-w", Family::Size),
        "max-height" => ("max-h", Family::Size),
        "font-size" => ("text", Family::FontSize),
        "font-weight" => ("font", Family::Weight),
        "font-family" => ("font", Family::Font),
        "line-height" => ("leading", Family::Leading),
        "letter-spacing" => ("tracking", Family::Tracking),
        "text-align" => ("text", Family::Align),
        "color" => ("text", Family::Color),
        "background-color" | "background" => ("bg", Family::Color),
        "border-color" => ("border", Family::Color),
        "border-radius" => ("rounded", Family::Radius),
        "box-shadow" => ("shadow", Family::Shadow),
        "opacity" => ("opacity", Family::Opacity),
        "display" => ("", Family::Display),
        "flex-direction" => ("flex", Family::Direction),
        "justify-content" => ("justify", Family::Justify),
        "align-items" => ("items", Family::AlignItems),
        "z-index" => ("z", Family::Z),
        _ => return None,
    })
}

/// A length in pixels (`16px`, `1rem` at 16 px, `0`).
fn pixels(value: &str) -> Option<f64> {
    let value = value.trim();
    if value == "0" {
        return Some(0.0);
    }
    if let Some(number) = value.strip_suffix("px") {
        return number.trim().parse().ok();
    }
    if let Some(number) = value.strip_suffix("rem") {
        return number.trim().parse::<f64>().ok().map(|rem| rem * 16.0);
    }
    None
}

/// A number as a class suffix (`4`, `2.5`).
fn number_text(number: f64) -> String {
    if number.fract() == 0.0 { format!("{}", number as i64) } else { format!("{number}") }
}

/// Steps of Tailwind v3's spacing scale (v4 takes any multiple of a quarter).
const V3_SPACING: &[f64] = &[0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 20.0, 24.0, 28.0, 32.0, 36.0, 40.0, 44.0, 48.0, 52.0, 56.0, 60.0, 64.0, 72.0, 80.0, 96.0];

/// A spacing value as a suffix and whether it is negative.
fn spacing(tailwind: Tailwind, value: &str) -> Option<(String, bool)> {
    let value = value.trim();
    if value == "auto" {
        return Some(("auto".to_owned(), false));
    }
    let (negative, magnitude) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    if magnitude == "1px" {
        return Some(("px".to_owned(), negative));
    }
    let steps = pixels(magnitude)? / 4.0;
    if (steps * 2.0).fract() != 0.0 {
        return None;
    }
    if tailwind == Tailwind::V3 && !V3_SPACING.contains(&steps) {
        return None;
    }
    Some((number_text(steps), negative && steps != 0.0))
}

fn size(tailwind: Tailwind, prefix: &str, value: &str) -> Option<String> {
    let named = match value.trim() {
        "100%" => Some("full"),
        "auto" => Some("auto"),
        "50%" => Some("1/2"),
        "25%" => Some("1/4"),
        "75%" => Some("3/4"),
        "fit-content" => Some("fit"),
        "min-content" => Some("min"),
        "max-content" => Some("max"),
        "none" if prefix.starts_with("max-") => Some("none"),
        "100vw" if prefix.ends_with('w') => Some("screen"),
        "100vh" if prefix.ends_with('h') => Some("screen"),
        _ => None,
    };
    if let Some(named) = named {
        return Some(named.to_owned());
    }
    // v3's max widths are a named scale, not the spacing scale.
    if tailwind == Tailwind::V3 && prefix.starts_with("max-") {
        return None;
    }
    spacing(tailwind, value).filter(|(_, negative)| !negative).map(|(suffix, _)| suffix)
}

fn font_size(value: &str) -> Option<&'static str> {
    let px = pixels(value)?;
    let sizes: &[(f64, &str)] = &[(12.0, "xs"), (14.0, "sm"), (16.0, "base"), (18.0, "lg"), (20.0, "xl"), (24.0, "2xl"), (30.0, "3xl"), (36.0, "4xl"), (48.0, "5xl"), (60.0, "6xl"), (72.0, "7xl"), (96.0, "8xl"), (128.0, "9xl")];
    sizes.iter().find(|(size, _)| *size == px).map(|(_, name)| *name)
}

fn radius(tailwind: Tailwind, value: &str) -> Option<&'static str> {
    if value.trim() == "9999px" || value.trim() == "50%" {
        return Some("full");
    }
    let px = pixels(value)?;
    let names: &[(f64, &str)] = match tailwind {
        Tailwind::V3 => &[(0.0, "none"), (2.0, "sm"), (4.0, ""), (6.0, "md"), (8.0, "lg"), (12.0, "xl"), (16.0, "2xl"), (24.0, "3xl")],
        Tailwind::V4 => &[(0.0, "none"), (2.0, "xs"), (4.0, "sm"), (6.0, "md"), (8.0, "lg"), (12.0, "xl"), (16.0, "2xl"), (24.0, "3xl"), (32.0, "4xl")],
    };
    names.iter().find(|(size, _)| *size == px).map(|(_, name)| *name)
}

/// The class suffix a token's name gives, and the family of values it holds: a Tailwind v3
/// theme path (`colors.brand.500` -> `brand-500`) or a v4 theme variable (`--color-brand-500`).
fn token_suffix(name: &str) -> Option<(Family, String)> {
    let dotted: &[(&str, Family)] = &[
        ("colors.", Family::Color),
        ("spacing.", Family::Spacing),
        ("fontSize.", Family::FontSize),
        ("borderRadius.", Family::Radius),
        ("boxShadow.", Family::Shadow),
        ("fontFamily.", Family::Font),
        ("fontWeight.", Family::Weight),
        ("lineHeight.", Family::Leading),
        ("letterSpacing.", Family::Tracking),
    ];
    let variables: &[(&str, Family)] = &[
        ("--color-", Family::Color),
        ("--spacing-", Family::Spacing),
        ("--text-", Family::FontSize),
        ("--radius-", Family::Radius),
        ("--shadow-", Family::Shadow),
        ("--font-weight-", Family::Weight),
        ("--font-", Family::Font),
        ("--leading-", Family::Leading),
        ("--tracking-", Family::Tracking),
    ];
    if let Some((family, rest)) = dotted.iter().find_map(|(prefix, family)| name.strip_prefix(prefix).map(|rest| (*family, rest))) {
        let parts: Vec<&str> = rest.split('.').filter(|part| *part != "DEFAULT").collect();
        return Some((family, parts.join("-")));
    }
    variables.iter().find_map(|(prefix, family)| name.strip_prefix(prefix).filter(|rest| !rest.is_empty()).map(|rest| (*family, rest.to_owned())))
}

/// Whether a token of `token` values may serve a property of `family`.
fn fits(token: Family, family: Family) -> bool {
    token == family || (token == Family::Spacing && family == Family::Size)
}

fn class_name(prefix: &str, suffix: &str, negative: bool) -> String {
    let base = match (prefix.is_empty(), suffix.is_empty()) {
        (true, _) => suffix.to_owned(),
        (false, true) => prefix.to_owned(),
        (false, false) => format!("{prefix}-{suffix}"),
    };
    if negative { format!("-{base}") } else { base }
}

/// The utility class that sets `prop` to `value`: a token's class when the value is one of the
/// project's tokens (by Tailwind name), else a step of Tailwind's scales; None for any other
/// value (it stays a style).
pub fn class_for(tailwind: Tailwind, prop: &str, value: &str, tokens: &[RewriteToken]) -> Option<String> {
    let (prefix, family) = property(prop)?;
    let wanted = normalize_value(value);
    if wanted.is_empty() {
        return None;
    }
    for token in tokens {
        if normalize_value(&token.value) != wanted {
            continue;
        }
        if let Some((token_family, suffix)) = token_suffix(&token.name)
            && fits(token_family, family)
        {
            return Some(class_name(prefix, &suffix, false));
        }
    }
    let value = wanted.as_str();
    let suffix: String = match family {
        Family::Spacing => {
            let (suffix, negative) = spacing(tailwind, value)?;
            if negative && prefix.starts_with('p') {
                return None;
            }
            return Some(class_name(prefix, &suffix, negative));
        }
        Family::Size => size(tailwind, prefix, value)?,
        Family::FontSize => font_size(value)?.to_owned(),
        Family::Weight => match value {
            "100" => "thin",
            "200" => "extralight",
            "300" => "light",
            "400" | "normal" => "normal",
            "500" => "medium",
            "600" => "semibold",
            "700" | "bold" => "bold",
            "800" => "extrabold",
            "900" => "black",
            _ => return None,
        }
        .to_owned(),
        Family::Leading => match value {
            "1" => "none",
            "1.25" => "tight",
            "1.375" => "snug",
            "1.5" => "normal",
            "1.625" => "relaxed",
            "2" => "loose",
            _ => return None,
        }
        .to_owned(),
        Family::Tracking => match value {
            "-0.05em" => "tighter",
            "-0.025em" => "tight",
            "0" | "normal" => "normal",
            "0.025em" => "wide",
            "0.05em" => "wider",
            "0.1em" => "widest",
            _ => return None,
        }
        .to_owned(),
        Family::Align => ["left", "center", "right", "justify", "start", "end"].iter().find(|a| **a == value)?.to_string(),
        Family::Color => match value {
            "#ffffff" | "white" => "white",
            "#000000" | "black" => "black",
            "transparent" => "transparent",
            "currentcolor" => "current",
            "inherit" => "inherit",
            _ => return None,
        }
        .to_owned(),
        Family::Radius => radius(tailwind, value)?.to_owned(),
        Family::Shadow | Family::Font => return None,
        Family::Opacity => {
            let number: f64 = value.parse().ok()?;
            let percent = (number * 100.0).round();
            if !(0.0..=100.0).contains(&percent) || (percent % 5.0 != 0.0 && tailwind == Tailwind::V3) {
                return None;
            }
            number_text(percent)
        }
        Family::Display => match value {
            "none" => "hidden",
            "block" | "inline-block" | "inline" | "flex" | "inline-flex" | "grid" | "inline-grid" | "contents" | "flow-root" | "table" => value,
            _ => return None,
        }
        .to_owned(),
        Family::Direction => match value {
            "row" => "row",
            "row-reverse" => "row-reverse",
            "column" => "col",
            "column-reverse" => "col-reverse",
            _ => return None,
        }
        .to_owned(),
        Family::Justify => match value {
            "flex-start" | "start" => "start",
            "flex-end" | "end" => "end",
            "center" => "center",
            "space-between" => "between",
            "space-around" => "around",
            "space-evenly" => "evenly",
            "stretch" => "stretch",
            _ => return None,
        }
        .to_owned(),
        Family::AlignItems => match value {
            "flex-start" | "start" => "start",
            "flex-end" | "end" => "end",
            "center" => "center",
            "baseline" => "baseline",
            "stretch" => "stretch",
            _ => return None,
        }
        .to_owned(),
        Family::Z => {
            if value == "auto" {
                "auto".to_owned()
            } else {
                let number: i64 = value.parse().ok()?;
                // v3 has the steps 0 to 50 by ten; v4 takes any number.
                if tailwind == Tailwind::V3 && (!(0..=50).contains(&number) || number % 10 != 0) {
                    return None;
                }
                number.to_string()
            }
        }
    };
    Some(class_name(prefix, &suffix, false))
}

/// `var(--name)` for a custom-property token whose value `value` is, when exactly one such
/// token has it (two tokens of one value leave the choice to the person).
pub fn var_for(value: &str, tokens: &[RewriteToken]) -> Option<String> {
    let wanted = normalize_value(value);
    if wanted.is_empty() || wanted.starts_with("var(") {
        return None;
    }
    let mut found = tokens.iter().filter(|token| token.name.starts_with("--") && normalize_value(&token.value) == wanted);
    let first = found.next()?;
    found.next().is_none().then(|| format!("var({})", first.name))
}
