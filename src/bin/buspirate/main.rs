//! `buspirate` — command-line access to a Bus Pirate 5/6.
//!
//! See `docs/CLI.md` for the design. The guiding idea is that the traps this
//! hardware sets should be caught here, so a user gets a warning rather than a
//! plausible wrong answer.

use std::process::ExitCode;

use buspiratelib::{BusPirate, Error};
use clap::{Parser, Subcommand};

mod output;
use output::Output;

/// Exit codes. Scripts polling for hardware care about the difference between
/// "no device" and "the device said no".
mod exit {
    pub const OK: u8 = 0;
    pub const DEVICE_ERROR: u8 = 1;
    pub const USAGE: u8 = 2;
    pub const NO_DEVICE: u8 = 3;
}

/// Separates "you asked for something invalid" from "the device said no", so
/// the two get different exit codes without inspecting message text.
enum CliError {
    Device(Error),
    Usage(String),
}

impl From<Error> for CliError {
    fn from(e: Error) -> Self {
        CliError::Device(e)
    }
}

impl CliError {
    fn code(&self) -> u8 {
        match self {
            CliError::Usage(_) => exit::USAGE,
            // Nothing to talk to is an environment problem, and scripts that
            // poll for hardware need to tell it apart from a device refusal.
            CliError::Device(Error::Serial(_) | Error::NotBpio2 { .. } | Error::NoDevice(_)) => {
                exit::NO_DEVICE
            }
            CliError::Device(_) => exit::DEVICE_ERROR,
        }
    }

    fn message(&self) -> String {
        match self {
            CliError::Usage(m) => m.clone(),
            CliError::Device(e) => e.to_string(),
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    init_logging(cli.verbose);
    let out = Output::new(cli.json);

    match run(&cli, &out) {
        Ok(()) => ExitCode::from(exit::OK),
        Err(e) => {
            out.error(&e.message());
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

    use super::{CliError, Output, PinLevel, PinsCmd, PowerCmd};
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
    ) -> Result<(), Error> {
        loop {
            out.adc(&bp.io().adc_mv()?);
            if !watch {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(interval_ms));
        }
    }
}
