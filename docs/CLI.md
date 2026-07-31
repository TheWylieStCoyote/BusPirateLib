# `buspirate` — command-line interface

Design notes for a CLI over this library. The point is to make everything
already built usable without writing Rust, and to bake in the traps this
project has spent a lot of effort discovering, so a user hits a warning instead
of a wrong answer.

Status: **specification, not yet implemented.**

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
| `-t, --timeout <MS>` | 1000 | Raised automatically for commands that need it |
| `-v, -vv` | off | Maps to the `log` levels already in the crate: `-v` is debug, `-vv` is trace with full frame dumps |
| `--json` | off | Machine-readable output for scripting |
| `--no-color` | auto | Also honours `NO_COLOR` |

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

`uart monitor` drains unsolicited receive data and prints it as it arrives, with
`--hex` for non-text.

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

`pins watch` reuses the polling logic from `examples/logic_poll.rs`, including
its aliasing warning — the poll ceiling is roughly 200 Hz, and a faster signal
produces a plausible but wrong frequency rather than nothing.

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

**Human output** is aligned and colourised when the terminal supports it:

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
`3` no device found. Distinguishing 3 matters for scripts that poll for hardware.

## Safety rules the CLI enforces

These exist because each has already produced a wrong answer during
development:

1. `power on 0` is refused — the firmware silently gives ~3.3 V.
2. `i2c scan` returning all 112 addresses is reported as "bus looks unpowered",
   not as 112 devices.
3. Any command that enables the supply restores it on exit, including on error
   and on Ctrl-C, so an aborted command cannot leave the rail live at 5 V.
4. `--json` never mixes prose into stdout.

## Explicit non-goals for v1

- **No interactive shell.** The device already has one on its terminal port.
- **No SUMP capture** (see above).
- **No terminal-port commands** — `binmode`, `format`, the frequency generator.
  Driving the terminal is a separate piece of machinery and mixing it in would
  blur which port a command talks to.

## Build order

1. Skeleton: global options, `list`, `status`, `modes`, exit codes, `--json`.
2. Power and pins, with the safety rules, since those are what make it usable
   at a bench.
3. The buses: i2c, spi, uart, onewire, led.
4. `adc --watch`, `pins watch`, `uart monitor`.
5. Shell completions via `clap_complete`, and a man page.
