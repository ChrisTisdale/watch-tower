# Getting started

## Setup

Start by installing [Rust](https://rustup.rs). The right version is picked up from `rust-toolchain.toml`, so you don't have to choose one. Then follow the section for your system.

### macOS

You'll need macOS 15 or later and the Xcode Command Line Tools:

```sh
xcode-select --install
```

You don't need the full Xcode app or the Metal Toolchain, because GPUI compiles its shaders when the app runs.

### Windows

You'll need Windows 10 or later and the Visual Studio Build Tools, 2022 or later. In the installer, pick "Desktop development with C++", which also installs the Windows SDK that GPUI uses to build its shaders. When you install Rust, stick with the default MSVC toolchain.

### Linux

Watch Tower runs on Wayland or X11 and draws with Vulkan, so make sure your graphics driver supports it. Then install the packages for your distro.

#### Arch

```sh
sudo pacman -S --needed base-devel libxkbcommon libxkbcommon-x11 wayland \
  vulkan-icd-loader fontconfig freetype2 libx11 libxcb openssl zstd alsa-lib
```

#### Fedora

```sh
sudo dnf install gcc gcc-c++ pkgconf-pkg-config libxkbcommon-devel \
  libxkbcommon-x11-devel wayland-devel vulkan-loader-devel fontconfig-devel \
  freetype-devel libX11-devel libxcb-devel openssl-devel libzstd-devel \
  alsa-lib-devel
```

#### Debian / Ubuntu

```sh
sudo apt-get install build-essential pkg-config libxkbcommon-dev \
  libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev \
  libfreetype-dev libx11-xcb-dev libxcb1-dev libssl-dev libzstd-dev \
  libasound2-dev
```

## Build and run

To build Watch Tower and open a log file:

```sh
cargo run -- path/to/file.log
```

For an optimized build, which ends up in `target/release/`:

```sh
cargo build --release
```

## Before you open a pull request

CI runs these too, so it's quicker to catch problems locally:

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked
```
