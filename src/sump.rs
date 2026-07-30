//! SUMP / OLS logic analyzer client.
//!
//! # This is not BPIO2
//!
//! SUMP is a **separate binmode** occupying the same second CDC port that BPIO2
//! uses. Selecting it turns BPIO2 off, so nothing else in this crate works while
//! the device is in SUMP mode — [`crate::BusPirate`] will simply time out. The
//! device must be switched over from the terminal (`binmode`, then the SUMP
//! entry) before any of this responds.
//!
//! SUMP also shares its capture buffer with the follow-along analyzer (FALA),
//! so those two are mutually exclusive too.
//!
//! # Capability
//!
//! 8 channels, 131072 samples. The maximum rate is sysclk / 2 and varies by
//! board: the published figure is 62.5 MSPS, but a Bus Pirate 6 (RP2350)
//! reports **75 MHz**. Read [`Metadata::max_sample_rate_hz`] rather than
//! assuming either.
//!
//! # Sample rate arithmetic
//!
//! The divider follows the original OLS convention and is computed against a
//! nominal **100 MHz** clock — `rate = 100_000_000 / (divider + 1)` —
//! regardless of what the device reports as its ceiling. Getting this wrong is
//! the easy mistake: using the advertised 62.5 MHz here yields rates that are
//! silently off by 1.6x. Rates are quantised, so
//! [`CaptureConfig::actual_rate_hz`] reports what you will really get.
//!
//! Verified against a Bus Pirate 6 with a 10 kHz square wave on IO0: captures
//! at 500 kHz, 1 MHz and 4 MHz produced 163, 82 and 21 transitions against
//! 163.84, 81.92 and 20.48 expected.

use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

use serialport::SerialPort;

use crate::error::{Error, Result};

// Short commands (1 byte).
const CMD_RESET: u8 = 0x00;
const CMD_ARM: u8 = 0x01;
const CMD_ID: u8 = 0x02;
const CMD_META: u8 = 0x04;
const CMD_FINISH: u8 = 0x05;

// Long commands (opcode + 4 little-endian bytes).
const CMD_SET_SAMPLE_RATE: u8 = 0x80;
const CMD_SET_COUNTS: u8 = 0x81;
const CMD_SET_FLAGS: u8 = 0x82;
const CMD_SET_BTRG0_MASK: u8 = 0xC0;
const CMD_SET_BTRG0_VALUE: u8 = 0xC1;
const CMD_SET_BTRG0_CONFIG: u8 = 0xC2;

// Metadata tags.
const META_END: u8 = 0x00;
const META_NAME: u8 = 0x01;
const META_FPGA_VERSION: u8 = 0x02;
const META_CPU_VERSION: u8 = 0x03;
const META_SAMPLE_RAM: u8 = 0x21;
const META_SAMPLE_RATE: u8 = 0x23;
const META_PROBES_B: u8 = 0x40;
const META_PROTOCOL_B: u8 = 0x41;

/// The clock the divider is computed against — an OLS convention, not the
/// device's real sampling clock.
pub const DIVIDER_CLOCK_HZ: u32 = 100_000_000;

/// Sample memory depth on a Bus Pirate 5/6.
pub const SAMPLE_MEMORY: u32 = 131_072;

/// Channel count.
pub const CHANNELS: u8 = 8;

// Channel-group disable bits in the flags word.
const FLAG_GR1_DISABLE: u32 = 0x0008;
const FLAG_GR2_DISABLE: u32 = 0x0010;
const FLAG_GR3_DISABLE: u32 = 0x0020;

/// Flags selecting a plain 8-bit capture.
///
/// This is not optional and not obvious. The firmware derives the sample width
/// by starting at 2 bytes and decrementing per disabled group, but it *forces
/// width to 0* unless groups 2 and 3 are both explicitly disabled — and width 0
/// means "invalid config", which makes the device return no data at all. So an
/// 8-bit capture must disable groups 1, 2 and 3 while leaving group 0 enabled.
/// Sending `flags = 0` looks harmless and simply hangs.
const FLAGS_8BIT: u32 = FLAG_GR1_DISABLE | FLAG_GR2_DISABLE | FLAG_GR3_DISABLE;

const NOMINAL_BAUD: u32 = 115_200;

/// Device identity and capabilities, from the metadata command.
#[derive(Debug, Clone, Default)]
pub struct Metadata {
    pub name: Option<String>,
    pub fpga_version: Option<String>,
    /// Note the firmware formats this as "RP2040 <n>Mhz" even on a Bus Pirate 6,
    /// which is an RP2350. The megahertz figure is still correct.
    pub cpu_version: Option<String>,
    /// Maximum sample rate the device reports (sysclk / 2).
    pub max_sample_rate_hz: Option<u32>,
    pub sample_memory: Option<u32>,
    pub probes: Option<u8>,
    pub protocol_version: Option<u8>,
}

/// A basic single-stage trigger: capture starts when `value` matches on the
/// pins selected by `mask`.
#[derive(Debug, Clone, Copy)]
pub struct Trigger {
    /// Bit per channel: 1 = this channel participates.
    pub mask: u8,
    /// Bit per channel: the level to match on masked channels.
    pub value: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct CaptureConfig {
    /// Desired sample rate. Quantised — see [`CaptureConfig::actual_rate_hz`].
    pub sample_rate_hz: u32,
    /// Total samples to return. Rounded up to a multiple of 4 by the protocol.
    pub sample_count: u32,
    /// How many of those come from *after* the trigger fires. With no trigger
    /// this should equal `sample_count`.
    pub post_trigger: u32,
    /// `None` captures immediately on arm.
    pub trigger: Option<Trigger>,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            sample_rate_hz: 1_000_000,
            sample_count: 4096,
            post_trigger: 4096,
            trigger: None,
        }
    }
}

impl CaptureConfig {
    /// The divider the device will be given.
    pub fn divider(&self) -> u32 {
        let rate = self.sample_rate_hz.max(1);
        (DIVIDER_CLOCK_HZ / rate).saturating_sub(1)
    }

    /// The rate actually achieved after quantisation.
    pub fn actual_rate_hz(&self) -> u32 {
        DIVIDER_CLOCK_HZ / (self.divider() + 1)
    }

    fn validate(&self) -> Result<()> {
        if self.sample_count == 0 {
            return Err(Error::Device("sample_count must be non-zero".into()));
        }
        if self.sample_count > SAMPLE_MEMORY {
            return Err(Error::Device(format!(
                "sample_count {} exceeds the {SAMPLE_MEMORY}-sample buffer",
                self.sample_count
            )));
        }
        if self.post_trigger > self.sample_count {
            return Err(Error::Device(format!(
                "post_trigger {} exceeds sample_count {}",
                self.post_trigger, self.sample_count
            )));
        }
        Ok(())
    }
}

/// One capture. `samples` holds one byte per sample, one bit per channel.
#[derive(Debug, Clone)]
pub struct Capture {
    pub samples: Vec<u8>,
    /// The rate actually used, after divider quantisation.
    pub sample_rate_hz: u32,
}

impl Capture {
    /// Duration the capture spans.
    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(self.sample_rate_hz))
    }

    /// Extract one channel as a bit sequence.
    pub fn channel(&self, channel: u8) -> Vec<bool> {
        let bit = 1u8 << channel;
        self.samples.iter().map(|s| s & bit != 0).collect()
    }

    /// Indices where `channel` changes level — a cheap way to see whether a
    /// capture contains any activity at all.
    pub fn transitions(&self, channel: u8) -> Vec<usize> {
        let levels = self.channel(channel);
        levels
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[0] != w[1])
            .map(|(i, _)| i + 1)
            .collect()
    }
}

/// A connection to the Bus Pirate's SUMP interface.
pub struct Sump {
    port: Box<dyn SerialPort>,
}

impl Sump {
    /// Open the binmode serial port with the device already in SUMP binmode.
    pub fn open(path: &str, timeout: Duration) -> Result<Self> {
        let port = serialport::new(path, NOMINAL_BAUD).timeout(timeout).open()?;
        Ok(Self { port })
    }

    pub fn set_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.port.set_timeout(timeout)?;
        Ok(())
    }

    /// Reset the analyzer. Sent five times, as the protocol requires when the
    /// receiver's state is unknown (it may be mid-way through a 5-byte command).
    pub fn reset(&mut self) -> Result<()> {
        for _ in 0..5 {
            self.short(CMD_RESET)?;
        }
        // Drop anything the device was still streaming.
        self.port.clear(serialport::ClearBuffer::Input)?;
        Ok(())
    }

    /// Device identification. A Bus Pirate answers `"1ALS"`.
    pub fn id(&mut self) -> Result<String> {
        self.short(CMD_ID)?;
        let mut buf = [0u8; 4];
        self.read_exact(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    // Note: the SUMP spec also defines QUERY_INPUT (0x06) and QUERY_STATE
    // (0x07), but the Bus Pirate firmware accepts both and returns nothing —
    // QUERY_INPUT is an explicit no-op case and QUERY_STATE falls through to
    // `default`. They are deliberately not exposed here; calling them could
    // only ever time out. Use a zero-length capture to sample the pins.

    /// Read device metadata.
    pub fn metadata(&mut self) -> Result<Metadata> {
        self.short(CMD_META)?;

        let mut meta = Metadata::default();
        loop {
            let tag = self.read_u8()?;
            if tag == META_END {
                break;
            }
            match tag {
                // 0x01-0x1f: null-terminated string.
                0x01..=0x1F => {
                    let s = self.read_cstring()?;
                    match tag {
                        META_NAME => meta.name = Some(s),
                        META_FPGA_VERSION => meta.fpga_version = Some(s),
                        META_CPU_VERSION => meta.cpu_version = Some(s),
                        _ => {}
                    }
                }
                // 0x20-0x3f: 4-byte value. Big-endian here, unlike commands.
                0x20..=0x3F => {
                    let mut b = [0u8; 4];
                    self.read_exact(&mut b)?;
                    let v = u32::from_be_bytes(b);
                    match tag {
                        META_SAMPLE_RATE => meta.max_sample_rate_hz = Some(v),
                        META_SAMPLE_RAM => meta.sample_memory = Some(v),
                        _ => {}
                    }
                }
                // 0x40-0x5f: single byte.
                0x40..=0x5F => {
                    let v = self.read_u8()?;
                    match tag {
                        META_PROBES_B => meta.probes = Some(v),
                        META_PROTOCOL_B => meta.protocol_version = Some(v),
                        _ => {}
                    }
                }
                other => {
                    return Err(Error::Device(format!(
                        "unknown SUMP metadata tag 0x{other:02x}"
                    )));
                }
            }
        }
        Ok(meta)
    }

    /// Configure, arm, and read back one capture.
    ///
    /// Blocks until the requested samples arrive. With a trigger configured
    /// that can be indefinite if the trigger never fires, so set a timeout via
    /// [`Sump::set_timeout`] that suits the signal you are waiting for.
    pub fn capture(&mut self, config: CaptureConfig) -> Result<Capture> {
        config.validate()?;
        self.reset()?;

        self.long(CMD_SET_SAMPLE_RATE, config.divider())?;

        // read_count = ((val & 0xffff) + 1) * 4, delay_count = ((val >> 16) + 1) * 4
        let read_groups = config.sample_count.div_ceil(4).max(1);
        let delay_groups = config.post_trigger.div_ceil(4).max(1);
        let counts = ((delay_groups - 1) << 16) | (read_groups - 1);
        self.long(CMD_SET_COUNTS, counts)?;

        // No demux, no RLE, no filtering: plain 8-bit capture. See FLAGS_8BIT
        // — a zero here yields width 0 and the device returns nothing.
        self.long(CMD_SET_FLAGS, FLAGS_8BIT)?;

        match config.trigger {
            Some(t) => {
                self.long(CMD_SET_BTRG0_MASK, u32::from(t.mask))?;
                self.long(CMD_SET_BTRG0_VALUE, u32::from(t.value))?;
                // Bit 3 of the config's high byte is the "start capture" flag.
                self.long(CMD_SET_BTRG0_CONFIG, 0x0800_0000)?;
            }
            None => {
                self.long(CMD_SET_BTRG0_MASK, 0)?;
                self.long(CMD_SET_BTRG0_VALUE, 0)?;
                self.long(CMD_SET_BTRG0_CONFIG, 0)?;
            }
        }

        self.short(CMD_ARM)?;

        // The device returns read_groups * 4 samples regardless of rounding.
        let expected = (read_groups * 4) as usize;
        let mut samples = vec![0u8; expected];
        self.read_exact(&mut samples)?;

        Ok(Capture {
            samples,
            sample_rate_hz: config.actual_rate_hz(),
        })
    }

    /// Abort a capture that is waiting on a trigger that may never fire.
    pub fn finish(&mut self) -> Result<()> {
        self.short(CMD_FINISH)
    }

    // --- wire helpers --------------------------------------------------

    fn short(&mut self, cmd: u8) -> Result<()> {
        self.port.write_all(&[cmd])?;
        Ok(())
    }

    /// Long commands are the opcode followed by a little-endian u32.
    fn long(&mut self, cmd: u8, value: u32) -> Result<()> {
        let mut frame = [0u8; 5];
        frame[0] = cmd;
        frame[1..].copy_from_slice(&value.to_le_bytes());
        self.port.write_all(&frame)?;
        Ok(())
    }

    fn read_u8(&mut self) -> Result<u8> {
        let mut b = [0u8; 1];
        self.read_exact(&mut b)?;
        Ok(b[0])
    }

    fn read_cstring(&mut self) -> Result<String> {
        let mut out = Vec::new();
        loop {
            let b = self.read_u8()?;
            if b == 0 {
                return Ok(String::from_utf8_lossy(&out).into_owned());
            }
            out.push(b);
        }
    }

    /// Fill `buf` completely, mapping a stalled read to [`Error::Timeout`].
    ///
    /// `Read::read_exact` would report `UnexpectedEof` here, which loses the
    /// distinction between "device said nothing" and a genuine IO failure.
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<()> {
        let mut filled = 0;
        let deadline = Instant::now() + self.port.timeout() + Duration::from_secs(1);
        while filled < buf.len() {
            if Instant::now() > deadline {
                return Err(Error::Timeout);
            }
            match self.port.read(&mut buf[filled..]) {
                Ok(0) => return Err(Error::Timeout),
                Ok(n) => filled += n,
                Err(e) if e.kind() == ErrorKind::TimedOut => return Err(Error::Timeout),
                Err(e) => return Err(Error::Io(e)),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divider_follows_the_ols_100mhz_convention() {
        // Not the 62.5 MHz the metadata advertises - this trips people up.
        let c = CaptureConfig {
            sample_rate_hz: 1_000_000,
            ..Default::default()
        };
        assert_eq!(c.divider(), 99);
        assert_eq!(c.actual_rate_hz(), 1_000_000);

        let c = CaptureConfig {
            sample_rate_hz: 100_000_000,
            ..Default::default()
        };
        assert_eq!(c.divider(), 0);
        assert_eq!(c.actual_rate_hz(), 100_000_000);
    }

    #[test]
    fn rates_quantise_and_are_reported_honestly() {
        // 3 MHz is not an exact divisor of 100 MHz.
        let c = CaptureConfig {
            sample_rate_hz: 3_000_000,
            ..Default::default()
        };
        assert_eq!(c.divider(), 32);
        assert_eq!(c.actual_rate_hz(), 100_000_000 / 33);
        assert_ne!(c.actual_rate_hz(), 3_000_000);
    }

    #[test]
    fn oversized_capture_is_rejected() {
        let c = CaptureConfig {
            sample_count: SAMPLE_MEMORY + 1,
            ..Default::default()
        };
        assert!(c.validate().is_err());

        let c = CaptureConfig {
            sample_count: SAMPLE_MEMORY,
            post_trigger: SAMPLE_MEMORY,
            ..Default::default()
        };
        assert!(c.validate().is_ok());
    }

    #[test]
    fn post_trigger_cannot_exceed_total() {
        let c = CaptureConfig {
            sample_count: 100,
            post_trigger: 200,
            ..Default::default()
        };
        assert!(c.validate().is_err());
    }

    #[test]
    fn channel_extraction_and_transitions() {
        let cap = Capture {
            samples: vec![0b0000_0001, 0b0000_0001, 0b0000_0000, 0b0000_0001],
            sample_rate_hz: 1_000,
        };
        assert_eq!(cap.channel(0), vec![true, true, false, true]);
        assert_eq!(cap.channel(1), vec![false; 4]);
        assert_eq!(cap.transitions(0), vec![2, 3]);
        assert!(cap.transitions(1).is_empty());
        assert_eq!(cap.duration(), Duration::from_millis(4));
    }
}
