# Technics EAH-AZ100 Wire Protocol Notes

Clean-room specification of the Airoha/Panasonic RACE protocol used by `open-audioctl-technics` for Technics `EAH-AZ100`.

## Discovery & Transport

- **Custom Bluetooth UUID:** `32bf2fe6-297c-4ceb-839c-1bf26a1155ac`
- **Primary transport:** Bluetooth Classic RFCOMM channel `21` (`Airoha_APP`, UUID `00000000-0000-0000-0099-aabbccddeeff`) with retry delays `0 ms`, `350 ms`, `700 ms`.
- **Fallback transport:** Airoha BLE GATT RACE characteristics (`write`: `43484152-2dab-3241-6972-6f6861424c45`, `notify`: `43484152-2dab-3141-6972-6f6861424c45`, max 240 bytes per write-without-response chunk). When RFCOMM fails with Linux `EBADE` (`52`) or `EPROTONOSUPPORT` (`93`) and GATT characteristics exist, the connector fails fast to BLE GATT.

## RACE Frame Format

Shared via `open-audioctl-airoha`:

| Offset | Size | Field |
|---|---|---|
| `0` | 1 | Channel start byte (`0x05` control, `0x15` active FOTA) |
| `1` | 1 | Packet type (`0x5A` command expecting response, `0x5B` response, `0x5C` no-resp command, `0x5D` indication) |
| `2..4` | 2 | Little-endian payload length + 2 (`2..=8192`) |
| `4..6` | 2 | Little-endian 16-bit RACE command ID |
| `6..` | N | Command payload |

## Key Command Groups

- **Batched read:** `0x00F0` (`CMD_GET_ALL_DATA`) queries multiple Panasonic getter IDs in one round-trip.
- **Outside sound:** `0x000A`/`0x000B` (`mode`, `ancLevel`, `ambientLevel`) + `0x0030` (`CMD_FIX_OUTSIDECTRL` commit), `0x0067`/`0x0068` (Adaptive ANC), `0x0021`/`0x0022` (Ambient mode + pause music), `0x0038`/`0x0039` (ANC adjust `-12..=8` × 0.5 dB), `0x0015`/`0x0016` (touch cycle bitmask).
- **Custom PEQ (`custom1`/`custom2`/`custom3` only):**
  - Preset select: `0x0901`/`0x0900` (`3` = `custom1`, `10` = `custom2`, `11` = `custom3`).
  - 9-band internal topology (`20 Hz` auto-compensation + 8 user bands `110, 250, 500, 1000, 2500, 4000, 8000, 12000 Hz`, `-10..=10 dB`) compiled to Q1.23/Q2.22 fixed-point biquad cascades across `44.1 / 48 / 88.2 / 96 kHz` (764 bytes).
  - Write sequence: `0x0E03` (live DSP preview) → Agent `0x0A03`/`0x0A01` (`0xE42C..=0xE42E`) + `0x09FD` save status → Agent `0x0A03`/`0x0A01` UI `NVKey` (`0xEF00..=0xEF02`) → `0x0D00` peer lookup + `0x0D01` AWS Partner relay (tolerating out-of-order `0x5D` indication before `0x5B` ack).
- **Touch Keymaps:** `0x0019` (`GET_KEYMAP`), `0x001A` (`SET_KEYMAP`), `0x001B` (`INIT_KEYMAP`) — 12-byte table per earbud covering music taps/long press, incoming call, and active call gestures.
- **Voice Prompts & Find Me:** `0x0043`/`0x0044`/`0x0045`/`0x0046`/`0x0048` (volume, mode prompt, per-device connection announcements by reversed 6-byte MAC), `0x0025` (voice guidance revision), `0x2C01` (Find Me per Agent/Partner side via `0x0CD4`).
- **Dual-TWS RHO FOTA:** `open-audioctl-airoha::run_tws_rho_fota` over Classic SPP (`>= 70%` battery required before start, `>= 40%` before commit, post-reboot `0x1C07` / `0x0025` verification). `JNZ1ZE 1.040` compares equal to SDM `00104000` (`1.040`).
