# rmk-toucan

RMK port of `~/Development/github/toucan/zmk-config-toucan` (see its `CLAUDE.md` for the hardware and the
ZMK-era tuning history). README covers layout of the repo, building and pairing.

## Architecture

- Left half = split central (Rust API, `keyboard/src/central.rs`), right half = peripheral (TOML macro,
  `keyboard/src/peripheral.rs`), dongle = RMK `dongle` relay (`dongle/`). Unlike ZMK, the dongle is not
  the split central, so the left half knows the layer and both batteries natively.
- RMK is pinned to one git rev in both `Cargo.toml`s; keep them equal.
- ESB firmware (`./build.sh esb`, cargo feature `esb` of `keyboard/`, bins in `keyboard/src/esb/`): the dongle
  is the central there and holds the keymap; the halves send their state and get layer, sleep state and the
  other half's battery back in the ACK payload. It shares `keymap.rs`, `pointing_mode.rs`, `display.rs` and
  `trackpad.rs` with the BLE firmware through `#[path]`, so both have to build after a change to those.

## Gotchas

- ESB has no BLE stack, so there is no MPSL and no RMK sleep manager: `dongle_link.rs` has its own sleep timer
  (keep it equal to `split_central_sleep_timeout_seconds`), and the halves start the crystal themselves.
- Why the central is Rust API: `#[register_processor]` bodies in the TOML macro run before the keymap is
  built, and `PointingProcessor` needs `&keymap` (for held mouse buttons during drags).
- The peripheral macro ignores `add_interrupt!`, so `SPI2` is bound in a separate `bind_interrupts!`
  (`SpiIrqs`).
- `keyboard.toml` still feeds RMK's build constants for the central (BLE profiles, event channel sizes,
  debounce, sleep timeout). Pins/offsets in `[split.central]` are informational and must match
  `central.rs`.
- Layer indices are repeated outside the keymap: `pointing_mode.rs` (NAV, GAME), `trackpad.rs` (BASE, GAME,
  RESOLVE, PAD; the right half has no keymap) and `LAYER_NAMES` in `display.rs`. Update all of them when layers move.
- Layers used by other layers (PAD, NUM, NAV) stay at the last indices: the highest active layer wins, so a
  layer key only works towards a higher index. New layers go into the empty slots before PAD.
- Extra event subscribers must be declared: the pointing-mode controller and the trackpad (GAME shutdown, sleep
  mode) are the extra `[event.layer_change]`/`[event.sleep_state]` subs.
- Building needs a C compiler for `p256-cortex-m4-sys`. This machine has no `arm-none-eabi-gcc` (installing
  it needs sudo). `build.sh` falls back to clang with `tools/clang-stub/string.h`, so always build through
  `./build.sh`. A bare `cargo build` fails with `failed to find tool "arm-none-eabi-gcc"`. CI uses the
  real toolchain.
- The SDC defaults to one peripheral link: every `build_sdc` must set `central_count` and
  `peripheral_count` to match the counts passed to `calculate_sdc_memory_size`, or `build` fails and the
  board dies at boot (the dongle did, silently). The dongle's panic handler lights the red LED.

## Hardware status

Working on the keyboard: Sharp LCD, Pinnacle trackpad, split link, USB, dongle.

- Battery: the SAADC needs 40us acquisition for the XIAO's 1M/510k divider (10us default reads low).
  The right half's generated ADC gets it from `BatteryAdcAcqTime` in `peripheral.rs`.
- Trackpad tuning (`trackpad.rs` constants) was done by feel with the user: expo, decay, Z hysteresis
  (`Z_TOUCH_START` 35 / `Z_TOUCH_KEEP` 30; Z measured ~40 at first contact), swipe-vs-tap
  (`TAP_MAX_STEP`). The pad stays at 100 Hz; it beats against the 7.5ms split link interval, the user
  preferred that over 200 Hz.
- Not verified: scroll divisor (16).
- ESB firmware: builds, protocol tests pass, never run on hardware (issue #3).
