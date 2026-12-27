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

//! The licenses of Watch Tower and of the fonts and crates compiled into it,
//! whose notices have to come with every copy.

use gpui_kit::SharedString;

/// A license and what is under it.
#[derive(Debug)]
pub struct License {
    pub name: SharedString,
    /// The names of the fonts and crates.
    pub users: Vec<&'static str>,
    /// Markdown with links to the users, their copyright notices and the license.
    pub text: SharedString,
}

/// Every license, with that of Watch Tower first.
pub fn licenses() -> Vec<License> {
    let watch_tower = License {
        name: "GNU General Public License 3.0".into(),
        users: vec!["Watch Tower"],
        text: WATCH_TOWER.into(),
    };

    std::iter::once(watch_tower)
        .chain(sections(THIRD_PARTY))
        .collect()
}

const WATCH_TOWER: &str = include_str!("../../../../LICENSE.md");
/// Written by `cargo xtask licenses`, with a section for each license.
const THIRD_PARTY: &str = include_str!("../../../../resources/third-party-licenses.md");

fn sections(source: &'static str) -> impl Iterator<Item = License> {
    source.split("\n## ").skip(1).filter_map(|section| {
        let (name, text) = section.split_once("\n\n")?;
        let (users, _) = text.split_once("\n\n")?;
        Some(License {
            name: name.into(),
            users: link_labels(users).collect(),
            text: text.into(),
        })
    })
}

fn link_labels(line: &str) -> impl Iterator<Item = &str> {
    line.split('[')
        .skip(1)
        .filter_map(|part| part.split_once("]("))
        .map(|(label, _)| label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_section_is_a_license() {
        let source = "# Title\n\nIntro with a [link](a)\n\n## MIT\n\n[one](b), [two](c)\n\n```text\nmit [x](y)\n```\n\n## ISC\n\n[one](b)\n\n```text\nisc\n```\n";
        let licenses: Vec<_> = sections(source).collect();
        assert_eq!(licenses.len(), 2);
        assert_eq!(licenses[0].name, "MIT");
        assert_eq!(licenses[0].users, ["one", "two"]);
        assert_eq!(
            licenses[0].text,
            "[one](b), [two](c)\n\n```text\nmit [x](y)\n```\n"
        );
        assert_eq!(licenses[1].name, "ISC");
    }

    #[test]
    fn the_bundled_notice_lists_fonts_and_crates_under_each_license() {
        let licenses = licenses();
        assert_eq!(licenses[0].users, ["Watch Tower"]);
        for license in &licenses {
            assert!(
                !license.users.is_empty(),
                "{} applies to nothing",
                license.name
            );
        }

        // A license text with a heading of its own would be cut off there.
        for license in &licenses[1..] {
            assert!(
                license.text.trim_end().ends_with("```"),
                "{} is cut off",
                license.name
            );
        }

        let mit: Vec<_> = licenses
            .iter()
            .filter(|license| license.name == "MIT License")
            .collect();

        assert_eq!(mit.len(), 1);
        assert!(mit[0].users.contains(&"Devicons") && mit[0].users.contains(&"serde"));
    }
}
