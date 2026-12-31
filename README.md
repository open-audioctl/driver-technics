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

## Supported Models

| Model | Connection | Features |
|---|---|---|
| Technics EAH-AZ100 | Bluetooth Classic with BLE fallback | ANC, Ambient and Adaptive ANC, 8-band parametric EQ with three custom presets, Dolby spatial audio and head tracking, wearing detection, touch gestures, Voice Focus AI, Find Me, multipoint, LDAC, LE Audio, and firmware and voice-pack updates |

## Documentation

- [Development, CLI & Advanced Configuration](docs/development.md) — building from source, optional Panasonic SDM cloud configuration, proxy setup, custom local artwork, CLI/fixture mode, and verification commands.

## License

This project is licensed under MITNC-1.1 (`LicenseRef-MITNC-1.1`). See [LICENSE](LICENSE).
