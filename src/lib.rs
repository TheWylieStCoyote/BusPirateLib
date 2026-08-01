//! Host-side driver for the Bus Pirate 5/6 over the **BPIO2** binary interface.
//!
//! BPIO2 is a FlatBuffers protocol, COBS-framed, spoken over the Bus Pirate's
//! *second* USB CDC serial port. The first port is the human-facing terminal.
//!
//! # Getting the device ready
//!
//! Binmode selection is a terminal-menu operation, not something this library can
//! do for you. Connect to the terminal port, run `binmode`, and pick the
//! *BPIO2 flatbuffer interface* entry. Save it as the default when prompted and
//! the device will come up in BPIO2 on every subsequent boot.
//!
//! # Example
//!
//! ```no_run
//! use buspiratelib::{BusPirate, i2c::I2cConfig};
//!
//! let mut bp = BusPirate::open("/dev/ttyACM2")?;
//! println!("{:#?}", bp.status()?);
//!
//! bp.power().enable(3300, 300)?;
//! bp.power().pullups(true)?;
//!
//! let mut i2c = bp.i2c(I2cConfig::default())?;
//! for addr in i2c.scan()? {
//!     println!("device at 0x{addr:02x}");
//! }
//! # Ok::<(), buspiratelib::Error>(())
//! ```

// Enables #[doc(cfg(...))] badges on feature-gated items in the docs.rs build.
// Inert everywhere else, since `docsrs` is only set there.
#![cfg_attr(docsrs, feature(doc_cfg))]

#[allow(
    clippy::all,
    unused_imports,
    dead_code,
    non_snake_case,
    non_camel_case_types,
    mismatched_lifetime_syntaxes
)]
#[rustfmt::skip]
mod bpio_generated;

pub mod device;
pub mod error;
pub mod hex;
pub mod i2c;
pub mod led;
pub mod logic;
pub mod onewire;
pub mod power;
#[cfg(feature = "python")]
mod python;
pub mod safety;
pub mod spi;
pub mod transport;
pub mod uart;

pub use device::{BusPirate, Status};
pub use error::{Error, Result};

/// The generated BPIO2 FlatBuffers types, for anything this crate does not wrap.
///
/// Regenerate with `flatc --rust --gen-object-api -o src/ schema/bpio.fbs`.
pub mod raw {
    pub use crate::bpio_generated::bpio::*;
}
