# `buspirate-tui` — terminal workbench

Design notes for an interactive terminal UI over this library. `docs/CLI.md`
covers the one-shot tool; this covers the one thing that tool structurally
cannot do.

Status: **all five steps done**, verified against hardware. Build with
`cargo build --features tui`, run `buspirate-tui`.

Exit codes match the CLI's: 0 success, 1 device error, 3 nothing to talk to.
A TUI that never manages to open the port must not report success.

## Why this exists

A CLI invocation opens the port, does one thing, and exits. That is the right
shape for scripting and it is what the `buspirate` binary is for. It also means
two capabilities are permanently out of reach:

- **A UART terminal.** Typing and seeing replies needs one live session.
  `buspirate uart write` and `buspirate uart monitor` are separate processes and
  cannot share the port — the second gets "device busy".
- **Anything that watches while you act.** `pins watch` and `adc --watch` occupy
  the terminal completely; you cannot run a scan while they are up.

Everything else here — the scanner, the pin controls — is a convenience. The
UART terminal is the reason.

## Two measurements that decided the architecture

Both taken against the device, not reasoned about.

**A live header survives a mode change.** `status`, `adc` and `pins` all answer
normally while UART mode is active. So the header does not have to be torn down
to run a bus operation, and the UI does not need a "stop watching first" state.

**Polling and UART receive coexist.** This looked like it would be the central
conflict: the firmware emits unsolicited data only while no request is
outstanding (`bpio.c:790`), so a refresh loop ought to starve the terminal. It
does not, because `exchange()` already sets aside any async frame it meets while
waiting for a reply. Measured: 24 bytes of UART data collected across 18
dashboard refreshes, including bytes the device had been holding in its FIFO
from before the polling started.

That second result is what makes the workbench layout possible at all. Had it
gone the other way, the UART panel would have had to suspend the header.

## Threading

**A worker thread owns the `BusPirate`. The UI thread never touches it.**

```
 UI thread (main)                        device thread
   crossterm raw mode                      owns BusPirate
   redraw <=30 Hz from a local cache       executes one command at a time
   key events                              polls when idle
        |  Command  (mpsc)  ------------------->  |
        |  <---------------  Event  (mpsc)        |
```

Non-negotiable, because device calls block: a UART read is allowed a full second
*per byte* by the firmware, so a 16-byte read can occupy the device for 16
seconds. A UI that called that inline would be frozen for 16 seconds.

**Async is not the answer here.** `feat/async_rust` exists, but one Bus Pirate is
one serial port and BPIO2 is strictly request/response — async makes nothing
faster and adds a runtime. A thread and two channels is simpler and enough. The
async work becomes relevant only if this ever shows several devices at once,
which is a different feature with a known blocker (`ROADMAP.md`: the USB serial
number is a constant, so devices cannot be told apart).

## Refresh budget

Polling is not free, but it is cheaper than expected: a single `StatusRequest`
already carries the PSU, pull-ups, ADC and both pin registers, so the **entire
header is one round trip** at 5.3 ms rather than the three it first looked like.

- **5 Hz full refresh** — about 2.5% of the device's time. Visible latency on
  the ADC is 200 ms, fine for what is effectively a voltmeter.
- **`poll_async` in the gaps** — cheaper than a full refresh and lower latency,
  used when the UART panel has focus.
- **Polling pauses while a command runs.** A scan takes 220 ms and a UART read
  can take seconds; competing with it would just queue requests, and queued
  requests on this firmware are silently dropped (`ROADMAP.md`).

The measured round-trip time belongs on screen. It is the first thing that tells
you the device is struggling.

## Layout

```
┌ Bus Pirate 6  d821f13  BPIO 2.0  /dev/ttyACM2 ─────────────┐
│ mode UART   supply 3.30V/1mA   pull-ups off                │
│ pins ●○○○◐●○○   adc 0.06 0.06 0.07 0.07 0.08 0.08 0.07 V   │
└────────────────────────────────────────────────────────────┘
┌ UART 115200 8N1 ──────────────┐┌ I2C ────────────────────┐
│ > AT                          ││    0 1 2 3 4 5 6 7 8 9  │
│ OK                            ││ 00  . . . . . . . . .   │
│ > AT+VER                      ││ 20  . . 50● . . . . .   │
│ 1.4.2                         ││                         │
│ _                             ││ [s]can  [p]ower+scan    │
└───────────────────────────────┘└─────────────────────────┘
 [1]uart [2]i2c [3]pins [4]log   [q]uit
```

The header is always visible. Panels are tabs, not tiles, below a width
threshold.

**Log panel.** The crate is already instrumented with `log`; today the only way
to see it is `-vv`, which destroys the display. A pane that captures it is
close to free and is the difference between "it didn't work" and knowing why.

## Safety rules

Every rule the CLI enforces, for the same reasons, plus what the loopback work
turned up. These live in `src/safety.rs` in the library so both binaries share
one copy rather than drifting, and so they can be tested without hardware.

1. `power on 0` refused — the firmware substitutes ~3.3 V and reports success.
2. An all-addresses I2C scan is reported as an unpowered bus, not 112 devices.
3. Supply and pull-ups are restored when the session ends — including on
   SIGTERM and SIGHUP. A powered scan deliberately leaves them on, since an
   interactive session usually wants to keep working with the bus it just
   found; the panel says so rather than claiming an immediate restore.
4. **The UART panel warns when the supply is off.** Receive silently sees
   nothing, because the IO direction buffers are unpowered. In a TUI this is
   worse than in the CLI: a terminal that shows nothing looks like a dead link
   rather than an error.

## What a TUI has to get right that the CLI did not

- **A panic in raw mode wrecks the terminal.** Needs a panic hook that restores
  it before the message prints, or the backtrace is unreadable and the shell is
  left broken.
- **Exit must restore the device**, not just the terminal — supply off if the
  session enabled it. The same tidy-up problem Ctrl-C forced twice in the CLI,
  and the same rule applies: record the previous state before changing anything.
- **Ctrl-C is a key event, not a signal**, once raw mode is on. SIGTERM and
  SIGHUP are handled so a killed session does not leave the rail live; SIGKILL
  cannot be, and does.
- **The device thread must outlive nothing.** If it dies, the UI must say so
  rather than freezing on a channel that will never answer.

## Keys

Global: `tab` next panel, `^C` quit. `1`-`6` and `q` also work everywhere
*except* the UART, SPI and 1-Wire panels, which take printable keys for their
input lines — `tab` is the escape hatch that always works, which is why the footer
says so.

| Panel | Keys |
| --- | --- |
| Pins | up/down select, `h` high, `l` low, `i` release to input, `p` supply on (prompts for mV), `o` supply off, `u` pull-ups |
| I2C | `s` scan, `P` scan with supply and pull-ups, up/down pick an address, type hex and `enter` to write-then-read, `^R` read only, `^N` read length, `^L` clear |
| 1-Wire | `enter` connect, `^R` reset and report presence, `^O` read ROM, `^K` skip ROM, `^N` read length, or type hex to reset-write-read |
| SPI | `enter` connect, then type hex and `enter` to transfer; `^D` duplex/write-then-read, `^R` read length, `^M` mode, `^S` speed, `^J` JEDEC probe, `^L` clear |
| UART | `enter` connect, then type and `enter` to send; `^H` hex/text, `^B` baud, `^L` clear |
| Log | none; `-v` adds request detail, `-vv` full frame dumps |

## Build order

1. ✅ Skeleton: device thread, channels, live header, clean exit, panic hook.
2. ✅ Pins and ADC panel, with the supply controls.
3. ✅ I2C panel: the scan grid and the floating-bus warning.
4. ✅ The UART terminal.
5. ✅ Log panel.
8. ✅ I2C transactions — the panel found devices and could not then talk to
   them, which made it the one place the TUI was strictly less capable than
   the CLI. Write, read, and the write-then-read that nearly every part wants:
   send a register number, read its value. Addresses are picked with up/down
   from the scan results rather than retyped.
7. ✅ 1-Wire panel — reset with real presence reporting, READ ROM with the
   family code decoded, SKIP ROM, and a transfer console. No device search:
   BPIO2 cannot express one, so the empty panel says so rather than leaving
   someone hunting for a scan key.
6. ✅ SPI panel — a transfer console, since SPI has nothing to discover: no
   address space to sweep and no unsolicited data. `^J` sends `9f`, the JEDEC
   ID command that nearly every SPI flash part answers, and the manufacturer
   byte is decoded when it looks like a real reply.

## What hardware testing changed

The panels were driven through `tmux` against a real device — `capture-pane`
gives the rendered screen, which piping cannot, since ratatui positions the
cursor rather than emitting lines in order.

**Driving a pin needs the supply too.** IO2 set high reads 3.319 V with the
supply on and 0.070 V without, while still reporting itself as an output. The
Pins panel contradicted the ADC beside it until it grew the same warning the
UART panel has. Same cause: the IO buffers are unpowered.

**A killed session left the rail live.** This document said SIGTERM needed
handling and it had not been done; `tmux kill-session` was what exposed it,
mid-test, on a session that had the supply on. SIGTERM and SIGHUP now set a flag
that the UI loop turns into an ordinary exit, so the restore runs — verified for
both. SIGKILL cannot be caught and does leave the rail live; nothing can change
that.

**A typing mistake vanished before it could be read.** UI complaints shared a
field with device errors, which the next successful poll clears — within 200 ms,
long enough to see a flash and not read it. They are separate now, and a
complaint survives until the next keypress.

**The log panel started out looking broken.** The library logs only unusual
events, so a healthy session produced an empty pane. The device thread now logs
each command and how long it took, which is what makes the pane worth having.

## Non-goals

- **No SUMP capture.** Same reason as the CLI: it replaces BPIO2 on the port, so
  every other panel would stop working.
- **No terminal-port access.** `binmode`, `format` and the frequency generator
  live on the other USB interface; mixing them in would blur which port a
  keystroke talks to.
- **Not a replacement for the CLI.** Scripting stays with `buspirate`.
