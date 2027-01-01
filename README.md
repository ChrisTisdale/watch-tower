# Watch Tower

A desktop viewer for tailing and searching log files, for Linux, Windows and macOS. It is written in Rust with GPUI.

- Opens logs larger than memory and follows them as they grow, including when they are emptied or replaced
- Searches as you type, in one file or all open files, with text or regular expressions
- Highlights log levels and your own patterns
- Shows ANSI colors and reads many text encodings

## Setup

See [Installation](docs/installation.md) for how to install Watch Tower.

To work on the code, see [Getting started](docs/getting-started.md) for what you need and how to build and run it.

## Configuration

Watch Tower is configured with a `config.toml` file. See [Configuration](docs/configuration.md) for where it lives and all of the options.

## Command line

Watch Tower can open files from a terminal with the `watch-tower` command. See [Command line](docs/command-line.md) for its options, shell completions and exit codes.

## Text encodings

Logs don't have to be in UTF-8. See [Text encodings](docs/text-encodings.md) for the ones Watch Tower can read, and how to choose one.

## License

Watch Tower is licensed under the [GNU General Public License, version 3 or later](LICENSE.md).
