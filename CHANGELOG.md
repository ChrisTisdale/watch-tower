# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0-beta.1] - 2027-01-01

First public release, with downloads for Linux and Windows. On macOS, build it from source.

### Added

- Follow log files as they grow, with ANSI colors shown or removed
- Search one file or every open file, as text or a regular expression, and optionally keep searching new lines as they arrive
- Read logs in UTF-8, UTF-16, UTF-32 and older encodings such as Windows-1252 and Shift JIS, detected from the byte order mark or chosen from the status bar
- Go to a line by its number, and wrap long lines
- Highlight rules that color matching lines or text
- Tabs that can be moved between windows, and windows and searches that are restored at the next start
- Open files from the command line in the running app, with `--new-window` for a new window and `--wait` to return once their tabs are closed
- Install the `watch-tower` command from the app on macOS
- Right-click menus for log lines, search results and tabs
- Open a log in your text editor
- Screen reader support, and use of the app from the keyboard alone
- Light and dark themes that can follow the system or KDE Plasma
- Keyboard shortcuts that can be changed
- A Settings window, and a `config.toml` file with a schema so editors can suggest settings and point out mistakes

[1.0.0-beta.1]: https://github.com/ChrisTisdale/watch-tower/releases/tag/v1.0.0-beta.1
