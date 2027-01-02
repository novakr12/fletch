use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "windows"))]
use std::process::Command;
#[cfg(target_os = "windows")]
use std::process::{Command, Stdio};
use walkdir::{DirEntry, WalkDir};

const MAX_INDEX_DEPTH: usize = 8;
const IGNORED_DIRS: &[&str] = &["node_modules", "target", "build", "dist", "__pycache__"];
const FILE_INDEX_CACHE_VERSION: u32 = 1;

/// A directory a walk visited and its modification time (nanoseconds since the
/// Unix epoch).
#[derive(Debug, Serialize, Deserialize)]
struct DirMtime(#[serde(with = "any_path")] PathBuf, u64);

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPath(#[serde(with = "any_path")] PathBuf);

/// Stores paths as plain strings, and the rare path that is not valid Unicode in
/// serde's `OsString` form, because serde refuses to serialize it as a `PathBuf`.
mod any_path {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        match path.to_str() {
            Some(text) => text.serialize(serializer),
            None => path.as_os_str().serialize(serializer),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Text(PathBuf),
            Raw(OsString),
        }
        Ok(match Stored::deserialize(deserializer)? {
            Stored::Text(path) => path,
            Stored::Raw(raw) => raw.into(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    #[serde(with = "any_path")]
    pub path: PathBuf,
    pub parent_display: String,
    pub is_dir: bool,
}

/// On-disk shape of the persistent file index cache. `dir_mtimes` holds the
/// modification time (nanoseconds since the Unix epoch) of every directory that
/// was visited while producing `entries`; if any of them changed the cache is
/// considered stale and the walk is repeated.
#[derive(Debug, Serialize, Deserialize)]
struct FileIndexCache {
    version: u32,
    roots: Vec<StoredPath>,
    max_files: usize,
    dir_mtimes: Vec<DirMtime>,
    entries: Vec<FileEntry>,
}

/// Location of the persistent file index cache.
pub fn file_index_cache_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("fletch")
        .join("file-index.json")
}

/// Deduplicate identical or nested roots so no directory is walked twice.
fn active_roots(roots: &[PathBuf]) -> Vec<&Path> {
    let mut active: Vec<&Path> = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        if active.iter().any(|existing| root.starts_with(existing)) {
            continue;
        }
        active.retain(|existing| !existing.starts_with(root));
        active.push(root.as_path());
    }
    active
}

/// Directory modification time in nanoseconds since the Unix epoch.
fn dir_mtime_nanos(dir: &Path) -> Option<u64> {
    let modified = std::fs::metadata(dir).ok()?.modified().ok()?;
    let elapsed = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(elapsed.as_nanos()).ok()
}

fn read_index_cache(cache_path: &Path) -> Option<FileIndexCache> {
    let raw = std::fs::read(cache_path).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Persist the file index cache. The cached listing mirrors the user's home
/// directory, so on Unix the temporary file is created with `0600` permissions
/// and the atomic rename keeps it out of reach of other local users.
fn write_index_cache(cache_path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    let configure = |opts: &mut OpenOptions| {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    };
    #[cfg(not(unix))]
    let configure = |_opts: &mut OpenOptions| {};

    crate::write_file_atomic_with(cache_path, bytes, configure)
}

/// A cache is fresh only when it was written for the same roots and cap, and
/// every directory it recorded still carries the modification time it saw.
fn cache_is_fresh(cache: &FileIndexCache, roots: &[StoredPath], max_files: usize) -> bool {
    if cache.version != FILE_INDEX_CACHE_VERSION
        || cache.roots.as_slice() != roots
        || cache.max_files != max_files
        || cache.dir_mtimes.is_empty()
    {
        return false;
    }
    for DirMtime(dir, mtime) in &cache.dir_mtimes {
        if dir_mtime_nanos(dir) != Some(*mtime) {
            return false;
        }
    }
    true
}

fn should_descend(entry: &DirEntry) -> bool {
    if entry.depth() == 0 {
        return true;
    }
    if !entry.file_type().is_dir() {
        return true;
    }
    let name = entry.file_name().to_string_lossy();
    if name.starts_with('.') {
        return false;
    }
    #[cfg(windows)]
    {
        !IGNORED_DIRS
            .iter()
            .any(|ignored| ignored.eq_ignore_ascii_case(name.as_ref()))
    }
    #[cfg(not(windows))]
    {
        !IGNORED_DIRS.contains(&name.as_ref())
    }
}

fn display_parent(path: &Path, home: Option<&Path>) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    if let Some(home) = home
        && let Ok(rel) = parent.strip_prefix(home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    parent.display().to_string()
}

/// Index files and directories under `roots`, pruning build/cache/VCS and dot
/// directories, capping depth, and interleaving roots fairly until `max_files`
/// entries are collected.
pub fn index_files(roots: &[PathBuf], max_files: usize) -> Vec<FileEntry> {
    if max_files == 0 {
        return Vec::new();
    }
    walk_files(&active_roots(roots), max_files, false).0
}

/// Return the file index for `roots`, reusing the mtime-validated cache stored
/// at `cache_path` when it still describes the same roots, cap and directory
/// contents. On a miss the walk runs, the cache is rewritten atomically, and
/// the fresh entries are returned. `cache_path` is advisory: any read or write
/// failure simply falls back to walking.
pub fn index_files_cached(
    cache_path: &Path,
    roots: &[PathBuf],
    max_files: usize,
) -> Vec<FileEntry> {
    if max_files == 0 {
        return Vec::new();
    }

    let resolved = active_roots(roots);
    let mut cache_roots: Vec<StoredPath> = Vec::with_capacity(resolved.len());
    for root in &resolved {
        cache_roots.push(StoredPath(root.to_path_buf()));
    }

    if let Some(cached) = read_index_cache(cache_path)
        && cache_is_fresh(&cached, &cache_roots, max_files)
    {
        return cached.entries;
    }

    let (entries, dir_mtimes) = walk_files(&resolved, max_files, true);
    let cache = FileIndexCache {
        version: FILE_INDEX_CACHE_VERSION,
        roots: cache_roots,
        max_files,
        dir_mtimes,
        entries,
    };
    if let Ok(json) = serde_json::to_vec(&cache) {
        let _ = write_index_cache(cache_path, &json);
    }
    cache.entries
}

/// Interleaved walk over `active_roots`. When `record_dir_mtimes` is set, the
/// modification time of every visited directory (including each root) is
/// collected so the result can be cached and later validated.
fn walk_files(
    active_roots: &[&Path],
    max_files: usize,
    record_dir_mtimes: bool,
) -> (Vec<FileEntry>, Vec<DirMtime>) {
    let home = dirs::home_dir();
    let mut results = Vec::new();
    let mut dir_mtimes = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    if record_dir_mtimes {
        for root in active_roots {
            if let Some(mtime) = dir_mtime_nanos(root) {
                dir_mtimes.push(DirMtime(root.to_path_buf(), mtime));
            }
        }
    }

    let mut walkers: Vec<_> = active_roots
        .iter()
        .map(|root| {
            WalkDir::new(root)
                .max_depth(MAX_INDEX_DEPTH)
                .follow_links(false)
                .into_iter()
                .filter_entry(should_descend)
        })
        .collect();

    let dedup_needed = walkers.len() > 1;
    let mut progressed = true;
    while progressed && results.len() < max_files {
        progressed = false;
        for walker in &mut walkers {
            for next in walker.by_ref() {
                let Ok(entry) = next else {
                    continue;
                };
                if entry.depth() == 0 {
                    continue;
                }
                let path = entry.path().to_path_buf();
                let is_dir = entry.file_type().is_dir();
                if is_dir
                    && record_dir_mtimes
                    && let Some(mtime) = dir_mtime_nanos(&path)
                {
                    dir_mtimes.push(DirMtime(path.clone(), mtime));
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                if dedup_needed && !seen.insert(path.clone()) {
                    continue;
                }
                results.push(FileEntry {
                    name,
                    parent_display: display_parent(&path, home.as_deref()),
                    is_dir,
                    path,
                });
                progressed = true;
                break;
            }
            if results.len() >= max_files {
                return (results, dir_mtimes);
            }
        }
    }

    (results, dir_mtimes)
}

/// Open a file or directory with the operating system's default application.
pub fn open_path(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        crate::shell_execute_open(path.as_os_str())
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        cmd.arg(path);
        crate::spawn_detached(cmd)
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(path);
        crate::spawn_detached(cmd)
    }
}

/// Reveal `path` in the system file manager.
pub fn reveal_in_folder(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let escaped = path.display().to_string().replace('"', "\"\"");
        Command::new("explorer")
            .raw_arg(format!("/select,\"{escaped}\""))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        cmd.arg("-R").arg(path);
        crate::spawn_detached(cmd)
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        open_path(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn indexes_files_and_prunes_ignored_dirs() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("fletch-files-test-{}-{nanos}", std::process::id()));
        fs::create_dir_all(root.join("notes")).expect("create notes");
        fs::create_dir_all(root.join("node_modules/pkg")).expect("create node_modules");
        fs::create_dir_all(root.join("target/debug")).expect("create target");
        fs::create_dir_all(root.join(".git/objects")).expect("create .git");
        fs::write(root.join("notes/todo.md"), "hello").expect("write todo");
        fs::write(root.join("node_modules/pkg/index.js"), "x").expect("write nm");
        fs::write(root.join("target/debug/app"), "x").expect("write target");
        fs::write(root.join(".git/objects/abc"), "x").expect("write git");
        fs::write(root.join(".hidden"), "x").expect("write hidden");

        let indexed = index_files(std::slice::from_ref(&root), 100);
        let names: Vec<&str> = indexed.iter().map(|e| e.name.as_str()).collect();
        let _ = fs::remove_dir_all(&root);

        assert!(names.contains(&"notes"));
        assert!(names.contains(&"todo.md"));
        assert!(!names.contains(&"index.js"));
        assert!(!names.contains(&"app"));
        assert!(!names.contains(&"abc"));
        assert!(!names.contains(&".hidden"));
    }

    #[test]
    fn respects_max_files_cap() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root =
            std::env::temp_dir().join(format!("fletch-files-cap-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&root).expect("create root");
        for i in 0..10 {
            fs::write(root.join(format!("file_{i}.txt")), "x").expect("write file");
        }
        let indexed = index_files(std::slice::from_ref(&root), 3);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(indexed.len(), 3);
    }

    /// Build an isolated fixture returning `(base, root, cache_path)`. The cache
    /// lives outside the indexed root so writing it never perturbs the root's
    /// mtime.
    fn cache_fixture(label: &str) -> (PathBuf, PathBuf, PathBuf) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "fletch-files-cache-{label}-{}-{nanos}",
            std::process::id()
        ));
        let root = base.join("root");
        let cache_path = base.join("file-index.json");
        fs::create_dir_all(root.join("notes")).expect("create root");
        fs::write(root.join("notes/todo.md"), "hello").expect("write todo");
        (base, root, cache_path)
    }

    fn read_cache_json(cache_path: &Path) -> serde_json::Value {
        let raw = fs::read(cache_path).expect("read cache");
        serde_json::from_slice(&raw).expect("parse cache")
    }

    #[test]
    fn cached_index_is_written_and_reused_on_second_call() {
        let (base, root, cache_path) = cache_fixture("hit");
        let roots = [root.clone()];

        let first = index_files_cached(&cache_path, &roots, 100);
        assert!(cache_path.is_file(), "first call must write the cache");
        let names: Vec<&str> = first.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"notes"));
        assert!(names.contains(&"todo.md"));

        let cache = read_cache_json(&cache_path);
        assert_eq!(cache["version"], serde_json::json!(1));
        let dir_mtimes = cache["dir_mtimes"].as_array().expect("dir mtimes");
        assert!(!dir_mtimes.is_empty());
        let cached_entries: Vec<FileEntry> =
            serde_json::from_value(cache["entries"].clone()).expect("decode cached entries");
        assert_eq!(cached_entries, first);

        // Overwrite the cached entries with a sentinel while leaving every
        // recorded mtime untouched (the tree itself was not modified). A second
        // call that returns the sentinel proves the walk was skipped entirely.
        let sentinel = FileEntry {
            name: "sentinel.txt".to_string(),
            path: root.join("sentinel.txt"),
            parent_display: "~".to_string(),
            is_dir: false,
        };
        let mut tampered = cache;
        let sentinel_entries = vec![sentinel.clone()];
        tampered["entries"] = serde_json::to_value(sentinel_entries).expect("encode");
        let bytes = serde_json::to_vec(&tampered).expect("encode cache");
        fs::write(&cache_path, bytes).expect("write tampered cache");

        let second = index_files_cached(&cache_path, &roots, 100);
        assert_eq!(second, vec![sentinel]);

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn cache_file_is_only_readable_by_its_owner() {
        use std::os::unix::fs::PermissionsExt;

        let (base, root, cache_path) = cache_fixture("perms");
        let roots = [root.clone()];

        let entries = index_files_cached(&cache_path, &roots, 100);
        assert!(entries.iter().any(|e| e.name == "todo.md"));

        let mode = fs::metadata(&cache_path)
            .expect("cache metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "cache file must not be readable by others");

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn names_that_are_not_utf8_are_cached_too() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let (base, root, cache_path) = cache_fixture("latin1");
        let roots = [root.clone()];
        let odd_dir = root.join(OsStr::from_bytes(b"\xe9t\xe9"));
        fs::create_dir(&odd_dir).expect("create dir");
        fs::write(odd_dir.join(OsStr::from_bytes(b"caf\xe9.txt")), "x").expect("write file");

        let walked = index_files_cached(&cache_path, &roots, 100);
        let cached = read_index_cache(&cache_path);
        let _ = fs::remove_dir_all(&base);

        assert_eq!(walked.len(), 4);
        assert_eq!(cached.expect("cache is written").entries, walked);
    }

    #[test]
    fn stale_cache_is_invalidated_and_new_files_are_picked_up() {
        let (base, root, cache_path) = cache_fixture("stale");
        let roots = [root.clone()];

        let first = index_files_cached(&cache_path, &roots, 100);
        assert!(!first.iter().any(|e| e.name == "fresh.txt"));

        // Force the recorded directory timestamps into the past so the cache is
        // stale regardless of the filesystem's mtime granularity, then add a
        // file that only a fresh walk can see.
        let mut cache = read_cache_json(&cache_path);
        let pairs = cache["dir_mtimes"].as_array_mut().expect("dir mtimes");
        for pair in pairs.iter_mut() {
            let mtime = pair[1].as_u64().expect("mtime");
            pair[1] = serde_json::json!(mtime.saturating_sub(1_000_000_000));
        }
        let bytes = serde_json::to_vec(&cache).expect("encode cache");
        fs::write(&cache_path, bytes).expect("write stale cache");
        fs::write(root.join("fresh.txt"), "new").expect("write fresh file");

        let second = index_files_cached(&cache_path, &roots, 100);
        let names: Vec<&str> = second.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"fresh.txt"));
        assert!(names.contains(&"todo.md"));

        // The refreshed cache must now be valid again: it stores the real
        // directory mtimes and the entries of the fresh walk, so the very next
        // call is served from disk.
        let refreshed = read_cache_json(&cache_path);
        let cached_entries: Vec<FileEntry> =
            serde_json::from_value(refreshed["entries"].clone()).expect("decode cached entries");
        assert_eq!(cached_entries, second);
        let third = index_files_cached(&cache_path, &roots, 100);
        assert_eq!(third, second);

        let _ = fs::remove_dir_all(&base);
    }
}
