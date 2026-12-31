# Development, CLI & Advanced Configuration

## Building from Source

From this repository, with sibling `contract/` and `driver-common/` repositories, configure the local SDK and build on Linux. Install the development packages for D-Bus, libudev, and OpenSSL, plus `pkg-config`.

```bash
../contract/scripts/export-sdk.sh --dev-config .
cargo build --locked --workspace
```

With the driver installed and the device connected, use the session daemon through `open-audioctl`:

```bash
open-audioctl refresh --json
open-audioctl list --json
open-audioctl show DEVICE_ID --json
```

Replace `DEVICE_ID` with the ID from `list`.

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
