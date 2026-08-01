//! Rules that stop the hardware giving a confidently wrong answer.
//!
//! These live in the library rather than in one of the binaries because both
//! `buspirate` and `buspirate-tui` need them and must not drift. Each exists
//! because the underlying behaviour has already misled someone during
//! development; the reasoning is recorded with the rule so it survives the next
//! person who thinks it looks like pointless validation.
//!
//! Everything here is pure — no device, no I/O — so it is testable without
//! hardware, which is the other half of why it is worth having.

/// Lowest voltage the regulator will actually produce, and the ceiling.
pub const MIN_SUPPLY_MV: u32 = 800;
pub const MAX_SUPPLY_MV: u32 = 5000;

/// Reject a supply setting that would not do what the caller means.
///
/// The important case is zero. The firmware accepts `0`, ignores it, applies
/// its own ~3.3 V default and reports success — so passing it through would
/// energise the rail while the user believed they had turned it off. Callers
/// must offer an explicit "off" instead.
pub fn check_supply_mv(millivolts: u32) -> Result<(), String> {
    if millivolts == 0 {
        return Err(
            "0 mV is not \"off\": the firmware substitutes its own ~3.3 V default \
                    and reports success. Turn the supply off explicitly instead."
                .to_string(),
        );
    }
    if !(MIN_SUPPLY_MV..=MAX_SUPPLY_MV).contains(&millivolts) {
        return Err(format!(
            "{millivolts} mV is outside the supply's {MIN_SUPPLY_MV}-{MAX_SUPPLY_MV} mV range"
        ));
    }
    Ok(())
}

/// The Bus Pirate has IO0 to IO7.
pub const PIN_COUNT: u8 = 8;

pub fn check_pin(pin: u8) -> Result<(), String> {
    if pin >= PIN_COUNT {
        return Err(format!(
            "pin {pin} is out of range; the Bus Pirate has IO0-IO{}",
            PIN_COUNT - 1
        ));
    }
    Ok(())
}

/// Above this many responding addresses, an I2C scan is describing a floating
/// bus rather than a populated one.
///
/// With no pull-ups SDA floats and every address appears to acknowledge, so the
/// scan reports all 112 non-reserved addresses. That is the single most
/// misleading result this hardware produces, and 16 real devices on one bus is
/// rare enough that the false-positive cost is far lower than the alternative.
pub const FLOATING_BUS_THRESHOLD: usize = 16;

/// True if a scan result should be reported as an unpowered bus.
pub fn looks_floating(responded: usize) -> bool {
    responded >= FLOATING_BUS_THRESHOLD
}

/// What to tell someone whose UART is receiving nothing.
///
/// The IO pins run through direction buffers that are unpowered when the supply
/// is off, so TX does not drive and RX sees nothing. The failure is silent and
/// looks exactly like a broken connection — measured with a jumper from IO4 to
/// IO5: supply off, no byte ever arrives; supply on, the loopback is byte-exact.
pub const UART_NEEDS_SUPPLY: &str =
    "the supply is off, so receive will see nothing: the IO buffers are unpowered";

/// What to tell someone whose 1-Wire results look impossible.
///
/// 1-Wire is open drain: the bus idles high through a pull-up and devices
/// signal by pulling it down. With no pull-up the line never rises, so a reset
/// always reads a presence pulse and reports a device that is not there.
/// Measured on a bare bus: supply on and pull-ups off "succeeds", pull-ups on
/// correctly reports nothing. Enable the pull-ups before believing anything.
pub const ONEWIRE_NEEDS_PULLUP: &str =
    "pull-ups are off, so a bare 1-Wire bus reports a device that is not there";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_millivolts_is_refused_and_says_why() {
        let error = check_supply_mv(0).unwrap_err();
        // The number matters: someone reading only the message should learn
        // that the rail goes live, not merely that the input was rejected.
        assert!(error.contains("3.3"), "unhelpful message: {error}");
    }

    #[test]
    fn the_supply_range_is_enforced_at_both_ends() {
        assert!(check_supply_mv(MIN_SUPPLY_MV - 1).is_err());
        assert!(check_supply_mv(MAX_SUPPLY_MV + 1).is_err());
        assert!(check_supply_mv(MIN_SUPPLY_MV).is_ok());
        assert!(check_supply_mv(MAX_SUPPLY_MV).is_ok());
        assert!(check_supply_mv(3300).is_ok());
    }

    #[test]
    fn pins_stop_at_seven() {
        assert!(check_pin(0).is_ok());
        assert!(check_pin(7).is_ok());
        assert!(check_pin(8).is_err());
    }

    #[test]
    fn a_full_scan_reads_as_floating_and_a_plausible_one_does_not() {
        // 112 is what an unpowered bus reports: every non-reserved address.
        assert!(looks_floating(112));
        assert!(looks_floating(FLOATING_BUS_THRESHOLD));
        assert!(!looks_floating(FLOATING_BUS_THRESHOLD - 1));
        assert!(!looks_floating(1));
        assert!(!looks_floating(0));
    }
}
