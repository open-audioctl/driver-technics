//! Localized `v1.0` contract snapshot builders for Technics `EAH-AZ100`.

pub mod controls;
pub mod device;
pub mod eq;
pub mod firmware;
pub mod overview;
pub mod voice;

use open_audioctl_contract::{ChoiceOption, Control, ControlPayload};

pub use controls::build_controls_section;
pub use device::build_device_section;
pub use eq::build_eq_section;
pub use overview::{build_battery_metrics, build_noise_section, build_overview};
pub use voice::build_voice_section;

pub(crate) fn opt(value: &str, label: &str, icon: Option<&str>) -> ChoiceOption {
    ChoiceOption {
        value: value.to_owned(),
        label: label.to_owned(),
        hint: None,
        icon: icon.map(str::to_owned),
        confirm: None,
    }
}

pub(crate) fn read_only_text(id: &str, label: &str, value: String, monospace: bool) -> Control {
    Control {
        id: id.to_owned(),
        label: label.to_owned(),
        hint: None,
        writable: false,
        disabled_reason: None,
        confirm: None,
        expects_reconnect: None,
        payload: ControlPayload::Text {
            value,
            monospace: monospace.then_some(true),
            url: None,
        },
    }
}
