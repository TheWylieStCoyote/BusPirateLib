//! Watching pins over BPIO2 — what "logic analysis" is actually possible
//! without leaving BPIO2.
//!
//! # This is polling, not capture
//!
//! BPIO2 has no logic analyzer. Its schema contains no capture buffer, no
//! trigger and no sample memory; the only pin observation available is the
//! `io_value` byte and the `adc_mv` array inside a status response. Each of
//! those costs one full USB round trip, so sampling is host-paced at a few
//! hundred hertz rather than device-paced at megahertz.
//!
//! That makes this useful for slow, human-scale signals — a button, a relay, a
//! slow blink, a supply rail settling — and useless for bus traffic. For real
//! timed capture the device has to leave BPIO2 for the SUMP binmode, which is a
//! different protocol and cannot be active at the same time.
//!
//! This example measures the achievable rate on your machine rather than
//! asserting one, then watches the pins for a while and reports what it saw.
//!
//! Usage: `cargo run --example logic_poll -- /dev/ttyACM2 [seconds]`

use std::time::{Duration, Instant};

use buspiratelib::BusPirate;

/// Samples used to measure the achievable polling rate.
const CALIBRATION_SAMPLES: u32 = 50;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "/dev/ttyACM2".to_string());
    let seconds: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(2.0);

    let mut bp = BusPirate::open(&path)?;
    println!("mode: {:?}\n", bp.status()?.mode_current);

    // --- how fast can we actually poll? --------------------------------
    let start = Instant::now();
    for _ in 0..CALIBRATION_SAMPLES {
        bp.io().read()?;
    }
    let per_sample = start.elapsed() / CALIBRATION_SAMPLES;
    let rate = 1.0 / per_sample.as_secs_f64();
    println!(
        "poll rate:      {rate:.0} Hz ({:.2} ms per sample)",
        per_sample.as_secs_f64() * 1000.0
    );
    println!(
        "usable signals: below ~{:.0} Hz (Nyquist), and only reliably well below that",
        rate / 2.0
    );
    println!(
        "for reference:  a 100 kHz I2C clock is ~{:.0}x too fast to see here\n",
        100_000.0 / (rate / 2.0)
    );

    // --- watch the pins ------------------------------------------------
    println!("watching pins for {seconds:.1} s...");
    let deadline = Instant::now() + Duration::from_secs_f64(seconds);
    let mut samples: Vec<(Duration, u8)> = Vec::new();
    let began = Instant::now();
    while Instant::now() < deadline {
        samples.push((began.elapsed(), bp.io().read()?));
    }

    let elapsed = began.elapsed().as_secs_f64();
    println!("took {} samples in {elapsed:.2} s\n", samples.len());

    println!("ch  edges  est. freq  levels seen");
    for ch in 0..8u8 {
        let bit = 1u8 << ch;
        let levels: Vec<bool> = samples.iter().map(|(_, v)| v & bit != 0).collect();
        let edges = levels.windows(2).filter(|w| w[0] != w[1]).count();

        // Two edges per cycle for a square wave.
        let freq = edges as f64 / 2.0 / elapsed;
        let seen = match (levels.iter().any(|&l| l), levels.iter().any(|&l| !l)) {
            (true, true) => "both",
            (true, false) => "high only",
            (false, true) => "low only",
            (false, false) => "-",
        };
        let est = if edges > 0 {
            format!("{freq:>7.1} Hz")
        } else {
            "          -".to_string()
        };
        println!("{ch}  {edges:>5}  {est}  {seen}");
    }

    // A signal near or above the sample rate aliases into nonsense rather than
    // simply disappearing, so flag it rather than reporting a bogus frequency.
    let busiest = (0..8u8)
        .map(|ch| {
            let bit = 1u8 << ch;
            let levels: Vec<bool> = samples.iter().map(|(_, v)| v & bit != 0).collect();
            levels.windows(2).filter(|w| w[0] != w[1]).count()
        })
        .max()
        .unwrap_or(0);
    if busiest as f64 / elapsed > rate / 4.0 {
        println!(
            "\nWARNING: edge rate is within 4x of the poll rate. Whatever is on \
             that pin is probably faster than this can measure, and the frequency \
             above is aliased. Use the SUMP binmode for anything this fast."
        );
    }

    println!("\nadc_mv: {:?}", bp.io().adc_mv()?);
    Ok(())
}
