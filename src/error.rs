//! Error type for every fallible operation in this crate.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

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
