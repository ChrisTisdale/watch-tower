# Configuration

Watch Tower reads its settings from a `config.toml` file in [TOML](https://toml.io) format. You don't need to create one: anything you leave out uses its default, and most options can also be changed in the Settings window.

If you edit the file by hand, close Watch Tower first. The file is only read at startup, and changing something in Settings rewrites it, which removes any comments you added. If `config.toml` is a symbolic link, the file it points to is rewritten and the link stays.

If a setting has a value Watch Tower can't read, it uses the default for that setting only and copies the file to `config.toml.bak`. If the file isn't valid TOML in UTF-8, or is for a later version of the format, Watch Tower renames it to `config.toml.bak` and starts with the defaults. Either replaces any earlier backup. If the file can't be read or backed up at all, Watch Tower leaves it as it is and doesn't save your settings until you fix it and restart. A notice tells you when this happens and shows the full path of the backup. It closes after 30 seconds, or when you dismiss it.

Settings that Watch Tower doesn't know, such as those of a later version, are ignored but stay in the file.

## Example

These are the defaults:

```toml
#:schema https://raw.githubusercontent.com/ChrisTisdale/watch-tower/main/docs/config.v1.schema.json

version = 1
group_line_numbers = false

[logging]
level = "info"
rotation = "size-and-daily"
max_log_size = "10MB"
format = "compact"
file = "watchtower.log"
timestamp_format = "%Y-%m-%dT%H:%M:%S%.6f%:z"
tracing_span = "Enter | Exit | Close"
max_log_files = 5

[appearance.theme]
mode = "desktop"
theme = "Catppuccin Macchiato"
light_theme = "Catppuccin Latte"
dark_theme = "Catppuccin Macchiato"

[startup]
session_restore = "previous-windows"
restore_search = true

[recent_files]
remember = true
limit = 10
missing = "keep"

[windows]
confirm_close = "close-window"
keep_running = false
open_files_in = "new-tab"

[editor]
program = ""

[log_view]
follow_tail = true
font_size = 13
row_density = "normal"
tab_width = 4
ansi = "render"
show_whitespace = false
wrap_lines = false

[search]
live = false
regex = false
all_files = false

[shortcuts]
display = "symbols"

[[highlight_rules]]
id = "default-error"
name = "Errors"
name_key = "default-errors"
pattern = '\b(ERROR|FATAL|PANIC)\b'
is_regex = true
case_sensitive = false
enabled = false
foreground = "theme:danger"
background = "theme:danger/10"
bold = false
scope = "row"

[[highlight_rules]]
id = "default-warn"
name = "Warnings"
name_key = "default-warnings"
pattern = '\b(WARN|WARNING)\b'
is_regex = true
case_sensitive = false
enabled = false
foreground = "theme:warning"
background = "theme:warning/8"
bold = false
scope = "row"
```

The `#:schema` line tells editors that support it, such as VS Code with the Even Better TOML extension, where to find the [schema](config.v1.schema.json), so they can suggest settings and point out mistakes. Watch Tower adds it when it saves the file.

## Options

### General

These go at the top of the file, before any `[section]`.

- `version`: The configuration format version (default: `1`)
- `locale`: The display language, such as `"en"` (default: the system language). Only English is available right now.
- `number_format`: How numbers are formatted (default: matches the display language)
  - Use `"system"` for your system's region, or a locale such as `"de-CH"`
- `group_line_numbers`: Show line numbers as `1,234` instead of `1234` (default: `false`)

### Logging (`[logging]`)

These control Watch Tower's own logs, not the files you open.

- `level`: The lowest severity to log (default: `"info"`). At `"info"` and more detailed levels, the logs include the paths of the files you open, so check them before you share them.
  - Possible values: `"off"`, `"error"`, `"warn"`, `"info"`, `"debug"`, `"trace"`
- `rotation`: When a new log file is started (default: `"size-and-daily"`)
  - `"daily"`: Each day at midnight UTC, whatever the size
  - `"size"`: When the file reaches `max_log_size`
  - `"size-and-daily"`: Each day, and when the file reaches `max_log_size`
- `max_log_size`: The size at which a log file is full (default: `"10MB"`). Not used when `rotation` is `"daily"`.
  - Possible values: `"1MB"`, `"5MB"`, `"10MB"`, `"20MB"`, `"25MB"`, `"50MB"`, `"100MB"`, or one of these sizes as a number of bytes, such as `10485760`
- `format`: The log format (default: `"compact"`)
  - Possible values: `"compact"`, `"pretty"`, `"json"`
- `file`: The name of the log file (default: `"watchtower.log"`). The UTC date the file was started is added to the name, such as `watchtower.2026-12-24.log`. More files on the same date are numbered, such as `watchtower.2026-12-24.1.log`, and the highest number is the newest.
- `logging_path`: The folder for log files (default: see [File locations](#file-locations)). A relative path starts from the folder `config.toml` is in.
- `timestamp_format`: How times are written, using strftime codes (default: `"%Y-%m-%dT%H:%M:%S%.6f%:z"`)
- `tracing_span`: Extra detail about internal operations, for troubleshooting (default: `"Enter | Exit | Close"`)
  - Possible values: `"None"`, `"All"`, or any of `"New"`, `"Enter"`, `"Exit"` and `"Close"` joined with `|`, such as `"New | Close"`
- `max_log_files`: How many log files to keep (default: `5`). Several files can be from the same day.

### Theme (`[appearance.theme]`)

- `mode`: How the theme is picked (default: `"desktop"`)
  - `"desktop"` matches KDE Plasma, and works like `"system"` everywhere else
  - `"system"` switches between `light_theme` and `dark_theme` with the system
  - `"fixed"` always uses `theme`
- `theme`: The theme for `"fixed"` mode (default: `"Catppuccin Macchiato"`)
- `light_theme`: The theme when the system is in light mode (default: `"Catppuccin Latte"`)
- `dark_theme`: The theme when the system is in dark mode (default: `"Catppuccin Macchiato"`)

Settings lists the available themes under Appearance.

### Startup (`[startup]`)

- `session_restore`: What to open when Watch Tower starts without any files (default: `"previous-windows"`)
  - Possible values: `"previous-windows"`, `"empty-window"`
- `restore_search`: Restore each tab's search, and whether it was following the tail (default: `true`)

### Recent files (`[recent_files]`)

- `remember`: Remember recently opened files (default: `true`)
- `limit`: How many files to remember, from 1 to 100 (default: `10`)
- `missing`: What to do with files that no longer exist (default: `"keep"`)
  - Possible values: `"keep"`, `"remove-on-startup"`

### Windows (`[windows]`)

- `confirm_close`: When to ask before closing more than one tab at once (default: `"close-window"`)
  - `"never"` never asks
  - `"close-window"` asks when closing a window
  - `"quit"` asks when quitting
  - `"quit-when-not-restored"` asks when quitting, but only if the tabs won't be restored next time
  - `"close-window-or-quit"` asks for both
- `keep_running`: Keep running after the last window closes, macOS only (default: `false`)
- `open_files_in`: Where files from the command line, or dropped on a window, open (default: `"new-tab"`)
  - Possible values: `"new-tab"`, `"new-window"`

### Text editor (`[editor]`)

- `program`: The program that Open in Text Editor uses, by name or path, without arguments (default: `""`, the system's choice)
  - On macOS, an application such as `"Visual Studio Code"`. Empty uses the default text editor.
  - On Windows, a program such as `'C:\path\to\Code.exe'`, but not a `.cmd` or `.bat` file. Empty uses Notepad.
  - On Linux, a program such as `"gedit"`. Empty uses the default application for the file.
  - On Windows and Linux, the program needs a window of its own, so terminal editors don't work.

### Log view (`[log_view]`)

- `follow_tail`: Scroll to new lines as the file grows (default: `true`)
- `font_size`: Text size in pixels, from 8 to 72 (default: `13`)
- `font_family`: Any installed font (default: the theme's monospace font)
- `row_density`: Line spacing (default: `"normal"`)
  - Possible values: `"compact"`, `"normal"`, `"relaxed"`
- `tab_width`: Columns between tab stops, from 1 to 16 (default: `4`)
- `ansi`: What to do with ANSI color codes in the file (default: `"render"`)
  - `"render"` shows the colors
  - `"strip"` removes the codes
- `show_whitespace`: Mark tab characters with an arrow (default: `false`)
- `wrap_lines`: Wrap long lines at the width of the log view instead of scrolling sideways (default: `false`). Search results stay on one row each.

### Search (`[search]`)

These set how a search starts out. You can still change them while searching.

- `live`: Search new lines as the file grows (default: `false`)
- `regex`: Treat the search as a regular expression (default: `false`)
- `all_files`: Search all open files instead of just one (default: `false`)

### Highlight rules (`[[highlight_rules]]`)

Each `[[highlight_rules]]` entry colors the lines that match a pattern. Rules are checked in order, and the first match wins. Adding your own replaces the two default rules, so copy those over if you want to keep them.

- `id`: A unique name for the rule (required)
- `name`: The name shown in Settings (required)
- `name_key`: Used by the default rules to translate their names. Leave it out of your own.
- `pattern`: The text to match (required)
- `is_regex`: Treat the pattern as a regular expression (default: `false`)
- `case_sensitive`: Match upper and lower case exactly (default: `false`)
- `enabled`: Turn the rule on (default: `true`)
- `foreground`: The text color (default: unchanged)
- `background`: The background color (default: unchanged)
- `bold`: Make the text bold (default: `false`)
- `scope`: What to color (default: `"row"`)
  - Possible values: `"row"` for the whole line, `"match"` for just the matching text

Colors can be a hex code, `"#RRGGBB"` or `"#RRGGBBAA"`, or a theme color such as `"theme:danger"`. Add a percentage to make a theme color see-through, such as `"theme:danger/10"`. The theme colors are `danger`, `warning`, `info`, `success`, `primary`, `foreground` and `muted`.

### Shortcuts (`[shortcuts]`)

- `display`: How shortcuts are shown on macOS (default: `"symbols"`)
  - Possible values: `"symbols"` for ⇧⌘F, `"text"` for Shift+Cmd+F
- `[shortcuts.keys]`: The shortcuts you've changed (default: none). See [Keyboard shortcuts](shortcuts.md) for how to change them and the defaults on each platform.

## File locations

Watch Tower uses the first of these that applies. If the folder has no `config.toml`, it looks for `.watch-tower.toml` instead.

### macOS

- `$WATCH_TOWER_CONFIG_DIR/config.toml`, if `WATCH_TOWER_CONFIG_DIR` is set
- `$XDG_CONFIG_HOME/watch-tower/config.toml`, if `XDG_CONFIG_HOME` is set
- `~/Library/Application Support/watch-tower/config.toml`

If `WATCH_TOWER_STATE_DIR` is set, logs go to `$WATCH_TOWER_STATE_DIR/logs`. Otherwise, they go to `$XDG_STATE_HOME/watch-tower/logs`, or `~/Library/Application Support/watch-tower/logs` if `XDG_STATE_HOME` isn't set.

### Linux

- `$WATCH_TOWER_CONFIG_DIR/config.toml`, if `WATCH_TOWER_CONFIG_DIR` is set
- `$XDG_CONFIG_HOME/watch-tower/config.toml`, if `XDG_CONFIG_HOME` is set
- `~/.config/watch-tower/config.toml`

If `WATCH_TOWER_STATE_DIR` is set, logs go to `$WATCH_TOWER_STATE_DIR/logs`. Otherwise, they go to `$XDG_STATE_HOME/watch-tower/logs`, or `~/.local/state/watch-tower/logs` if `XDG_STATE_HOME` isn't set.

### Windows

- `%WATCH_TOWER_CONFIG_DIR%\config.toml`, if `WATCH_TOWER_CONFIG_DIR` is set
- `%APPDATA%\watch-tower\config.toml`

If `WATCH_TOWER_STATE_DIR` is set, logs go to `%WATCH_TOWER_STATE_DIR%\logs`. Otherwise, they go to `%LOCALAPPDATA%\watch-tower\logs`.

## Environment variables

- `WATCH_TOWER_CONFIG_DIR`: The folder to read `config.toml` from
- `WATCH_TOWER_STATE_DIR`: The folder to keep the session state in, with logs in its `logs` folder
- `WATCH_TOWER_LOG`: Overrides the log level for one run, such as `debug`, until a level is picked in Settings > Diagnostics
