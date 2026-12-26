# Command line

```sh
watch-tower app.log other.log
```

This opens each file in a tab. If Watch Tower is already running, the tabs go in its current window. If it isn't, it starts in the background. Either way you get your prompt back once the files are open, unless you use `--wait`.

You can also name a folder to open every file directly in it:

```sh
watch-tower /var/log/my-app
```

To open only some of them, give a pattern for their names:

```sh
watch-tower /var/log/my-app --filter '*.log'
```

For more control, use a regular expression. This one also opens rotated logs such as `app.log.1`:

```sh
watch-tower /var/log/my-app --filter-regex '\.log(\.\d+)?$'
```

Put the pattern in quotes so your shell doesn't change it. With `--filter`, the pattern is for the whole name: `*` stands for any characters, `?` for a single one, and `*.{log,txt}` matches either ending. With `--filter-regex`, it can match anywhere in the name unless you use `^` and `$`. Upper and lower case are the same in both. Patterns only apply to folders, so files you name directly always open.

Hidden files and subfolders are left out, and files added to the folder later don't open by themselves. If the folders you name have more than 100 files in total, none of the files open, and a message in the terminal and a notice in the window tell you so. Use a pattern to choose fewer.

You can't pipe a log into Watch Tower, because it doesn't read standard input. Save the output to a file and open that instead.

## Setup

On macOS, choose Watch Tower > Install Command Line Tool to add the `watch-tower` command. macOS may ask for an administrator's password, because this adds a link in `/usr/local/bin`. If you move the application later, choose it again to update the link.

## Options

- `-n`, `--new-window`: Open the files in a new window
- `-f`, `--filter`: Open only the files in folders whose names match a pattern. Use it more than once to match any of several patterns.
- `--filter-regex`: The same with a regular expression. If you use both options, files that match either one open.
- `-w`, `--wait`: Don't return until the files' tabs are closed. Without any files, wait for the new window to close.
- `-h`, `--help`: Show help
- `-V`, `--version`: Show the version

With `--wait`, you can do something once you've finished with a file, such as deleting it:

```sh
watch-tower --wait build.log && rm build.log
```

If a file is called `open`, `completions` or `help`, put `open` before it so it isn't taken for a command: `watch-tower open completions`. `--open` works too.

## Shell completions

`watch-tower completions` prints a completion script for Bash, Elvish, fish, PowerShell or Zsh. It uses your current shell unless you name one. Add `-o` or `--output` to write the script to a file:

```sh
watch-tower completions fish -o ~/.config/fish/completions/watch-tower.fish
```

You can also write the command as `--completions`.

## Exit status

- `0`: It worked
- `1`: Something went wrong, such as no display to open a window on, no matching files or too many in the folder you named, or Watch Tower quitting unexpectedly during `--wait`
- `2`: The arguments weren't valid

See [Configuration](configuration.md#environment-variables) for the environment variables.
