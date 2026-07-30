//! COBS-framed packet transport over the Bus Pirate's binmode serial port.
//!
//! Every BPIO2 packet on the wire is a COBS-encoded FlatBuffer followed by a
//! single `0x00` delimiter. COBS guarantees the encoded body contains no zero
//! bytes, so the delimiter is unambiguous.

use std::io::{ErrorKind, Read, Write};
use std::time::Duration;

use serialport::SerialPort;

use crate::error::{Error, Result};

/// USB CDC ignores the line rate, but `serialport` requires one.
///
/// The upstream reference clients nominate 3 Mbaud; on Linux that is a
/// non-standard divisor and `open()` blocks, so stick to a standard rate.
const NOMINAL_BAUD: u32 = 115_200;

const FRAME_DELIMITER: u8 = 0x00;

pub struct Transport {
    port: Box<dyn SerialPort>,
    /// Carries over bytes read past the end of one frame into the next read.
    pending: Vec<u8>,
}

impl Transport {
    pub fn open(path: &str, timeout: Duration) -> Result<Self> {
        let port = serialport::new(path, NOMINAL_BAUD)
            .timeout(timeout)
            .open()?;
        Ok(Self {
            port,
            pending: Vec::new(),
        })
    }

    /// Send one packet and block until the matching response frame arrives.
    pub fn round_trip(&mut self, payload: &[u8]) -> Result<Vec<u8>> {
        self.send(payload)?;
        self.recv()
    }

    /// Discard any buffered input. Useful after a timeout to resynchronise.
    pub fn flush_input(&mut self) -> Result<()> {
        self.pending.clear();
        self.port.clear(serialport::ClearBuffer::Input)?;
        Ok(())
    }

    pub fn set_timeout(&mut self, timeout: Duration) -> Result<()> {
        self.port.set_timeout(timeout)?;
        Ok(())
    }

    /// The current response timeout, so callers can raise it temporarily and
    /// put it back.
    pub fn timeout(&self) -> Duration {
        self.port.timeout()
    }

    pub(crate) fn send(&mut self, payload: &[u8]) -> Result<()> {
        let mut frame = cobs::encode_vec(payload);
        frame.push(FRAME_DELIMITER);
        self.port.write_all(&frame)?;
        // Deliberately no flush(): serialport's flush is tcdrain(), which hangs
        // indefinitely on Linux cdc_acm ttys. write_all has already handed the
        // bytes to the kernel, which transmits them regardless.
        Ok(())
    }

    pub(crate) fn recv(&mut self) -> Result<Vec<u8>> {
        let mut chunk = [0u8; 1024];
        loop {
            // A delimiter already sitting in `pending` completes a frame without
            // touching the port.
            if let Some(end) = self.pending.iter().position(|&b| b == FRAME_DELIMITER) {
                let encoded: Vec<u8> = self.pending.drain(..=end).take(end).collect();
                if encoded.is_empty() {
                    // Stray delimiter (idle padding or a resync marker); keep looking.
                    continue;
                }
                return cobs::decode_vec(&encoded).map_err(|_| Error::Cobs);
            }

            match self.port.read(&mut chunk) {
                Ok(0) => return Err(Error::Timeout),
                Ok(n) => self.pending.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::TimedOut => return Err(Error::Timeout),
                Err(e) => return Err(Error::Io(e)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The framing contract this transport relies on: encoded bodies never
    /// contain the delimiter, so a `0x00` always terminates a frame.
    #[test]
    fn cobs_body_is_free_of_delimiters() {
        for payload in [
            vec![],
            vec![0x00],
            vec![0x00, 0x00, 0x00],
            vec![0xff; 300],
            (0..=255u8).collect(),
        ] {
            let encoded = cobs::encode_vec(&payload);
            assert!(
                !encoded.contains(&0x00),
                "encoded body must not contain the frame delimiter"
            );
            assert_eq!(cobs::decode_vec(&encoded).unwrap(), payload);
        }
    }
}
