"""Python bindings for the Bus Pirate 5/6 BPIO2 binary interface.

The device must be in BPIO2 binmode: connect to the terminal port, run
``binmode``, choose "BPIO2 flatbuffer interface", and save it as the default.
This module then talks to the *second* CDC interface (e.g. ``/dev/ttyACM2``).

    >>> from buspirate import BusPirate
    >>> with BusPirate("/dev/ttyACM2") as bp:
    ...     print(bp.status())
    ...     bp.power.enable(3300, 300)
    ...     bp.power.pullups = True
    ...     with bp.i2c(speed=400_000) as i2c:
    ...         print(i2c.scan())
    ...     bp.power.disable()

Bus modes are context managers because the hardware allows only one active
mode at a time; entering a second while one is open raises ``BusPirateError``.
"""

from ._buspirate import (
    BusPirate,
    BusPirateError,
    DeviceError,
    I2c,
    Led,
    ModeUnavailableError,
    OneWire,
    PinState,
    Pins,
    Power,
    PsuStatus,
    Spi,
    Status,
    Uart,
    __version__,
    find,
    find_all,
)

__all__ = [
    "BusPirate",
    "BusPirateError",
    "DeviceError",
    "I2c",
    "Led",
    "ModeUnavailableError",
    "OneWire",
    "PinState",
    "Pins",
    "Power",
    "PsuStatus",
    "Spi",
    "Status",
    "Uart",
    "__version__",
    "find",
    "find_all",
]
