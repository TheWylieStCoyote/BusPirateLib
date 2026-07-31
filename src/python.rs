//! Python bindings (PyO3), built by maturin behind the `python` feature.
//!
//! The Rust bus handles borrow the device (`I2c<'a>`), which is how one-mode-
//! at-a-time is enforced. A `#[pyclass]` cannot hold borrowed data, so the
//! Python side keeps the device in an `Arc<Mutex<..>>` and enforces the same
//! rule at runtime: entering a mode records it, and a second mode cannot be
//! entered until the first context manager exits.
//!
//! Bus operations go through the explicit-parameter methods on `BusPirate`
//! (`i2c_exchange`, `spi_exchange`, ...) so the framing logic is shared with
//! the Rust API rather than reimplemented here.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pyo3::exceptions::{PyNotImplementedError, PyOSError, PyTimeoutError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use crate::device::Status;
use crate::error::Error;
use crate::i2c::I2cConfig;
use crate::led::{self, LedType};
use crate::onewire;
use crate::power::PsuStatus;
use crate::spi::{SpiConfig, SpiMode};
use crate::uart::{Parity, UartConfig};

pyo3::create_exception!(
    _buspirate,
    BusPirateError,
    pyo3::exceptions::PyException,
    "Base class for Bus Pirate specific failures."
);
pyo3::create_exception!(
    _buspirate,
    DeviceError,
    BusPirateError,
    "The Bus Pirate accepted the request but reported a failure."
);
pyo3::create_exception!(
    _buspirate,
    ModeUnavailableError,
    BusPirateError,
    "The requested bus mode is not offered by this device."
);

/// Map the Rust error onto Python builtins where the meaning lines up, and
/// onto our own classes only for device-specific faults.
fn to_py(err: Error) -> PyErr {
    match err {
        Error::Timeout => PyTimeoutError::new_err(err.to_string()),
        Error::Io(_) | Error::Serial(_) => PyOSError::new_err(err.to_string()),
        Error::FullDuplexUnsupported => PyNotImplementedError::new_err(err.to_string()),
        Error::ModeUnavailable { .. } => ModeUnavailableError::new_err(err.to_string()),
        // Both are device-reported faults from the caller's point of view.
        Error::Device(_) | Error::TransferTooLarge { .. } => DeviceError::new_err(err.to_string()),
        Error::NotBpio2 { .. } => PyTimeoutError::new_err(err.to_string()),
        // Nothing to talk to, which is an environment problem, not a device one.
        Error::NoDevice(_) => PyOSError::new_err(err.to_string()),
        _ => BusPirateError::new_err(err.to_string()),
    }
}

struct Shared {
    device: Option<crate::BusPirate>,
    /// Name of the mode whose context manager is currently open, if any.
    active_mode: Option<String>,
}

type SharedRef = Arc<Mutex<Shared>>;

/// Run `f` against the open device with the GIL released, so other Python
/// threads keep running during the (blocking) serial round trip.
fn call<R, F>(py: Python<'_>, shared: &SharedRef, f: F) -> PyResult<R>
where
    R: Send,
    F: FnOnce(&mut crate::BusPirate) -> crate::Result<R> + Send,
{
    py.detach(|| {
        let mut guard = shared.lock().expect("device mutex poisoned");
        let device = guard
            .device
            .as_mut()
            .ok_or_else(|| Error::Device("device is closed".to_string()))?;
        f(device)
    })
    .map_err(to_py)
}

// --- status ------------------------------------------------------------

/// Configured and measured power supply state.
#[pyclass(name = "PsuStatus", get_all, frozen, skip_from_py_object)]
#[derive(Clone)]
pub struct PyPsuStatus {
    pub enabled: bool,
    pub set_mv: u32,
    pub set_ma: u32,
    pub measured_mv: u32,
    pub measured_ma: u32,
    pub current_error: bool,
}

#[pymethods]
impl PyPsuStatus {
    fn __repr__(&self) -> String {
        format!(
            "PsuStatus(enabled={}, set_mv={}, set_ma={}, measured_mv={}, measured_ma={}, current_error={})",
            if self.enabled { "True" } else { "False" },
            self.set_mv,
            self.set_ma,
            self.measured_mv,
            self.measured_ma,
            if self.current_error { "True" } else { "False" },
        )
    }
}

impl From<PsuStatus> for PyPsuStatus {
    fn from(p: PsuStatus) -> Self {
        Self {
            enabled: p.enabled,
            set_mv: p.set_mv,
            set_ma: p.set_ma,
            measured_mv: p.measured_mv,
            measured_ma: p.measured_ma,
            current_error: p.current_error,
        }
    }
}

/// Everything the device reports about itself.
#[pyclass(name = "Status", get_all, frozen, skip_from_py_object)]
#[derive(Clone)]
pub struct PyStatus {
    pub bpio_version: (u8, u16),
    pub hardware_version: (u8, u8),
    pub firmware_version: (u8, u8),
    pub firmware_git_hash: Option<String>,
    pub firmware_date: Option<String>,
    pub modes_available: Vec<String>,
    pub mode_current: Option<String>,
    pub mode_pin_labels: Vec<String>,
    pub mode_bitorder_msb: bool,
    pub mode_max_packet_size: u32,
    pub mode_max_write: u32,
    pub mode_max_read: u32,
    pub psu: PyPsuStatus,
    pub pullup_enabled: bool,
    pub adc_mv: Vec<u32>,
    pub io_direction: u8,
    pub io_value: u8,
    pub disk_size_mb: f32,
    pub disk_used_mb: f32,
    pub led_count: u8,
}

/// Render an optional string the way Python would: `'HiZ'` or `None`.
fn py_opt(value: &Option<String>) -> String {
    match value {
        Some(s) => format!("'{s}'"),
        None => "None".to_string(),
    }
}

#[pymethods]
impl PyStatus {
    fn __repr__(&self) -> String {
        format!(
            "Status(hardware={}.{}, bpio={}.{}, mode={}, git={})",
            self.hardware_version.0,
            self.hardware_version.1,
            self.bpio_version.0,
            self.bpio_version.1,
            py_opt(&self.mode_current),
            py_opt(&self.firmware_git_hash),
        )
    }
}

impl From<Status> for PyStatus {
    fn from(s: Status) -> Self {
        Self {
            bpio_version: s.bpio_version,
            hardware_version: s.hardware_version,
            firmware_version: s.firmware_version,
            firmware_git_hash: s.firmware_git_hash,
            firmware_date: s.firmware_date,
            modes_available: s.modes_available,
            mode_current: s.mode_current,
            mode_pin_labels: s.mode_pin_labels,
            mode_bitorder_msb: s.mode_bitorder_msb,
            mode_max_packet_size: s.mode_max_packet_size,
            mode_max_write: s.mode_max_write,
            mode_max_read: s.mode_max_read,
            psu: s.psu.into(),
            pullup_enabled: s.pullup_enabled,
            adc_mv: s.adc_mv,
            io_direction: s.io_direction,
            io_value: s.io_value,
            disk_size_mb: s.disk_size_mb,
            disk_used_mb: s.disk_used_mb,
            led_count: s.led_count,
        }
    }
}

/// A snapshot of every IO pin: directions, levels and ADC readings.
#[pyclass(name = "PinState", get_all, frozen, skip_from_py_object)]
#[derive(Clone)]
pub struct PyPinState {
    pub direction: u8,
    pub value: u8,
    pub adc_mv: Vec<u32>,
}

#[pymethods]
impl PyPinState {
    fn __repr__(&self) -> String {
        format!(
            "PinState(direction=0b{:08b}, value=0b{:08b}, adc_mv={:?})",
            self.direction, self.value, self.adc_mv
        )
    }
}

// --- power -------------------------------------------------------------

/// Programmable supply, pull-ups and LEDs. Independent of the bus mode.
#[pyclass(name = "Power")]
pub struct PyPower {
    shared: SharedRef,
}

#[pymethods]
impl PyPower {
    /// Enable the supply at `mv` millivolts with a `ma` milliamp limit.
    ///
    /// `ma=0` means unlimited. Note that `mv=0` is not "off": the firmware
    /// rejects it and substitutes its ~3.3 V default. Use `disable()`.
    #[pyo3(signature = (mv, ma = 300))]
    fn enable(&self, py: Python<'_>, mv: u32, ma: u16) -> PyResult<()> {
        call(py, &self.shared, move |d| d.power().enable(mv, ma))
    }

    fn disable(&self, py: Python<'_>) -> PyResult<()> {
        call(py, &self.shared, |d| d.power().disable())
    }

    /// Configured and measured supply state.
    fn measure(&self, py: Python<'_>) -> PyResult<PyPsuStatus> {
        Ok(call(py, &self.shared, |d| d.power().measure())?.into())
    }

    #[getter]
    fn get_pullups(&self, py: Python<'_>) -> PyResult<bool> {
        Ok(call(py, &self.shared, |d| d.status())?.pullup_enabled)
    }

    #[setter]
    fn set_pullups(&self, py: Python<'_>, enabled: bool) -> PyResult<()> {
        call(py, &self.shared, move |d| d.power().pullups(enabled))
    }

    /// Set the on-board LEDs, each colour `0xRRGGBB`.
    fn leds(&self, py: Python<'_>, colors: Vec<u32>) -> PyResult<()> {
        call(py, &self.shared, move |d| d.power().leds(&colors))
    }

    /// Hand the LEDs back to the firmware's own effect.
    fn leds_resume(&self, py: Python<'_>) -> PyResult<()> {
        call(py, &self.shared, |d| d.power().leds_resume())
    }
}

// --- pins --------------------------------------------------------------

#[pyclass(name = "Pins")]
pub struct PyPins {
    shared: SharedRef,
}

#[pymethods]
impl PyPins {
    /// Set directions; only pins set in `mask` change. 1 = output.
    fn set_direction(&self, py: Python<'_>, mask: u8, direction: u8) -> PyResult<()> {
        call(py, &self.shared, move |d| {
            d.io().set_direction(mask, direction)
        })
    }

    /// Drive levels; only pins set in `mask` change. 1 = high.
    fn write(&self, py: Python<'_>, mask: u8, value: u8) -> PyResult<()> {
        call(py, &self.shared, move |d| d.io().write(mask, value))
    }

    /// Make `pin` an output and drive it.
    fn set_pin(&self, py: Python<'_>, pin: u8, high: bool) -> PyResult<()> {
        call(py, &self.shared, move |d| d.io().set_pin(pin, high))
    }

    /// Current level of every pin, one bit each.
    fn read(&self, py: Python<'_>) -> PyResult<u8> {
        call(py, &self.shared, |d| d.io().read())
    }

    fn read_pin(&self, py: Python<'_>, pin: u8) -> PyResult<bool> {
        call(py, &self.shared, move |d| d.io().read_pin(pin))
    }

    /// Per-pin ADC readings, in millivolts — eight simultaneous voltages from
    /// one round trip.
    ///
    /// Measured against the supply on a Bus Pirate 6, a driven pin reads within
    /// ~6 mV of the supply's own measurement; a pin driven low reads a floor of
    /// about 25 mV rather than zero.
    fn adc_mv(&self, py: Python<'_>) -> PyResult<Vec<u32>> {
        call(py, &self.shared, |d| d.io().adc_mv())
    }

    /// One pin's ADC reading, in millivolts.
    ///
    /// Costs the same round trip as `adc_mv()`, which returns all eight.
    fn adc_mv_pin(&self, py: Python<'_>, pin: u8) -> PyResult<u32> {
        call(py, &self.shared, move |d| d.io().adc_mv_pin(pin))
    }

    /// One pin's ADC reading, in volts.
    fn volts(&self, py: Python<'_>, pin: u8) -> PyResult<f32> {
        call(py, &self.shared, move |d| d.io().volts(pin))
    }

    /// Directions, levels and ADC readings in one round trip.
    fn snapshot(&self, py: Python<'_>) -> PyResult<PyPinState> {
        let s = call(py, &self.shared, |d| d.io().snapshot())?;
        Ok(PyPinState {
            direction: s.direction,
            value: s.value,
            adc_mv: s.adc_mv,
        })
    }
}

// --- bus modes ---------------------------------------------------------

/// Claim the mode slot, or explain which mode already holds it.
fn claim_mode(shared: &SharedRef, name: &str) -> PyResult<()> {
    let mut guard = shared.lock().expect("device mutex poisoned");
    match &guard.active_mode {
        Some(active) => Err(BusPirateError::new_err(format!(
            "cannot enter {name}: the device is already in {active} mode; \
             exit that `with` block first"
        ))),
        None => {
            guard.active_mode = Some(name.to_string());
            Ok(())
        }
    }
}

fn release_mode(shared: &SharedRef) {
    let mut guard = shared.lock().expect("device mutex poisoned");
    guard.active_mode = None;
}

/// Reject bus operations attempted outside the `with` block.
fn check_entered(entered: bool, name: &str) -> PyResult<()> {
    if entered {
        Ok(())
    } else {
        Err(BusPirateError::new_err(format!(
            "{name} handle is not active; use it as a context manager: \
             `with bp.{}(...) as x:`",
            name.to_lowercase()
        )))
    }
}

/// An I2C bus. Use as a context manager: `with bp.i2c() as i2c:`.
///
/// Addresses are 7-bit.
/// A UART. Use as a context manager: `with bp.uart() as uart:`.
///
/// TX is IO4 and RX is IO5; with flow control, CTS is IO6 and RTS IO7.
#[pyclass(name = "Uart")]
pub struct PyUart {
    shared: SharedRef,
    config: UartConfig,
    entered: bool,
}

#[pymethods]
impl PyUart {
    fn __enter__(mut slf: PyRefMut<'_, Self>, py: Python<'_>) -> PyResult<Py<Self>> {
        claim_mode(&slf.shared, "UART")?;
        let config = slf.config;
        let shared = slf.shared.clone();
        if let Err(e) = call(py, &shared, move |d| {
            d.uart(config)?;
            Ok(())
        }) {
            release_mode(&shared);
            return Err(e);
        }
        slf.entered = true;
        Ok(slf.into())
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&mut self, _args: &Bound<'_, PyAny>) -> bool {
        self.entered = false;
        release_mode(&self.shared);
        false
    }

    /// Transmit `data`.
    fn write(&self, py: Python<'_>, data: Vec<u8>) -> PyResult<()> {
        check_entered(self.entered, "Uart")?;
        call(py, &self.shared, move |d| {
            d.uart_exchange(&data, 0)?;
            Ok(())
        })
    }

    /// Receive exactly `length` bytes.
    ///
    /// Waits until that many arrive, so a quiet line raises TimeoutError.
    /// Use `read_async()` for whatever has already turned up.
    fn read<'py>(&self, py: Python<'py>, length: usize) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "Uart")?;
        let data = call(py, &self.shared, move |d| d.uart_exchange(&[], length))?;
        Ok(PyBytes::new(py, &data))
    }

    /// Transmit `data`, then receive exactly `length` bytes.
    fn write_read<'py>(
        &self,
        py: Python<'py>,
        data: Vec<u8>,
        length: usize,
    ) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "Uart")?;
        let out = call(py, &self.shared, move |d| d.uart_exchange(&data, length))?;
        Ok(PyBytes::new(py, &out))
    }

    /// Take unsolicited received data that has arrived so far, oldest first,
    /// without waiting. Returns a list of bytes objects.
    fn read_async<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyBytes>>> {
        check_entered(self.entered, "Uart")?;
        let frames = call(py, &self.shared, |d| Ok(d.take_async_data()))?;
        Ok(frames.iter().map(|f| PyBytes::new(py, f)).collect())
    }

    /// True if unsolicited received data is waiting.
    fn has_async_data(&self, py: Python<'_>) -> PyResult<bool> {
        check_entered(self.entered, "Uart")?;
        call(py, &self.shared, |d| Ok(d.has_async_data()))
    }
}

/// A 1-Wire bus. Use as a context manager: `with bp.onewire() as ow:`.
///
/// The data line is IO0.
#[pyclass(name = "OneWire")]
pub struct PyOneWire {
    shared: SharedRef,
    entered: bool,
}

#[pymethods]
impl PyOneWire {
    fn __enter__(mut slf: PyRefMut<'_, Self>, py: Python<'_>) -> PyResult<Py<Self>> {
        claim_mode(&slf.shared, "1WIRE")?;
        let shared = slf.shared.clone();
        if let Err(e) = call(py, &shared, move |d| {
            d.onewire()?;
            Ok(())
        }) {
            release_mode(&shared);
            return Err(e);
        }
        slf.entered = true;
        Ok(slf.into())
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&mut self, _args: &Bound<'_, PyAny>) -> bool {
        self.entered = false;
        release_mode(&self.shared);
        false
    }

    /// Issue a reset pulse.
    ///
    /// This does *not* detect whether anything is on the bus: the firmware
    /// succeeds even with nothing attached. Use `read_rom()` to detect a
    /// device, since it validates the ROM CRC.
    fn reset(&self, py: Python<'_>) -> PyResult<()> {
        check_entered(self.entered, "OneWire")?;
        call(py, &self.shared, |d| {
            d.onewire_exchange(true, &[], 0)?;
            Ok(())
        })
    }

    /// Write bytes without a preceding reset.
    fn write(&self, py: Python<'_>, data: Vec<u8>) -> PyResult<()> {
        check_entered(self.entered, "OneWire")?;
        call(py, &self.shared, move |d| {
            d.onewire_exchange(false, &data, 0)?;
            Ok(())
        })
    }

    /// Read bytes without a preceding reset.
    fn read<'py>(&self, py: Python<'py>, length: usize) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "OneWire")?;
        let data = call(py, &self.shared, move |d| {
            d.onewire_exchange(false, &[], length)
        })?;
        Ok(PyBytes::new(py, &data))
    }

    /// Reset, write `data`, then read `length` bytes — one whole transaction.
    fn transfer<'py>(
        &self,
        py: Python<'py>,
        data: Vec<u8>,
        length: usize,
    ) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "OneWire")?;
        let out = call(py, &self.shared, move |d| {
            d.onewire_exchange(true, &data, length)
        })?;
        Ok(PyBytes::new(py, &out))
    }

    /// Reset then SKIP ROM, addressing every device at once.
    fn skip_rom(&self, py: Python<'_>) -> PyResult<()> {
        check_entered(self.entered, "OneWire")?;
        call(py, &self.shared, |d| {
            d.onewire_exchange(true, &[onewire::rom_command::SKIP], 0)?;
            Ok(())
        })
    }

    /// Reset then READ ROM, returning the 64-bit ROM code.
    ///
    /// Only valid with exactly one device on the bus. The CRC is checked, so
    /// an empty bus raises rather than returning a plausible-looking code.
    fn read_rom<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "OneWire")?;
        let rom = call(py, &self.shared, |d| {
            let rom = d.onewire_exchange(true, &[onewire::rom_command::READ], 8)?;
            let array: [u8; 8] = rom.as_slice().try_into().map_err(|_| Error::ShortRead {
                got: rom.len(),
                expected: 8,
            })?;
            if !onewire::rom_is_valid(&array) {
                return Err(Error::Device(format!(
                    "ROM code {array:02x?} failed its CRC; \
                     either nothing answered or several devices answered at once"
                )));
            }
            Ok(rom)
        })?;
        Ok(PyBytes::new(py, &rom))
    }

    /// Reset then MATCH ROM, addressing one device by its 8-byte code.
    fn match_rom(&self, py: Python<'_>, rom: Vec<u8>) -> PyResult<()> {
        check_entered(self.entered, "OneWire")?;
        if rom.len() != 8 {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "a ROM code is 8 bytes, got {}",
                rom.len()
            )));
        }
        call(py, &self.shared, move |d| {
            let mut frame = vec![onewire::rom_command::MATCH];
            frame.extend_from_slice(&rom);
            d.onewire_exchange(true, &frame, 0)?;
            Ok(())
        })
    }
}

/// An LED chain. Use as a context manager: `with bp.led() as led:`.
///
/// Data is on IO0, plus IO1 as a clock for APA102. `"onboard"` drives the
/// Bus Pirate's own single RGB LED and needs nothing attached.
#[pyclass(name = "Led")]
pub struct PyLed {
    shared: SharedRef,
    led_type: LedType,
    entered: bool,
}

#[pymethods]
impl PyLed {
    fn __enter__(mut slf: PyRefMut<'_, Self>, py: Python<'_>) -> PyResult<Py<Self>> {
        claim_mode(&slf.shared, "LED")?;
        let led_type = slf.led_type;
        let shared = slf.shared.clone();
        if let Err(e) = call(py, &shared, move |d| {
            d.led(led_type)?;
            Ok(())
        }) {
            release_mode(&shared);
            return Err(e);
        }
        slf.entered = true;
        Ok(slf.into())
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&mut self, _args: &Bound<'_, PyAny>) -> bool {
        self.entered = false;
        release_mode(&self.shared);
        false
    }

    /// The chain type this handle was configured for.
    #[getter]
    fn get_led_type(&self) -> &'static str {
        match self.led_type {
            LedType::Ws2812 => "ws2812",
            LedType::Apa102 => "apa102",
            LedType::Onboard => "onboard",
        }
    }

    /// Set the chain from a sequence of `(r, g, b)` tuples, first nearest the
    /// Bus Pirate. Byte order is handled per LED type.
    #[pyo3(signature = (colors, brightness = 31))]
    fn set(&self, py: Python<'_>, colors: Vec<(u8, u8, u8)>, brightness: u8) -> PyResult<()> {
        check_entered(self.entered, "Led")?;
        let led_type = self.led_type;
        call(py, &self.shared, move |d| {
            let mut data = Vec::with_capacity(colors.len() * led_type.bytes_per_led());
            for (r, g, b) in colors {
                data.extend_from_slice(&led_type.encode(led::Rgb::new(r, g, b), brightness));
            }
            d.led_exchange(&data, true, true)
        })
    }

    /// Set `count` LEDs to one `(r, g, b)` colour.
    #[pyo3(signature = (count, color, brightness = 31))]
    fn fill(
        &self,
        py: Python<'_>,
        count: usize,
        color: (u8, u8, u8),
        brightness: u8,
    ) -> PyResult<()> {
        self.set(py, vec![color; count], brightness)
    }

    /// Turn `count` LEDs off.
    fn clear(&self, py: Python<'_>, count: usize) -> PyResult<()> {
        self.fill(py, count, (0, 0, 0), 0)
    }

    /// Write already-encoded pixel bytes, with framing applied.
    fn write(&self, py: Python<'_>, data: Vec<u8>) -> PyResult<()> {
        check_entered(self.entered, "Led")?;
        call(py, &self.shared, move |d| d.led_exchange(&data, true, true))
    }
}

#[pyclass(name = "I2c")]
pub struct PyI2c {
    shared: SharedRef,
    config: I2cConfig,
    entered: bool,
}

#[pymethods]
impl PyI2c {
    fn __enter__(mut slf: PyRefMut<'_, Self>, py: Python<'_>) -> PyResult<Py<Self>> {
        claim_mode(&slf.shared, "I2C")?;
        let config = slf.config;
        let shared = slf.shared.clone();
        if let Err(e) = call(py, &shared, move |d| {
            d.i2c(config)?;
            Ok(())
        }) {
            release_mode(&shared);
            return Err(e);
        }
        slf.entered = true;
        Ok(slf.into())
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&mut self, _args: &Bound<'_, PyAny>) -> bool {
        self.entered = false;
        release_mode(&self.shared);
        false
    }

    /// START, address+W, `data`, STOP.
    fn write(&self, py: Python<'_>, address: u8, data: Vec<u8>) -> PyResult<()> {
        check_entered(self.entered, "I2c")?;
        call(py, &self.shared, move |d| {
            d.i2c_exchange(address, &data, 0, true)?;
            Ok(())
        })
    }

    /// START, address+R, read `length` bytes, STOP.
    fn read<'py>(
        &self,
        py: Python<'py>,
        address: u8,
        length: usize,
    ) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "I2c")?;
        let data = call(py, &self.shared, move |d| {
            d.i2c_exchange(address, &[], length, true)
        })?;
        Ok(PyBytes::new(py, &data))
    }

    /// START, address+W, `data`, repeated START, address+R, read, STOP.
    fn write_read<'py>(
        &self,
        py: Python<'py>,
        address: u8,
        data: Vec<u8>,
        length: usize,
    ) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "I2c")?;
        let out = call(py, &self.shared, move |d| {
            d.i2c_exchange(address, &data, length, true)
        })?;
        Ok(PyBytes::new(py, &out))
    }

    /// Probe every non-reserved 7-bit address; returns those that ACK.
    ///
    /// The bus must be powered and pulled up, or every address appears to
    /// acknowledge and this returns all 112.
    fn scan(&self, py: Python<'_>) -> PyResult<Vec<u8>> {
        check_entered(self.entered, "I2c")?;
        call(py, &self.shared, |d| d.i2c_scan())
    }
}

/// An SPI bus. Use as a context manager: `with bp.spi() as spi:`.
///
/// Half-duplex only: the device writes, then clocks out the requested
/// number of read bytes. Simultaneous bidirectional transfer is not
/// expressible in BPIO2.
#[pyclass(name = "Spi")]
pub struct PySpi {
    shared: SharedRef,
    config: SpiConfig,
    entered: bool,
}

#[pymethods]
impl PySpi {
    fn __enter__(mut slf: PyRefMut<'_, Self>, py: Python<'_>) -> PyResult<Py<Self>> {
        claim_mode(&slf.shared, "SPI")?;
        let config = slf.config;
        let shared = slf.shared.clone();
        if let Err(e) = call(py, &shared, move |d| {
            d.spi(config)?;
            Ok(())
        }) {
            release_mode(&shared);
            return Err(e);
        }
        slf.entered = true;
        Ok(slf.into())
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&mut self, _args: &Bound<'_, PyAny>) -> bool {
        self.entered = false;
        release_mode(&self.shared);
        false
    }

    /// Assert CS, write `data`, release CS.
    fn write(&self, py: Python<'_>, data: Vec<u8>) -> PyResult<()> {
        check_entered(self.entered, "Spi")?;
        call(py, &self.shared, move |d| {
            d.spi_exchange(&data, 0, true, true)?;
            Ok(())
        })
    }

    /// Assert CS, clock out `length` bytes, release CS.
    fn read<'py>(&self, py: Python<'py>, length: usize) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "Spi")?;
        let data = call(py, &self.shared, move |d| {
            d.spi_exchange(&[], length, true, true)
        })?;
        Ok(PyBytes::new(py, &data))
    }

    /// Assert CS, write `data`, clock out `length` bytes, release CS.
    fn write_read<'py>(
        &self,
        py: Python<'py>,
        data: Vec<u8>,
        length: usize,
    ) -> PyResult<Bound<'py, PyBytes>> {
        check_entered(self.entered, "Spi")?;
        let out = call(py, &self.shared, move |d| {
            d.spi_exchange(&data, length, true, true)
        })?;
        Ok(PyBytes::new(py, &out))
    }
}

// --- device ------------------------------------------------------------

/// An open connection to a Bus Pirate's BPIO2 binmode port.
///
/// Usable directly or as a context manager, which closes the port on exit.
#[pyclass(name = "BusPirate")]
pub struct PyBusPirate {
    shared: SharedRef,
}

#[pymethods]
impl PyBusPirate {
    /// Open the binmode serial port (the *second* CDC interface).
    #[new]
    #[pyo3(signature = (path = "/dev/ttyACM2", timeout_ms = 1000))]
    fn new(path: &str, timeout_ms: u64) -> PyResult<Self> {
        let device = crate::BusPirate::open_with_timeout(path, Duration::from_millis(timeout_ms))
            .map_err(to_py)?;
        Ok(Self {
            shared: Arc::new(Mutex::new(Shared {
                device: Some(device),
                active_mode: None,
            })),
        })
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    #[pyo3(signature = (*_args))]
    fn __exit__(&self, _args: &Bound<'_, PyAny>) -> bool {
        self.close();
        false
    }

    /// Close the port. Further operations raise; calling twice is harmless.
    fn close(&self) {
        let mut guard = self.shared.lock().expect("device mutex poisoned");
        guard.device = None;
        guard.active_mode = None;
    }

    #[getter]
    fn get_closed(&self) -> bool {
        self.shared
            .lock()
            .expect("device mutex poisoned")
            .device
            .is_none()
    }

    /// Full device status: versions, current mode, PSU, pull-ups, pins.
    fn status(&self, py: Python<'_>) -> PyResult<PyStatus> {
        Ok(call(py, &self.shared, |d| d.status())?.into())
    }

    /// Power supply, pull-ups and LEDs. Independent of the active bus mode.
    #[getter]
    fn get_power(&self) -> PyPower {
        PyPower {
            shared: self.shared.clone(),
        }
    }

    /// Pin direction/level access and ADC sampling.
    #[getter]
    fn get_pins(&self) -> PyPins {
        PyPins {
            shared: self.shared.clone(),
        }
    }

    /// An I2C handle. Use it as a context manager:
    /// `with bp.i2c(speed=400_000) as i2c:`
    #[pyo3(signature = (speed = 400_000, clock_stretch = false))]
    fn i2c(&self, speed: u32, clock_stretch: bool) -> PyI2c {
        PyI2c {
            shared: self.shared.clone(),
            config: I2cConfig {
                speed_hz: speed,
                clock_stretch,
            },
            entered: false,
        }
    }

    /// An SPI handle. `mode` is 0-3 (clock polarity/phase).
    /// Use it as a context manager: `with bp.spi(speed=1_000_000) as spi:`
    #[pyo3(signature = (speed = 1_000_000, mode = 0, data_bits = 8, cs_idle_high = true))]
    fn spi(&self, speed: u32, mode: u8, data_bits: u8, cs_idle_high: bool) -> PyResult<PySpi> {
        let mode = match mode {
            0 => SpiMode::Mode0,
            1 => SpiMode::Mode1,
            2 => SpiMode::Mode2,
            3 => SpiMode::Mode3,
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "SPI mode must be 0-3, got {other}"
                )));
            }
        };
        Ok(PySpi {
            shared: self.shared.clone(),
            config: SpiConfig {
                speed_hz: speed,
                mode,
                data_bits,
                chip_select_idle_high: cs_idle_high,
            },
            entered: false,
        })
    }

    /// A UART handle. Use it as a context manager:
    /// `with bp.uart(baud=115200) as uart:`
    #[pyo3(signature = (baud = 115_200, data_bits = 8, parity = false, stop_bits = 1,
                        flow_control = false, signal_inversion = false))]
    fn uart(
        &self,
        baud: u32,
        data_bits: u8,
        parity: bool,
        stop_bits: u8,
        flow_control: bool,
        signal_inversion: bool,
    ) -> PyUart {
        PyUart {
            shared: self.shared.clone(),
            config: UartConfig {
                baud,
                data_bits,
                // The protocol carries only none/even, so a bool is faithful.
                parity: if parity { Parity::Even } else { Parity::None },
                stop_bits,
                flow_control,
                signal_inversion,
            },
            entered: false,
        }
    }

    /// A 1-Wire handle. Use it as a context manager:
    /// `with bp.onewire() as ow:`
    fn onewire(&self) -> PyOneWire {
        PyOneWire {
            shared: self.shared.clone(),
            entered: false,
        }
    }

    /// An LED handle. `led_type` is `"ws2812"`, `"apa102"` or `"onboard"`.
    /// Use it as a context manager: `with bp.led("onboard") as led:`
    #[pyo3(signature = (led_type = "ws2812"))]
    fn led(&self, led_type: &str) -> PyResult<PyLed> {
        let led_type = match led_type.to_ascii_lowercase().as_str() {
            "ws2812" => LedType::Ws2812,
            "apa102" => LedType::Apa102,
            "onboard" => LedType::Onboard,
            other => {
                return Err(pyo3::exceptions::PyValueError::new_err(format!(
                    "led_type must be 'ws2812', 'apa102' or 'onboard', got {other:?}"
                )));
            }
        };
        Ok(PyLed {
            shared: self.shared.clone(),
            led_type,
            entered: false,
        })
    }

    /// Enter a mode by name, e.g. `"HiZ"`, with default settings.
    fn enter_mode(&self, py: Python<'_>, mode: String) -> PyResult<()> {
        call(py, &self.shared, move |d| {
            d.enter_mode(&mode, Default::default())
        })
    }

    /// Print a string on the device's own terminal display.
    fn print(&self, py: Python<'_>, text: String) -> PyResult<()> {
        call(py, &self.shared, move |d| d.print(&text))
    }

    fn __repr__(&self) -> String {
        if self.get_closed() {
            "BusPirate(closed)".to_string()
        } else {
            "BusPirate(open)".to_string()
        }
    }
}

/// Every Bus Pirate binmode port currently attached, as a list of dicts with
/// `port`, `usb_serial` and `product` keys.
///
/// These cannot reliably tell two devices apart: the USB serial is a constant
/// rather than per-unit, and BPIO2 carries no serial at all. With several
/// attached, identity is effectively "which USB socket", not "which device".
#[pyfunction]
fn find_all(py: Python<'_>) -> PyResult<Vec<std::collections::HashMap<String, Option<String>>>> {
    let devices = py.detach(crate::BusPirate::find_all).map_err(to_py)?;

    Ok(devices
        .into_iter()
        .map(|d| {
            let mut map = std::collections::HashMap::new();
            map.insert("port".to_string(), Some(d.port));
            map.insert("usb_serial".to_string(), d.usb_serial);
            map.insert("product".to_string(), d.product);
            map
        })
        .collect())
}

/// The single attached Bus Pirate's binmode port.
///
/// Raises when none or several are attached; use `find_all()` to choose.
#[pyfunction]
fn find(py: Python<'_>) -> PyResult<String> {
    py.detach(crate::BusPirate::find).map_err(to_py)
}

#[pymodule]
fn _buspirate(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(find, m)?)?;
    m.add_function(wrap_pyfunction!(find_all, m)?)?;
    m.add_class::<PyBusPirate>()?;
    m.add_class::<PyPower>()?;
    m.add_class::<PyPins>()?;
    m.add_class::<PyI2c>()?;
    m.add_class::<PySpi>()?;
    m.add_class::<PyUart>()?;
    m.add_class::<PyOneWire>()?;
    m.add_class::<PyLed>()?;
    m.add_class::<PyStatus>()?;
    m.add_class::<PyPsuStatus>()?;
    m.add_class::<PyPinState>()?;
    m.add("BusPirateError", m.py().get_type::<BusPirateError>())?;
    m.add("DeviceError", m.py().get_type::<DeviceError>())?;
    m.add(
        "ModeUnavailableError",
        m.py().get_type::<ModeUnavailableError>(),
    )?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
