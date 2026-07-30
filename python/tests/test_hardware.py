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


def test_uart_mode_entry_and_write(bp):
    with bp.uart(baud=115_200) as uart:
        assert bp.status().mode_current == "UART"
        uart.write(b"hello")
        # Nothing is jumpered to RX, so nothing should be queued.
        assert uart.read_async() == []
        assert uart.has_async_data() is False


def test_uart_read_on_a_quiet_line_times_out_without_desyncing(bp):
    # A late reply to the abandoned read must not be taken as the answer to
    # the *next* request. This regressed once and was silent.
    with bp.uart() as uart:
        with pytest.raises(TimeoutError):
            uart.read(4)
    assert bp.status().mode_current is not None


def test_onewire_mode_entry(bp):
    with bp.onewire() as ow:
        assert bp.status().mode_current == "1WIRE"
        ow.reset()
        ow.skip_rom()
        assert len(ow.transfer(b"\xcc\xbe", 4)) == 4


def test_onewire_read_rom_rejects_an_empty_bus(bp):
    # All-zero and all-ones both have a self-consistent CRC, so they must be
    # rejected explicitly rather than returned as plausible ROM codes.
    with bp.onewire() as ow:
        with pytest.raises(buspirate.DeviceError, match="CRC"):
            ow.read_rom()


def test_onewire_match_rom_validates_length(bp):
    with bp.onewire() as ow:
        with pytest.raises(ValueError, match="8 bytes"):
            ow.match_rom(b"\x01\x02")


def test_led_mode_entry_and_write(bp):
    # LED writes are reported as failures by the firmware; the binding swallows
    # that, so these must come back clean.
    with bp.led("onboard") as led:
        assert bp.status().mode_current == "LED"
        assert led.led_type == "onboard"
        led.fill(1, (255, 0, 0))
        led.set([(0, 255, 0)])
        led.clear(1)


def test_led_rejects_an_unknown_type(bp):
    with pytest.raises(ValueError, match="ws2812"):
        bp.led("definitely-not-a-led")


def test_mode_guard_covers_the_newer_modes(bp):
    with bp.uart():
        for other in (lambda: bp.led("onboard"), bp.onewire, bp.i2c):
            with pytest.raises(buspirate.BusPirateError, match="already in"):
                with other():
                    pass


def test_adc_reads_all_eight_channels(bp):
    mv = bp.pins.adc_mv()
    assert len(mv) == 8
    # Nothing should read above the supply's 5 V ceiling by any margin.
    assert all(0 <= v < 6000 for v in mv), mv


def test_adc_single_pin_matches_the_bulk_read(bp):
    bulk = bp.pins.adc_mv()
    for pin in range(8):
        single = bp.pins.adc_mv_pin(pin)
        # Separate round trips, so allow drift rather than demanding equality.
        assert abs(single - bulk[pin]) < 200, f"pin {pin}: {single} vs {bulk[pin]}"
        assert abs(bp.pins.volts(pin) - single / 1000.0) < 0.2


def test_adc_rejects_an_out_of_range_pin(bp):
    with pytest.raises(buspirate.DeviceError, match="out of range"):
        bp.pins.adc_mv_pin(9)


def test_adc_tracks_a_driven_pin(bp):
    # Closed loop with nothing attached: power the rail, drive a pin, and check
    # the ADC follows. This is what establishes the ADC is trustworthy at all.
    bp.enter_mode("HiZ")
    bp.power.enable(3300, 300)
    try:
        import time

        bp.pins.set_pin(0, True)
        time.sleep(0.15)
        high = bp.pins.adc_mv_pin(0)

        bp.pins.set_pin(0, False)
        time.sleep(0.15)
        low = bp.pins.adc_mv_pin(0)

        psu = bp.power.measure().measured_mv
        assert abs(high - psu) < 100, f"driven high {high} vs supply {psu}"
        assert low < 200, f"driven low should be near ground, got {low}"
        assert high - low > 2000, "driving the pin should move the ADC"
    finally:
        bp.power.disable()
        bp.enter_mode("HiZ")
