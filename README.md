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
- **`logic` is not a logic analyzer.** It does polled pin and ADC access.
  Timed capture lives behind the SUMP binmode, a different protocol on the same
  port — using it means leaving BPIO2, so it would be a separate client.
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
