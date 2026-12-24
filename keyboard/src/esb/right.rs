//! Right half, ESB firmware: key matrix and trackpad. The dongle sends the
//! layer and the sleep state back, which switch the trackpad's power.

#![no_std]
#![no_main]

mod common;
mod half_board;
mod half_link;
#[path = "../trackpad.rs"]
mod trackpad;

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_nrf::gpio::{Input, Level, Output, OutputDrive, Pull};
use embassy_nrf::peripherals::SPI2;
use embassy_nrf::{bind_interrupts, saadc, spim};
use panic_probe as _;
use rmk::run_all;
use rmk::watchdog::Nrf52Watchdog;

use half_link::{HalfLinkRunner, RadioInterrupt};

bind_interrupts!(struct Irqs {
    SAADC => saadc::InterruptHandler;
    SPI2 => spim::InterruptHandler<SPI2>;
    RADIO => RadioInterrupt;
    TIMER1 => RadioInterrupt;
});

/// The right half's radio pipe.
const PIPE: u8 = 1;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    info!("Toucan right half (ESB)");
    let p = half_board::init();

    // Mirrored: column 0 is the innermost
    let mut matrix = half_board::matrix(
        [p.P0_19.into(), p.P0_28.into(), p.P1_01.into(), p.P0_29.into()],
        [
            p.P1_12.into(),
            p.P1_11.into(),
            p.P0_05.into(),
            p.P0_10.into(),
            p.P0_04.into(),
            p.P0_09.into(),
        ],
    );
    let (mut battery_adc, mut battery, _divider) = half_board::battery(p.SAADC, Irqs, p.P0_31, p.P0_14).await;

    // Cirque Pinnacle on SPI: SCK P1_13, MISO P1_14, MOSI P1_15, CS P0_03
    // (active low), data ready on P0_02
    let mut spi_config = spim::Config::default();
    spi_config.frequency = spim::Frequency::M1;
    spi_config.mode = spim::MODE_1;
    let spi = spim::Spim::new(p.SPI2, Irqs, p.P1_13, p.P1_14, p.P1_15, spi_config);
    let cs = Output::new(p.P0_03, Level::High, OutputDrive::Standard);
    let data_ready = Input::new(p.P0_02, Pull::None);
    let mut trackpad = trackpad::Trackpad::new(spi, cs, data_ready);

    let mut link = HalfLinkRunner::new(p.RADIO, p.TIMER1, PIPE);
    let mut watchdog = Nrf52Watchdog::default_runner(p.WDT);

    run_all!(matrix, link, trackpad, battery_adc, battery, watchdog).await;
}
