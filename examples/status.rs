//! Print everything the Bus Pirate reports about itself.
//!
//! Usage: `cargo run --example status -- /dev/ttyACM2`
//!
//! Set `RUST_LOG` to see what goes over the wire:
//!
//! ```sh
//! RUST_LOG=buspiratelib=debug cargo run --example status
//! RUST_LOG=buspiratelib=trace cargo run --example status   # full frame dumps
//! ```

use buspiratelib::BusPirate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Silent unless RUST_LOG is set.
    env_logger::init();

    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/ttyACM2".to_string());

    let mut bp = BusPirate::open(&path)?;
    println!("{:#?}", bp.status()?);
    Ok(())
}
