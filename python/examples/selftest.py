#!/usr/bin/env python3
"""Exercise mode switching and the data path against real hardware.

Does not enable the power supply, so it is safe to run with whatever is (or
isn't) attached to the probes.

Usage: python python/examples/selftest.py [/dev/ttyACM2]
"""

import sys

from buspirate import BusPirate, BusPirateError


def main() -> int:
    path = sys.argv[1] if len(sys.argv) > 1 else "/dev/ttyACM2"

    with BusPirate(path) as bp:
        s = bp.status()
        print(
            f"connected: BP hw {s.hardware_version[0]}.{s.hardware_version[1]}, "
            f"BPIO {s.bpio_version[0]}.{s.bpio_version[1]}, git {s.firmware_git_hash}"
        )
        print(f"starting mode: {s.mode_current}\n")

        print("entering I2C @ 100 kHz...")
        with bp.i2c(speed=100_000) as i2c:
            try:
                i2c.write(0x50, b"")
                print("  probe 0x50: ACK")
            except BusPirateError as e:
                print(f"  probe 0x50: {e}")
            print(f"  write_read 0x50: {i2c.write_read(0x50, b'\\x00', 2).hex(' ')}")
        s = bp.status()
        print(f"  mode now: {s.mode_current}")
        print(f"  limits: max_write={s.mode_max_write} max_read={s.mode_max_read}\n")

        print("entering SPI @ 1 MHz, mode 0...")
        with bp.spi(speed=1_000_000, mode=0) as spi:
            print(f"  JEDEC id read: {spi.write_read(b'\\x9f', 3).hex(' ')}")
        s = bp.status()
        print(f"  mode now: {s.mode_current}")
        print(f"  limits: max_write={s.mode_max_write} max_read={s.mode_max_read}\n")

        pins = bp.pins.snapshot()
        print(f"pins: dir=0b{pins.direction:08b} val=0b{pins.value:08b}")
        print(f"adc_mv: {pins.adc_mv}")

        # Demonstrate the one-mode-at-a-time guard.
        handle = bp.i2c()
        with handle:
            try:
                with bp.spi():
                    print("\nBUG: entered SPI while I2C was open")
            except BusPirateError as e:
                print(f"\nmode guard works: {e}")

        bp.enter_mode("HiZ")
        print(f"\nreturned to {bp.status().mode_current}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
