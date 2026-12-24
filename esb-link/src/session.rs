//! Encryption of the frames that follow a handshake.

use ccm::Ccm;
use ccm::aead::AeadInOut;
use ccm::consts::{U8, U13, U16};
use cipher::{Array, BlockCipherEncrypt, BlockSizeUser, KeyInit, KeySizeUser};

use crate::frame::{self, Frame, Kind};
use crate::{LinkKey, Nonce};

const COUNTER_LEN: usize = 4;
const TAG_LEN: usize = 8;

/// An AES-128 block cipher: the radio chip's hardware, or software in tests.
pub trait Aes128: BlockCipherEncrypt + BlockSizeUser<BlockSize = U16> + KeyInit + KeySizeUser<KeySize = U16> {}

impl<T> Aes128 for T where T: BlockCipherEncrypt + BlockSizeUser<BlockSize = U16> + KeyInit + KeySizeUser<KeySize = U16> {}

/// Result of checking an encrypted frame.
pub(crate) enum Opened<const N: usize> {
    Fresh([u8; N]),
    /// The last frame again: its acknowledgment was lost.
    Repeat,
    Invalid,
}

/// One direction-aware encrypted session between a half and the dongle.
pub(crate) struct Session<C: Aes128> {
    ccm: Ccm<C, U8, U13>,
    pipe: u8,
    sent: u32,
    received: u32,
}

impl<C: Aes128> Session<C> {
    pub(crate) fn new(key: &LinkKey, pipe: u8, half_random: Nonce, dongle_random: Nonce) -> Self {
        let mut session_key = Array::default();
        session_key[..8].copy_from_slice(&half_random);
        session_key[8..].copy_from_slice(&dongle_random);
        C::new(&(*key).into()).encrypt_block(&mut session_key);
        Self {
            ccm: Ccm::from(C::new(&session_key)),
            pipe,
            sent: 0,
            received: 0,
        }
    }

    /// Encrypts `body` under the next counter, or returns `None` when the
    /// counter is used up and the session needs a new key.
    pub(crate) fn seal<const N: usize>(&mut self, kind: Kind, mut body: [u8; N]) -> Option<Frame> {
        self.sent = self.sent.checked_add(1)?;
        let nonce = self.nonce(kind, self.sent);
        let tag = self
            .ccm
            .encrypt_inout_detached(&nonce, &[], body.as_mut_slice().into())
            .ok()?;
        Some(frame::build(kind, &[&self.sent.to_le_bytes(), &body, &tag]))
    }

    pub(crate) fn open<const N: usize>(&mut self, kind: Kind, frame: &[u8]) -> Opened<N> {
        match self.decrypt(kind, frame) {
            Some((counter, body)) if counter > self.received => {
                self.received = counter;
                Opened::Fresh(body)
            }
            Some((counter, _)) if counter == self.received => Opened::Repeat,
            _ => Opened::Invalid,
        }
    }

    fn decrypt<const N: usize>(&self, kind: Kind, frame: &[u8]) -> Option<(u32, [u8; N])> {
        let (&frame_kind, rest) = frame.split_first()?;
        if frame_kind != kind as u8 || rest.len() != COUNTER_LEN + N + TAG_LEN {
            return None;
        }
        let (counter, rest) = rest.split_at(COUNTER_LEN);
        let (body, tag) = rest.split_at(N);
        let counter = u32::from_le_bytes(counter.try_into().ok()?);
        let mut body: [u8; N] = body.try_into().ok()?;
        let tag: [u8; TAG_LEN] = tag.try_into().ok()?;
        self.ccm
            .decrypt_inout_detached(&self.nonce(kind, counter), &[], body.as_mut_slice().into(), &tag.into())
            .ok()?;
        Some((counter, body))
    }

    /// Unique per session key: the kind separates the two directions.
    fn nonce(&self, kind: Kind, counter: u32) -> Array<u8, U13> {
        let mut nonce = Array::default();
        nonce[0] = kind as u8;
        nonce[1] = self.pipe;
        nonce[2..2 + COUNTER_LEN].copy_from_slice(&counter.to_le_bytes());
        nonce
    }
}
