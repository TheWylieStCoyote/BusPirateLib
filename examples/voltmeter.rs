//! An eight-channel voltmeter.
//!
//! Every IO pin has its own analog input, so one round trip yields eight
//! simultaneous readings. Measured against the programmable supply on a Bus
//! Pirate 6, a driven pin reads within ~6 mV of the supply's own measurement;
//! a grounded pin reads a floor of about 25 mV rather than zero.
//!
//! Usage:
//!   cargo run --example voltmeter                  # continuous, Ctrl-C to stop
//!   cargo run --example voltmeter -- --once
//!   cargo run --example voltmeter -- /dev/ttyACM2

use std::{thread::sleep, time::Duration};

use buspiratelib::BusPirate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let once = args.iter().any(|a| a == "--once");
    let port = args
        .iter()
        .find(|a| a.starts_with('/'))
        .cloned()
        .map(Ok)
        .unwrap_or_else(BusPirate::find)?;

    let mut bp = BusPirate::open_checked(&port)?;

    let status = bp.status()?;
    println!("mode: {:?}", status.mode_current);
    println!("labels: {:?}\n", status.mode_pin_labels);

    println!("   IO0     IO1     IO2     IO3     IO4     IO5     IO6     IO7      PSU");
    loop {
        let mv = bp.io().adc_mv()?;
        let psu = bp.power().measure()?;

        // Always show the reading. A floating pin sits around 0.06-0.08 V and
        // a driven-low one around 0.025 V; hiding either behind a placeholder
        // would obscure a real and sometimes useful distinction.
        let cells: Vec<String> = mv
            .iter()
            .map(|&v| format!("{:>6.3}", v as f32 / 1000.0))
            .collect();

        println!(
            "{}   {}",
            cells.join(" "),
            if psu.enabled {
                format!("{:>6.3} V", psu.measured_mv as f32 / 1000.0)
            } else {
                "   off".to_string()
            }
        );

        if once {
            return Ok(());
        }
        sleep(Duration::from_millis(500));
    }
}
