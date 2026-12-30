# Installation

Download Watch Tower for Linux or Windows from the [releases page](https://github.com/ChrisTisdale/watch-tower/releases).

To check that a download was built by this project's release workflow and hasn't been changed since, use the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify <file> --repo ChrisTisdale/watch-tower
```

## Linux

Install the package for your distribution. It also adds the `watch-tower` command and its man page:

```sh
# Debian, Ubuntu
sudo apt install ./watch-tower_<version>_amd64.deb
# Fedora
sudo rpm --import https://raw.githubusercontent.com/ChrisTisdale/watch-tower/main/resources/watch-tower.asc
sudo dnf install ./watch-tower-<version>-1.x86_64.rpm
# openSUSE
sudo rpm --import https://raw.githubusercontent.com/ChrisTisdale/watch-tower/main/resources/watch-tower.asc
sudo zypper install ./watch-tower-<version>-1.x86_64.rpm
# Arch
sudo pacman -U ./watch-tower-<version>-1-x86_64.pkg.tar.zst
```

`rpm --import` adds the key that the Fedora and openSUSE packages are signed with. You only need it the first time. The key's fingerprint is `374D F56F F2D3 73A6 252C 136F E3B4 F63E AC7A 8589`.

### Other distributions

The archive works on x86_64 systems with glibc; the release notes say which version it needs. Install these libraries first, along with a Vulkan driver for your graphics card: `libxcb`, `libxkbcommon`, `libxkbcommon-x11`, `wayland`, `vulkan-loader`, `fontconfig` and `freetype`. Their names vary between distributions.

```sh
tar -xzf watch-tower-<version>-linux-x86_64.tar.gz
cd watch-tower-<version>-linux-x86_64
./install.sh
```

This installs Watch Tower for you alone, in `~/.local`. To install it for all users, run `sudo ./install.sh --prefix /usr/local` instead. You can delete the extracted folder afterwards.

`install.sh` works from any shell, including Bash, Zsh and fish. `install.fish` takes the same options and also shows how to add the `watch-tower` command to fish's `PATH`, if needed.

To update, run `install.sh` from the newer archive. To uninstall, run it with `--uninstall`, and with the same `--prefix` if you used one.

### Your own build

If you have the source code, `resources/linux/install.sh` installs your own build instead.

## macOS

[Set up your Mac](getting-started.md#macos) to build Watch Tower, then create the application with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager):

```sh
cargo build --release
cargo packager --release --formats app
```

Move `Watch Tower.app` from `target/release` to your Applications folder.

## Windows

Run the installer. It installs Watch Tower for you alone, without administrator rights, and adds the `watch-tower` command to your `PATH`. Open a new terminal afterwards to use it.

The installer is made with [Inno Setup](https://jrsoftware.org/isinfo.php).

If you use the executable without the installer, add its folder yourself: search for "Edit environment variables for your account" in the Start menu, select `Path`, then Edit and New. A terminal doesn't wait for the executable when you run it this way, so `--wait` doesn't hold the prompt.
