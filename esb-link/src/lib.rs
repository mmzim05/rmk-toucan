//! Link protocol between the two Toucan halves and their USB dongle.
//!
//! The halves transmit and the dongle answers inside the ESB acknowledgment.
//! This crate builds and checks the frames; it does no radio work, so it runs
//! and is tested on the host.
//!
//! - A half sends its whole state (pressed keys, motion, battery), not key
//!   events. The dongle publishes the differences, so a lost frame is repaired
//!   by the next one and no key can stay stuck.
//! - Frames are encrypted and authenticated with AES-128-CCM. Each side adds a
//!   random number to a handshake, so every boot has its own session key and
//!   recorded frames cannot be replayed.
//!
//! ```text
//! HELLO    kind, half random (8)
//! WELCOME  kind, half random (8), dongle random (8)
//! HALF     kind, counter (4), encrypted HalfState (8), tag (8)
//! DONGLE   kind, counter (4), encrypted KeyboardState (3), tag (8)
//! ```

#![no_std]

mod dongle;
mod frame;
mod half;
mod keys;
mod session;

pub use cipher;
pub use dongle::{DongleLink, Received};
pub use frame::{Frame, HalfState, KeyboardState, MAX_FRAME};
pub use half::{Acked, HalfLink};
pub use keys::{COLS, KeyChange, ROWS, key_bit, key_changes};
pub use session::Aes128;

/// The secret shared by the two halves and the dongle.
pub type LinkKey = [u8; 16];

/// One side's contribution to a session key.
type Nonce = [u8; 8];
