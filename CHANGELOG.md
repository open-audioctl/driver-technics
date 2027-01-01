# Changelog

This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and uses [Semantic Versioning](https://semver.org/).

## [1.2.1] - 2027-01-01

### Fixed
- Report a closed Bluetooth connection separately from communication failures.

## [1.2.0] - 2027-01-01
### Changed
- Check EAH-AZ100 Bluetooth identity and audio profiles. Ignore aliases and conflicting model names.

## [1.1.3] - 2027-01-01

### Added
- Firmware checks and downloads now support HTTPS proxies, HTTP Basic proxy authentication and SOCKS5 authentication (RFC 1929).

## [1.1.2] - 2026-12-31

### Fixed
- `Cargo.lock` SDK patch entries for `--locked` CI and `.deb` release builds.

## [1.1.1] - 2026-12-31

### Fixed
- Formatting (`rustfmt`) and release version metadata (`Cargo.toml`, `PKGBUILD`, `CHANGELOG.md`).

## [1.1.0] - 2026-12-31

### Added
- 15-language embedded localization catalogs (`en`, `ru`, `zh-CN`, `zh-TW`, `ja`, `ko`, `ar`, `es`, `fr`, `de`, `pt`, `it`, `tr`, `pl`, `uk`).

## [1.0.0] - 2026-12-31

### Added

- EAH-AZ100 controls over RFCOMM with BLE GATT fallback, including noise control and custom PEQ.
- Separate firmware and voice guidance actions with optional Panasonic SDM configuration.
