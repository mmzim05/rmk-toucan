# Vendored copy

Upstream: <https://github.com/Raymond8196/embassy-nrf-esb>, commit
`f10cc65ca3a78b4671c4523734ebfa501913287e` (2026-07-03), MIT or Apache-2.0.

It is copied because upstream pins `embassy-nrf` 0.10, and our RMK revision needs 0.11.
Drop this copy when upstream moves to the same `embassy-nrf` version and offers what the
changes below add.

## Changes

- `config.rs`, `radio.rs`, `timer.rs`: register value names follow `nrf-pac` 0.4.
- `Cargo.toml`: `embassy-nrf` 0.11, `defmt` 1, and only the features used here.
- Left out: the `mpsl_*` modules (sharing the radio with BLE), `transport.rs`, `build.rs`,
  examples, boards and tests that need hardware. `lib.rs` no longer declares those modules, and
  `state_machine.rs` lost its one test, which covered an MPSL helper.
- `state_machine.rs`: `PtxEvent::Acked` reports an acknowledged packet and how many
  attempts it took. Upstream reports only failures.
- `state_machine.rs`: the retransmit timer is disarmed when a packet is dropped. Upstream
  leaves it armed, and its interrupt then hits the next packet while it is being sent.
- `isr.rs`: `EsbPrx::set_ack_payload` replaces the ACK payload that is queued for a pipe.
- `isr.rs`: `EsbPtx::transact` sends one packet and waits for its result.

## Known upstream behavior

- The transmit pool sends the queued packet with the lowest buffer index, not the oldest
  one. Keep at most one packet queued per pipe if order matters.
- A receiver that runs out of buffers stops listening until `start_listening` is called.
