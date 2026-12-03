//! Structural repetition stop for the agent loop (no output caps; loops end here instead).
//!
//! Mechanical rules, not judgements:
//! - the same tool call (normalized name and canonical arguments) returning byte-identical output
//!   for the `repeat_at`-th time (data, shipped as 3) since the last correction is a repetition;
//! - the same failing contract report for the third time is a repetition;
//! - a generation the model plugin stopped as repeating itself (`finish_reason = repeated`) is one.
//! - a repeated command with identical shell text and no intervening edit earns a rerun note.
//!
//! The first repetition of a call earns a corrective replanning message; that same call repeating
//! again after its correction stops the run with an honest status. Another call that repeats later
//! earns its own correction first: one correction for the whole task stopped a long task at its
//! second, unrelated repeat. A repeated read never stops it: reading a file again changes
//! nothing and costs one call, while stopping ends work that may be close to done (seen: a task
//! stopped mid-fix for reading its own file twice). It earns the correction once.

use std::collections::{HashMap, HashSet};

/// The model's read tool (files, folders, URIs).
const READ: &str = "read";
/// The model's command tool.
const RUN: &str = "run";

/// Keep the entire shell expression. A pipe may be quoted, a cd changes the target,
/// and a later pipeline stage can be the part that actually selects the evidence.
pub fn base_command(command: &str) -> String {
    command.trim().to_owned()
}

/// FNV-1a 64: a stable fingerprint (mechanical; equality of bytes, not meaning).
pub fn fingerprint(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}


/// JSON text with every object's keys sorted, so equal values print equally.
pub fn canonical(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let fields: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{}:{}", serde_json::Value::String(key.clone()), canonical(&map[key])))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        serde_json::Value::Array(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Fine,
    /// A call's first repetition since the run started (or since the last user input): replan.
    Replan(String),
    /// The same call repeated again after its own correction: stop.
    Stop(String),
    /// The same read with the same result for the `READ_REPEAT_AT`-th time: told once that the
    /// content is above (a reread is harmless; it never escalates or stops the run).
    Reread(String),
    /// The same command for the `repeat_at`-th time or more with no edit in between: told at each
    /// such run (never escalates or stops the run).
    Rerun(String),
}

/// Identical reads (same target, same content) before the model is told it has them already.
const READ_REPEAT_AT: u32 = 3;

#[derive(Debug)]
pub struct Detector {
    seen: HashMap<(String, u64), u32>,
    /// The calls (their signatures) that earned their correction already: one of them repeating
    /// again stops the run. Per call, so a second, unrelated repeat late in a long task gets its
    /// own correction instead of ending the task.
    corrected: HashSet<String>,
    /// A generation stopped as repeating itself was corrected already.
    text_corrected: bool,
    /// A repeated read was corrected already (it is told once; reads never stop the run).
    read_corrected: bool,
    /// How many identical (call, result) pairs make a repetition (data: `limits.repeat_at`).
    repeat_at: u32,
    /// Executed run signatures since the last edit, including the working directory.
    runs: HashMap<String, u32>,

}

impl Detector {
    pub fn new(repeat_at: u32) -> Self {
        Self { seen: HashMap::new(), corrected: HashSet::new(), text_corrected: false, read_corrected: false, repeat_at: repeat_at.max(2), runs: HashMap::new() }
    }

    /// Canonical signature of a call: arguments with object keys sorted (mechanical).
    /// The call's stated intent (`intent`, `i`) is commentary, not part of what the call does, so
    /// it is left out (mechanical).
    pub fn signature(tool: &str, args: &serde_json::Value) -> String {
        let mut args = args.clone();
        if let Some(map) = args.as_object_mut() {
            map.remove("intent");
            map.remove("i");
        }
        format!("{tool} {}", canonical(&args))
    }

    /// Record one executed tool call and its output: a read counts toward the correction only.
    pub fn observe_call(&mut self, tool: &str, args: &serde_json::Value, output: &str) -> Verdict {
        let signature = Self::signature(tool, args);
        if tool == RUN {
            let exact = self.observe(&signature, output);
            if exact != Verdict::Fine {
                return exact;
            }
            let base = base_command(args.get("command").and_then(serde_json::Value::as_str).unwrap_or(""));
            if base.is_empty() {
                return Verdict::Fine;
            }
            let count = self.runs.entry(signature).or_insert(0);
            *count += 1;
            if *count >= self.repeat_at {
                return Verdict::Rerun(format!("`{base}`"));
            }
            return Verdict::Fine;
        }
        if tool != READ {
            return self.observe(&signature, output);
        }
        let key = (signature.clone(), fingerprint(output));
        let count = self.seen.entry(key).or_insert(0);
        *count += 1;
        if *count < self.repeat_at.max(READ_REPEAT_AT) {
            return Verdict::Fine;
        }
        self.seen.retain(|(seen, _), _| seen != &signature);
        if self.read_corrected {
            return Verdict::Fine;
        }
        self.read_corrected = true;
        Verdict::Reread(format!("`{signature}`"))
    }

    /// Record one executed call and its output.
    pub fn observe(&mut self, signature: &str, output: &str) -> Verdict {
        let key = (signature.to_owned(), fingerprint(output));
        let count = self.seen.entry(key).or_insert(0);
        *count += 1;
        if *count >= self.repeat_at {
            let what = format!("`{signature}`");
            // This call was corrected before and repeats again: stop. Its first time: its
            // correction, and every count starts again.
            if self.corrected.contains(signature) {
                return Verdict::Stop(what);
            }
            self.corrected.insert(signature.to_owned());
            self.seen.clear();
            return Verdict::Replan(what);
        }
        Verdict::Fine
    }

    /// The model plugin stopped a generation for repeating itself: corrected once, then a stop
    /// (its own count, apart from the calls').
    pub fn generation_repeated(&mut self) -> Verdict {
        let what = "the same text".to_owned();
        if self.text_corrected {
            Verdict::Stop(what)
        } else {
            self.text_corrected = true;
            self.seen.clear();
            Verdict::Replan(what)
        }
    }

    /// New input from the user, or a new plan task, resets the detector.
    pub fn reset(&mut self) {
        self.seen.clear();
        self.runs.clear();
        self.corrected.clear();
        self.text_corrected = false;
        self.read_corrected = false;
    }

    /// The workspace changed (an edit, a command that wrote files): the same call returning the
    /// same output after it is a fix that did not work, not a loop; counting starts again. The
    /// corrections already given stand.
    pub fn changed(&mut self) {
        self.seen.clear();
        self.runs.clear();
    }
}
