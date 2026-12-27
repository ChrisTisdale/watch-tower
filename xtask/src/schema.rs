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

use crate::WORKSPACE_ROOT;
use snafu::{ResultExt, Snafu, ensure};
use std::fs;
use std::path::{Path, PathBuf};
use watch_tower_config::{ConfigFileVersion, config_schema};

const SCHEMAS: [SchemaFile; 1] = [SchemaFile {
    version: ConfigFileVersion::V1,
    output: "docs/config.v1.schema.json",
}];

#[derive(Debug)]
struct SchemaFile {
    version: ConfigFileVersion,
    output: &'static str,
}

#[derive(Debug, Snafu)]
pub enum SchemaError {
    #[snafu(display("Failed to write the schema as JSON"))]
    Render { source: serde_json::Error },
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
    #[snafu(display("{output} is out of date; run `cargo xtask schema`"))]
    OutOfDate { output: &'static str },
}

type Result<T, E = SchemaError> = std::result::Result<T, E>;

pub fn run(check: bool) -> Result<()> {
    let root = Path::new(WORKSPACE_ROOT);
    SCHEMAS
        .iter()
        .try_for_each(|schema| schema.run(root, check))
}

impl SchemaFile {
    fn run(&self, root: &Path, check: bool) -> Result<()> {
        let Self { version, output } = *self;
        let path = root.join(output);
        let mut text = serde_json::to_string_pretty(&config_schema(version)).context(RenderSnafu)?;
        text.push('\n');
        if check {
            let written = fs::read_to_string(&path).with_context(|_| ReadSnafu { path: &path })?;
            ensure!(written == text, OutOfDateSnafu { output });
            return Ok(());
        }

        fs::write(&path, text).with_context(|_| WriteSnafu { path })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde_json::Value;
    use watch_tower_config::Config;

    fn example() -> String {
        let docs = fs::read_to_string(Path::new(WORKSPACE_ROOT).join("docs/configuration.md")).unwrap();
        let (_, example) = docs.split_once("```toml").unwrap();
        example.split_once("```").unwrap().0.trim().to_owned()
    }

    fn is_valid(version: ConfigFileVersion, config: &str) -> bool {
        let config: Value = toml::from_str(config).unwrap();
        let schema = serde_json::to_value(config_schema(version)).unwrap();
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&config)
    }

    #[test]
    fn a_written_schema_is_up_to_date_until_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("docs")).unwrap();
        for schema in SCHEMAS {
            schema.run(tmp.path(), false).unwrap();
            schema.run(tmp.path(), true).unwrap();
            fs::write(tmp.path().join(schema.output), "{}").unwrap();
            assert!(matches!(
                schema.run(tmp.path(), true),
                Err(SchemaError::OutOfDate { output }) if output == schema.output
            ));
        }
    }

    #[test]
    fn every_version_has_a_schema() {
        let versions: Vec<_> = (1..)
            .map_while(|number| ConfigFileVersion::try_from(number).ok())
            .collect();

        assert_eq!(SCHEMAS.map(|schema| schema.version).as_slice(), versions);
    }

    #[test]
    fn each_schema_is_published_where_it_is_written() {
        for SchemaFile { version, output } in SCHEMAS {
            assert!(version.schema_url().ends_with(output));
        }
    }

    #[test]
    fn the_documented_example_is_the_defaults_and_fits_the_schema() {
        let example = example();
        let version = Config::default().version;
        let schema = format!("#:schema {}", version.schema_url());
        assert_eq!(example.lines().next(), Some(schema.as_str()));
        assert_eq!(
            toml::from_str::<Config>(&example).unwrap(),
            Config::default()
        );
        assert!(is_valid(version, &example));
    }

    #[rstest]
    #[case("")]
    #[case("[logging]\nmax_log_size = 10485760")]
    #[case("[logging]\ntracing_span = 'New | Close'")]
    #[case("[shortcuts.keys]\n'view.zoom_in' = ['Mod+=']")]
    #[case("[[highlight_rules]]\nid = 'a'\nname = 'A'\npattern = 'a'")]
    fn documented_settings_are_valid(#[case] config: &str) {
        assert!(is_valid(ConfigFileVersion::V1, config));
        toml::from_str::<Config>(config).unwrap();
    }

    #[rstest]
    #[case("version = 2")]
    #[case("unknown = 1")]
    #[case("[logging]\nlevle = 'info'")]
    #[case("[logging]\nlevel = 3")]
    #[case("[logging]\nmax_log_size = 20")]
    #[case("[logging]\ntracing_span = 'Later'")]
    #[case("[log_view]\nfont_size = 100")]
    #[case("[[highlight_rules]]\nid = 'a'")]
    #[case("[[highlight_rules]]\nid = 'a'\nname = 'A'\npattern = 'a'\nregex = true")]
    fn mistakes_are_invalid(#[case] config: &str) {
        assert!(!is_valid(ConfigFileVersion::V1, config));
    }
}
