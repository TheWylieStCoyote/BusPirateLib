# Roadmap and project notes

Working state, known constraints and outstanding work. The constraints section
matters most: nearly every one of them cost hours to discover and none is
obvious from the Bus Pirate's published documentation.

Last updated against firmware `d821f13` (May 2026), BPIO 2.0, on a Bus Pirate 6
rev 2.

## Where things stand

`master` has 13 commits. Both bus APIs are at parity between Rust and Python.

| Area | State |
| --- | --- |
| Modes | I2C, SPI, 1-Wire, UART, LED — every mode this firmware can enter |
| `embedded-hal` 1.0 | `I2c`, `SpiDevice`, `SpiBus`, `OutputPin`/`InputPin`, `DelayNs`, plus `embedded-io` for UART |
| Python bindings | full parity, type stubs, `py.typed` |
| Tests | 19 Rust (all offline), 36 Python (26 need hardware, auto-skip) |
| CI | Rust + Python jobs, `-D warnings`; on GitHub, runs on push |
| Logging | `log` facade, `trace` frames / `debug` events / `warn` anomalies |

Two unmerged branches, each 1 commit ahead and 9 behind:

- **`feat/async_rust`** — `AsyncBusPirate` on tokio-serial, `embedded-hal-async`
  impls, and a `codec` module extracting the pure protocol logic.
- **`feat/sump_logic`** — SUMP logic analyzer client (8ch, 131072 samples).

## Constraints worth knowing before planning anything

**The device over-reports its capabilities.** `modes_available` lists 12 modes;
only 6 can actually be entered. Re-check after any firmware change:

```sh
python3 -c "
from buspirate import BusPirate
with BusPirate('/dev/ttyACM2') as bp:
    s = bp.status(); print(s.firmware_git_hash, s.bpio_version)
    for m in s.modes_available:
        bp.enter_mode('HiZ')
        try: bp.enter_mode(m); print(' ok  ', m)
        except Exception: print(' no  ', m)
    bp.enter_mode('HiZ')"
```

**Published docs and firmware disagree, repeatedly.** Twelve cases so far, each
found only by reading `DangerousPrototypes/BusPirate5-firmware`:

| Finding | Consequence |
| --- | --- |
| SUMP `flags = 0` yields width 0, the "invalid config" state | device returns no data; a from-scratch client hangs |
| SUMP divider uses a nominal 100 MHz clock, not the advertised 62.5 MSPS | rates silently wrong by 1.6x |
| `QUERY_INPUT` / `QUERY_STATE` accepted but return nothing | any caller times out |
| `hardware_selftest` is a commented-out stub returning success | a self-test that always passes without testing |
| `bpio_led_transaction` returns its byte count where the caller expects an error code | successful LED writes report failure |
| UART `bytes_read: N` blocks for **1 s per byte** (`bpio_uart.c:33`), the clock resetting on each arrival | any host timeout under N seconds desyncs the stream rather than failing cleanly |
| A UART read timeout **discards bytes already taken from the FIFO** (`data_read_truncate(B, 0)`, `bpio.c:666`) | received data is lost, not delayed |
| Unsolicited `is_async` push is emitted **only while no request is outstanding** (`bpio.c:790`) | polling to monitor a line suppresses the data it is polling for |
| **The IO pins do nothing unless the supply is on** — the direction buffers are unpowered otherwise | UART never drives or receives, and a pin set high stays at 0.07 V while still reporting itself as an output |
| A spurious `0x00` **intermittently** precedes unsolicited UART data | a monitor shows a leading NUL that nobody transmitted |
| SPI **full duplex is available** via `start_alt`, described in the schema only as an "alternate start condition" | this crate returned `FullDuplexUnsupported` for two years' worth of an API that always worked |
| 1-Wire reset **does** report presence through BPIO2 — but only with the pull-ups on | an earlier "verified on a bare bus" test was run without them, and concluded the opposite |

The 1-Wire one is a lesson about verification rather than about firmware. 1-Wire
is open drain: the bus idles high through a pull-up and devices answer by
pulling it down, so with no pull-up the line never rises and a reset *always*
reads a presence pulse. Testing a bare bus with the pull-ups off can only ever
report a device, so the original experiment could not have found the truth.
Measured: supply on and pull-ups off reports a device on an empty bus; pull-ups
on correctly reports nothing. The claim shipped in `OneWire::reset`'s docs and
in `buspirate onewire reset`'s output, and both are corrected.

There is **no 1-Wire device search** over BPIO2, and there cannot be. The
firmware implements the full MAXIM AN3684 ROM search (`onewire_library.c`), but
exposes it only as a terminal command; BPIO2's data request moves whole bytes
and the search needs bit-level control. One device at a time via READ ROM, or
SKIP ROM to address them all.

The SPI one is the clearest case yet for reading the firmware first. The schema
field name says nothing; `bpio_spi.c` branches on it into a write loop that
captures a received byte per byte sent. Verified with a CDO-to-CDI loopback on
IO7 and IO4: `de ad be ef` written, `de ad be ef` read back in the same clocks.
`embedded_hal::spi::SpiBus::transfer` and `transfer_in_place` now work, and
`SpiBus` has been exercised against hardware for the first time.

Both of the last two were measured with a jumper from IO4 to IO5, not read out
of source. With the supply off no byte ever arrives; with it on the loopback is
byte-exact. Reproduce with `cargo run --example uart_loopback`.

The stray NUL is **not** reliably reproducible and should not be treated as
characterised: four consecutive runs showed it, the next ten did not, across
mode transitions, resets and power cycles. It has only ever appeared on the
unsolicited path, never through an immediate `read` or `write_read`. Worth
another look if it starts corrupting something; recorded here so the next
person does not mistake it for their wiring.

Two further notes on that last group. `Protocol request failed` is a single
string covering "the mode handler returned non-zero" (`bpio.c:665`); in UART
mode the handler has exactly one failure path, so there it always means the RX
timeout expired. And the async push **is present in firmware `d821f13`**, which
reports itself as BPIO 2.0 even though `is_async` is documented as a 2.2
addition — so do not gate on the reported version.

Desync is worse than it looks: the firmware's reader does one `tud_cdc_n_read`
and stops at the first COBS delimiter (`bpio.c:804`), so several queued requests
are drained together and only the first is answered. The rest vanish unanswered.

**Read the firmware before trusting a schema field.** That has paid off every
single time.

**Protocol limits that are not bugs.** SPI is half-duplex — `DataRequest`
carries a write buffer and a read *count*. 1-Wire ROM search is impossible for
the same reason: it needs bit-level access. Both are documented in the modules.

**BPIO 2.0 vs 2.2.** The device reports 2.0; the upstream schema and Python
client are 2.2 and the client rejects this device outright. `is_async` is a 2.2
feature, so the unsolicited-receive path may be entirely inert here — see
Verification gaps.

**Bus Pirates cannot be told apart programmatically.** This constrains any
multi-device work, so it is worth stating plainly. Nothing available over USB or
BPIO2 uniquely identifies a unit:

| Source | Value | Usable as an identity? |
| --- | --- | --- |
| USB descriptor serial | `"6buspirate"` | No — a constant, not per-unit. A typical peripheral reports something like `"4ADED2F9E3B159B5"` |
| BPIO2 `StatusResponse` | — | No — it has hardware, firmware and build fields but no unit identifier |
| `/dev/ttyACM*` | varies | No — renumbers across replugs, and this hardware re-enumerates readily |
| Terminal `i` command | `S/N: 3215215440179862` | Yes, but only on the **terminal** interface, not over BPIO2 |

So with several attached, identity is effectively *which USB socket a device is
plugged into* — stable only as long as the cabling is. `find_all()` returns
what is available and its documentation says this outright rather than implying
the fields distinguish devices.

Reading the real serial would mean opening the terminal interface as well as the
binmode one, which needs the terminal-driving machinery that is still deferred.

**This device's own health.** It has twice dropped off USB mid-session, still
reports `Configuration file: Not Detected`, and reverts to the first-boot wizard
and the SUMP binmode on power loss. A `format` from the terminal is the
documented fix and is worth doing before building on top of it.

## Backlog

### Decaying — do first

**Merge `feat/async_rust`.** It moved protocol logic into `codec.rs`; `master`
has since changed the same code nine times, adding the timeout-desync fix,
`find()`, `open_checked()`, three modes, the LED workaround and logging. Not a
mechanical merge — those changes need re-landing on the refactored structure.
Every further commit to `master` widens the gap.

### Cheap — minutes each, and two are defects

- **`LICENSE` file.** `Cargo.toml` declares MIT without shipping the text.
- **`#[non_exhaustive]` on `Error` and `Status`.** Two `Error` variants were
  added post-hoc, each technically a breaking change.
- **Packaging metadata**: `repository`, `keywords`, `categories`, `readme`, and
  `rust-version`. The MSRV is roughly 1.88 (edition 2024 plus let-chains) and is
  undeclared, so older toolchains fail confusingly.

### Substantial

- **A CLI binary.** `bp status`, `bp scan`, `bp spi read 0x9f 3`, `bp led ...`.
  Makes everything already built usable without writing Rust; probably the
  highest value-per-hour item left.
- **Rust hardware tests.** Python has 26 with auto-skip; Rust has none. Both
  bugs found so far were caught by hand, by luck.
- **`pyo3-log`**, so the logging is visible from Python.
- **Merge `feat/sump_logic`** — near-mechanical, unlike the async branch.
- **Report the firmware bugs upstream.** Quotes and reproductions are already in
  the commit messages. The LED one is a one-line fix that would let this crate
  delete a workaround.

### Known-impossible, recorded so they are not re-attempted

- **`pwm::SetDutyCycle`.** The frequency generator is terminal-only; BPIO2 has
  no PWM, duty or frequency field and `bpio.c` has no handling for one.
- **Multiple SPI slaves via `embedded-hal-bus`.** `SpiBusHandle` and `Pin` both
  borrow the `BusPirate` mutably, so a bus and its chip-select pin cannot
  coexist. Fixing it means offering a shared handle — `Rc<RefCell<BusPirate>>`
  or similar — which is a real design change, not a missing impl. Until then
  chip select must come from outside the device.
- **`embedded_hal_async::digital::Wait`.** Edge detection would have to be
  ~200 Hz polling, which would misrepresent what the hardware can do.

### Unexplored

- **The on-board FAT16 disk.** Exposed over USB mass storage; `Status` reports
  its size and usage but nothing uses it. The device runs script and macro files
  from it, so this is the route to driving the terminal side programmatically.
- **Multiple devices.** `find_all()` now returns a list, and `BusPirate` is
  `Send` with one port each, so several devices across threads already work.
  What remains is untestable here with a single unit: reading the real serial
  from the terminal interface so devices are distinguishable at all, and
  driving many devices from one thread, which is the use case where the async
  branch would finally pay off.
- **A codec fuzz target.** The parse path handles untrusted device input and has
  already produced `RangeOutOfBounds` from a corrupt frame.
- **FALA** follow-along analyzer; **`hardware_bootloader`** to script firmware
  updates; **Windows/macOS**, currently untested and Linux-shaped throughout.

## Verification gaps

Everything here is implemented but has never been confirmed against real
hardware, because each needs something not currently attached.

| Gap | Needs |
| --- | --- |
| I2C repeated-START in `write_read` | any real I2C device |
| SPI full-duplex refusal | a part that requires simultaneous exchange |
| UART data actually reaching RX | a jumper from IO4 to IO5 |
| **`is_async` ever firing** | the same jumper — and it may never fire on BPIO 2.0 |

The last one matters most. The unsolicited-receive path was built, generalized
and shipped across three commits on the assumption that UART would exercise it.
If the firmware does not emit 2.2 async frames, that code is dead. One jumper
settles it.

## Conventions

- Commit on whatever branch is checked out; branch choice is the maintainer's.
- Run build, `fmt --check`, clippy, the Rust tests and pytest before committing.
- Verify against hardware where possible, and say plainly when something was not
  verified rather than implying it was.
