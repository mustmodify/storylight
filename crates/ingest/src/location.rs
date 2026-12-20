//! Where bytes are: a **store**, a **path** inside it, a **name**, and a **type** (#1070, docs/design/files-and-folders.md).
//!
//! `Folder` is a store plus a path. `File` is a folder plus a name, plus a type. They are two types so a function that
//! needs a file cannot be handed a folder. (Ours is `File`; the standard library's open handle is always written
//! `std::fs::File` in full.)
//!
//! * **Made once, from anything** ([`Folder::parse`], [`File::parse`]): a path typed or pasted by a person (either
//!   separator, any case, trailing separators, a drive root, a UNC share, a `\\?\` long path), a catalog key, a
//!   `file://` URL or a web address. After that, no code touches the string.
//! * **Shown the platform's way, always** (`Display`): `E:\Pictures\2026\IMG_0001.CR3` for a Windows store,
//!   `/home/name/Photos/IMG_0001.CR3` for a Unix one, the address as written for a remote one. A mixed path cannot be
//!   made. `\\?\` never reaches a person.
//! * **The catalog key is unchanged** ([`File::key`], [`Folder::key`]): forward slashes, ASCII lower case where the store
//!   ignores case, no trailing separator; byte-identical to [`crate::pathkey::canon`] on every drive or share path, which
//!   the oracle test below proves over a generated corpus. No schema migration, no sidecar change.
//! * **Case follows the store**, not the computer the code runs on: folded on a drive or a share (Windows), kept on a
//!   Unix root and on a remote store. The grammar is a value ([`Style`]), never a `cfg!`, so the Linux rules are tested
//!   on Windows too.
//!
//! Real disk I/O stays on `std::path`: [`Folder::local_path`] and [`File::local_path`] give the `PathBuf`, and refuse a
//! remote store (or a Windows store on a Unix computer, and the other way round) in plain words.
//!
//! A1 changes no call site: [`crate::pathkey`] calls this for a drive or share path and keeps its text rules for
//! everything else (a relative fragment, a grouping key, a Unix-looking string), so nothing that works today moves.

use std::fmt;

/// How a store spells its paths. A value, so every platform's rules are testable on every platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `E:\Photos\a.cr3`, `\\server\share\a.cr3`: either separator in, `\` out; case ignored by the file system.
    Windows,
    /// `/home/name/a.cr3`: `/` only; case matters.
    Unix,
    /// `https://host/a/b.jpg`: `/`, as written; case matters.
    Url,
}

/// Which disk or service the bytes are on.
#[derive(Clone, Debug)]
pub enum Store {
    /// A drive of this computer or of Windows (`E:`), the letter as it was typed.
    Drive(char),
    /// A network share (`\\server\share`), both parts as typed.
    Share { host: String, share: String },
    /// The root of a Unix file system.
    Root,
    /// A web or cloud store: the scheme (`https`) and the authority (`host`, `host:port`, a bucket) as written.
    Remote { scheme: String, authority: String },
}

impl Store {
    pub fn style(&self) -> Style {
        match self {
            Store::Drive(_) | Store::Share { .. } => Style::Windows,
            Store::Root => Style::Unix,
            Store::Remote { .. } => Style::Url,
        }
    }

    /// Whether this store's file system ignores case (so its keys are folded). A property of the store, not of the
    /// computer the code runs on.
    pub fn folds_case(&self) -> bool {
        matches!(self, Store::Drive(_) | Store::Share { .. })
    }

    /// The store's own spelling with no path: `E:`, `\\server\share`, ``, `https://host`.
    fn shown(&self) -> String {
        match self {
            Store::Drive(c) => format!("{c}:"),
            Store::Share { host, share } => format!("\\\\{host}\\{share}"),
            Store::Root => String::new(),
            Store::Remote { scheme, authority } => format!("{scheme}://{authority}"),
        }
    }

    /// The catalog key's start: `e:`, `//server/share`, ``, `https://host`.
    fn key_head(&self) -> String {
        let head = match self {
            Store::Drive(c) => format!("{c}:"),
            Store::Share { host, share } => format!("//{host}/{share}"),
            Store::Root => String::new(),
            Store::Remote { scheme, authority } => format!("{scheme}://{authority}"),
        };
        if self.folds_case() { head.to_ascii_lowercase() } else { head }
    }

    /// Both are the same place for a program: same kind, and the same name once case is folded where the store folds it.
    fn same_store(&self, other: &Store) -> bool {
        self.key_head() == other.key_head()
    }
}

/// Why a string is not a location, or why a location cannot be used here. Each line is meant to be shown as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationError {
    Empty,
    /// A relative path, or a drive-relative one (`E:photos`): where it points depends on where the program is.
    NotAbsolute(String),
    /// A form with no files behind it, such as `\\.\COM1`.
    NotAFile(String),
    /// A `File` needs a name, and this is a folder or a root.
    NoName(String),
    /// The location is on a store this computer's disk code cannot open.
    NotOnThisComputer(String),
}

impl fmt::Display for LocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LocationError::Empty => f.write_str("There is no path to use."),
            LocationError::NotAbsolute(s) => write!(f, "\"{s}\" does not say which disk it is on."),
            LocationError::NotAFile(s) => write!(f, "\"{s}\" is not a place with files."),
            LocationError::NoName(s) => write!(f, "\"{s}\" is a folder, not a file."),
            LocationError::NotOnThisComputer(s) => write!(f, "\"{s}\" is not on this computer's disks."),
        }
    }
}

impl std::error::Error for LocationError {}

/// A store plus a path inside it. `path` holds the folder names joined with `/`, case as typed, with no leading
/// separator and no trailing one (empty at the store's root).
#[derive(Clone, Debug)]
pub struct Folder {
    store: Store,
    path: String,
}

/// A folder plus a name, plus a type (an optional MIME string).
#[derive(Clone, Debug)]
pub struct File {
    folder: Folder,
    name: String,
    kind: Option<String>,
}

// ---------------------------------------------------------------------------------------------- parsing

/// The names in a relative path written with either separator (a folder template: `{yyyy}/{name}` or `{yyyy}\{name}`), empty ones dropped.
pub fn parts(rel: &str) -> impl Iterator<Item = &str> {
    rel.split(is_sep).filter(|p| !p.is_empty())
}

fn is_sep(c: char) -> bool {
    c == '/' || c == '\\'
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = ((b[i + 1] as char).to_digit(16), (b[i + 2] as char).to_digit(16)) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// The path part of a Windows spelling: backslashes become `/`, exactly one leading separator goes (the root), every
/// trailing one goes, and anything between is left as it is (what [`crate::pathkey::canon`] does, so keys agree).
fn windows_path_text(rest: &str) -> String {
    let swapped = rest.replace('\\', "/");
    let one_off = swapped.strip_prefix('/').unwrap_or(&swapped);
    one_off.trim_end_matches('/').to_string()
}

/// Peel `\\?\` (or `//?/`) off a Windows spelling: `\\?\C:\x` is `C:\x`, `\\?\UNC\h\s\x` is `\\h\s\x`. `\\.\` is a
/// device, not a place with files.
fn strip_verbatim(s: &str) -> Result<String, LocationError> {
    let b: Vec<char> = s.chars().take(4).collect();
    if b.len() == 4 && is_sep(b[0]) && is_sep(b[1]) && (b[2] == '?' || b[2] == '.') && is_sep(b[3]) {
        if b[2] == '.' {
            return Err(LocationError::NotAFile(s.to_string()));
        }
        let rest = &s[4..];
        let lower = rest.to_ascii_lowercase();
        if lower.starts_with("unc\\") || lower.starts_with("unc/") {
            return Ok(format!("\\\\{}", &rest[4..]));
        }
        return Ok(rest.to_string());
    }
    Ok(s.to_string())
}

impl Folder {
    /// A folder from anything: typed, pasted, a catalog key, a `file://` URL or a web address.
    pub fn parse(text: &str) -> Result<Folder, LocationError> {
        let t = text.trim().trim_matches('"').trim();
        if t.is_empty() {
            return Err(LocationError::Empty);
        }
        // file:// URLs: file:///c:/x, file:///home/n/x, file://server/share/x
        if t.as_bytes().get(..7).is_some_and(|h| h.eq_ignore_ascii_case(b"file://")) {
            let body = percent_decode(&t[7..]);
            let after_host = body.find('/').map(|i| (&body[..i], &body[i..])).unwrap_or((&body[..], ""));
            return match after_host {
                ("", rest) => {
                    // file:///c:/x (a drive) or file:///home/n/x (a Unix path)
                    let r = rest.trim_start_matches('/');
                    let b: Vec<char> = r.chars().take(3).collect();
                    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == ':' && (b.len() == 2 || is_sep(b[2])) {
                        Folder::parse_windows(r)
                    } else {
                        Folder::parse_unix(rest)
                    }
                }
                (host, rest) => Folder::parse_windows(&format!("\\\\{host}{rest}")),
            };
        }
        // a web or cloud address: scheme://authority/path
        if let Some(i) = t.find("://") {
            let scheme = &t[..i];
            if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
                let after = &t[i + 3..];
                let (authority, rest) = after.split_once('/').unwrap_or((after, ""));
                if authority.is_empty() {
                    return Err(LocationError::NotAbsolute(t.to_string()));
                }
                return Ok(Folder {
                    store: Store::Remote { scheme: scheme.to_ascii_lowercase(), authority: authority.to_string() },
                    path: rest.trim_matches('/').to_string(),
                });
            }
        }
        // a Windows spelling: drive, share, or either behind \\?\
        let w = strip_verbatim(t)?;
        let ch: Vec<char> = w.chars().take(3).collect();
        let drive = ch.len() >= 2 && ch[0].is_ascii_alphabetic() && ch[1] == ':';
        let share = ch.len() >= 2 && is_sep(ch[0]) && is_sep(ch[1]);
        if drive || share {
            return Folder::parse_windows(&w);
        }
        if t.starts_with('/') {
            return Folder::parse_unix(t);
        }
        Err(LocationError::NotAbsolute(t.to_string()))
    }

    fn parse_windows(w: &str) -> Result<Folder, LocationError> {
        let ch: Vec<char> = w.chars().take(3).collect();
        if ch.len() >= 2 && ch[0].is_ascii_alphabetic() && ch[1] == ':' {
            // E: or E:\x or E:/x; E:x is relative to the drive's current folder, so it is not a place
            if ch.len() == 3 && !is_sep(ch[2]) {
                return Err(LocationError::NotAbsolute(w.to_string()));
            }
            return Ok(Folder { store: Store::Drive(ch[0]), path: windows_path_text(&w[2..]) });
        }
        // \\server\share\x
        let body = &w[2..];
        let mut parts = body.splitn(3, is_sep);
        let host = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("");
        if host.is_empty() || share.is_empty() {
            return Err(LocationError::NotAbsolute(w.to_string()));
        }
        Ok(Folder {
            store: Store::Share { host: host.to_string(), share: share.to_string() },
            path: rest.replace('\\', "/").trim_end_matches('/').to_string(),
        })
    }

    fn parse_unix(u: &str) -> Result<Folder, LocationError> {
        Ok(Folder { store: Store::Root, path: u.trim_start_matches('/').trim_end_matches('/').to_string() })
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn style(&self) -> Style {
        self.store.style()
    }

    /// The folder names, outermost first. An empty piece (a doubled separator in what was typed) is kept as it was.
    pub fn parts(&self) -> Vec<&str> {
        if self.path.is_empty() { Vec::new() } else { self.path.split('/').collect() }
    }

    /// The folder's own name, or `None` at a store's root.
    pub fn name(&self) -> Option<&str> {
        if self.path.is_empty() { None } else { Some(self.path.rsplit('/').next().unwrap_or("")) }
    }

    /// The folder it sits in, or `None` at a store's root.
    pub fn parent(&self) -> Option<Folder> {
        if self.path.is_empty() {
            return None;
        }
        let up = match self.path.rfind('/') {
            Some(i) => self.path[..i].trim_end_matches('/').to_string(),
            None => String::new(),
        };
        Some(Folder { store: self.store.clone(), path: up })
    }

    /// A folder inside this one.
    pub fn join_folder(&self, name: &str) -> Folder {
        let name = name.trim_matches(is_sep);
        let path = if self.path.is_empty() { name.to_string() } else { format!("{}/{}", self.path, name) };
        Folder { store: self.store.clone(), path }
    }

    /// A file inside this one, its type from the extension.
    pub fn file(&self, name: &str) -> File {
        let name = name.trim_matches(is_sep).to_string();
        let kind = kind_of_name(&name).map(str::to_string);
        File { folder: self.clone(), name, kind }
    }

    /// Whether `self` is `other` or sits under it, on a separator boundary (`…/Concert` is not under `…/Conc`), with
    /// case compared the way the store compares it.
    pub fn is_inside(&self, other: &Folder) -> bool {
        self.relative_to(other).is_some()
    }

    /// Whether `self` sits strictly under `other` (a folder is not under itself).
    pub fn is_under(&self, other: &Folder) -> bool {
        matches!(self.relative_to(other), Some(r) if !r.is_empty())
    }

    /// The path from `base` to `self` with `/` between the names (empty when they are the same folder), or `None` when
    /// `self` is not inside `base`.
    pub fn relative_to(&self, base: &Folder) -> Option<String> {
        if !self.store.same_store(&base.store) {
            return None;
        }
        let fold = self.store.folds_case();
        let a = folded(&self.path, fold);
        let b = folded(&base.path, fold);
        if b.is_empty() {
            return Some(self.path.clone());
        }
        if a == b {
            return Some(String::new());
        }
        // ASCII folding keeps every byte offset, so the offsets of the folded text cut the original
        if a.len() > b.len() && a.starts_with(&b) && a.as_bytes()[b.len()] == b'/' {
            return Some(self.path[b.len() + 1..].to_string());
        }
        None
    }

    /// The catalog key of the folder: forward slashes, ASCII lower case where the store folds case, no trailing separator,
    /// and a drive root keeps its one (`e:/`).
    pub fn key(&self) -> String {
        key_of(&self.store, &self.path)
    }

    /// The same without folding case: for a location shown to a person (a collection's folder), where the text is
    /// theirs ([`crate::pathkey::canon_keep_case`]).
    pub fn key_keep_case(&self) -> String {
        keep_case_of(&self.store, &self.path)
    }

    /// The `PathBuf` for real disk I/O, or the reason this computer's disks cannot take the location.
    pub fn local_path(&self) -> Result<std::path::PathBuf, LocationError> {
        local_path_of(&self.store, &self.path, &self.to_string())
    }
}

/// `s` folded when `fold`, as the key compares it.
fn folded(s: &str, fold: bool) -> String {
    if fold { s.to_ascii_lowercase() } else { s.to_string() }
}

fn join_text(head: &str, path: &str, root_keeps_slash: bool) -> String {
    if path.is_empty() {
        if root_keeps_slash { format!("{head}/") } else { head.to_string() }
    } else {
        format!("{head}/{path}")
    }
}

fn key_of(store: &Store, path: &str) -> String {
    let head = store.key_head();
    let p = if store.folds_case() { path.to_ascii_lowercase() } else { path.to_string() };
    // only a drive root keeps its separator: `e:/` (a share's root is `//server/share`, as `canon` has it)
    join_text(&head, &p, matches!(store, Store::Drive(_)))
}

fn keep_case_of(store: &Store, path: &str) -> String {
    let head = match store {
        Store::Drive(c) => format!("{c}:"),
        Store::Share { host, share } => format!("//{host}/{share}"),
        Store::Root => String::new(),
        Store::Remote { scheme, authority } => format!("{scheme}://{authority}"),
    };
    join_text(&head, path, matches!(store, Store::Drive(_)))
}

fn local_path_of(store: &Store, path: &str, shown: &str) -> Result<std::path::PathBuf, LocationError> {
    let here_is_windows = cfg!(windows);
    match store {
        Store::Remote { .. } => Err(LocationError::NotOnThisComputer(shown.to_string())),
        Store::Drive(_) | Store::Share { .. } if !here_is_windows => Err(LocationError::NotOnThisComputer(shown.to_string())),
        Store::Root if here_is_windows => Err(LocationError::NotOnThisComputer(shown.to_string())),
        _ => {
            let head = match store {
                Store::Drive(c) => format!("{c}:/"),
                Store::Share { host, share } => format!("//{host}/{share}/"),
                _ => "/".to_string(),
            };
            Ok(std::path::PathBuf::from(format!("{head}{path}")))
        }
    }
}

fn shown_path(store: &Store, path: &str) -> String {
    match store.style() {
        Style::Windows => {
            let body = path.replace('/', "\\");
            if body.is_empty() { format!("{}\\", store.shown()) } else { format!("{}\\{}", store.shown(), body) }
        }
        Style::Unix => format!("/{path}"),
        Style::Url => {
            if path.is_empty() { store.shown() } else { format!("{}/{}", store.shown(), path) }
        }
    }
}

impl fmt::Display for Folder {
    /// The platform's way for the store, the only way a location becomes text for a person.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&shown_path(&self.store, &self.path))
    }
}

impl PartialEq for Folder {
    fn eq(&self, other: &Folder) -> bool {
        self.key() == other.key()
    }
}
impl Eq for Folder {}

// ---------------------------------------------------------------------------------------------------- File

impl File {
    /// A file from anything (see [`Folder::parse`]). The last name is the file's; a location with none (a root) is not a file.
    pub fn parse(text: &str) -> Result<File, LocationError> {
        let folder = Folder::parse(text)?;
        let name = match folder.name() {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => return Err(LocationError::NoName(text.trim().to_string())),
        };
        let parent = folder.parent().expect("a folder with a name has a parent");
        let kind = kind_of_name(&name).map(str::to_string);
        Ok(File { folder: parent, name, kind })
    }

    pub fn folder(&self) -> &Folder {
        &self.folder
    }

    /// The file's own name, with its extension, as typed.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The name without its extension (`IMG_0001` for `IMG_0001.CR3`); a leading dot is not an extension (`.xmp`).
    pub fn stem(&self) -> &str {
        match split_ext(&self.name) {
            Some((stem, _)) => stem,
            None => &self.name,
        }
    }

    /// The extension without its dot, as typed (`CR3`), or `None`.
    pub fn extension(&self) -> Option<&str> {
        split_ext(&self.name).map(|(_, e)| e)
    }

    /// The same name with another extension (`IMG_0001.CR3` with `xmp` is `IMG_0001.xmp`); its type follows.
    pub fn with_extension(&self, ext: &str) -> File {
        let ext = ext.trim_start_matches('.');
        let name = if ext.is_empty() { self.stem().to_string() } else { format!("{}.{}", self.stem(), ext) };
        self.folder.file(&name)
    }

    /// The `.xmp` beside a raw: the same name apart from the extension, in the same folder.
    pub fn sidecar(&self) -> File {
        self.with_extension("xmp")
    }

    /// What the bytes are, as a MIME string: from the extension, unless it was set ([`File::with_kind`]).
    pub fn kind(&self) -> Option<&str> {
        self.kind.as_deref()
    }

    /// The same file with its type stated (a URL or an object with no extension still has one).
    pub fn with_kind(mut self, mime: &str) -> File {
        self.kind = Some(mime.to_string());
        self
    }

    /// Whether the file sits in `folder` or below it, on a separator boundary.
    pub fn is_under(&self, folder: &Folder) -> bool {
        self.folder.is_inside(folder)
    }

    /// The path from `base` to the file (`2026/Shoot/IMG_0001.CR3`), or `None` when it is not inside `base`.
    pub fn relative_to(&self, base: &Folder) -> Option<String> {
        let dir = self.folder.relative_to(base)?;
        Some(if dir.is_empty() { self.name.clone() } else { format!("{dir}/{}", self.name) })
    }

    /// The catalog key (see the module doc).
    pub fn key(&self) -> String {
        let path = if self.folder.path.is_empty() { self.name.clone() } else { format!("{}/{}", self.folder.path, self.name) };
        key_of(&self.folder.store, &path)
    }

    /// The same without folding case.
    pub fn key_keep_case(&self) -> String {
        let path = if self.folder.path.is_empty() { self.name.clone() } else { format!("{}/{}", self.folder.path, self.name) };
        keep_case_of(&self.folder.store, &path)
    }

    /// The `PathBuf` for real disk I/O, or the reason this computer's disks cannot take the location.
    pub fn local_path(&self) -> Result<std::path::PathBuf, LocationError> {
        let path = if self.folder.path.is_empty() { self.name.clone() } else { format!("{}/{}", self.folder.path, self.name) };
        local_path_of(&self.folder.store, &path, &self.to_string())
    }
}

impl fmt::Display for File {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = if self.folder.path.is_empty() { self.name.clone() } else { format!("{}/{}", self.folder.path, self.name) };
        f.write_str(&shown_path(&self.folder.store, &path))
    }
}

impl PartialEq for File {
    fn eq(&self, other: &File) -> bool {
        self.key() == other.key()
    }
}
impl Eq for File {}

/// `(stem, extension)` at the last dot, unless the dot starts the name or ends it.
fn split_ext(name: &str) -> Option<(&str, &str)> {
    let i = name.rfind('.')?;
    if i == 0 || i + 1 == name.len() { None } else { Some((&name[..i], &name[i + 1..])) }
}

/// **Temporary: removed in #1070 A4.** A place a catalog function is given, in any of the forms callers hold today (`&str`, `String`, `&Path`,
/// `&PathBuf`, a `Cow`) or the typed ones ([`File`], [`Folder`]): the bridge that lets the catalog take a [`File`] before every caller has one. A4
/// makes each of those functions take a concrete `&File` or `&Folder` and deletes this trait; a count test in the catalog pins how many functions
/// still take it, and the number may only go down.
pub trait LocationArg {
    /// The catalog key (what [`crate::pathkey::canon`] gives for the same place).
    fn arg_key(&self) -> String;
    /// The same, case kept ([`crate::pathkey::canon_keep_case`]).
    fn arg_keep_case(&self) -> String;
}

impl LocationArg for str {
    fn arg_key(&self) -> String {
        crate::pathkey::canon(self)
    }
    fn arg_keep_case(&self) -> String {
        crate::pathkey::canon_keep_case(self)
    }
}

impl LocationArg for String {
    fn arg_key(&self) -> String {
        crate::pathkey::canon(self)
    }
    fn arg_keep_case(&self) -> String {
        crate::pathkey::canon_keep_case(self)
    }
}

impl LocationArg for std::borrow::Cow<'_, str> {
    fn arg_key(&self) -> String {
        crate::pathkey::canon(self)
    }
    fn arg_keep_case(&self) -> String {
        crate::pathkey::canon_keep_case(self)
    }
}

impl LocationArg for std::path::Path {
    fn arg_key(&self) -> String {
        crate::pathkey::key_from_path(self)
    }
    fn arg_keep_case(&self) -> String {
        crate::pathkey::from_path(self)
    }
}

impl LocationArg for std::path::PathBuf {
    fn arg_key(&self) -> String {
        crate::pathkey::key_from_path(self)
    }
    fn arg_keep_case(&self) -> String {
        crate::pathkey::from_path(self)
    }
}

impl LocationArg for File {
    fn arg_key(&self) -> String {
        self.key()
    }
    fn arg_keep_case(&self) -> String {
        self.key_keep_case()
    }
}

impl LocationArg for Folder {
    fn arg_key(&self) -> String {
        self.key()
    }
    fn arg_keep_case(&self) -> String {
        self.key_keep_case()
    }
}

impl<T: LocationArg + ?Sized> LocationArg for &T {
    fn arg_key(&self) -> String {
        (**self).arg_key()
    }
    fn arg_keep_case(&self) -> String {
        (**self).arg_keep_case()
    }
}

/// MIME types for the files Storylight handles (an extension table, case-blind). Anything else is `None`: say so with
/// [`File::with_kind`] rather than guess.
pub fn kind_of_extension(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "tif" | "tiff" => "image/tiff",
        "cr2" => "image/x-canon-cr2",
        "cr3" => "image/x-canon-cr3",
        "nef" => "image/x-nikon-nef",
        "arw" => "image/x-sony-arw",
        "raf" => "image/x-fuji-raf",
        "orf" => "image/x-olympus-orf",
        "rw2" => "image/x-panasonic-rw2",
        "pef" => "image/x-pentax-pef",
        "dng" => "image/x-adobe-dng",
        "xmp" => "application/rdf+xml",
        "mp4" => "video/mp4",
        _ => return None,
    })
}

fn kind_of_name(name: &str) -> Option<&'static str> {
    split_ext(name).and_then(|(_, e)| kind_of_extension(e))
}

// ------------------------------------------------------------------------------------- for `pathkey`

/// [`crate::pathkey::canon`] for a drive or share path, or `None` for anything else (so `pathkey` keeps its text rules
/// for a relative fragment, a Unix-looking string or a `\\?\` form, and nothing that works today moves).
pub(crate) fn canon_if_windows_place(text: &str) -> Option<String> {
    windows_place(text).map(|f| f.key())
}

/// [`crate::pathkey::canon_keep_case`] for a drive or share path, or `None`.
pub(crate) fn keep_case_if_windows_place(text: &str) -> Option<String> {
    windows_place(text).map(|f| f.key_keep_case())
}

fn windows_place(text: &str) -> Option<Folder> {
    // exactly the text `canon` sees: no trimming of spaces or quotes (a key has none), and no `\\?\` form
    let ch: Vec<char> = text.chars().take(4).collect();
    let verbatim = ch.len() == 4 && is_sep(ch[0]) && is_sep(ch[1]) && (ch[2] == '?' || ch[2] == '.') && is_sep(ch[3]);
    let drive = ch.len() >= 2 && ch[0].is_ascii_alphabetic() && ch[1] == ':' && (ch.len() == 2 || is_sep(ch[2]));
    let share = ch.len() >= 3 && is_sep(ch[0]) && is_sep(ch[1]) && !is_sep(ch[2]) && !verbatim;
    if verbatim || !(drive || share) {
        return None;
    }
    Folder::parse_windows(text).ok()
}

#[cfg(test)]
mod tests {
    /// Every form of the same place (`&str`, `String`, `Cow`, `Path`, `PathBuf`, and `File` or `Folder` where the text parses as one) gives the key and the
    /// case-kept key the `&str` form gives, over the awkward shapes and over the corpus the env var `SL_PATH_CORPUS` names (one path per line, CSV first column).
    /// `Path` goes through `from_path` (the platform's own text), so this pins that it agrees before a caller hands one over.
    #[test]
    fn every_form_of_a_place_gives_the_same_key_and_the_same_case_kept_key() {
        use std::path::{Path, PathBuf};
        let mut places: Vec<String> = [
            r"D:\Shoots\A\IMG_0001.CR3",
            "d:/shoots/a/img_0001.cr3",
            r"D:\Shoots\A\",
            r"D:\",
            "D:/",
            r"D:\Shoots\Ünï\Café\x.CR3",
            r"\\server\share\Shoots\x.cr3",
            "D:/Shoots/A/x.cr3/",
        ]
        .iter()
        .map(|x| x.to_string())
        .collect();
        if let Ok(p) = std::env::var("SL_PATH_CORPUS") {
            for l in std::fs::read_to_string(p).unwrap_or_default().lines().skip(1) {
                if let Some(path) = l.split(',').next().map(|x| x.trim_matches('"')).filter(|x| !x.is_empty()) {
                    places.push(path.to_string());
                }
            }
        }
        // Where the typed forms are BETTER than the old text rules they differ on purpose, and it is pinned here so nobody takes the forms for identical: a long
        // path (\\?\) and a file:// URL are read, and a Unix path keeps its case (the text rule folds every ASCII letter).
        let pinned = |s: &str| (File::parse(s).unwrap().arg_key(), File::parse(s).unwrap().arg_keep_case(), s.arg_key());
        let t = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(pinned(r"\\?\D:\Shoots\A\x.cr3"), t("d:/shoots/a/x.cr3", "D:/Shoots/A/x.cr3", "//?/d:/shoots/a/x.cr3"));
        assert_eq!(pinned("file:///d:/shoots/a/x.cr3"), t("d:/shoots/a/x.cr3", "d:/shoots/a/x.cr3", "file:///d:/shoots/a/x.cr3"));
        assert_eq!(pinned("/home/n/Shoots/X.cr3"), t("/home/n/Shoots/X.cr3", "/home/n/Shoots/X.cr3", "/home/n/shoots/x.cr3"));
        let mut bad = Vec::new();
        for s in &places {
            let (key, kept) = (s.as_str().arg_key(), s.as_str().arg_keep_case());
            let mut check = |form: &str, k: String, c: String| {
                if k != key || c != kept {
                    bad.push(format!("{s} as {form}: key {k:?} vs {key:?}, kept {c:?} vs {kept:?}"));
                }
            };
            check("String", s.clone().arg_key(), s.clone().arg_keep_case());
            let cow = std::borrow::Cow::Borrowed(s.as_str());
            check("Cow", cow.arg_key(), cow.arg_keep_case());
            check("Path", Path::new(s).arg_key(), Path::new(s).arg_keep_case());
            let pb = PathBuf::from(s);
            check("PathBuf", pb.arg_key(), pb.arg_keep_case());
            if let Ok(file) = File::parse(s) {
                check("File", file.arg_key(), file.arg_keep_case());
            }
            if let Ok(folder) = Folder::parse(s) {
                check("Folder", folder.arg_key(), folder.arg_keep_case());
            }
        }
        assert!(bad.is_empty(), "{} of {} disagree:\n{}", bad.len(), places.len(), bad.iter().take(25).cloned().collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn every_form_a_caller_holds_gives_the_key_canon_gives() {
        use std::path::{Path, PathBuf};
        let s = r"D:\Shoots\A\IMG_0001.CR3";
        let want = crate::pathkey::canon(s);
        assert_eq!(s.arg_key(), want);
        assert_eq!(String::from(s).arg_key(), want);
        assert_eq!(std::borrow::Cow::Borrowed(s).arg_key(), want);
        assert_eq!(Path::new(s).arg_key(), want);
        assert_eq!(PathBuf::from(s).arg_key(), want);
        assert_eq!(File::parse(s).unwrap().arg_key(), want);
        assert_eq!((&&s).arg_key(), want);
        assert_eq!(Folder::parse(r"D:\Shoots\A\").unwrap().arg_key(), crate::pathkey::canon(r"D:\Shoots\A"));
        assert_eq!(s.arg_keep_case(), crate::pathkey::canon_keep_case(s));
    }

    #[test]
    fn template_parts_split_on_either_separator() {
        assert_eq!(parts(r"{yyyy}\{name}/x").collect::<Vec<_>>(), ["{yyyy}", "{name}", "x"]);
        assert_eq!(parts("//a///b/").collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(parts("").count(), 0);
    }

    use super::*;
    use crate::pathkey;

    // ---- today's rules, copied verbatim: the oracle the wrappers must agree with on every input ----
    fn old_canon(path: &str) -> String {
        let swapped = path.replace('\\', "/");
        let trimmed = swapped.trim_end_matches('/');
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            return format!("{}/", trimmed.to_ascii_lowercase());
        }
        trimmed.to_ascii_lowercase()
    }
    fn old_canon_keep_case(path: &str) -> String {
        let swapped = path.replace('\\', "/");
        let trimmed = swapped.trim_end_matches('/');
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            return format!("{trimmed}/");
        }
        trimmed.to_string()
    }

    /// Every spelling a drive or share path can arrive in, in every case and with every kind of tail; plus the strings
    /// that are not drive or share paths at all (they must come out exactly as today).
    fn corpus() -> Vec<String> {
        let roots = ["E:", "e:", "C:", "z:", "\\\\srv\\share", "//srv/share", "\\\\SRV\\Share", "//Srv\\Share"];
        let seps = ["\\", "/"];
        let middles = ["", "Photos", "2026/Shoot", "2026\\Shoot", "Übung", "a b", "A.B", "x//y", "dot.dir", "Ünï\\Cödé", "a\\\\b"];
        let tails = ["", "\\", "/", "//", "a.CR3", "A.cr3\\", "IMG_0001.CR3/", ".xmp"];
        let mut out = Vec::new();
        for r in roots {
            out.push(r.to_string());
            for s in seps {
                for m in middles {
                    for t in tails {
                        let mid = if m.is_empty() { String::new() } else { format!("{s}{m}") };
                        let tail = if t.is_empty() { String::new() } else { format!("{s}{t}") };
                        out.push(format!("{r}{mid}{tail}"));
                        out.push(format!("{r}{s}{mid}{tail}"));
                    }
                }
            }
        }
        for x in [
            "", " ", "e", "E:foo", "E:photos\\a", "/home/x/Y.CR3", "/", "x/y", "relative\\Path\\A.CR3", "\\\\?\\C:\\x", "\\\\?\\UNC\\h\\s\\x", "\\\\.\\COM1", "C:",
            "\\\\srv", "\\\\srv\\", "//srv", "é:\\x", "file:///c:/x", "https://h/a", "E:|a", "e:/photos/shoot|IMG_0001.CR3", "\\Photos\\a", "///x", "\\\\\\x",
            "A:\\", "A:/", "a:", "E:\\x ", " E:\\x", "E:\\\"x\"",
        ] {
            out.push(x.to_string());
        }
        out
    }

    #[test]
    fn the_pathkey_wrappers_agree_with_todays_rules_on_every_input() {
        let mut taken = 0;
        let all = corpus();
        for p in &all {
            assert_eq!(pathkey::canon(p), old_canon(p), "canon of {p:?}");
            assert_eq!(pathkey::canon_keep_case(p), old_canon_keep_case(p), "canon_keep_case of {p:?}");
            if canon_if_windows_place(p).is_some() {
                taken += 1;
            }
        }
        // the oracle would pass if the module declined everything: it must read the drive and share paths itself
        assert!(taken * 2 > all.len(), "the location module took only {taken} of {} inputs", all.len());
    }

    #[test]
    fn what_the_module_takes_it_keys_exactly_as_canon_does() {
        for p in corpus() {
            if let Some(k) = canon_if_windows_place(&p) {
                assert_eq!(k, old_canon(&p), "key of {p:?}");
            }
            if let Some(k) = keep_case_if_windows_place(&p) {
                assert_eq!(k, old_canon_keep_case(&p), "keep-case key of {p:?}");
            }
        }
    }

    #[test]
    fn dependent_pathkey_functions_do_not_move() {
        // is_under, join, display_name, file_name, parent are built on canon: pairs from the corpus agree with the old rules
        let old_prefix = |dir: &str| {
            let c = old_canon(dir);
            if c.ends_with('/') { c } else { format!("{c}/") }
        };
        let all = corpus();
        for (i, a) in all.iter().enumerate().step_by(7) {
            for b in all.iter().skip(i % 5).step_by(53) {
                assert_eq!(pathkey::is_under(a, b), old_canon(a).starts_with(&old_prefix(b)), "is_under({a:?}, {b:?})");
                assert_eq!(
                    pathkey::join(a, "x.CR3"),
                    format!("{}/{}", old_canon_keep_case(a).trim_end_matches('/'), "x.CR3"),
                    "join({a:?})"
                );
            }
        }
    }

    /// The paths of a manifest of real files (one per line, the path between the first and the last comma), when
    /// `SL_PATH_CORPUS` names one: not a place in the repo, so the test says so and passes when it is not set.
    #[test]
    fn a_real_manifest_keys_and_shows_exactly_as_it_was_typed() {
        let Ok(file) = std::env::var("SL_PATH_CORPUS") else {
            eprintln!("SL_PATH_CORPUS not set: the manifest corpus was not read");
            return;
        };
        let text = std::fs::read_to_string(&file).expect("the manifest is readable");
        let mut n = 0;
        for line in text.lines().skip(1) {
            let (Some(a), Some(b)) = (line.find(','), line.rfind(',')) else { continue };
            if a == b {
                continue;
            }
            let p = line[a + 1..b].trim_matches('"');
            let f = File::parse(p).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(f.key(), old_canon(p), "key of {p}");
            assert_eq!(f.key_keep_case(), old_canon_keep_case(p), "keep-case key of {p}");
            assert_eq!(f.to_string(), p, "shown as it was typed");
            assert!(!f.to_string().contains('/'), "{p}");
            n += 1;
        }
        assert!(n > 100, "only {n} paths read");
    }

    // ---- the grammar, on every style, run on every platform ----

    fn windows_file() -> &'static str {
        "E:\\Photos\\2026\\Shoot\\IMG_0001.CR3"
    }

    #[test]
    fn every_spelling_of_a_windows_file_is_one_file() {
        let spellings = [
            windows_file(),
            "e:/photos/2026/shoot/img_0001.cr3",
            "E:/Photos\\2026/Shoot\\IMG_0001.CR3",
            "E:\\Photos\\2026\\Shoot\\IMG_0001.CR3\\",
            "\\\\?\\E:\\Photos\\2026\\Shoot\\IMG_0001.CR3",
            "//?/E:/Photos/2026/Shoot/IMG_0001.CR3",
            "file:///E:/Photos/2026/Shoot/IMG_0001.CR3",
            "FILE:///e:/Photos/2026/Shoot/IMG_0001.CR3",
            "  \"E:\\Photos\\2026\\Shoot\\IMG_0001.CR3\"  ",
        ];
        for s in spellings {
            let f = File::parse(s).unwrap_or_else(|e| panic!("{s:?}: {e}"));
            assert_eq!(f.key(), "e:/photos/2026/shoot/img_0001.cr3", "{s:?}");
            assert_eq!(f.name().to_ascii_lowercase(), "img_0001.cr3");
            assert_eq!(f.style(), Style::Windows);
            assert!(!f.to_string().contains('/'), "{s:?} shown {}", f);
            assert!(!f.to_string().contains("\\\\?"), "\\\\?\\ never reaches a person: {}", f);
        }
        let f = File::parse(windows_file()).unwrap();
        assert_eq!(f.to_string(), windows_file());
        assert_eq!(f.key_keep_case(), "E:/Photos/2026/Shoot/IMG_0001.CR3");
        assert_eq!(f.folder().to_string(), "E:\\Photos\\2026\\Shoot");
        assert_eq!(f.stem(), "IMG_0001");
        assert_eq!(f.extension(), Some("CR3"));
        // the same place whatever the spelling, and a different one when the name differs
        assert_eq!(f, File::parse("e:/photos/2026/shoot/img_0001.cr3").unwrap());
        assert_ne!(f, File::parse("e:/photos/2026/shoot/img_0002.cr3").unwrap());
    }

    // a File has no `style()` of its own: it is its folder's
    impl File {
        fn style(&self) -> Style {
            self.folder.style()
        }
    }

    #[test]
    fn a_share_is_a_store_and_its_spellings_agree() {
        for s in [
            "\\\\server\\share\\Photos\\a.cr3",
            "//server/share/Photos/a.cr3",
            "\\\\?\\UNC\\server\\share\\Photos\\a.cr3",
            "file://server/share/Photos/a.cr3",
        ] {
            let f = File::parse(s).unwrap_or_else(|e| panic!("{s:?}: {e}"));
            assert_eq!(f.key(), "//server/share/photos/a.cr3", "{s:?}");
            assert_eq!(f.to_string(), "\\\\server\\share\\Photos\\a.cr3", "{s:?}");
            assert!(matches!(f.folder().store(), Store::Share { .. }));
        }
        assert_eq!(Folder::parse("\\\\server\\share\\").unwrap().key(), "//server/share");
        assert_eq!(Folder::parse("\\\\server\\share\\").unwrap().to_string(), "\\\\server\\share\\");
    }

    #[test]
    fn a_drive_root_is_a_folder_with_no_name_and_keeps_its_one_separator() {
        for s in ["E:", "e:\\", "E:/", "E:\\\\"] {
            let r = Folder::parse(s).unwrap();
            assert_eq!(r.key(), "e:/", "{s:?}");
            assert_eq!(r.to_string(), format!("{}:\\", s.chars().next().unwrap()), "{s:?}");
            assert_eq!(r.name(), None);
            assert_eq!(r.parent(), None);
        }
        assert_eq!(File::parse("E:\\"), Err(LocationError::NoName("E:\\".into())));
    }

    #[test]
    fn a_unix_path_keeps_its_case_and_its_separators() {
        let f = File::parse("/home/name/Photos/IMG_0001.CR3").unwrap();
        assert_eq!(f.to_string(), "/home/name/Photos/IMG_0001.CR3");
        assert_eq!(f.key(), "/home/name/Photos/IMG_0001.CR3");
        assert_eq!(f.folder().style(), Style::Unix);
        // case follows the store: on Linux these are two files, on a drive they are one
        assert_ne!(File::parse("/home/x/Photo.CR3").unwrap(), File::parse("/home/x/photo.cr3").unwrap());
        assert_eq!(File::parse("E:\\x\\Photo.CR3").unwrap(), File::parse("e:\\x\\photo.cr3").unwrap());
        assert_eq!(File::parse("file:///home/name/Photos/IMG_0001.CR3").unwrap(), f);
        assert_eq!(File::parse("file:///home/na%20me/a.cr3").unwrap().to_string(), "/home/na me/a.cr3");
        assert_eq!(Folder::parse("/").unwrap().to_string(), "/");
        assert_eq!(File::parse("/"), Err(LocationError::NoName("/".into())));
        // a backslash is a name character there, not a separator
        assert_eq!(Folder::parse("/a/b\\c").unwrap().parts(), vec!["a", "b\\c"]);
    }

    #[test]
    fn a_web_address_is_shown_as_written_and_is_not_a_disk() {
        let f = File::parse("HTTPS://Cdn.Example.com:8443/a/b/Photo.JPG").unwrap();
        assert_eq!(f.to_string(), "https://Cdn.Example.com:8443/a/b/Photo.JPG");
        assert_eq!(f.key(), "https://Cdn.Example.com:8443/a/b/Photo.JPG");
        assert_eq!(f.folder().style(), Style::Url);
        assert_eq!(f.kind(), Some("image/jpeg"));
        let err = f.local_path().unwrap_err();
        assert!(matches!(err, LocationError::NotOnThisComputer(_)));
        assert!(err.to_string().contains("not on this computer"), "{err}");
        assert_eq!(Folder::parse("s3://bucket/photos/2026/").unwrap().key(), "s3://bucket/photos/2026");
    }

    #[test]
    fn a_disk_path_goes_to_std_only_where_this_computer_has_that_disk() {
        let on_windows = Folder::parse("E:\\a").unwrap().local_path();
        let on_unix = Folder::parse("/a").unwrap().local_path();
        if cfg!(windows) {
            assert_eq!(on_windows.unwrap(), std::path::PathBuf::from("E:/a"));
            assert!(matches!(on_unix, Err(LocationError::NotOnThisComputer(_))));
        } else {
            assert_eq!(on_unix.unwrap(), std::path::PathBuf::from("/a"));
            assert!(matches!(on_windows, Err(LocationError::NotOnThisComputer(_))));
        }
    }

    #[test]
    fn things_that_are_not_a_location_say_so() {
        assert_eq!(Folder::parse(""), Err(LocationError::Empty));
        assert_eq!(Folder::parse("   "), Err(LocationError::Empty));
        for s in ["photos/x", "E:photos", "x", "\\Photos\\a", "https://", "\\\\server", "\\\\server\\"] {
            assert!(matches!(Folder::parse(s), Err(LocationError::NotAbsolute(_))), "{s:?}: {:?}", Folder::parse(s));
        }
        assert!(matches!(Folder::parse("\\\\.\\COM1"), Err(LocationError::NotAFile(_))));
        // each error is a sentence a person can read
        assert_eq!(Folder::parse("photos/x").unwrap_err().to_string(), "\"photos/x\" does not say which disk it is on.");
    }

    #[test]
    fn sidecar_extension_and_type() {
        let f = File::parse(windows_file()).unwrap();
        assert_eq!(f.sidecar().to_string(), "E:\\Photos\\2026\\Shoot\\IMG_0001.xmp");
        assert_eq!(f.sidecar().kind(), Some("application/rdf+xml"));
        assert_eq!(f.with_extension(".jpg").name(), "IMG_0001.jpg");
        assert_eq!(f.with_extension("").name(), "IMG_0001");
        assert_eq!(f.kind(), Some("image/x-canon-cr3"));
        let dot = File::parse("E:\\x\\.xmp").unwrap();
        assert_eq!(dot.stem(), ".xmp");
        assert_eq!(dot.extension(), None, "a leading dot is not an extension");
        assert_eq!(File::parse("E:\\x\\noext").unwrap().extension(), None);
        assert_eq!(File::parse("E:\\x\\a.tar.gz").unwrap().stem(), "a.tar");
        // the table, pinned: a type is never guessed
        for (ext, mime) in [("JPG", "image/jpeg"), ("jpeg", "image/jpeg"), ("png", "image/png"), ("tiff", "image/tiff"), ("NEF", "image/x-nikon-nef"), ("dng", "image/x-adobe-dng"), ("mp4", "video/mp4")] {
            assert_eq!(kind_of_extension(ext), Some(mime), "{ext}");
        }
        assert_eq!(kind_of_extension("txt"), None);
        assert_eq!(kind_of_extension("srw"), None);
        assert_eq!(File::parse("https://h/object").unwrap().kind(), None);
        assert_eq!(File::parse("https://h/object").unwrap().with_kind("image/webp").kind(), Some("image/webp"));
    }

    #[test]
    fn parent_join_and_relative_to() {
        let f = File::parse(windows_file()).unwrap();
        let shoot = f.folder().clone();
        assert_eq!(shoot.name(), Some("Shoot"));
        assert_eq!(shoot.parent().unwrap().to_string(), "E:\\Photos\\2026");
        assert_eq!(shoot.parent().unwrap().parent().unwrap().parent().unwrap().to_string(), "E:\\");
        assert_eq!(Folder::parse("E:\\").unwrap().parent(), None);
        assert_eq!(shoot.join_folder("Raw").file("A.NEF").to_string(), "E:\\Photos\\2026\\Shoot\\Raw\\A.NEF");
        assert_eq!(Folder::parse("E:\\").unwrap().file("A.NEF").to_string(), "E:\\A.NEF");
        let base = Folder::parse("e:/photos").unwrap();
        assert_eq!(f.relative_to(&base), Some("2026/Shoot/IMG_0001.CR3".to_string()));
        assert_eq!(shoot.relative_to(&shoot), Some(String::new()));
        assert_eq!(f.relative_to(&Folder::parse("E:\\Other").unwrap()), None);
        assert_eq!(f.relative_to(&Folder::parse("D:\\Photos").unwrap()), None, "another drive");
        assert_eq!(f.relative_to(&Folder::parse("E:\\").unwrap()), Some("Photos/2026/Shoot/IMG_0001.CR3".to_string()));
        assert_eq!(Folder::parse("/a/B").unwrap().relative_to(&Folder::parse("/a").unwrap()), Some("B".to_string()));
    }

    #[test]
    fn under_means_on_a_separator_boundary_and_case_follows_the_store() {
        // finding #8: Concert is not a parent of Concert2
        let concert = Folder::parse("E:\\Photos\\Concert").unwrap();
        assert!(File::parse("E:\\Photos\\Concert\\a.cr3").unwrap().is_under(&concert));
        assert!(!File::parse("E:\\Photos\\Concert2\\a.cr3").unwrap().is_under(&concert));
        assert!(!File::parse("E:\\Photos\\Conc\\a.cr3").unwrap().is_under(&Folder::parse("E:\\Photos\\Concert").unwrap()));
        assert!(File::parse("e:/PHOTOS/concert/Deep/a.cr3").unwrap().is_under(&concert), "case folds on a drive");
        assert!(!Folder::parse("/Photos/concert/a").unwrap().is_under(&Folder::parse("/photos/Concert").unwrap()), "and not on a Unix root");
        // a folder is not under itself, but is inside itself
        assert!(!concert.is_under(&concert));
        assert!(concert.is_inside(&concert));
        assert!(concert.is_under(&Folder::parse("E:\\").unwrap()));
        assert!(!concert.is_under(&Folder::parse("F:\\").unwrap()));
        // a share is its own store, not a folder of a drive
        assert!(!Folder::parse("\\\\e\\Photos\\Concert").unwrap().is_under(&Folder::parse("E:\\Photos").unwrap()));
    }

    #[test]
    fn nothing_shown_to_a_person_mixes_separators() {
        for p in corpus() {
            if let Ok(f) = Folder::parse(&p) {
                if f.style() == Style::Windows {
                    let shown = f.to_string();
                    assert!(!shown.contains('/'), "{p:?} shown as {shown:?}");
                    assert!(!shown.starts_with("\\\\?\\"), "{p:?} shown as {shown:?}");
                }
            }
        }
    }

    #[test]
    fn a_folder_made_from_what_it_shows_is_the_same_folder() {
        for p in corpus() {
            if let Ok(f) = Folder::parse(&p) {
                let again = Folder::parse(&f.to_string()).unwrap_or_else(|e| panic!("{p:?} shown {}: {e}", f));
                assert_eq!(again.key(), f.key(), "{p:?}");
            }
        }
    }
}
