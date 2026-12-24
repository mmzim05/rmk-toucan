//! The two ends of the link against each other, without a radio.

use aes::Aes128;
use esb_link::{
    Acked, DongleLink, Frame, HalfLink, HalfState, KeyChange, KeyboardState, Received, key_bit, key_changes,
};

const KEY: [u8; 16] = *b"0123456789abcdef";
const STATE: HalfState = HalfState {
    keys: 0x80_0001,
    dx: -300,
    dy: 7,
    battery: Some(83),
};
const KEYBOARD: KeyboardState = KeyboardState {
    layer: 4,
    sleeping: true,
    other_connected: true,
    other_battery: Some(61),
};

/// Different numbers on every call, and per seed.
fn random(seed: u8) -> impl FnMut() -> [u8; 8] {
    let mut calls = 0;
    move || {
        calls += 1;
        [seed, calls, 0, 0, 0, 0, 0, 0]
    }
}

fn half(key: [u8; 16], seed: u8) -> HalfLink<Aes128, impl FnMut() -> [u8; 8]> {
    HalfLink::new(key, 0, random(seed))
}

fn dongle(key: [u8; 16], seed: u8) -> DongleLink<Aes128, impl FnMut() -> [u8; 8]> {
    DongleLink::new(key, 0, random(seed))
}

/// Runs the handshake and delivers `STATE` as the first frame.
fn connect(
    half: &mut HalfLink<Aes128, impl FnMut() -> [u8; 8]>,
    dongle: &mut DongleLink<Aes128, impl FnMut() -> [u8; 8]>,
) -> Frame {
    let Received::Hello(welcome) = dongle.receive(&half.frame(&STATE)) else {
        panic!("the first frame is not a handshake");
    };
    assert_eq!(half.on_ack(&welcome), Acked::Rebuild);
    let frame = half.frame(&STATE);
    assert_eq!(dongle.receive(&frame), Received::State(STATE));
    frame
}

#[test]
fn state_travels_both_ways_after_the_handshake() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    connect(&mut half, &mut dongle);
    let answer = dongle.frame(&KEYBOARD).unwrap();
    assert_eq!(half.on_ack(&answer), Acked::Delivered(Some(KEYBOARD)));
}

#[test]
fn unknown_batteries_stay_unknown() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    connect(&mut half, &mut dongle);
    assert_eq!(
        dongle.receive(&half.frame(&HalfState::default())),
        Received::State(HalfState::default())
    );
    let answer = dongle.frame(&KeyboardState::default()).unwrap();
    assert_eq!(half.on_ack(&answer), Acked::Delivered(Some(KeyboardState::default())));
}

#[test]
fn frames_fit_the_radio_packet_and_hide_their_content() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    connect(&mut half, &mut dongle);
    let idle = half.frame(&HalfState::default());
    assert_eq!(idle.len(), 21);
    assert_ne!(idle[5..13], [0, 0, 0, 0, 0, 0, 0, 0xFF]);
    assert_eq!(dongle.frame(&KEYBOARD).unwrap().len(), 16);
}

#[test]
fn a_repeated_frame_is_not_new_state() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    let frame = connect(&mut half, &mut dongle);
    assert_eq!(dongle.receive(&frame), Received::Repeat);
}

#[test]
fn an_older_frame_is_rejected() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    let old = connect(&mut half, &mut dongle);
    dongle.receive(&half.frame(&STATE));
    assert_eq!(dongle.receive(&old), Received::Invalid);
}

#[test]
fn a_changed_frame_is_rejected() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    connect(&mut half, &mut dongle);
    let frame = half.frame(&STATE);
    for i in 0..frame.len() {
        let mut changed = frame.clone();
        changed[i] ^= 1;
        assert_eq!(dongle.receive(&changed), Received::Invalid, "byte {i}");
    }
    assert_eq!(dongle.receive(&frame), Received::State(STATE));
}

#[test]
fn another_key_cannot_deliver_state() {
    let (mut half, mut dongle) = (half(*b"another key 1234", 1), dongle(KEY, 2));
    let Received::Hello(welcome) = dongle.receive(&half.frame(&STATE)) else {
        panic!("a handshake needs no key");
    };
    assert_eq!(half.on_ack(&welcome), Acked::Rebuild);
    assert_eq!(dongle.receive(&half.frame(&STATE)), Received::Invalid);
    assert_eq!(dongle.frame(&KEYBOARD), None);
}

#[test]
fn a_replayed_session_is_rejected() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    let hello = half.frame(&STATE);
    let recorded = connect(&mut half, &mut dongle);

    assert!(matches!(dongle.receive(&hello), Received::Hello(_)));
    assert_eq!(dongle.receive(&recorded), Received::Repeat);
    dongle.receive(&half.frame(&STATE));
    assert_eq!(dongle.receive(&recorded), Received::Invalid);
}

#[test]
fn a_foreign_handshake_does_not_break_the_session() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    connect(&mut half, &mut dongle);
    assert!(matches!(
        dongle.receive(&[1, 9, 9, 9, 9, 9, 9, 9, 9]),
        Received::Hello(_)
    ));
    assert_eq!(dongle.receive(&half.frame(&STATE)), Received::State(STATE));
}

#[test]
fn a_repeated_hello_gets_the_same_welcome() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    let hello = half.frame(&STATE);
    assert_eq!(dongle.receive(&hello), dongle.receive(&hello));
}

#[test]
fn an_echo_of_the_frame_is_not_a_delivery() {
    let (mut half, mut dongle) = (half(KEY, 1), dongle(KEY, 2));
    connect(&mut half, &mut dongle);
    let frame = half.frame(&STATE);
    assert_eq!(half.on_ack(&frame), Acked::Resend);
}

#[test]
fn a_restarted_half_connects_again() {
    let mut dongle = dongle(KEY, 2);
    connect(&mut half(KEY, 1), &mut dongle);
    connect(&mut half(KEY, 3), &mut dongle);
}

#[test]
fn a_restarted_dongle_is_noticed() {
    let mut half = half(KEY, 1);
    connect(&mut half, &mut dongle(KEY, 2));

    let mut restarted = dongle(KEY, 3);
    for _ in 0..15 {
        assert_eq!(restarted.receive(&half.frame(&STATE)), Received::Invalid);
        assert_eq!(half.on_ack(&[]), Acked::Delivered(None));
    }
    assert_eq!(half.on_ack(&[]), Acked::Rebuild);
    connect(&mut half, &mut restarted);
}

#[test]
fn key_changes_are_the_difference_of_two_bitmaps() {
    let space = key_bit(3, 3).unwrap();
    let first = key_bit(0, 0).unwrap();
    let changes: Vec<_> = key_changes(space, first).collect();
    assert_eq!(
        changes,
        [
            KeyChange {
                row: 0,
                col: 0,
                pressed: true
            },
            KeyChange {
                row: 3,
                col: 3,
                pressed: false
            },
        ]
    );
}

#[test]
fn positions_outside_the_matrix_have_no_bit() {
    assert_eq!(key_bit(3, 5), Some(0x80_0000));
    assert_eq!(key_bit(4, 0), None);
    assert_eq!(key_bit(0, 6), None);
}
