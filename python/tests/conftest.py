"""Shared fixtures. Hardware tests auto-skip when no device is present."""

import os

import pytest

import buspirate

PORT = os.environ.get("BUSPIRATE_PORT", "/dev/ttyACM2")


def _device_available() -> bool:
    """True only if a device on PORT actually answers a BPIO2 status request.

    Merely existing as a device node is not enough - the Bus Pirate must also
    be in BPIO2 binmode, otherwise every request times out.
    """
    try:
        with buspirate.BusPirate(PORT, timeout_ms=500) as bp:
            bp.status()
        return True
    except Exception:
        return False


HARDWARE = _device_available()


@pytest.fixture
def bp():
    """An open BusPirate, closed on teardown. Skips if no device answers."""
    if not HARDWARE:
        pytest.skip(f"no Bus Pirate answering BPIO2 on {PORT}")
    with buspirate.BusPirate(PORT) as device:
        yield device


def pytest_collection_modifyitems(config, items):
    """Skip anything marked `hardware` when the device is absent."""
    if HARDWARE:
        return
    skip = pytest.mark.skip(reason=f"no Bus Pirate answering BPIO2 on {PORT}")
    for item in items:
        if "hardware" in item.keywords:
            item.add_marker(skip)
