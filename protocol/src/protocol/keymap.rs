//! Touch sensor keymap (`CMD_GET_KEYMAP = 0x0019`, `CMD_SET_KEYMAP = 0x001A`,
//! `CMD_INIT_KEYMAP = 0x001B`) for Technics `EAH-AZ100`
//! (12-byte music / incoming-call / talking gesture table per earbud).

use open_audioctl_transport::ByteStream;

use crate::protocol::commands::{CMD_GET_KEYMAP, CMD_INIT_KEYMAP, CMD_SET_KEYMAP, check_ok};
use crate::protocol::{RaceSession, TechnicsError};

/// Left earbud side byte.
pub const SIDE_LEFT: u8 = 0;
/// Right earbud side byte.
pub const SIDE_RIGHT: u8 = 1;

/// Full 12-byte gesture table for one earbud:
/// `[0..4]` = music (`single`, `double`, `triple`, `long`),
/// `[4..8]` = incoming call (`single`, unused, unused, `long`),
/// `[8..12]` = talking (unused, `double`, `triple`, `long`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarbudKeymap {
    /// Raw 12-byte gesture mapping table.
    pub raw: [u8; 12],
}

/// Wire action code -> stable option key for tap gestures.
pub const TAP_ACTIONS: &[(u8, &str)] = &[
    (16, "play_pause"),
    (17, "prev_track"),
    (18, "next_track"),
    (19, "vol_down"),
    (20, "vol_up"),
    (35, "outside_cycle"),
    (32, "anc"),
    (33, "ambient"),
    (34, "outside_off"),
    (39, "spatial_audio"),
    (37, "voice_assistant"),
    (0, "none"),
];

/// Wire action code -> stable option key for long-press gestures.
pub const LONG_PRESS_ACTIONS: &[(u8, &str)] = &[
    (35, "outside_cycle"),
    (32, "anc"),
    (33, "ambient"),
    (34, "outside_off"),
    (37, "voice_assistant"),
    (39, "spatial_audio"),
    (16, "play_pause"),
    (17, "prev_track"),
    (18, "next_track"),
    (19, "vol_down"),
    (20, "vol_up"),
    (36, "power_off"),
    (0, "none"),
];

/// Wire action code -> stable option key for incoming-call gestures.
pub const INCOMING_CALL_ACTIONS: &[(u8, &str)] =
    &[(48, "call_answer"), (49, "call_reject"), (0, "none")];

/// Wire action code -> stable option key for active-call gestures.
pub const TALKING_ACTIONS: &[(u8, &str)] = &[
    (65, "mute"),
    (66, "voice_focus_ai"),
    (19, "vol_down"),
    (20, "vol_up"),
    (35, "outside_cycle"),
    (32, "anc"),
    (33, "ambient"),
    (34, "outside_off"),
    (64, "call_end"),
    (0, "none"),
];

/// Gesture class determining which wire action codes are valid on `EAH-AZ100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureKind {
    /// Single/double/triple tap during music playback.
    Tap,
    /// Touch-and-hold during music playback.
    LongPress,
    /// Gesture during an incoming call.
    IncomingCall,
    /// Gesture during an active call.
    Talking,
}

impl GestureKind {
    /// Return the ordered list of `(wire_code, option_key)` entries allowed for this gesture class.
    #[must_use]
    pub const fn actions(self) -> &'static [(u8, &'static str)] {
        match self {
            Self::Tap => TAP_ACTIONS,
            Self::LongPress => LONG_PRESS_ACTIONS,
            Self::IncomingCall => INCOMING_CALL_ACTIONS,
            Self::Talking => TALKING_ACTIONS,
        }
    }
}

/// Logical UI group for touch gesture controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureGroup {
    /// General/music gestures on the left earbud.
    LeftMusic,
    /// General/music gestures on the right earbud.
    RightMusic,
    /// Call gestures on the left earbud.
    LeftCall,
    /// Call gestures on the right earbud.
    RightCall,
}

/// Descriptor for one user-configurable touch gesture setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GestureSpec {
    /// Stable control ID (`"touchLeftSingle"`, …).
    pub id: &'static str,
    /// Earbud side byte (`SIDE_LEFT` or `SIDE_RIGHT`).
    pub side: u8,
    /// Offset in the 12-byte keymap array (`0..12`).
    pub offset: usize,
    /// Logical UI group.
    pub group: GestureGroup,
    /// Gesture class determining valid action values.
    pub kind: GestureKind,
}

/// All 18 configurable touch gestures across Left and Right earbuds (music + calls).
pub const GESTURE_SPECS: &[GestureSpec] = &[
    // General / music — Left
    GestureSpec {
        id: "touchLeftSingle",
        side: SIDE_LEFT,
        offset: 0,
        group: GestureGroup::LeftMusic,
        kind: GestureKind::Tap,
    },
    GestureSpec {
        id: "touchLeftDouble",
        side: SIDE_LEFT,
        offset: 1,
        group: GestureGroup::LeftMusic,
        kind: GestureKind::Tap,
    },
    GestureSpec {
        id: "touchLeftTriple",
        side: SIDE_LEFT,
        offset: 2,
        group: GestureGroup::LeftMusic,
        kind: GestureKind::Tap,
    },
    GestureSpec {
        id: "touchLeftLong",
        side: SIDE_LEFT,
        offset: 3,
        group: GestureGroup::LeftMusic,
        kind: GestureKind::LongPress,
    },
    // General / music — Right
    GestureSpec {
        id: "touchRightSingle",
        side: SIDE_RIGHT,
        offset: 0,
        group: GestureGroup::RightMusic,
        kind: GestureKind::Tap,
    },
    GestureSpec {
        id: "touchRightDouble",
        side: SIDE_RIGHT,
        offset: 1,
        group: GestureGroup::RightMusic,
        kind: GestureKind::Tap,
    },
    GestureSpec {
        id: "touchRightTriple",
        side: SIDE_RIGHT,
        offset: 2,
        group: GestureGroup::RightMusic,
        kind: GestureKind::Tap,
    },
    GestureSpec {
        id: "touchRightLong",
        side: SIDE_RIGHT,
        offset: 3,
        group: GestureGroup::RightMusic,
        kind: GestureKind::LongPress,
    },
    // Calls — Left
    GestureSpec {
        id: "touchLeftIncomingSingle",
        side: SIDE_LEFT,
        offset: 4,
        group: GestureGroup::LeftCall,
        kind: GestureKind::IncomingCall,
    },
    GestureSpec {
        id: "touchLeftIncomingLong",
        side: SIDE_LEFT,
        offset: 7,
        group: GestureGroup::LeftCall,
        kind: GestureKind::IncomingCall,
    },
    GestureSpec {
        id: "touchLeftTalkingDouble",
        side: SIDE_LEFT,
        offset: 9,
        group: GestureGroup::LeftCall,
        kind: GestureKind::Talking,
    },
    GestureSpec {
        id: "touchLeftTalkingTriple",
        side: SIDE_LEFT,
        offset: 10,
        group: GestureGroup::LeftCall,
        kind: GestureKind::Talking,
    },
    GestureSpec {
        id: "touchLeftTalkingLong",
        side: SIDE_LEFT,
        offset: 11,
        group: GestureGroup::LeftCall,
        kind: GestureKind::Talking,
    },
    // Calls — Right
    GestureSpec {
        id: "touchRightIncomingSingle",
        side: SIDE_RIGHT,
        offset: 4,
        group: GestureGroup::RightCall,
        kind: GestureKind::IncomingCall,
    },
    GestureSpec {
        id: "touchRightIncomingLong",
        side: SIDE_RIGHT,
        offset: 7,
        group: GestureGroup::RightCall,
        kind: GestureKind::IncomingCall,
    },
    GestureSpec {
        id: "touchRightTalkingDouble",
        side: SIDE_RIGHT,
        offset: 9,
        group: GestureGroup::RightCall,
        kind: GestureKind::Talking,
    },
    GestureSpec {
        id: "touchRightTalkingTriple",
        side: SIDE_RIGHT,
        offset: 10,
        group: GestureGroup::RightCall,
        kind: GestureKind::Talking,
    },
    GestureSpec {
        id: "touchRightTalkingLong",
        side: SIDE_RIGHT,
        offset: 11,
        group: GestureGroup::RightCall,
        kind: GestureKind::Talking,
    },
];

/// Look up a [`GestureSpec`] by control identifier.
#[must_use]
pub fn find_gesture_spec(id: &str) -> Option<&'static GestureSpec> {
    GESTURE_SPECS.iter().find(|s| s.id == id)
}

/// Convert a wire action byte to its stable option key for `kind`.
#[must_use]
pub fn action_byte_to_key(code: u8, kind: GestureKind) -> &'static str {
    kind.actions()
        .iter()
        .find(|(b, _)| *b == code)
        .map_or("none", |(_, key)| *key)
}

/// Convert a gesture option key to its Technics wire byte.
///
/// # Errors
///
/// Returns [`TechnicsError::InvalidArgs`] if `key` is unsupported for `kind`.
pub fn action_key_to_byte(key: &str, kind: GestureKind) -> Result<u8, TechnicsError> {
    kind.actions()
        .iter()
        .find(|(_, k)| *k == key)
        .map(|(b, _)| *b)
        .ok_or_else(|| {
            TechnicsError::InvalidArgs(format!("unsupported touch gesture action: {key}"))
        })
}

/// Parse a `CMD_GET_KEYMAP` (`0x0019`) indication payload:
/// `[status, side, sensor, 12 gesture bytes...]`.
#[must_use]
pub fn parse_keymap_indication(payload: &[u8]) -> Option<EarbudKeymap> {
    if payload.len() < 15 || payload[0] != 0 {
        return None;
    }
    let mut raw = [0u8; 12];
    raw.copy_from_slice(&payload[3..15]);
    Some(EarbudKeymap { raw })
}

/// Read one earbud's 12-byte touch keymap over RACE (`0x0019`).
pub async fn read_earbud_keymap<S: ByteStream>(
    session: &mut RaceSession<S>,
    side: u8,
) -> Option<EarbudKeymap> {
    let ind = session
        .exchange_indication(CMD_GET_KEYMAP, &[side, 0x00])
        .await
        .ok()?;
    parse_keymap_indication(&ind)
}

/// Update a single gesture slot while preserving the other 11 slots on that earbud.
///
/// # Errors
///
/// Returns [`TechnicsError`] on invalid gesture value, missing earbud, or device rejection.
pub async fn write_gesture_setting<S: ByteStream>(
    session: &mut RaceSession<S>,
    spec: &GestureSpec,
    action_key: &str,
) -> Result<(), TechnicsError> {
    let action_byte = action_key_to_byte(action_key, spec.kind)?;
    let mut km = read_earbud_keymap(session, spec.side)
        .await
        .ok_or_else(|| {
            TechnicsError::Protocol(format!("failed reading current keymap for {}", spec.id))
        })?;
    km.raw[spec.offset] = action_byte;
    let mut payload = Vec::with_capacity(14);
    payload.push(spec.side);
    payload.push(0x00);
    payload.extend_from_slice(&km.raw);
    let ind = session
        .exchange_indication(CMD_SET_KEYMAP, &payload)
        .await?;
    check_ok(&ind, "SET_KEYMAP")
}

/// Target earbuds for `CMD_INIT_KEYMAP` (`0x001B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKeymapTarget {
    /// Reset only the left earbud.
    Left,
    /// Reset only the right earbud.
    Right,
    /// Reset both earbuds.
    Both,
}

impl ResetKeymapTarget {
    /// Parse a target option string (`"left"`, `"right"`, `"both"`).
    ///
    /// # Errors
    ///
    /// Returns [`TechnicsError::InvalidArgs`] on unsupported target values.
    pub fn parse(target: &str) -> Result<Self, TechnicsError> {
        match target {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "both" => Ok(Self::Both),
            other => Err(TechnicsError::InvalidArgs(format!(
                "unsupported reset_keymap target: {other}"
            ))),
        }
    }
}

/// Reset touch gestures on Left, Right, or Both earbuds to factory defaults (`CMD_INIT_KEYMAP = 0x001B`).
///
/// # Errors
///
/// Returns [`TechnicsError`] on transport error or device rejection.
pub async fn write_reset_keymap<S: ByteStream>(
    session: &mut RaceSession<S>,
    target: ResetKeymapTarget,
) -> Result<(), TechnicsError> {
    let sides: &[u8] = match target {
        ResetKeymapTarget::Left => &[SIDE_LEFT],
        ResetKeymapTarget::Right => &[SIDE_RIGHT],
        ResetKeymapTarget::Both => &[SIDE_LEFT, SIDE_RIGHT],
    };
    for &side in sides {
        let ind = session
            .exchange_indication(CMD_INIT_KEYMAP, &[side, 0x00])
            .await?;
        check_ok(&ind, "INIT_KEYMAP")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_captured_az100_keymap_including_call_gestures() {
        // Live captured AZ100 right earbud:
        // music=[play_pause(16), next(18), prev(17), outside_cycle(35)]
        // incoming=[answer(48), 0, 0, reject(49)]
        // talking=[0, mute(65), voice_focus_ai(66), call_end(64)]
        let payload = [
            0x00, 0x01, 0x00, 0x10, 0x12, 0x11, 0x23, 0x30, 0x00, 0x00, 0x31, 0x00, 0x41, 0x42,
            0x40,
        ];
        let km = parse_keymap_indication(&payload).expect("keymap");
        assert_eq!(
            action_byte_to_key(km.raw[0], GestureKind::Tap),
            "play_pause"
        );
        assert_eq!(
            action_byte_to_key(km.raw[3], GestureKind::LongPress),
            "outside_cycle"
        );
        assert_eq!(
            action_byte_to_key(km.raw[4], GestureKind::IncomingCall),
            "call_answer"
        );
        assert_eq!(
            action_byte_to_key(km.raw[7], GestureKind::IncomingCall),
            "call_reject"
        );
        assert_eq!(action_byte_to_key(km.raw[9], GestureKind::Talking), "mute");
        assert_eq!(
            action_byte_to_key(km.raw[10], GestureKind::Talking),
            "voice_focus_ai"
        );
        assert_eq!(
            action_byte_to_key(km.raw[11], GestureKind::Talking),
            "call_end"
        );
        assert_eq!(
            action_key_to_byte("power_off", GestureKind::LongPress).expect("ok"),
            36
        );
        assert!(action_key_to_byte("power_off", GestureKind::Tap).is_err());
    }
}
