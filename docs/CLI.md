# `buspirate` — command-line interface

Design notes for a CLI over this library. The point is to make everything
already built usable without writing Rust, and to bake in the traps this
project has spent a lot of effort discovering, so a user hits a warning instead
of a wrong answer.

Status: **implemented**, except `logic` capture (see below). Install with
`cargo install --path . --features cli`.

## Shape

Binary name `buspirate`, with `bp` suggested as a shell alias rather than the
installed name — `bp` is short enough to collide with other tools on a user's
`PATH`, and squatting it in a published crate would be rude.

Behind a `cli` cargo feature so that `cargo add buspiratelib` does not drag in
`clap` for people who only want the library:

```toml
[features]
cli = ["dep:clap"]

[[bin]]
name = "buspirate"
required-features = ["cli"]
```

Installed with `cargo install buspiratelib --features cli`.

## Global options

| Flag | Default | Notes |
| --- | --- | --- |
| `-p, --port <PATH>` | auto-discover | Falls back to `find()`; errors listing candidates if several are attached |
| `-t, --timeout <MS>` | 1000 | Raised automatically by `uart read`, which needs a second per byte |
| `-v, -vv` | off | Maps to the `log` levels already in the crate: `-v` is debug, `-vv` is trace with full frame dumps |
| `--json` | off | Machine-readable output for scripting |

Colour and `--no-color` were specified but **not implemented**: the output is
plain text. Worth adding, but nothing depends on it.

Auto-discovery matters: every example in this repo has hardcoded
`/dev/ttyACM2`, and the port renumbers whenever the device re-enumerates.

## Commands

### Discovery and status

```
buspirate list                    # every attached Bus Pirate
buspirate status                  # versions, mode, PSU, pins, ADC, disk
buspirate modes                   # which modes can ACTUALLY be entered
buspirate reset
```

`modes` deserves its place. The device advertises twelve modes in
`modes_available` and, depending on firmware, will refuse most of them with
"Invalid mode name". That matrix has had to be probed by hand repeatedly during
development, and the answer changes with firmware. The command probes each mode
and prints what genuinely works:

```
firmware d821f13   BPIO 2.0
  ok   HiZ  1WIRE  UART  I2C  SPI  LED
  no   HDUART  2WIRE  3WIRE  DIO  INFRARED  JTAG
```

`list` prints the identity caveat rather than implying the fields distinguish
devices, because they do not — the USB serial is a constant.

### Power

```
buspirate power on 3300 --ma 300
buspirate power off
buspirate power measure
buspirate pullups on|off
```

`power on 0` is **rejected with an explanation**. The firmware silently
substitutes ~3.3 V for a requested 0 mV and reports success, so a naive
pass-through would energise the rail while the user believed it was off. The
CLI refuses and points at `power off`.

### Buses

```
buspirate i2c scan
buspirate i2c write  0x50 00 01 02
buspirate i2c read   0x50 4
buspirate i2c xfer   0x50 00 --read 4      # write then repeated-START read

buspirate spi write  9f --speed 1000000 --mode 0
buspirate spi read   3
buspirate spi xfer   9f --read 3

buspirate uart write "hello\r\n" --baud 115200
buspirate uart read  16
buspirate uart monitor                      # stream until Ctrl-C

buspirate onewire reset
buspirate onewire read-rom
buspirate onewire xfer cc-be --read 9

buspirate led onboard ff00ff
buspirate led ws2812 ff0000 00ff00 0000ff   # one colour per pixel
```

`i2c scan` **warns when the result is implausible**. On an unpowered bus with no
pull-ups, SDA floats and all 112 addresses appear to acknowledge. Rather than
printing 112 device addresses, the CLI says the bus looks unpowered and suggests
`power on` and `pullups on`. This is the single most misleading result the
hardware produces.

`uart monitor` **listens passively** — after entering UART mode it sends
nothing at all — and prints received data as it arrives, with `--hex` for
non-text.

That is not a stylistic choice. The firmware offers no non-blocking read and no
way to ask how many bytes are buffered: `bytes_read: N` blocks until all N
arrive, one second per byte. The first implementation polled with one-byte
reads and did not work — requests piled up faster than the device answered them,
and it replied `Protocol request failed`. Worse, the firmware emits unsolicited
data only while no request is outstanding:

```c
// Check for async data if no request is pending
if (!tud_cdc_n_available(CDC_INTF)) { ... bpio_check_async_data(B, buf); }
```

so polling suppressed exactly the data it was trying to collect. `--poll` sets
the listen window and affects only how quickly Ctrl-C and `--seconds` are
noticed.

`uart read` raises the timeout to a second per byte before asking, because a
host timeout shorter than the device's does not merely fail — it leaves the
stream offset, since the device is still blocked when the next request arrives.
It also translates the firmware's generic `Protocol request failed`, which in
UART mode can only ever mean the RX timeout expired.

### Pins and analog

```
buspirate pins read                 # levels as a bit pattern
buspirate pins set 3 high
buspirate pins watch                # poll and print changes
buspirate adc                       # all eight channels, once
buspirate adc --watch               # continuous, like a voltmeter
```

`adc` prints volts with the measured caveats in `--help`: a driven-low pin
reads about 25 mV rather than zero, a floating pin 60–75 mV.

`pins watch` prints only transitions, marking which pins moved with `^` and `v`.

It does **not** yet carry the aliasing warning from `examples/logic_poll.rs`.
The poll ceiling is around 200 Hz, so anything faster is sampled into a
plausible but wrong picture — the example warns about that and the CLI should
too. Outstanding.

### Capture

```
buspirate logic --rate 1000000 --samples 4096 --out capture.bin
```

Deliberately **not implemented in the first version.** Capture means the SUMP
binmode, which replaces BPIO2 on the same port, so every other command stops
working while it is selected. That is a mode switch the user must make
deliberately from the terminal, and hiding it behind a subcommand would surprise
them. The command should exist only once it can explain that clearly, and only
after `feat/sump_logic` merges.

## Input and output conventions

**Hex input** accepts `0x50`, `50`, `ff00ff`, and space- or dash-separated runs
(`cc-be`, `de ad be ef`). Odd-length bare hex is an error rather than a guess.

**Human output** is aligned plain text (colour is not implemented):

```
$ buspirate status
device     Bus Pirate 6 rev 2      /dev/ttyACM2
firmware   d821f13  (May 27 2026)  BPIO 2.0
mode       HiZ
supply     off
pull-ups   off
pins       dir 0b00000000   val 0b00000000
adc        0.059  0.059  0.064  0.064  0.075  0.074  0.070  0.072  V
```

**`--json`** emits one object per invocation, so output can be piped into `jq`.
Errors go to stderr as JSON too when `--json` is set, so a script never has to
parse prose.

**Exit codes**: `0` success, `1` device or protocol error, `2` usage error,
`3` no device found, `130` interrupted. Distinguishing 3 matters for scripts
that poll for hardware. 130 is the shell's `128 + SIGINT`: since Ctrl-C is now
caught rather than fatal, returning 0 would make `while buspirate adc --watch;
do ...; done` impossible to interrupt.

**Pipes** behave. The default SIGPIPE disposition is restored at startup, which
Rust otherwise ignores, so `buspirate completions bash | head` exits quietly
instead of panicking with "failed printing to stdout".

## Safety rules the CLI enforces

These exist because each has already produced a wrong answer during
development:

1. `power on 0` is refused — the firmware silently gives ~3.3 V.
2. `i2c scan` returning all 112 addresses is reported as "bus looks unpowered",
   not as 112 devices.
3. `i2c scan --power` restores the previous supply and pull-up state
   afterwards — on success, on device error, and on Ctrl-C.

   Ctrl-C is caught rather than fatal, so the tidy-up runs before the process
   leaves. Getting this right took two corrections that only hardware could
   have surfaced. The state to restore is now recorded *before* anything is
   switched on, and everything between is wrapped in a closure so no `?` can
   return past the restore; the first version recorded it after enabling the
   pull-ups, so an interrupt in between left the rail live at 3.3 V. And
   because a signal aborts a blocked serial read with EINTR rather than
   unwinding, an interrupt was being reported as `io error: Interrupted system
   call` with exit 1 until that was mapped to the interrupt exit.

   Verified by interrupting a real scan at thirteen points across the powered
   window and reading the supply state back each time.

   A **second** Ctrl-C exits immediately without restoring, on the grounds that
   a tool you cannot quit is worse than one that leaves the rail on.
4. `uart read` raises the response timeout to match the firmware's one second
   per byte, so a short host timeout cannot desynchronise the stream.
5. `--json` never mixes prose into stdout.

## Explicit non-goals for v1

- **No interactive shell.** The device already has one on its terminal port.
- **No SUMP capture** (see above).
- **No terminal-port commands** — `binmode`, `format`, the frequency generator.
  Driving the terminal is a separate piece of machinery and mixing it in would
  blur which port a command talks to.

## Build order

1. ✅ Skeleton: global options, `list`, `status`, `modes`, exit codes, `--json`.
2. ✅ Power and pins, with the safety rules.
3. ✅ The buses: i2c, spi, uart, onewire, led.
4. ✅ `adc --watch`, `pins watch`, `uart monitor`.
5. ✅ Shell completions via `clap_complete`, and a man page via `clap_mangen`.

Remaining: `logic` capture, which waits on `feat/sump_logic`; colour output and
`--no-color`; and the `pins watch` aliasing warning.

`uart monitor` is now verified end to end against a jumper from IO4 to IO5:
bytes transmitted on TX are pushed back unsolicited and printed, batched two or
three at a time as the firmware's 200 us coalescing window predicts. Reproduce
with `cargo run --example uart_loopback`.

Two things that test turned up, both worth knowing before blaming your wiring:
**receive does nothing with the supply off**, because the IO direction buffers
are unpowered, and the failure is indistinguishable from a broken connection.
And a spurious `0x00` **sometimes** precedes the real data — seen on four runs
and then not on the next ten, trigger unidentified — so a lone leading NUL from
`monitor` is suspect rather than data.

## A rule that had to be learned twice

Argument validation runs in a `validate()` pass **before any device is opened**.
Both the power/pins work and the bus work were first written with the checks
inside the command bodies, and both times the result was that
`buspirate i2c write 0xA0 00` reported "no Bus Pirate found" — hiding the actual
mistake — and none of the rules could be exercised without hardware.

That is why the 7-bit address check, the odd-hex-digit check, the SPI mode
range, the colour format and the 0 mV refusal all live in one place away from
the device.
