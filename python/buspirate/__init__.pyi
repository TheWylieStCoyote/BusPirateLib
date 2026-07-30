"""Type stubs for the buspirate extension module."""

from types import TracebackType
from typing import Sequence

__version__: str

def find() -> str:
    """The single attached Bus Pirate's binmode port.

    Raises when none or several are attached; use `find_all()` to choose.
    """

def find_all() -> list[dict[str, str | None]]:
    """Every attached Bus Pirate binmode port.

    Each entry has `port`, `usb_serial` and `product`. These cannot reliably
    tell two devices apart: the USB serial is a constant rather than per-unit,
    and BPIO2 carries no serial at all. With several attached, identity is
    effectively "which USB socket", not "which device".
    """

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
    """Pin direction/level access and ADC sampling.

    Every IO pin has its own analog input, so `adc_mv()` returns eight
    simultaneous voltage readings from a single round trip. Measured against the
    supply on a Bus Pirate 6, a driven pin reads within ~6 mV of the supply's
    own measurement; a pin driven low reads a floor of about 25 mV, not zero.
    """

    def set_direction(self, mask: int, direction: int) -> None: ...
    def write(self, mask: int, value: int) -> None: ...
    def set_pin(self, pin: int, high: bool) -> None: ...
    def read(self) -> int: ...
    def read_pin(self, pin: int) -> bool: ...
    def adc_mv(self) -> list[int]:
        """All eight ADC readings, in millivolts."""

    def adc_mv_pin(self, pin: int) -> int:
        """One pin's ADC reading, in millivolts."""

    def volts(self, pin: int) -> float:
        """One pin's ADC reading, in volts."""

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

class Uart:
    """A UART. Use as a context manager: `with bp.uart() as uart:`.

    TX is IO4 and RX is IO5; with flow control, CTS is IO6 and RTS is IO7.
    """

    def __enter__(self) -> Uart: ...
    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> bool: ...
    def write(self, data: bytes) -> None:
        """Transmit `data`."""

    def read(self, length: int) -> bytes:
        """Receive exactly `length` bytes; raises TimeoutError on a quiet line."""

    def write_read(self, data: bytes, length: int) -> bytes:
        """Transmit `data`, then receive exactly `length` bytes."""

    def read_async(self) -> list[bytes]:
        """Unsolicited received data so far, oldest first, without waiting."""

    def has_async_data(self) -> bool: ...

class OneWire:
    """A 1-Wire bus on IO0. Use as `with bp.onewire() as ow:`.

    ROM search is unavailable: it needs bit-level access, which BPIO2's
    byte-oriented data model cannot express.
    """

    def __enter__(self) -> OneWire: ...
    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> bool: ...
    def reset(self) -> None:
        """Issue a reset pulse.

        Does *not* detect a device: the firmware succeeds on a bare bus. Use
        `read_rom()`, which validates the ROM CRC.
        """

    def write(self, data: bytes) -> None: ...
    def read(self, length: int) -> bytes: ...
    def transfer(self, data: bytes, length: int) -> bytes:
        """Reset, write `data`, then read `length` bytes."""

    def skip_rom(self) -> None: ...
    def read_rom(self) -> bytes:
        """The 64-bit ROM code. Single device only; the CRC is checked."""

    def match_rom(self, rom: bytes) -> None:
        """Address one device by its 8-byte ROM code."""

class Led:
    """An LED chain. Use as `with bp.led("onboard") as led:`.

    Data on IO0, plus IO1 as a clock for APA102. `"onboard"` drives the Bus
    Pirate's own single RGB LED and needs nothing attached - note that is one
    LED, not the 18 reported by `Status.led_count`, which belongs to
    `Power.leds`.
    """

    def __enter__(self) -> Led: ...
    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> bool: ...
    @property
    def led_type(self) -> str: ...
    def set(
        self, colors: Sequence[tuple[int, int, int]], brightness: int = 31
    ) -> None:
        """Set the chain from `(r, g, b)` tuples; byte order is handled per type."""

    def fill(
        self, count: int, color: tuple[int, int, int], brightness: int = 31
    ) -> None: ...
    def clear(self, count: int) -> None: ...
    def write(self, data: bytes) -> None:
        """Write already-encoded pixel bytes, with framing applied."""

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
    def uart(
        self,
        baud: int = 115_200,
        data_bits: int = 8,
        parity: bool = False,
        stop_bits: int = 1,
        flow_control: bool = False,
        signal_inversion: bool = False,
    ) -> Uart: ...
    def onewire(self) -> OneWire: ...
    def led(self, led_type: str = "ws2812") -> Led:
        """`led_type` is "ws2812", "apa102" or "onboard"."""
    def enter_mode(self, mode: str) -> None:
        """Enter a mode by name, e.g. "HiZ", with default settings."""

    def print(self, text: str) -> None:
        """Print a string on the device's own terminal display."""
