//! `buspirate` — command-line access to a Bus Pirate 5/6.
//!
//! See `docs/CLI.md` for the design. The guiding idea is that the traps this
//! hardware sets should be caught here, so a user gets a warning rather than a
//! plausible wrong answer.

use std::process::ExitCode;

use buspiratelib::{BusPirate, Error};
use clap::{Parser, Subcommand};

mod hex;
mod output;
mod signal;
use output::Output;

/// Exit codes. Scripts polling for hardware care about the difference between
/// "no device" and "the device said no".
mod exit {
    pub const OK: u8 = 0;
    pub const DEVICE_ERROR: u8 = 1;
    pub const USAGE: u8 = 2;
    pub const NO_DEVICE: u8 = 3;
    /// 128 + SIGINT, the shell convention. Since the tool now catches Ctrl-C
    /// rather than dying from it, a zero here would make `while buspirate adc
    /// --watch; do ...; done` impossible to interrupt.
    pub const INTERRUPTED: u8 = 130;
}

/// Separates "you asked for something invalid" from "the device said no", so
/// the two get different exit codes without inspecting message text.
enum CliError {
    Device(Error),
    Usage(String),
    /// Ctrl-C. Carries no message: the user knows what they pressed, and for
    /// the watch commands this is the ordinary way to finish.
    Interrupted,
}

impl From<Error> for CliError {
    fn from(e: Error) -> Self {
        CliError::Device(e)
    }
}

impl CliError {
    fn code(&self) -> u8 {
        match self {
            CliError::Interrupted => exit::INTERRUPTED,
            CliError::Usage(_) => exit::USAGE,
            // Nothing to talk to is an environment problem, and scripts that
            // poll for hardware need to tell it apart from a device refusal.
            CliError::Device(Error::Serial(_) | Error::NotBpio2 { .. } | Error::NoDevice(_)) => {
                exit::NO_DEVICE
            }
            CliError::Device(_) => exit::DEVICE_ERROR,
        }
    }

    /// `None` where there is nothing useful to say, so main prints nothing.
    fn message(&self) -> Option<String> {
        match self {
            CliError::Interrupted => None,
            CliError::Usage(m) => Some(m.clone()),
            CliError::Device(e) => Some(e.to_string()),
        }
    }
}

#[derive(Parser)]
#[command(
    name = "buspirate",
    version,
    about = "Command-line access to a Bus Pirate 5/6 over BPIO2",
    long_about = "Talks to the Bus Pirate's BPIO2 binmode interface.\n\n\
                  The device must be in BPIO2 binmode: connect to its terminal \
                  port, run `binmode`, and choose the BPIO2 entry."
)]
struct Cli {
    /// Serial port of the binmode interface. Discovered automatically if omitted.
    #[arg(short, long, global = true, env = "BUSPIRATE_PORT")]
    port: Option<String>,

    /// Response timeout in milliseconds.
    #[arg(short, long, global = true, default_value_t = 1000)]
    timeout: u64,

    /// Increase logging: -v for events, -vv for full frame dumps.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,

    /// Emit JSON instead of formatted text.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List every attached Bus Pirate.
    List,
    /// Show what the device reports about itself.
    Status,
    /// Probe which modes can actually be entered.
    ///
    /// The device advertises more modes than its firmware will accept, and
    /// which ones work changes between firmware builds, so this asks rather
    /// than assumes.
    Modes,
    /// Reset the device. The connection drops; reopen afterwards.
    Reset,

    /// Programmable power supply.
    #[command(subcommand)]
    Power(PowerCmd),

    /// On-board pull-up resistors.
    #[command(subcommand)]
    Pullups(OnOff),

    /// Digital pin access.
    #[command(subcommand)]
    Pins(PinsCmd),

    /// I2C master.
    I2c {
        /// Bus speed in Hz.
        #[arg(long, default_value_t = 400_000, global = false)]
        speed: u32,
        #[command(subcommand)]
        cmd: I2cCmd,
    },

    /// SPI master.
    Spi {
        #[arg(long, default_value_t = 1_000_000)]
        speed: u32,
        /// Clock polarity/phase, 0-3.
        #[arg(long, default_value_t = 0)]
        mode: u8,
        #[command(subcommand)]
        cmd: SpiCmd,
    },

    /// UART.
    Uart {
        #[arg(long, default_value_t = 115_200)]
        baud: u32,
        #[command(subcommand)]
        cmd: UartCmd,
    },

    /// 1-Wire master.
    #[command(name = "onewire")]
    OneWire {
        #[command(subcommand)]
        cmd: OneWireCmd,
    },

    /// Addressable LEDs.
    Led {
        /// Chain type: ws2812, apa102, or onboard.
        #[arg(value_enum)]
        kind: LedKind,
        /// One RRGGBB colour per pixel.
        colours: Vec<String>,
        /// APA102 brightness, 0-31. Ignored by the other types.
        #[arg(long, default_value_t = 31)]
        brightness: u8,
    },

    /// Emit a shell completion script.
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },

    /// Emit a roff man page on stdout.
    Man,

    /// Read the eight analog inputs.
    Adc {
        /// Keep sampling until interrupted.
        #[arg(long)]
        watch: bool,
        /// Milliseconds between samples when watching.
        #[arg(long, default_value_t = 250)]
        interval: u64,
    },
}

#[derive(Subcommand)]
enum PowerCmd {
    /// Enable the supply.
    ///
    /// Note that 0 mV is not "off": the firmware rejects it and substitutes its
    /// own ~3.3 V default while reporting success, so this command refuses it.
    On {
        /// Millivolts, 800-5000.
        millivolts: u32,
        /// Current limit in milliamps; 0 means unlimited.
        #[arg(long, default_value_t = 300)]
        ma: u16,
    },
    /// Disable the supply.
    Off,
    /// Report configured and measured supply state.
    Measure,
}

#[derive(Subcommand)]
enum OnOff {
    On,
    Off,
}

#[derive(Subcommand)]
enum PinsCmd {
    /// Read every pin's level.
    Read,
    /// Drive one pin.
    Set {
        /// Pin number, 0-7.
        pin: u8,
        /// `high` or `low`.
        level: PinLevel,
    },
    /// Poll the pins and report changes until interrupted.
    Watch {
        /// Seconds to watch; omit to run until interrupted.
        #[arg(long)]
        seconds: Option<f64>,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum PinLevel {
    High,
    Low,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum LedKind {
    Ws2812,
    Apa102,
    Onboard,
}

#[derive(Subcommand)]
enum I2cCmd {
    /// Probe every non-reserved address.
    ///
    /// The bus must be powered and pulled up. On a floating bus every address
    /// appears to acknowledge, which this reports rather than passing off as
    /// 112 devices.
    Scan {
        /// Enable the supply and pull-ups for the scan, restoring them after.
        #[arg(long)]
        power: bool,
        /// Supply voltage to use with --power.
        #[arg(long, default_value_t = 3300)]
        millivolts: u32,
    },
    /// Write bytes to an address.
    Write { address: String, bytes: Vec<String> },
    /// Read bytes from an address.
    Read { address: String, count: usize },
    /// Write then read, with a repeated START between.
    Xfer {
        address: String,
        bytes: Vec<String>,
        #[arg(long)]
        read: usize,
    },
}

#[derive(Subcommand)]
enum SpiCmd {
    /// Write bytes with chip select asserted.
    Write { bytes: Vec<String> },
    /// Clock out bytes and capture the result.
    Read { count: usize },
    /// Write then read within one chip-select transaction.
    Xfer {
        bytes: Vec<String>,
        #[arg(long)]
        read: usize,
    },
}

#[derive(Subcommand)]
enum UartCmd {
    /// Transmit text, or hex with --hex.
    Write {
        data: Vec<String>,
        /// Treat the argument as hex rather than text.
        #[arg(long)]
        hex: bool,
    },
    /// Receive exactly `count` bytes.
    Read { count: usize },
    /// Print received data as it arrives, until interrupted.
    ///
    /// Listens passively: after entering UART mode it sends nothing, because
    /// the firmware emits received data on its own only while no request is
    /// outstanding. Polling it would suppress the very data being monitored.
    Monitor {
        /// Show bytes as hex rather than text.
        #[arg(long)]
        hex: bool,
        /// Seconds to listen; omit to run until interrupted.
        #[arg(long)]
        seconds: Option<f64>,
        /// Milliseconds to wait in each listen window. Only affects how
        /// quickly the command notices Ctrl-C or --seconds.
        #[arg(long, default_value_t = 250)]
        poll: u64,
    },
}

#[derive(Subcommand)]
enum OneWireCmd {
    /// Issue a reset pulse.
    ///
    /// This does not detect a device: the firmware succeeds on a bare bus.
    /// Use `read-rom`, which validates the ROM CRC.
    Reset,
    /// Read the 64-bit ROM code. Single device only; the CRC is checked.
    ReadRom,
    /// Reset, then SKIP ROM.
    SkipRom,
    /// Reset, write bytes, then read.
    Xfer {
        bytes: Vec<String>,
        #[arg(long, default_value_t = 0)]
        read: usize,
    },
}

fn main() -> ExitCode {
    // Before anything writes to stdout: this restores the default SIGPIPE
    // disposition, without which `buspirate completions bash | head` panics.
    signal::install();

    let cli = Cli::parse();
    init_logging(cli.verbose);
    let out = Output::new(cli.json);

    match run(&cli, &out) {
        Ok(()) => ExitCode::from(exit::OK),
        Err(e) => {
            // A signal delivered while blocked in a serial read aborts that
            // read with EINTR rather than unwinding, so without this an
            // interrupted `status` reports "io error: Interrupted system call"
            // and exit 1. Verified against a pty that never answers.
            let e = if signal::interrupted() {
                CliError::Interrupted
            } else {
                e
            };
            if let Some(message) = e.message() {
                out.error(&message);
            }
            ExitCode::from(e.code())
        }
    }
}

/// Wire `-v` into the crate's existing `log` output.
fn init_logging(verbosity: u8) {
    let level = match verbosity {
        0 => return,
        1 => log::LevelFilter::Debug,
        _ => log::LevelFilter::Trace,
    };
    // A deliberately minimal logger: pulling in env_logger for the binary would
    // add a dependency for something this small.
    struct Stderr;
    impl log::Log for Stderr {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            eprintln!("[{}] {}", record.level(), record.args());
        }
        fn flush(&self) {}
    }
    static LOGGER: Stderr = Stderr;
    let _ = log::set_logger(&LOGGER).map(|()| log::set_max_level(level));
}

fn run(cli: &Cli, out: &Output) -> Result<(), CliError> {
    // Completions and the man page are pure output; opening a device for them
    // would make `buspirate completions bash` fail on a machine with no
    // hardware, which is exactly where it gets run.
    // (Handled in the match below, which never calls open() for them.)

    // Check arguments before opening anything. Otherwise `power on 0` with no
    // device attached reports "no Bus Pirate found", hiding the real mistake —
    // and these rules could not be tested without hardware.
    validate(&cli.command)?;

    match cli.command {
        Command::List => commands::list(out)?,
        Command::Status => commands::status(&mut open(cli)?, out)?,
        Command::Modes => commands::modes(&mut open(cli)?, out)?,
        Command::Reset => commands::reset(&mut open(cli)?, out)?,
        Command::Power(ref cmd) => commands::power(&mut open(cli)?, out, cmd)?,
        Command::Pullups(ref state) => {
            commands::pullups(&mut open(cli)?, out, matches!(state, OnOff::On))?
        }
        Command::Pins(ref cmd) => commands::pins(&mut open(cli)?, out, cmd)?,
        Command::Adc { watch, interval } => commands::adc(&mut open(cli)?, out, watch, interval)?,
        Command::I2c { speed, ref cmd } => commands::i2c(&mut open(cli)?, out, speed, cmd)?,
        Command::Spi {
            speed,
            mode,
            ref cmd,
        } => commands::spi(&mut open(cli)?, out, speed, mode, cmd)?,
        Command::Uart { baud, ref cmd } => commands::uart(&mut open(cli)?, out, baud, cmd)?,
        Command::OneWire { ref cmd } => commands::onewire(&mut open(cli)?, out, cmd)?,
        Command::Led {
            kind,
            ref colours,
            brightness,
        } => commands::led(&mut open(cli)?, out, kind, colours, brightness)?,
        // Pure output — these must work on a machine with no hardware, which
        // is exactly where completions get generated.
        Command::Completions { shell } => commands::completions(shell),
        Command::Man => commands::man()?,
    }
    Ok(())
}

/// Lowest voltage the regulator will actually produce, and the ceiling.
const MIN_SUPPLY_MV: u32 = 800;
const MAX_SUPPLY_MV: u32 = 5000;

/// Argument rules that do not need a device. Each exists because the
/// underlying behaviour has already misled someone.
fn validate(command: &Command) -> Result<(), CliError> {
    match command {
        Command::Power(PowerCmd::On { millivolts, .. }) => {
            // The firmware accepts 0, ignores it, applies its own ~3.3 V
            // default and reports success — so passing it through would
            // energise the rail while the user believed it was off.
            if *millivolts == 0 {
                return Err(CliError::Usage(
                    "0 mV is not \"off\": the firmware substitutes its own ~3.3 V default \
                     and reports success. Use `buspirate power off`."
                        .to_string(),
                ));
            }
            if !(MIN_SUPPLY_MV..=MAX_SUPPLY_MV).contains(millivolts) {
                return Err(CliError::Usage(format!(
                    "{millivolts} mV is outside the supply's \
                     {MIN_SUPPLY_MV}-{MAX_SUPPLY_MV} mV range"
                )));
            }
            Ok(())
        }
        Command::Pins(PinsCmd::Set { pin, .. }) if *pin > 7 => Err(CliError::Usage(format!(
            "pin {pin} is out of range; the Bus Pirate has IO0-IO7"
        ))),

        // Everything below parses user input. Doing it here rather than in the
        // command bodies means a typo reports the typo, not "no Bus Pirate
        // found" — and it can be exercised without hardware.
        Command::I2c { cmd, .. } => match cmd {
            I2cCmd::Write { address, bytes } | I2cCmd::Xfer { address, bytes, .. } => {
                hex::parse_address(address).map_err(CliError::Usage)?;
                hex::parse_bytes(bytes).map_err(CliError::Usage)?;
                Ok(())
            }
            I2cCmd::Read { address, .. } => {
                hex::parse_address(address).map_err(CliError::Usage)?;
                Ok(())
            }
            I2cCmd::Scan { .. } => Ok(()),
        },

        Command::Spi { mode, cmd, .. } => {
            if *mode > 3 {
                return Err(CliError::Usage(format!("SPI mode must be 0-3, got {mode}")));
            }
            match cmd {
                SpiCmd::Write { bytes } | SpiCmd::Xfer { bytes, .. } => {
                    hex::parse_bytes(bytes).map_err(CliError::Usage)?;
                }
                SpiCmd::Read { .. } => {}
            }
            Ok(())
        }

        Command::Uart { cmd, .. } => {
            if let UartCmd::Write { data, hex: true } = cmd {
                hex::parse_bytes(data).map_err(CliError::Usage)?;
            }
            // A zero window would spin without ever giving the device a
            // chance to speak.
            if let UartCmd::Monitor { poll: 0, .. } = cmd {
                return Err(CliError::Usage(
                    "--poll must be at least 1 ms; a zero listen window never waits \
                     long enough to receive anything."
                        .to_string(),
                ));
            }
            Ok(())
        }

        Command::OneWire {
            cmd: OneWireCmd::Xfer { bytes, .. },
        } => {
            hex::parse_bytes(bytes).map_err(CliError::Usage)?;
            Ok(())
        }

        Command::Led { colours, .. } => {
            if colours.is_empty() {
                return Err(CliError::Usage(
                    "give at least one RRGGBB colour, e.g. `buspirate led onboard ff00ff`"
                        .to_string(),
                ));
            }
            for colour in colours {
                hex::parse_rgb(colour).map_err(CliError::Usage)?;
            }
            Ok(())
        }

        _ => Ok(()),
    }
}

/// Open the requested port, or discover one.
fn open(cli: &Cli) -> Result<BusPirate, Error> {
    let path = match &cli.port {
        Some(p) => p.clone(),
        None => BusPirate::find()?,
    };
    let mut bp =
        BusPirate::open_with_timeout(&path, std::time::Duration::from_millis(cli.timeout))?;
    // Fail early with a useful message rather than timing out later.
    match bp.status() {
        Ok(_) => Ok(bp),
        Err(Error::Timeout) => Err(Error::NotBpio2 { path }),
        Err(e) => Err(e),
    }
}

mod commands {
    use std::time::{Duration, Instant};

    use super::{
        CliError, I2cCmd, LedKind, OneWireCmd, Output, PinLevel, PinsCmd, PowerCmd, SpiCmd, UartCmd,
    };
    use buspiratelib::i2c::I2cConfig;
    use buspiratelib::led::{LedType, Rgb};
    use buspiratelib::spi::{SpiConfig, SpiMode};
    use buspiratelib::uart::UartConfig;
    use buspiratelib::{BusPirate, Error};

    pub fn list(out: &Output) -> Result<(), Error> {
        let devices = BusPirate::find_all()?;
        out.devices(&devices);
        Ok(())
    }

    pub fn status(bp: &mut BusPirate, out: &Output) -> Result<(), Error> {
        out.status(&bp.status()?);
        Ok(())
    }

    pub fn modes(bp: &mut BusPirate, out: &Output) -> Result<(), Error> {
        let status = bp.status()?;
        let mut usable = Vec::new();
        let mut rejected = Vec::new();

        for mode in &status.modes_available {
            // Return to HiZ first so a previous mode cannot affect the next.
            bp.enter_mode("HiZ", Default::default())?;
            match bp.enter_mode(mode, Default::default()) {
                Ok(()) => usable.push(mode.clone()),
                Err(_) => rejected.push(mode.clone()),
            }
        }
        bp.enter_mode("HiZ", Default::default())?;

        out.modes(&status, &usable, &rejected);
        Ok(())
    }

    pub fn reset(bp: &mut BusPirate, out: &Output) -> Result<(), Error> {
        bp.reset()?;
        out.note("reset requested; the connection is now closed");
        Ok(())
    }

    pub fn power(bp: &mut BusPirate, out: &Output, cmd: &PowerCmd) -> Result<(), CliError> {
        match *cmd {
            PowerCmd::On { millivolts, ma } => {
                // Range and the 0 mV trap are checked in validate(), before a
                // device is opened.
                bp.power().enable(millivolts, ma)?;
                std::thread::sleep(Duration::from_millis(200));
                let psu = bp.power().measure()?;

                // Report what the rail actually did, not what was asked for.
                out.psu(&psu);
                if psu.set_mv.abs_diff(millivolts) > 100 {
                    out.warn(&format!(
                        "requested {millivolts} mV but the device reports {} mV set",
                        psu.set_mv
                    ));
                }
                Ok(())
            }
            PowerCmd::Off => {
                bp.power().disable()?;
                // The rail discharges through a capacitor, so an immediate
                // reading is mid-decay and looks alarming.
                std::thread::sleep(Duration::from_millis(300));
                out.psu(&bp.power().measure()?);
                Ok(())
            }
            PowerCmd::Measure => {
                out.psu(&bp.power().measure()?);
                Ok(())
            }
        }
    }

    pub fn pullups(bp: &mut BusPirate, out: &Output, on: bool) -> Result<(), Error> {
        bp.power().pullups(on)?;
        out.note(if on { "pull-ups on" } else { "pull-ups off" });
        Ok(())
    }

    pub fn pins(bp: &mut BusPirate, out: &Output, cmd: &PinsCmd) -> Result<(), CliError> {
        match *cmd {
            PinsCmd::Read => {
                let snapshot = bp.io().snapshot()?;
                out.pins(&snapshot);
                Ok(())
            }
            PinsCmd::Set { pin, level } => {
                let high = matches!(level, PinLevel::High);
                bp.io().set_pin(pin, high)?;
                out.note(&format!(
                    "IO{pin} driven {}",
                    if high { "high" } else { "low" }
                ));
                Ok(())
            }
            PinsCmd::Watch { seconds } => {
                let deadline = seconds.map(|s| Instant::now() + Duration::from_secs_f64(s));
                let mut previous: Option<u8> = None;
                let started = Instant::now();

                loop {
                    if crate::signal::interrupted() {
                        return Err(CliError::Interrupted);
                    }
                    if deadline.is_some_and(|d| Instant::now() >= d) {
                        return Ok(());
                    }
                    let value = bp.io().read()?;
                    if previous != Some(value) {
                        out.pin_change(started.elapsed(), previous, value);
                        previous = Some(value);
                    }
                }
            }
        }
    }

    pub fn adc(
        bp: &mut BusPirate,
        out: &Output,
        watch: bool,
        interval_ms: u64,
    ) -> Result<(), CliError> {
        loop {
            out.adc(&bp.io().adc_mv()?);
            if !watch {
                return Ok(());
            }
            if !crate::signal::sleep(Duration::from_millis(interval_ms)) {
                return Err(CliError::Interrupted);
            }
        }
    }

    /// Every address answering means the bus is floating, not that 112 devices
    /// are present. SDA with no pull-up reads as an acknowledgement.
    const FLOATING_BUS_THRESHOLD: usize = 16;

    pub fn i2c(bp: &mut BusPirate, out: &Output, speed: u32, cmd: &I2cCmd) -> Result<(), CliError> {
        let config = I2cConfig {
            speed_hz: speed,
            clock_stretch: false,
        };

        match cmd {
            I2cCmd::Scan { power, millivolts } => {
                // Recorded before anything is switched on, so the tidy-up below
                // knows what to go back to no matter where things stop.
                let previous = if *power {
                    Some(bp.power().measure()?)
                } else {
                    None
                };

                // A closure so that no `?` inside can return past the restore.
                // The first version enabled the supply, then the pull-ups, and
                // only then recorded that a restore was needed — so a Ctrl-C
                // landing in between aborted the read with EINTR and left the
                // rail live at 3.3 V. That was found by interrupting a real
                // scan and asking the hardware, not by reading the code.
                let outcome = (|| -> Result<Option<Vec<u8>>, Error> {
                    if *power {
                        bp.power().enable(*millivolts, 300)?;
                        bp.power().pullups(true)?;
                        // Result ignored on purpose: the rail is live, so an
                        // interrupt here must fall through, not return.
                        crate::signal::sleep(Duration::from_millis(200));
                    }
                    if crate::signal::interrupted() {
                        return Ok(None);
                    }
                    bp.i2c(config).and_then(|mut i2c| i2c.scan()).map(Some)
                })();

                // Runs whatever happened above — success, device error, or
                // interrupt — so none of them can leave the supply on.
                if let Some(previous) = previous
                    && !previous.enabled
                {
                    let _ = bp.power().pullups(false);
                    let _ = bp.power().disable();
                    if crate::signal::interrupted() {
                        out.note("interrupted — supply and pull-ups restored");
                    }
                }

                let found = outcome?;
                // Interrupted mid-scan: the addresses may be complete, but the
                // user asked to stop, so report that rather than the results.
                let Some(found) = found.filter(|_| !crate::signal::interrupted()) else {
                    return Err(CliError::Interrupted);
                };
                let powered = bp.status()?;
                out.i2c_scan(
                    &found,
                    found.len() >= FLOATING_BUS_THRESHOLD,
                    powered.psu.enabled,
                    powered.pullup_enabled,
                );
                Ok(())
            }
            I2cCmd::Write { address, bytes } => {
                let address = crate::hex::parse_address(address).map_err(CliError::Usage)?;
                let data = crate::hex::parse_bytes(bytes).map_err(CliError::Usage)?;
                bp.i2c(config)?.write(address, &data)?;
                out.note(&format!("wrote {} bytes to 0x{address:02x}", data.len()));
                Ok(())
            }
            I2cCmd::Read { address, count } => {
                let address = crate::hex::parse_address(address).map_err(CliError::Usage)?;
                let mut buf = vec![0u8; *count];
                bp.i2c(config)?.read(address, &mut buf)?;
                out.bytes(&buf);
                Ok(())
            }
            I2cCmd::Xfer {
                address,
                bytes,
                read,
            } => {
                let address = crate::hex::parse_address(address).map_err(CliError::Usage)?;
                let data = crate::hex::parse_bytes(bytes).map_err(CliError::Usage)?;
                let mut buf = vec![0u8; *read];
                bp.i2c(config)?.write_read(address, &data, &mut buf)?;
                out.bytes(&buf);
                Ok(())
            }
        }
    }

    pub fn spi(
        bp: &mut BusPirate,
        out: &Output,
        speed: u32,
        mode: u8,
        cmd: &SpiCmd,
    ) -> Result<(), CliError> {
        let spi_mode = match mode {
            0 => SpiMode::Mode0,
            1 => SpiMode::Mode1,
            2 => SpiMode::Mode2,
            3 => SpiMode::Mode3,
            other => {
                return Err(CliError::Usage(format!(
                    "SPI mode must be 0-3, got {other}"
                )));
            }
        };
        let config = SpiConfig {
            speed_hz: speed,
            mode: spi_mode,
            ..Default::default()
        };

        match cmd {
            SpiCmd::Write { bytes } => {
                let data = crate::hex::parse_bytes(bytes).map_err(CliError::Usage)?;
                bp.spi(config)?.write(&data)?;
                out.note(&format!("wrote {} bytes", data.len()));
                Ok(())
            }
            SpiCmd::Read { count } => {
                let mut buf = vec![0u8; *count];
                bp.spi(config)?.read(&mut buf)?;
                out.bytes(&buf);
                Ok(())
            }
            SpiCmd::Xfer { bytes, read } => {
                let data = crate::hex::parse_bytes(bytes).map_err(CliError::Usage)?;
                let mut buf = vec![0u8; *read];
                bp.spi(config)?.write_read(&data, &mut buf)?;
                out.bytes(&buf);
                Ok(())
            }
        }
    }

    pub fn uart(
        bp: &mut BusPirate,
        out: &Output,
        baud: u32,
        cmd: &UartCmd,
    ) -> Result<(), CliError> {
        let config = UartConfig {
            baud,
            ..Default::default()
        };

        match cmd {
            UartCmd::Write { data, hex } => {
                let bytes = if *hex {
                    crate::hex::parse_bytes(data).map_err(CliError::Usage)?
                } else {
                    unescape(&data.join(" ")).into_bytes()
                };
                bp.uart(config)?.write(&bytes)?;
                out.note(&format!("transmitted {} bytes", bytes.len()));
                Ok(())
            }
            UartCmd::Read { count } => {
                // The firmware allows a full second per byte, so the global
                // 1 s default would desync the stream on any read past the
                // first byte rather than simply failing. Raise it to match,
                // plus a margin for the round trip.
                let needed = Duration::from_millis(1000 * *count as u64 + 500);
                if needed > bp.timeout() {
                    bp.set_timeout(needed)?;
                }
                let mut buf = vec![0u8; *count];
                match bp.uart(config)?.read(&mut buf) {
                    Ok(()) => {
                        out.bytes(&buf);
                        Ok(())
                    }
                    // In UART mode this generic string has exactly one cause:
                    // `bpio_hwuart_transaction` is the only handler that can
                    // fail, and its only failure is the 1 s per-byte RX
                    // timeout. Say so, rather than passing on a message that
                    // sounds like a framing fault.
                    Err(Error::Device(message)) if message == "Protocol request failed" => {
                        Err(CliError::Device(Error::Device(format!(
                            "no data on RX: the device gave up waiting after {count} \
                             byte(s). Check the baud rate and that something is \
                             transmitting into IO5."
                        ))))
                    }
                    Err(e) => Err(e.into()),
                }
            }
            UartCmd::Monitor { hex, seconds, poll } => {
                let deadline = seconds.map(|s| Instant::now() + Duration::from_secs_f64(s));
                let window = Duration::from_millis(*poll);
                let mut uart = bp.uart(config)?;

                // Purely passive: this sends nothing after entering the mode.
                // An earlier version polled with one-byte reads, which does not
                // work — the firmware blocks a full second per byte, so the
                // requests piled up and it answered "Protocol request failed" —
                // and, worse, it emits unsolicited data only while no request
                // is outstanding, so polling suppressed exactly what it was
                // trying to collect.
                loop {
                    if crate::signal::interrupted() {
                        return Err(CliError::Interrupted);
                    }
                    if deadline.is_some_and(|d| Instant::now() >= d) {
                        return Ok(());
                    }
                    for frame in uart.monitor(window)? {
                        out.received(&frame, *hex);
                    }
                }
            }
        }
    }

    pub fn onewire(bp: &mut BusPirate, out: &Output, cmd: &OneWireCmd) -> Result<(), CliError> {
        match cmd {
            OneWireCmd::Reset => {
                bp.onewire()?.reset()?;
                out.note(
                    "reset sent. Note this does not prove a device is present — \
                     the firmware succeeds on a bare bus. Use read-rom.",
                );
                Ok(())
            }
            OneWireCmd::ReadRom => {
                let rom = bp.onewire()?.read_rom()?;
                out.rom(&rom);
                Ok(())
            }
            OneWireCmd::SkipRom => {
                bp.onewire()?.skip_rom()?;
                out.note("skip-rom sent");
                Ok(())
            }
            OneWireCmd::Xfer { bytes, read } => {
                let data = crate::hex::parse_bytes(bytes).map_err(CliError::Usage)?;
                let mut buf = vec![0u8; *read];
                bp.onewire()?.transfer(&data, &mut buf)?;
                out.bytes(&buf);
                Ok(())
            }
        }
    }

    pub fn led(
        bp: &mut BusPirate,
        out: &Output,
        kind: LedKind,
        colours: &[String],
        brightness: u8,
    ) -> Result<(), CliError> {
        let led_type = match kind {
            LedKind::Ws2812 => LedType::Ws2812,
            LedKind::Apa102 => LedType::Apa102,
            LedKind::Onboard => LedType::Onboard,
        };
        if colours.is_empty() {
            return Err(CliError::Usage(
                "give at least one RRGGBB colour, e.g. `buspirate led onboard ff00ff`".to_string(),
            ));
        }

        let pixels: Result<Vec<Rgb>, String> = colours
            .iter()
            .map(|c| crate::hex::parse_rgb(c).map(|(r, g, b)| Rgb::new(r, g, b)))
            .collect();
        let pixels = pixels.map_err(CliError::Usage)?;

        bp.led(led_type)?.set_with_brightness(&pixels, brightness)?;
        out.note(&format!("set {} pixel(s)", pixels.len()));
        Ok(())
    }

    pub fn completions(shell: clap_complete::Shell) {
        let mut command = <super::Cli as clap::CommandFactory>::command();
        clap_complete::generate(shell, &mut command, "buspirate", &mut std::io::stdout());
    }

    pub fn man() -> Result<(), CliError> {
        let command = <super::Cli as clap::CommandFactory>::command();
        clap_mangen::Man::new(command)
            .render(&mut std::io::stdout())
            .map_err(|e| CliError::Usage(format!("could not render the man page: {e}")))
    }

    /// Turn the escapes people type into bytes. Without this, `uart write
    /// "hello\r\n"` would transmit a literal backslash and an r.
    fn unescape(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('0') => out.push('\0'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        }
        out
    }
}
