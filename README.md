# buspiratelib

Host-side Rust driver for the **Bus Pirate 5/6**, speaking the BPIO2 binary
interface: FlatBuffers messages, COBS-framed, over the device's second USB CDC
serial port.

Implements `embedded-hal` 1.0 `I2c` and `SpiDevice`, so existing driver crates
work against hardware on your bench.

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

let mut bp = BusPirate::open("/dev/ttyACM2")?;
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
cargo run --example status   -- /dev/ttyACM2   # dump device status
cargo run --example selftest -- /dev/ttyACM2   # exercise both bus modes (no power applied)
cargo run --example i2c_scan -- /dev/ttyACM2   # power the bus and scan for devices
```

## Verified hardware

Tested against a **Bus Pirate 6**, hardware rev 6.2, firmware `main @ 985173b`
(Jan 2026), BPIO 2.0: status round trip, I2C and SPI mode entry, write and
write-then-read on both, transfer limits (512 B read/write, 640 B packet),
programmable supply (3299 mV set → 3312 mV measured), pull-ups, I2C ACK/NAK
detection, pin direction/value, and the 8-channel ADC.

## Logic analyzer (SUMP)

Real timed capture lives in the `sump` module — 8 channels, 131072 samples, up
to sysclk/2 (75 MHz on a Bus Pirate 6).

**SUMP is a different binmode and replaces BPIO2 on the same port.** Nothing
else in this crate responds while SUMP is selected, and vice versa. There are
only two CDC interfaces, so you cannot drive I2C through `BusPirate` and capture
it with SUMP at the same time. Switch modes from the terminal:

```text
m 1              # HiZ first, so no bus mode is holding the pins
binmode          # choose "SUMP logic analyzer"
```

```rust
use std::time::Duration;
use buspiratelib::sump::{CaptureConfig, Sump};

let mut sump = Sump::open("/dev/ttyACM2", Duration::from_secs(2))?;
sump.reset()?;
println!("{:?}", sump.id()?);          // "1ALS"
println!("{:#?}", sump.metadata()?);   // name, max rate, sample RAM, probes

let capture = sump.capture(CaptureConfig {
    sample_rate_hz: 1_000_000,
    sample_count: 4096,
    post_trigger: 4096,
    trigger: None,
})?;
println!("{} edges on ch0", capture.transitions(0).len());
```

```sh
cargo run --example logic_capture -- /dev/ttyACM2 1000000 4096
```

### Two traps the published docs don't mention

- **The sample-rate divider uses a nominal 100 MHz clock**, not the rate the
  device advertises: `rate = 100_000_000 / (divider + 1)`. Computing it against
  the published 62.5 MHz gives rates silently off by 1.6x.
- **`flags = 0` returns no data.** The firmware forces the sample width to 0 —
  its "invalid config" state — unless channel groups 2 and 3 are *explicitly*
  disabled. An 8-bit capture must send `0x38`. This crate handles it; a
  from-scratch client will hang without it.

Also note `QUERY_INPUT` (0x06) and `QUERY_STATE` (0x07) are accepted but return
nothing in the Bus Pirate firmware, so they aren't exposed here.

Verified on a Bus Pirate 6 against a 10 kHz square wave on IO0: captures at
500 kHz, 1 MHz and 4 MHz returned 163, 82 and 21 transitions against 163.84,
81.92 and 20.48 expected.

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
| `device`    | Connection, status queries, mode entry, reset |
| `i2c`       | I2C master + `embedded_hal::i2c::I2c` |
| `spi`       | SPI master + `embedded_hal::spi::SpiDevice` |
| `power`     | Programmable PSU, pull-ups, LEDs |
| `logic`     | Pin direction/level access, per-pin ADC |
| `transport` | COBS framing over serial |
| `raw`       | Generated FlatBuffers types, for anything unwrapped |

## Known limitations

- **SPI is half-duplex.** BPIO2's `DataRequest` carries a write buffer and a
  read *count*, so the device always writes then reads. `Operation::Transfer`
  and `TransferInPlace` return `Error::FullDuplexUnsupported`. Write-then-read
  covers flash, EEPROM, display and register-based parts.
- **`logic` is not a logic analyzer.** It does polled pin and ADC access over
  BPIO2, and each read is a full round trip (~5 ms), so it tops out around
  200 samples/sec. For timed capture use the `sump` module — a separate client
  for a separate binmode, which cannot be active at the same time as BPIO2.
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

## Regenerating the protocol bindings

`src/bpio_generated.rs` is checked in so downstream users don't need `flatc`.
After updating `schema/bpio.fbs`:

```sh
flatc --rust --gen-object-api -o src/ schema/bpio.fbs
```

The schema comes from
[DangerousPrototypes/BusPirate-BPIO2-flatbuffer-interface](https://github.com/DangerousPrototypes/BusPirate-BPIO2-flatbuffer-interface).
