//! The gateway's own records: the sites put here and the guest links' hashes, with the computer
//! that owns each. The gateway is a server program outside the app, so the app's rule (the graph
//! is the only record) does not reach it: its records live in a small journal of its own,
//! `<data_dir>/records.jsonl` (one change per line, replayed at start and written whole again
//! then), and the sites' files in `<data_dir>/blobs/<sha256>` (bytes, by content: a file two sites
//! or two versions share is kept once). README says this plainly for the owner to accept.

use cc_protocol::contracts::mesh::SiteAccess;
use cc_protocol::contracts::now_ms;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SiteFile {
    pub hash: String,
    pub bytes: u64,
    pub content_type: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Site {
    pub site: String,
    /// The computer (mesh key) that put it.
    pub owner: String,
    /// `static` | `forward`.
    pub mode: String,
    #[serde(default)]
    pub files: BTreeMap<String, SiteFile>,
    #[serde(default)]
    pub access: SiteAccess,
    pub updated_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Guest {
    /// SHA-256 of the link's token.
    pub key: String,
    pub owner: String,
    pub until_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Change {
    SitePut { site: Site },
    SiteDelete { site: String },
    GuestPut { guest: Guest },
    GuestDelete { key: String },
}

#[derive(Default)]
struct State {
    sites: HashMap<String, Site>,
    guests: HashMap<String, Guest>,
}

pub struct Store {
    journal: PathBuf,
    blobs: PathBuf,
    state: Mutex<State>,
    /// Files each computer sent here (hash -> bytes), counted against its quota while no site
    /// uses them; forgotten once a site uses them or the sweep removed them.
    sent: Mutex<HashMap<String, HashMap<String, u64>>>,
}

fn apply(state: &mut State, change: Change) {
    match change {
        Change::SitePut { site } => {
            state.sites.insert(site.site.clone(), site);
        }
        Change::SiteDelete { site } => {
            state.sites.remove(&site);
        }
        Change::GuestPut { guest } => {
            state.guests.insert(guest.key.clone(), guest);
        }
        Change::GuestDelete { key } => {
            state.guests.remove(&key);
        }
    }
}

impl Store {
    /// Replay the journal, write it whole again (ended links left out), and remove files no site
    /// uses.
    pub fn open(data_dir: &Path, blobs: &Path) -> Result<Store, String> {
        std::fs::create_dir_all(blobs).map_err(|e| format!("cannot create {}: {e}", blobs.display()))?;
        let journal = data_dir.join("records.jsonl");
        let mut state = State::default();
        if let Ok(text) = std::fs::read_to_string(&journal) {
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                match serde_json::from_str::<Change>(line) {
                    Ok(change) => apply(&mut state, change),
                    Err(error) => tracing::warn!(%error, "a journal line could not be read; skipped"),
                }
            }
        }
        let now = now_ms();
        state.guests.retain(|_, guest| guest.until_ms > now);
        let store = Store { journal, blobs: blobs.to_path_buf(), state: Mutex::new(state), sent: Mutex::new(HashMap::new()) };
        store.compact()?;
        store.sweep_blobs();
        Ok(store)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn compact(&self) -> Result<(), String> {
        let lines: Vec<String> = {
            let state = self.lock();
            let sites = state.sites.values().map(|site| Change::SitePut { site: site.clone() });
            let guests = state.guests.values().map(|guest| Change::GuestPut { guest: guest.clone() });
            sites.chain(guests).filter_map(|change| serde_json::to_string(&change).ok()).collect()
        };
        let temporary = self.journal.with_extension("jsonl.new");
        let _ = std::fs::remove_file(&temporary);
        write_private(&temporary, (lines.join("\n") + "\n").as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, &self.journal).map_err(|e| e.to_string())
    }

    fn record(&self, change: Change) {
        // One write per change, so two changes at once never interleave within a line; and the
        // line is appended while the state is still held, so the journal's order is the order
        // the changes were applied in (a replay keeps the newer of two changes to one site).
        let line = serde_json::to_string(&change).unwrap_or_default() + "\n";
        let mut state = self.lock();
        apply(&mut state, change);
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options.open(&self.journal).and_then(|mut file| {
            file.write_all(line.as_bytes())?;
            file.sync_data()
        });
        drop(state);
        if let Err(error) = written {
            tracing::error!(%error, "a change was not written to the journal");
        }
    }

    fn sent(&self) -> std::sync::MutexGuard<'_, HashMap<String, HashMap<String, u64>>> {
        self.sent.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A file a computer sent, counted against it until a site uses it.
    pub fn note_sent(&self, owner: &str, hash: &str, bytes: u64) {
        self.sent().entry(owner.to_owned()).or_default().insert(hash.to_owned(), bytes);
    }

    /// The bytes of the files a computer sent that no site uses (yet); the ones a site uses or
    /// the sweep removed are forgotten here.
    pub fn unreferenced_of(&self, owner: &str) -> u64 {
        let used: HashSet<String> = self.lock().sites.values().flat_map(|site| site.files.values().map(|file| file.hash.clone())).collect();
        let mut sent = self.sent();
        let Some(files) = sent.get_mut(owner) else { return 0 };
        files.retain(|hash, _| !used.contains(hash) && self.blob_path(hash).is_file());
        let total = files.values().sum();
        if files.is_empty() {
            sent.remove(owner);
        }
        total
    }

    /// Files no site uses any more go. A file of the last hour stays: it may be arriving
    /// (`<hash>.part`) or be sent for a site not put yet.
    pub fn sweep_blobs(&self) {
        let used: HashSet<String> = self.lock().sites.values().flat_map(|site| site.files.values().map(|file| file.hash.clone())).collect();
        let Ok(entries) = std::fs::read_dir(&self.blobs) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let recent = entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age.as_secs() < 3600));
            if !used.contains(&name) && !recent {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub fn blob_path(&self, hash: &str) -> PathBuf {
        self.blobs.join(hash)
    }

    pub fn has_blob(&self, hash: &str) -> bool {
        valid_hash(hash) && self.blob_path(hash).is_file()
    }

    pub fn site(&self, name: &str) -> Option<Site> {
        self.lock().sites.get(name).cloned()
    }

    pub fn sites_of(&self, owner: &str) -> Vec<Site> {
        self.lock().sites.values().filter(|site| site.owner == owner).cloned().collect()
    }

    /// The bytes a computer's sites hold here.
    pub fn bytes_of(&self, owner: &str) -> u64 {
        let state = self.lock();
        let mut seen = HashSet::new();
        state.sites.values().filter(|site| site.owner == owner).flat_map(|site| site.files.values()).filter(|file| seen.insert(file.hash.clone())).map(|file| file.bytes).sum()
    }

    pub fn put_site(&self, site: Site) {
        self.record(Change::SitePut { site });
    }

    pub fn delete_site(&self, name: &str) {
        self.record(Change::SiteDelete { site: name.to_owned() });
        self.sweep_blobs();
    }

    pub fn guest(&self, key: &str) -> Option<Guest> {
        let now = now_ms();
        self.lock().guests.get(key).filter(|guest| guest.until_ms > now).cloned()
    }

    pub fn put_guest(&self, guest: Guest) {
        self.record(Change::GuestPut { guest });
    }

    pub fn delete_guest(&self, key: &str) {
        self.record(Change::GuestDelete { key: key.to_owned() });
    }
}

/// A file only the gateway's user reads (its key, its secret, its records): created 0600.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

pub fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}
