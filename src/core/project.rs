//! A profile's project folder (#180): scan it into a full-text index and search it.
//!
//! The index lives in its own SQLite file beside the main database, so it can be
//! deleted and rebuilt at any time. Each call opens its own connection in WAL mode,
//! so a search reads the last committed state while a scan is still writing.
//! The scan is read-only on the folder and never reads secrets or ignored files.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

/// Files indexed per folder at most; past it the scan stops and is marked partial.
pub const MAX_FILES: usize = 5_000;
/// Text indexed per folder at most, in bytes.
pub const MAX_TEXT_BYTES: usize = 50 * 1024 * 1024;
const MAX_TEXT_FILE: u64 = 1024 * 1024;
const MAX_PDF_FILE: u64 = 10 * 1024 * 1024;
/// Chunks are at most this many characters, cut on line breaks where possible.
pub const CHUNK_CHARS: usize = 1_500;
const SEARCH_ROWS: usize = 60;
/// Held for a whole scan or clean-up. Take it before the main database's lock, never after.
static WORKING: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Skipped wherever they appear, ignore files or not.
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "__pycache__",
    ".ssh",
    ".gnupg",
    ".aws",
];
const TEXT_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "text", "rst", "adoc", "asciidoc", "org", "rs", "py", "js", "mjs",
    "cjs", "ts", "tsx", "jsx", "go", "java", "kt", "kts", "c", "h", "cc", "cpp", "hpp", "cs", "rb",
    "php", "swift", "scala", "sh", "bash", "zsh", "fish", "nix", "toml", "yaml", "yml", "json",
    "sql", "qml", "html", "htm", "css", "scss", "xml", "ini", "cfg", "conf", "tf", "hcl", "proto",
    "graphql", "lua", "ex", "exs", "erl", "hs", "ml", "dart", "r", "jl", "vue", "svelte", "gradle",
    "cmake", "mk", "csv", "tex",
];
const TEXT_NAMES: &[&str] = &["makefile", "dockerfile", "justfile", "readme", "changelog"];

/// True for file and folder names that commonly hold secrets; such files are never read.
pub fn is_secret(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with(".env")
        || ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"]
            .iter()
            .any(|p| n.starts_with(p))
        || [".netrc", ".npmrc", ".pypirc"].contains(&n.as_str())
        || [".pem", ".key", ".p12", ".pfx", ".kdbx"]
            .iter()
            .any(|e| n.ends_with(e))
        || n.contains("credential")
        || n.contains("secret")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Text,
    Pdf,
}

fn kind(name: &str) -> Option<Kind> {
    let n = name.to_lowercase();
    if TEXT_NAMES.contains(&n.as_str()) {
        return Some(Kind::Text);
    }
    match n.rsplit_once('.').map(|(_, e)| e) {
        Some("pdf") => Some(Kind::Pdf),
        Some(e) if TEXT_EXTENSIONS.contains(&e) => Some(Kind::Text),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub files: usize,
    pub partial: bool,
    /// Unix seconds of the last finished scan.
    pub indexed_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    /// Path relative to the folder, with `/` separators.
    pub path: String,
    /// First and last line, 1-based.
    pub lines: (usize, usize),
    pub text: String,
}

/// Text of a file, as [`Index::read`] returns it.
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub text: String,
    /// The line where the text starts; `None` without text.
    pub first: Option<usize>,
    /// The line and `skip` to continue with when more is left.
    pub next: Option<(usize, usize)>,
}

pub struct Index {
    path: PathBuf,
}

impl Index {
    pub fn open(path: &Path) -> Result<Self, String> {
        let index = Self {
            path: path.to_owned(),
        };
        index
            .connection()?
            .execute_batch(
                "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS files (
               profile TEXT NOT NULL, path TEXT NOT NULL,
               mtime INTEGER NOT NULL, size INTEGER NOT NULL, bytes INTEGER NOT NULL,
               PRIMARY KEY (profile, path));
             CREATE VIRTUAL TABLE IF NOT EXISTS chunks USING fts5(
               profile UNINDEXED, path UNINDEXED, first UNINDEXED, last UNINDEXED, body);
             CREATE TABLE IF NOT EXISTS scans (
               profile TEXT PRIMARY KEY, folder TEXT NOT NULL,
               files INTEGER NOT NULL, partial INTEGER NOT NULL, indexed_at INTEGER NOT NULL);",
            )
            .map_err(|e| e.to_string())?;
        Ok(index)
    }

    fn connection(&self) -> Result<Connection, String> {
        crate::db::ready();
        let c = Connection::open(&self.path).map_err(|e| e.to_string())?;
        c.busy_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        // `VACUUM` would otherwise write a second copy of the text to a temporary file.
        c.execute_batch("PRAGMA temp_store=MEMORY")
            .map_err(|e| e.to_string())?;
        Ok(c)
    }

    /// The last finished scan of this profile's folder, if it is still `folder`.
    pub fn stats(&self, profile: &str, folder: &str) -> Result<Option<Stats>, String> {
        self.connection()?
            .query_row(
                "SELECT files,partial,indexed_at FROM scans WHERE profile=?1 AND folder=?2",
                params![profile, folder],
                |r| {
                    Ok(Stats {
                        files: r.get::<_, i64>(0)? as usize,
                        partial: r.get(1)?,
                        indexed_at: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Remove every profile that `keep` does not name, and all text of deleted rows, from the
    /// index files. `PRAGMA user_version` is 1 only while the files are known to be clean.
    pub fn clean(
        &self,
        keep: impl FnOnce() -> Result<HashSet<String>, String>,
    ) -> Result<(), String> {
        let _working = WORKING.lock();
        let keep = keep()?;
        let mut c = self.connection()?;
        let mark: i64 = c
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let mut gone: Vec<String> = c
            .prepare("SELECT profile FROM scans UNION SELECT profile FROM files")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(|e| e.to_string())?;
        gone.retain(|profile| !keep.contains(profile));
        if gone.is_empty() && mark == 1 {
            return Ok(());
        }
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        for profile in &gone {
            for table in ["files", "chunks", "scans"] {
                tx.execute(&format!("DELETE FROM {table} WHERE profile=?1"), [profile])
                    .map_err(|e| e.to_string())?;
            }
        }
        // Deleted words stay in the full-text index until it is rebuilt.
        tx.execute_batch("INSERT INTO chunks(chunks) VALUES('rebuild'); PRAGMA user_version=0;")
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        c.execute_batch("VACUUM").map_err(|e| e.to_string())?;
        // A blocked checkpoint is reported in its result row, not as an error.
        let blocked: i64 = c
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if blocked != 0 {
            return Err("The project index is being read; old text is still in its files.".into());
        }
        c.execute_batch("PRAGMA user_version=1")
            .map_err(|e| e.to_string())
    }

    /// Bring the index up to date with `folder`: new and changed files are read again,
    /// unchanged ones (same mtime and size) are kept, and deleted ones are dropped.
    /// Nothing is written unless `still_set` confirms, under the lock, that `folder` is still
    /// the profile's folder.
    pub fn refresh(
        &self,
        profile: &str,
        folder: &Path,
        still_set: impl FnOnce() -> Result<bool, String>,
    ) -> Result<Stats, String> {
        if !folder.is_dir() {
            return Err("The project folder is missing.".into());
        }
        let _working = WORKING
            .try_lock_for(Duration::from_secs(60))
            .ok_or("The project index is busy.")?;
        if !still_set()? {
            return Err("The project folder was changed.".into());
        }
        let folder_text = folder.to_string_lossy().into_owned();
        let mut c = self.connection()?;
        // Take the write lock first: a deferred read-then-write fails at once ("database is
        // locked") when another scan commits in between, instead of waiting its turn.
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let known_folder: Option<String> = tx
            .query_row(
                "SELECT folder FROM scans WHERE profile=?1",
                [profile],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if known_folder.as_deref() != Some(folder_text.as_str()) {
            for table in ["files", "chunks"] {
                tx.execute(&format!("DELETE FROM {table} WHERE profile=?1"), [profile])
                    .map_err(|e| e.to_string())?;
            }
            if known_folder.is_some() {
                tx.execute_batch("PRAGMA user_version=0")
                    .map_err(|e| e.to_string())?;
            }
        }
        let mut known: HashMap<String, (i64, i64, i64)> = HashMap::new();
        {
            let mut s = tx
                .prepare("SELECT path,mtime,size,bytes FROM files WHERE profile=?1")
                .map_err(|e| e.to_string())?;
            let rows = s
                .query_map([profile], |r| {
                    Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (path, v) = row.map_err(|e| e.to_string())?;
                known.insert(path, v);
            }
        }
        let mut seen = HashSet::new();
        let mut total = 0usize;
        let mut partial = false;
        // In a repository, its ignore files count up to its root. The crate only sees that root with
        // `require_git`; without it, it would go on and apply `~/.gitignore` too.
        let in_repo = folder.ancestors().any(|p| p.join(".git").exists());
        let walker = ignore::WalkBuilder::new(folder)
            .hidden(true)
            .ignore(true)
            .git_ignore(true)
            .git_exclude(true)
            .git_global(false)
            .parents(in_repo)
            .require_git(in_repo)
            .follow_links(false)
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                if e.file_type().is_some_and(|t| t.is_dir()) {
                    e.depth() == 0 || !(SKIP_DIRS.contains(&name.as_ref()) || is_secret(&name))
                } else {
                    !is_secret(&name)
                }
            })
            .build();
        for entry in walker {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(kind) = kind(&name) else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            let limit = if kind == Kind::Pdf {
                MAX_PDF_FILE
            } else {
                MAX_TEXT_FILE
            };
            if meta.len() > limit {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(folder) else {
                continue;
            };
            let rel = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if seen.len() >= MAX_FILES {
                partial = true;
                break;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i64);
            let size = meta.len() as i64;
            if let Some(&(m, s, bytes)) = known.get(&rel)
                && m == mtime
                && s == size
            {
                if total + bytes as usize > MAX_TEXT_BYTES {
                    partial = true;
                    break;
                }
                total += bytes as usize;
                seen.insert(rel);
                continue;
            }
            let Some(text) = read_text(entry.path(), kind) else {
                continue;
            };
            if total + text.len() > MAX_TEXT_BYTES {
                partial = true;
                break;
            }
            total += text.len();
            tx.execute(
                "DELETE FROM chunks WHERE profile=?1 AND path=?2",
                params![profile, rel],
            )
            .map_err(|e| e.to_string())?;
            for (first, last, body) in chunks(&text) {
                tx.execute(
                    "INSERT INTO chunks(profile,path,first,last,body) VALUES(?1,?2,?3,?4,?5)",
                    params![profile, rel, first as i64, last as i64, body],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO files(profile,path,mtime,size,bytes) VALUES(?1,?2,?3,?4,?5)",
                params![profile, rel, mtime, size, text.len() as i64],
            )
            .map_err(|e| e.to_string())?;
            seen.insert(rel);
        }
        // Files not met again are gone, ignored now, or past a cap: none stays searchable.
        for path in known.keys().filter(|p| !seen.contains(*p)) {
            for table in ["files", "chunks"] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE profile=?1 AND path=?2"),
                    params![profile, path],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        let stats = Stats {
            files: seen.len(),
            partial,
            indexed_at: std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
        };
        tx.execute(
            "INSERT OR REPLACE INTO scans(profile,folder,files,partial,indexed_at) VALUES(?1,?2,?3,?4,?5)",
            params![profile, folder_text, stats.files as i64, stats.partial, stats.indexed_at],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(stats)
    }

    /// The best chunks for `words`, most relevant first, together at most `budget` characters.
    /// None until the last finished scan of the profile is one of `folder`.
    pub fn search(
        &self,
        profile: &str,
        folder: &str,
        words: &[String],
        budget: usize,
    ) -> Result<Vec<Chunk>, String> {
        let terms: Vec<String> = words
            .iter()
            // The tokenizer splits on punctuation, so `err_x_42` is searched as the phrase "err x 42".
            .map(|w| {
                w.split(|c: char| !c.is_alphanumeric())
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|w| !w.is_empty())
            .map(|w| format!("\"{w}\""))
            .collect();
        if terms.is_empty() || budget == 0 {
            return Ok(Vec::new());
        }
        let c = self.connection()?;
        let mut s = c
            .prepare(
                "SELECT path,first,last,body FROM chunks
                 WHERE chunks MATCH ?1 AND profile=?2
                   AND EXISTS (SELECT 1 FROM scans WHERE profile=?2 AND folder=?4)
                 ORDER BY bm25(chunks) LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;
        let rows = s
            .query_map(
                params![terms.join(" OR "), profile, SEARCH_ROWS as i64, folder],
                |r| {
                    Ok(Chunk {
                        path: r.get(0)?,
                        lines: (r.get::<_, i64>(1)? as usize, r.get::<_, i64>(2)? as usize),
                        text: r.get(3)?,
                    })
                },
            )
            .map_err(|e| e.to_string())?;
        let mut left = budget;
        let mut found = Vec::new();
        for row in rows {
            let chunk = row.map_err(|e| e.to_string())?;
            let len = chunk.text.chars().count();
            if len <= left {
                left -= len;
                found.push(chunk);
            }
        }
        Ok(found)
    }
}

impl Index {
    /// An indexed file's text in line order from `from_line` (1-based), at most `max_chars`
    /// characters, without the first `skip` pieces found there: all pieces of a long line share
    /// its number. Only paths the last scan of `folder` kept are readable, so secrets, ignored,
    /// oversize and outside files and those of a former folder never are.
    pub fn read(
        &self,
        profile: &str,
        folder: &str,
        path: &str,
        from_line: usize,
        skip: usize,
        max_chars: usize,
    ) -> Result<Option<Page>, String> {
        let mut c = self.connection()?;
        // One view for both queries: a scan may finish in between.
        let tx = c.transaction().map_err(|e| e.to_string())?;
        let known: bool = tx
            .query_row(
                "SELECT COUNT(*) > 0 FROM files WHERE profile=?1 AND path=?2
                   AND EXISTS (SELECT 1 FROM scans WHERE profile=?1 AND folder=?3)",
                params![profile, path, folder],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !known {
            return Ok(None);
        }
        let mut s = tx
            .prepare(
                "SELECT first,last,body FROM chunks WHERE profile=?1 AND path=?2 AND last>=?3
                 ORDER BY first, rowid",
            )
            .map_err(|e| e.to_string())?;
        let rows = s
            .query_map(params![profile, path, from_line as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)? as usize,
                    r.get::<_, i64>(1)? as usize,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut page = Page {
            text: String::new(),
            first: None,
            next: None,
        };
        let mut len = 0;
        let mut before = Vec::new();
        for row in rows {
            let (first, last, body) = row.map_err(|e| e.to_string())?;
            if before.len() < skip {
                before.push(last);
                continue;
            }
            let n = body.chars().count();
            if len > 0 && len + n > max_chars {
                let skip = before.iter().filter(|last| **last >= first).count();
                page.next = Some((first, skip));
                break;
            }
            page.first.get_or_insert(first);
            page.text.extend(body.chars().take(max_chars - len));
            len += n.min(max_chars - len);
            before.push(last);
        }
        Ok(Some(page))
    }
}

/// A file's text, or None for binary, unreadable or empty files.
fn read_text(path: &Path, kind: Kind) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_PDF_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = match kind {
        // pdf-extract panics on some malformed files; a bad PDF is skipped, not fatal.
        Kind::Pdf => std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(&bytes))
            .ok()?
            .ok()?,
        Kind::Text => {
            if bytes[..bytes.len().min(8192)].contains(&0) {
                return None;
            }
            String::from_utf8(bytes).ok()?
        }
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Cut text into chunks of at most `CHUNK_CHARS` characters on line breaks; a longer
/// line is cut by characters. Yields (first line, last line, text), lines 1-based.
fn chunks(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut body = String::new();
    let mut len = 0;
    let mut first = 1;
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let mut rest: Vec<char> = line.chars().collect();
        rest.push('\n');
        while !rest.is_empty() {
            if len == CHUNK_CHARS {
                out.push((first, n, std::mem::take(&mut body)));
                len = 0;
                first = n;
            }
            if len > 0 && len + rest.len() > CHUNK_CHARS && rest.len() <= CHUNK_CHARS {
                out.push((first, n - 1, std::mem::take(&mut body)));
                len = 0;
                first = n;
            }
            let take = rest.len().min(CHUNK_CHARS - len);
            body.extend(rest.drain(..take));
            len += take;
        }
    }
    if !body.trim().is_empty() {
        out.push((first, text.lines().count().max(first), body));
    }
    out.retain(|(_, _, b)| !b.trim().is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("nm-project-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn write(&self, rel: &str, text: &[u8]) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn setup() -> (Temp, Temp, Index) {
        let folder = Temp::new();
        let store = Temp::new();
        let index = Index::open(&store.0.join("index.sqlite")).unwrap();
        (folder, store, index)
    }

    fn scan(index: &Index, profile: &str, folder: &Path) -> Result<Stats, String> {
        index.refresh(profile, folder, || Ok(true))
    }

    /// Whether the index file or its `-wal` file holds `word`.
    fn on_disk(store: &Temp, word: &str) -> bool {
        ["index.sqlite", "index.sqlite-wal"].iter().any(|name| {
            std::fs::read(store.0.join(name))
                .unwrap_or_default()
                .windows(word.len())
                .any(|w| w == word.as_bytes())
        })
    }

    fn mark(index: &Index) -> i64 {
        index
            .connection()
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    }

    fn keep(profiles: &[&str]) -> Result<HashSet<String>, String> {
        Ok(profiles.iter().map(|p| (*p).to_owned()).collect())
    }

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| (*s).to_owned()).collect()
    }

    fn paths(index: &Index, folder: &Path, word: &str) -> Vec<String> {
        let mut p: Vec<_> = index
            .search("p", &folder.to_string_lossy(), &words(&[word]), 100_000)
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect();
        p.sort();
        p.dedup();
        p
    }

    #[test]
    fn secrets_are_named_and_never_read() {
        for name in [
            ".env",
            ".env.local",
            ".envrc",
            "server.pem",
            "tls.key",
            "cert.p12",
            "cert.pfx",
            "vault.kdbx",
            "id_rsa",
            "id_rsa.pub",
            "id_ed25519",
            ".netrc",
            ".npmrc",
            ".pypirc",
            "aws_credentials.json",
            "client_secret.json",
            "Secrets.yaml",
        ] {
            assert!(is_secret(name), "{name}");
        }
        for name in ["README.md", "main.rs", "keyboard.md", "environment.md"] {
            assert!(!is_secret(name), "{name}");
        }
        let (folder, _store, index) = setup();
        folder.write("notes.md", b"zebrafish appears here");
        folder.write("secrets.yaml", b"zebrafish token");
        folder.write("tls.key", b"zebrafish key");
        folder.write("config/credentials.json", b"{\"zebrafish\": 1}");
        folder.write(".ssh/config", b"zebrafish host");
        folder.write("deploy/.aws/config.toml", b"zebrafish = 1");
        scan(&index, "p", &folder.0).unwrap();
        assert_eq!(paths(&index, &folder.0, "zebrafish"), ["notes.md"]);
    }

    /// Index every file, as a scan before the rules in question did.
    fn index_before(index: &Index, folder: &Path, rels: &[&str]) {
        let c = index.connection().unwrap();
        let text = folder.to_string_lossy();
        c.execute(
            "INSERT OR REPLACE INTO scans(profile,folder,files,partial,indexed_at) VALUES('p',?1,1,0,0)",
            [&text],
        )
        .unwrap();
        for rel in rels {
            c.execute(
                "INSERT INTO files(profile,path,mtime,size,bytes) VALUES('p',?1,0,0,0)",
                [rel],
            )
            .unwrap();
            c.execute(
                "INSERT INTO chunks(profile,path,first,last,body) VALUES('p',?1,1,1,'numbat')",
                [rel],
            )
            .unwrap();
        }
    }

    #[test]
    fn secret_folders_are_not_indexed_and_earlier_rows_go() {
        let (outer, _store, index) = setup();
        // The chosen folder may have any name: only folders inside it are refused.
        let folder = outer.0.join("secrets");
        outer.write("secrets/notes.md", b"numbat");
        outer.write("secrets/secrets/prod.yaml", b"numbat");
        outer.write("secrets/deploy/credentials/aws.json", b"\"numbat\"");
        let earlier = ["secrets/prod.yaml", "deploy/credentials/aws.json"];
        index_before(&index, &folder, &earlier);
        assert_eq!(paths(&index, &folder, "numbat").len(), 2);
        scan(&index, "p", &folder).unwrap();
        assert_eq!(paths(&index, &folder, "numbat"), ["notes.md"]);
    }

    #[test]
    fn a_repository_s_own_ignore_file_counts_in_a_subfolder() {
        let (outer, _store, index) = setup();
        // Above the repository root: must not count, or `*` would empty the index.
        outer.write(".gitignore", b"*\n");
        outer.write("repo/.git/HEAD", b"ref: refs/heads/main\n");
        outer.write("repo/.gitignore", b"local-*.json\n/app/private/\nnotes/\n");
        outer.write("repo/app/main.md", b"numbat");
        outer.write("repo/app/local-config.json", b"\"numbat\"");
        outer.write("repo/app/private/plan.md", b"numbat");
        outer.write("repo/notes/plan.md", b"numbat");
        outer.write("repo/notes/local-config.json", b"\"numbat\"");
        let app = outer.0.join("repo/app");
        index_before(&index, &app, &["local-config.json", "private/plan.md"]);
        scan(&index, "p", &app).unwrap();
        assert_eq!(paths(&index, &app, "numbat"), ["main.md"]);
        // A folder that is itself ignored was chosen on purpose; rules inside it still count.
        scan(&index, "p", &outer.0.join("repo/notes")).unwrap();
        assert_eq!(
            paths(&index, &outer.0.join("repo/notes"), "numbat"),
            ["plan.md"]
        );
    }

    #[test]
    fn a_worktree_counts_as_a_repository_and_a_plain_folder_does_not() {
        let (outer, _store, index) = setup();
        outer.write(".gitignore", b"*.md\n");
        outer.write("tree/.git", b"gitdir: /elsewhere\n");
        outer.write("tree/.gitignore", b"draft.md\n");
        outer.write("tree/docs/draft.md", b"numbat");
        outer.write("tree/docs/guide.md", b"numbat");
        scan(&index, "p", &outer.0.join("tree/docs")).unwrap();
        assert_eq!(
            paths(&index, &outer.0.join("tree/docs"), "numbat"),
            ["guide.md"]
        );
        outer.write("plain/docs/.gitignore", b"draft.md\n");
        outer.write("plain/docs/draft.md", b"numbat");
        outer.write("plain/docs/guide.md", b"numbat");
        scan(&index, "p", &outer.0.join("plain/docs")).unwrap();
        assert_eq!(
            paths(&index, &outer.0.join("plain/docs"), "numbat"),
            ["guide.md"]
        );
    }

    #[test]
    fn ignore_rules_skip_lists_binaries_and_types() {
        let (folder, _store, index) = setup();
        folder.write(".gitignore", b"generated/\n*.log.md\n");
        folder.write("docs/guide.md", b"quokka guide");
        folder.write("generated/out.md", b"quokka generated");
        folder.write("trace.log.md", b"quokka log");
        folder.write("target/debug/x.rs", b"quokka build");
        folder.write("node_modules/a/index.js", b"quokka module");
        folder.write("src/nul.rs", b"quokka\0binary");
        folder.write("image.png", b"quokka png");
        folder.write(".hidden/a.md", b"quokka hidden");
        folder.write("Makefile", b"quokka:\n\ttrue\n");
        scan(&index, "p", &folder.0).unwrap();
        assert_eq!(
            paths(&index, &folder.0, "quokka"),
            ["Makefile", "docs/guide.md"]
        );
    }

    #[test]
    fn caps_mark_the_scan_partial() {
        let (folder, _store, index) = setup();
        folder.write("big.md", &vec![b'a'; (MAX_TEXT_FILE + 1) as usize]);
        folder.write("small.md", b"okapi");
        let stats = scan(&index, "p", &folder.0).unwrap();
        assert_eq!((stats.files, stats.partial), (1, false));
        for i in 0..=MAX_FILES {
            folder.write(&format!("many/{i}.txt"), b"x");
        }
        let stats = scan(&index, "p", &folder.0).unwrap();
        assert!(stats.partial);
        assert_eq!(stats.files, MAX_FILES);
        assert_eq!(
            index.stats("p", &folder.0.to_string_lossy()).unwrap(),
            Some(stats)
        );
    }

    #[test]
    fn edits_and_deletions_are_picked_up() {
        let (folder, _store, index) = setup();
        folder.write("a.md", b"alpha narwhal");
        folder.write("b.md", b"beta narwhal");
        scan(&index, "p", &folder.0).unwrap();
        assert_eq!(paths(&index, &folder.0, "narwhal"), ["a.md", "b.md"]);
        // A different size makes the change visible even within one mtime tick.
        folder.write("a.md", b"alpha walrus, edited");
        std::fs::remove_file(folder.0.join("b.md")).unwrap();
        let stats = scan(&index, "p", &folder.0).unwrap();
        assert_eq!(stats.files, 1);
        assert!(paths(&index, &folder.0, "narwhal").is_empty());
        assert_eq!(paths(&index, &folder.0, "walrus"), ["a.md"]);
        // Another folder for the same profile replaces the old contents.
        let other = Temp::new();
        other.write("c.md", b"gamma");
        scan(&index, "p", &other.0).unwrap();
        assert!(paths(&index, &other.0, "walrus").is_empty());
        index.clean(|| keep(&[])).unwrap();
        assert!(paths(&index, &other.0, "gamma").is_empty());
    }

    #[test]
    fn search_finds_an_error_with_its_path_within_budget() {
        let (folder, _store, index) = setup();
        folder.write(
            "docs/runbook.md",
            b"# Runbook\n\nIf you see ERR_FLUX_CAPACITOR_42 restart the relay.\n",
        );
        for i in 0..20 {
            folder.write(&format!("notes/{i}.md"), "relay ".repeat(200).as_bytes());
        }
        scan(&index, "p", &folder.0).unwrap();
        let at = &folder.0.to_string_lossy();
        let hits = index
            .search("p", at, &words(&["err_flux_capacitor_42"]), 10_000)
            .unwrap();
        assert_eq!(hits[0].path, "docs/runbook.md");
        assert_eq!(hits[0].lines, (1, 3));
        assert!(hits[0].text.contains("ERR_FLUX_CAPACITOR_42"));
        for budget in [0, 500, 3_000] {
            let found = index.search("p", at, &words(&["relay"]), budget).unwrap();
            assert!(found.iter().map(|c| c.text.chars().count()).sum::<usize>() <= budget);
        }
        // Another profile sees nothing.
        assert!(
            index
                .search("q", at, &words(&["relay"]), 10_000)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn search_answers_while_a_scan_is_writing() {
        let (folder, _store, index) = setup();
        folder.write("a.md", b"pangolin");
        scan(&index, "p", &folder.0).unwrap();
        let mut writer = index.connection().unwrap();
        let tx = writer.transaction().unwrap();
        tx.execute(
            "INSERT INTO chunks(profile,path,first,last,body) VALUES('p','b.md',1,1,'pangolin two')",
            [],
        )
        .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(paths(&index, &folder.0, "pangolin"), ["a.md"]);
        assert!(started.elapsed() < Duration::from_secs(1));
        tx.commit().unwrap();
    }

    #[test]
    fn two_scans_at_once_wait_for_each_other() {
        let (folder, _store, index) = setup();
        for i in 0..200 {
            folder.write(&format!("d/{i}.md"), format!("tapir {i}").as_bytes());
        }
        let index = std::sync::Arc::new(index);
        let scans: Vec<_> = (0..4)
            .map(|_| {
                let (index, path) = (index.clone(), folder.0.clone());
                std::thread::spawn(move || scan(&index, "p", &path))
            })
            .collect();
        for scan in scans {
            assert_eq!(scan.join().unwrap().unwrap().files, 200);
        }
    }

    #[test]
    fn clean_removes_the_text_of_a_profile_that_is_gone() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        let other = Temp::new();
        other.write("b.md", b"wallaby");
        scan(&index, "gone", &folder.0).unwrap();
        scan(&index, "p", &other.0).unwrap();
        assert!(on_disk(&store, "numbat"));
        index.clean(|| keep(&["p"])).unwrap();
        assert!(!on_disk(&store, "numbat"));
        assert_eq!(paths(&index, &other.0, "wallaby"), ["b.md"]);
        assert_eq!(mark(&index), 1);
    }

    #[test]
    fn clean_removes_remains_of_rows_deleted_earlier() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        folder.write("b.md", b"wallaby");
        scan(&index, "p", &folder.0).unwrap();
        index
            .connection()
            .unwrap()
            .execute_batch(
                "DELETE FROM chunks WHERE path='a.md'; DELETE FROM files WHERE path='a.md';",
            )
            .unwrap();
        assert!(paths(&index, &folder.0, "numbat").is_empty());
        assert!(on_disk(&store, "numbat"));
        assert_eq!(mark(&index), 0);
        index.clean(|| keep(&["p"])).unwrap();
        assert!(!on_disk(&store, "numbat"));
        assert_eq!(paths(&index, &folder.0, "wallaby"), ["b.md"]);
        assert_eq!(mark(&index), 1);
    }

    #[test]
    fn clean_removes_nothing_when_the_profiles_cannot_be_read() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        scan(&index, "p", &folder.0).unwrap();
        assert!(on_disk(&store, "numbat"));
        assert_eq!(index.clean(|| Err("no".into())), Err("no".into()));
        assert_eq!(paths(&index, &folder.0, "numbat"), ["a.md"]);
        assert!(
            index
                .stats("p", &folder.0.to_string_lossy())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_scan_of_a_folder_no_longer_set_writes_nothing() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        scan(&index, "p", &folder.0).unwrap();
        assert!(on_disk(&store, "numbat"));
        let other = Temp::new();
        other.write("b.md", b"wallaby");
        for answer in [Ok(false), Err("unreadable".to_owned())] {
            assert!(index.refresh("p", &other.0, || answer).is_err());
            assert!(!on_disk(&store, "wallaby"));
            assert_eq!(paths(&index, &folder.0, "numbat"), ["a.md"]);
        }
    }

    #[test]
    fn clean_waits_for_a_running_scan_and_removes_its_text() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        scan(&index, "p", &folder.0).unwrap();
        assert!(on_disk(&store, "numbat"));
        folder.write("b.md", b"wallaby");
        let (held, is_held) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let (asked, is_asked) = mpsc::channel();
        std::thread::scope(|s| {
            let running = s.spawn(|| {
                index.refresh("p", &folder.0, move || {
                    held.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok(true)
                })
            });
            is_held.recv().unwrap();
            let cleaning = s.spawn(|| {
                index.clean(move || {
                    asked.send(()).unwrap();
                    keep(&[])
                })
            });
            let early = is_asked.recv_timeout(Duration::from_millis(300));
            go.send(()).unwrap();
            assert_eq!(running.join().unwrap().unwrap().files, 2);
            cleaning.join().unwrap().unwrap();
            assert!(early.is_err(), "clean ran during the scan");
        });
        assert!(paths(&index, &folder.0, "wallaby").is_empty());
        for word in ["numbat", "wallaby"] {
            assert!(!on_disk(&store, word), "{word}");
        }
    }

    #[test]
    fn a_second_clean_removes_what_the_first_still_kept() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        let other = Temp::new();
        other.write("b.md", b"wallaby");
        scan(&index, "p", &folder.0).unwrap();
        scan(&index, "q", &other.0).unwrap();
        assert!(on_disk(&store, "numbat") && on_disk(&store, "wallaby"));
        let kept = &parking_lot::Mutex::new(keep(&["q"]).unwrap());
        let (held, is_held) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        let (asked, is_asked) = mpsc::channel();
        std::thread::scope(|s| {
            let first = s.spawn(|| {
                index.clean(move || {
                    let now = kept.lock().clone();
                    held.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok(now)
                })
            });
            is_held.recv().unwrap();
            kept.lock().clear();
            let second = s.spawn(|| {
                index.clean(move || {
                    asked.send(()).unwrap();
                    Ok(kept.lock().clone())
                })
            });
            let early = is_asked.recv_timeout(Duration::from_millis(300));
            go.send(()).unwrap();
            first.join().unwrap().unwrap();
            second.join().unwrap().unwrap();
            assert!(early.is_err(), "the second clean-up ran during the first");
        });
        for word in ["numbat", "wallaby"] {
            assert!(!on_disk(&store, word), "{word}");
        }
        assert_eq!(mark(&index), 1);
    }

    #[test]
    fn another_folder_leaves_no_text_of_the_first() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        let other = Temp::new();
        other.write("b.md", b"wallaby");
        let (held, is_held) = mpsc::channel();
        let (go, wait) = mpsc::channel::<()>();
        std::thread::scope(|s| {
            let running = s.spawn(|| {
                index.refresh("p", &folder.0, move || {
                    held.send(()).unwrap();
                    wait.recv().unwrap();
                    Ok(true)
                })
            });
            is_held.recv().unwrap();
            // The profile gets folder two here, after the scan of folder one has checked it.
            go.send(()).unwrap();
            running.join().unwrap().unwrap();
        });
        assert!(on_disk(&store, "numbat"));
        // A clean index must be marked again when the folder changes.
        index.clean(|| keep(&["p"])).unwrap();
        scan(&index, "p", &other.0).unwrap();
        index.clean(|| keep(&["p"])).unwrap();
        assert!(!on_disk(&store, "numbat"));
        assert_eq!(paths(&index, &other.0, "wallaby"), ["b.md"]);
    }

    #[test]
    fn clean_fails_while_an_open_read_holds_old_text() {
        let (folder, store, index) = setup();
        folder.write("a.md", b"numbat");
        scan(&index, "p", &folder.0).unwrap();
        assert!(on_disk(&store, "numbat"));
        let reader = index.connection().unwrap();
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM files;")
            .unwrap();
        assert!(index.clean(|| keep(&[])).is_err());
        assert_eq!(mark(&index), 0);
        reader.execute_batch("COMMIT").unwrap();
        index.clean(|| keep(&[])).unwrap();
        assert!(!on_disk(&store, "numbat"));
        assert_eq!(mark(&index), 1);
    }

    #[test]
    fn read_returns_only_indexed_files_in_pages() {
        let (folder, _store, index) = setup();
        let long: String = (1..=400)
            .map(|i| format!("line {i} of the guide\n"))
            .collect();
        folder.write("docs/guide.md", long.as_bytes());
        folder.write(".env", b"TOKEN=x");
        folder.write("ignored.md", b"x");
        folder.write(".gitignore", b"ignored.md\n");
        scan(&index, "p", &folder.0).unwrap();
        let at = &folder.0.to_string_lossy();
        let first = index
            .read("p", at, "docs/guide.md", 1, 0, 3_000)
            .unwrap()
            .unwrap();
        assert!(first.text.starts_with("line 1 of") && first.text.chars().count() <= 3_000);
        let (next, skip) = first.next.expect("more to read");
        let rest = index
            .read("p", at, "docs/guide.md", next, skip, 100_000)
            .unwrap()
            .unwrap();
        assert!(rest.text.contains("line 400 of the guide"));
        for path in [".env", "ignored.md", "missing.md", "../x", "/etc/hostname"] {
            assert_eq!(
                index.read("p", at, path, 1, 0, 1_000).unwrap(),
                None,
                "{path}"
            );
        }
        assert_eq!(
            index.read("q", at, "docs/guide.md", 1, 0, 1_000).unwrap(),
            None
        );
    }

    #[test]
    fn reading_goes_on_inside_a_long_line() {
        let (folder, _store, index) = setup();
        let numbers: String = (0..12_000).map(|i| format!("{i} ")).collect();
        let long = &numbers[..50_000];
        // The second file has a piece that ends exactly at a line break.
        let full = "x".repeat(CHUNK_CHARS - 1);
        for (name, text) in [
            ("a.md", format!("one\ntwo\n{long}\nlast\n")),
            ("b.md", format!("{full}\n{full}\n{long}\nlast\n")),
        ] {
            folder.write(name, text.as_bytes());
            scan(&index, "p", &folder.0).unwrap();
            for max_chars in [CHUNK_CHARS, 20_000] {
                let (mut line, mut skip, mut joined) = (1, 0, String::new());
                let pages = 200_000 / max_chars;
                for page in 1.. {
                    assert!(page <= pages, "{name}: still at line {line}, skip {skip}");
                    let part = index
                        .read(
                            "p",
                            &folder.0.to_string_lossy(),
                            name,
                            line,
                            skip,
                            max_chars,
                        )
                        .unwrap()
                        .unwrap();
                    joined += &part.text;
                    let Some(next) = part.next else { break };
                    (line, skip) = next;
                }
                assert!(joined == text, "{name}: the pages are not the file");
            }
        }
    }

    #[test]
    fn chunks_stay_within_size_and_track_lines() {
        let text = format!("{}\n{}\nshort\n", "a".repeat(1_000), "b".repeat(4_000));
        let parts = chunks(&text);
        assert!(
            parts
                .iter()
                .all(|(_, _, b)| b.chars().count() <= CHUNK_CHARS)
        );
        assert_eq!(parts.first().unwrap().0, 1);
        assert_eq!(parts.last().unwrap().1, 3);
        assert_eq!(
            parts.iter().map(|(_, _, b)| b.as_str()).collect::<String>(),
            text
        );
    }
}
