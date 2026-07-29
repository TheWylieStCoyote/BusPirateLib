//! Print everything the Bus Pirate reports about itself.
//!
//! Usage: `cargo run --example status -- /dev/ttyACM2`

use buspiratelib::BusPirate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/ttyACM2".to_string());

    let mut bp = BusPirate::open(&path)?;
    println!("{:#?}", bp.status()?);
    Ok(())
}
