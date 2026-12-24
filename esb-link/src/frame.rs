//! Frame layout and the state each side sends.

use heapless::Vec;

use crate::Nonce;

/// Longest frame, in bytes.
pub const MAX_FRAME: usize = 21;

/// A frame ready for the radio.
pub type Frame = Vec<u8, MAX_FRAME>;

/// Battery byte for "no reading yet".
const BATTERY_UNKNOWN: u8 = 0xFF;

const FLAG_SLEEPING: u8 = 1 << 0;
const FLAG_OTHER_CONNECTED: u8 = 1 << 1;

/// First byte of a frame.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    Hello = 1,
    Welcome = 2,
    Half = 3,
    Dongle = 4,
}

/// What a half reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HalfState {
    /// Pressed keys, see [`key_bit`](crate::key_bit).
    pub keys: u32,
    /// Trackpad motion since the last delivered frame.
    pub dx: i16,
    pub dy: i16,
    /// Battery level in percent.
    pub battery: Option<u8>,
}

impl HalfState {
    pub(crate) fn encode(&self) -> [u8; 8] {
        let [k0, k1, k2, _] = self.keys.to_le_bytes();
        let [x0, x1] = self.dx.to_le_bytes();
        let [y0, y1] = self.dy.to_le_bytes();
        [k0, k1, k2, x0, x1, y0, y1, self.battery.unwrap_or(BATTERY_UNKNOWN)]
    }

    pub(crate) fn decode([k0, k1, k2, x0, x1, y0, y1, battery]: [u8; 8]) -> Self {
        Self {
            keys: u32::from_le_bytes([k0, k1, k2, 0]),
            dx: i16::from_le_bytes([x0, x1]),
            dy: i16::from_le_bytes([y0, y1]),
            battery: decode_battery(battery),
        }
    }
}

/// What the dongle reports back to a half.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyboardState {
    /// Active layer.
    pub layer: u8,
    /// The keyboard has been idle long enough to save power.
    pub sleeping: bool,
    /// The dongle is hearing the other half.
    pub other_connected: bool,
    /// Battery level of the other half, in percent.
    pub other_battery: Option<u8>,
}

impl KeyboardState {
    pub(crate) fn encode(&self) -> [u8; 3] {
        let mut flags = 0;
        if self.sleeping {
            flags |= FLAG_SLEEPING;
        }
        if self.other_connected {
            flags |= FLAG_OTHER_CONNECTED;
        }
        [self.layer, self.other_battery.unwrap_or(BATTERY_UNKNOWN), flags]
    }

    pub(crate) fn decode([layer, battery, flags]: [u8; 3]) -> Self {
        Self {
            layer,
            sleeping: flags & FLAG_SLEEPING != 0,
            other_connected: flags & FLAG_OTHER_CONNECTED != 0,
            other_battery: decode_battery(battery),
        }
    }
}

fn decode_battery(level: u8) -> Option<u8> {
    (level != BATTERY_UNKNOWN).then_some(level)
}

/// Joins the parts of a frame. Every frame of this protocol fits `MAX_FRAME`;
/// bytes past it would be dropped, and the receiver would reject the frame.
pub(crate) fn build(kind: Kind, parts: &[&[u8]]) -> Frame {
    core::iter::once(kind as u8)
        .chain(parts.iter().flat_map(|part| part.iter().copied()))
        .take(MAX_FRAME)
        .collect()
}

pub(crate) fn parse_hello(frame: &[u8]) -> Option<Nonce> {
    let (&kind, half_random) = frame.split_first()?;
    if kind != Kind::Hello as u8 {
        return None;
    }
    half_random.try_into().ok()
}

/// The half's and the dongle's random number.
pub(crate) fn parse_welcome(frame: &[u8]) -> Option<(Nonce, Nonce)> {
    let (&kind, randoms) = frame.split_first()?;
    if kind != Kind::Welcome as u8 || randoms.len() != 16 {
        return None;
    }
    let (half, dongle) = randoms.split_at(8);
    Some((half.try_into().ok()?, dongle.try_into().ok()?))
}
