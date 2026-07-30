//! Capture with the SUMP logic analyzer.
//!
//! # The device must be in SUMP binmode, not BPIO2
//!
//! SUMP replaces BPIO2 on the same second CDC port, so the rest of this crate
//! stops responding while SUMP is selected. Switch over from the terminal port:
//!
//! ```text
//! screen /dev/ttyACM1 115200
//! m 1              # HiZ, so no bus mode is holding the pins
//! binmode          # choose "SUMP logic analyzer"
//! ```
//!
//! Switch back to "BPIO2 flatbuffer interface" the same way afterwards.
//!
//! Usage: `cargo run --example logic_capture -- /dev/ttyACM2 [rate_hz] [samples]`

use std::time::Duration;

use buspiratelib::sump::{CaptureConfig, Sump};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "/dev/ttyACM2".to_string());
    let rate: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(1_000_000);
    let count: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(4096);

    let mut sump = Sump::open(&path, Duration::from_secs(2))?;
    sump.reset()?;

    let id = sump.id()?;
    println!("id: {id:?}");
    if id != "1ALS" {
        eprintln!(
            "warning: expected \"1ALS\". If this is empty or garbage the device \
             is probably still in BPIO2 binmode rather than SUMP."
        );
    }

    let meta = sump.metadata()?;
    println!("name:        {:?}", meta.name.as_deref().unwrap_or("?"));
    println!("fpga:        {:?}", meta.fpga_version.as_deref().unwrap_or("?"));
    println!("cpu:         {:?}", meta.cpu_version.as_deref().unwrap_or("?"));
    println!("max rate:    {:?} Hz", meta.max_sample_rate_hz);
    println!("sample ram:  {:?}", meta.sample_memory);
    println!("probes:      {:?}", meta.probes);
    println!("protocol:    {:?}", meta.protocol_version);


    let config = CaptureConfig {
        sample_rate_hz: rate,
        sample_count: count,
        post_trigger: count, // no trigger: everything is "post"
        trigger: None,
    };
    println!(
        "\ncapturing {} samples at {} Hz (requested {rate} Hz, divider {})",
        config.sample_count,
        config.actual_rate_hz(),
        config.divider()
    );

    let capture = sump.capture(config)?;
    println!(
        "got {} samples spanning {:.3} ms",
        capture.samples.len(),
        capture.duration().as_secs_f64() * 1000.0
    );

    // Per-channel summary: a channel with no transitions was idle.
    println!("\nch  transitions  first 16 samples");
    for ch in 0..8u8 {
        let bits = capture.channel(ch);
        let edges = capture.transitions(ch).len();
        let preview: String = bits
            .iter()
            .take(16)
            .map(|&b| if b { '1' } else { '0' })
            .collect();
        println!("{ch}   {edges:>11}  {preview}");
    }

    let idle = (0..8u8).all(|ch| capture.transitions(ch).is_empty());
    if idle {
        println!(
            "\nAll channels idle - nothing is driving the probes. Connect a \
             signal to see transitions."
        );
    }
    Ok(())
}
