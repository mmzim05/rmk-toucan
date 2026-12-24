//! Left half, ESB firmware: key matrix and status display. The keymap runs on
//! the dongle, which sends the layer and the right half's battery back.

#![no_std]
#![no_main]

mod common;
#[path = "../display.rs"]
mod display;
mod half_board;
mod half_link;
// The keymap runs on the dongle. The display only needs the number of layers.
#[allow(dead_code)]
#[path = "../keymap.rs"]
mod keymap;

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_nrf::gpio::{Level, Output, OutputDrive};
use embassy_nrf::peripherals::SPI2;
use embassy_nrf::{bind_interrupts, saadc, spim};
use embassy_time::Duration;
use panic_probe as _;
use rmk::display::DisplayProcessor;
use rmk::run_all;
use rmk::watchdog::Nrf52Watchdog;

use half_link::{HalfLinkRunner, RadioInterrupt};

bind_interrupts!(struct Irqs {
    SAADC => saadc::InterruptHandler;
    SPI2 => spim::InterruptHandler<SPI2>;
    RADIO => RadioInterrupt;
    TIMER1 => RadioInterrupt;
});

/// The left half's radio pipe.
const PIPE: u8 = 0;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    info!("Toucan left half (ESB)");
    let p = half_board::init();

    let mut matrix = half_board::matrix(
        [p.P0_19.into(), p.P0_28.into(), p.P1_01.into(), p.P0_29.into()],
        [
            p.P0_09.into(),
            p.P0_04.into(),
            p.P0_10.into(),
            p.P0_05.into(),
            p.P1_11.into(),
            p.P1_12.into(),
        ],
    );
    let (mut battery_adc, mut battery, _divider) = half_board::battery(p.SAADC, Irqs, p.P0_31, p.P0_14).await;

    // Status display: Sharp LCD on SCK P1_13, MOSI P1_15, CS P0_03 (active
    // high). Redrawing every second keeps the panel's VCOM toggling.
    let mut spi_config = spim::Config::default();
    spi_config.frequency = spim::Frequency::M1;
    spi_config.mode = spim::MODE_0;
    spi_config.bit_order = spim::BitOrder::LsbFirst;
    let spi = spim::Spim::new_txonly(p.SPI2, Irqs, p.P1_13, p.P1_15, spi_config);
    let cs = Output::new(p.P0_03, Level::Low, OutputDrive::Standard);
    let mut display = DisplayProcessor::with_renderer(display::SharpLcd::new(spi, cs), display::StatusRenderer)
        .with_render_interval(Duration::from_secs(1));

    let mut link = HalfLinkRunner::new(p.RADIO, p.TIMER1, PIPE);
    let mut watchdog = Nrf52Watchdog::default_runner(p.WDT);

    run_all!(matrix, link, battery_adc, battery, display, watchdog).await;
}
