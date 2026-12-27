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

use crate::{Config, ConfigFileVersion};
use schemars::Schema;
use schemars::generate::SchemaSettings;
use schemars::transform::{RecursiveTransform, Transform as _};
use serde_json::Value;

/// The JSON schema of a version of the configuration file. It is stricter than reading the
/// file, which ignores unknown settings and also takes names in any case and
/// as numbers.
#[must_use]
pub fn config_schema(version: ConfigFileVersion) -> Schema {
    let generator = SchemaSettings::draft2020_12().into_generator();
    let mut schema = match version {
        ConfigFileVersion::V1 => generator.into_root_schema_for::<Config>(),
    };

    RecursiveTransform(only_known_settings).transform(&mut schema);
    RecursiveTransform(without_null).transform(&mut schema);
    RecursiveTransform(unwrap_description).transform(&mut schema);
    schema.insert("$id".to_owned(), version.schema_url().into());
    schema.insert("title".to_owned(), "Watch Tower configuration".into());
    schema
}

fn only_known_settings(schema: &mut Schema) {
    if schema.get("properties").is_some() {
        schema.insert("additionalProperties".to_owned(), false.into());
    }
}

fn without_null(schema: &mut Schema) {
    if schema.get("default").is_some_and(Value::is_null) {
        schema.remove("default");
    }

    if let Some(Value::Array(types)) = schema.get_mut("type") {
        types.retain(|name| name != "null");
        if let [only] = types.as_slice() {
            let only = only.clone();
            schema.insert("type".to_owned(), only);
        }
    }
}

fn unwrap_description(schema: &mut Schema) {
    if let Some(Value::String(text)) = schema.get_mut("description") {
        let paragraphs: Vec<_> = text
            .split("\n\n")
            .map(|lines| lines.replace('\n', " "))
            .collect();

        *text = paragraphs.join("\n\n");
    }
}
