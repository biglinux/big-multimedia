//! The documents of the repository name files, headings and tests that exist.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const WORKSPACE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");

/// Where a path in a document may start. The last two are the names
/// docs/architecture.md gives the players' folders.
const STARTS: [(&str, &str); 8] = [
    ("", ""),
    ("", "crates"),
    ("", "crates/foundation"),
    ("", "crates/app"),
    ("", "crates/ui/generic"),
    ("", "crates/ui/media"),
    ("VIDEO/", "crates/big-video-player/src/video/ui"),
    ("AUDIO/", "crates/big-audio-player/src/audio"),
];

fn files(folder: &Path, suffix: &str, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("folder of the repository") {
        let path = entry.expect("entry of the folder").path();
        if path.is_dir() {
            files(&path, suffix, found);
        } else if path.to_string_lossy().ends_with(suffix) {
            found.push(path);
        }
    }
}

fn documents() -> Vec<PathBuf> {
    let workspace = Path::new(WORKSPACE);
    let mut found = vec![
        workspace.join("README.md"),
        workspace.join("CONTRIBUTING.md"),
    ];
    files(&workspace.join("docs"), ".md", &mut found);
    files(&workspace.join("crates"), ".md", &mut found);
    found
}

/// The text of a document without its fenced blocks.
fn prose(document: &Path) -> String {
    let text = std::fs::read_to_string(document).expect("document as text");
    let outside = text.split("```").step_by(2);
    outside.collect()
}

/// The anchor GitHub gives a heading.
fn anchor(heading: &str) -> String {
    let kept = heading.trim_start_matches('#').trim().chars();
    let kept = kept.filter(|letter| letter.is_alphanumeric() || " -_".contains(*letter));
    kept.collect::<String>().to_lowercase().replace(' ', "-")
}

fn spans(text: &str) -> impl Iterator<Item = &str> {
    text.split('`').skip(1).step_by(2)
}

#[test]
fn links_lead_somewhere() {
    let mut broken = Vec::new();
    for document in documents() {
        let text = prose(&document);
        for link in text.split("](").skip(1) {
            let link = link.split(')').next().unwrap();
            if link.contains("://") {
                continue;
            }
            let (path, heading) = link.split_once('#').unwrap_or((link, ""));
            let target = if path.is_empty() {
                document.clone()
            } else {
                document.parent().unwrap().join(path)
            };
            let leads = target.exists()
                && (heading.is_empty()
                    || prose(&target)
                        .lines()
                        .any(|line| line.starts_with('#') && anchor(line) == heading));
            if !leads {
                broken.push(format!("{}: {link}", document.display()));
            }
        }
    }
    assert!(broken.is_empty(), "{broken:#?}");
}

#[test]
fn named_files_and_tests_exist() {
    let workspace = Path::new(WORKSPACE);
    let mut sources = Vec::new();
    files(&workspace.join("crates"), ".rs", &mut sources);
    let functions: BTreeSet<String> = sources
        .iter()
        .flat_map(|source| {
            let text = std::fs::read_to_string(source).unwrap();
            let names = text.split("fn ").skip(1);
            let names = names.map(|rest| rest.split(['(', '<']).next().unwrap().to_owned());
            names.collect::<Vec<_>>()
        })
        .collect();

    let mut missing = Vec::new();
    for name in [
        "CONTRIBUTING.md",
        "docs/architecture.md",
        "docs/persistence-and-recovery.md",
        "docs/widget-lifetimes.md",
    ] {
        let text = prose(&workspace.join(name));
        for span in spans(&text) {
            let is_path = span.contains('/')
                && (span.rsplit('.').next() == Some("rs")
                    || (span.starts_with("crates/") && span.ends_with('/')));
            let is_test = span.matches('_').count() > 2
                && span
                    .chars()
                    .all(|letter| letter.is_ascii_lowercase() || letter == '_');
            let exists = if is_path {
                STARTS.iter().any(|(start, folder)| {
                    let rest = span.strip_prefix(start);
                    rest.is_some_and(|rest| workspace.join(folder).join(rest).exists())
                })
            } else {
                !is_test || functions.contains(span)
            };
            if !exists {
                missing.push(format!("{name}: {span}"));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}
