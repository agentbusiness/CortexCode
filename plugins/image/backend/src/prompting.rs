//! The prompt the picture model gets: the model's own text (written from the person's request, in
//! one small step) first, as it is; then what the size asks for (`icon`: one centred subject);
//! then the project's style line, so the tenth picture of a project looks like the first
//! (`docs/BUILDER-PLAN.md` 9.7). The style line comes from the project's styles
//! (`design.styles.read`): its colours, and its mood and template tags when the styles carry them.
//! The person's words stay authoritative: nothing is taken out of the prompt, and the style line
//! comes after it, so what the prompt says wins where the two differ.

use crate::frame::Frame;
use serde_json::{Value, json};

/// Colours of the project the style line names at most.
const MAX_COLOURS: usize = 5;
/// Mood and template tags it names at most.
const MAX_TAGS: usize = 6;

fn colour_like(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    (value.starts_with('#') && matches!(value.len(), 4 | 5 | 7 | 9) && value[1..].chars().all(|c| c.is_ascii_hexdigit()))
        || ["rgb(", "rgba(", "hsl(", "hsla(", "oklch(", "oklab(", "lab(", "lch("].iter().any(|prefix| value.starts_with(prefix))
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map(|list| list.iter().filter_map(Value::as_str).map(|text| text.trim().to_owned()).filter(|text| !text.is_empty()).collect()).unwrap_or_default()
}

/// The project's style line, or None when its styles say nothing about colour or mood (or there is
/// no design plugin).
pub async fn style_line(frame: &Frame, project_id: &str) -> Option<String> {
    let styles = match frame.call("design.styles.read", json!({ "project_id": project_id })).await {
        Ok(styles) => styles,
        Err(error) => {
            tracing::debug!("image: no styles for project {project_id}: {}", error.message);
            return None;
        }
    };
    let mut colours: Vec<String> = Vec::new();
    for token in styles.get("tokens").and_then(Value::as_array).into_iter().flatten() {
        if token.get("kind").and_then(Value::as_str) != Some("color") {
            continue;
        }
        let Some(value) = token.get("value").and_then(Value::as_str).map(str::trim) else { continue };
        if colour_like(value) && !colours.iter().any(|known| known.eq_ignore_ascii_case(value)) {
            colours.push(value.to_owned());
        }
        if colours.len() == MAX_COLOURS {
            break;
        }
    }
    // Mood and template tags, when the styles carry them (the style library adds them).
    let mut tags = strings(styles.get("mood"));
    for tag in strings(styles.get("template_tags")).into_iter().chain(strings(styles.get("tags"))) {
        if !tags.iter().any(|known| known.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
    }
    tags.truncate(MAX_TAGS);
    if colours.is_empty() && tags.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !tags.is_empty() {
        parts.push(tags.join(", "));
    }
    if !colours.is_empty() {
        parts.push(format!("colours {}", colours.join(" ")));
    }
    Some(format!("Style: {}.", parts.join("; ")))
}

/// The whole prompt: the model's text, the size's hint, the style line.
pub fn compose(prompt: &str, hint: &str, style: Option<&str>) -> String {
    let mut out = prompt.trim().trim_end_matches('.').to_owned();
    if !hint.is_empty() && !out.to_ascii_lowercase().contains(&hint.to_ascii_lowercase()) {
        out.push_str(&format!(", {hint}"));
    }
    out.push('.');
    if let Some(style) = style {
        out.push(' ');
        out.push_str(style);
    }
    out
}
