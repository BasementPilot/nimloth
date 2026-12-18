//! What the published crates need besides their code.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n")
}

fn crates() -> Vec<PathBuf> {
    let found: Vec<_> = fs::read_dir(root().join("crates")).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(found.len(), 10);
    found
}

#[test]
fn every_crate_has_the_licenses() {
    for path in crates() {
        for license in ["LICENSE-MIT", "LICENSE-APACHE"] {
            assert!(text(&path.join(license)) == text(&root().join(license)), "{}: {license} differs", path.display());
        }
        let notices = path.join("LICENSES");
        if notices.is_dir() {
            for notice in fs::read_dir(notices).unwrap() {
                let notice = notice.unwrap();
                let original = root().join("LICENSES").join(notice.file_name());
                assert!(text(&notice.path()) == text(&original), "{} differs", notice.path().display());
            }
        }
    }
}

#[test]
fn every_crate_is_described() {
    for path in crates() {
        let manifest = text(&path.join("Cargo.toml"));
        for field in ["description", "license", "repository", "readme", "keywords", "categories"] {
            let found = manifest.lines().any(|line| line.starts_with(field));
            assert!(found, "{}: {field} is missing", path.display());
        }
        assert!(text(&path.join("README.md")).contains("## License"), "{}", path.display());
    }
}
