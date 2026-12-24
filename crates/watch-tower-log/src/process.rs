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

use std::fmt;
use std::process;
use std::sync::RwLock;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;

static PROCESS_ROLE: RwLock<&'static str> = RwLock::new("");

/// Sets the process role written on every log line.
pub fn set_process_role(role: &'static str) {
    if let Ok(mut current) = PROCESS_ROLE.write() {
        *current = role;
    }
}

pub fn process_role() -> &'static str {
    PROCESS_ROLE.read().map_or("", |role| *role)
}

/// Writes the time, then the role and id of this process.
#[derive(Debug, Clone)]
pub struct ProcessTimer<T: FormatTime>(pub T);

impl<T: FormatTime> FormatTime for ProcessTimer<T> {
    fn format_time(&self, w: &mut Writer<'_>) -> fmt::Result {
        self.0.format_time(w)?;
        write!(w, " {}[{}]", process_role(), process::id())
    }
}
