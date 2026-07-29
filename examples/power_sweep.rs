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

    let voltages = vec![0, 1500, 3300, 5000];
    let currents = vec![0, 10, 100, 200, 300, 500];

    for v in &voltages {
        for c in &currents {
            bp.power().enable(*v, *c)?;
            std::thread::sleep(std::time::Duration::from_millis(50));
            println!("Power On, psu: {:?}", bp.power().measure()?);
            std::thread::sleep(std::time::Duration::from_millis(950));

            bp.power().disable()?;
            std::thread::sleep(std::time::Duration::from_millis(50));
            println!("Power Off, psu: {:?}", bp.power().measure()?);
            std::thread::sleep(std::time::Duration::from_millis(950));
        }
    }
    Ok(())
}
