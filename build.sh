#!/usr/bin/env bash
# Build all three Toucan firmwares and package them as UF2 files.
#
#   ./build.sh        the BLE firmware, in firmware/
#   ./build.sh esb    the experimental ESB firmware, in firmware/esb/
#
# Needs: the thumbv7em-none-eabihf target and llvm-tools rustup component,
# cargo-hex-to-uf2 (`cargo install cargo-hex-to-uf2`), and arm-none-eabi-gcc
# with newlib for the BLE crypto C code (Arch: arm-none-eabi-gcc
# arm-none-eabi-newlib; Debian/Ubuntu: gcc-arm-none-eabi libnewlib-dev).
set -euo pipefail
cd "$(dirname "$0")"

objcopy="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-objcopy"

# Without arm-none-eabi-gcc, build the C code with clang. clang has no libc
# headers for this target, so tools/clang-stub/string.h declares the four
# functions the crypto code uses.
if ! command -v arm-none-eabi-gcc >/dev/null; then
    export CC_thumbv7em_none_eabihf=clang
    export CFLAGS_thumbv7em_none_eabihf="-isystem $PWD/tools/clang-stub"
fi

package() { # <crate dir> <bin> <output name, may include a folder>
    local elf="$1/target/thumbv7em-none-eabihf/release/$2"
    "$objcopy" -O ihex "$elf" "firmware/$3.hex"
    cargo hex-to-uf2 --input-path "firmware/$3.hex" --output-path "firmware/$3.uf2" --family nrf52840
    rm "firmware/$3.hex"
}

build_ble() {
    mkdir -p firmware
    (cd keyboard && cargo build --release)
    (cd dongle && cargo build --release)
    package keyboard central toucan_left
    package keyboard peripheral toucan_right
    package dongle dongle toucan_dongle
    ls -l firmware
}

# The key that encrypts the link is made once and kept out of git. All three
# boards need firmware built with the same key.
build_esb() {
    mkdir -p firmware/esb
    if [[ ! -f keyboard/esb.key ]]; then
        (umask 077 && od -An -N16 -tx1 /dev/urandom | tr -d ' \n' >keyboard/esb.key)
    fi
    (cd keyboard && cargo build --release --no-default-features --features esb)
    local board
    for board in left right dongle; do
        package keyboard "esb_$board" "esb/toucan_$board"
    done
    ls -l firmware/esb
}

case "${1:-ble}" in
ble) build_ble ;;
esb) build_esb ;;
*)
    echo "usage: $0 [ble|esb]" >&2
    exit 2
    ;;
esac
