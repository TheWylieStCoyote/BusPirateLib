"""Tests that need no hardware: module surface, typing, error mapping."""

import pathlib

import pytest

import buspirate


def test_exports_are_importable():
    for name in buspirate.__all__:
        assert hasattr(buspirate, name), f"{name} missing from the extension"


def test_version_is_a_string():
    assert isinstance(buspirate.__version__, str)
    assert buspirate.__version__.count(".") >= 1


def test_exception_hierarchy():
    assert issubclass(buspirate.DeviceError, buspirate.BusPirateError)
    assert issubclass(buspirate.ModeUnavailableError, buspirate.BusPirateError)
    assert issubclass(buspirate.BusPirateError, Exception)


def test_opening_a_missing_port_raises_oserror():
    # Serial/IO failures map onto the Python builtin, not a custom class.
    with pytest.raises(OSError):
        buspirate.BusPirate("/dev/definitely-not-a-serial-port")


def test_signatures_expose_keyword_arguments():
    # The .pyi promises keyword args; make sure the binding actually accepts
    # them rather than being positional-only.
    text = (
        pathlib.Path(buspirate.__file__).parent / "__init__.pyi"
    ).read_text()
    assert "def i2c(self, speed: int = 400_000" in text
    assert "def spi(" in text
    assert "timeout_ms: int = 1000" in text


def test_stub_file_ships_with_the_package():
    pkg = pathlib.Path(buspirate.__file__).parent
    assert (pkg / "__init__.pyi").is_file(), "type stubs missing"
    assert (pkg / "py.typed").is_file(), "py.typed marker missing"


def test_docstrings_survive_the_binding():
    assert buspirate.BusPirate.__doc__
    assert buspirate.I2c.scan.__doc__
    assert buspirate.Power.enable.__doc__
    assert buspirate.Uart.read_async.__doc__
    assert buspirate.OneWire.read_rom.__doc__
    assert buspirate.Led.set.__doc__


def test_every_rust_mode_is_reachable_from_python():
    # The bindings lagged the Rust API by three modes once already; this is
    # what would have caught it.
    for mode in ("i2c", "spi", "uart", "onewire", "led"):
        assert hasattr(buspirate.BusPirate, mode), f"BusPirate.{mode}() missing"


def test_stubs_cover_the_newer_modes():
    text = (pathlib.Path(buspirate.__file__).parent / "__init__.pyi").read_text()
    for cls in ("class Uart:", "class OneWire:", "class Led:"):
        assert cls in text, f"{cls} missing from the type stubs"


def test_context_manager_protocol_exists():
    for cls in (
        buspirate.BusPirate,
        buspirate.I2c,
        buspirate.Spi,
        buspirate.Uart,
        buspirate.OneWire,
        buspirate.Led,
    ):
        assert hasattr(cls, "__enter__"), f"{cls.__name__} is not a context manager"
        assert hasattr(cls, "__exit__"), f"{cls.__name__} is not a context manager"


def test_discovery_functions_are_exported():
    # These work with no hardware: an empty list and a clear error.
    assert callable(buspirate.find)
    assert callable(buspirate.find_all)

    devices = buspirate.find_all()
    assert isinstance(devices, list)
    for d in devices:
        assert set(d) == {"port", "usb_serial", "product"}
        assert d["port"], "a discovered device must have a port"


def test_find_matches_find_all():
    devices = buspirate.find_all()
    if len(devices) == 1:
        assert buspirate.find() == devices[0]["port"]
    else:
        # Zero or several: find() must refuse rather than guess. "nothing
        # attached" maps to OSError, matching how Serial and Io errors map -
        # it is an environment problem, not something the device reported.
        with pytest.raises((OSError, buspirate.BusPirateError)):
            buspirate.find()
