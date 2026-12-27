//! `problem.report.run` (#1089): "Save a problem report", the one file a person attaches to a new issue.
//!
//! Request payload `{ "path"?: "<where to save, a .zip>" }`.
//! - Without `path`: nothing is written. The reply is the PREVIEW: every file the zip would hold, and the folder and photo names the logs mention
//!   (so the person decides before saving), with `sent: false`. The same row serves the person's card and an agent.
//! - With `path`: the zip is written there and the reply says what it holds. Refused, with a named reason, when the file already exists (it never
//!   overwrites), when the place is inside a photo folder Storylight looks in (the report never lands among the photos), or when it is not a `.zip`.
//!
//! What is in it: the last [`LOG_DAYS`] days of text logs (at most [`LOG_CAP`] bytes, newest first), and `info.txt` (app and build, catalog version, Windows,
//! graphics card, cores, and the settings with every folder path cut to its last name). No photos, no catalog, no event files.
//! HARD RULE 5: a Sensitive collection's folder, its name and the last name of its path are replaced by [`PRIVATE`] wherever they appear in any text, as plain
//! substrings (a caption someone typed shows in the preview, and the person decides); the preview shows the replaced text. The account's home folder is
//! shown as `%USERPROFILE%`. When the Sensitive set cannot be read, nothing is made: a report that might leak is not a report.
//! Nothing is sent anywhere: the zip is a file the person attaches themselves.

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use storylight_catalog::Catalog;
use storylight_ingest::{pathkey, Settings};

use crate::commands::{Ctx, Run};

pub const ID: &str = "problem.report.run";


/// How many days of text logs go in, newest first.
pub const LOG_DAYS: usize = 3;
/// At most this many bytes of log in all; an oversize file keeps its tail.
pub const LOG_CAP: u64 = 5 * 1024 * 1024;
/// What a Sensitive collection's name or path becomes.
pub const PRIVATE: &str = "<private>";
/// Names shorter than this are not replaced as bare substrings (they would eat ordinary words); their full paths still are.
const MIN_NAME: usize = 3;

// ---------------------------------------------------------------- replacing

/// Text to replace, found case-insensitively (ASCII) anywhere in a line. Longest first, so a path goes before its last name.
#[derive(Default, Clone)]
pub struct Replacer {
    rules: Vec<(String, String)>,
    /// Names too short to be replaced inside other words: replaced only as whole words (no letter or digit either side).
    words: Vec<(String, String)>,
}

impl Replacer {
    pub fn add(&mut self, needle: &str, with: &str) {
        let n = needle.trim();
        if !n.is_empty() && !self.rules.iter().any(|(k, _)| k.eq_ignore_ascii_case(n)) {
            self.rules.push((n.to_string(), with.to_string()));
        }
    }

    /// A Sensitive folder: its path in both slash forms and its last name (when long enough).
    pub fn add_private_path(&mut self, path: &str) {
        let fwd = storylight_ingest::pathkey::slashes(storylight_ingest::pathkey::trim_trailing(&storylight_ingest::pathkey::slashes(path.trim())));
        if fwd.is_empty() {
            return;
        }
        self.add(&fwd, PRIVATE);
        self.add(&storylight_ingest::pathkey::display(&fwd), PRIVATE);
        self.add_private_name(storylight_ingest::pathkey::file_name(&fwd));
    }

    /// A name a person sees (a collection's title, or the last name of its folder).
    pub fn add_private_name(&mut self, name: &str) {
        let n = name.trim();
        if n.chars().count() >= MIN_NAME {
            self.add(n, PRIVATE);
        } else if !n.is_empty() && !self.words.iter().any(|(k, _)| k.eq_ignore_ascii_case(n)) {
            self.words.push((n.to_string(), PRIVATE.to_string()));
        }
    }

    fn sorted(&self) -> Vec<&(String, String)> {
        let mut v: Vec<&(String, String)> = self.rules.iter().collect();
        v.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        v
    }

    /// The text with every rule applied, and how many replacements were made.
    pub fn apply(&self, text: &str) -> (String, usize) {
        let rules = self.sorted();
        if rules.is_empty() && self.words.is_empty() {
            return (text.to_string(), 0);
        }
        // ASCII lowering keeps every byte offset, so a match in `lower` is the same span in `text`.
        let lower = text.to_ascii_lowercase();
        let needles: Vec<String> = rules.iter().map(|r| r.0.to_ascii_lowercase()).collect();
        let words: Vec<String> = self.words.iter().map(|r| r.0.to_ascii_lowercase()).collect();
        let before_ok = |at: usize| text[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after_ok = |at: usize| text[at..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        let mut out = String::with_capacity(text.len());
        let (mut i, mut n) = (0usize, 0usize);
        while i < text.len() {
            if !text.is_char_boundary(i) {
                i += 1;
                continue;
            }
            let hit = needles.iter().position(|nd| lower.as_bytes()[i..].starts_with(nd.as_bytes()));
            let whole = if hit.is_some() { None } else { words.iter().position(|w| lower.as_bytes()[i..].starts_with(w.as_bytes()) && before_ok(i) && after_ok(i + w.len())) };
            if let Some(k) = whole {
                out.push_str(&self.words[k].1);
                i += words[k].len();
                n += 1;
                continue;
            }
            match hit {
                Some(k) => {
                    out.push_str(&rules[k].1);
                    i += needles[k].len();
                    n += 1;
                }
                None => {
                    let ch = text[i..].chars().next().unwrap_or(' ');
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        (out, n)
    }
}

/// The Sensitive set and the home folder, as one [`Replacer`]. Refuses (the reason) when the catalog cannot say which collections are Sensitive.
pub fn replacer_for(cat: &Catalog, settings: &Settings, home: Option<&str>) -> Result<Replacer, String> {
    let mut r = Replacer::default();
    let privacy = cat.collection_privacy_all().map_err(|e| format!("The report was not made: the list of Sensitive collections could not be read ({e})."))?;
    let rows = cat.collections().map_err(|e| format!("The report was not made: the collections could not be read ({e})."))?;
    for (path, name, _, _) in &rows {
        if privacy.get(&pathkey::canon(path)).is_some_and(|p| p.sensitive) {
            r.add_private_path(path);
            r.add_private_name(name);
        }
    }
    for p in sensitive_folders(settings) {
        r.add_private_path(&p);
    }
    if let Some(h) = home {
        r.add(h, "%USERPROFILE%");
        r.add(&storylight_ingest::pathkey::slashes(&h), "%USERPROFILE%");
    }
    Ok(r)
}

/// The Locked collections' folders and names, hidden like the Sensitive ones.
fn hide_locked(cat: &Catalog, r: &mut Replacer) -> Result<(), String> {
    let privacy = cat.collection_privacy_all().map_err(|e| format!("The report was not made: the list of Locked collections could not be read ({e})."))?;
    for (path, name, _, _) in cat.collections().map_err(|e| format!("The report was not made: the collections could not be read ({e})."))? {
        if privacy.get(&pathkey::canon(&path)).is_some_and(|p| p.locked) {
            r.add_private_path(&path);
            r.add_private_name(&name);
        }
    }
    Ok(())
}

/// The Sensitive folders the settings list (the writable folder's and each read-in-place one's).
fn sensitive_folders(s: &Settings) -> Vec<String> {
    let mut v = Vec::new();
    for o in s.list() {
        v.extend(o.sensitive.iter().cloned());
    }
    v
}

// ---------------------------------------------------------------- the pieces

/// One file in the zip.
pub struct Entry {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The recent text logs of `dir`: `storylight-YYYY-MM-DD.log`, newest first, [`LOG_DAYS`] of them, at most `cap` bytes in all (an oversize file keeps its tail,
/// from a line start). Returned as (name, text), unredacted.
pub fn collect_logs(dir: &Path, days: usize, cap: u64) -> Vec<(String, String)> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("storylight-") && n.ends_with(".log"))
        .collect();
    names.sort();
    names.reverse();
    let mut left = cap;
    let mut out = Vec::new();
    for name in names.into_iter().take(days) {
        if left == 0 {
            break;
        }
        let Ok(mut f) = fs::File::open(dir.join(&name)) else { continue };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let take = len.min(left);
        if f.seek(SeekFrom::Start(len - take)).is_err() {
            continue;
        }
        let mut buf = Vec::with_capacity(take as usize);
        if f.take(take).read_to_end(&mut buf).is_err() {
            continue;
        }
        let mut text = String::from_utf8_lossy(&buf).into_owned();
        if take < len {
            // began mid-line: drop the cut line
            if let Some(nl) = text.find('\n') {
                text = text[nl + 1..].to_string();
            }
            text.insert_str(0, "[earlier lines of this day were left out to keep the report small]\n");
        }
        left -= take;
        out.push((name, text));
    }
    out
}

/// A string that is a path of a drive (a letter, a colon, a slash) or a share (`\\host\x`).
fn is_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || s.starts_with("\\\\")
}

fn last_name(p: &str) -> &str {
    p.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("")
}

/// The settings as JSON for `info.txt`: every folder path cut to its last name, the Sensitive lists left out (their count only).
pub fn settings_text(s: &Settings) -> String {
    fn walk(v: &mut Value) {
        match v {
            Value::String(t) if is_path(t) => *t = last_name(t).to_string(),
            Value::Array(a) => a.iter_mut().for_each(walk),
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    if k == "sensitive" {
                        let n = x.as_array().map_or(0, Vec::len);
                        *x = json!(format!("{n} left out"));
                    } else {
                        walk(x);
                    }
                }
            }
            _ => {}
        }
    }
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    walk(&mut v);
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// The facts file. `gpu` is the log's own "GPU adapter" line when the logs have one.
pub fn info_text(app: &str, build: &str, catalog_schema: i64, windows: &str, gpu: Option<&str>, cores: usize, saved: &str, settings: &Settings) -> String {
    format!(
        "Storylight problem report\nsaved: {saved}\napp: {app} (build {build})\ncatalog version: {catalog_schema}\nwindows: {windows}\ngraphics card: {}\nlogical cores: {cores}\n\nsettings (folder paths cut to their last name; the Sensitive folders are left out):\n{}\n",
        gpu.unwrap_or("not named in these logs"),
        settings_text(settings)
    )
}

const README: &str = "This file was made by Storylight's \"Save a problem report\". Nothing was sent anywhere: you attach it to a new issue yourself.\n\
It holds info.txt (versions, your computer, your settings with folder names cut down) and the last few days of the app's log.\n\
It holds no photos and no catalog. Names of Sensitive collections are replaced by <private>. Open the files first if you want to check.\n";

const PHOTO_EXT: &[&str] = &["cr2", "cr3", "nef", "arw", "dng", "raf", "orf", "rw2", "jpg", "jpeg", "png", "tif", "tiff", "heic", "xmp"];

/// The paths a text mentions (drive or share paths). A folder name may hold spaces: a path goes on across a space while a separator follows within the next
/// few words, and ends at a file name with an extension, a quote, a bracket or the end of the line.
pub fn paths_in(text: &str) -> Vec<String> {
    const STOP: &[char] = &['"', '\'', '<', '>', '|', '*', '?', '\n', '\r', '\t', ',', ';', '(', ')', '[', ']', '{', '}'];
    let is_sep = |c: char| c == '\\' || c == '/';
    let mut out = Vec::new();
    for line in text.lines() {
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let mut i = 0;
        while i < chars.len() {
            let start_ok = (i == 0 || !chars[i - 1].1.is_alphanumeric())
                && ((i + 2 < chars.len() && chars[i].1.is_ascii_alphabetic() && chars[i + 1].1 == ':' && is_sep(chars[i + 2].1)) || (i + 1 < chars.len() && chars[i].1 == '\\' && chars[i + 1].1 == '\\'));
            if !start_ok {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < chars.len() && !STOP.contains(&chars[j].1) {
                if chars[j].1 == ' ' {
                    let word_start = chars[..j].iter().rposition(|c| is_sep(c.1) || c.1 == ' ').map_or(0, |k| k + 1);
                    let word: String = chars[word_start..j].iter().map(|c| c.1).collect();
                    let has_ext = word.rsplit_once('.').is_some_and(|(n, e)| !n.is_empty() && (2..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()));
                    let rest: String = chars[j + 1..].iter().map(|c| c.1).collect();
                    let continues = !has_ext && rest.split(' ').take(4).any(|w| w.contains(['\\', '/']));
                    if !continues {
                        break;
                    }
                }
                j += 1;
            }
            let end = chars.get(j).map_or(line.len(), |c| c.0);
            out.push(line[chars[i].0..end].trim_end_matches(['.', ':', ' ']).to_string());
            i = j.max(i + 1);
        }
    }
    out
}

/// The folder and photo names a text mentions, counted: for each path in it, every folder name and the file name. (kind, name, count), most-mentioned first.
pub fn names_in(text: &str) -> Vec<(&'static str, String, usize)> {
    let mut found: std::collections::BTreeMap<(&'static str, String), usize> = std::collections::BTreeMap::new();
    for tok in paths_in(text) {
        let parts: Vec<&str> = tok.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
        for (i, p) in parts.iter().enumerate().skip(1) {
            let is_file = i + 1 == parts.len() && p.rsplit_once('.').is_some_and(|(_, e)| PHOTO_EXT.contains(&e.to_ascii_lowercase().as_str()));
            *found.entry((if is_file { "photo" } else { "folder" }, p.to_string())).or_default() += 1;
        }
    }
    let mut v: Vec<(&'static str, String, usize)> = found.into_iter().map(|((k, n), c)| (k, n, c)).collect();
    v.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)));
    v
}

/// Everything the report holds, already redacted.
pub struct Report {
    pub entries: Vec<Entry>,
    /// How many replacements the Sensitive rules made in all.
    pub redacted: usize,
    pub names: Vec<(&'static str, String, usize)>,
}

pub struct Inputs<'a> {
    pub logs_dir: &'a Path,
    pub settings: &'a Settings,
    pub replacer: &'a Replacer,
    pub app: &'a str,
    pub build: &'a str,
    pub catalog_schema: i64,
    pub windows: &'a str,
    pub cores: usize,
    pub saved: &'a str,
}

/// Read the logs and put the report together (no file written).
pub fn build(i: &Inputs) -> Report {
    let logs = collect_logs(i.logs_dir, LOG_DAYS, LOG_CAP);
    let gpu = logs.iter().find_map(|(_, t)| t.lines().rev().find_map(|l| l.find("GPU adapter:").map(|at| l[at..].to_string())));
    let mut redacted = 0usize;
    let mut entries = Vec::new();
    let mut seen = String::new();
    let info = info_text(i.app, i.build, i.catalog_schema, i.windows, gpu.as_deref(), i.cores, i.saved, i.settings);
    let mut texts = vec![("info.txt".to_string(), info), ("README.txt".to_string(), README.to_string())];
    texts.extend(logs.into_iter().map(|(n, t)| (format!("logs/{n}"), t)));
    for (name, text) in texts {
        let (clean, n) = i.replacer.apply(&text);
        redacted += n;
        if name != "README.txt" {
            seen.push_str(&clean);
            seen.push('\n');
        }
        entries.push(Entry { name, bytes: clean.into_bytes() });
    }
    Report { entries, redacted, names: names_in(&seen) }
}

// ---------------------------------------------------------------- the zip

/// A zip file's bytes: each entry deflated (method 8), names as given, no zip64 (the report is far below 4 GB).
pub fn zip_bytes(entries: &[Entry], dos_time: u16, dos_date: u16) -> Vec<u8> {
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for e in entries {
        let mut crc = flate2::Crc::new();
        crc.update(&e.bytes);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        let _ = enc.write_all(&e.bytes);
        let packed = enc.finish().unwrap_or_default();
        let offset = out.len() as u32;
        let name = e.name.as_bytes();
        let mut head = Vec::new();
        head.extend_from_slice(&20u16.to_le_bytes()); // version needed
        head.extend_from_slice(&0x0800u16.to_le_bytes()); // flags: names are UTF-8
        head.extend_from_slice(&8u16.to_le_bytes()); // deflate
        head.extend_from_slice(&dos_time.to_le_bytes());
        head.extend_from_slice(&dos_date.to_le_bytes());
        head.extend_from_slice(&crc.sum().to_le_bytes());
        head.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        head.extend_from_slice(&(e.bytes.len() as u32).to_le_bytes());
        head.extend_from_slice(&(name.len() as u16).to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&head);
        out.extend_from_slice(name);
        out.extend_from_slice(&packed);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&head);
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let start = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn dos_stamp(t: chrono::DateTime<chrono::Local>) -> (u16, u16) {
    use chrono::{Datelike, Timelike};
    let time = ((t.hour() as u16) << 11) | ((t.minute() as u16) << 5) | (t.second() as u16 / 2);
    let year = (t.year().clamp(1980, 2107) - 1980) as u16;
    let date = (year << 9) | ((t.month() as u16) << 5) | t.day() as u16;
    (time, date)
}

// ---------------------------------------------------------------- the place

/// Why `path` is not somewhere the report may go, or the path to write. Never overwrites; never inside a photo folder Storylight looks in.
pub fn check_target(path: &str, settings: &Settings) -> Result<PathBuf, String> {
    let p = path.trim();
    if p.is_empty() {
        return Err("path is required to save: a file name ending in .zip, in a folder outside your photos.".into());
    }
    if !p.to_ascii_lowercase().ends_with(".zip") {
        return Err("The report is a .zip file: end the name with .zip.".into());
    }
    let target = PathBuf::from(p);
    match target.parent() {
        Some(d) if d.as_os_str().is_empty() || d.is_dir() => {}
        _ => return Err("That folder does not exist: choose a folder that does.".into()),
    }
    if let Some(root) = storylight_catalog::media_resource_of(settings, &pathkey::from_path(&target)) {
        return Err(format!("That place is inside the photo folder {}: choose somewhere outside your photos, so the report never lands among them.", root.name));
    }
    if target.exists() {
        return Err(format!("A file named {} already exists there. The report never replaces a file: choose another name.", last_name(p)));
    }
    Ok(target)
}

/// Write the zip to `target`, which must not exist.
pub fn write_zip(target: &Path, entries: &[Entry]) -> Result<u64, String> {
    let (t, d) = dos_stamp(chrono::Local::now());
    let bytes = zip_bytes(entries, t, d);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(target).map_err(|e| format!("The report was not saved: {e}"))?;
    f.write_all(&bytes).and_then(|_| f.flush()).map_err(|e| {
        drop(f);
        let _ = fs::remove_file(target);
        format!("The report was not saved: {e}")
    })?;
    Ok(bytes.len() as u64)
}

#[cfg(not(test))]
fn windows_version() -> String {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("cmd")
        .args(["/c", "ver"])
        .creation_flags(0x0800_0000) // no console window
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
fn windows_version() -> String {
    "Windows (test)".into()
}

/// The folder of the logs; a test points it at its own folder (the real logs are never read under test).
#[cfg(not(test))]
fn logs_dir() -> PathBuf {
    crate::applog::logs_dir()
}

#[cfg(test)]
pub static TEST_LOGS: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn logs_dir() -> PathBuf {
    TEST_LOGS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| std::env::temp_dir().join("sl-report-no-logs"))
}

fn home() -> Option<String> {
    storylight_ingest::localdata::profile_dir().map(|p| p.to_string_lossy().into_owned()).filter(|h| !h.trim().is_empty())
}

fn preview_json(r: &Report, suggested: &str) -> Value {
    json!({
        "files": r.entries.iter().map(|e| json!({ "name": e.name, "bytes": e.bytes.len() })).collect::<Vec<_>>(),
        "names": r.names.iter().take(200).map(|(k, n, c)| json!({ "kind": k, "name": n, "count": c })).collect::<Vec<_>>(),
        "names_total": r.names.len(),
        "private_replaced": r.redacted,
        "suggested_name": suggested,
        "sent": false,
        "issue_url": crate::repo::issues_new_url().map_or(Value::Null, |u| json!(u)),
    })
}

/// `problem.report.run`: see the module. Off the command lane (it reads the logs); the zip is made on this request's own thread, never the page's.
pub fn save(c: &Ctx) -> Result<Run, String> {
    let settings = c.cat.settings();
    let mut replacer = replacer_for(c.cat, &settings, home().as_deref())?;
    // A Locked collection is shown to Claude by its name and nothing more (#707): a report Claude asks for holds none of its names, open or not.
    if c.msg.payload.get("actor").and_then(Value::as_str) == Some("assistant") {
        hide_locked(c.cat, &mut replacer)?;
    }
    let now = chrono::Local::now();
    let saved = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    let report = build(&Inputs {
        logs_dir: &logs_dir(),
        settings: &settings,
        replacer: &replacer,
        app: env!("CARGO_PKG_VERSION"),
        build: env!("SL_BUILD_HASH"),
        catalog_schema: storylight_catalog::schema::CURRENT_VERSION,
        windows: &windows_version(),
        cores: std::thread::available_parallelism().map_or(0, |n| n.get()),
        saved: &saved,
    });
    let suggested = format!("storylight-problem-report-{}.zip", now.format("%Y-%m-%d-%H%M"));
    let preview = preview_json(&report, &suggested);
    let Some(path) = c.msg.payload.get("path").and_then(Value::as_str) else {
        return Ok(Run::Done(preview));
    };
    let target = check_target(path, &settings)?;
    let bytes = write_zip(&target, &report.entries)?;
    let mut reply = preview;
    reply["saved"] = json!({ "path": target.to_string_lossy(), "bytes": bytes });
    Ok(Run::Done(reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-report-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// An independent, minimal reader of the zip written above: (name, inflated bytes, crc ok), by the central directory.
    fn read_zip(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        let u32at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let eocd = (0..=b.len() - 22).rev().find(|&i| u32at(i) == 0x0605_4b50).expect("end of central directory");
        let (n, mut at) = (u16at(eocd + 10), u32at(eocd + 16) as usize);
        let mut out = Vec::new();
        for _ in 0..n {
            assert_eq!(u32at(at), 0x0201_4b50);
            let (crc, csize, usize_, nlen, xlen, clen, off) = (u32at(at + 16), u32at(at + 20) as usize, u32at(at + 24) as usize, u16at(at + 28), u16at(at + 30), u16at(at + 32), u32at(at + 42) as usize);
            let name = String::from_utf8(b[at + 46..at + 46 + nlen].to_vec()).unwrap();
            assert_eq!(u32at(off), 0x0403_4b50);
            let start = off + 30 + u16at(off + 26) + u16at(off + 28);
            let mut data = Vec::new();
            flate2::read::DeflateDecoder::new(&b[start..start + csize]).read_to_end(&mut data).unwrap();
            assert_eq!(data.len(), usize_);
            let mut c = flate2::Crc::new();
            c.update(&data);
            assert_eq!(c.sum(), crc, "crc of {name}");
            out.push((name, data));
            at += 46 + nlen + xlen + clen;
        }
        out
    }

    fn settings_with(root: &str, hidden: &str) -> Settings {
        let mut s = Settings::default();
        s.folders = Some(vec![storylight_ingest::MediaResource { sensitive: vec![hidden.into()], ..storylight_ingest::MediaResource::at(root) }]);
        s
    }

    #[test]
    fn the_zip_reads_back_entry_by_entry_with_its_crc() {
        let entries = vec![
            Entry { name: "info.txt".into(), bytes: b"hello".to_vec() },
            Entry { name: "logs/storylight-2026-12-17.log".into(), bytes: "line one\nline two\n".repeat(500).into_bytes() },
            Entry { name: "empty.txt".into(), bytes: Vec::new() },
        ];
        let got = read_zip(&zip_bytes(&entries, 0, 0x21));
        assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["info.txt", "logs/storylight-2026-12-17.log", "empty.txt"]);
        for (g, e) in got.iter().zip(&entries) {
            assert_eq!(g.1, e.bytes);
        }
    }

    #[test]
    fn a_log_line_naming_a_sensitive_collection_is_redacted_as_a_substring_anywhere() {
        let mut r = Replacer::default();
        r.add_private_path("M:/media/Hidden Folder");
        let (t, n) = r.apply("scan M:\\media\\hidden folder\\IMG_1.CR3 ok; caption: a day at HIDDEN FOLDER; also m:/media/Hidden Folder2");
        assert!(!t.to_lowercase().contains("hidden folder"), "{t}");
        assert_eq!(n, 3);
        assert!(t.contains("scan <private>\\IMG_1.CR3 ok;"), "{t}");
        let (t2, _) = r.apply("the word Hidden alone and \"ab\" stay");
        assert_eq!(t2, "the word Hidden alone and \"ab\" stay");
    }

    #[test]
    fn a_name_under_three_letters_goes_as_a_whole_word_only() {
        let mut r = Replacer::default();
        r.add_private_path("M:/media/Zq");
        r.add_private_name("Zq");
        let (t, n) = r.apply("a Zq camera, (zq), ZQ: and \"zq\" at M:/media/Zq/x; but Zqx, azq and zq9 stay");
        assert_eq!(t, "a <private> camera, (<private>), <private>: and \"<private>\" at <private>/x; but Zqx, azq and zq9 stay", "{t}");
        assert_eq!(n, 5);
        let mut one = Replacer::default();
        one.add_private_name("é");
        assert_eq!(one.apply("café é cafés").0, "café <private> cafés", "a non-ASCII short name is a whole word too");
    }

    #[test]
    fn the_report_holds_the_files_redacts_the_sensitive_names_and_lists_the_names_it_found() {
        let logs = dir("logs");
        fs::write(logs.join("storylight-2026-12-15.log"), "old day\n").unwrap();
        fs::write(logs.join("storylight-2026-12-16.log"), "GPU adapter: Test GPU (Dx12)\nopened E:\\Photos\\2026\\Beach Trip\\_T1A0001.CR3\n").unwrap();
        fs::write(logs.join("storylight-2026-12-17.log"), "scan M:\\media\\Hidden Folder\\x.CR3 and E:\\Photos\\2026\\Beach Trip\\_T1A0002.CR3 at C:\\Users\\you\\AppData\n").unwrap();
        fs::write(logs.join("storylight-2026-12-14.log"), "too old\n").unwrap();
        fs::write(logs.join("events-2026-12-17.jsonl"), "{\"never\":\"included\"}\n").unwrap();
        let mut rep = Replacer::default();
        rep.add_private_path("M:/media/Hidden Folder");
        rep.add("C:\\Users\\you", "%USERPROFILE%");
        let mut s = settings_with("E:\\Photos", "M:\\media\\Hidden Folder");
        s.export_folder = "D:\\Exports\\Wedding".into();
        let r = build(&Inputs { logs_dir: &logs, settings: &s, replacer: &rep, app: "0.1.0", build: "abc123", catalog_schema: 36, windows: "Windows 11", cores: 8, saved: "2026-12-17T10:00:00" });
        let names: Vec<&str> = r.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["info.txt", "README.txt", "logs/storylight-2026-12-17.log", "logs/storylight-2026-12-16.log", "logs/storylight-2026-12-15.log"], "three days, newest first, no event file");
        let all: String = r.entries.iter().map(|e| String::from_utf8_lossy(&e.bytes).into_owned()).collect();
        assert!(!all.to_lowercase().contains("hidden folder") && !all.contains("Users\\you"), "{all}");
        assert!(all.contains("<private>\\x.CR3") && all.contains("%USERPROFILE%\\AppData"));
        let info = String::from_utf8_lossy(&r.entries[0].bytes).into_owned();
        assert!(info.contains("graphics card: GPU adapter: Test GPU (Dx12)") && info.contains("app: 0.1.0 (build abc123)") && info.contains("catalog version: 36") && info.contains("windows: Windows 11"), "{info}");
        assert!(info.contains("\"export_folder\": \"Wedding\"") && info.contains("\"path\": \"Photos\"") && !info.contains("D:\\") && !info.contains("E:\\"), "settings keep only the last names: {info}");
        let folder = |n: &str| r.names.iter().find(|x| x.0 == "folder" && x.1 == n).map(|x| x.2);
        assert_eq!(folder("Beach Trip"), Some(2), "the preview lists the folder names found, counted");
        assert!(r.names.iter().any(|x| x.0 == "photo" && x.1 == "_T1A0001.CR3"), "{:?}", r.names);
        assert!(r.names.iter().all(|x| !x.1.to_lowercase().contains("hidden")), "the preview shows the redacted text, not the name");
        assert!(r.redacted >= 2);
        let _ = fs::remove_dir_all(&logs);
    }

    #[test]
    fn the_settings_text_drops_sensitive_folders_and_cuts_every_path() {
        let t = settings_text(&settings_with("E:\\Photography", "M:\\media\\Secret Place"));
        assert!(!t.contains("Secret Place") && t.contains("1 left out") && t.contains("\"path\": \"Photography\""), "{t}");
    }

    #[test]
    fn an_oversize_log_keeps_its_tail_and_says_so() {
        let d = dir("cap");
        let body: String = (0..1000).map(|i| format!("line {i:04}\n")).collect();
        fs::write(d.join("storylight-2026-12-17.log"), &body).unwrap();
        let got = collect_logs(&d, 3, 2000);
        assert_eq!(got.len(), 1);
        assert!(got[0].1.starts_with("[earlier lines") && got[0].1.contains("line 0999") && !got[0].1.contains("line 0000"), "{}", &got[0].1[..80]);
        assert!(got[0].1.len() < 2200);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_place_is_refused_when_it_exists_is_not_a_zip_or_is_among_the_photos() {
        let d = dir("place");
        let photos = d.join("Photos");
        fs::create_dir_all(photos.join("2026")).unwrap();
        let s = settings_with(&photos.to_string_lossy(), "M:\\x\\y");
        let zip = |p: &Path| p.to_string_lossy().into_owned();
        assert!(check_target(&zip(&d.join("r.zip")), &s).is_ok());
        assert!(check_target("", &s).unwrap_err().contains("required"));
        assert!(check_target(&zip(&d.join("r.txt")), &s).unwrap_err().contains(".zip"));
        assert!(check_target(&zip(&d.join("nope").join("r.zip")), &s).unwrap_err().contains("does not exist"));
        let among = check_target(&zip(&photos.join("2026").join("r.zip")), &s).unwrap_err();
        assert!(among.contains("inside the photo folder"), "{among}");
        let taken = d.join("taken.zip");
        fs::write(&taken, b"mine").unwrap();
        assert!(check_target(&zip(&taken), &s).unwrap_err().contains("already exists"));
        assert_eq!(fs::read(&taken).unwrap(), b"mine", "never touched");
        let e = vec![Entry { name: "a".into(), bytes: b"x".to_vec() }];
        assert!(write_zip(&taken, &e).is_err(), "create_new refuses a file that appeared since the check");
        assert_eq!(fs::read(&taken).unwrap(), b"mine");
        let ok = d.join("fresh.zip");
        write_zip(&ok, &e).unwrap();
        assert_eq!(read_zip(&fs::read(&ok).unwrap())[0].1, b"x");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_command_previews_without_a_path_saves_with_one_and_names_sensitive_collections_nowhere() {
        use crate::commands::{execute, find};
        use storylight_bus::Message;
        let d = dir("cmd");
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let logs = d.join("logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("storylight-2026-12-17.log"), format!("opened {}/IMG_9.CR3\n", d.join("Tucked Away").to_string_lossy())).unwrap();
        *TEST_LOGS.lock().unwrap() = Some(logs);
        let secret = d.join("Tucked Away");
        let open = d.join("Open Trip");
        fs::create_dir_all(&secret).unwrap();
        fs::create_dir_all(&open).unwrap();
        let key = |p: &Path| p.to_string_lossy().replace('\\', "/");
        cat.collection_add(&key(&secret), "Tucked Away", "import").unwrap();
        cat.collection_add(&key(&open), "Open Trip", "import").unwrap();
        cat.set_collection_privacy(&key(&secret), false, true).unwrap();
        let send = |payload: Value| execute(find(ID).unwrap(), &cat, storylight_bus::bus(), &Message::backend(ID, payload));
        let pre = send(json!({})).unwrap();
        assert_eq!(pre["sent"], false);
        assert!(pre["files"].as_array().unwrap().iter().any(|f| f["name"] == "info.txt"));
        assert!(pre["suggested_name"].as_str().unwrap().ends_with(".zip"));
        assert_eq!(pre["issue_url"], "https://github.com/mustmodify/storylight/issues/new");
        assert!(!pre.to_string().to_lowercase().contains("tucked away"));
        let out = d.join("out.zip");
        let saved = send(json!({ "path": out.to_string_lossy() })).unwrap();
        assert_eq!(saved["saved"]["path"], out.to_string_lossy().as_ref());
        let files = read_zip(&fs::read(&out).unwrap());
        assert!(files.iter().any(|f| f.0 == "info.txt") && files.iter().any(|f| f.0 == "README.txt"));
        assert!(files.iter().all(|f| !String::from_utf8_lossy(&f.1).to_lowercase().contains("tucked away")));
        assert!(send(json!({ "path": out.to_string_lossy() })).unwrap_err().contains("already exists"), "a second save refuses");
        // #1173: a Locked collection's names are in the person's own report, and in none that Claude asks for
        cat.set_collection_lock(&key(&open), Some("a-hash")).unwrap();
        fs::write(d.join("logs").join("storylight-2026-12-17.log"), format!("opened {}/IMG_8.CR3\n", open.to_string_lossy())).unwrap();
        let has = |v: &Value| v.to_string().to_lowercase().contains("open trip");
        assert!(has(&send(json!({})).unwrap()), "the person's own preview");
        assert!(!has(&send(json!({ "actor": "assistant" })).unwrap()), "Claude's");
        let _ = fs::remove_dir_all(&d);
    }
}
