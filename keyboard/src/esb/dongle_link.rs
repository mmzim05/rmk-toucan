//! The dongle's side of the link: turns what the halves send into RMK events,
//! and sends them the layer, the sleep state and each other's battery.

use defmt::{info, unwrap, warn};
use embassy_nrf::Peri;
use embassy_nrf::interrupt::typelevel::{self, Handler};
use embassy_nrf::peripherals::{RADIO, TIMER1};
use embassy_nrf_esb::isr::EsbPrx;
use embassy_nrf_esb::payload::PacketPool;
use embassy_sync::once_lock::OnceLock;
use embassy_time::{Duration, Instant, Ticker};
use esb_link::{COLS, DongleLink, Frame, HalfState, KeyboardState, Received, key_changes};
use rmk::core_traits::Runnable;
use rmk::embassy_futures::select::{Either3, select3};
use rmk::event::{
    Axis, AxisEvent, AxisValType, EventSubscriber, KeyboardEvent, LayerChangeEvent, PointingEvent, SleepStateEvent,
    SubscribableEvent, publish_event, publish_event_async,
};

use crate::common::{BUFFER_LEN, EcbAes, LINK_KEY, addresses, radio_config, random};

/// Release a half's keys when it has been silent this long. It reports every
/// 100ms while a key is down.
const KEY_TIMEOUT: Duration = Duration::from_millis(500);
/// Count a half as gone after this. It reports every second while asleep.
const HALF_TIMEOUT: Duration = Duration::from_secs(3);
/// How often to check the timeouts.
const CHECK_INTERVAL: Duration = Duration::from_millis(100);
/// Sleep after this long without a key or the trackpad, like
/// `split_central_sleep_timeout_seconds` in keyboard.toml. RMK's own sleep
/// timer exists only with BLE.
const SLEEP_TIMEOUT: Duration = Duration::from_secs(180);

const BUFFERS: usize = 8;
type Radio = EsbPrx<TIMER1, BUFFERS, BUFFER_LEN>;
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

/// One half, as last heard.
struct Half {
    link: DongleLink<EcbAes, fn() -> [u8; 8]>,
    keys: u32,
    battery: Option<u8>,
    last_heard: Option<Instant>,
}

impl Half {
    fn new(pipe: u8) -> Self {
        Self {
            link: DongleLink::new(LINK_KEY, pipe, random),
            keys: 0,
            battery: None,
            last_heard: None,
        }
    }

    fn silent_for(&self, time: Duration) -> bool {
        self.last_heard.is_none_or(|heard| heard.elapsed() > time)
    }
}

/// Runs the dongle's side of the link.
pub struct DongleLinkRunner {
    radio: &'static Radio,
    /// By pipe: left, right
    halves: [Half; 2],
    layer: u8,
    sleeping: bool,
    last_activity: Instant,
}

impl DongleLinkRunner {
    pub fn new(radio: Peri<'static, RADIO>, timer: Peri<'static, TIMER1>) -> Self {
        let radio = RADIO_DRIVER.get_or_init(|| {
            // Fails only on settings out of range, and they are constants
            unwrap!(EsbPrx::new(timer, radio, &BUFFER_POOL, &radio_config(0), &addresses()))
        });
        Self {
            radio,
            halves: [Half::new(0), Half::new(1)],
            layer: 0,
            sleeping: false,
            last_activity: Instant::now(),
        }
    }

    /// Listens for the next packet, and returns its pipe and content.
    async fn receive(radio: &Radio) -> (usize, Frame) {
        // The driver stops listening when it runs out of buffers. This does
        // nothing while it is still listening.
        if radio.start_listening().is_err() {
            warn!("no free radio buffer");
        }
        let packet = radio.receive().await;
        let content = packet.payload().iter().copied().take(esb_link::MAX_FRAME).collect();
        (usize::from(packet.pipe()), content)
    }

    async fn on_packet(&mut self, pipe: usize, content: &[u8]) {
        let Some(half) = self.halves.get_mut(pipe) else {
            return;
        };
        match half.link.receive(content) {
            Received::State(state) => {
                half.last_heard = Some(Instant::now());
                half.battery = state.battery;
                self.publish_input(pipe, &state).await;
                self.queue_state(pipe).await;
            }
            Received::Repeat => self.queue_state(pipe).await,
            Received::Hello(welcome) => {
                info!("handshake with half {}", pipe);
                self.queue(pipe, &welcome).await;
            }
            Received::Invalid => {}
        }
    }

    async fn publish_input(&mut self, pipe: usize, state: &HalfState) {
        self.publish_keys(pipe, state.keys).await;
        if state.dx != 0 || state.dy != 0 {
            self.on_activity();
            publish_event_async(motion_event(state.dx, state.dy)).await;
        }
    }

    /// Publishes the keys of a half that changed.
    async fn publish_keys(&mut self, pipe: usize, keys: u32) {
        let old = core::mem::replace(&mut self.halves[pipe].keys, keys);
        if old == keys {
            return;
        }
        self.on_activity();
        let col_offset = COLS * pipe as u8;
        for change in key_changes(old, keys) {
            publish_event_async(KeyboardEvent::key(change.row, change.col + col_offset, change.pressed)).await;
        }
    }

    fn on_activity(&mut self) {
        self.last_activity = Instant::now();
        self.set_sleeping(false);
    }

    fn set_sleeping(&mut self, sleeping: bool) {
        if self.sleeping != sleeping {
            self.sleeping = sleeping;
            publish_event(SleepStateEvent::new(sleeping));
        }
    }

    /// Prepares the answer to the next packet of a half.
    async fn queue_state(&mut self, pipe: usize) {
        let other = &self.halves[1 - pipe];
        let state = KeyboardState {
            layer: self.layer,
            sleeping: self.sleeping,
            other_connected: !other.silent_for(HALF_TIMEOUT),
            other_battery: other.battery,
        };
        if let Some(frame) = self.halves[pipe].link.frame(&state) {
            self.queue(pipe, &frame).await;
        }
    }

    async fn queue(&self, pipe: usize, frame: &Frame) {
        if self.radio.set_ack_payload(pipe as u8, frame).await.is_err() {
            // The half asks again
            warn!("no free radio buffer for an answer");
        }
    }

    async fn check_timeouts(&mut self) {
        for pipe in 0..self.halves.len() {
            if self.halves[pipe].keys != 0 && self.halves[pipe].silent_for(KEY_TIMEOUT) {
                warn!("half {} went silent, releasing its keys", pipe);
                self.publish_keys(pipe, 0).await;
            }
        }
        let idle = self.halves.iter().all(|half| half.keys == 0) && self.last_activity.elapsed() > SLEEP_TIMEOUT;
        if idle {
            self.set_sleeping(true);
        }
    }
}

impl Runnable for DongleLinkRunner {
    async fn run(&mut self) -> ! {
        let mut layers = LayerChangeEvent::subscriber();
        let mut check = Ticker::every(CHECK_INTERVAL);
        loop {
            match select3(Self::receive(self.radio), layers.next_event(), check.next()).await {
                Either3::First((pipe, content)) => self.on_packet(pipe, &content).await,
                Either3::Second(LayerChangeEvent(layer)) => {
                    self.layer = layer;
                    for pipe in 0..self.halves.len() {
                        self.queue_state(pipe).await;
                    }
                }
                Either3::Third(()) => self.check_timeouts().await,
            }
        }
    }
}

/// The event the trackpad driver publishes on the right half.
fn motion_event(dx: i16, dy: i16) -> PointingEvent {
    let axis = |axis, value| AxisEvent {
        typ: AxisValType::Rel,
        axis,
        value,
    };
    PointingEvent {
        device_id: 0,
        axes: [axis(Axis::X, dx), axis(Axis::Y, dy), axis(Axis::Z, 0)],
    }
}
