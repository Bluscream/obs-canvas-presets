//! Enforces the 1000-line source file limit. Clippy has no file-length
//! lint, so it lives here and runs with `cargo test`.

// Test code: a failing unwrap is a failing test.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};

const LIMIT: usize = 1000;

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_source_file_exceeds_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["src", "tests"] {
        collect_rust_files(&root.join(dir), &mut files);
    }
    assert!(
        files.iter().any(|f| f.ends_with("src/lib.rs")),
        "no sources found"
    );
    let over: Vec<String> = files
        .iter()
        .filter_map(|path| {
            let lines = fs::read_to_string(path).unwrap().lines().count();
            (lines > LIMIT).then(|| format!("{} — {lines} lines (limit {LIMIT})", path.display()))
        })
        .collect();
    assert!(
        over.is_empty(),
        "files over the size limit:\n{}",
        over.join("\n")
    );
}
