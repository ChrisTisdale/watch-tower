/*
 * watch-tower
 * Copyright (C) 2026 Chris Tisdale
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 */

//! Checks that the translation keys used in the sources and the message IDs
//! in the catalogs match.
//!
//! The check lives in the UI because only the UI sees every key, including
//! shortcut names that are built at runtime from the shortcut registry. It
//! reads the Rust sources and the Fluent catalogs of the whole workspace from
//! disk, so it keeps working as code moves between crates.

use crate::commands::registry::{SHORTCUTS, ShortcutDef};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The workspace root: the nearest ancestor whose `Cargo.toml` declares a workspace.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| {
            std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|manifest| manifest.contains("[workspace]"))
        })
        .expect("a workspace Cargo.toml above the crate")
        .to_path_buf()
}

/// Every file under `dir` with `extension`, recursively, skipping build output
/// and hidden folders.
fn files_with_extension(dir: &Path, extension: &str, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_dir() {
            if name != "target" && !name.starts_with('.') {
                files_with_extension(&path, extension, files);
            }
        } else if path.extension().is_some_and(|ext| ext == extension) {
            files.push(path);
        }
    }
}

/// The contents of every Rust source file in the workspace.
fn rust_sources(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    files_with_extension(root, "rs", &mut files);
    files
        .iter()
        .map(|path| std::fs::read_to_string(path).unwrap().replace("\r\n", "\n"))
        .collect()
}

/// Each translation catalog (a `.ftl` file in a `locales` folder) by locale ID.
fn catalogs(root: &Path) -> BTreeMap<String, String> {
    let mut files = Vec::new();
    files_with_extension(root, "ftl", &mut files);
    files
        .iter()
        .filter(|path| {
            path.parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == "locales")
        })
        .map(|path| {
            let locale = path.file_stem().unwrap().to_string_lossy().into_owned();
            (locale, std::fs::read_to_string(path).unwrap())
        })
        .collect()
}

/// The string literals that follow each `call` in `source`, up to
/// `count` of them, across line breaks.
fn literal_args<'a>(source: &'a str, call: &str, count: usize) -> Vec<&'a str> {
    source
        .split(call)
        .skip(1)
        .flat_map(|rest| {
            let mut found = Vec::new();
            let mut rest = rest;
            while found.len() < count {
                let trimmed = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
                let Some(literal) = trimmed.strip_prefix('"') else {
                    break;
                };
                let Some(end) = literal.find('"') else {
                    break;
                };
                found.push(&literal[..end]);
                rest = &literal[end + 1..];
            }
            found
        })
        .collect()
}

/// The message IDs a Fluent catalog defines (terms start with `-` and are skipped).
fn message_ids(source: &str) -> Vec<&str> {
    source
        .lines()
        .filter_map(|line| line.split_once(" ="))
        .map(|(id, _)| id)
        .filter(|id| id.starts_with(|c: char| c.is_ascii_alphabetic()))
        .filter(|id| {
            id.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .collect()
}

#[test]
fn translation_keys_match_the_catalogs() {
    let root = workspace_root();
    let sources = rust_sources(&root);
    let catalogs = catalogs(&root);
    let english_ids = message_ids(catalogs.get("en-US").expect("the English catalog"));
    assert!(
        !english_ids.is_empty(),
        "the English catalog has no messages"
    );
    let translated: Vec<(&String, Vec<&str>)> = catalogs
        .iter()
        .filter(|(locale, _)| *locale != "en-US")
        .map(|(locale, source)| (locale, message_ids(source)))
        .collect();

    for source in &sources {
        // Tests use made-up keys on purpose.
        let source = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or_default();
        let used = ["translate!(", "translate(", "english_text("]
            .into_iter()
            .flat_map(|call| literal_args(source, call, 1))
            .chain(literal_args(source, "SettingDef::new(", 2))
            // Skip text that only looks like a call, as in this test.
            .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        for id in used {
            assert!(english_ids.contains(&id), "missing translation: {id}");
            for (locale, ids) in &translated {
                assert!(ids.contains(&id), "missing {locale} translation: {id}");
            }
        }
    }
    // Shortcut names are keyed by the shortcut's ID at runtime.
    let shortcut_keys: Vec<String> = SHORTCUTS.iter().map(ShortcutDef::label_key).collect();
    for id in &shortcut_keys {
        assert!(
            english_ids.contains(&id.as_str()),
            "missing translation: {id}"
        );
    }
    // Every English message is used, so unused ones get removed.
    let unused: Vec<&str> = english_ids
        .iter()
        .copied()
        .filter(|id| !shortcut_keys.iter().any(|key| key == id))
        .filter(|id| {
            !sources
                .iter()
                .any(|source| source.contains(&format!("\"{id}\"")))
        })
        .collect();
    assert_eq!(unused, Vec::<&str>::new(), "English messages no code uses");
    for (locale, ids) in &translated {
        for id in ids {
            assert!(
                english_ids.contains(id),
                "{locale} has a message English lacks: {id}"
            );
        }
    }
}
