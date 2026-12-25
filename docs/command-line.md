# Command line

```sh
watch-tower app.log other.log
```

This opens each file in a tab. If Watch Tower is already running, the tabs go in its current window. If it isn't, it starts in the background. Either way you get your prompt back once the files are open, unless you use `--wait`.

You can't pipe a log into Watch Tower, because it doesn't read standard input. Save the output to a file and open that instead.

## Options

- `-n`, `--new-window`: Open the files in a new window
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
- `1`: Something went wrong, such as no display to open a window on, or Watch Tower quitting unexpectedly during `--wait`
- `2`: The arguments weren't valid

See [Configuration](configuration.md#environment-variables) for the environment variables.
