//! The hardware both halves have: key matrix and battery. The pins are the
//! same on both, with the columns in the opposite order.

use embassy_nrf::gpio::{AnyPin, Input, Level, Output, OutputDrive, Pull};
use embassy_nrf::interrupt::typelevel::Binding;
use embassy_nrf::interrupt::{self, InterruptExt, Priority};
use embassy_nrf::peripherals::{P0_14, P0_31, SAADC};
use embassy_nrf::saadc::{self, Input as _, Saadc};
use embassy_nrf::{Peri, Peripherals};
use embassy_time::Duration;
use esb_link::{COLS, ROWS};
use rmk::debounce::default_debouncer::DefaultDebouncer;
use rmk::input_device::adc::{AnalogEventType, NrfAdc};
use rmk::input_device::battery::BatteryProcessor;
use rmk::matrix::Matrix;

const ROW: usize = ROWS as usize;
const COL: usize = COLS as usize;

type HalfMatrix = Matrix<Input<'static>, Output<'static>, DefaultDebouncer<ROW, COL>, ROW, COL, true>;

/// Starts the chip. The radio keeps the highest interrupt priority: it has
/// about 0.1ms to answer a packet.
pub fn init() -> Peripherals {
    let mut config = embassy_nrf::config::Config::default();
    config.gpiote_interrupt_priority = Priority::P3;
    config.time_interrupt_priority = Priority::P3;
    interrupt::SAADC.set_priority(Priority::P3);
    interrupt::SPI2.set_priority(Priority::P3);
    embassy_nrf::init(config)
}

/// The key matrix. Rows are inputs, columns are driven (col2row diodes).
pub fn matrix(rows: [Peri<'static, AnyPin>; ROW], cols: [Peri<'static, AnyPin>; COL]) -> HalfMatrix {
    Matrix::new(
        rows.map(|pin| Input::new(pin, Pull::Down)),
        cols.map(|pin| Output::new(pin, Level::Low, OutputDrive::Standard)),
        DefaultDebouncer::new(),
    )
}

/// The battery gauge. Run both parts, and keep the returned output: it
/// switches the voltage divider on.
pub async fn battery(
    adc: Peri<'static, SAADC>,
    irqs: impl Binding<interrupt::typelevel::SAADC, saadc::InterruptHandler> + 'static,
    pin: Peri<'static, P0_31>,
    divider_enable: Peri<'static, P0_14>,
) -> (NrfAdc<'static, 1, 1>, BatteryProcessor, Output<'static>) {
    // XIAO's VBAT divider (1M / 510k) on P0_31, on while P0_14 is low
    let divider = Output::new(divider_enable, Level::Low, OutputDrive::Standard);
    let mut channel = saadc::ChannelConfig::single_ended(pin.degrade_saadc());
    // The divider's ~340k source impedance needs the longest acquisition time
    channel.time = saadc::Time::_40US;
    let saadc = Saadc::new(adc, irqs, saadc::Config::default(), [channel]);
    saadc.calibrate().await;
    let adc = NrfAdc::new(saadc, [AnalogEventType::Battery], [0], Duration::from_secs(12), None);
    (adc, BatteryProcessor::new(510, 1510), divider)
}
