//! Dongle, ESB firmware: holds the keymap and is the keyboard the computer
//! sees. Both halves send to it.

#![no_std]
#![no_main]

mod common;
mod dongle_link;
#[path = "../keymap.rs"]
mod keymap;
#[path = "../pointing_mode.rs"]
mod pointing_mode;

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_nrf::config::HfclkSource;
use embassy_nrf::interrupt::{self, InterruptExt, Priority};
use embassy_nrf::nvmc::Nvmc;
use embassy_nrf::peripherals::USBD;
use embassy_nrf::usb::Driver;
use embassy_nrf::usb::vbus_detect::HardwareVbusDetect;
use embassy_nrf::{bind_interrupts, usb};
use rmk::config::{DeviceConfig, PositionalConfig, RmkConfig, StorageConfig, VialConfig};
use rmk::host::HostService;
use rmk::input_device::pointing::{PointingProcessor, PointingProcessorConfig};
use rmk::keyboard::Keyboard;
use rmk::storage::async_flash_wrapper;
use rmk::usb::UsbTransport;
use rmk::watchdog::Nrf52Watchdog;
use rmk::{KeymapData, initialize_keymap_and_storage, run_all};

use dongle_link::{DongleLinkRunner, RadioInterrupt};

include!(concat!(env!("OUT_DIR"), "/config_generated.rs"));

bind_interrupts!(struct Irqs {
    USBD => usb::InterruptHandler<USBD>;
    CLOCK_POWER => usb::vbus_detect::InterruptHandler;
    RADIO => RadioInterrupt;
    TIMER1 => RadioInterrupt;
});

/// Hold the left G position (row 1, col 5) to unlock Vial, as in the BLE
/// firmware (central.rs).
const UNLOCK_KEYS: &[(u8, u8)] = &[(1, 5)];

/// A dongle has no probe attached, so a panic lights the XIAO's red LED
/// (P0_26, active low) instead of only logging over RTT.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let p0 = embassy_nrf::pac::P0;
    p0.outclr().write(|w| w.set_pin(26, true));
    p0.dirset().write(|w| w.set_pin(26, true));
    defmt::error!("{}", defmt::Display2Format(info));
    loop {
        cortex_m::asm::wfe();
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    info!("Toucan dongle (ESB)");
    let mut config = embassy_nrf::config::Config::default();
    // The radio is always listening and needs the crystal
    config.hfclk_source = HfclkSource::ExternalXtal;
    // The radio keeps the highest interrupt priority: it has about 0.1ms to
    // answer a packet
    config.gpiote_interrupt_priority = Priority::P3;
    config.time_interrupt_priority = Priority::P3;
    interrupt::USBD.set_priority(Priority::P2);
    interrupt::CLOCK_POWER.set_priority(Priority::P2);
    let p = embassy_nrf::init(config);

    let driver = Driver::new(p.USBD, Irqs, HardwareVbusDetect::new(Irqs));
    let device_config = DeviceConfig {
        vid: 0x4c4b,
        pid: 0x5443,
        manufacturer: "beekeeb",
        product_name: "Toucan",
        ..DeviceConfig::default()
    };
    // Apart from the BLE firmware's storage at 0xA0000, so that the bond
    // survives a try of this firmware
    let storage_config = StorageConfig {
        start_addr: 0xC0000,
        num_sectors: 32,
        ..Default::default()
    };
    let rmk_config = RmkConfig {
        device_config,
        vial_config: VialConfig::new(VIAL_KEYBOARD_ID, VIAL_KEYBOARD_DEF, UNLOCK_KEYS),
        storage_config,
    };

    let mut keymap_data = KeymapData::new(keymap::default_keymap());
    let mut behavior_config = keymap::behavior_config();
    let positional_config = PositionalConfig::default();
    let (keymap, mut storage) = initialize_keymap_and_storage(
        &mut keymap_data,
        async_flash_wrapper(Nvmc::new(p.NVMC)),
        &storage_config,
        &mut behavior_config,
        &positional_config,
    )
    .await;
    let mut keyboard = Keyboard::new(&keymap);
    let host_service = HostService::new(&keymap, &rmk_config);

    // Trackpad motion arrives from the right half; turn it into mouse reports
    let mut trackpad = PointingProcessor::new(&keymap, PointingProcessorConfig::default());
    trackpad.set_pointing_mode(pointing_mode::CURSOR);
    let mut pointing_mode = pointing_mode::PointingModeByLayer;

    let mut usb_transport =
        UsbTransport::new(driver, rmk_config.device_config.clone()).with_host_service(&host_service);
    let mut link = DongleLinkRunner::new(p.RADIO, p.TIMER1);
    let mut watchdog = Nrf52Watchdog::default_runner(p.WDT);

    run_all!(link, keyboard, trackpad, pointing_mode, usb_transport, storage, watchdog).await;
}
