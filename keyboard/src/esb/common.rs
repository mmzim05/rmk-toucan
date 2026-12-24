//! Radio settings, hardware AES and random numbers, shared by the halves and
//! the dongle.
//!
//! Pipe 0 is the left half, pipe 1 the right half.

use embassy_nrf::{Peri, pac, peripherals, rng};
use embassy_nrf_esb::addresses::EsbAddresses;
use embassy_nrf_esb::config::{Channel, EsbConfig, RetransmitConfig, TxPower};
use esb_link::cipher::array::Array;
use esb_link::cipher::consts::{U1, U16};
use esb_link::cipher::inout::InOut;
use esb_link::cipher::{
    Block, BlockCipherEncBackend, BlockCipherEncClosure, BlockCipherEncrypt, BlockSizeUser, Key, KeyInit, KeySizeUser,
    ParBlocksSizeUser,
};

include!(concat!(env!("OUT_DIR"), "/link_key.rs"));

/// Longest payload the radio accepts. `esb_link::MAX_FRAME` has to fit.
const PAYLOAD_LEN: u8 = 28;
const _: () = assert!(esb_link::MAX_FRAME <= PAYLOAD_LEN as usize);

/// Packet buffer: 4 bytes of driver header plus the payload.
pub const BUFFER_LEN: usize = 4 + PAYLOAD_LEN as usize;

/// 2478 MHz, above Wi-Fi channel 11.
const CHANNEL: Channel = Channel(78);

/// Radio settings. Both halves can send at the same moment; the retransmit
/// delay differs per pipe, so that they do not collide again. It also has to
/// stay well above the ACK timeout: the driver can miss a retransmit when both
/// timers fire together.
pub fn radio_config(pipe: u8) -> EsbConfig {
    EsbConfig {
        channel: CHANNEL,
        retransmit: RetransmitConfig {
            count: 3,
            delay_us: 600 + 150 * u16::from(pipe),
        },
        // Measured from the end of the packet to the end of the ACK, which
        // carries up to 16 bytes. The driver's 120us default is only just
        // enough for that.
        ack_timeout_us: 200,
        tx_power: TxPower::Pos8dBm,
        ..EsbConfig::default().with_payload_length(PAYLOAD_LEN)
    }
}

/// On-air addresses: the same on all three boards.
pub fn addresses() -> EsbAddresses {
    const BASE0: [u8; 4] = [0x54, 0x6F, 0x75, 0x63];
    const BASE1: [u8; 4] = [0x61, 0x6E, 0x4B, 0x62];
    const PREFIXES: [u8; 8] = [0x35, 0xC6, 0x39, 0xCA, 0x2D, 0xD2, 0x4B, 0xB4];
    defmt::unwrap!(EsbAddresses::new(BASE0, BASE1, PREFIXES, 2).ok())
}

/// Eight bytes from the hardware random number generator.
pub fn random() -> [u8; 8] {
    // SAFETY: this function is the only user of the RNG, and it finishes
    // before anything else runs.
    let peripheral: Peri<'_, peripherals::RNG> = unsafe { peripherals::RNG::steal() };
    let mut rng = rng::Rng::new_blocking(peripheral);
    rng.set_bias_correction(true);
    let mut bytes = [0; 8];
    rng.blocking_fill_bytes(&mut bytes);
    bytes
}

/// AES-128 in the radio chip's ECB peripheral. A block takes a few
/// microseconds, where software needs far longer.
pub struct EcbAes {
    key: [u8; 16],
}

/// What the ECB peripheral reads and writes through `ECBDATAPTR`.
#[repr(C, align(4))]
struct EcbData {
    key: [u8; 16],
    cleartext: [u8; 16],
    ciphertext: [u8; 16],
}

impl KeySizeUser for EcbAes {
    type KeySize = U16;
}

impl BlockSizeUser for EcbAes {
    type BlockSize = U16;
}

impl ParBlocksSizeUser for EcbAes {
    type ParBlocksSize = U1;
}

impl KeyInit for EcbAes {
    fn new(key: &Key<Self>) -> Self {
        Self { key: (*key).into() }
    }
}

impl BlockCipherEncrypt for EcbAes {
    fn encrypt_with_backend(&self, f: impl BlockCipherEncClosure<BlockSize = U16>) {
        f.call(self)
    }
}

impl BlockCipherEncBackend for EcbAes {
    fn encrypt_block(&self, mut block: InOut<'_, '_, Block<Self>>) {
        let mut data = EcbData {
            key: self.key,
            cleartext: block.clone_in().into(),
            ciphertext: [0; 16],
        };
        let ecb = pac::ECB;
        ecb.ecbdataptr().write_value(&raw mut data as u32);
        ecb.events_endecb().write_value(0);
        // The peripheral must see `data` complete before it starts, and the
        // result must be read after it is done
        cortex_m::asm::dmb();
        ecb.tasks_startecb().write_value(1);
        while ecb.events_endecb().read() == 0 {}
        cortex_m::asm::dmb();
        // SAFETY: `ciphertext` is initialized memory. The volatile read keeps
        // the compiler from assuming it still holds the zeros from above.
        let ciphertext = unsafe { (&raw const data.ciphertext).read_volatile() };
        *block.get_out() = Array::from(ciphertext);
    }
}
