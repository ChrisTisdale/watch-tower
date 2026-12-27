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

//! Collects the licenses of the fonts and crates in the application, which the
//! License dialog shows.

use crate::WORKSPACE_ROOT;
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
    #[snafu(display("Can't tell which license {name} {version} ({license}) comes with; add its license to LICENSES"))]
    UnknownLicense {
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
    let root = Path::new(WORKSPACE_ROOT);
    let mut packages = BTreeMap::new();
    for target in TARGETS {
        for package in application_packages(metadata(root, target)?)? {
            packages.insert((package.name.clone(), package.version.clone()), package);
        }
    }

    let text = render(&sections(packages.into_values())?);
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
/// MIT, these don't need a copyright line.
const STANDARD_TEXTS: [(&str, &str); 2] = [
    ("Apache-2.0", include_str!("../licenses/Apache-2.0.txt")),
    ("MPL-2.0", include_str!("../licenses/MPL-2.0.txt")),
];

/// The licenses in use. Each is shown once, with the text given here.
const LICENSES: [License; 14] = [
    License {
        name: "Apache License 2.0",
        phrases: &["terms and conditions for use, reproduction, and distribution"],
        text: include_str!("../licenses/Apache-2.0.txt"),
    },
    License {
        name: "Boost Software License 1.0",
        phrases: &["boost software license - version 1.0"],
        text: include_str!("../licenses/BSL-1.0.txt"),
    },
    License {
        name: "BSD 2-Clause License",
        phrases: &["other materials provided with the distribution. this software is provided"],
        text: include_str!("../licenses/BSD-2-Clause.txt"),
    },
    License {
        name: "BSD 3-Clause License",
        phrases: &["redistribution and use in source and binary forms", "neither the name"],
        text: include_str!("../licenses/BSD-3-Clause.txt"),
    },
    License {
        name: "BSD Zero Clause License",
        phrases: &["with or without fee is hereby granted. the software"],
        text: include_str!("../licenses/0BSD.txt"),
    },
    License {
        name: "Creative Commons Attribution 4.0 International",
        phrases: &["attribution 4.0 international"],
        text: include_str!("../licenses/CC-BY-4.0.txt"),
    },
    License {
        name: "Creative Commons Zero 1.0 Universal",
        phrases: &["cc0 1.0 universal"],
        text: include_str!("../licenses/CC0-1.0.txt"),
    },
    License {
        name: "ISC License",
        phrases: &["with or without fee is hereby granted, provided that"],
        text: include_str!("../licenses/ISC.txt"),
    },
    License {
        name: "MIT License",
        phrases: &[
            "to any person obtaining a copy of this software and associated documentation files",
            "the above copyright notice and this permission notice",
        ],
        text: include_str!("../licenses/MIT.txt"),
    },
    License {
        name: "Mozilla Public License 2.0",
        phrases: &["mozilla public license version 2.0"],
        text: include_str!("../licenses/MPL-2.0.txt"),
    },
    License {
        name: "SIL Open Font License 1.1",
        phrases: &["sil open font license version 1.1"],
        text: include_str!("../licenses/OFL-1.1.txt"),
    },
    License {
        name: "Unicode License 3.0",
        phrases: &["unicode license v3"],
        text: include_str!("../licenses/Unicode-3.0.txt"),
    },
    License {
        name: "Unlicense",
        phrases: &["this is free and unencumbered software"],
        text: include_str!("../licenses/Unlicense.txt"),
    },
    License {
        name: "zlib License",
        phrases: &["this software is provided 'as-is', without any express or implied warranty"],
        text: include_str!("../licenses/Zlib.txt"),
    },
];

/// The parts of the bundled font, `RobotoMono Nerd Font Mono`.
const FONTS: [Font; 16] = [
    Font {
        name: "Roboto Mono",
        url: "https://github.com/googlefonts/robotomono",
        licenses: &["Apache License 2.0"],
        notice: "Copyright 2015 The Roboto Mono Project Authors",
    },
    Font {
        name: "Nerd Fonts",
        url: "https://github.com/ryanoasis/nerd-fonts",
        licenses: &["SIL Open Font License 1.1"],
        notice: "Copyright (c) 2014, Ryan L McIntyre",
    },
    Font {
        name: "Codicons",
        url: "https://github.com/microsoft/vscode-codicons",
        licenses: &["Creative Commons Attribution 4.0 International"],
        notice: "Codicons by Microsoft Corporation, scaled by Nerd Fonts",
    },
    Font {
        name: "Devicons",
        url: "https://github.com/devicons/devicon",
        licenses: &["MIT License"],
        notice: "Copyright (c) 2015 konpa",
    },
    Font {
        name: "Font Awesome Free",
        url: "https://github.com/FortAwesome/Font-Awesome",
        licenses: &[
            "Creative Commons Attribution 4.0 International",
            "SIL Open Font License 1.1",
        ],
        notice: "Copyright (c) 2022 Fonticons, Inc., scaled by Nerd Fonts",
    },
    Font {
        name: "Font Awesome Extension",
        url: "https://github.com/AndreLZGava/font-awesome-extension",
        licenses: &["MIT License"],
        notice: "Copyright (c) 2017 André Luiz Gava",
    },
    Font {
        name: "Font Logos",
        url: "https://github.com/lukas-w/font-logos",
        licenses: &["Unlicense"],
        notice: "Font Logos, in the public domain",
    },
    Font {
        name: "Hack extra glyphs",
        url: "https://github.com/source-foundry/Hack",
        licenses: &["MIT License"],
        notice: "Copyright (c) 2018 Source Foundry Authors",
    },
    Font {
        name: "Material Design Icons",
        url: "https://github.com/Templarian/MaterialDesign-Font",
        licenses: &["Apache License 2.0"],
        notice: "Material Design Icons by Pictogrammers",
    },
    Font {
        name: "Octicons",
        url: "https://github.com/primer/octicons",
        licenses: &["MIT License"],
        notice: "Copyright (c) 2023 GitHub Inc.",
    },
    Font {
        name: "Pomicons",
        url: "https://github.com/gabrielelana/pomicons",
        licenses: &["SIL Open Font License 1.1"],
        notice: "Copyright (c) 2021, Gabriele Lana",
    },
    Font {
        name: "Power Symbols",
        url: "https://github.com/jloughry/Unicode",
        licenses: &["MIT License"],
        notice: "Copyright (c) 2013 Joe Loughry",
    },
    Font {
        name: "Powerline Extra Symbols",
        url: "https://github.com/ryanoasis/powerline-extra-symbols",
        licenses: &["MIT License"],
        notice: "Copyright (c) 2016 Ryan L McIntyre",
    },
    Font {
        name: "Powerline Symbols",
        url: "https://github.com/powerline/powerline",
        licenses: &["MIT License"],
        notice: "Copyright 2013 Kim Silkebækken and other contributors",
    },
    Font {
        name: "Seti UI",
        url: "https://github.com/jesseweed/seti-ui",
        licenses: &["MIT License"],
        notice: "Copyright (c) 2014 Jesse Weed",
    },
    Font {
        name: "Weather Icons",
        url: "https://github.com/erikflowers/weather-icons",
        licenses: &["SIL Open Font License 1.1"],
        notice: "Weather Icons by Erik Flowers",
    },
];

#[derive(Debug)]
struct License {
    name: &'static str,
    /// What the copies of its text that come with crates all say, in lower case.
    phrases: &'static [&'static str],
    /// The text without anyone's copyright line.
    text: &'static str,
}

impl License {
    /// Whether `text`, in lower case and on one line, has this license in it.
    fn is_in(&self, text: &str) -> bool {
        self.phrases.iter().all(|phrase| text.contains(phrase))
    }
}

#[derive(Debug)]
struct Font {
    name: &'static str,
    url: &'static str,
    /// The names of its licenses in [`LICENSES`].
    licenses: &'static [&'static str],
    notice: &'static str,
}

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

            return Ok(clean(&format!("Copyright (c) {authors}\n\n{MIT}")));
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

/// What is under one license.
#[derive(Debug, Default)]
struct Section {
    /// Links to the fonts and crates.
    users: Vec<String>,
    /// The copyright lines that have to come with the license.
    notices: Vec<String>,
}

impl Section {
    fn add(&mut self, user: &str, notices: impl IntoIterator<Item = String>) {
        if !self.users.iter().any(|other| other == user) {
            self.users.push(user.to_owned());
        }

        for notice in notices {
            if !self.notices.contains(&notice) {
                self.notices.push(notice);
            }
        }
    }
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

/// What is under each license, by the name of the license.
fn sections(packages: impl Iterator<Item = Package>) -> Result<BTreeMap<&'static str, Section>> {
    let mut sections: BTreeMap<_, Section> = BTreeMap::new();
    for font in &FONTS {
        for license in font.licenses {
            sections
                .entry(*license)
                .or_default()
                .add(&link(font.name, font.url), [font.notice.to_owned()]);
        }
    }

    for package in packages {
        // Without the version, so an update only changes the list when it
        // changes a license.
        let url = format!("https://crates.io/crates/{}", package.name);
        let user = link(&package.name, &url);
        let texts = package.texts()?;
        let all = license_names(&texts.join("\n"));
        ensure!(
            !all.is_empty(),
            UnknownLicenseSnafu {
                name: &package.name,
                version: &package.version,
                license: package.license.as_deref().unwrap_or("no license"),
            }
        );

        for text in &texts {
            let mut names = license_names(text);
            // A notice that has no license in it applies to all of them.
            if names.is_empty() {
                names.clone_from(&all);
            }

            for name in names {
                sections
                    .entry(name)
                    .or_default()
                    .add(&user, copyright_notices(text));
            }
        }
    }

    Ok(sections)
}

fn link(name: &str, url: &str) -> String {
    format!("[{name}]({url})")
}

/// The names of the licenses whose texts are in `text`.
fn license_names(text: &str) -> Vec<&'static str> {
    let text = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();

    LICENSES
        .iter()
        .filter(|license| license.is_in(&text))
        .map(|license| license.name)
        .collect()
}

fn copyright_notices(text: &str) -> impl Iterator<Item = String> {
    text.lines()
        .map(str::trim)
        .filter(|line| is_copyright_notice(line))
        .map(str::to_owned)
}

/// Whether a line says who has the copyright, rather than being a part of a
/// license that mentions copyright or a template for such a line.
fn is_copyright_notice(line: &str) -> bool {
    if line.contains("[year]") || line.contains("[yyyy]") {
        return false;
    }

    let names_holder = line
        .strip_prefix("Copyright ")
        .is_some_and(|rest| rest.starts_with(char::is_uppercase));

    names_holder
        || line.starts_with("(C) ")
        || line.contains('©')
        || line
            .to_lowercase()
            .split("copyright ")
            .skip(1)
            .any(|rest| rest.starts_with("(c)") || rest.starts_with(|c: char| c.is_ascii_digit()))
}

fn render(sections: &BTreeMap<&str, Section>) -> String {
    let mut out = String::from(
        "# Third-party licenses\n\n\
         <!-- Generated by `cargo xtask licenses`. The License dialog shows the sections. -->\n\n\
         Watch Tower is made possible by these open source projects.\n",
    );

    for license in &LICENSES {
        let Some(section) = sections.get(license.name) else {
            continue;
        };

        let mut text = section.notices.join("\n");
        if !text.is_empty() {
            text.push_str("\n\n");
        }

        text.push_str(&clean(license.text));
        let fence = fence(&text);
        let users = section.users.join(", ");
        let section = format!(
            "\n## {}\n\n{users}\n\n{fence}text\n{text}\n{fence}\n",
            license.name
        );

        out.push_str(&section);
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
        assert!(texts[0].starts_with("Copyright (c) Ada\n\nMIT License\n"));
        assert!(texts[0].contains("THE\nAUTHORS OR COPYRIGHT HOLDERS"));
    }

    #[test]
    fn an_unknown_license_without_a_text_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let result = package(dir.path(), "ISC", &[]).texts();
        assert!(matches!(result, Err(LicenseError::NoText { .. })));
    }

    #[test]
    fn each_license_is_found_in_its_own_text_only() {
        for license in &LICENSES {
            assert_eq!(license_names(license.text), [license.name]);
        }
    }

    #[test]
    fn the_licenses_of_the_fonts_are_known() {
        for name in FONTS.iter().flat_map(|font| font.licenses) {
            assert!(
                LICENSES.iter().any(|license| license.name == *name),
                "{name} is missing"
            );
        }
    }

    #[test]
    fn a_license_is_shown_once_with_every_notice() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let packages = dirs.iter().zip(["Ada", "Grace"]).map(|(dir, author)| {
            let text = format!("Copyright (c) 2026 {author}\n\n{MIT}");
            let mut package = package(dir.path(), "MIT", &[("LICENSE", &text)]);
            author.clone_into(&mut package.name);
            package
        });

        let text = render(&sections(packages).unwrap());
        let (_, mit) = text.split_once("## MIT License\n").unwrap();
        assert!(mit.contains("[Ada](https://crates.io/crates/Ada), [Grace](https://crates.io/crates/Grace)\n"));
        assert!(mit.contains("Copyright (c) 2026 Ada\nCopyright (c) 2026 Grace\n\nMIT License\n"));
        assert_eq!(
            text.matches(
                "Permission is hereby granted, free of charge, to any person obtaining a copy\nof this software"
            )
            .count(),
            1
        );
    }

    #[test]
    fn a_crate_is_listed_under_every_license_in_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let isc = include_str!("../licenses/ISC.txt");
        let package = package(
            dir.path(),
            "ISC AND MIT",
            &[("LICENSE", &format!("{isc}\n{MIT}"))],
        );

        let sections = sections(std::iter::once(package)).unwrap();
        for name in ["ISC License", "MIT License"] {
            let link = "[example](https://crates.io/crates/example)";
            assert!(sections[name].users.iter().any(|user| user == link));
        }
    }

    #[rstest]
    #[case("Copyright (c) 2026 Ada", true)]
    #[case("Copyright © 2026 Ada", true)]
    #[case("Copyright 2026 Ada", true)]
    #[case("Copyright Ada", true)]
    #[case("(C) 2026 Ada", true)]
    #[case("This project is copyright 2026, Ada", true)]
    #[case("Copyright (c) [year] [fullname]", false)]
    #[case("Copyright [yyyy] [name of copyright owner]", false)]
    #[case("copyright license to reproduce, prepare Derivative Works of,", false)]
    #[case(
        "(c) You must retain, in the Source form of any Derivative Works",
        false
    )]
    #[case("The above copyright notice and this permission notice", false)]
    #[case("COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM", false)]
    fn copyright_notices_are_told_from_license_text(#[case] line: &str, #[case] expected: bool) {
        assert_eq!(is_copyright_notice(line), expected);
    }

    #[test]
    fn an_unknown_text_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let package = package(dir.path(), "Custom", &[("LICENSE", "do what you like")]);
        let result = sections(std::iter::once(package));
        assert!(matches!(result, Err(LicenseError::UnknownLicense { .. })));
    }

    #[test]
    fn a_fence_is_longer_than_the_backticks_in_the_text() {
        assert_eq!(fence("plain"), "```");
        assert_eq!(fence("a ```` b"), "`````");
    }
}
