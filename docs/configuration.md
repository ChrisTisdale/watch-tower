# Configuration

Watch Tower reads its settings from a `config.toml` file in [TOML](https://toml.io) format. You don't need to create one: anything you leave out uses its default, and most options can also be changed in the Settings window.

If you edit the file by hand, close Watch Tower first. The file is only read at startup, and changing something in Settings rewrites it, which removes any comments.

If the file has a mistake in it, Watch Tower renames it to `config.toml.bak`, replacing any earlier backup, and starts with the defaults. A notice tells you when this happens and shows the full path of the backup. It closes after 30 seconds, or when you dismiss it.

## Example

These are the defaults:

```toml
version = 1
group_line_numbers = false

[logging]
level = "warn"
rotation = "daily"
format = "compact"
file = "watchtower.log"
timestamp_format = "%Y-%m-%dT%H:%M:%S%.6f%:z"
tracing_span = "None"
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

[log_view]
follow_tail = true
font_size = 13
row_density = "normal"
tab_width = 4
ansi = "render"
show_whitespace = false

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

- `level`: The lowest severity to log (default: `"warn"`)
  - Possible values: `"off"`, `"error"`, `"warn"`, `"info"`, `"debug"`, `"trace"`
- `rotation`: How often a new log file is started (default: `"daily"`)
  - Possible values: `"daily"`, `"hourly"`
- `format`: The log format (default: `"compact"`)
  - Possible values: `"compact"`, `"pretty"`, `"json"`
- `file`: The name of the log file (default: `"watchtower.log"`). The date is added to the name.
- `logging_path`: The folder for log files (default: see [File locations](#file-locations)). A relative path starts from the folder `config.toml` is in.
- `timestamp_format`: How times are written, using strftime codes (default: `"%Y-%m-%dT%H:%M:%S%.6f%:z"`)
- `tracing_span`: Extra detail about internal operations, for troubleshooting (default: `"None"`)
  - Possible values: `"None"`, `"All"`, or any of `"New"`, `"Enter"`, `"Exit"` and `"Close"` joined with `|`, such as `"New | Close"`
- `max_log_files`: How many log files to keep (default: `5`)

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

### Log view (`[log_view]`)

- `follow_tail`: Scroll to new lines as the file grows (default: `true`)
- `font_size`: Text size in pixels, from 11 to 20 (default: `13`)
- `font_family`: Any installed font (default: the theme's monospace font)
- `row_density`: Line spacing (default: `"normal"`)
  - Possible values: `"compact"`, `"normal"`, `"relaxed"`
- `tab_width`: Columns between tab stops, from 1 to 16 (default: `4`)
- `ansi`: What to do with ANSI color codes in the file (default: `"render"`)
  - `"render"` shows the colors
  - `"strip"` removes the codes
- `show_whitespace`: Mark tab characters with an arrow (default: `false`)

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

To change a shortcut, add its id to `[shortcuts.keys]` with a list of keys. An empty list removes the shortcut:

```toml
[shortcuts.keys]
"search.focus" = ["Mod+K"]
"view.zoom_in" = ["Mod+=", "Mod+Plus"]
"search.next_match" = []
```

`Mod` is Cmd on macOS and Ctrl everywhere else. The other modifiers are `Ctrl`, `Alt`, `Shift` and `Super`.

| Id | What it does | Default | Can be changed |
| --- | --- | --- | --- |
| `window.new` | New Window | `Mod+N` | Yes |
| `file.open` | Open File | `Mod+O` | Yes |
| `app.settings` | Open Settings | `Mod+,` | Not on macOS |
| `app.about` | About Watch Tower | None | Yes |
| `app.quit` | Quit | `Mod+Q`, none on Windows | Only on Windows |
| `tabs.close` | Close Tab | `Mod+W` | No |
| `window.close` | Close Window | `Mod+Shift+W` | Yes |
| `window.minimize` | Minimize Window | `Mod+M` on macOS, none elsewhere | Not on macOS |
| `window.zoom` | Maximize or Restore Window | None | Yes |
| `window.full_screen` | Toggle Full Screen (Windows and Linux) | `F11` | Yes |
| `window.bring_all_to_front` | Bring All Windows to Front (macOS) | None | Yes |
| `edit.copy` | Copy | `Mod+C` | No |
| `edit.select_all` | Select All | `Mod+A` | No |
| `settings.close` | Close Settings | `Escape` | No |
| `search.focus` | Find | `Mod+F` | Yes |
| `search.all_files` | Search All Files | `Mod+Alt+A` on macOS, `Alt+A` elsewhere | Yes |
| `search.toggle_pane` | Show or Hide Search Pane | None | Yes |
| `search.next_match` | Next Match | `Mod+G` | Yes |
| `search.previous_match` | Previous Match | `Mod+Shift+G` | Yes |
| `search.dismiss` | Clear Search | `Escape` | Yes |
| `search.toggle_regex` | Toggle Regex | `Mod+Alt+R` on macOS, `Alt+R` elsewhere | Yes |
| `search.toggle_case` | Toggle Match Case | `Mod+Alt+C` on macOS, `Alt+C` elsewhere | Yes |
| `search.toggle_live` | Toggle Live Search | None | Yes |
| `search.copy_results` | Copy All Results | None | Yes |
| `search.open_result` | Show Result in Log | `Enter` | Yes |
| `follow.toggle` | Toggle Follow Tail | `Mod+Shift+F` | Yes |
| `follow.toggle_in_log` | Toggle Follow Tail in the Log | `F` | Yes |
| `log.jump_top` | Jump to Top | `Mod+Up` on macOS, `Ctrl+Home` elsewhere | Yes |
| `log.jump_bottom` | Jump to Bottom | `Mod+Down` on macOS, `Ctrl+End` elsewhere | Yes |
| `rows.previous` | Previous Row | `Up` | Yes |
| `rows.next` | Next Row | `Down` | Yes |
| `rows.page_up` | Page Up | `PageUp` | Yes |
| `rows.page_down` | Page Down | `PageDown` | Yes |
| `rows.first` | First Row | `Home` | Yes |
| `rows.last` | Last Row | `End` | Yes |
| `rows.extend_up` | Extend Selection Up | `Shift+Up` | Yes |
| `rows.extend_down` | Extend Selection Down | `Shift+Down` | Yes |
| `rows.extend_page_up` | Extend Selection a Page Up | `Shift+PageUp` | Yes |
| `rows.extend_page_down` | Extend Selection a Page Down | `Shift+PageDown` | Yes |
| `tabs.next` | Next Tab | `Mod+Shift+]`, `Ctrl+Tab` | Yes |
| `tabs.previous` | Previous Tab | `Mod+Shift+[`, `Ctrl+Shift+Tab` | Yes |
| `tabs.go_to_1` to `tabs.go_to_8` | Go to Tab 1 to 8 | `Mod+1` to `Mod+8` | Yes |
| `tabs.go_to_last` | Go to Last Tab | `Mod+9` | Yes |
| `view.zoom_in` | Larger Text | `Mod+=`, `Mod+Plus` | Yes |
| `view.zoom_out` | Smaller Text | `Mod+-` | Yes |
| `view.reset_zoom` | Default Text Size | `Mod+0` | Yes |

## File locations

Watch Tower uses the first of these that applies. If the folder has no `config.toml`, it looks for `.watch-tower.toml` instead.

### macOS

- `$WATCH_TOWER_CONFIG_DIR/config.toml`, if `WATCH_TOWER_CONFIG_DIR` is set
- `$XDG_CONFIG_HOME/watch-tower/config.toml`, if `XDG_CONFIG_HOME` is set
- `~/Library/Application Support/watch-tower/config.toml`

Logs go to `$XDG_STATE_HOME/watch-tower/logs`, or `~/Library/Application Support/watch-tower/logs` if `XDG_STATE_HOME` isn't set.

### Linux

- `$WATCH_TOWER_CONFIG_DIR/config.toml`, if `WATCH_TOWER_CONFIG_DIR` is set
- `$XDG_CONFIG_HOME/watch-tower/config.toml`, if `XDG_CONFIG_HOME` is set
- `~/.config/watch-tower/config.toml`

Logs go to `$XDG_STATE_HOME/watch-tower/logs`, or `~/.local/state/watch-tower/logs` if `XDG_STATE_HOME` isn't set.

### Windows

- `%WATCH_TOWER_CONFIG_DIR%\config.toml`, if `WATCH_TOWER_CONFIG_DIR` is set
- `%APPDATA%\watch-tower\config.toml`

Logs go to `%LOCALAPPDATA%\watch-tower\logs`.

## Environment variables

- `WATCH_TOWER_CONFIG_DIR`: The folder to read `config.toml` from
- `WATCH_TOWER_LOG`: Overrides the log level for one run, such as `debug`
