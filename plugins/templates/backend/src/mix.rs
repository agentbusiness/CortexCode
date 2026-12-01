//! The host's variation ("mix it up a bit"): from the picked palette, type pair and scale, a seed
//! swaps each within its compatible set (its `meta.neighbours`, else the items of its kind that
//! share at least two of its tags). Seed 0 keeps the picks; seed 1 always moves the palette.
//! Every value comes from an item: nothing is invented.

use crate::library::{Library, Loaded};
use cc_protocol::RpcError;
use cc_protocol::contracts::templates::{MixParams, MixResult, TokenValue, kinds};

/// Tags every palette or pair carries, which say nothing about fit.
const PLAIN_TAGS: &[&str] = &["light", "dark", "palette", "type-pair", "scale"];

fn spread(seed: u64, salt: u64) -> u64 {
    // splitmix64: the same seed always gives the same mix.
    let mut z = seed.wrapping_add(salt).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The item and the ones a mix may swap it for, the item first.
fn compatible<'a>(library: &'a Library, picked: &'a Loaded) -> Vec<&'a Loaded> {
    let kind = picked.item.meta.kind.as_str();
    let mut set = vec![picked];
    let named: Vec<&Loaded> =
        picked.item.meta.neighbours.iter().filter_map(|name| library.get(name)).filter(|loaded| loaded.item.meta.kind == kind && loaded.item.name != picked.item.name).collect();
    if !named.is_empty() {
        set.extend(named);
        return set;
    }
    let mine: Vec<&String> = picked.item.meta.tags.iter().filter(|tag| !PLAIN_TAGS.contains(&tag.as_str())).collect();
    for other in library.of_kind(kind) {
        if other.item.name == picked.item.name {
            continue;
        }
        let shared = other.item.meta.tags.iter().filter(|tag| mine.contains(tag)).count();
        if shared >= 2 {
            set.push(other);
        }
    }
    set
}

fn pick<'a>(library: &'a Library, name: &str, kind: &str, seed: u64, salt: u64, always_move: bool) -> Result<&'a Loaded, RpcError> {
    let picked = library.get(name).filter(|loaded| loaded.item.meta.kind == kind).ok_or_else(|| {
        RpcError::not_found(format!("no {kind} named `{name}`. The names are in templates.list {{kind: \"{kind}\"}}."))
    })?;
    if seed == 0 {
        return Ok(picked);
    }
    let set = compatible(library, picked);
    if set.len() < 2 {
        return Ok(picked);
    }
    let index = if always_move {
        // Seed 1 is the first neighbour, seed 2 the second, and so on round the set.
        1 + ((seed - 1) % (set.len() as u64 - 1)) as usize
    } else {
        (spread(seed, salt) % set.len() as u64) as usize
    };
    Ok(set[index])
}

/// The kind `design@1` gives a custom property, from its name.
pub fn kind_of(name: &str) -> &'static str {
    let bare = name.trim_start_matches("--");
    if bare.starts_with("font-") {
        "font"
    } else if bare.starts_with("space-") {
        "space"
    } else if bare.starts_with("radius") {
        "radius"
    } else if bare.starts_with("shadow-") && bare != "shadow-color" {
        "shadow"
    } else if bare.starts_with("text-") || bare == "container" {
        "size"
    } else {
        "other"
    }
}

fn token(name: &str, value: &str, kind: &str) -> TokenValue {
    TokenValue { name: format!("--{name}"), value: value.to_owned(), kind: kind.to_owned() }
}

/// A palette's tokens (light or dark).
pub fn palette_tokens(palette: &Loaded, dark: bool) -> Vec<TokenValue> {
    let vars = if dark && !palette.item.css_vars.dark.is_empty() { &palette.item.css_vars.dark } else { &palette.item.css_vars.light };
    vars.iter().map(|(name, value)| token(name, value, "color")).collect()
}

/// A type pair's or a scale's tokens.
pub fn theme_tokens(item: &Loaded) -> Vec<TokenValue> {
    let mut tokens: Vec<TokenValue> = item.item.css_vars.theme.iter().map(|(name, value)| token(name, value, kind_of(name))).collect();
    // A pair's faces, when its theme does not say them: the family first, the system stack after
    // (the board loads nothing from the network, so the fallback draws until the font is installed).
    if let Some(fonts) = &item.item.font {
        for (role, face) in [("heading", &fonts.heading), ("body", &fonts.body), ("mono", &fonts.mono)] {
            let name = format!("font-{role}");
            if let Some(face) = face
                && !item.item.css_vars.theme.contains_key(&name)
            {
                tokens.push(token(&name, &format!("\"{}\", {}", face.family, face.fallback), "font"));
            }
        }
    }
    tokens
}

/// `templates.mix`.
pub fn mix(library: &Library, params: &MixParams) -> Result<MixResult, RpcError> {
    let palette = pick(library, &params.palette, kinds::PALETTE, params.seed, 1, true)?;
    let pair = pick(library, &params.type_pair, kinds::TYPE_PAIR, params.seed, 2, false)?;
    let scale = pick(library, &params.scale, kinds::SCALE, params.seed, 3, false)?;
    let mut tokens = palette_tokens(palette, params.dark);
    tokens.extend(theme_tokens(pair));
    tokens.extend(theme_tokens(scale));
    Ok(MixResult { palette: palette.item.name.clone(), type_pair: pair.item.name.clone(), scale: scale.item.name.clone(), tokens })
}
