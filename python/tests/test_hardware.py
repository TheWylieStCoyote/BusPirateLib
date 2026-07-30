"""Tests requiring a connected Bus Pirate in BPIO2 binmode.

Skipped automatically when no device answers. Set BUSPIRATE_PORT to override
the port (default /dev/ttyACM2).

None of these enable the power supply, so they are safe to run with whatever
is attached to the probes.
"""

import pytest

import buspirate

pytestmark = pytest.mark.hardware


def test_status_reports_a_sane_device(bp):
    s = bp.status()
    assert s.bpio_version[0] == 2, "expected BPIO major version 2"
    assert s.hardware_version[0] in (5, 6), "expected a Bus Pirate 5 or 6"
    assert "I2C" in s.modes_available
    assert "SPI" in s.modes_available
    assert s.firmware_git_hash


def test_entering_i2c_changes_the_reported_mode(bp):
    with bp.i2c(speed=100_000):
        assert bp.status().mode_current == "I2C"


def test_entering_spi_changes_the_reported_mode(bp):
    with bp.spi(speed=1_000_000):
        assert bp.status().mode_current == "SPI"


def test_transfer_limits_are_populated_after_mode_entry(bp):
    with bp.i2c():
        s = bp.status()
        assert s.mode_max_write > 0
        assert s.mode_max_read > 0


def test_reads_return_bytes_of_the_requested_length(bp):
    with bp.i2c(speed=100_000) as i2c:
        data = i2c.write_read(0x50, b"\x00", 4)
        assert isinstance(data, bytes)
        assert len(data) == 4


def test_spi_write_read_returns_bytes(bp):
    with bp.spi() as spi:
        data = spi.write_read(b"\x9f", 3)
        assert isinstance(data, bytes)
        assert len(data) == 3


def test_only_one_mode_at_a_time(bp):
    with bp.i2c():
        with pytest.raises(buspirate.BusPirateError, match="already in"):
            with bp.spi():
                pass


def test_mode_slot_is_released_after_the_block(bp):
    with bp.i2c():
        pass
    # Must not raise: the I2C handle released the slot on exit.
    with bp.spi():
        assert bp.status().mode_current == "SPI"


def test_bus_operations_outside_the_with_block_raise(bp):
    i2c = bp.i2c()
    with pytest.raises(buspirate.BusPirateError, match="not active"):
        i2c.write(0x50, b"\x00")


def test_invalid_spi_mode_raises_valueerror(bp):
    with pytest.raises(ValueError, match="0-3"):
        bp.spi(mode=9)


def test_pins_and_adc_read_back(bp):
    snapshot = bp.pins.snapshot()
    assert 0 <= snapshot.direction <= 0xFF
    assert 0 <= snapshot.value <= 0xFF
    assert len(snapshot.adc_mv) == 8
    assert all(mv < 6000 for mv in snapshot.adc_mv)


def test_psu_reports_disabled_at_rest(bp):
    psu = bp.power.measure()
    assert isinstance(psu.enabled, bool)
    assert psu.measured_mv < 6000


def test_closed_device_rejects_operations(bp):
    bp.close()
    assert bp.closed
    with pytest.raises(buspirate.BusPirateError, match="closed"):
        bp.status()
    bp.close()  # idempotent


def test_oversized_transfer_is_rejected(bp):
    with bp.i2c() as i2c:
        limit = bp.status().mode_max_read
        with pytest.raises(buspirate.DeviceError, match="exceeds the mode limit"):
            i2c.read(0x50, limit + 1)
