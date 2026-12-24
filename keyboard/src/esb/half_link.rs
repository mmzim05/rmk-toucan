//! A half's side of the link: sends keys, motion and battery to the dongle,
//! and publishes the state that comes back as RMK events. The display and the
//! trackpad driver use those as they do in the BLE firmware.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use defmt::{error, info, unwrap};
use embassy_nrf::interrupt::typelevel::{self, Handler};
use embassy_nrf::peripherals::{RADIO, TIMER1};
use embassy_nrf::{Peri, pac};
use embassy_nrf_esb::isr::EsbPtx;
use embassy_nrf_esb::payload::PacketPool;
use embassy_sync::once_lock::OnceLock;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esb_link::{Acked, Frame, HalfLink, HalfState, KeyboardState, key_bit};
use rmk::core_traits::Runnable;
use rmk::embassy_futures::select::{Either3, select3};
use rmk::event::{
    Axis, EventSubscriber, KeyboardEvent, KeyboardEventSource, LayerChangeEvent, PeripheralBatteryEvent,
    PeripheralConnectedEvent, PointingEvent, SleepStateEvent, SubscribableEvent, publish_event,
};
use rmk::input_device::battery::current_battery_status;
use rmk::types::battery::{BatteryStatus, ChargeState};

use crate::common::{BUFFER_LEN, EcbAes, LINK_KEY, addresses, radio_config, random};

/// Keep trying to deliver a key this long. A flash erase stalls the dongle
/// for about 85ms.
const KEY_DEADLINE: Duration = Duration::from_millis(150);
/// Give up on a poll sooner: the next one carries the same state.
const POLL_DEADLINE: Duration = Duration::from_millis(10);

/// The dongle's answer to a frame is prepared before it, so its reaction to a
/// key, such as a layer change, is collected this much later.
const FOLLOW_UP: Duration = Duration::from_millis(10);
/// How often to ask for news while nothing is pressed or moved.
const POLL_AWAKE: Duration = Duration::from_millis(100);
/// The same while the keyboard sleeps or the dongle does not answer.
const POLL_IDLE: Duration = Duration::from_secs(1);

/// Keep the radio's crystal running this long after the last input. Starting
/// it adds about 0.4ms to a key press.
const CRYSTAL_HOLD: Duration = Duration::from_secs(1);

/// A packet with all its retransmits takes under 4ms. Past this the radio
/// driver is stuck.
const RADIO_TIMEOUT: Duration = Duration::from_millis(50);

const BUFFERS: usize = 4;
type Radio = EsbPtx<TIMER1, BUFFERS, BUFFER_LEN>;
static BUFFER_POOL: PacketPool<BUFFERS, BUFFER_LEN> = PacketPool::new();
static RADIO_DRIVER: OnceLock<Radio> = OnceLock::new();

/// Interrupt handler for `RADIO` and `TIMER1`.
pub struct RadioInterrupt;

impl Handler<typelevel::RADIO> for RadioInterrupt {
    unsafe fn on_interrupt() {
        if let Some(radio) = RADIO_DRIVER.try_get() {
            radio.on_radio_interrupt();
        }
    }
}

impl Handler<typelevel::TIMER1> for RadioInterrupt {
    unsafe fn on_interrupt() {
        if let Some(radio) = RADIO_DRIVER.try_get() {
            radio.on_timer_interrupt();
        }
    }
}

/// Link quality for the display, averaged over the last 16 or so inputs.
pub struct LinkStats {
    connected: AtomicBool,
    latency_us: AtomicU32,
    retries_permille: AtomicU32,
}

pub static LINK_STATS: LinkStats = LinkStats {
    connected: AtomicBool::new(false),
    latency_us: AtomicU32::new(0),
    retries_permille: AtomicU32::new(0),
};

impl LinkStats {
    /// Average time from a key or motion event to its acknowledgment, and the
    /// share of packets sent more than once in percent. `None` while the
    /// dongle does not answer.
    // Only the left half has a display
    #[allow(dead_code)]
    pub fn read(&self) -> Option<(u32, u32)> {
        self.connected.load(Ordering::Relaxed).then(|| {
            (
                self.latency_us.load(Ordering::Relaxed),
                self.retries_permille.load(Ordering::Relaxed) / 10,
            )
        })
    }

    fn record(&self, latency: Duration, retried: bool) {
        let latency = latency.as_micros() as u32;
        // Start from the first measurement, not from zero
        let start = match self.latency_us.load(Ordering::Relaxed) {
            0 => latency,
            old => old,
        };
        self.latency_us.store(average(start, latency), Ordering::Relaxed);
        let retries = self.retries_permille.load(Ordering::Relaxed);
        self.retries_permille
            .store(average(retries, if retried { 1000 } else { 0 }), Ordering::Relaxed);
    }
}

fn average(old: u32, sample: u32) -> u32 {
    (old * 15 + sample) / 16
}

/// The 32 MHz crystal, which the radio needs and which is off otherwise.
struct Crystal {
    running: bool,
}

impl Crystal {
    async fn start(&mut self) {
        if self.running {
            return;
        }
        pac::CLOCK.events_hfclkstarted().write_value(0);
        pac::CLOCK.tasks_hfclkstart().write_value(1);
        while pac::CLOCK.events_hfclkstarted().read() == 0 {
            Timer::after_ticks(1).await;
        }
        self.running = true;
    }

    fn stop(&mut self) {
        pac::CLOCK.tasks_hfclkstop().write_value(1);
        self.running = false;
    }
}

/// Result of trying to deliver a frame.
struct Delivery {
    /// Sent more than once
    retried: bool,
    answer: Option<KeyboardState>,
}

/// Runs a half's side of the link.
pub struct HalfLinkRunner {
    radio: &'static Radio,
    pipe: u8,
    link: HalfLink<EcbAes, fn() -> [u8; 8]>,
    crystal: Crystal,
    /// What the dongle should know
    state: HalfState,
    /// What the dongle said last
    keyboard: KeyboardState,
}

impl HalfLinkRunner {
    pub fn new(radio: Peri<'static, RADIO>, timer: Peri<'static, TIMER1>, pipe: u8) -> Self {
        let radio = RADIO_DRIVER.get_or_init(|| {
            // Fails only on settings out of range, and they are constants
            unwrap!(EsbPtx::new(
                timer,
                radio,
                &BUFFER_POOL,
                &radio_config(pipe),
                &addresses(),
                pipe
            ))
        });
        Self {
            radio,
            pipe,
            link: HalfLink::new(LINK_KEY, pipe, random),
            crystal: Crystal { running: false },
            state: HalfState::default(),
            keyboard: KeyboardState::default(),
        }
    }

    /// Sends the current state until the dongle has it, or returns `None`
    /// after `limit`.
    async fn deliver(&mut self, limit: Duration) -> Option<Delivery> {
        self.state.battery = battery_level();
        let deadline = Instant::now() + limit;
        let mut frame = self.link.frame(&self.state);
        let mut packets = 0;
        while Instant::now() < deadline {
            let Some(attempts) = self.transmit(&frame).await else {
                packets += 1;
                continue;
            };
            packets += u32::from(attempts);
            let answer = self.radio.try_receive();
            match self.link.on_ack(answer.as_ref().map_or(&[], |packet| packet.payload())) {
                Acked::Delivered(answer) => {
                    return Some(Delivery {
                        retried: packets > 1,
                        answer,
                    });
                }
                Acked::Resend => {}
                Acked::Rebuild => frame = self.link.frame(&self.state),
            }
        }
        None
    }

    /// Sends one packet. Returns the attempt that was acknowledged.
    async fn transmit(&self, frame: &Frame) -> Option<u8> {
        match with_timeout(RADIO_TIMEOUT, self.radio.transact(self.pipe, frame)).await {
            Ok(result) => result.ok(),
            Err(_) => {
                error!("radio stuck, restarting");
                cortex_m::peripheral::SCB::sys_reset();
            }
        }
    }

    /// Publishes what changed on the dongle.
    fn apply(&mut self, new: KeyboardState) {
        let old = core::mem::replace(&mut self.keyboard, new);
        if new.layer != old.layer {
            publish_event(LayerChangeEvent::new(new.layer));
        }
        if new.sleeping != old.sleeping {
            publish_event(SleepStateEvent::new(new.sleeping));
        }
        if new.other_connected != old.other_connected {
            publish_event(PeripheralConnectedEvent {
                id: 0,
                connected: new.other_connected,
            });
        }
        if new.other_battery != old.other_battery {
            let status = BatteryStatus::Available {
                charge_state: ChargeState::Unknown,
                level: new.other_battery,
            };
            publish_event(PeripheralBatteryEvent {
                id: 0,
                state: status.into(),
            });
        }
    }

    fn set_connected(&mut self, connected: bool) {
        if LINK_STATS.connected.swap(connected, Ordering::Relaxed) != connected {
            info!("dongle connected: {}", connected);
        }
        if !connected {
            // Nothing is known about the other half without the dongle
            self.apply(KeyboardState {
                other_connected: false,
                ..self.keyboard
            });
        }
    }

    /// Adds an event to the state. Returns whether there is something to send.
    fn on_key(&mut self, event: KeyboardEvent) -> bool {
        let KeyboardEventSource::Key(position) = event.source else {
            return false;
        };
        let Some(bit) = key_bit(position.row, position.col) else {
            return false;
        };
        if event.pressed {
            self.state.keys |= bit;
        } else {
            self.state.keys &= !bit;
        }
        true
    }

    fn on_motion(&mut self, event: PointingEvent) {
        for axis in event.axes {
            match axis.axis {
                Axis::X => self.state.dx = self.state.dx.saturating_add(axis.value),
                Axis::Y => self.state.dy = self.state.dy.saturating_add(axis.value),
                _ => {}
            }
        }
    }
}

impl Runnable for HalfLinkRunner {
    async fn run(&mut self) -> ! {
        let mut keys = KeyboardEvent::subscriber();
        let mut motion = PointingEvent::subscriber();
        let mut next_poll = Instant::now();
        let mut last_input = Instant::MIN;
        loop {
            let event = select3(keys.next_event(), motion.next_event(), Timer::at(next_poll)).await;
            let start = Instant::now();
            let (is_input, limit) = match event {
                Either3::First(event) => {
                    if !self.on_key(event) {
                        continue;
                    }
                    (true, KEY_DEADLINE)
                }
                Either3::Second(event) => {
                    self.on_motion(event);
                    (true, POLL_DEADLINE)
                }
                Either3::Third(()) => (false, POLL_DEADLINE),
            };
            if is_input {
                last_input = start;
            }

            self.crystal.start().await;
            let delivery = self.deliver(limit).await;
            // Motion that could not be delivered is stale by the next try
            self.state.dx = 0;
            self.state.dy = 0;
            self.set_connected(delivery.is_some());

            let wait = match delivery {
                Some(Delivery { retried, answer }) => {
                    if is_input {
                        LINK_STATS.record(start.elapsed(), retried);
                    }
                    if let Some(answer) = answer {
                        self.apply(answer);
                    }
                    if is_input || answer.is_none() {
                        FOLLOW_UP
                    } else if self.keyboard.sleeping {
                        POLL_IDLE
                    } else {
                        POLL_AWAKE
                    }
                }
                None if self.state.keys != 0 => POLL_AWAKE,
                None => POLL_IDLE,
            };
            next_poll = Instant::now() + wait;
            if last_input.elapsed() > CRYSTAL_HOLD && wait > FOLLOW_UP {
                self.crystal.stop();
            }
        }
    }
}

fn battery_level() -> Option<u8> {
    match current_battery_status() {
        BatteryStatus::Available { level, .. } => level,
        BatteryStatus::Unavailable => None,
    }
}
