"""Type stubs for the buspirate extension module."""

from types import TracebackType
from typing import Sequence

__version__: str

class BusPirateError(Exception):
    """Base class for Bus Pirate specific failures."""

class DeviceError(BusPirateError):
    """The Bus Pirate accepted the request but reported a failure."""

class ModeUnavailableError(BusPirateError):
    """The requested bus mode is not offered by this device."""

class PsuStatus:
    """Configured and measured power supply state."""

    @property
    def enabled(self) -> bool: ...
    @property
    def set_mv(self) -> int: ...
    @property
    def set_ma(self) -> int: ...
    @property
    def measured_mv(self) -> int: ...
    @property
    def measured_ma(self) -> int: ...
    @property
    def current_error(self) -> bool:
        """True if the current limit tripped."""

class PinState:
    """A snapshot of every IO pin."""

    @property
    def direction(self) -> int:
        """Bit per pin: 1 = output, 0 = input."""
    @property
    def value(self) -> int:
        """Bit per pin: 1 = high, 0 = low."""
    @property
    def adc_mv(self) -> list[int]:
        """Measured voltage per pin, in millivolts."""

class Status:
    """Everything the device reports about itself."""

    @property
    def bpio_version(self) -> tuple[int, int]: ...
    @property
    def hardware_version(self) -> tuple[int, int]: ...
    @property
    def firmware_version(self) -> tuple[int, int]: ...
    @property
    def firmware_git_hash(self) -> str | None: ...
    @property
    def firmware_date(self) -> str | None: ...
    @property
    def modes_available(self) -> list[str]: ...
    @property
    def mode_current(self) -> str | None: ...
    @property
    def mode_pin_labels(self) -> list[str]: ...
    @property
    def mode_bitorder_msb(self) -> bool: ...
    @property
    def mode_max_packet_size(self) -> int: ...
    @property
    def mode_max_write(self) -> int: ...
    @property
    def mode_max_read(self) -> int: ...
    @property
    def psu(self) -> PsuStatus: ...
    @property
    def pullup_enabled(self) -> bool: ...
    @property
    def adc_mv(self) -> list[int]: ...
    @property
    def io_direction(self) -> int: ...
    @property
    def io_value(self) -> int: ...
    @property
    def disk_size_mb(self) -> float: ...
    @property
    def disk_used_mb(self) -> float: ...
    @property
    def led_count(self) -> int: ...

class Power:
    """Programmable supply, pull-ups and LEDs. Independent of the bus mode."""

    def enable(self, mv: int, ma: int = 300) -> None:
        """Enable the supply at `mv` millivolts with a `ma` milliamp limit.

        `ma=0` means unlimited. `mv=0` is *not* "off" - the firmware rejects it
        and substitutes its ~3.3 V default. Use `disable()` to turn it off.
        """

    def disable(self) -> None: ...
    def measure(self) -> PsuStatus: ...
    @property
    def pullups(self) -> bool: ...
    @pullups.setter
    def pullups(self, enabled: bool) -> None: ...
    def leds(self, colors: Sequence[int]) -> None:
        """Set the on-board LEDs, each colour 0xRRGGBB."""

    def leds_resume(self) -> None:
        """Hand the LEDs back to the firmware's own effect."""

class Pins:
    """Pin direction/level access and ADC sampling."""

    def set_direction(self, mask: int, direction: int) -> None: ...
    def write(self, mask: int, value: int) -> None: ...
    def set_pin(self, pin: int, high: bool) -> None: ...
    def read(self) -> int: ...
    def read_pin(self, pin: int) -> bool: ...
    def adc_mv(self) -> list[int]: ...
    def snapshot(self) -> PinState: ...

class I2c:
    """An I2C bus. Use as a context manager: `with bp.i2c() as i2c:`."""

    def __enter__(self) -> I2c: ...
    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> bool: ...
    def write(self, address: int, data: bytes) -> None:
        """START, address+W, `data`, STOP. `address` is 7-bit."""

    def read(self, address: int, length: int) -> bytes:
        """START, address+R, read `length` bytes, STOP."""

    def write_read(self, address: int, data: bytes, length: int) -> bytes:
        """START, address+W, `data`, repeated START, address+R, read, STOP."""

    def scan(self) -> list[int]:
        """Probe every non-reserved 7-bit address; returns those that ACK.

        The bus must be powered and pulled up, or every address appears to
        acknowledge and this returns all 112.
        """

class Spi:
    """An SPI bus. Use as a context manager: `with bp.spi() as spi:`.

    Half-duplex only: the device writes, then clocks out the requested number
    of read bytes. There is no simultaneous bidirectional transfer.
    """

    def __enter__(self) -> Spi: ...
    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> bool: ...
    def write(self, data: bytes) -> None:
        """Assert CS, write `data`, release CS."""

    def read(self, length: int) -> bytes:
        """Assert CS, clock out `length` bytes, release CS."""

    def write_read(self, data: bytes, length: int) -> bytes:
        """Assert CS, write `data`, clock out `length` bytes, release CS."""

class BusPirate:
    """An open connection to a Bus Pirate's BPIO2 binmode port."""

    def __init__(
        self, path: str = "/dev/ttyACM2", timeout_ms: int = 1000
    ) -> None: ...
    def __enter__(self) -> BusPirate: ...
    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> bool: ...
    def close(self) -> None:
        """Close the port. Further operations raise; calling twice is harmless."""

    @property
    def closed(self) -> bool: ...
    def status(self) -> Status: ...
    @property
    def power(self) -> Power: ...
    @property
    def pins(self) -> Pins: ...
    def i2c(self, speed: int = 400_000, clock_stretch: bool = False) -> I2c: ...
    def spi(
        self,
        speed: int = 1_000_000,
        mode: int = 0,
        data_bits: int = 8,
        cs_idle_high: bool = True,
    ) -> Spi: ...
    def enter_mode(self, mode: str) -> None:
        """Enter a mode by name, e.g. "HiZ", with default settings."""

    def print(self, text: str) -> None:
        """Print a string on the device's own terminal display."""
