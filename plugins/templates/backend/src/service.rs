//! The plugin's state and its method dispatch.
//!
//! The library (every installed pack, read from disk) is held as one value that a reload replaces
//! whole (`tokio::sync::watch`): a call reads the library as it was when it started, and no call
//! waits for another.

use crate::frame::Frame;
use crate::graph::Graph;
use crate::library::{self, Library, Loaded};
use crate::{fetch, hct, mix, project, skills, store};
use cc_protocol::contracts::design::{Op, ScreensEditParams};
use cc_protocol::contracts::memory::{CatalogSearchParams, CatalogSearchResult, methods as memory_methods};
use cc_protocol::contracts::skills::SkillParams;
use cc_protocol::contracts::templates::{
    ApplyStyleParams, ApplyStyleResult, CATALOG, FromColorParams, FromColorResult, GetParams, Hit, JobGetParams, ListParams, ListResult, MixParams, Pack,
    PacksListResult, PreviewGetParams, PreviewGetResult, ProjectCreateParams, SearchParams, SearchResult, TokenValue, kinds, methods, topics,
};
use cc_protocol::{BoxFuture, PluginEnv, RpcError, parse_params, to_value};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The methods a command in the model's shells may call (`cx templates ...`): reading the library.
pub const COMMANDS: &[&str] = &[methods::LIST, methods::GET, methods::SEARCH, methods::MIX, methods::PALETTE_FROM_COLOR];

pub const PROVIDES: &[&str] = &[
    methods::LIST,
    methods::GET,
    methods::SEARCH,
    methods::MIX,
    methods::PALETTE_FROM_COLOR,
    methods::APPLY_STYLE,
    methods::PROJECT_CREATE_RUN,
    methods::JOB_GET,
    methods::PREVIEW_GET,
    methods::PACKS_LIST,
    methods::PACK_FETCH_RUN,
    methods::SKILLS,
    methods::SKILL,
];

/// Candidates the catalog search ranks before the short list is cut.
const RANKED: u32 = 30;
/// The job id of the full pack's download.
const PACK_JOB: &str = "pack-full";

pub struct Core {
    pub env: PluginEnv,
    pub frame: Frame,
    pub graph: Graph,
    library: tokio::sync::watch::Sender<Arc<Library>>,
    /// The full pack's download was started in this process (first use).
    fetching: AtomicBool,
    /// The full pack's version the catalog offers, once read and while not installed.
    offered: tokio::sync::watch::Sender<Option<String>>,
}

impl Core {
    pub fn new(env: PluginEnv, frame: Frame) -> Arc<Self> {
        let loaded = library::load(&env);
        for problem in &loaded.problems {
            tracing::warn!("templates: {problem}");
        }
        let (library, _) = tokio::sync::watch::channel(Arc::new(loaded));
        let (offered, _) = tokio::sync::watch::channel(None);
        Arc::new(Self { graph: Graph::new(frame.clone()), env, frame, library, fetching: AtomicBool::new(false), offered })
    }

    /// The library as it is now.
    pub fn library(&self) -> Arc<Library> {
        self.library.borrow().clone()
    }

    /// Read the packs again, record them and index them for search.
    pub async fn reload(self: &Arc<Self>) -> Result<(), RpcError> {
        let env = self.env.clone();
        let loaded = tokio::task::spawn_blocking(move || library::load(&env)).await.map_err(|error| RpcError::internal(format!("reading the packs: {error}")))?;
        self.library.send_replace(Arc::new(loaded));
        self.record().await
    }

    /// The library in the graph and in the memory catalog.
    pub async fn record(&self) -> Result<(), RpcError> {
        let library = self.library();
        let put = store::record(&self.graph, &library).await?;
        tracing::info!("templates: {} items indexed, {} retired", put.put, put.retired);
        self.frame.publish(topics::CHANGED, json!({"packs": library.packs.iter().map(|pack| pack.name.clone()).collect::<Vec<_>>()}));
        Ok(())
    }

    pub fn dispatch(self: &Arc<Self>, method: &str, params: Value) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.clone();
        let method = method.to_owned();
        Box::pin(async move { core.serve(&method, params).await })
    }

    async fn serve(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            methods::LIST => {
                self.first_use();
                let p: ListParams = if params.is_null() { ListParams::default() } else { parse_params(params)? };
                to_value(&self.list(&p))
            }
            methods::GET => {
                let p: GetParams = parse_params(params)?;
                let library = self.library();
                let loaded = library.get(&p.name).ok_or_else(|| missing(&p.name))?;
                to_value(&loaded.whole())
            }
            methods::SEARCH => {
                self.first_use();
                to_value(&self.search(parse_params(params)?).await?)
            }
            methods::MIX => {
                let p: MixParams = parse_params(params)?;
                to_value(&mix::mix(&self.library(), &p)?)
            }
            methods::PALETTE_FROM_COLOR => {
                let p: FromColorParams = parse_params(params)?;
                to_value(&from_color(&p.color)?)
            }
            methods::APPLY_STYLE => to_value(&self.apply_style(parse_params(params)?).await?),
            methods::PROJECT_CREATE_RUN => {
                let p: ProjectCreateParams = parse_params(params)?;
                to_value(&project::create(self.clone(), self.library(), p).await?)
            }
            methods::JOB_GET => {
                let p: JobGetParams = parse_params(params)?;
                to_value(&project::job(self, &p.job_id).await?)
            }
            methods::PREVIEW_GET => {
                let p: PreviewGetParams = parse_params(params)?;
                to_value(&self.preview(&p.name)?)
            }
            methods::PACKS_LIST => to_value(&self.packs()),
            methods::PACK_FETCH_RUN => {
                self.fetch_full().await?;
                to_value(&self.packs())
            }
            methods::SKILLS => to_value(&skills::describe(&self.env)?),
            methods::SKILL => {
                let p: SkillParams = parse_params(params)?;
                to_value(&skills::skill(&self.env, p)?)
            }
            other => Err(RpcError::unknown_method(other)),
        }
    }

    fn list(&self, p: &ListParams) -> ListResult {
        let library = self.library();
        let tags: Vec<String> = p.tags.iter().map(|tag| tag.trim().to_lowercase()).filter(|tag| !tag.is_empty()).collect();
        let items = library
            .items
            .values()
            .filter(|loaded| p.kind.as_deref().is_none_or(|kind| loaded.item.meta.kind == kind))
            .filter(|loaded| {
                let facets = loaded.facets();
                tags.iter().all(|tag| facets.contains(tag))
            })
            .map(Loaded::summary)
            .collect();
        ListResult { items }
    }

    /// `templates.search`: facts first, then the catalog search by meaning, then the words of the
    /// request (items not embedded yet, or no memory plugin), then the rest by name.
    async fn search(&self, p: SearchParams) -> Result<SearchResult, RpcError> {
        if !kinds::ALL.contains(&p.kind.as_str()) {
            return Err(RpcError::invalid_params(format!("`{}` is not a kind. Kinds: {}.", p.kind, kinds::ALL.join(", "))));
        }
        let library = self.library();
        let hosts: Vec<String> = p.facts.hosts.iter().map(|host| host.trim().to_lowercase()).filter(|host| !host.is_empty()).collect();
        let candidates: Vec<&Loaded> = library
            .of_kind(&p.kind)
            .filter(|loaded| match p.facts.dark {
                Some(true) => loaded.item.meta.tags.iter().any(|tag| tag == "dark-first"),
                Some(false) => !loaded.item.meta.tags.iter().any(|tag| tag == "dark-first"),
                None => true,
            })
            .filter(|loaded| {
                p.facts.framework.as_deref().is_none_or(|framework| {
                    let framework = framework.trim();
                    let meta = &loaded.item.meta;
                    // A backend fits the starters it names (all when it names none).
                    if meta.kind == kinds::BACKEND {
                        meta.frameworks.is_empty() || meta.frameworks.iter().any(|known| known.eq_ignore_ascii_case(framework))
                    } else {
                        meta.framework.eq_ignore_ascii_case(framework)
                    }
                })
            })
            .filter(|loaded| {
                let has_hosts = matches!(loaded.item.meta.kind.as_str(), kinds::STARTER | kinds::BACKEND);
                hosts.is_empty() || !has_hosts || loaded.item.meta.hosts.iter().any(|host| hosts.contains(&host.to_lowercase()))
            })
            .collect();
        let limit = p.limit.clamp(1, 50) as usize;
        // The catalog knows each item by its catalog key (`store::catalog_key`), not its name.
        let by_name: HashMap<String, &Loaded> = candidates.iter().map(|loaded| (crate::store::catalog_key(&loaded.item.name), *loaded)).collect();
        let mut hits: Vec<Hit> = Vec::new();
        let mut taken: HashSet<String> = HashSet::new();
        let query = p.query.trim();
        if !query.is_empty() {
            let asked = CatalogSearchParams { catalog: CATALOG.to_owned(), query: query.to_owned(), tags: vec![p.kind.clone()], limit: RANKED };
            match self.graph.call::<_, CatalogSearchResult>(memory_methods::CATALOG_SEARCH, &asked, crate::graph::BRIEF).await {
                Ok(found) => {
                    for hit in found.hits {
                        if let Some(loaded) = by_name.get(hit.key.as_str())
                            && taken.insert(loaded.item.name.clone())
                        {
                            hits.push(Hit { item: loaded.summary(), score: hit.score });
                        }
                    }
                }
                Err(error) => tracing::info!("templates: no search by meaning ({}); the request's words rank instead", error.message),
            }
            // The request's words, for what the search did not rank.
            let words = words_of(query);
            let mut by_words: Vec<(f64, &Loaded)> = candidates
                .iter()
                .filter(|loaded| !taken.contains(&loaded.item.name))
                .map(|loaded| {
                    let theirs = words_of(&loaded.search_text());
                    let shared = words.iter().filter(|word| theirs.contains(*word)).count();
                    (if words.is_empty() { 0.0 } else { shared as f64 / words.len() as f64 }, *loaded)
                })
                .filter(|(score, _)| *score > 0.0)
                .collect();
            by_words.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.item.name.cmp(&b.1.item.name)));
            for (score, loaded) in by_words {
                if taken.insert(loaded.item.name.clone()) {
                    hits.push(Hit { item: loaded.summary(), score: score * 0.5 });
                }
            }
        }
        for loaded in &candidates {
            if hits.len() >= limit {
                break;
            }
            if taken.insert(loaded.item.name.clone()) {
                hits.push(Hit { item: loaded.summary(), score: 0.0 });
            }
        }
        hits.truncate(limit);
        Ok(SearchResult { hits })
    }

    /// `templates.apply_style`: the mix's tokens as `set_var` on every screen of the mockup.
    async fn apply_style(&self, p: ApplyStyleParams) -> Result<ApplyStyleResult, RpcError> {
        let library = self.library();
        let all_named = [&p.palette, &p.type_pair, &p.scale].iter().all(|name| !name.trim().is_empty()) && hct::parse_hex(&p.palette).is_none();
        let (tokens, origins) = if all_named {
            let mixed = mix::mix(&library, &MixParams { palette: p.palette.clone(), type_pair: p.type_pair.clone(), scale: p.scale.clone(), seed: p.seed, dark: p.dark })?;
            (mixed.tokens, vec![mixed.palette, mixed.type_pair, mixed.scale])
        } else {
            // Only the parts named change; the others stay as they are on the screens.
            let mut tokens: Vec<TokenValue> = Vec::new();
            let mut origins = Vec::new();
            if hct::parse_hex(&p.palette).is_some() {
                let palette = from_color(&p.palette)?;
                tokens.extend(if p.dark { palette.dark } else { palette.light });
            } else if !p.palette.trim().is_empty() {
                let loaded = named(&library, &p.palette, kinds::PALETTE)?;
                tokens.extend(mix::palette_tokens(loaded, p.dark));
                origins.push(loaded.item.name.clone());
            }
            for (name, kind) in [(&p.type_pair, kinds::TYPE_PAIR), (&p.scale, kinds::SCALE)] {
                if !name.trim().is_empty() {
                    let loaded = named(&library, name, kind)?;
                    tokens.extend(mix::theme_tokens(loaded));
                    origins.push(loaded.item.name.clone());
                }
            }
            (tokens, origins)
        };
        if tokens.is_empty() {
            return Err(RpcError::invalid_params("name a palette, a type pair or a scale (or a colour as #rrggbb) to apply"));
        }
        let got = self.frame.call("design.mockup.get", json!({"mockup_id": p.mockup_id})).await.map_err(|error| {
            RpcError::new(&error.code, format!("the mockup could not be read: {}. Open the Design view and try again.", error.message))
        })?;
        let project_id = got.pointer("/mockup/project_id").and_then(Value::as_str).unwrap_or("").to_owned();
        let screens: Vec<String> = got.get("screens").and_then(Value::as_array).into_iter().flatten().filter_map(|screen| screen.get("id").and_then(Value::as_str)).map(str::to_owned).collect();
        if screens.is_empty() {
            return Err(RpcError::invalid_params("the mockup has no screens yet. Draw one first, then pick a style."));
        }
        let ops: Vec<Op> = tokens.iter().map(|token| Op::SetVar { name: token.name.clone(), value: token.value.clone() }).collect();
        let note = format!("Style: {}", origins.iter().chain(std::iter::once(&p.palette).filter(|palette| palette.starts_with('#'))).cloned().collect::<Vec<_>>().join(", "));
        // Every screen in one version, so one undo takes the whole style back.
        let edit = ScreensEditParams { mockup_id: p.mockup_id.clone(), ops, by: "user".to_owned(), note: Some(note) };
        let answer = self.frame.call("design.screens.edit", to_value(&edit)?).await?;
        let version = answer.pointer("/version/n").and_then(Value::as_u64).unwrap_or(0) as u32;
        let changed: Vec<String> = answer.get("screens").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        let screens = if changed.is_empty() { screens } else { changed };
        if !project_id.is_empty()
            && let Err(error) = store::style_from(&self.graph, &project_id, &origins).await
        {
            tracing::warn!("templates: the style's origin was not recorded: {}", error.message);
        }
        Ok(ApplyStyleResult { screens, version, tokens })
    }

    fn preview(&self, name: &str) -> Result<PreviewGetResult, RpcError> {
        let library = self.library();
        let loaded = library.get(name).ok_or_else(|| missing(name))?;
        let picture = &loaded.item.meta.preview;
        let Some(path) = (!picture.is_empty()).then(|| library::safe_join(&loaded.dir, picture)).flatten() else { return Ok(PreviewGetResult::default()) };
        let Ok(bytes) = std::fs::read(&path) else { return Ok(PreviewGetResult::default()) };
        let mime = match path.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "svg" => "image/svg+xml",
            _ => return Ok(PreviewGetResult::default()),
        };
        Ok(PreviewGetResult { data_url: format!("data:{mime};base64,{}", base64(&bytes)) })
    }

    fn packs(&self) -> PacksListResult {
        let library = self.library();
        let packs = library
            .packs
            .iter()
            .map(|pack| Pack { name: pack.name.clone(), version: pack.version.clone(), title: pack.title.clone(), items: pack.items, origin: pack.origin.clone() })
            .collect();
        PacksListResult { packs, available: self.offered.borrow().clone() }
    }

    /// The first list or search of this process: the full pack is fetched in the background when
    /// the catalog offers a version that is not installed. Offline, nothing happens until the next
    /// start.
    fn first_use(self: &Arc<Self>) {
        if self.fetching.swap(true, Ordering::SeqCst) {
            return;
        }
        let core = self.clone();
        tokio::spawn(async move {
            if let Err(error) = core.fetch_full().await {
                tracing::info!("templates: the full library was not fetched ({})", error.message);
            }
        });
    }

    /// Download and install the full pack the catalog names, when it is not installed yet.
    async fn fetch_full(self: &Arc<Self>) -> Result<(), RpcError> {
        let offered = fetch::offered().await.map_err(|why| RpcError::new(cc_protocol::codes::UNAVAILABLE, format!("{why}. The core library works offline; try again when online.")))?;
        let Some((version, asset)) = offered else { return Ok(()) };
        if fetch::installed(&self.env, &version) {
            self.offered.send_replace(None);
            return Ok(());
        }
        self.offered.send_replace(Some(version.clone()));
        let frame = self.frame.clone();
        let lines = move |line: String| frame.publish(topics::PROGRESS, json!({"job_id": PACK_JOB, "line": line, "state": "running"}));
        match fetch::fetch(&self.env, &version, &asset, lines).await {
            Ok(_) => {
                self.offered.send_replace(None);
                self.frame.publish(topics::PROGRESS, json!({"job_id": PACK_JOB, "line": "Ready", "state": "done"}));
                self.reload().await
            }
            Err(why) => {
                self.frame.publish(topics::PROGRESS, json!({"job_id": PACK_JOB, "line": why, "state": "failed"}));
                Err(RpcError::internal(why))
            }
        }
    }
}

/// An item of one kind by name.
fn named<'a>(library: &'a Library, name: &str, kind: &str) -> Result<&'a Loaded, RpcError> {
    library.get(name).filter(|loaded| loaded.item.meta.kind == kind).ok_or_else(|| missing(name))
}

fn missing(name: &str) -> RpcError {
    RpcError::not_found(format!("no template named `{name}`. The names are in templates.list or templates.search."))
}

/// `templates.palette.from_color`.
pub fn from_color(color: &str) -> Result<FromColorResult, RpcError> {
    let rgb = hct::parse_hex(color).ok_or_else(|| RpcError::invalid_params(format!("`{color}` is not a colour. Give it as #rrggbb.")))?;
    let (light, dark) = hct::palette_from(rgb);
    Ok(FromColorResult { light, dark })
}

/// Lowercase words of three letters or more.
fn words_of(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| word.chars().count() >= 3).map(str::to_lowercase).collect()
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Tokens by name, for the probe.
pub fn token<'a>(tokens: &'a [TokenValue], name: &str) -> Option<&'a str> {
    tokens.iter().find(|token| token.name == name).map(|token| token.value.as_str())
}
