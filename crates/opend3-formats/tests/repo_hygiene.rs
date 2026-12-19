//! Repository IP & asset hygiene test: fail if any copyrighted game file or
//! stray binary capture is accidentally placed inside the repository tree.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN_EXTENSIONS: &[&str] = &[
    "idx", "index", "mpq", "dat", "sno", "app", "scn", "tex", "ani", "wrl", "mrk", "act", "mon",
    "gmb", "pow", "stl", "mat", "sbk", "fsb", "ogv", "sbt", "bik", "dds", "exe", "dll", "so",
    "dylib", "wav", "mp3", "ogg", "ppm", "png", "jpg", "jpeg", "bmp", "webp", "gktex", "od3idx",
    "od3tex", "od3scn", "od3msh", "od3pak", "od3cat", "od3aud", "od3vid", "gzl", "gzla", "nsp",
    "xci", "iso", "vol", "esm", "esp", "bsa",
];

const FORBIDDEN_NAMES: &[&str] = &[".build.info", ".patch.result", ".product.db", "Launcher.db"];

fn scan_dir(root: &Path, dir: &Path, violations: &mut Vec<String>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read directory {}: {e}", dir.display()));

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();

        if name_str == ".git" || name_str == "target" {
            continue;
        }
        if FORBIDDEN_NAMES.contains(&name_str.as_ref()) || name_str.starts_with("data.0") {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            violations.push(format!("forbidden asset file: {}", rel.display()));
            continue;
        }
        if path.is_dir() {
            if matches!(name_str.as_ref(), "Data" | "PackedData" | ".opend3") {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                violations.push(format!("forbidden asset directory: {}", rel.display()));
                continue;
            }
            scan_dir(root, &path, violations);
        } else if path.is_file() {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                let lower = ext.to_ascii_lowercase();
                if FORBIDDEN_EXTENSIONS.contains(&lower.as_str()) {
                    let rel = path.strip_prefix(root).unwrap_or(&path);
                    violations.push(format!(
                        "forbidden asset extension '.{lower}': {}",
                        rel.display()
                    ));
                }
            }
        }
    }
}

#[test]
fn repo_contains_no_copyrighted_game_assets() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root two levels above crates/opend3-formats");
    assert!(repo_root.join("Cargo.toml").is_file());
    let mut violations = Vec::new();
    scan_dir(repo_root, repo_root, &mut violations);
    assert!(
        violations.is_empty(),
        "Repository IP hygiene check failed:\n{}",
        violations.join("\n")
    );
}
