//! Filesystem service: path validation, confined writes, hashing, snapshots, diffs.
//! Every path that originates from a model, from Claude Code output or from the UI
//! goes through `validate_rel_path` + `safe_join` before touching disk.

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Directories excluded from hashing and snapshots (dependency/build caches).
/// Generated manifests may not write into them, so they can't hide unapproved code.
pub const IGNORED_DIRS: &[&str] = &[
    ".git", "node_modules", "target", "__pycache__", ".venv", "venv", ".pytest_cache",
    ".mypy_cache", ".next", ".gradle",
];

pub struct Limits {
    pub max_files: usize,
    pub max_file_bytes: usize,
    pub max_total_bytes: usize,
}

pub const DEFAULT_LIMITS: Limits = Limits {
    max_files: 400,
    max_file_bytes: 1024 * 1024,
    max_total_bytes: 16 * 1024 * 1024,
};

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validate an untrusted relative path. Returns it normalised to `/` separators.
pub fn validate_rel_path(raw: &str) -> Result<String> {
    let p = raw.replace('\\', "/");
    if p.is_empty() {
        bail!("empty path");
    }
    if p.len() > 240 {
        bail!("path too long: {raw}");
    }
    if p.starts_with('/') || p.contains(':') {
        bail!("absolute or drive-qualified path not allowed: {raw}");
    }
    if p.chars().any(|c| c.is_control() || "<>\"|?*".contains(c)) {
        bail!("illegal character in path: {raw}");
    }
    let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        bail!("empty path");
    }
    for part in &parts {
        if *part == "." || *part == ".." {
            bail!("path traversal not allowed: {raw}");
        }
        if part.ends_with('.') || part.ends_with(' ') || part.starts_with(' ') {
            bail!("path segment may not start with a space or end with '.' or space: {raw}");
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            bail!("reserved Windows device name: {raw}");
        }
        if IGNORED_DIRS.iter().any(|d| d.eq_ignore_ascii_case(part)) {
            bail!("writing into '{part}' is not allowed: {raw}");
        }
    }
    Ok(parts.join("/"))
}

/// Join a validated relative path onto `root` and prove the result stays inside it,
/// resolving symlinks/junctions of the existing parent directory.
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = validate_rel_path(rel)?;
    let root_c = fs::canonicalize(root).with_context(|| format!("root missing: {}", root.display()))?;
    let target = root_c.join(&rel);
    // Verify each existing ancestor resolves inside the root.
    let mut probe = target.clone();
    while !probe.exists() {
        match probe.parent() {
            Some(p) => probe = p.to_path_buf(),
            None => bail!("cannot resolve {rel}"),
        }
    }
    let probe_c = fs::canonicalize(&probe)?;
    if !probe_c.starts_with(&root_c) {
        bail!("path escapes workspace: {rel}");
    }
    if target.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("path traversal not allowed: {rel}");
    }
    Ok(target)
}

/// Write files into `root` (which must exist). All paths are validated first;
/// nothing is written if any entry is invalid.
pub fn write_files(root: &Path, files: &[(String, String)], limits: &Limits) -> Result<()> {
    check_limits(files, limits)?;
    for (rel, _) in files {
        validate_rel_path(rel)?;
    }
    for (rel, content) in files {
        let target = safe_join(root, rel)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        // Re-check after creating parents (a parent could be a junction).
        let target = safe_join(root, rel)?;
        if target.is_dir() {
            bail!("path conflicts with a directory: {rel}");
        }
        fs::write(&target, content)?;
    }
    Ok(())
}

pub fn check_limits(files: &[(String, String)], limits: &Limits) -> Result<()> {
    if files.len() > limits.max_files {
        bail!("too many files: {} (limit {})", files.len(), limits.max_files);
    }
    let mut total = 0usize;
    for (rel, c) in files {
        if c.len() > limits.max_file_bytes {
            bail!("file too large: {rel} ({} bytes, limit {})", c.len(), limits.max_file_bytes);
        }
        total += c.len();
    }
    if total > limits.max_total_bytes {
        bail!("draft too large: {total} bytes (limit {})", limits.max_total_bytes);
    }
    Ok(())
}

fn is_ignored(name: &str) -> bool {
    IGNORED_DIRS.iter().any(|d| d.eq_ignore_ascii_case(name))
}

/// Relative path -> sha256 of contents, for every regular file (symlinks skipped).
pub fn file_map(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out)?;
    }
    Ok(out)
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        let name = entry.file_name().to_string_lossy().to_string();
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            if !is_ignored(&name) {
                walk(root, &path, out)?;
            }
        } else if ft.is_file() {
            let rel = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
            let bytes = fs::read(&path)?;
            out.insert(rel, hex::encode(Sha256::digest(&bytes)));
        }
    }
    Ok(())
}

/// Content hash of a whole tree: sha256 over sorted "path\0filehash\n" lines.
pub fn tree_hash(map: &BTreeMap<String, String>) -> String {
    let mut h = Sha256::new();
    for (p, fh) in map {
        h.update(p.as_bytes());
        h.update([0u8]);
        h.update(fh.as_bytes());
        h.update(b"\n");
    }
    hex::encode(h.finalize())
}

pub fn hash_dir(root: &Path) -> Result<String> {
    Ok(tree_hash(&file_map(root)?))
}

/// Copy a tree (minus ignored dirs and symlinks) into an empty/new destination.
pub fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for rel in file_map(src)?.keys() {
        let to = dst.join(rel);
        if let Some(p) = to.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(src.join(rel), &to)?;
    }
    Ok(())
}

/// Replace the tracked contents of `workspace` with `snapshot`.
/// Leaves `.git` and ignored cache dirs alone. Callers must preserve a recovery
/// snapshot first if the workspace holds unsaved changes.
pub fn restore_tree(snapshot: &Path, workspace: &Path) -> Result<()> {
    if !snapshot.is_dir() {
        bail!("snapshot missing: {}", snapshot.display());
    }
    for rel in file_map(workspace)?.keys() {
        fs::remove_file(workspace.join(rel))?;
    }
    remove_empty_dirs(workspace)?;
    copy_tree(snapshot, workspace)
}

fn remove_empty_dirs(dir: &Path) -> Result<bool> {
    let mut empty = true;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        let name = entry.file_name().to_string_lossy().to_string();
        if ft.is_dir() && !ft.is_symlink() && !is_ignored(&name) {
            if remove_empty_dirs(&entry.path())? {
                fs::remove_dir(entry.path())?;
            } else {
                empty = false;
            }
        } else {
            empty = false;
        }
    }
    Ok(empty)
}

#[derive(Debug, Serialize, Default, Clone, PartialEq)]
pub struct Diff {
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub removed: Vec<String>,
}

pub fn diff(old: &BTreeMap<String, String>, new: &BTreeMap<String, String>) -> Diff {
    let mut d = Diff::default();
    for (p, h) in new {
        match old.get(p) {
            None => d.added.push(p.clone()),
            Some(oh) if oh != h => d.modified.push(p.clone()),
            _ => {}
        }
    }
    d.removed = old.keys().filter(|p| !new.contains_key(*p)).cloned().collect();
    d
}

#[derive(Debug, Serialize)]
pub struct FileInfo {
    pub path: String,
    pub size: u64,
}

pub fn list_files(root: &Path) -> Result<Vec<FileInfo>> {
    file_map(root)?
        .keys()
        .map(|p| Ok(FileInfo { path: p.clone(), size: fs::metadata(root.join(p))?.len() }))
        .collect()
}

/// Read a file for preview. Path is untrusted (comes from the UI).
pub fn read_preview(root: &Path, rel: &str, max: usize) -> Result<String> {
    let rel = rel.replace('\\', "/");
    // Allow reading files under ignored-name checks? No: same validation as writes,
    // except ignored dirs are never listed anyway.
    let target = safe_join(root, &rel)?;
    let bytes = fs::read(&target).map_err(|e| anyhow!("cannot read {rel}: {e}"))?;
    if bytes.contains(&0) {
        return Ok(format!("[binary file, {} bytes]", bytes.len()));
    }
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(max)]).to_string();
    Ok(if bytes.len() > max { format!("{text}\n\n[... truncated, {} bytes total]", bytes.len()) } else { text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_paths() {
        for bad in [
            "../evil.txt", "a/../../evil", "/etc/passwd", "C:/Windows/x", "C:evil", "\\\\server\\share\\x",
            "a\\..\\..\\b", "", "  ", "con.txt", "src/NUL", "file.txt:stream", "a/./b", ".git/hooks/pre-commit",
            "node_modules/x/index.js", "dir./x", "a/b ", "x?y", "a\0b",
        ] {
            assert!(validate_rel_path(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn accepts_normal_paths() {
        assert_eq!(validate_rel_path("src\\main.rs").unwrap(), "src/main.rs");
        assert_eq!(validate_rel_path("a//b/c.txt").unwrap(), "a/b/c.txt");
        assert!(validate_rel_path(".gitignore").is_ok());
        assert!(validate_rel_path("console.ts").is_ok()); // not a device name
    }

    #[test]
    fn traversal_cannot_write_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("stage");
        fs::create_dir_all(&root).unwrap();
        let files = vec![("ok.txt".to_string(), "fine".to_string()), ("../outside.txt".to_string(), "bad".to_string())];
        assert!(write_files(&root, &files, &DEFAULT_LIMITS).is_err());
        assert!(!tmp.path().join("outside.txt").exists());
        // all-or-nothing: valid file was not written either
        assert!(!root.join("ok.txt").exists());
    }

    #[test]
    fn limits_enforced() {
        let tmp = tempfile::tempdir().unwrap();
        let lim = Limits { max_files: 2, max_file_bytes: 10, max_total_bytes: 15 };
        let too_big = vec![("a".into(), "x".repeat(11))];
        assert!(write_files(tmp.path(), &too_big, &lim).is_err());
        let too_many = vec![("a".into(), "".into()), ("b".into(), "".into()), ("c".into(), "".into())];
        assert!(write_files(tmp.path(), &too_many, &lim).is_err());
        let total = vec![("a".into(), "x".repeat(8)), ("b".into(), "x".repeat(8))];
        assert!(write_files(tmp.path(), &total, &lim).is_err());
    }

    #[test]
    fn hash_snapshot_restore_diff() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        write_files(&ws, &[("a.txt".into(), "1".into()), ("d/b.txt".into(), "2".into())], &DEFAULT_LIMITS).unwrap();
        fs::create_dir_all(ws.join("node_modules/x")).unwrap();
        fs::write(ws.join("node_modules/x/i.js"), "ignored").unwrap();
        let before = file_map(&ws).unwrap();
        assert_eq!(before.len(), 2);
        let h1 = tree_hash(&before);
        let snap = tmp.path().join("snap");
        copy_tree(&ws, &snap).unwrap();
        assert_eq!(hash_dir(&snap).unwrap(), h1);

        fs::write(ws.join("a.txt"), "changed").unwrap();
        fs::write(ws.join("new.txt"), "n").unwrap();
        fs::remove_file(ws.join("d/b.txt")).unwrap();
        let after = file_map(&ws).unwrap();
        assert_ne!(tree_hash(&after), h1);
        let d = diff(&before, &after);
        assert_eq!(d.added, vec!["new.txt"]);
        assert_eq!(d.modified, vec!["a.txt"]);
        assert_eq!(d.removed, vec!["d/b.txt"]);

        restore_tree(&snap, &ws).unwrap();
        assert_eq!(hash_dir(&ws).unwrap(), h1);
        assert!(ws.join("node_modules/x/i.js").exists(), "caches untouched");
    }
}
