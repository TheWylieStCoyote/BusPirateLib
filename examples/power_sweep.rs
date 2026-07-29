//! Power Sweep of the Bus Pirate
//!
//! THis sweeps a power supply of the Bus Pirate 5 or 6 across a range of
//! voltages and currents.
//!
//! Usage: `cargo run --example power_sweep -- /dev/ttyACM2`

use buspiratelib::BusPirate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/ttyACM2".to_string());
    let mut bp = BusPirate::open(&path)?;

    let voltages = vec![1500, 3300, 5000];
    let currents = vec![10, 100, 200, 300, 500];

    let sweep = (|| -> Result<(), Box<dyn std::error::Error>> {
        for v in &voltages {
            for c in &currents {
                bp.power().enable(*v, *c)?;
                std::thread::sleep(std::time::Duration::from_millis(50));
                let measured = bp.power().measure()?;
                let volts = measured.measured_mv;
                let current = measured.measured_ma;
                println!("Power On,  Voltage: {volts:>4} mV, Current: {current:>3} mA");
                std::thread::sleep(std::time::Duration::from_millis(950));

                bp.power().disable()?;
                std::thread::sleep(std::time::Duration::from_millis(50));
                let measured = bp.power().measure()?;
                let volts = measured.measured_mv;
                let current = measured.measured_ma;
                println!("Power Off, Voltage: {volts:>4} mV, Current: {current:>3} mA");
                std::thread::sleep(std::time::Duration::from_millis(950));
            }
        }
        Ok(())
    })();

    // Drop the supply even if the sweep bailed out partway through, so a
    // mid-loop failure can never leave the rail energized at up to 5 V.
    // Report the sweep's own error first, since it is the more informative one.
    let shutdown = bp.power().disable();
    sweep?;
    shutdown?;
    Ok(())
}
