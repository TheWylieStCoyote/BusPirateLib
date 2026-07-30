#!/usr/bin/env python3
"""Power the bus, enable pull-ups, and scan for I2C devices.

The supply and pull-ups are required: on an unpowered bus SDA floats and every
address falsely reports an ACK.

Usage: python python/examples/i2c_scan.py [/dev/ttyACM2]
"""

import sys
import time

from buspirate import BusPirate


def main() -> int:
    path = sys.argv[1] if len(sys.argv) > 1 else "/dev/ttyACM2"

    with BusPirate(path) as bp:
        bp.power.enable(3300, 300)
        bp.power.pullups = True
        try:
            time.sleep(0.2)
            print("psu:", bp.power.measure())

            with bp.i2c(speed=400_000) as i2c:
                found = i2c.scan()

            if not found:
                print("no devices responded")
            else:
                for addr in found:
                    print(f"device at 0x{addr:02x}")
        finally:
            # Drop the supply even if the scan raised partway through.
            bp.power.pullups = False
            bp.power.disable()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
