# Installation

## Linux

Install the package for your distribution. It also adds the `watch-tower` command and its man page:

```sh
# Debian, Ubuntu
sudo apt install ./watch-tower_<version>_amd64.deb
# Fedora
sudo dnf install ./watch-tower-<version>-1.x86_64.rpm
# openSUSE
sudo zypper install --allow-unsigned-rpm ./watch-tower-<version>-1.x86_64.rpm
# Arch
sudo pacman -U ./watch-tower-<version>-1-x86_64.pkg.tar.zst
```

If you have the source code, `resources/linux/install.sh` installs your own build instead.

## macOS

[Set up your Mac](getting-started.md#macos) to build Watch Tower, then create the application with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager):

```sh
cargo build --release
cargo packager --release --formats app
```

Move `Watch Tower.app` from `target/release` to your Applications folder.

## Windows

Run the installer. It also adds the `watch-tower` command to your `PATH`. Open a new terminal afterwards to use it.

If you use the executable without the installer, add its folder yourself: search for "Edit environment variables for your account" in the Start menu, select `Path`, then Edit and New. A terminal doesn't wait for the executable when you run it this way, so `--wait` doesn't hold the prompt.
