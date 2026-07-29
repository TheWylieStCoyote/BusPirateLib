//! Power the bus, enable pull-ups, and scan for I2C devices.
//!
//! The supply and pull-ups are required: on an unpowered bus SDA floats and
//! every address falsely reports an ACK.
//!
//! Usage: `cargo run --example i2c_scan -- /dev/ttyACM2`

use buspiratelib::{BusPirate, i2c::I2cConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/ttyACM2".to_string());

    let mut bp = BusPirate::open(&path)?;

    bp.power().enable(3300, 300)?;
    bp.power().pullups(true)?;
    std::thread::sleep(std::time::Duration::from_millis(200));
    println!("psu: {:?}", bp.power().measure()?);

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut i2c = bp.i2c(I2cConfig::default())?;
        let found = i2c.scan()?;
        if found.is_empty() {
            println!("no devices responded");
        } else {
            for addr in found {
                println!("device at 0x{addr:02x}");
            }
        }
        Ok(())
    })();

    // Drop the supply even if the scan failed partway through.
    bp.power().pullups(false)?;
    bp.power().disable()?;
    result
}
