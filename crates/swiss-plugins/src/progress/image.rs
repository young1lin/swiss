/*
 * Copyright 2026 young1lin
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Screenshots of key steps (SPEC §progress.images): what a file must be, where its copy
//! lives, and the disk work done on the blocking pool.
//!
//! An agent names a file; the CLI sends its bytes and the store keeps a copy under
//! `~/.swiss/progress/<project>/<task>/images/`, so the page still shows it after the agent's
//! own file is gone. Only raster formats recognised by their leading bytes are kept: the page
//! serves them back as images, and a file that only claims to be one is refused.

use std::path::{Path, PathBuf};

/// The largest screenshot kept; the upload route lifts the gateway's 2 MiB body limit to this.
pub const IMAGE_MAX: usize = 8 * 1024 * 1024;
/// How many screenshots one task keeps.
pub const IMAGES_MAX: usize = 200;
/// The longest caption kept, in bytes.
pub const CAPTION_MAX: usize = 300;

/// The image's media type and file extension, read from its leading bytes; `None` for anything
/// that is not a PNG, JPEG, GIF or WebP. SVG is never accepted: it is a document that can run.
pub fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

/// A project's folder name: its name with anything a path could misread replaced, else its
/// id, else `project`. Task ids are unique, so two projects sharing a name never share a file.
pub fn folder(project_name: &str, project_id: &str) -> String {
    for raw in [project_name, project_id] {
        let mut out: String = raw
            .trim()
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' })
            .collect();
        out = out.trim_matches(['.', '-']).to_string();
        if out.chars().count() > 64 {
            out = out.chars().take(64).collect::<String>().trim_end_matches(['.', '-']).to_string();
        }
        let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "LPT1", "LPT2", "LPT3"];
        // A device name, or the database's own files, never become a folder.
        if reserved.contains(&out.to_ascii_uppercase().as_str()) || out.to_ascii_lowercase().starts_with("progress.db") {
            out.push_str("-project");
        }
        if !out.is_empty() {
            return out;
        }
    }
    "project".into()
}

/// A step id as it may appear in a file name: digits separated by single dots (`1`, `2.1.3`).
pub fn step_id_ok(step: &str) -> bool {
    !step.is_empty() && step.len() <= 32 && step.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// A stored image's name as the read route accepts it: what [crate::progress::store] wrote,
/// never a path.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && !name.starts_with('.')
        && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// Write `bytes` at `path` unless a file is already there (names carry the content hash, so an
/// existing one holds the same image). Writes a temporary file first, so a reader never sees
/// half an image. True when this call created the file.
pub fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    if path.is_file() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", swiss_core::util::random_hex(6)));
    std::fs::write(&tmp, bytes)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        // Another writer may have landed the same content first.
        if path.is_file() {
            return Ok(false);
        }
        return Err(err);
    }
    Ok(true)
}

/// The file's bytes when it is there and no larger than [IMAGE_MAX].
pub fn read(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() as usize > IMAGE_MAX {
        return None;
    }
    std::fs::read(path).ok()
}

/// Remove the files a deleted task kept, then each folder they leave empty, up to (never
/// including) `root`. Files the store did not write are never touched, and nor is a folder
/// that still holds one.
pub fn remove_kept(root: &Path, files: &[PathBuf]) {
    for file in files {
        let _ = std::fs::remove_file(file);
        let mut dir = file.parent();
        while let Some(d) = dir {
            if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
                break;
            }
            dir = d.parent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_raster_images_are_recognised_by_their_leading_bytes() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n rest"), Some(("image/png", "png")));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(("image/jpeg", "jpg")));
        assert_eq!(sniff(b"GIF89a..."), Some(("image/gif", "gif")));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(("image/webp", "webp")));
        assert_eq!(sniff(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
        assert_eq!(sniff(b"-----BEGIN OPENSSH PRIVATE KEY-----"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn a_project_folder_never_escapes_its_parent() {
        assert_eq!(folder("dsh-remote-computer", "p-1"), "dsh-remote-computer");
        assert_eq!(folder("../../etc", "p-1"), "etc");
        assert_eq!(folder("a/b\\c:d", "p-1"), "a-b-c-d");
        assert_eq!(folder("英语学习", "p-1"), "英语学习");
        assert_eq!(folder("...", "p-9"), "p-9");
        assert_eq!(folder("", ""), "project");
        assert_eq!(folder("con", "p"), "con-project");
        assert_eq!(folder("progress.db", "p"), "progress.db-project");
        assert!(folder(&"x".repeat(200), "p").chars().count() <= 64);
    }

    #[test]
    fn step_ids_and_stored_names_are_plain_tokens() {
        assert!(step_id_ok("1") && step_id_ok("2.1.3"));
        assert!(!step_id_ok("") && !step_id_ok("1..2") && !step_id_ok("../1") && !step_id_ok("1."));
        assert!(name_ok("1.5-0123456789ab.png"));
        assert!(!name_ok("../x.png") && !name_ok("a/b.png") && !name_ok(".hidden") && !name_ok("a\\b.png"));
    }
}
