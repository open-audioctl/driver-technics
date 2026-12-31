//! Wire enums and structured hardware identity/status types for Technics `EAH-AZ100`.

use std::str::FromStr;

use crate::protocol::TechnicsError;

/// Outside sound control mode (`CMD_GET_OUTSIDE_CTRL` / `CMD_SET_OUTSIDE_CTRL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideMode {
    /// Outside sound control disabled.
    Off,
    /// Active Noise Cancelling.
    Anc,
    /// Ambient sound passthrough.
    Ambient,
}

impl OutsideMode {
    /// Wire byte representation.
    #[must_use]
    pub const fn to_wire(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Anc => 1,
            Self::Ambient => 2,
        }
    }

    /// Decode wire byte representation.
    #[must_use]
    pub const fn from_wire(code: u8) -> Self {
        match code {
            1 => Self::Anc,
            2 => Self::Ambient,
            _ => Self::Off,
        }
    }

    /// Stable contract key (`"off"`, `"anc"`, `"ambient"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Anc => "anc",
            Self::Ambient => "ambient",
        }
    }
}

impl FromStr for OutsideMode {
    type Err = TechnicsError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "off" => Ok(Self::Off),
            "anc" => Ok(Self::Anc),
            "ambient" => Ok(Self::Ambient),
            other => Err(TechnicsError::InvalidArgs(format!(
                "unsupported technics mode: {other}"
            ))),
        }
    }
}

/// Ambient passthrough style (`CMD_GET_AMBIENT_MODE` / `CMD_SET_AMBIENT_MODE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbientMode {
    /// Natural wideband transparency (`0`).
    Transparent,
    /// Voice-focused attention mode (`1`).
    Attention,
}

impl AmbientMode {
    /// Wire byte representation.
    #[must_use]
    pub const fn to_wire(self) -> u8 {
        match self {
            Self::Transparent => 0,
            Self::Attention => 1,
        }
    }

    /// Decode wire byte.
    #[must_use]
    pub const fn from_wire(code: u8) -> Self {
        if code == 1 {
            Self::Attention
        } else {
            Self::Transparent
        }
    }

    /// Stable contract key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transparent => "transparent",
            Self::Attention => "attention",
        }
    }
}

impl FromStr for AmbientMode {
    type Err = TechnicsError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "transparent" => Ok(Self::Transparent),
            "attention" => Ok(Self::Attention),
            other => Err(TechnicsError::InvalidArgs(format!(
                "unsupported ambientMode: {other}"
            ))),
        }
    }
}

/// Earbud touch-cycle outside-sound bitmask (`CMD_GET_OUTSIDE_TOGGLE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideToggleMask {
    /// ANC <-> Off (`3`).
    AncOff,
    /// Ambient <-> Off (`5`).
    AmbientOff,
    /// ANC <-> Ambient (`6`).
    AncAmbient,
    /// ANC -> Ambient -> Off (`7`).
    All,
}

impl OutsideToggleMask {
    /// Wire bitmask byte.
    #[must_use]
    pub const fn to_wire(self) -> u8 {
        match self {
            Self::AncOff => 3,
            Self::AmbientOff => 5,
            Self::AncAmbient => 6,
            Self::All => 7,
        }
    }

    /// Decode wire bitmask byte.
    #[must_use]
    pub const fn from_wire(mask: u8) -> Self {
        match mask {
            3 => Self::AncOff,
            5 => Self::AmbientOff,
            6 => Self::AncAmbient,
            _ => Self::All,
        }
    }

    /// Stable contract key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AncOff => "anc_off",
            Self::AmbientOff => "ambient_off",
            Self::AncAmbient => "anc_ambient",
            Self::All => "all",
        }
    }
}

impl FromStr for OutsideToggleMask {
    type Err = TechnicsError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "anc_off" => Ok(Self::AncOff),
            "ambient_off" => Ok(Self::AmbientOff),
            "anc_ambient" => Ok(Self::AncAmbient),
            "all" => Ok(Self::All),
            other => Err(TechnicsError::InvalidArgs(format!(
                "unsupported outsideToggle: {other}"
            ))),
        }
    }
}

/// Voice assistant target (`CMD_GET_ASSISTANT` / `CMD_SET_ASSISTANT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceAssistant {
    /// Disabled (`0xFF`).
    Off,
    /// Native phone/host assistant (`1`).
    Device,
    /// Amazon Alexa (`2`).
    Alexa,
}

impl VoiceAssistant {
    /// Wire byte representation.
    #[must_use]
    pub const fn to_wire(self) -> u8 {
        match self {
            Self::Off => 0xFF,
            Self::Device => 1,
            Self::Alexa => 2,
        }
    }

    /// Decode wire byte representation.
    #[must_use]
    pub const fn from_wire(code: u8) -> Self {
        match code {
            1 => Self::Device,
            2 => Self::Alexa,
            _ => Self::Off,
        }
    }

    /// Stable contract key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Device => "device",
            Self::Alexa => "alexa",
        }
    }
}

impl FromStr for VoiceAssistant {
    type Err = TechnicsError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "off" => Ok(Self::Off),
            "device" => Ok(Self::Device),
            "alexa" => Ok(Self::Alexa),
            other => Err(TechnicsError::InvalidArgs(format!(
                "unsupported voiceAssistant: {other}"
            ))),
        }
    }
}

/// Hardware housing color reported by `CMD_GET_COLOR` (`0x0002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeviceColor {
    /// Blue (`1`).
    Blue,
    /// Dark blue (`2`).
    DarkBlue,
    /// Orange (`4`).
    Orange,
    /// Green (`7`).
    Green,
    /// Gray (`8`).
    Gray,
    /// Black (`11`).
    Black,
    /// Gold (`14`).
    Gold,
    /// Pink (`16`).
    Pink,
    /// Red (`18`).
    Red,
    /// Silver (`19`).
    Silver,
    /// Brown (`20`).
    Brown,
    /// Purple (`22`).
    Purple,
    /// White (`23`).
    White,
    /// Yellow (`25`).
    Yellow,
    /// Unspecified or unknown color code.
    Unknown(u8),
}

impl DeviceColor {
    /// Decode wire byte.
    #[must_use]
    pub const fn from_wire(code: u8) -> Self {
        match code {
            1 => Self::Blue,
            2 => Self::DarkBlue,
            4 => Self::Orange,
            7 => Self::Green,
            8 => Self::Gray,
            11 => Self::Black,
            14 => Self::Gold,
            16 => Self::Pink,
            18 => Self::Red,
            19 => Self::Silver,
            20 => Self::Brown,
            22 => Self::Purple,
            23 => Self::White,
            25 => Self::Yellow,
            other => Self::Unknown(other),
        }
    }

    /// Stable i18n suffix key.
    #[must_use]
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Blue => "color.blue",
            Self::DarkBlue => "color.dark_blue",
            Self::Orange => "color.orange",
            Self::Green => "color.green",
            Self::Gray => "color.gray",
            Self::Black => "color.black",
            Self::Gold => "color.gold",
            Self::Pink => "color.pink",
            Self::Red => "color.red",
            Self::Silver => "color.silver",
            Self::Brown => "color.brown",
            Self::Purple => "color.purple",
            Self::White => "color.white",
            Self::Yellow => "color.yellow",
            Self::Unknown(_) => "color.unknown",
        }
    }
}

/// Decoded active Bluetooth audio codec from `CMD_GET_CODEC_INFO` (`0x0012`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveCodecInfo {
    /// No active audio stream (`0`).
    Idle,
    /// Active recognized codec with optional bitrate in kbps.
    Known {
        /// Codec name (`"LDAC"`, `"AAC"`, `"SBC"`, …).
        name: &'static str,
        /// Optional bitrate in kbps.
        kbps: Option<u32>,
    },
    /// Active stream using an unrecognized wire codec byte.
    Unknown(u8),
    /// Codec query failed or returned an error status.
    Unavailable,
}

/// Live TWS earbud and charging case battery readings over RACE.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TwsBatteryReading {
    /// Left earbud charge percentage (`0..=100`).
    pub left: Option<u8>,
    /// Right earbud charge percentage (`0..=100`).
    pub right: Option<u8>,
    /// Charging cradle percentage (`0..=100`).
    pub case: Option<u8>,
    /// Whether the Agent earbud is currently the Right side.
    pub agent_is_right: bool,
    /// Whether the Partner earbud is connected.
    pub partner_exists: bool,
}

/// Hardware and firmware identity snapshot read over Airoha/Panasonic RACE.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TechnicsDeviceIdentity {
    /// Little-endian hardware model ID (`0x00A0` = JP, `0x00A1` = Global).
    pub model_id: Option<u16>,
    /// Whether the Agent earbud is the Right channel.
    pub agent_is_right: bool,
    /// Whether the AWS Partner earbud is currently connected.
    pub partner_exists: bool,
    /// Left earbud firmware string from `0x1C07`.
    pub fw_left: Option<String>,
    /// Right earbud firmware string from `0x1C07`.
    pub fw_right: Option<String>,
    /// Charging cradle firmware string from `0x0061`.
    pub cradle_fw: Option<String>,
    /// Voice prompt language string from `0x0025`.
    pub voice_lang: Option<String>,
    /// Left earbud battery percentage (`0..=100`).
    pub battery_left: Option<u8>,
    /// Right earbud battery percentage (`0..=100`).
    pub battery_right: Option<u8>,
}

impl TechnicsDeviceIdentity {
    /// Return `true` when the connected unit is the Japanese `EAH-AZ100` model (`0x00A0`).
    #[must_use]
    pub const fn is_jp_model(&self) -> bool {
        matches!(self.model_id, Some(0x00A0))
    }
}
