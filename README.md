# buspiratelib

Host-side Rust driver for the **Bus Pirate 5/6**, speaking the BPIO2 binary
interface: FlatBuffers messages, COBS-framed, over the device's second USB CDC
serial port.

Implements `embedded-hal` 1.0 `I2c`, `SpiDevice`, `SpiBus`, `OutputPin`/
`InputPin` and `DelayNs`, plus `embedded-io` `Read`/`Write` for UART, so
existing driver crates work against hardware on your bench.

Outstanding work, known firmware quirks and verification gaps are tracked in
[ROADMAP.md](ROADMAP.md).

## Device setup

BPIO2 has to be selected on the device before anything here will respond.
Binmode selection is a terminal-menu operation and cannot be done over the
binmode port itself:

1. Connect to the **terminal** port (the first CDC interface, e.g. `/dev/ttyACM1`):
   `screen /dev/ttyACM1 115200`
2. Run `binmode`.
3. Choose the **BPIO2 flatbuffer interface** entry.
4. Save it as the default when prompted, so it survives a reboot.

The library then talks to the **second** CDC interface (e.g. `/dev/ttyACM2`).

To tell the two ports apart on Linux:

```sh
udevadm info -q property -n /dev/ttyACM2 | grep -E 'ID_MODEL|ID_USB_INTERFACE_NUM'
```

Interface `00` is the terminal, interface `02` is binmode.

## Usage

```rust
use buspiratelib::{BusPirate, i2c::I2cConfig};

// Or BusPirate::open("/dev/ttyACM2") to name the port yourself.
// find() locates the binmode interface by USB VID/PID; open_checked()
// confirms the device really is speaking BPIO2 rather than failing later
// with a bare timeout.
let mut bp = BusPirate::open_checked(&BusPirate::find()?)?;
println!("{:#?}", bp.status()?);

bp.power().enable(3300, 300)?;   // 3.3 V, 300 mA limit
bp.power().pullups(true)?;

let mut i2c = bp.i2c(I2cConfig::default())?;
for addr in i2c.scan()? {
    println!("device at 0x{addr:02x}");
}
```

Entering a mode borrows the `BusPirate` mutably, so the type system enforces
what the hardware enforces: one active bus mode at a time.

### Examples

```sh
cargo run --example status     -- /dev/ttyACM2   # dump device status
cargo run --example selftest   -- /dev/ttyACM2   # exercise both bus modes (no power applied)
cargo run --example i2c_scan   -- /dev/ttyACM2   # power the bus and scan for devices
cargo run --example logic_poll -- /dev/ttyACM2 3 # watch pin levels for 3 seconds
```

### Watching pins over BPIO2

BPIO2 has no logic analyzer: its schema contains no capture buffer, trigger or
sample memory. The only pin observation available is the `io_value` byte and
the `adc_mv` array in a status response, each costing one round trip. That caps
sampling at roughly **200 Hz**, so it is host-paced polling rather than capture.

`examples/logic_poll.rs` measures the achievable rate on your machine, watches
the pins, and estimates a frequency per channel — and warns when the edge rate
approaches the sample rate, because past that point the reading is aliased
rather than merely imprecise. Measured on a Bus Pirate 6:

| Signal on IO0 | Reported | Verdict |
| --- | --- | --- |
| 20 Hz | **20.0 Hz** | accurate |
| 10 kHz | 52.2 Hz | aliased — warning fires |

Use it for buttons, relays, slow blinks and rails settling. For bus traffic or
anything above ~100 Hz you need real capture, which means leaving BPIO2 for the
SUMP binmode.

## Verified hardware

Tested against a **Bus Pirate 6**, hardware rev 6.2, firmware `d821f13`
(May 2026), BPIO 2.0: status round trip; I2C, SPI, UART, 1-Wire and LED mode
entry and transfers; transfer limits (512 B read/write, 640 B packet);
programmable supply (3299 mV set → 3312 mV measured); pull-ups; I2C ACK/NAK
detection; pin direction and level; and the 8-channel ADC verified against the
supply to within ~6 mV.

Not verified — see [ROADMAP.md](ROADMAP.md): I2C repeated-START, SPI
full-duplex refusal, UART data reaching RX, and whether `is_async` ever fires.

## Python bindings

Python bindings are built with [PyO3](https://pyo3.rs) and
[maturin](https://www.maturin.rs), behind the optional `python` cargo feature.
They wrap this same Rust driver, so there is one protocol implementation rather
than two.

### Building

```sh
python3 -m venv .venv
./.venv/bin/pip install maturin pytest
./.venv/bin/maturin develop        # builds the extension, installs it editable
```

### Usage

```python
from buspirate import BusPirate

with BusPirate("/dev/ttyACM2") as bp:
    print(bp.status())

    bp.power.enable(3300, 300)     # 3.3 V, 300 mA limit
    bp.power.pullups = True

    with bp.i2c(speed=400_000) as i2c:
        for addr in i2c.scan():
            print(f"device at 0x{addr:02x}")

    with bp.spi(speed=1_000_000, mode=0) as spi:
        jedec = spi.write_read(b"\x9f", 3)

    with bp.uart(baud=115_200) as uart:
        uart.write(b"hello\r\n")
        pending = uart.read_async()      # whatever has arrived, without waiting

    with bp.onewire() as ow:
        rom = ow.read_rom()              # single device; CRC is checked

    with bp.led("onboard") as led:       # or "ws2812" / "apa102"
        led.fill(1, (255, 0, 255))

    bp.power.disable()
```

Bus modes are context managers. The hardware allows one active mode at a time,
and in Rust that is enforced by the borrow checker; in Python the same rule is
enforced at runtime, so entering a second mode while one is open raises:

```python
with bp.i2c():
    with bp.spi():   # BusPirateError: cannot enter SPI: the device is
        ...          # already in I2C mode; exit that `with` block first
```

Reads return `bytes`. Errors map onto Python builtins where the meaning lines
up — `TimeoutError`, `OSError`, `NotImplementedError`, `ValueError` — with
`BusPirateError` (and its `DeviceError` / `ModeUnavailableError` subclasses)
only for device-specific faults. Type stubs and `py.typed` ship with the
package, so editors and mypy see the full API.

### Examples and tests

```sh
./.venv/bin/python python/examples/status.py      # dump device status
./.venv/bin/python python/examples/selftest.py    # both bus modes, no power applied
./.venv/bin/python python/examples/i2c_scan.py    # power the bus and scan
./.venv/bin/python python/examples/power_sweep.py # sweep the supply

./.venv/bin/python -m pytest                      # hardware tests auto-skip if absent
```

Set `BUSPIRATE_PORT` to override the port the tests use. Tests marked
`hardware` are skipped automatically unless a device actually answers a BPIO2
status request — being merely present as a device node is not enough, since a
Bus Pirate in the wrong binmode enumerates fine but never replies.

## Modules

| Module      | Covers |
| ----------- | ------ |
| `device`    | Connection and port discovery, status queries, mode entry, bit order, reset |
| `i2c`       | I2C master + `embedded_hal::i2c::I2c` |
| `spi`       | SPI master + `embedded_hal::spi::SpiDevice` and `SpiBus` |
| `power`     | Programmable PSU, pull-ups, LEDs |
| `uart`      | UART + `embedded_io::{Read, Write}`, with unsolicited-receive handling |
| `led`       | WS2812 / APA102 / on-board addressable LEDs |
| `onewire`   | 1-Wire master, ROM commands, Dallas/Maxim CRC-8 |
| `logic`     | Pin direction/level access, 8-channel ADC, `embedded_hal::digital` pins, `DelayNs` |
| `transport` | COBS framing over serial |
| `raw`       | Generated FlatBuffers types, for anything unwrapped |

## embedded-hal and embedded-io

| Trait | Implemented on |
| --- | --- |
| `embedded_hal::i2c::I2c` | `I2c` |
| `embedded_hal::spi::SpiDevice` | `Spi` — drives chip select for you |
| `embedded_hal::spi::SpiBus` | `SpiBusHandle` — leaves chip select alone |
| `embedded_hal::digital::{OutputPin, InputPin, StatefulOutputPin}` | `Pin` |
| `embedded_hal::delay::DelayNs` | `Delay` |
| `embedded_io::{Read, Write}` | `Uart` |

`embedded-hal` 1.0 dropped its own serial traits, so a UART is expected to be an
`embedded-io` byte stream — `Uart` implements both halves. `Read` buffers, so it
returns as soon as anything is available rather than blocking for a full buffer:
unsolicited data is drained first, and only an empty buffer falls back to
requesting a single byte.

### Sharing one bus between drivers

`I2c` composes with the standard wrappers, so several drivers can share it:

```rust
let shared = RefCell::new(bp.i2c(I2cConfig::default())?);
let mut sensor = RefCellDevice::new(&shared);
let mut eeprom = RefCellDevice::new(&shared);
```

See `examples/shared_bus.rs`. Nothing extra is needed in this crate — it works
because the `embedded-hal` impls are there.

### What is not implemented, and why

- **`pwm::SetDutyCycle`** — not expressible. The Bus Pirate *has* a frequency
  generator, but it is a terminal command: BPIO2's schema has no PWM, duty or
  frequency field, and `bpio.c` contains no handling for one. Use `G` on the
  terminal.
- **Multiple SPI slaves.** `SpiBusHandle` looks like it should pair with
  `embedded-hal-bus` and a chip select from a spare IO pin, but that does not
  compile: the bus handle and `Pin` both borrow the same `BusPirate` mutably.
  Sharing one device between them needs interior mutability, which this crate
  does not offer yet. Tracked in [ROADMAP.md](ROADMAP.md).
- **`embedded_hal_async::digital::Wait`** — means "wake me on an edge". Polling
  at ~200 Hz and calling it edge detection would misrepresent the hardware.

## Known limitations

- **SPI is half-duplex.** BPIO2's `DataRequest` carries a write buffer and a
  read *count*, so the device always writes then reads. `Operation::Transfer`
  and `TransferInPlace` return `Error::FullDuplexUnsupported`. Write-then-read
  covers flash, EEPROM, display and register-based parts.
- **`logic` is not a logic analyzer.** It does polled pin and ADC access.
  Timed capture lives behind the SUMP binmode, a different protocol on the same
  port — using it means leaving BPIO2, so it would be a separate client.
- **1-Wire ROM search is unavailable.** The search algorithm needs bit-level
  access — read a bit, read its complement, write a direction bit — but BPIO2's
  `DataRequest` is byte-oriented with no way to express a partial byte. Use
  `read_rom()` (single device) or `match_rom()` (address already known).
  A 1-Wire reset also does not report the presence pulse, so `reset()` succeeds
  on an empty bus; `read_rom()` is the reliable presence check since it
  validates the ROM CRC.
- **Not every advertised mode can be entered.** Which ones work depends on the
  firmware, and `modes_available` over-reports. On `d821f13` (May 2026):
  `HiZ`, `1WIRE`, `UART`, `I2C`, `SPI` and `LED` are enterable, while
  `HDUART`, `2WIRE`, `3WIRE`, `DIO`, `INFRARED` and `JTAG` reject
  `enter_mode` with "Invalid mode name". An older `985173b` build allowed only
  four. Re-check after a firmware update rather than trusting this list.
- **LED writes are reported as failures by the firmware.** `bpio_led_transaction`
  returns its byte count where the caller expects an error code, so every write
  of one byte or more reports "Protocol request failed" *because* it succeeded,
  while a zero-byte write reports OK. The pixels are written regardless —
  confirmed visually. `led_exchange` swallows that one message for non-empty
  writes; the handler has no real failure path, so nothing is being hidden.
- **`LedType::Onboard` is a single RGB LED**, not the 18-LED chain. The
  `led_count` in a status response belongs to `power().leds()`, which is a
  different path; sizing an LED-mode write from it lights only the first pixel.
- **`hardware_selftest` is a firmware stub and is not exposed.** The schema has
  the flag and the device accepts it, but the firmware never runs a test — the
  call is commented out and the result hardcoded, so it always reports success
  in a bare 1.4 ms round trip. Exposing it would mean shipping a self-test that
  always passes without testing anything. Use `~` on the terminal.
- **Binmode cannot be selected programmatically** (see Device setup).

## Troubleshooting

**Everything times out, but the device is otherwise fine.**
Check the active binmode on the terminal port with `i`. The factory default is
**SUMP logic analyzer**, not BPIO2, and SUMP silently consumes anything that
isn't a SUMP command — so requests vanish with no reply. If the device reports
`Configuration file: Not Detected`, its saved settings were lost and it has
reverted to that default; re-select BPIO2 and save it.

**Both serial ports are completely silent.**
The device may be blocked on the first-boot wizard (`VT100 compatible color
mode? (Y/n)`), which is invisible unless something is attached to the terminal
port. Answer it, or power-cycle and answer it. A USB re-enumeration will not
clear this — the device needs actual power removal.

**`scan()` returns all 112 addresses.**
The bus is not powered or not pulled up, so SDA floats and every address reads
as an ACK. Call `power().enable(3300, 300)` and `power().pullups(true)` first.

**Everything times out, and the process hangs on exit.**
The device is not consuming data on the binmode port. Bytes sit in the kernel's
output buffer, so `close()` blocks — which also means an `Err` returned from
`main` never prints, because locals are dropped before the runtime reports it.
Confirm the device is really in BPIO2 (`binmode` on the terminal port) and that
you are on the second CDC interface.

**Do not call `flush()` on the port.** `serialport`'s flush is `tcdrain()`,
which blocks forever on a Linux `cdc_acm` tty whose peer isn't reading.
`write_all` alone is sufficient. This crate deliberately omits the flush.

**Baud rate.** USB CDC ignores the line rate. The upstream reference clients
nominate 3 Mbaud, but on Linux that is a non-standard divisor and `open()` can
block, so this crate uses 115200.

## Command-line tool

```sh
cargo install --path . --features cli
```

```sh
buspirate list                       # discover attached devices
buspirate status
buspirate modes                      # which modes this firmware really accepts
buspirate power on 3300 --ma 300
buspirate i2c scan --power           # powers the bus, scans, restores
buspirate i2c xfer 0x50 00 --read 4
buspirate spi xfer 9f --read 3
buspirate uart monitor
buspirate led onboard ff00ff
buspirate adc --watch
buspirate completions bash > ~/.local/share/bash-completion/completions/buspirate
```

Ports are discovered automatically. `-v` surfaces the crate's logging, `-vv`
adds frame dumps, and `--json` makes every command machine-readable. Exit codes
distinguish usage errors (2), device errors (1) and no device found (3).

The tool refuses `power on 0`, because the firmware silently substitutes ~3.3 V
for it, and reports an all-112-address I2C scan as an unpowered bus rather than
as 112 devices. See [docs/CLI.md](docs/CLI.md).

## Analog measurement

Every IO pin has its own analog input, so one round trip yields eight
simultaneous voltage readings:

```rust
let mv = bp.io().adc_mv()?;          // all eight, millivolts
let v  = bp.io().volts(0)?;          // one pin, volts
```

```sh
cargo run --example voltmeter            # continuous 8-channel display
cargo run --example voltmeter -- --once
```

Accuracy, measured against the programmable supply on a Bus Pirate 6 by driving
a pin and comparing:

| Supply | Pin driven high | Supply's own reading | Delta |
| --- | --- | --- | --- |
| 1500 mV | 1474 | 1477 | -3 |
| 3300 mV | 3312 | 3306 | +6 |
| 5000 mV | 4964 | 4969 | -5 |

So within about **6 mV** across the range. A pin driven low reads a floor of
roughly **25 mV** rather than zero, and a floating pin sits around 60-75 mV, so
treat small readings with care rather than as ground.

## Logging

The crate logs through the [`log`](https://docs.rs/log) facade, so install any
backend you like. It is silent unless one is installed, and the examples use
`env_logger`:

```sh
RUST_LOG=buspiratelib=debug cargo run --example status    # notable events
RUST_LOG=buspiratelib=trace cargo run --example status    # every frame, hex
```

```
TRACE buspiratelib::transport  tx 36 bytes (38 encoded): 10 00 00 00 0c 00 0c 00 ...
DEBUG buspiratelib::transport  timed out after 1s with 0 bytes buffered
```

What each level covers:

| Level | Events |
| --- | --- |
| `trace` | every frame sent and received, hex-dumped (truncated past 48 bytes) |
| `debug` | mode entry and limits, timeouts, discarded buffers, stashed async data, the LED workaround firing |
| `warn` | a COBS decode failure, or a stale reply discarded because it did not match the expected response type |

Those two warnings are the ones worth watching. A discarded stale reply means an
earlier request timed out and was answered late — the desync this crate now
handles, and the signal that something upstream gave up.

Adding a backend to a library consumer:

```toml
[dependencies]
env_logger = "0.11"
```

```rust
env_logger::init();   // silent unless RUST_LOG is set
```

The Python bindings do not yet forward these to Python's `logging`; that would
need `pyo3-log`.

## Continuous integration

`.github/workflows/ci.yml` runs two jobs on Ubuntu, both with
`RUSTFLAGS: -D warnings`:

- **Rust** — `cargo fmt --check`, build, `clippy --all-targets --all-features`,
  `cargo test` with and without the `python` feature, and `cargo doc`.
- **Python bindings** — builds via `pip install .` and runs pytest.

The hardware-marked Python tests skip themselves when no Bus Pirate answers a
BPIO2 status request, so the suite passes on a runner with nothing attached
while still covering the module surface, typing and error mapping.

Note `serialport` links against `libudev`, so the workflow installs
`libudev-dev` before building.

## Regenerating the protocol bindings

`src/bpio_generated.rs` is checked in so downstream users don't need `flatc`.
After updating `schema/bpio.fbs`:

```sh
flatc --rust --gen-object-api -o src/ schema/bpio.fbs
```

The schema comes from
[DangerousPrototypes/BusPirate-BPIO2-flatbuffer-interface](https://github.com/DangerousPrototypes/BusPirate-BPIO2-flatbuffer-interface).
