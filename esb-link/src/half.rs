//! The link as a half sees it.

use crate::frame::{self, Frame, HalfState, KeyboardState, Kind};
use crate::session::{Aes128, Opened, Session};
use crate::{LinkKey, Nonce};

/// Deliveries in a row without an answer that decrypts before the half starts
/// a new handshake. The dongle has forgotten the session, usually because it
/// was plugged in again. A busy dongle can miss a few answers, so this is not 1.
const MAX_UNANSWERED: u8 = 16;

/// What an acknowledgment means for the frame it answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acked {
    /// The dongle has the state. Its own state is included when it had one ready.
    Delivered(Option<KeyboardState>),
    /// Send the same frame again.
    Resend,
    /// The session changed: build the frame again with [`HalfLink::frame`].
    Rebuild,
}

/// A half's end of the link.
pub struct HalfLink<C: Aes128, R> {
    key: LinkKey,
    pipe: u8,
    random: R,
    half_random: Nonce,
    session: Option<Session<C>>,
    unanswered: u8,
}

impl<C: Aes128, R: FnMut() -> [u8; 8]> HalfLink<C, R> {
    /// `random` must return unpredictable bytes: they keep session keys unique.
    pub fn new(key: LinkKey, pipe: u8, mut random: R) -> Self {
        let half_random = random();
        Self {
            key,
            pipe,
            random,
            half_random,
            session: None,
            unanswered: 0,
        }
    }

    /// The frame that carries `state`, or a handshake frame while there is no
    /// session. Repeat it unchanged until [`Self::on_ack`] says otherwise.
    pub fn frame(&mut self, state: &HalfState) -> Frame {
        let sealed = self
            .session
            .as_mut()
            .and_then(|session| session.seal(Kind::Half, state.encode()));
        sealed.unwrap_or_else(|| {
            if self.session.is_some() {
                self.restart();
            }
            frame::build(Kind::Hello, &[&self.half_random])
        })
    }

    /// Handles the acknowledgment of the last frame. `payload` is empty when
    /// the dongle had nothing to say.
    pub fn on_ack(&mut self, payload: &[u8]) -> Acked {
        let welcome = frame::parse_welcome(payload).filter(|(half_random, _)| *half_random == self.half_random);
        let Some(session) = self.session.as_mut() else {
            let Some((half_random, dongle_random)) = welcome else {
                return Acked::Resend;
            };
            self.session = Some(Session::new(&self.key, self.pipe, half_random, dongle_random));
            self.unanswered = 0;
            return Acked::Rebuild;
        };
        if let Opened::Fresh(body) = session.open(Kind::Dongle, payload) {
            self.unanswered = 0;
            return Acked::Delivered(Some(KeyboardState::decode(body)));
        }

        self.unanswered += 1;
        if self.unanswered >= MAX_UNANSWERED {
            self.restart();
            return Acked::Rebuild;
        }
        // A second welcome was queued before the dongle saw this frame. Any
        // other payload is not an answer from the dongle: while its CPU is
        // stalled by a flash erase, its radio echoes frames back unread.
        if payload.is_empty() || welcome.is_some() {
            Acked::Delivered(None)
        } else {
            Acked::Resend
        }
    }

    fn restart(&mut self) {
        self.session = None;
        self.half_random = (self.random)();
        self.unanswered = 0;
    }
}
