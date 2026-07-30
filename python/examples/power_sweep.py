#!/usr/bin/env python3
"""Sweep the Bus Pirate supply across a range of voltages and currents.

Note that 0 mV is deliberately absent: the firmware rejects it and silently
substitutes its ~3.3 V default, so asking for 0 V energizes the rail. Use
disable() to turn the supply off.

Usage: python python/examples/power_sweep.py [/dev/ttyACM2]
"""

import sys
import time

from buspirate import BusPirate

VOLTAGES = [1500, 3300, 5000]
CURRENTS = [10, 100, 200, 300, 500]


def main() -> int:
    path = sys.argv[1] if len(sys.argv) > 1 else "/dev/ttyACM2"

    with BusPirate(path) as bp:
        try:
            for mv in VOLTAGES:
                for ma in CURRENTS:
                    bp.power.enable(mv, ma)
                    time.sleep(0.05)
                    psu = bp.power.measure()
                    print(
                        f"Power On,  Voltage: {psu.measured_mv:>4} mV, "
                        f"Current: {psu.measured_ma:>3} mA"
                    )
                    time.sleep(0.95)

                    bp.power.disable()
                    time.sleep(0.05)
                    psu = bp.power.measure()
                    print(
                        f"Power Off, Voltage: {psu.measured_mv:>4} mV, "
                        f"Current: {psu.measured_ma:>3} mA"
                    )
                    time.sleep(0.95)
        finally:
            # Never leave the rail energized, even on an abort.
            bp.power.disable()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
