//! Design tokens as files hold them, read and written:
//!
//! - Design Tokens (DTCG) JSON: `$value`, `$type` (its own or its group's), aliases (`{a.b}`),
//!   the composite types (colour, dimension, shadow, typography, border, font family, cubic
//!   bezier, gradient). Style Dictionary JSON (`value`, `type`) is read by the same walk.
//! - A Tailwind theme (`tailwind.config.js`, `.ts`, `.cjs`, `.mjs`): the file is read as text and
//!   the `theme` object literal is parsed by structure, never run. `colors`, `spacing`,
//!   `fontSize`, `borderRadius`, `boxShadow` and `fontFamily`, in `theme` and in `theme.extend`.
//! - `DESIGN.md` (the Google Stitch format): the tokens of its front matter (`colors`,
//!   `typography`, `rounded`, `spacing`), and the token lists and tables of its sections.
//!
//! Every reader answers tokens with the file and line each is declared at. A file that does not
//! parse gives no tokens; the caller goes on with the other sources.

use crate::color;
use crate::styles::kind_of;
use cc_protocol::contracts::design::{Part, Token, token_kinds};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

/// The 1-based line of a byte offset.
pub fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|byte| **byte == b'\n').count() + 1
}

fn number_text(number: f64) -> String {
    let rounded = (number * 10_000.0).round() / 10_000.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded}") }
}

// ---- DTCG and Style Dictionary ----

/// One token of a JSON token file before its aliases are resolved.
struct Declared {
    path: Vec<String>,
    value: Value,
    kind: Option<String>,
}

fn collect_json(node: &Value, path: &mut Vec<String>, inherited: Option<&str>, out: &mut Vec<Declared>) {
    let Some(object) = node.as_object() else { return };
    let own_type = object.get("$type").and_then(Value::as_str);
    if let Some(value) = object.get("$value") {
        out.push(Declared { path: path.clone(), value: value.clone(), kind: own_type.or(inherited).map(str::to_owned) });
        return;
    }
    // Style Dictionary: `value` beside an optional `type`. A group that only happens to be
    // called `value` holds objects, not a scalar.
    if let Some(value) = object.get("value")
        && (!value.is_object() || object.get("type").is_some_and(Value::is_string))
    {
        let kind = object.get("type").and_then(Value::as_str).or(own_type).or(inherited);
        out.push(Declared { path: path.clone(), value: value.clone(), kind: kind.map(str::to_owned) });
        return;
    }
    let group_type = own_type.or(inherited);
    for (key, child) in object {
        if key.starts_with('$') || !child.is_object() {
            continue;
        }
        path.push(key.clone());
        collect_json(child, path, group_type, out);
        path.pop();
    }
}

/// `{a.b.c}` -> `a.b.c` (Style Dictionary also writes `{a.b.c.value}`).
fn alias_of(text: &str) -> Option<&str> {
    let inner = text.trim().strip_prefix('{')?.strip_suffix('}')?;
    (!inner.is_empty() && !inner.contains(['{', '}'])).then_some(inner.strip_suffix(".value").unwrap_or(inner))
}

/// A value with every alias in it replaced by what it names. An alias that names nothing, or
/// itself, stays as written.
fn resolve(value: &Value, declared: &HashMap<String, (Value, Option<String>)>, depth: u32) -> Value {
    if depth > 16 {
        return value.clone();
    }
    match value {
        Value::String(text) => {
            if let Some((target, _)) = alias_of(text).and_then(|name| declared.get(name)) {
                return resolve(target, declared, depth + 1);
            }
            if !text.contains('{') {
                return value.clone();
            }
            // References inside a longer text (`1px solid {color.line}`).
            let mut out = String::new();
            let mut rest = text.as_str();
            while let Some(open) = rest.find('{') {
                out.push_str(&rest[..open]);
                let Some(close) = rest[open..].find('}') else { break };
                let name = &rest[open + 1..open + close];
                let name = name.strip_suffix(".value").unwrap_or(name);
                match declared.get(name).and_then(|(target, kind)| css_value(&resolve(target, declared, depth + 1), kind.as_deref())) {
                    Some(written) => out.push_str(&written),
                    None => out.push_str(&rest[open..open + close + 1]),
                }
                rest = &rest[open + close + 1..];
            }
            out.push_str(rest);
            Value::String(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| resolve(item, declared, depth + 1)).collect()),
        Value::Object(object) => Value::Object(object.iter().map(|(key, item)| (key.clone(), resolve(item, declared, depth + 1))).collect()),
        other => other.clone(),
    }
}

/// A `{value, unit}` pair, a number or a text, as CSS.
fn dimension(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
        Value::Number(number) => number.as_f64().map(number_text),
        Value::Object(object) => {
            let number = object.get("value").and_then(Value::as_f64)?;
            Some(format!("{}{}", number_text(number), object.get("unit").and_then(Value::as_str).unwrap_or("")))
        }
        _ => None,
    }
}

/// A DTCG colour (`{colorSpace, components, alpha, hex}`) or a text, as CSS.
fn colour(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
        Value::Object(object) => {
            let alpha = object.get("alpha").and_then(Value::as_f64).unwrap_or(1.0);
            if let Some(hex) = object.get("hex").and_then(Value::as_str).filter(|hex| alpha >= 1.0 && hex.starts_with('#')) {
                return Some(hex.to_owned());
            }
            let components: Vec<String> = object.get("components")?.as_array()?.iter().map(|part| part.as_f64().map(number_text).unwrap_or_else(|| "none".to_owned())).collect();
            if components.len() != 3 {
                return None;
            }
            let space = object.get("colorSpace").and_then(Value::as_str).unwrap_or("srgb");
            let tail = if alpha < 1.0 { format!(" / {}", number_text(alpha)) } else { String::new() };
            Some(match space {
                "srgb" => {
                    let channels: Vec<String> = object.get("components")?.as_array()?.iter().map(|part| number_text((part.as_f64().unwrap_or(0.0) * 255.0).round())).collect();
                    format!("rgb({}{tail})", channels.join(" "))
                }
                "hsl" | "hwb" | "lab" | "lch" | "oklab" | "oklch" => format!("{space}({}{tail})", components.join(" ")),
                other => format!("color({other} {}{tail})", components.join(" ")),
            })
        }
        _ => None,
    }
}

fn one_shadow(value: &Value) -> Option<String> {
    let object = value.as_object()?;
    let side = |name: &str| object.get(name).and_then(dimension).unwrap_or_else(|| "0".to_owned());
    let mut out = String::new();
    if object.get("inset").and_then(Value::as_bool) == Some(true) {
        out.push_str("inset ");
    }
    out.push_str(&format!("{} {} {} {}", side("offsetX"), side("offsetY"), side("blur"), side("spread")));
    if let Some(colour) = object.get("color").and_then(colour) {
        out.push(' ');
        out.push_str(&colour);
    }
    Some(out)
}

fn family(value: &Value) -> Option<String> {
    let quoted = |name: &str| {
        let name = name.trim().trim_matches(['"', '\'']);
        if name.contains(' ') { format!("\"{name}\"") } else { name.to_owned() }
    };
    match value {
        Value::String(text) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
        Value::Array(items) => {
            let names: Vec<String> = items.iter().filter_map(Value::as_str).map(quoted).collect();
            (!names.is_empty()).then(|| names.join(", "))
        }
        _ => None,
    }
}

/// A resolved token value as one CSS value; None when it has no CSS form.
fn css_value(value: &Value, kind: Option<&str>) -> Option<String> {
    match (kind.unwrap_or(""), value) {
        (_, Value::Null | Value::Bool(_)) => None,
        ("color", value) => colour(value),
        ("shadow", Value::Array(items)) => {
            let shadows: Vec<String> = items.iter().filter_map(one_shadow).collect();
            (!shadows.is_empty()).then(|| shadows.join(", "))
        }
        ("shadow", Value::Object(_)) => one_shadow(value),
        ("fontFamily", value) => family(value),
        ("cubicBezier", Value::Array(items)) => {
            let points: Vec<String> = items.iter().filter_map(Value::as_f64).map(number_text).collect();
            (points.len() == 4).then(|| format!("cubic-bezier({})", points.join(", ")))
        }
        ("typography", Value::Object(object)) => {
            let size = object.get("fontSize").and_then(dimension)?;
            let family = object.get("fontFamily").and_then(family)?;
            let weight = object.get("fontWeight").and_then(dimension).map(|weight| format!("{weight} ")).unwrap_or_default();
            let line = object.get("lineHeight").and_then(dimension).map(|line| format!("/{line}")).unwrap_or_default();
            Some(format!("{weight}{size}{line} {family}"))
        }
        ("border", Value::Object(object)) => {
            let width = object.get("width").and_then(dimension)?;
            let style = object.get("style").and_then(Value::as_str).unwrap_or("solid");
            let colour = object.get("color").and_then(colour)?;
            Some(format!("{width} {style} {colour}"))
        }
        ("gradient", Value::Array(items)) => {
            let stops: Vec<String> = items
                .iter()
                .filter_map(|stop| {
                    let colour = stop.get("color").and_then(colour)?;
                    Some(match stop.get("position").and_then(Value::as_f64) {
                        Some(position) => format!("{colour} {}%", number_text(position * 100.0)),
                        None => colour,
                    })
                })
                .collect();
            (stops.len() >= 2).then(|| format!("linear-gradient({})", stops.join(", ")))
        }
        (_, Value::String(text)) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
        (_, Value::Number(number)) => number.as_f64().map(number_text),
        (_, Value::Object(object)) if object.contains_key("components") => colour(value),
        (_, Value::Object(object)) if object.contains_key("value") => dimension(value),
        (_, Value::Object(object)) if object.contains_key("offsetX") => one_shadow(value),
        (_, Value::Array(items)) if items.iter().all(Value::is_string) => family(value),
        _ => None,
    }
}

/// A token's kind from the file's own type, else from its name and value.
fn kind_from(declared: Option<&str>, name: &str, value: &str) -> &'static str {
    let guessed = kind_of(name, value);
    match declared.unwrap_or("") {
        "color" => token_kinds::COLOR,
        "shadow" | "boxShadow" => token_kinds::SHADOW,
        "fontFamily" | "fontFamilies" | "typography" => token_kinds::FONT,
        "borderRadius" => token_kinds::RADIUS,
        "spacing" => token_kinds::SPACE,
        "dimension" | "sizing" | "fontSizes" | "fontSize" => {
            if guessed == token_kinds::RADIUS || guessed == token_kinds::SPACE { guessed } else { token_kinds::SIZE }
        }
        _ => guessed,
    }
}

/// Where a token's key stands in the file: each segment of its path is looked for after the one
/// before it.
fn path_line(text: &str, path: &[String]) -> usize {
    let mut at = 0;
    for segment in path {
        let key = serde_json::to_string(segment).unwrap_or_default();
        match text[at..].find(&key) {
            Some(found) => at += found + key.len(),
            None => break,
        }
    }
    line_of(text, at)
}

/// The tokens of a DTCG or Style Dictionary JSON file, each named by its path (`color.brand`).
pub fn json_tokens(file: &str, text: &str) -> Vec<Token> {
    let Ok(root) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let mut declared = Vec::new();
    collect_json(&root, &mut Vec::new(), None, &mut declared);
    let by_name: HashMap<String, (Value, Option<String>)> = declared.iter().map(|token| (token.path.join("."), (token.value.clone(), token.kind.clone()))).collect();
    let mut out = Vec::new();
    for token in &declared {
        let name = token.path.join(".");
        // A token that is an alias takes the type of what it names, when it has none of its own.
        let aliased = token.value.as_str().and_then(alias_of).and_then(|target| by_name.get(target)).and_then(|(_, kind)| kind.clone());
        let kind = token.kind.clone().or(aliased);
        let Some(value) = css_value(&resolve(&token.value, &by_name, 0), kind.as_deref()) else { continue };
        out.push(Token { kind: kind_from(kind.as_deref(), &name, &value).to_owned(), name, value, source: format!("{file}:{}", path_line(text, &token.path)) });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// A token's name as a DTCG path: a custom property goes under its kind (`--accent` ->
/// `color.accent`), a name that is a path already stays one.
fn dtcg_path(token: &Token) -> Vec<String> {
    let clean = |segment: &str| {
        let segment: String = segment.chars().map(|ch| if matches!(ch, '{' | '}' | '.') { '-' } else { ch }).collect();
        let segment = segment.trim_start_matches('$').to_owned();
        if segment.is_empty() { "token".to_owned() } else { segment }
    };
    match token.name.strip_prefix("--") {
        Some(name) => vec![token.kind.clone(), clean(name)],
        None if token.name.contains('.') => token.name.split('.').map(clean).collect(),
        None => vec![token.kind.clone(), clean(&token.name)],
    }
}

/// `12px` -> (12, "px"); only the units DTCG knows (`px`, `rem`).
fn px_or_rem(value: &str) -> Option<(f64, &'static str)> {
    let value = value.trim();
    for unit in ["px", "rem"] {
        if let Some(number) = value.strip_suffix(unit).and_then(|number| number.trim().parse::<f64>().ok()) {
            return Some((number, unit));
        }
    }
    None
}

fn dtcg_dimension(value: &str) -> Option<Value> {
    px_or_rem(value).map(|(number, unit)| json!({ "value": number, "unit": unit }))
}

fn dtcg_colour(value: &str) -> Option<Value> {
    let colour = color::parse(value)?;
    let channel = |at: usize| (colour[at] / 255.0 * 10_000.0).round() / 10_000.0;
    let mut out = json!({
        "colorSpace": "srgb",
        "components": [channel(0), channel(1), channel(2)],
        "hex": format!("#{:02x}{:02x}{:02x}", colour[0].round() as u8, colour[1].round() as u8, colour[2].round() as u8),
    });
    if colour[3] < 1.0 {
        out["alpha"] = json!((colour[3] * 1000.0).round() / 1000.0);
    }
    Some(out)
}

/// One shadow (`0 1px 2px rgb(0 0 0 / 0.2)`) as a DTCG shadow; None for several, or an inset one
/// with anything that is not a length or a colour.
fn dtcg_shadow(value: &str) -> Option<Value> {
    let mut lengths = Vec::new();
    let mut shade = None;
    let mut inset = false;
    let mut depth = 0usize;
    let mut word = String::new();
    let mut words = Vec::new();
    for ch in value.trim().chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return None,
            _ => {}
        }
        if ch.is_whitespace() && depth == 0 {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    for word in &words {
        if word == "inset" {
            inset = true;
        } else if word == "0" {
            lengths.push(json!({ "value": 0, "unit": "px" }));
        } else if let Some(length) = dtcg_dimension(word) {
            lengths.push(length);
        } else if shade.is_none() {
            shade = Some(dtcg_colour(word)?);
        } else {
            return None;
        }
    }
    if lengths.len() < 2 || lengths.len() > 4 {
        return None;
    }
    let zero = json!({ "value": 0, "unit": "px" });
    let mut out = json!({
        "color": shade?,
        "offsetX": lengths[0],
        "offsetY": lengths[1],
        "blur": lengths.get(2).cloned().unwrap_or_else(|| zero.clone()),
        "spread": lengths.get(3).cloned().unwrap_or(zero),
    });
    if inset {
        out["inset"] = json!(true);
    }
    Some(out)
}

/// Put a token at its path, making the groups on the way. A token that stands where a group
/// is needed gives way to the group.
fn insert_at(group: &mut Map<String, Value>, path: &[String], entry: Value) {
    let Some((first, rest)) = path.split_first() else { return };
    if rest.is_empty() {
        group.insert(first.clone(), entry);
        return;
    }
    let next = group.entry(first.clone()).or_insert_with(|| json!({}));
    if !next.is_object() || next.get("$value").is_some() {
        *next = json!({});
    }
    if let Some(object) = next.as_object_mut() {
        insert_at(object, rest, entry);
    }
}

/// Tokens as one Design Tokens (DTCG) document. A value with a DTCG form is written in it with
/// its `$type`; a value that only CSS can say (`color-mix(...)`, `clamp(...)`) is written as
/// text without a type.
pub fn dtcg(tokens: &[Token]) -> Value {
    let paths: HashMap<&str, Vec<String>> = tokens.iter().map(|token| (token.name.as_str(), dtcg_path(token))).collect();
    let mut root = Map::new();
    for token in tokens {
        let value = token.value.trim();
        // `var(--other)` is an alias of that token.
        let alias = value.strip_prefix("var(").and_then(|inner| inner.strip_suffix(')')).map(str::trim).and_then(|name| paths.get(name)).map(|path| format!("{{{}}}", path.join(".")));
        let typed: Option<(&str, Value)> = match token.kind.as_str() {
            token_kinds::COLOR => dtcg_colour(value).map(|colour| ("color", colour)),
            token_kinds::SIZE | token_kinds::SPACE | token_kinds::RADIUS => dtcg_dimension(value).map(|length| ("dimension", length)),
            token_kinds::FONT => {
                let names: Vec<String> = value.split(',').map(|name| name.trim().trim_matches(['"', '\'']).to_owned()).filter(|name| !name.is_empty()).collect();
                (!names.is_empty() && !value.contains('(')).then(|| ("fontFamily", if names.len() == 1 { json!(names[0]) } else { json!(names) }))
            }
            token_kinds::SHADOW => dtcg_shadow(value).map(|shadow| ("shadow", shadow)),
            _ => value.parse::<f64>().ok().map(|number| ("number", json!(number))),
        };
        let mut entry = Map::new();
        match (alias, typed) {
            (Some(alias), _) => {
                entry.insert("$value".to_owned(), json!(alias));
            }
            (None, Some((kind, written))) => {
                entry.insert("$type".to_owned(), json!(kind));
                entry.insert("$value".to_owned(), written);
            }
            (None, None) => {
                entry.insert("$value".to_owned(), json!(value));
            }
        }
        if !token.source.is_empty() {
            entry.insert("$description".to_owned(), json!(format!("Declared at {}", token.source)));
        }
        insert_at(&mut root, &paths[token.name.as_str()], Value::Object(entry));
    }
    Value::Object(root)
}

// ---- a Tailwind theme ----

/// A value of a JavaScript literal, as far as a theme or an icon's data needs it.
pub enum Js {
    Text(String),
    Object(Vec<(String, Js, usize)>),
    Array(Vec<Js>),
    /// An expression: a call, a reference, a function.
    Other,
}

struct Reader<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str, at: usize) -> Self {
        Self { text, bytes: text.as_bytes(), at }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Step over white space and comments.
    fn skip_space(&mut self) {
        loop {
            match (self.peek(), self.bytes.get(self.at + 1).copied()) {
                (Some(byte), _) if byte.is_ascii_whitespace() => self.at += 1,
                (Some(b'/'), Some(b'/')) => {
                    while self.peek().is_some_and(|byte| byte != b'\n') {
                        self.at += 1;
                    }
                }
                (Some(b'/'), Some(b'*')) => {
                    self.at += 2;
                    while self.at < self.bytes.len() && !(self.bytes[self.at] == b'*' && self.bytes.get(self.at + 1) == Some(&b'/')) {
                        self.at += 1;
                    }
                    self.at = (self.at + 2).min(self.bytes.len());
                }
                _ => return,
            }
        }
    }

    /// A string literal at the cursor: its text. A template with `${...}` is no plain text.
    fn string(&mut self) -> Option<String> {
        let quote = self.peek().filter(|byte| matches!(*byte, b'"' | b'\'' | b'`'))?;
        let mut out = Vec::new();
        let mut plain = true;
        self.at += 1;
        while let Some(byte) = self.peek() {
            self.at += 1;
            if byte == quote {
                return plain.then(|| String::from_utf8_lossy(&out).into_owned());
            }
            if byte == b'\\' {
                if let Some(next) = self.peek() {
                    self.at += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'\n' => {}
                        other => out.push(other),
                    }
                }
                continue;
            }
            if quote == b'`' && byte == b'$' && self.peek() == Some(b'{') {
                plain = false;
            }
            out.push(byte);
        }
        None
    }

    /// Step over an expression: up to the `,` that ends it, or the bracket that closes what
    /// holds it (neither is taken).
    fn skip_expression(&mut self) {
        let mut depth = 0usize;
        while let Some(byte) = self.peek() {
            match byte {
                b'"' | b'\'' | b'`' => {
                    self.string();
                    continue;
                }
                b'/' if matches!(self.bytes.get(self.at + 1).copied(), Some(b'/') | Some(b'*')) => {
                    self.skip_space();
                    continue;
                }
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                b',' if depth == 0 => return,
                _ => {}
            }
            self.at += 1;
        }
    }

    fn word(&mut self) -> &'a str {
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'.' | b'-' | b'+')) {
            self.at += 1;
        }
        &self.text[start..self.at]
    }

    fn value(&mut self) -> Js {
        self.skip_space();
        let start = self.at;
        let value = match self.peek() {
            Some(b'{') => Js::Object(self.object()),
            Some(b'[') => Js::Array(self.array()),
            Some(b'"' | b'\'' | b'`') => self.string().map(Js::Text).unwrap_or(Js::Other),
            Some(byte) if byte.is_ascii_digit() || byte == b'-' || byte == b'.' => {
                let word = self.word();
                if word.parse::<f64>().is_ok() { Js::Text(word.to_owned()) } else { Js::Other }
            }
            _ => Js::Other,
        };
        // More after the literal makes it an expression (`'a' + b`, `{...}.x`, `[1][0]`).
        self.skip_space();
        match self.peek() {
            None | Some(b',' | b'}' | b']' | b')' | b';') if !matches!(value, Js::Other) => value,
            _ => {
                self.at = self.at.max(start);
                self.skip_expression();
                Js::Other
            }
        }
    }

    /// The object literal at the cursor (`{`): its entries with where each key stands. Spreads,
    /// computed keys, shorthand properties and methods are stepped over.
    fn object(&mut self) -> Vec<(String, Js, usize)> {
        let mut entries = Vec::new();
        self.at += 1;
        loop {
            self.skip_space();
            let key_at = self.at;
            match self.peek() {
                None => return entries,
                Some(b'}') => {
                    self.at += 1;
                    return entries;
                }
                Some(b',') => {
                    self.at += 1;
                    continue;
                }
                _ => {}
            }
            let key = match self.peek() {
                Some(b'"' | b'\'' | b'`') => self.string(),
                Some(byte) if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' => {
                    let start = self.at;
                    while self.peek().is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$') {
                        self.at += 1;
                    }
                    Some(self.text[start..self.at].to_owned())
                }
                _ => None,
            };
            self.skip_space();
            match (key, self.peek()) {
                (Some(key), Some(b':')) => {
                    self.at += 1;
                    let value = self.value();
                    entries.push((key, value, key_at));
                }
                _ => {
                    if self.at == key_at {
                        // Nothing was read (a spread, a computed key): take a step, so the loop moves.
                        self.at += 1;
                    }
                    self.skip_expression();
                }
            }
        }
    }

    fn array(&mut self) -> Vec<Js> {
        let mut items = Vec::new();
        self.at += 1;
        loop {
            self.skip_space();
            match self.peek() {
                None => return items,
                Some(b']') => {
                    self.at += 1;
                    return items;
                }
                Some(b',') => self.at += 1,
                Some(b'.') if self.bytes.get(self.at + 1) == Some(&b'.') => self.skip_expression(),
                _ => {
                    let before = self.at;
                    items.push(self.value());
                    if self.at == before {
                        self.at += 1;
                    }
                }
            }
        }
    }
}

/// The JavaScript literal that starts at `at` (an array, an object, a text or a number), parsed
/// by structure. What is computed inside it is `Js::Other`.
pub fn js_literal(text: &str, at: usize) -> Js {
    Reader::new(text, at).value()
}

/// Where the `theme` object literal of a Tailwind config starts (its `{`).
fn theme_start(text: &str) -> Option<usize> {
    let mut reader = Reader::new(text, 0);
    while let Some(byte) = reader.peek() {
        match byte {
            b'"' | b'\'' | b'`' => {
                let key = reader.string();
                if key.as_deref() == Some("theme") && follows_colon_brace(&mut reader) {
                    return Some(reader.at);
                }
            }
            b'/' if matches!(reader.bytes.get(reader.at + 1).copied(), Some(b'/') | Some(b'*')) => reader.skip_space(),
            byte if byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$' => {
                let start = reader.at;
                while reader.peek().is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$') {
                    reader.at += 1;
                }
                let own = start == 0 || reader.bytes[start - 1] != b'.';
                if own && &text[start..reader.at] == "theme" && follows_colon_brace(&mut reader) {
                    return Some(reader.at);
                }
            }
            _ => reader.at += 1,
        }
    }
    None
}

/// Whether `: {` comes next; the cursor is left on the `{` when it does.
fn follows_colon_brace(reader: &mut Reader) -> bool {
    let back = reader.at;
    reader.skip_space();
    if reader.peek() == Some(b':') {
        reader.at += 1;
        reader.skip_space();
        if reader.peek() == Some(b'{') {
            return true;
        }
    }
    reader.at = back;
    false
}

const THEME_SECTIONS: &[(&str, &str)] = &[
    ("colors", token_kinds::COLOR),
    ("spacing", token_kinds::SPACE),
    ("fontSize", token_kinds::SIZE),
    ("borderRadius", token_kinds::RADIUS),
    ("boxShadow", token_kinds::SHADOW),
    ("fontFamily", token_kinds::FONT),
];

fn theme_section(file: &str, text: &str, section: &str, kind: &str, entries: &[(String, Js, usize)], path: &mut Vec<String>, out: &mut Vec<Token>) {
    for (key, value, at) in entries {
        // `DEFAULT` is the group's own value (`brand: { DEFAULT: ... }` is `brand`).
        let pushed = key != "DEFAULT";
        if pushed {
            path.push(key.clone());
        }
        let written = match value {
            Js::Text(text) => Some(text.trim().to_owned()),
            // A font family is a list of names; a font size is its size, then its line height.
            Js::Array(items) if section == "fontFamily" => {
                let names: Vec<&str> = items.iter().filter_map(|item| if let Js::Text(name) = item { Some(name.as_str()) } else { None }).collect();
                (!names.is_empty()).then(|| names.join(", "))
            }
            Js::Array(items) => items.first().and_then(|item| if let Js::Text(first) = item { Some(first.trim().to_owned()) } else { None }),
            Js::Object(inner) => {
                theme_section(file, text, section, kind, inner, path, out);
                None
            }
            Js::Other => None,
        };
        if let Some(value) = written.filter(|value| !value.is_empty()) {
            let name = if path.is_empty() { section.to_owned() } else { format!("{section}.{}", path.join(".")) };
            out.push(Token { name, kind: kind.to_owned(), value, source: format!("{file}:{}", line_of(text, *at)) });
        }
        if pushed {
            path.pop();
        }
    }
}

/// The tokens of a Tailwind config's `theme` (and `theme.extend`, which wins where both name
/// one), each named by its place (`colors.brand.500`). The file is parsed, never run: a value
/// that is computed (`colors.blue[500]`, a function of the theme) gives no token.
pub fn tailwind_tokens(file: &str, text: &str) -> Vec<Token> {
    let Some(start) = theme_start(text) else { return Vec::new() };
    let theme = Reader::new(text, start).object();
    let mut base = Vec::new();
    let mut extended = Vec::new();
    for (key, value, _) in &theme {
        let Js::Object(entries) = value else { continue };
        if key == "extend" {
            for (key, value, _) in entries {
                if let (Some((section, kind)), Js::Object(inner)) = (THEME_SECTIONS.iter().find(|(section, _)| section == key), value) {
                    theme_section(file, text, section, kind, inner, &mut Vec::new(), &mut extended);
                }
            }
        } else if let Some((section, kind)) = THEME_SECTIONS.iter().find(|(section, _)| section == key) {
            theme_section(file, text, section, kind, entries, &mut Vec::new(), &mut base);
        }
    }
    for token in base {
        if !extended.iter().any(|other: &Token| other.name == token.name) {
            extended.push(token);
        }
    }
    extended.sort_by(|a, b| a.name.cmp(&b.name));
    extended
}

// ---- DESIGN.md ----

/// The groups of a `DESIGN.md` that hold tokens, by front matter key or heading word.
fn design_group(word: &str) -> Option<(&'static str, &'static str)> {
    let word = word.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| word.contains(needle));
    if has(&["color", "colour", "palette"]) {
        Some(("colors", token_kinds::COLOR))
    } else if has(&["typograph", "font", "type scale"]) {
        Some(("typography", token_kinds::FONT))
    } else if has(&["rounded", "radius", "radii", "shape", "corner"]) {
        Some(("rounded", token_kinds::RADIUS))
    } else if has(&["spacing", "space", "layout", "grid"]) {
        Some(("spacing", token_kinds::SPACE))
    } else if has(&["elevation", "shadow", "depth"]) {
        Some(("elevation", token_kinds::SHADOW))
    } else if has(&["size", "sizing"]) {
        Some(("sizes", token_kinds::SIZE))
    } else {
        None
    }
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            return text[1..text.len() - 1].to_owned();
        }
    }
    text.to_owned()
}

/// A front matter scalar without its trailing comment. `#` starts a comment only after a space,
/// and not when it starts a colour (`#0a7`).
fn scalar(text: &str) -> String {
    let text = text.trim();
    if text.starts_with(['"', '\'']) {
        let quote = text.as_bytes()[0] as char;
        if let Some(end) = text[1..].find(quote) {
            return text[1..1 + end].to_owned();
        }
    }
    let mut end = text.len();
    for (at, _) in text.match_indices(" #") {
        let after = &text[at + 2..];
        let hex = after.chars().take_while(char::is_ascii_hexdigit).count();
        let colour = matches!(hex, 3 | 4 | 6 | 8) && after[hex..].chars().next().is_none_or(char::is_whitespace);
        if !colour {
            end = at;
            break;
        }
    }
    text[..end].trim().to_owned()
}

/// The token of one typography property (`typography.body.fontSize`).
fn typography_kind(property: &str) -> &'static str {
    match property {
        "fontFamily" | "font-family" | "family" => token_kinds::FONT,
        "fontWeight" | "font-weight" | "weight" | "fontFeature" | "fontVariation" => token_kinds::OTHER,
        _ => token_kinds::SIZE,
    }
}

/// The tokens of a `DESIGN.md` front matter: nested `key: value` lines under the token groups.
fn front_matter_tokens(file: &str, matter: &str, first_line: usize) -> Vec<Token> {
    let mut raw: Vec<(Vec<String>, String, usize)> = Vec::new();
    // The keys above the current line, each with its indent.
    let mut stack: Vec<(usize, String)> = Vec::new();
    for (index, line) in matter.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("- ") {
            continue;
        }
        let indent = line.len() - trimmed.len();
        while stack.last().is_some_and(|(level, _)| *level >= indent) {
            stack.pop();
        }
        // The key ends at the first `:` that a space or the line's end follows.
        let Some(colon) = trimmed.char_indices().find(|(at, ch)| *ch == ':' && trimmed[at + 1..].chars().next().is_none_or(char::is_whitespace)).map(|(at, _)| at) else { continue };
        let key = unquote(&trimmed[..colon]);
        let value = scalar(&trimmed[colon + 1..]);
        if value.is_empty() || value == "|" || value == ">" {
            stack.push((indent, key));
        } else {
            let mut path: Vec<String> = stack.iter().map(|(_, key)| key.clone()).collect();
            path.push(key);
            raw.push((path, value, first_line + index));
        }
    }
    let by_name: HashMap<String, String> = raw.iter().map(|(path, value, _)| (path.join("."), value.clone())).collect();
    let mut out = Vec::new();
    for (path, value, line) in &raw {
        let Some((group, kind)) = path.first().and_then(|top| design_group(top)).filter(|_| path.len() >= 2) else { continue };
        // `{colors.primary}` names another value of the front matter.
        let mut value = value.clone();
        for _ in 0..8 {
            match alias_of(&value).and_then(|name| by_name.get(name)) {
                Some(target) => value = target.clone(),
                None => break,
            }
        }
        let kind = if group == "typography" { typography_kind(path.last().map(String::as_str).unwrap_or("")) } else { kind };
        let name = format!("{group}.{}", path[1..].join("."));
        out.push(Token { name, kind: kind.to_owned(), value, source: format!("{file}:{line}") });
    }
    out
}

/// The first colour, length or code span of a text: what a list item or a table cell gives as a
/// token's value.
fn value_in(text: &str, kind: &str) -> Option<String> {
    if let Some(open) = text.find('`')
        && let Some(close) = text[open + 1..].find('`')
    {
        let code = text[open + 1..open + 1 + close].trim();
        if !code.is_empty() {
            return Some(code.to_owned());
        }
    }
    // A font is named in words: what follows the name, as written.
    if kind == token_kinds::FONT {
        let written = text.trim().trim_start_matches(':').trim().trim_end_matches('.');
        return (!written.is_empty()).then(|| written.to_owned());
    }
    let words = || text.split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '(' | ')' | '|')).map(|word| word.trim_matches(['*', '.', ':', '"', '\''])).filter(|word| !word.is_empty());
    if let Some(hex) = words().find(|word| word.starts_with('#') && matches!(word.len(), 4 | 5 | 7 | 9) && word[1..].chars().all(|ch| ch.is_ascii_hexdigit())) {
        return Some(hex.to_owned());
    }
    if kind == token_kinds::COLOR {
        return None;
    }
    if let Some(length) = words().find(|word| {
        let number = word.trim_end_matches(|ch: char| ch.is_ascii_alphabetic() || ch == '%');
        number.len() < word.len() && number.parse::<f64>().is_ok()
    }) {
        return Some(length.to_owned());
    }
    None
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// The tokens a `DESIGN.md` names in its sections: list items (`- **Primary** (`#0a7`): ...`,
/// `- Primary: #0a7`) and table rows under a heading that names a token group.
fn section_tokens(file: &str, body: &str, first_line: usize) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut group: Option<(&'static str, &'static str)> = None;
    for (index, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix('#') {
            group = design_group(heading.trim_start_matches('#').trim());
            continue;
        }
        let Some((group_name, kind)) = group else { continue };
        let (name, rest) = if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            let item = item.trim();
            if let Some(bold) = item.strip_prefix("**").and_then(|after| after.split_once("**")) {
                (bold.0.trim().trim_end_matches(':').to_owned(), bold.1.to_owned())
            } else if let Some(code) = item.strip_prefix('`').and_then(|after| after.split_once('`')) {
                (code.0.trim().to_owned(), code.1.to_owned())
            } else if let Some((name, rest)) = item.split_once(':') {
                (name.trim().to_owned(), rest.to_owned())
            } else {
                continue;
            }
        } else if trimmed.starts_with('|') {
            let cells: Vec<&str> = trimmed.trim_matches('|').split('|').map(str::trim).collect();
            // The header's rule, and a header row (no value in it), are not tokens.
            let heads = ["name", "token", "role", "color", "colour", "style", "property", "level", "step"];
            if cells.len() < 2 || cells.iter().all(|cell| cell.chars().all(|ch| matches!(ch, '-' | ':' | ' '))) || heads.contains(&cells[0].to_ascii_lowercase().as_str()) {
                continue;
            }
            (cells[0].trim_matches(['*', '`']).trim().to_owned(), cells[1..].join(" | "))
        } else {
            continue;
        };
        let Some(value) = value_in(&rest, kind) else { continue };
        let name = if name.starts_with("--") { name } else { format!("{group_name}.{}", slug(&name)) };
        if name.ends_with('.') || out.iter().any(|token| token.name == name) {
            continue;
        }
        out.push(Token { name, kind: kind.to_owned(), value, source: format!("{file}:{}", first_line + index) });
    }
    out
}

/// The tokens of a `DESIGN.md`: its front matter's first, then those only its sections name.
pub fn design_md_tokens(file: &str, text: &str) -> Vec<Token> {
    let normal = text.replace("\r\n", "\n");
    let (matter, body, body_line) = match normal.strip_prefix("---\n").and_then(|rest| rest.find("\n---").map(|end| (rest, end))) {
        Some((rest, end)) => {
            let after = rest[end + 4..].find('\n').map(|line_end| end + 4 + line_end + 1).unwrap_or(rest.len());
            (Some(&rest[..end]), &rest[after..], line_of(&normal, 4 + after))
        }
        None => (None, normal.as_str(), 1),
    };
    let mut out = matter.map(|matter| front_matter_tokens(file, matter, 2)).unwrap_or_default();
    for token in section_tokens(file, body, body_line) {
        if !out.iter().any(|known| known.name == token.name) {
            out.push(token);
        }
    }
    out
}

fn yaml_text(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn yaml_key(name: &str) -> String {
    let plain = !name.is_empty() && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    if plain { name.to_owned() } else { yaml_text(name) }
}

/// A token's key inside its group: without the leading `--` and without the group's own name
/// in front (`colors.brand` under `colors` is `brand`).
fn design_key(token: &Token, group: &str) -> String {
    let name = token.name.trim_start_matches('-');
    name.strip_prefix(group).and_then(|rest| rest.strip_prefix('.')).unwrap_or(name).to_owned()
}

/// A `DESIGN.md` in the Google Stitch format: the tokens as front matter (`colors`, `typography`,
/// `rounded`, `spacing`, and `elevation` and `sizes` beside them), then the same in words, the
/// project's parts and, when given, the screens of a mockup.
pub fn design_md(title: &str, overview: &str, tokens: &[Token], parts: &[Part], screens: &[String]) -> String {
    let of_kind = |kind: &str| tokens.iter().filter(|token| token.kind == kind).collect::<Vec<&Token>>();
    let mut out = format!("---\nversion: alpha\nname: {}\n", yaml_text(title));
    for (group, kind) in [("colors", token_kinds::COLOR), ("rounded", token_kinds::RADIUS), ("spacing", token_kinds::SPACE), ("sizes", token_kinds::SIZE), ("elevation", token_kinds::SHADOW)] {
        let listed = of_kind(kind);
        if listed.is_empty() {
            continue;
        }
        out.push_str(&format!("{group}:\n"));
        for token in listed {
            out.push_str(&format!("  {}: {}\n", yaml_key(&design_key(token, group)), yaml_text(&token.value)));
        }
    }
    let fonts = of_kind(token_kinds::FONT);
    if !fonts.is_empty() {
        out.push_str("typography:\n");
        for token in &fonts {
            let key = design_key(token, "typography");
            // A family read from a front matter comes back under the same key.
            let key = key.strip_suffix(".fontFamily").unwrap_or(&key).to_owned();
            out.push_str(&format!("  {}:\n    fontFamily: {}\n", yaml_key(&key), yaml_text(&token.value)));
        }
    }
    out.push_str(&format!("---\n\n# {title}\n\n## Overview\n\n{}\n", overview.trim()));
    for (heading, kind) in [
        ("Colors", token_kinds::COLOR),
        ("Typography", token_kinds::FONT),
        ("Layout", token_kinds::SPACE),
        ("Sizes", token_kinds::SIZE),
        ("Elevation & Depth", token_kinds::SHADOW),
        ("Shapes", token_kinds::RADIUS),
        ("Other tokens", token_kinds::OTHER),
    ] {
        let listed = of_kind(kind);
        if listed.is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {heading}\n\n"));
        for token in listed {
            let place = if token.source.is_empty() { String::new() } else { format!(": declared at {}", token.source) };
            out.push_str(&format!("- **{}** (`{}`){place}\n", token.name, token.value));
        }
    }
    if !parts.is_empty() {
        out.push_str("\n## Components\n\n");
        for part in parts {
            let place = if part.source.is_empty() { String::new() } else { format!(": {}", part.source) };
            out.push_str(&format!("- **{}**{place}\n", part.name));
        }
    }
    if !screens.is_empty() {
        out.push_str("\n## Screens\n\n");
        for screen in screens {
            out.push_str(&format!("- {screen}\n"));
        }
    }
    out
}
