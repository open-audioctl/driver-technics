<p align="center">
  <img src="docs/assets/logo.svg" alt="open-audioctl/driver-technics" width="640">
</p>

[![CI](https://github.com/open-audioctl/driver-technics/actions/workflows/ci.yml/badge.svg)](https://github.com/open-audioctl/driver-technics/actions/workflows/ci.yml)
[![License: MITNC-1.1](https://img.shields.io/badge/License-MITNC--1.1-blue.svg)](LICENSE)
[![Contract](https://img.shields.io/badge/Contract-v1.0-0ea5e9.svg)](https://github.com/open-audioctl/contract)
[![MSRV](https://img.shields.io/badge/MSRV-1.100.1-orange.svg)](rust-toolchain.toml)

`open-audioctl` driver for Technics audio devices, with a portable protocol library in `protocol/`.

> [!WARNING]
> **Firmware & Voice-Pack Update Disclaimer**: Flashing firmware or voice packages is experimental and provided **strictly at your own risk**. The authors and maintainers are **not responsible for bricked, corrupted, or otherwise damaged hardware**. Whenever possible, we strongly recommend performing updates using the official **Technics Audio Connect** app.

## Quick Start

### Arch Linux (AUR)

```bash
yay -S open-audioctl-driver-technics
```

This pulls in `open-audioctl` automatically, installs the driver binary and `/usr/share/open-audioctl/drivers/technics.toml`, and makes it available to `open-audioctld` immediately.

### Ubuntu / Debian (`.deb`)

Download the `.deb` package for Ubuntu 24.04+ / Debian 13+ from [GitHub Releases](https://github.com/open-audioctl/driver-technics/releases/latest) (requires `open-audioctl`):

```bash
curl -fLO https://github.com/open-audioctl/daemon/releases/download/v1.1.2/open-audioctl_1.1.2-1_amd64.deb
curl -fLO https://github.com/open-audioctl/driver-technics/releases/download/v1.1.2/open-audioctl-driver-technics_1.1.2-1_amd64.deb
sudo apt install ./open-audioctl_1.1.2-1_amd64.deb ./open-audioctl-driver-technics_1.1.2-1_amd64.deb
```

### Building from source

From this repository, with sibling `contract/` and `driver-common/` repositories, configure the local SDK and build on Linux. Install the development packages for D-Bus, libudev, and OpenSSL, plus `pkg-config`.

```bash
../contract/scripts/export-sdk.sh --dev-config .
cargo build --locked --workspace
```

With the driver installed and the device connected, use the session daemon through `open-audioctl`.

```bash
open-audioctl refresh --json
open-audioctl list --json
open-audioctl show DEVICE_ID --json
```

Replace `DEVICE_ID` with the ID from `list`.

## Supported Models

| Model | Connection | Features |
|---|---|---|
| Technics EAH-AZ100 | Bluetooth Classic with BLE fallback | ANC, Ambient and Adaptive ANC, 8-band parametric EQ with three custom presets, Dolby spatial audio and head tracking, wearing detection, touch gestures, Voice Focus AI, Find Me, multipoint, LDAC, LE Audio, and firmware and voice-pack updates |

## Panasonic SDM Configuration (Optional)

For cloud firmware checks and voice-pack downloads, save your Panasonic SDM credentials in `~/.config/open-audioctl/technics-sdm.json` and the SDM CA certificate at `~/.config/open-audioctl/sdmcacert.pem`. To use a different certificate path, set `ca_cert_path` in the JSON file. If you set `XDG_CONFIG_HOME`, use that directory in place of `~/.config`.

Device controls and updates from local firmware files work without an SDM account.

## Optional Local Artwork

Save a PNG up to 2 MiB at `~/.local/share/open-audioctl/assets/technics/eah-az100.png`. Use `XDG_DATA_HOME` in place of `~/.local/share` if set. The widget uses the standard headphones icon by default.

## CLI & Fixture Mode

```bash
# Default live DriverRpc v1 stdio mode (invoked by open-audioctld)
open-audioctl-driver-technics

# Live mode with an explicit proxy override for Panasonic SDM requests
open-audioctl-driver-technics --proxy socks5h://127.0.0.1:1080

# Deterministic offline fixture mode (no BlueZ / network access)
open-audioctl-driver-technics --fixture-dir ./fixtures

# Offline model catalog JSON
open-audioctl-driver-technics models --json

# Print CLI usage
open-audioctl-driver-technics --help
```

## Proxy Configuration

For Panasonic SDM requests, use an HTTP CONNECT, SOCKS5, or SOCKS5h proxy. Set it in the KDE Plasma widget or pass `--proxy URL` when running the driver directly.
Without an explicit override, the driver checks the `proxy` setting in `technics-sdm.json`, then `OPEN_AUDIOCTL_PROXY`, `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, and `all_proxy` in order.

## Build & Verification

```bash
cargo fmt --all -- --check
cargo test --locked --workspace --all-features
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo tree -p open-audioctl-technics -e normal
bash -n packaging/PKGBUILD
```

## License

This project is licensed under MITNC-1.1 (`LicenseRef-MITNC-1.1`). See [LICENSE](LICENSE).
