# Getting started

## Setup

Start by installing [Rust](https://rustup.rs). The right version is picked up from `rust-toolchain.toml`, so you don't have to choose one. Then install [cargo-nextest](https://nexte.st/docs/installation/pre-built-binaries/), which runs the tests, and follow the section for your system. Each section also installs [typos](https://github.com/crate-ci/typos), which checks spelling, and [cargo-deny](https://embarkstudios.github.io/cargo-deny/), which checks dependencies.

### macOS

You'll need macOS 15 or later and the Xcode Command Line Tools:

```sh
xcode-select --install
```

When that has finished, install the tools for the checks:

```sh
cargo install --locked typos-cli cargo-deny
```

You don't need the full Xcode app or the Metal Toolchain, because GPUI compiles its shaders when the app runs.

### Windows

You'll need Windows 10 or later and the Visual Studio Build Tools, 2022 or later. In the installer, pick "Desktop development with C++", which also installs the Windows SDK that GPUI uses to build its shaders. When you install Rust, stick with the default MSVC toolchain.

Then install the tools for the checks:

```sh
cargo install --locked typos-cli cargo-deny
```

### Linux

Watch Tower runs on Wayland or X11 and draws with Vulkan, so make sure your graphics driver supports it. One build supports both display servers, so the commands below install the packages for both:

- **X11** (`libxcb` and `libxkbcommon-x11`): always needed, even if you only use Wayland, because the build links to them.
- **Wayland** (`wayland`, or `libwayland` on Debian and Ubuntu): needed to run on Wayland, and to build `watch-tower-ipc` or `watch-tower-platform` on their own, such as with `cargo nextest run -p`. The full app builds without it.

The Vulkan validation layers are included too: debug builds use them to report graphics errors.

#### Arch

```sh
sudo pacman -Syu
sudo pacman -S --needed base-devel libxkbcommon libxkbcommon-x11 libxcb wayland vulkan-icd-loader vulkan-validation-layers fontconfig freetype2 typos cargo-deny
```

#### Fedora

```sh
sudo dnf install gcc pkgconf-pkg-config libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel wayland-devel vulkan-loader vulkan-validation-layers fontconfig-devel freetype-devel cargo-deny
cargo install --locked typos-cli
```

#### Debian / Ubuntu

```sh
sudo apt-get update
sudo apt-get install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libwayland-dev libvulkan1 vulkan-validationlayers libfontconfig-dev libfreetype-dev
cargo install --locked typos-cli cargo-deny
```

## Build and run

To build Watch Tower and open a log file:

```sh
cargo run --bin watch-tower -- path/to/file.log
```

For an optimized build, which ends up in `target/release/`:

```sh
cargo build --release
```

### Sample logs

To try Watch Tower without a log of your own, generate some:

```sh
cargo xtask generate-sample-logs
cargo run --bin watch-tower -- target/sample-logs
```

They cover log levels, colors, unusual text, [other encodings](text-encodings.md), very long lines and more matches than a search shows. Add `--include-large` for a 1 GB log as well, or give it a size, as in `--include-large 500MB`. Files that are already there are kept; `--existing replace` writes them again.

To watch Watch Tower follow a log, write to one while it is open. This needs Python 3:

```sh
python3 scripts/log-writer.py target/sample-logs/live.log
```

It adds lines until you press Ctrl+C. `--rate 20` writes faster, and `--truncate-every 300` or `--rotate-every 300` empties or replaces the log now and then. `--help` lists the rest.

### Reproducible builds

Release builds are meant to be reproducible: the same commit gives the same executable, whichever folder you build it in. To compare yours with another build, use `cargo build --locked --release`, leave `RUSTFLAGS` unset, and build on the same system and architecture with the same linker, SDK and system libraries. Signing an executable changes it, so compare unsigned ones.

## Before you open a pull request

CI runs these too, so it's quicker to catch problems locally:

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo nextest run --locked
cargo test --doc --locked
typos
```

`cargo test --doc` runs the examples in the documentation, which cargo-nextest doesn't. `typos` checks the spelling.

If you changed the dependencies, also run `cargo deny check`, which checks their licenses and looks for known security problems.
