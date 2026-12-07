//! Keeps a crate's `src/` a map rather than a pile.
//!
//! The dependency gate says where a crate may point. This rule says how the
//! crate's own source is allowed to look once a reader is inside it:
//!
//! 1. The crate root stays small. A root with dozens of `.rs` files makes the
//!    first screen useless: every feature is equally visible, so nothing is.
//! 2. A crate that has grown several source domains must explain them. `src/`
//!    with two or more subdirectories needs an `AGENTS.md` at the crate root
//!    and a `## 目录` section in its `README.md`; otherwise the directory names
//!    are the only map, and names cannot say what is out of scope.
//!
//! The threshold is deliberately generous. Eight root files is enough for
//! `lib.rs`, `main.rs`, and a handful of genuinely shared modules; it is not a
//! style rule about small crates, which are allowed to stay flat.

use std::fs;
use std::path::Path;

use crate::dirs::has_substance;
use crate::manifest::Crate;
use crate::report::Finding;

/// Root `.rs` files a crate may keep before the directory stops being a map.
const MAX_ROOT_FILES: usize = 8;

/// A crate needs a directory note once `src/` holds this many subdirectories.
const MIN_DOMAINS_FOR_NOTE: usize = 2;

pub fn check(root: &Path, crates: &[Crate]) -> Vec<Finding> {
    let mut findings = Vec::new();

    for krate in crates {
        let src = root.join(&krate.dir).join("src");
        if !src.is_dir() {
            continue;
        }

        let mut root_files = Vec::new();
        let mut subdirs = Vec::new();
        let entries = match fs::read_dir(&src) {
            Ok(entries) => entries,
            Err(err) => {
                findings.push(Finding::error(
                    format!("{}/src", krate.dir),
                    1,
                    "layout.unreadable",
                    format!("cannot read {}: {err}", src.display()),
                ));
                continue;
            }
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                if !name.starts_with('.') {
                    subdirs.push(name);
                }
            } else if name.ends_with(".rs") {
                root_files.push(name);
            }
        }
        root_files.sort();
        subdirs.sort();

        if root_files.len() > MAX_ROOT_FILES {
            findings.push(Finding::error(
                format!("{}/src", krate.dir),
                1,
                "layout.root_files",
                format!(
                    "{} has {} `.rs` files at the crate root (max {MAX_ROOT_FILES}): \
                     group them by feature domain and leave only the entry points and \
                     genuinely shared modules; root files: {}",
                    krate.dir,
                    root_files.len(),
                    root_files.join(", ")
                ),
            ));
        }

        for domain in &subdirs {
            let dir = src.join(domain);
            let has_rust = fs::read_dir(&dir)
                .ok()
                .map(|entries| {
                    entries.flatten().any(|entry| {
                        entry.path().is_file()
                            && entry.path().extension().and_then(|ext| ext.to_str()) == Some("rs")
                    })
                })
                .unwrap_or(false);
            if !has_rust {
                findings.push(Finding::error(
                    format!("{}/src/{domain}", krate.dir),
                    1,
                    "layout.empty_dir",
                    format!(
                        "{}/src/{domain} has no direct `.rs` file; an empty domain directory \
                         is a name without content",
                        krate.dir
                    ),
                ));
            }
        }

        if subdirs.len() < MIN_DOMAINS_FOR_NOTE {
            continue;
        }

        let agents = root.join(&krate.dir).join("AGENTS.md");
        match fs::read_to_string(&agents) {
            Ok(text) if !has_substance(&text) => findings.push(Finding::error(
                format!("{}/AGENTS.md", krate.dir),
                1,
                "layout.agents",
                format!(
                    "{}/AGENTS.md is a placeholder: it needs a heading and a few lines that say \
                     where new files go and which module path they must keep",
                    krate.dir
                ),
            )),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                findings.push(Finding::error(
                    format!("{}/AGENTS.md", krate.dir),
                    1,
                    "layout.agents",
                    format!(
                        "{} has {} source domains under `src/` but no AGENTS.md; a reader sees \
                         the directory names and still cannot tell where a new file belongs",
                        krate.dir,
                        subdirs.len()
                    ),
                ));
            }
            Err(err) => findings.push(Finding::error(
                format!("{}/AGENTS.md", krate.dir),
                1,
                "layout.agents",
                format!("cannot read {}/AGENTS.md: {err}", krate.dir),
            )),
        }

        let readme = root.join(&krate.dir).join("README.md");
        match fs::read_to_string(&readme) {
            Ok(text) if !has_dir_section(&text) => findings.push(Finding::error(
                format!("{}/README.md", krate.dir),
                1,
                "layout.readme_dir",
                format!(
                    "{} has {} source domains under `src/` but its README has no `## 目录` \
                     section; the crate-level boundary is documented, the inside is not",
                    krate.dir,
                    subdirs.len()
                ),
            )),
            Ok(_) => {}
            Err(err) => findings.push(Finding::error(
                format!("{}/README.md", krate.dir),
                1,
                "layout.readme_dir",
                format!("cannot read {}/README.md: {err}", krate.dir),
            )),
        }
    }

    findings
}

fn has_dir_section(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        let Some(title) = trimmed.strip_prefix("## ") else {
            return false;
        };
        title
            .trim()
            .trim_end_matches(['：', ':', '，', ','])
            .eq("目录")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("archcheck-layout-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("crates/demo/src")).expect("create fixture root");
        root
    }

    fn demo() -> Crate {
        Crate {
            dir: "crates/demo".to_string(),
            name: "demo".to_string(),
            deps: Vec::new(),
        }
    }

    fn write(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, body).expect("write fixture");
    }

    fn valid_note() -> &'static str {
        "# demo 目录规则\n\n## 放置\n\n新文件放 `src/feature/`。\n"
    }

    fn valid_readme() -> &'static str {
        "# demo\n\n## 目录\n\n| 目录 | 负责什么 |\n| --- | --- |\n| `src/feature/` | feature |\n"
    }

    #[test]
    fn a_small_flat_crate_passes() {
        let root = scratch("flat");
        write(&root.join("crates/demo/src/lib.rs"), "pub fn demo() {}\n");
        let findings = check(&root, &[demo()]);
        let _ = fs::remove_dir_all(&root);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn too_many_root_files_are_reported() {
        let root = scratch("root-files");
        for index in 0..=MAX_ROOT_FILES {
            write(
                &root.join(format!("crates/demo/src/module{index}.rs")),
                "pub fn demo() {}\n",
            );
        }
        let findings = check(&root, &[demo()]);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "layout.root_files");
    }

    #[test]
    fn a_domain_crate_without_a_note_is_reported() {
        let root = scratch("no-note");
        write(&root.join("crates/demo/src/lib.rs"), "pub mod feature;\n");
        write(
            &root.join("crates/demo/src/feature/mod.rs"),
            "pub fn demo() {}\n",
        );
        write(
            &root.join("crates/demo/src/other/mod.rs"),
            "pub fn demo() {}\n",
        );
        let findings = check(&root, &[demo()]);
        let _ = fs::remove_dir_all(&root);
        assert!(findings.iter().any(|f| f.rule == "layout.agents"));
        assert!(findings.iter().any(|f| f.rule == "layout.readme_dir"));
    }

    #[test]
    fn a_documented_domain_crate_passes() {
        let root = scratch("documented");
        write(&root.join("crates/demo/src/lib.rs"), "pub mod feature;\n");
        write(
            &root.join("crates/demo/src/feature/mod.rs"),
            "pub fn demo() {}\n",
        );
        write(
            &root.join("crates/demo/src/other/mod.rs"),
            "pub fn demo() {}\n",
        );
        write(&root.join("crates/demo/AGENTS.md"), valid_note());
        write(&root.join("crates/demo/README.md"), valid_readme());
        let findings = check(&root, &[demo()]);
        let _ = fs::remove_dir_all(&root);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn an_empty_domain_directory_is_reported() {
        let root = scratch("empty-domain");
        write(&root.join("crates/demo/src/lib.rs"), "pub mod feature;\n");
        fs::create_dir_all(root.join("crates/demo/src/empty")).expect("create empty domain");
        write(&root.join("crates/demo/AGENTS.md"), valid_note());
        write(&root.join("crates/demo/README.md"), valid_readme());
        let findings = check(&root, &[demo()]);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "layout.empty_dir");
    }
}
