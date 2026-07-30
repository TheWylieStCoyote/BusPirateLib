//! Exercise mode switching and the data path against real hardware.
//!
//! Does not enable the power supply, so it is safe to run with whatever is
//! (or isn't) attached to the probes.
//!
//! Usage: `cargo run --example selftest -- /dev/ttyACM2`

use buspiratelib::{BusPirate, i2c::I2cConfig, spi::SpiConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/ttyACM2".to_string());
    let mut bp = BusPirate::open(&path)?;

    let s = bp.status()?;
    println!(
        "connected: BP hw {}.{}, BPIO {}.{}, git {}",
        s.hardware_version.0,
        s.hardware_version.1,
        s.bpio_version.0,
        s.bpio_version.1,
        s.firmware_git_hash.as_deref().unwrap_or("?")
    );
    println!("starting mode: {:?}\n", s.mode_current);

    // --- I2C -----------------------------------------------------------
    println!("entering I2C @ 100 kHz...");
    {
        let mut i2c = bp.i2c(I2cConfig {
            speed_hz: 100_000,
            clock_stretch: false,
        })?;

        // Exercises the DataRequest write path (address byte only, no payload).
        match i2c.write(0x50, &[]) {
            Ok(()) => println!("  probe 0x50: ACK"),
            Err(e) => println!("  probe 0x50: {e}"),
        }

        // Exercises write-then-read, i.e. the repeated-START assumption.
        let mut buf = [0u8; 2];
        match i2c.write_read(0x50, &[0x00], &mut buf) {
            Ok(()) => println!("  write_read 0x50: {buf:02x?}"),
            Err(e) => println!("  write_read 0x50: {e}"),
        }
    }
    let s = bp.status()?;
    println!("  mode now: {:?}", s.mode_current);
    println!(
        "  limits: max_write={} max_read={}\n",
        s.mode_max_write, s.mode_max_read
    );

    // --- SPI -----------------------------------------------------------
    println!("entering SPI @ 1 MHz, mode 0...");
    {
        let mut spi = bp.spi(SpiConfig::default())?;

        // JEDEC ID: classic write-then-read, the shape BPIO2 supports natively.
        let mut id = [0u8; 3];
        match spi.write_read(&[0x9f], &mut id) {
            Ok(()) => println!("  JEDEC id read: {id:02x?}"),
            Err(e) => println!("  JEDEC id read: {e}"),
        }
    }
    let s = bp.status()?;
    println!("  mode now: {:?}", s.mode_current);
    println!(
        "  limits: max_write={} max_read={}\n",
        s.mode_max_write, s.mode_max_read
    );

    // --- pins ----------------------------------------------------------
    let pins = bp.io().snapshot()?;
    println!(
        "pins: dir={:#010b} val={:#010b}",
        pins.direction, pins.value
    );
    println!("adc_mv: {:?}", pins.adc_mv);

    // Leave the device idle.
    bp.enter_mode("HiZ", Default::default())?;
    println!("\nreturned to {:?}", bp.status()?.mode_current);
    Ok(())
}
