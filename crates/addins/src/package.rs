//! Unpacking an add-in into a folder of its own: from a folder, a zip, or a lone manifest, within fixed limits, so a
//! hostile package is refused rather than filling the disk or writing outside its folder.

use std::path::{Component, Path, PathBuf};

use crate::manifest::{self, FILE, Manifest, Transport};

/// Most files in one add-in.
pub const MAX_FILES: usize = 2000;
/// Largest file in one add-in, bytes.
pub const MAX_FILE: u64 = 64 << 20;
/// Largest add-in, all its files together, bytes.
pub const MAX_TOTAL: u64 = 256 << 20;
/// Deepest folder in one add-in.
pub const MAX_DEPTH: usize = 16;
/// Largest download (a zip or a manifest), bytes.
pub const MAX_DOWNLOAD: usize = 128 << 20;

/// Whether `bytes` start like a zip.
pub fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

/// A relative path made only of plain names, at most [`MAX_DEPTH`] deep.
fn plain(rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (out.components().count() <= MAX_DEPTH && out.components().count() > 0).then_some(out)
}

/// Copies the add-in folder `from` into the new folder `to`. Links are refused (they could point anywhere).
pub fn copy_folder(from: &Path, to: &Path) -> Result<(), String> {
    let mut files = 0usize;
    let mut total = 0u64;
    let mut todo = vec![(from.to_path_buf(), to.to_path_buf(), 0usize)];
    std::fs::create_dir_all(to).map_err(|e| format!("the add-in's folder can't be made: {e}"))?;
    while let Some((src, dst, depth)) = todo.pop() {
        if depth > MAX_DEPTH {
            return Err(format!("the add-in's folders are nested more than {MAX_DEPTH} deep"));
        }
        let entries = std::fs::read_dir(&src).map_err(|e| format!("{} can't be read: {e}", src.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let meta = std::fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            let target = dst.join(entry.file_name());
            if meta.file_type().is_symlink() {
                return Err(format!("the add-in has a link, {}: links aren't installed", entry.path().display()));
            } else if meta.is_dir() {
                std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
                todo.push((entry.path(), target, depth + 1));
            } else if meta.is_file() {
                files += 1;
                total = total.saturating_add(meta.len());
                check_size(files, meta.len(), total)?;
                std::fs::copy(entry.path(), &target).map_err(|e| format!("{} can't be copied: {e}", entry.path().display()))?;
            }
        }
    }
    Ok(())
}

fn check_size(files: usize, size: u64, total: u64) -> Result<(), String> {
    if files > MAX_FILES {
        return Err(format!("the add-in has more than {MAX_FILES} files"));
    }
    if size > MAX_FILE {
        return Err("the add-in has a file larger than 64 MB".into());
    }
    if total > MAX_TOTAL {
        return Err("the add-in is larger than 256 MB".into());
    }
    Ok(())
}

/// Unpacks a zip into the new folder `to`. Its `addin.json` is at the top, or in its one top folder, and only that
/// folder is unpacked. Names that leave the folder, links and duplicate names refuse the whole zip.
pub fn unzip(bytes: &[u8], to: &Path) -> Result<(), String> {
    let limits = craft_zip::Limits { max_entries: MAX_FILES as u64 * 2, max_total_bytes: MAX_TOTAL };
    let mut zip = craft_zip::Archive::open(bytes, limits).map_err(|e| format!("the add-in's zip can't be read: {e}"))?;
    if zip.has_duplicate_names() || zip.has_traversal_component() {
        return Err("the add-in's zip has names that repeat or leave its folder".into());
    }
    let mut names = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let name = zip.entry_name(i).map_err(|e| e.to_string())?.ok_or("the add-in's zip has a name that leaves its folder")?;
        if zip.entry_is_symlink(i).map_err(|e| e.to_string())? == Some(true) {
            return Err(format!("the add-in's zip has a link, {name}: links aren't installed"));
        }
        names.push(name.replace('\\', "/"));
    }
    let prefix = if names.iter().any(|n| n == FILE) {
        String::new()
    } else {
        let tops: Vec<&String> = names.iter().filter(|n| n.split('/').count() == 2 && n.ends_with(&format!("/{FILE}"))).collect();
        match tops.as_slice() {
            [one] => one.trim_end_matches(FILE).to_string(),
            _ => return Err("the add-in's zip has no addin.json at its top or in its one top folder".into()),
        }
    };
    std::fs::create_dir_all(to).map_err(|e| format!("the add-in's folder can't be made: {e}"))?;
    let (mut files, mut total) = (0usize, 0u64);
    for (i, name) in names.iter().enumerate() {
        let Some(rel) = name.strip_prefix(&prefix).filter(|r| !r.is_empty()) else { continue };
        let Some(rel_path) = plain(rel.trim_end_matches('/')) else { return Err(format!("the add-in's zip has a bad name, {name}")) };
        let target = to.join(&rel_path);
        if zip.entry_is_dir(i).map_err(|e| e.to_string())? == Some(true) || name.ends_with('/') {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        let data =
            zip.read_index(i, MAX_FILE).map_err(|e| format!("{name} can't be unpacked: {e}"))?.ok_or_else(|| format!("{name} can't be unpacked"))?;
        files += 1;
        total = total.saturating_add(data.len() as u64);
        check_size(files, data.len() as u64, total)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&target, data).map_err(|e| format!("{name} can't be written: {e}"))?;
    }
    Ok(())
}

/// Checks the unpacked add-in in `folder`: its manifest, and that its program is there (made runnable when it is
/// inside the folder).
pub fn check(folder: &Path) -> Result<Manifest, String> {
    let m = manifest::read(folder)?;
    if let Transport::Program { program, .. } = &m.transport {
        let path = manifest::resolve_program(folder, program)?;
        #[cfg(unix)]
        if let Ok(root) = folder.canonicalize()
            && path.starts_with(&root)
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).map(|m| m.permissions().mode()).unwrap_or(0o644);
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o755));
        }
        #[cfg(not(unix))]
        let _ = path;
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = craft_zip::Writer::new();
        for (name, data) in entries {
            w.add(name, data, craft_zip::Compression::Deflated).unwrap();
        }
        w.finish().unwrap()
    }

    fn escaping(mut bytes: Vec<u8>) -> Vec<u8> {
        for at in 0..bytes.len().saturating_sub(3) {
            if &bytes[at..at + 3] == b"zz/" {
                bytes[at..at + 3].copy_from_slice(b"../");
            }
        }
        bytes
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wordcraft-addins-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const ENDPOINT: &[u8] = br#"{"id": "z", "name": "Z", "capabilities": ["translate"], "endpoint": "https://a.example.org"}"#;

    /// A zip with its add-in in one top folder unpacks to that folder's files only.
    #[test]
    fn a_zip_in_one_top_folder_unpacks() {
        let to = scratch("zip-top");
        unzip(&zip(&[("z/addin.json", ENDPOINT), ("z/lib/data.txt", b"x"), ("other.txt", b"y")]), &to).unwrap();
        assert!(to.join("lib/data.txt").is_file() && !to.join("other.txt").exists());
        assert!(check(&to).is_ok());
        let _ = std::fs::remove_dir_all(&to);
    }

    /// Zips that escape, have no manifest, or aren't zips are refused without writing outside the folder.
    #[test]
    fn hostile_zips_are_refused() {
        let to = scratch("zip-bad");
        for bad in [
            // The writer refuses `..`, so the name is changed in the finished bytes (local and central headers).
            escaping(zip(&[("addin.json", ENDPOINT), ("zz/escape.txt", b"x")])),
            zip(&[("readme.txt", b"no manifest")]),
            zip(&[("a/addin.json", ENDPOINT), ("b/addin.json", ENDPOINT)]),
            b"PK\x03\x04 not really a zip".to_vec(),
        ] {
            assert!(unzip(&bad, &to).is_err());
        }
        assert!(!to.parent().unwrap().join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(&to);
    }

    /// A program add-in whose program isn't in the package or on the computer is refused.
    #[test]
    fn a_missing_program_is_refused() {
        let to = scratch("zip-prog");
        let m = br#"{"id": "p", "name": "P", "capabilities": ["translate"], "run": {"program": "bin/translate"}}"#;
        unzip(&zip(&[("addin.json", m)]), &to).unwrap();
        assert!(check(&to).is_err_and(|e| e.contains("isn't in its folder")));
        let _ = std::fs::remove_dir_all(&to);
    }
}
