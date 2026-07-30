//! Sharing one I2C bus between several drivers, via `embedded-hal-bus`.
//!
//! `I2c` implements `embedded_hal::i2c::I2c`, so it composes with the standard
//! sharing wrappers. Each driver gets its own handle and the wrapper serialises
//! access — no driver needs to know the bus is shared.
//!
//! Usage: `cargo run --example shared_bus -- /dev/ttyACM2`

use embedded_hal_bus::i2c::RefCellDevice;
use std::cell::RefCell;

use buspiratelib::{BusPirate, i2c::I2cConfig};

/// Stand-in for a real driver crate: generic over the trait, not our types.
fn probe<I: embedded_hal::i2c::I2c>(bus: &mut I, address: u8, name: &str) {
    let mut buf = [0u8; 1];
    match bus.read(address, &mut buf) {
        Ok(()) => println!("  {name} at 0x{address:02x}: {buf:02x?}"),
        Err(_) => println!("  {name} at 0x{address:02x}: no response"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::init();

    let port = std::env::args()
        .nth(1)
        .map(Ok)
        .unwrap_or_else(BusPirate::find)?;
    let mut bp = BusPirate::open_checked(&port)?;

    bp.power().enable(3300, 300)?;
    bp.power().pullups(true)?;

    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let i2c = bp.i2c(I2cConfig::default())?;
        let shared = RefCell::new(i2c);

        // Two independent handles onto one bus. In a real program these would
        // be handed to two different driver structs.
        let mut sensor = RefCellDevice::new(&shared);
        let mut eeprom = RefCellDevice::new(&shared);

        println!("two drivers sharing one bus:");
        probe(&mut sensor, 0x48, "sensor");
        probe(&mut eeprom, 0x50, "eeprom");
        Ok(())
    })();

    bp.power().pullups(false)?;
    bp.power().disable()?;
    result
}
