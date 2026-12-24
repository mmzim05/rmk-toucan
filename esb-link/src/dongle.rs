//! The link to one half as the dongle sees it.

use crate::frame::{self, Frame, HalfState, KeyboardState, Kind};
use crate::session::{Aes128, Opened, Session};
use crate::{LinkKey, Nonce};

/// What a received frame was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Received {
    /// New state from the half.
    State(HalfState),
    /// The last state again: the half missed the acknowledgment.
    Repeat,
    /// A handshake. Send this answer in the next acknowledgment.
    Hello(Frame),
    /// Not from this keyboard, or from an old session.
    Invalid,
}

/// A handshake the half has not used yet. The running session stays valid
/// until then, so a recorded or forged `HELLO` cannot break it.
struct Pending<C: Aes128> {
    half_random: Nonce,
    dongle_random: Nonce,
    session: Session<C>,
}

/// The dongle's end of the link to one half.
pub struct DongleLink<C: Aes128, R> {
    key: LinkKey,
    pipe: u8,
    random: R,
    session: Option<Session<C>>,
    pending: Option<Pending<C>>,
}

impl<C: Aes128, R: FnMut() -> [u8; 8]> DongleLink<C, R> {
    /// `random` must return unpredictable bytes: they stop old frames from
    /// being replayed.
    pub fn new(key: LinkKey, pipe: u8, random: R) -> Self {
        Self {
            key,
            pipe,
            random,
            session: None,
            pending: None,
        }
    }

    pub fn receive(&mut self, frame: &[u8]) -> Received {
        if let Some(half_random) = frame::parse_hello(frame) {
            return Received::Hello(self.welcome(half_random));
        }
        if let Some(session) = self.session.as_mut() {
            match session.open(Kind::Half, frame) {
                Opened::Fresh(body) => return Received::State(HalfState::decode(body)),
                Opened::Repeat => return Received::Repeat,
                Opened::Invalid => {}
            }
        }
        let Some(mut pending) = self.pending.take() else {
            return Received::Invalid;
        };
        if let Opened::Fresh(body) = pending.session.open(Kind::Half, frame) {
            self.session = Some(pending.session);
            return Received::State(HalfState::decode(body));
        }
        self.pending = Some(pending);
        Received::Invalid
    }

    /// The frame that carries `state` to the half, or `None` without a session.
    pub fn frame(&mut self, state: &KeyboardState) -> Option<Frame> {
        self.session.as_mut()?.seal(Kind::Dongle, state.encode())
    }

    /// Answers a `HELLO`. A repeated one gets the same answer, because the
    /// half may already be using it.
    fn welcome(&mut self, half_random: Nonce) -> Frame {
        let dongle_random = match &self.pending {
            Some(pending) if pending.half_random == half_random => pending.dongle_random,
            _ => {
                let dongle_random = (self.random)();
                self.pending = Some(Pending {
                    half_random,
                    dongle_random,
                    session: Session::new(&self.key, self.pipe, half_random, dongle_random),
                });
                dongle_random
            }
        };
        frame::build(Kind::Welcome, &[&half_random, &dongle_random])
    }
}
