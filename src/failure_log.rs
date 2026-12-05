//! Channel 3 of docs/LOGGING.md: the failure log.
//!
//! A switch that fails leaves two files behind, and a switch that works leaves
//! none:
//!
//! ```text
//! <state>/logs/<shell-id>/<YYYYMMDDTHHMMSSZ>.log    the trace, as text
//! <state>/logs/<shell-id>/<YYYYMMDDTHHMMSSZ>.toml   who, when, which stage, why
//! ```
//!
//! Both are mode `0600` in a `0700` directory, because what a failed tool prints
//! can name config paths, and a config sometimes holds a token. The last
//! [`KEEP`] failures per shell are kept; older ones are removed together with
//! their `.toml`. That rotation is allowed to be automatic because a log can be
//! produced again, unlike a configuration backup (see docs/SAFETY.md).
//!
//! Everything that goes into a file passes through [`clean`] first. It is the one
//! place that enforces "what must never be logged": the home directory is
//! shortened to `~`, the value after a secret-looking name is masked, control
//! characters are dropped, and a line is cut at [`MAX_LINE_CHARS`]. The trace is
//! capped as well, keeping the beginning and the end, because the end is where a
//! failed tool says why.
//!
//! The operation id ties the three channels together: it is the first line the
//! panel shows, it is in the `switch begin` / `switch end` lines of the
//! application log, and it names the operation inside the failure log.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::clock;

/// How many failures to keep per shell.
pub const KEEP: usize = 10;

/// Longest single line written, in characters.
pub const MAX_LINE_CHARS: usize = 500;

/// Longest trace written, in lines. Past this the middle is dropped.
pub const MAX_LINES: usize = 500;

/// How much of [`MAX_LINES`] is taken from the start; the rest is the end.
const HEAD_LINES: usize = 50;

const FILE_MODE: u32 = 0o600;
const DIR_MODE: u32 = 0o700;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const REDACTED: &str = "<redacted>";

/// The `.toml` next to every failure log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    pub operation_id: String,
    pub shell: String,
    pub compositor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub started_at: String,
    pub finished_at: String,
    pub result: String,
    /// `backup`, `install`, or one of the step names `apply` reports: `plan`,
    /// `stage`, `stop`, `swap`, `theme`, `start`, `verify`.
    pub stage: String,
    pub error: String,
    pub version: String,
}

/// One switch, from the first step to the last, as far as the failure log cares.
pub struct Operation {
    id: String,
    shell: String,
    compositor: String,
    from: Option<String>,
    started_at: String,
    home: PathBuf,
    trace: Vec<(String, String)>,
}

impl Operation {
    /// Start recording a switch to `shell` on `compositor`.
    ///
    /// `home` is only used to shorten paths in what gets written.
    pub fn begin(compositor: &str, from: Option<&str>, shell: &str, home: &Path) -> Self {
        Operation {
            id: new_operation_id(),
            shell: shell.to_string(),
            compositor: compositor.to_string(),
            from: from.map(str::to_string),
            started_at: clock::rfc3339(),
            home: home.to_path_buf(),
            trace: Vec::new(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The shell this switch is to.
    pub fn shell(&self) -> &str {
        &self.shell
    }

    /// The compositor it runs under.
    pub fn compositor(&self) -> &str {
        &self.compositor
    }

    /// Remember one step. Cleaned now, so nothing raw is ever held for later.
    pub fn note(&mut self, line: &str) {
        self.trace
            .push((clock::time_of_day(), clean(line, &self.home)));
    }

    /// Write the failure log and its `.toml`, then rotate. Returns the `.log`.
    ///
    /// Only call this for a failure the user has to be able to act on. A success
    /// writes nothing, and neither does a refusal: see the table in
    /// docs/LOGGING.md.
    pub fn record(&self, logs_root: &Path, stage: &str, error: &str) -> io::Result<PathBuf> {
        let dir = logs_root.join(safe_component(&self.shell));
        DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(&dir)?;

        let finished_at = clock::rfc3339();
        let finished_clock = clock::time_of_day();
        let error = clean(error, &self.home);
        let (stem, mut file) = create_unique(&dir, &clock::compact())?;

        let mut text = String::new();
        text.push_str(&format!("=== rakuos-shell-picker {VERSION} ===\n"));
        text.push_str(&format!("operation : {}\n", self.id));
        text.push_str(&format!("shell     : {}\n", self.shell));
        text.push_str(&format!("compositor: {}\n", self.compositor));
        text.push_str(&format!(
            "from      : {}\n",
            self.from.as_deref().unwrap_or("none")
        ));
        text.push_str(&format!("started   : {}\n", self.started_at));
        text.push_str(&format!("finished  : {finished_at}\n\n"));
        text.push_str(&self.render_trace());
        text.push_str(&format!(
            "[{finished_clock}] result     failed at stage={stage}\n"
        ));
        text.push_str(&format!("error: {error}\n"));
        file.write_all(text.as_bytes())?;
        file.flush()?;

        let metadata = Metadata {
            operation_id: self.id.clone(),
            shell: self.shell.clone(),
            compositor: self.compositor.clone(),
            from: self.from.clone(),
            started_at: self.started_at.clone(),
            finished_at,
            result: "failed".to_string(),
            stage: stage.to_string(),
            error,
            version: VERSION.to_string(),
        };
        let raw = toml::to_string_pretty(&metadata).map_err(io::Error::other)?;
        let mut meta_file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(FILE_MODE)
            .open(dir.join(format!("{stem}.toml")))?;
        meta_file.write_all(raw.as_bytes())?;
        meta_file.flush()?;

        // A rotation that fails must not hide the log that was just written.
        let _ = rotate(&dir, KEEP);
        Ok(dir.join(format!("{stem}.log")))
    }

    /// The trace as text, with the middle dropped when it is huge. An installer
    /// can print thousands of lines; the first few say what was attempted and the
    /// last ones say why it failed.
    fn render_trace(&self) -> String {
        let total = self.trace.len();
        let empty: &[(String, String)] = &[];
        let (head, tail) = if total <= MAX_LINES {
            (&self.trace[..], empty)
        } else {
            (
                &self.trace[..HEAD_LINES],
                &self.trace[total - (MAX_LINES - HEAD_LINES)..],
            )
        };
        let mut out = String::new();
        for (time, line) in head {
            out.push_str(&format!("[{time}] {line}\n"));
        }
        if total > MAX_LINES {
            out.push_str(&format!(
                "          … {} lines omitted …\n",
                total - MAX_LINES
            ));
        }
        for (time, line) in tail {
            out.push_str(&format!("[{time}] {line}\n"));
        }
        out
    }
}

/// Eight hex digits, different on every call.
///
/// Not a security token, only a label that two log files and a panel can share.
/// `RandomState` supplies per-process randomness without another dependency.
pub fn new_operation_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.write_u128(nanos);
    format!("{:08x}", hasher.finish() as u32)
}

/// `path` as it should be shown to the user: under `home` it reads `~/...`.
pub fn display_path(path: &Path, home: &Path) -> String {
    if home.as_os_str().is_empty() {
        return path.display().to_string();
    }
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Keep the newest `keep` failure logs in `dir`, remove the rest with their
/// `.toml`. Returns how many logs were removed.
///
/// Only files named exactly like a failure log are considered, so a stray file
/// somebody put in the directory is never touched.
pub fn rotate(dir: &Path, keep: usize) -> io::Result<usize> {
    let mut stems: Vec<String> = fs::read_dir(dir)?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".log")
                .filter(|stem| is_failure_stem(stem))
                .map(str::to_string)
        })
        .collect();
    stems.sort();

    let excess = stems.len().saturating_sub(keep);
    let mut removed = 0;
    for stem in stems.into_iter().take(excess) {
        if fs::remove_file(dir.join(format!("{stem}.log"))).is_ok() {
            removed += 1;
        }
        let _ = fs::remove_file(dir.join(format!("{stem}.toml")));
    }
    Ok(removed)
}

/// `20261002T183102Z`, optionally followed by `_02`, `_03`... when several
/// failures land inside one second.
fn is_failure_stem(stem: &str) -> bool {
    let b = stem.as_bytes();
    if b.len() < 16 {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| b[range].iter().all(|c| c.is_ascii_digit());
    if !(digits(0..8) && b[8] == b'T' && digits(9..15) && b[15] == b'Z') {
        return false;
    }
    let rest = &b[16..];
    rest.is_empty() || (rest.len() > 1 && rest[0] == b'_' && digits_only(&rest[1..]))
}

fn digits_only(bytes: &[u8]) -> bool {
    bytes.iter().all(|c| c.is_ascii_digit())
}

/// Open `<base>.log` for writing, or `<base>_02.log` and so on if it is taken.
///
/// The suffix is zero-padded because rotation sorts by name, and `_10` must not
/// sort before `_2`. It also only ever goes up: if rotation has already removed
/// `<base>.log` because a burst of failures filled the directory, the next one
/// must not take that name back, since it would then sort as the *oldest* and be
/// the first thing the next rotation removes.
fn create_unique(dir: &Path, base: &str) -> io::Result<(String, File)> {
    for index in (highest_taken(dir, base) + 1)..=99 {
        let stem = if index == 1 {
            base.to_string()
        } else {
            format!("{base}_{index:02}")
        };
        // `create_new` is what stops a second failure in the same second from
        // overwriting the first, even if two pickers race.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(FILE_MODE)
            .open(dir.join(format!("{stem}.log")))
        {
            Ok(file) => return Ok((stem, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many failure logs in one second",
    ))
}

/// The highest index already used for `base`: `<base>.log` counts as 1 and
/// `<base>_NN.log` as NN. Zero when nothing is there yet.
fn highest_taken(dir: &Path, base: &str) -> u32 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".log")?.to_string();
            if stem == base {
                return Some(1);
            }
            stem.strip_prefix(base)?
                .strip_prefix('_')?
                .parse::<u32>()
                .ok()
        })
        .max()
        .unwrap_or(0)
}

/// A shell id as one path component. Registry ids are plain words already; this
/// is only here so a bad one could never name a path outside the logs root.
fn safe_component(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

/// Everything a line goes through before it may be written to disk.
///
/// Order matters: secrets are masked before the line is cut, so a value that
/// starts inside the limit cannot survive as a fragment.
pub fn clean(line: &str, home: &Path) -> String {
    let printable: String = line
        .chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect();
    truncate(&redact(&printable, home))
}

/// Shorten the home directory and mask secret values. See [`clean`].
pub fn redact(line: &str, home: &Path) -> String {
    let mut text = line.to_string();
    if let Some(h) = home.to_str() {
        if h.len() > 1 {
            text = text.replace(h, "~");
        }
    }
    mask_secrets(&text)
}

/// Names whose value must not be logged, and whether the rest of the line goes
/// with it. Matched case-insensitively, anywhere in a word, so `API_TOKEN` and
/// `passwords` are caught along with `token`. Over-masking is the safe side.
const SECRET_KEYS: &[(&str, bool)] = &[
    ("authorization", true),
    ("bearer", false),
    ("api_key", false),
    ("api-key", false),
    ("apikey", false),
    ("private_key", false),
    ("password", false),
    ("passwd", false),
    ("credential", false),
    ("secret", false),
    ("token", false),
];

fn mask_secrets(line: &str) -> String {
    // ASCII lowercasing keeps every byte offset the same, so positions found in
    // `lower` are valid in `line`.
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;

    while i < line.len() {
        let next = SECRET_KEYS
            .iter()
            .filter_map(|&(key, rest)| lower[i..].find(key).map(|p| (i + p, key, rest)))
            .min_by_key(|&(pos, _, _)| pos);
        let Some((pos, key, rest_of_line)) = next else {
            out.push_str(&line[i..]);
            break;
        };

        // The rest of the word the key sits in, then a closing quote if it is a
        // JSON key: `"api_key": ...`.
        let mut j = pos + key.len();
        while j < bytes.len()
            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
        {
            j += 1;
        }
        if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
            j += 1;
        }
        let ident_end = j;
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
            j += 1;
        }

        let separated = j < bytes.len() && (bytes[j] == b'=' || bytes[j] == b':');
        // `Bearer abc123` has no separator; the value just follows.
        let spaced = key == "bearer" && j > ident_end;
        if !(separated || spaced) {
            // Just a word ("the token expired"): keep it and move on.
            out.push_str(&line[i..ident_end]);
            i = ident_end;
            continue;
        }

        if separated {
            j += 1;
        }
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
            j += 1;
        }
        if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
            j += 1;
        }
        let value_start = j;
        let value_end = if rest_of_line {
            line.len()
        } else {
            let mut e = j;
            while e < bytes.len() && !is_value_end(bytes[e]) {
                e += 1;
            }
            e
        };

        out.push_str(&line[i..value_start]);
        if value_end > value_start {
            out.push_str(REDACTED);
        }
        i = value_end;
    }
    out
}

fn is_value_end(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'"' | b'\'' | b',' | b';' | b'&' | b'}' | b')'
    )
}

fn truncate(line: &str) -> String {
    let count = line.chars().count();
    if count <= MAX_LINE_CHARS {
        return line.to_string();
    }
    let kept: String = line.chars().take(MAX_LINE_CHARS).collect();
    format!(
        "{kept}… [{} more characters omitted]",
        count - MAX_LINE_CHARS
    )
}

#[cfg(test)]
#[path = "tests/failure_log.rs"]
mod tests;
