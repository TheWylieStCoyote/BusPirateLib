#!/usr/bin/env python3
"""Print everything the Bus Pirate reports about itself.

Usage: python python/examples/status.py [/dev/ttyACM2]
"""

import sys

from buspirate import BusPirate


def main() -> int:
    path = sys.argv[1] if len(sys.argv) > 1 else "/dev/ttyACM2"

    with BusPirate(path) as bp:
        s = bp.status()
        print(f"hardware      {s.hardware_version[0]}.{s.hardware_version[1]}")
        print(f"bpio          {s.bpio_version[0]}.{s.bpio_version[1]}")
        print(f"firmware      {s.firmware_git_hash} ({s.firmware_date})")
        print(f"current mode  {s.mode_current}")
        print(f"modes         {' '.join(s.modes_available)}")
        print(f"pin labels    {s.mode_pin_labels}")
        print(f"limits        max_write={s.mode_max_write} max_read={s.mode_max_read}")
        print(f"psu           {s.psu}")
        print(f"pull-ups      {s.pullup_enabled}")
        print(f"io            dir=0b{s.io_direction:08b} val=0b{s.io_value:08b}")
        print(f"adc_mv        {s.adc_mv}")
        print(f"disk          {s.disk_used_mb:.2f} / {s.disk_size_mb:.2f} MB")
        print(f"leds          {s.led_count}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
