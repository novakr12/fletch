use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use walkdir::{DirEntry, WalkDir};

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".cache",
    "build",
    "dist",
    "__pycache__",
    ".venv",
    ".cargo",
    ".rustup",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub parent_display: String,
    pub is_dir: bool,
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
    !IGNORED_DIRS.contains(&name.as_ref())
}

fn display_parent(path: &Path) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = parent.strip_prefix(&home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    parent.display().to_string()
}

/// Index files and directories under `roots`, pruning build/cache/VCS and dot
/// directories and stopping once `max_files` entries are collected.
pub fn index_files(roots: &[PathBuf], max_files: usize) -> Vec<FileEntry> {
    if max_files == 0 {
        return Vec::new();
    }

    let mut results = Vec::new();
    let mut seen = HashSet::new();

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(should_descend)
            .filter_map(Result::ok)
        {
            if entry.depth() == 0 {
                continue;
            }
            let path = entry.path().to_path_buf();
            if !seen.insert(path.clone()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            results.push(FileEntry {
                name,
                parent_display: display_parent(&path),
                is_dir: entry.file_type().is_dir(),
                path,
            });
            if results.len() >= max_files {
                return results;
            }
        }
    }

    results
}

/// Open a file or directory with the operating system's default application.
pub fn open_path(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
}

/// Reveal `path` in the system file manager.
pub fn reveal_in_folder(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-R")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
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
}
