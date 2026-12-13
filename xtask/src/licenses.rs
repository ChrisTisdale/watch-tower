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

//! Collects the licenses of the crates in the application, which the License
//! dialog shows.

use serde::Deserialize;
use snafu::{OptionExt, ResultExt, Snafu, ensure};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

#[derive(Debug, Snafu)]
pub enum LicenseError {
    #[snafu(display("Failed to run cargo metadata"))]
    RunCargo { source: std::io::Error },
    #[snafu(display("cargo metadata failed with {status}: {stderr}"))]
    CargoMetadata { status: ExitStatus, stderr: String },
    #[snafu(display("Failed to parse the output of cargo metadata"))]
    ParseMetadata { source: serde_json::Error },
    #[snafu(display("The workspace has no {APPLICATION} package"))]
    NoApplication,
    #[snafu(display("Failed to read {}", path.display()))]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display("Failed to write {}", path.display()))]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[snafu(display(
        "{name} {version} ({license}) comes without a license file; add the text of its license to xtask/licenses"
    ))]
    NoText {
        name: String,
        version: String,
        license: String,
    },
    #[snafu(display("{OUTPUT} is out of date; run `cargo xtask licenses`"))]
    OutOfDate,
}

type Result<T, E = LicenseError> = std::result::Result<T, E>;

/// Writes the licenses, or with `check` fails if the written ones are not
/// those of the current dependencies.
pub fn run(check: bool) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut packages = BTreeMap::new();
    for target in TARGETS {
        for package in application_packages(metadata(&root, target)?)? {
            packages.insert((package.name.clone(), package.version.clone()), package);
        }
    }
    let text = render(&group_by_text(packages.into_values())?);
    let path = root.join(OUTPUT);
    if check {
        let written = fs::read_to_string(&path).with_context(|_| ReadSnafu { path: &path })?;
        ensure!(written == text, OutOfDateSnafu);
        return Ok(());
    }
    fs::write(&path, text).with_context(|_| WriteSnafu { path })
}

const APPLICATION: &str = "watch-tower";
const OUTPUT: &str = "resources/third-party-licenses.md";

/// The platforms the application is built for. Their dependencies differ.
const TARGETS: [&str; 6] = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
    "aarch64-pc-windows-msvc",
    "x86_64-pc-windows-msvc",
];

/// The licenses to use where a crate offers them, shortest first, and what the
/// names of their files contain.
const PREFERRED: [(&str, &str); 2] = [("MIT", "mit"), ("Apache-2.0", "apache")];

/// What the names of license files start with, in lower case, besides
/// `unlicense`, which names a license.
const LICENSE_FILES: [&str; 5] = ["license", "licence", "copying", "copyright", "notice"];

const MIT: &str = include_str!("../licenses/MIT.txt");

/// Used for crates that name their license but don't include its text. Unlike
/// MIT, these have no copyright line to fill in.
const STANDARD_TEXTS: [(&str, &str); 2] = [
    ("Apache-2.0", include_str!("../licenses/Apache-2.0.txt")),
    ("MPL-2.0", include_str!("../licenses/MPL-2.0.txt")),
];

#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Debug, Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    /// Where the crate came from; none for the workspace's own.
    source: Option<String>,
    license: Option<String>,
    license_file: Option<PathBuf>,
    authors: Vec<String>,
    manifest_path: PathBuf,
}

impl Package {
    /// The licenses to choose from, when the crate offers a choice and nothing
    /// else applies.
    fn choices(&self) -> Vec<&str> {
        let license = self.license.as_deref().unwrap_or_default();
        if license.contains(" AND ") {
            return Vec::new();
        }
        license
            .split(" OR ")
            .flat_map(|part| part.split('/'))
            .map(str::trim)
            .collect()
    }

    /// The texts that have to come with the crate. Where there is a choice of
    /// licenses, leaves out those of the licenses not chosen.
    fn texts(&self) -> Result<Vec<String>> {
        let mut files = self.license_files()?;
        let choices = self.choices();
        let preferred = PREFERRED
            .iter()
            .filter(|(id, _)| choices.contains(id))
            .find(|(_, part)| files.iter().any(|path| file_name(path).contains(part)));
        if let Some((_, part)) = preferred {
            files.retain(|path| {
                let name = file_name(path);
                name.contains(part) || is_general_name(&name)
            });
        }
        let mut texts = Vec::new();
        for path in &files {
            let bytes = fs::read(path).with_context(|_| ReadSnafu { path })?;
            let text = clean(&String::from_utf8_lossy(&bytes));
            // A link to a file outside the crate can be packaged as its path.
            if text.contains(char::is_whitespace) {
                texts.push(text);
            }
        }
        if texts.is_empty() {
            texts.push(self.standard_text()?);
        }
        Ok(texts)
    }

    fn license_files(&self) -> Result<Vec<PathBuf>> {
        let dir = self.manifest_path.parent().unwrap_or_else(|| Path::new(""));
        let mut files: Vec<_> = self
            .license_file
            .iter()
            .map(|file| dir.join(file))
            .collect();
        for path in entries(dir)? {
            if !is_license_name(&file_name(&path)) {
                continue;
            }
            if path.is_dir() {
                files.extend(entries(&path)?.into_iter().filter(|path| path.is_file()));
            } else {
                files.push(path);
            }
        }
        files.sort();
        files.dedup();
        Ok(files)
    }

    fn standard_text(&self) -> Result<String> {
        let choices = self.choices();
        if choices.contains(&"MIT") {
            let authors = if self.authors.is_empty() {
                format!("The {} authors", self.name)
            } else {
                self.authors.join(", ")
            };
            return Ok(clean(&MIT.replace("<AUTHORS>", &authors)));
        }
        STANDARD_TEXTS
            .iter()
            .find(|(id, _)| choices.contains(id))
            .map(|(_, text)| clean(text))
            .with_context(|| NoTextSnafu {
                name: &self.name,
                version: &self.version,
                license: self.license.as_deref().unwrap_or("no license"),
            })
    }
}

#[derive(Debug, Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Debug, Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dependency>,
}

#[derive(Debug, Deserialize)]
struct Dependency {
    pkg: String,
    dep_kinds: Vec<DependencyKind>,
}

impl Dependency {
    /// Whether this is more than a build or test dependency.
    fn is_normal(&self) -> bool {
        self.dep_kinds.iter().any(|kind| kind.kind.is_none())
    }
}

#[derive(Debug, Deserialize)]
struct DependencyKind {
    /// `build` or `dev`; none for a normal dependency.
    kind: Option<String>,
}

/// A license text and the crates it came with.
#[derive(Debug)]
struct LicenseText {
    text: String,
    crates: Vec<String>,
}

fn metadata(root: &Path, target: &str) -> Result<Metadata> {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version=1",
            "--locked",
            "--filter-platform",
            target,
        ])
        .current_dir(root)
        .output()
        .context(RunCargoSnafu)?;
    ensure!(
        output.status.success(),
        CargoMetadataSnafu {
            status: output.status,
            stderr: String::from_utf8_lossy(&output.stderr),
        }
    );
    serde_json::from_slice(&output.stdout).context(ParseMetadataSnafu)
}

/// The crates from outside the workspace that the application depends on.
fn application_packages(metadata: Metadata) -> Result<Vec<Package>> {
    let application = metadata
        .packages
        .iter()
        .find(|package| package.source.is_none() && package.name == APPLICATION)
        .context(NoApplicationSnafu)?;
    let nodes: HashMap<_, _> = metadata
        .resolve
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut found = HashSet::new();
    let mut pending = vec![application.id.as_str()];
    while let Some(id) = pending.pop() {
        if !found.insert(id.to_owned()) {
            continue;
        }
        let dependencies = nodes.get(id).into_iter().flat_map(|node| &node.deps);
        pending.extend(
            dependencies
                .filter(|dependency| dependency.is_normal())
                .map(|dependency| dependency.pkg.as_str()),
        );
    }
    Ok(metadata
        .packages
        .into_iter()
        .filter(|package| package.source.is_some() && found.contains(&package.id))
        .collect())
}

fn group_by_text(packages: impl Iterator<Item = Package>) -> Result<Vec<LicenseText>> {
    let mut groups: Vec<LicenseText> = Vec::new();
    let mut indexes = HashMap::new();
    for package in packages {
        // Without the version, so an update only changes the list when it
        // changes a license.
        let name = format!(
            "[{name}](https://crates.io/crates/{name})",
            name = package.name
        );
        for text in package.texts()? {
            // Copies of a license often differ only in how lines are wrapped.
            let key = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let index = *indexes.entry(key).or_insert_with(|| {
                groups.push(LicenseText {
                    text,
                    crates: Vec::new(),
                });
                groups.len() - 1
            });
            let crates = &mut groups[index].crates;
            if crates.last() != Some(&name) {
                crates.push(name.clone());
            }
        }
    }
    Ok(groups)
}

fn render(groups: &[LicenseText]) -> String {
    let mut out = String::from(
        "# Third-party licenses\n\n\
         <!-- Generated by `cargo xtask licenses`. -->\n\n\
         Watch Tower is built with the crates below, each listed above the license it came with. The source \
         code of each crate is on the page its name links to.\n",
    );
    for group in groups {
        let fence = fence(&group.text);
        out.push('\n');
        out.push_str(&group.crates.join(", "));
        out.push_str("\n\n");
        out.push_str(&fence);
        out.push_str("text\n");
        out.push_str(&group.text);
        out.push('\n');
        out.push_str(&fence);
        out.push('\n');
    }
    out
}

/// A code fence longer than any run of backticks in `text`.
fn fence(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    "`".repeat(longest.max(2) + 1)
}

fn clean(text: &str) -> String {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches('\n')
        .to_owned()
}

fn is_license_name(name: &str) -> bool {
    let name = name.trim_start_matches('.');
    (name.starts_with("unlicense") || LICENSE_FILES.iter().any(|prefix| name.starts_with(prefix)))
        && Path::new(name)
            .extension()
            .is_none_or(|extension| extension != "rs")
}

/// Whether a license file doesn't say which license it holds. It may have
/// notices that apply whichever is chosen.
fn is_general_name(name: &str) -> bool {
    Path::new(name)
        .file_stem()
        .is_some_and(|stem| LICENSE_FILES.iter().any(|file| stem == *file))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    fs::read_dir(dir)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect()
        })
        .with_context(|_| ReadSnafu { path: dir })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    /// A crate in `dir` with the files given as names and contents.
    fn package(dir: &Path, license: &str, files: &[(&str, &str)]) -> Package {
        for (name, text) in files {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        Package {
            id: "example".to_owned(),
            name: "example".to_owned(),
            version: "1.0.0".to_owned(),
            source: Some("registry".to_owned()),
            license: Some(license.to_owned()),
            license_file: None,
            authors: vec!["Ada".to_owned()],
            manifest_path: dir.join("Cargo.toml"),
        }
    }

    const BOTH: [(&str, &str); 2] = [("LICENSE-APACHE", "apache text"), ("LICENSE-MIT", "mit text")];

    #[rstest]
    #[case::prefers_mit("MIT OR Apache-2.0", &BOTH, &["mit text"])]
    #[case::old_separator("Apache-2.0/MIT", &BOTH, &["mit text"])]
    #[case::both_apply("MIT AND Apache-2.0", &BOTH, &["apache text", "mit text"])]
    #[case::apache_over_gpl(
        "Apache-2.0 OR GPL-2.0-only",
        &[("LICENSE-APACHE", "apache text"), ("LICENSE-GPL", "gpl text")],
        &["apache text"]
    )]
    #[case::general_notice(
        "MIT OR Apache-2.0",
        &[("LICENSE", "general notice"), BOTH[0], BOTH[1]],
        &["general notice", "mit text"]
    )]
    #[case::hidden_folder("MIT OR Apache-2.0", &[(".licenses/Ada-MIT", "mit text")], &["mit text"])]
    #[case::other_files("ISC", &[("LICENSE", "isc text"), ("license.rs", "some code")], &["isc text"])]
    fn texts_are_those_of_the_license_used(
        #[case] license: &str,
        #[case] files: &[(&str, &str)],
        #[case] expected: &[&str],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let package = package(dir.path(), license, files);
        assert_eq!(package.texts().unwrap(), expected);
    }

    #[rstest]
    #[case::no_file(&[])]
    #[case::link_packaged_as_its_path(&[("LICENSE", "../LICENSE")])]
    fn a_missing_text_is_the_standard_one(#[case] files: &[(&str, &str)]) {
        let dir = tempfile::tempdir().unwrap();
        let texts = package(dir.path(), "MIT", files).texts().unwrap();
        assert_eq!(texts.len(), 1);
        assert!(texts[0].starts_with("MIT License\n\nCopyright (c) Ada\n"));
        assert!(texts[0].contains("THE\nAUTHORS OR COPYRIGHT HOLDERS"));
    }

    #[test]
    fn an_unknown_license_without_a_text_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let result = package(dir.path(), "ISC", &[]).texts();
        assert!(matches!(result, Err(LicenseError::NoText { .. })));
    }

    #[test]
    fn a_fence_is_longer_than_the_backticks_in_the_text() {
        assert_eq!(fence("plain"), "```");
        assert_eq!(fence("a ```` b"), "`````");
    }
}
