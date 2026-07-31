//! Error type for every fallible operation in this crate.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

/// # Non-exhaustive
///
/// Marked `#[non_exhaustive]` because this grows: nearly every firmware quirk
/// found in this project has produced a new variant. Without it, adding one
/// would break every downstream `match` that listed the variants, making it a
/// major-version change each time. Callers outside this crate must include a
/// `_ =>` arm, which then absorbs future variants as a minor bump.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum Error {
    #[error("serial port error: {0}")]
    Serial(#[from] serialport::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("COBS framing error: the device sent a frame that could not be decoded")]
    Cobs,

    #[error("malformed FlatBuffers response: {0}")]
    Flatbuffer(#[from] flatbuffers::InvalidFlatbuffer),

    /// The Bus Pirate accepted the frame but reported a failure in the `error` field.
    #[error("Bus Pirate reported: {0}")]
    Device(String),

    /// A well-formed response, but not the variant this request should produce.
    /// Usually means the device is not actually in BPIO2 binmode.
    #[error("unexpected response type (expected {expected})")]
    UnexpectedResponse { expected: &'static str },

    #[error("timed out waiting for a response frame")]
    Timeout,

    #[error("mode {requested:?} is not available; device offers {available:?}")]
    ModeUnavailable {
        requested: String,
        available: Vec<String>,
    },

    #[error("device returned {got} bytes but {expected} were requested")]
    ShortRead { got: usize, expected: usize },

    /// The Bus Pirate's `DataRequest` writes then reads; it cannot clock a
    /// simultaneous bidirectional transfer.
    #[error("full-duplex SPI transfer is not supported by the BPIO2 data model")]
    FullDuplexUnsupported,

    /// A transfer larger than the active mode accepts.
    #[error("{direction} of {got} bytes exceeds the mode limit of {limit}")]
    TransferTooLarge {
        direction: &'static str,
        got: usize,
        limit: u32,
    },

    /// No Bus Pirate could be found, or the choice between several was
    /// ambiguous.
    ///
    /// Distinct from [`Error::Device`], which means the device answered and
    /// reported a failure — here nothing answered at all, and rendering it as
    /// "Bus Pirate reported: no Bus Pirate found" would be nonsense.
    #[error("{0}")]
    NoDevice(String),

    /// The port opened but nothing answered a BPIO2 request. Almost always the
    /// device is in a different binmode, which enumerates fine but never
    /// replies.
    #[error(
        "no BPIO2 response from {path}: check the device is in BPIO2 binmode \
         (run `binmode` on the terminal port) and that this is the second CDC interface"
    )]
    NotBpio2 { path: String },
}

impl embedded_hal::i2c::Error for Error {
    fn kind(&self) -> embedded_hal::i2c::ErrorKind {
        embedded_hal::i2c::ErrorKind::Other
    }
}

impl embedded_hal::spi::Error for Error {
    fn kind(&self) -> embedded_hal::spi::ErrorKind {
        embedded_hal::spi::ErrorKind::Other
    }
}

impl embedded_hal::digital::Error for Error {
    fn kind(&self) -> embedded_hal::digital::ErrorKind {
        embedded_hal::digital::ErrorKind::Other
    }
}
