//! Supported Technics hardware model profiles and discovery matchers.

use open_audioctl_contract::{DeviceKind, DiscoveredDevice, DiscoveredTransport};

/// Technics custom BLE/SPP service UUID advertised by `EAH-AZ100`
/// (distinct from generic Airoha UUIDs).
pub const TECHNICS_CUSTOM_UUID: &str = "32bf2fe6-297c-4ceb-839c-1bf26a1155ac";

const BLUETOOTH_AUDIO_UUIDS: [&str; 3] = [
    "0000110b-0000-1000-8000-00805f9b34fb", // A2DP Audio Sink
    "0000111e-0000-1000-8000-00805f9b34fb", // Hands-Free
    "00001108-0000-1000-8000-00805f9b34fb", // Headset
];

/// Standard Airoha SPP service UUID (`Airoha_APP`).
pub const AIROHA_SPP_UUID: &str = "00000000-0000-0000-0099-aabbccddeeff";

/// Airoha BLE GATT RACE write characteristic UUID.
pub const AIROHA_BLE_WRITE_UUID: &str = "43484152-2dab-3241-6972-6f6861424c45";

/// Airoha BLE GATT RACE notification characteristic UUID.
pub const AIROHA_BLE_NOTIFY_UUID: &str = "43484152-2dab-3141-6972-6f6861424c45";

/// Default Bluetooth Classic RFCOMM channel advertised as `Airoha_APP` on `EAH-AZ100`.
pub const TECHNICS_RFCOMM_CHANNEL: u8 = 21;

/// Backoff delays (ms) between consecutive RFCOMM connect attempts before falling back to BLE GATT.
pub const RFCOMM_RETRY_DELAYS_MS: [u64; 3] = [0, 350, 700];

/// Static metadata describing a supported Technics audio model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    /// Lowercase vendor slug (`"technics"`).
    pub vendor: &'static str,
    /// Canonical lowercase model slug (`"eah-az100"`).
    pub slug: &'static str,
    /// Human-readable marketing name.
    pub display_name: &'static str,
    /// Device form factor.
    pub kind: DeviceKind,
    /// Freedesktop theme icon fallback name.
    pub theme_icon: &'static str,
    /// Allowlisted local artwork asset identifier (`"technics/eah-az100"`).
    pub asset_id: &'static str,
    /// Default Bluetooth RFCOMM channel.
    pub rfcomm_channel: u8,
    /// Whether offline `mode-dry-run` is supported.
    pub supports_mode_dry_run: bool,
}

/// Technics `EAH-AZ100` model specification.
pub const EAH_AZ100: ModelSpec = ModelSpec {
    vendor: "technics",
    slug: "eah-az100",
    display_name: "Technics EAH-AZ100",
    kind: DeviceKind::Earbuds,
    theme_icon: "audio-headphones",
    asset_id: "technics/eah-az100",
    rfcomm_channel: TECHNICS_RFCOMM_CHANNEL,
    supports_mode_dry_run: false,
};

/// All Technics models supported by `open-audioctl-technics`.
pub const MODELS: &[ModelSpec] = &[EAH_AZ100];

/// Return `true` when `candidate` is a connected, unblocked Technics `EAH-AZ100` Bluetooth device.
#[must_use]
pub fn matches_device(candidate: &DiscoveredDevice) -> bool {
    let DiscoveredTransport::Bluetooth {
        name,
        uuids,
        connected,
        blocked,
        ..
    } = &candidate.transport
    else {
        return false;
    };
    if !*connected || *blocked {
        return false;
    }
    let name = name.trim();
    let name_matches =
        name.eq_ignore_ascii_case("EAH-AZ100") || name.eq_ignore_ascii_case(EAH_AZ100.display_name);
    if !(name_matches || name.is_empty()) {
        return false;
    }

    uuids.iter().any(|uuid| {
        uuid.eq_ignore_ascii_case(TECHNICS_CUSTOM_UUID)
            || (name_matches
                && BLUETOOTH_AUDIO_UUIDS
                    .iter()
                    .any(|profile| uuid.eq_ignore_ascii_case(profile)))
    })
}

/// Resolve the matching [`ModelSpec`] for a discovered device candidate without performing any I/O.
#[must_use]
pub fn match_model(candidate: &DiscoveredDevice) -> Option<&'static ModelSpec> {
    matches_device(candidate).then_some(&EAH_AZ100)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bt_candidate(
        name: &str,
        alias: Option<&str>,
        uuids: &[&str],
        connected: bool,
        blocked: bool,
    ) -> DiscoveredDevice {
        DiscoveredDevice {
            endpoint_id: "bt:AA:BB:CC:DD:EE:FF".to_owned(),
            transport: DiscoveredTransport::Bluetooth {
                address: "AA:BB:CC:DD:EE:FF".to_owned(),
                name: name.to_owned(),
                alias: alias.map(str::to_owned),
                modalias: None,
                uuids: uuids.iter().map(|s| (*s).to_owned()).collect(),
                company_ids: Vec::new(),
                connected,
                paired: true,
                blocked,
                battery_percent: None,
            },
        }
    }

    #[test]
    fn matches_by_name_or_custom_uuid_and_rejects_disconnected_or_blocked() {
        assert!(matches_device(&bt_candidate(
            "EAH-AZ100",
            None,
            &["0000110b-0000-1000-8000-00805f9b34fb"],
            true,
            false
        )));
        assert!(!matches_device(&bt_candidate(
            "Custom Renamed Earbuds",
            None,
            &[TECHNICS_CUSTOM_UUID],
            true,
            false
        )));
        assert!(!matches_device(&bt_candidate(
            "Headset",
            Some("Technics AZ100"),
            &[],
            true,
            false
        )));
        assert!(!matches_device(&bt_candidate(
            "EAH-AZ100",
            None,
            &[TECHNICS_CUSTOM_UUID],
            false,
            false
        )));
        assert!(!matches_device(&bt_candidate(
            "EAH-AZ100",
            None,
            &[TECHNICS_CUSTOM_UUID],
            true,
            true
        )));
        assert!(!matches_device(&bt_candidate(
            "WH-1000XM6",
            None,
            &[],
            true,
            false
        )));
    }
}
