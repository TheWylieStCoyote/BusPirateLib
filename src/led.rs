//! Addressable LED mode — WS2812, APA102, and the Bus Pirate's own LEDs.
//!
//! Distinct from [`crate::power::Power::leds`], which sets the on-board LEDs
//! through a configuration request. This is the bus mode that clocks pixel data
//! out of IO0 (plus IO1 as a clock for APA102), and it can also drive the
//! on-board chain via [`LedType::Onboard`].
//!
//! # Byte order differs per device type
//!
//! Each type wants its colour components in a different order, and sending the
//! wrong one produces plausible-looking but wrong colours rather than an error:
//!
//! | Type | Bytes per LED |
//! | --- | --- |
//! | [`LedType::Ws2812`] | `G R B` |
//! | [`LedType::Onboard`] | `R G B` |
//! | [`LedType::Apa102`] | `0xE0 \| brightness`, `B`, `G`, `R` |
//!
//! [`LedType::encode`] does that translation and is unit-tested, so callers
//! work in [`Rgb`] and never assemble these by hand.

use crate::bpio_generated::bpio::ModeConfigurationT;
use crate::device::BusPirate;
use crate::error::{Error, Result};

pub const MODE_NAME: &str = "LED";

/// Largest APA102 brightness value; the field is 5 bits.
pub const MAX_BRIGHTNESS: u8 = 31;

/// Which kind of LED chain is attached.
/// `#[non_exhaustive]`: further LED chip families are plausible.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LedType {
    /// WS2812 / NeoPixel on IO0. Three bytes per LED, GRB order.
    #[default]
    Ws2812,
    /// APA102 / DotStar: data on IO0, clock on IO1. Four bytes per LED with a
    /// per-pixel brightness field.
    Apa102,
    /// The Bus Pirate's own RGB LED — **one** LED, not the 18-LED chain.
    /// Three bytes, RGB order.
    ///
    /// The `led_count` in a status response (18 on a Bus Pirate 6) belongs to
    /// [`crate::power::Power::leds`], which drives the whole chain through a
    /// configuration request. Sizing a write from it here lights only the first
    /// pixel.
    Onboard,
}

impl LedType {
    /// The protocol's `submode` value.
    pub(crate) fn submode(self) -> u8 {
        match self {
            LedType::Ws2812 => 0,
            LedType::Apa102 => 1,
            LedType::Onboard => 2,
        }
    }

    /// Encode one pixel in this type's wire order.
    ///
    /// `brightness` is only used by APA102 and is clamped to 5 bits.
    pub fn encode(self, color: Rgb, brightness: u8) -> Vec<u8> {
        match self {
            LedType::Ws2812 => vec![color.g, color.r, color.b],
            LedType::Onboard => vec![color.r, color.g, color.b],
            // Leading byte is three high bits then a 5-bit brightness.
            LedType::Apa102 => vec![
                0xE0 | (brightness & MAX_BRIGHTNESS),
                color.b,
                color.g,
                color.r,
            ],
        }
    }

    /// Bytes this type uses per LED.
    pub fn bytes_per_led(self) -> usize {
        match self {
            LedType::Ws2812 | LedType::Onboard => 3,
            LedType::Apa102 => 4,
        }
    }
}

/// A colour, in the order humans write it. Translation to wire order is
/// [`LedType::encode`]'s job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const RED: Rgb = Rgb::new(255, 0, 0);
    pub const GREEN: Rgb = Rgb::new(0, 255, 0);
    pub const BLUE: Rgb = Rgb::new(0, 0, 255);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// From a `0xRRGGBB` value, matching [`crate::power::Power::leds`].
    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
        }
    }
}

/// An LED chain. Borrows the [`BusPirate`] so no other mode can be active.
pub struct Led<'a> {
    bp: &'a mut BusPirate,
    led_type: LedType,
}

impl<'a> Led<'a> {
    pub(crate) fn new(bp: &'a mut BusPirate, led_type: LedType) -> Result<Self> {
        let status = bp.status()?;
        if !status
            .modes_available
            .iter()
            .any(|m| m.eq_ignore_ascii_case(MODE_NAME))
        {
            return Err(Error::ModeUnavailable {
                requested: MODE_NAME.to_string(),
                available: status.modes_available,
            });
        }

        bp.enter_mode(
            MODE_NAME,
            ModeConfigurationT {
                submode: led_type.submode(),
                ..Default::default()
            },
        )?;
        Ok(Self { bp, led_type })
    }

    /// The chain type this handle was configured for.
    pub fn led_type(&self) -> LedType {
        self.led_type
    }

    /// Set the chain from `colors`, first element nearest the Bus Pirate, at
    /// full brightness.
    pub fn set(&mut self, colors: &[Rgb]) -> Result<()> {
        self.set_with_brightness(colors, MAX_BRIGHTNESS)
    }

    /// Set the chain with an explicit APA102 brightness. Other types ignore it.
    pub fn set_with_brightness(&mut self, colors: &[Rgb], brightness: u8) -> Result<()> {
        let mut data = Vec::with_capacity(colors.len() * self.led_type.bytes_per_led());
        for color in colors {
            data.extend_from_slice(&self.led_type.encode(*color, brightness));
        }
        self.write(&data)
    }

    /// Set every LED in a chain of `count` to one colour.
    pub fn fill(&mut self, count: usize, color: Rgb) -> Result<()> {
        self.set(&vec![color; count])
    }

    /// Turn `count` LEDs off.
    pub fn clear(&mut self, count: usize) -> Result<()> {
        self.fill(count, Rgb::BLACK)
    }

    /// Set a WS2812 RGBW pixel chain. RGBW is a WS2812 variant only.
    pub fn set_rgbw(&mut self, pixels: &[(Rgb, u8)]) -> Result<()> {
        if self.led_type != LedType::Ws2812 {
            return Err(Error::Device(format!(
                "RGBW is only supported for WS2812, not {:?}",
                self.led_type
            )));
        }
        let mut data = Vec::with_capacity(pixels.len() * 4);
        for (color, white) in pixels {
            data.extend_from_slice(&[color.g, color.r, color.b, *white]);
        }
        self.write(&data)
    }

    /// Write already-encoded pixel bytes.
    ///
    /// Framing is applied: for WS2812 and the on-board chain that is the reset
    /// pulse, and for APA102 the start and end frames.
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.bp.led_exchange(data, true, true)
    }

    /// Write without framing, for building one update from several calls.
    ///
    /// Only the first write should carry `start` and only the last `stop`, or
    /// the chain latches a partial update.
    pub fn write_framed(&mut self, data: &[u8], start: bool, stop: bool) -> Result<()> {
        self.bp.led_exchange(data, start, stop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Getting these orders wrong yields wrong colours rather than an error,
    /// so pin every one of them down.
    #[test]
    fn each_type_encodes_in_its_own_byte_order() {
        let c = Rgb::new(0x11, 0x22, 0x33); // r, g, b

        assert_eq!(LedType::Ws2812.encode(c, 31), vec![0x22, 0x11, 0x33]);
        assert_eq!(LedType::Onboard.encode(c, 31), vec![0x11, 0x22, 0x33]);
        assert_eq!(
            LedType::Apa102.encode(c, 31),
            vec![0xFF, 0x33, 0x22, 0x11],
            "APA102 is brightness then B, G, R"
        );
    }

    #[test]
    fn apa102_brightness_occupies_the_low_five_bits() {
        let c = Rgb::BLACK;
        assert_eq!(LedType::Apa102.encode(c, 0)[0], 0xE0);
        assert_eq!(LedType::Apa102.encode(c, 1)[0], 0xE1);
        assert_eq!(LedType::Apa102.encode(c, 31)[0], 0xFF);
        // Anything wider is masked rather than corrupting the high bits.
        assert_eq!(LedType::Apa102.encode(c, 255)[0], 0xFF);
        assert_eq!(LedType::Apa102.encode(c, 32)[0], 0xE0);
    }

    #[test]
    fn brightness_is_ignored_by_the_three_byte_types() {
        let c = Rgb::new(1, 2, 3);
        for t in [LedType::Ws2812, LedType::Onboard] {
            assert_eq!(t.encode(c, 0), t.encode(c, 31));
            assert_eq!(t.encode(c, 0).len(), 3);
        }
    }

    #[test]
    fn submode_values_match_the_protocol() {
        assert_eq!(LedType::Ws2812.submode(), 0);
        assert_eq!(LedType::Apa102.submode(), 1);
        assert_eq!(LedType::Onboard.submode(), 2);
    }

    #[test]
    fn bytes_per_led_matches_the_encoding_length() {
        for t in [LedType::Ws2812, LedType::Apa102, LedType::Onboard] {
            assert_eq!(t.bytes_per_led(), t.encode(Rgb::WHITE, 31).len());
        }
    }

    #[test]
    fn from_hex_matches_the_led_color_convention() {
        assert_eq!(Rgb::from_hex(0xFF0000), Rgb::RED);
        assert_eq!(Rgb::from_hex(0x00FF00), Rgb::GREEN);
        assert_eq!(Rgb::from_hex(0x0000FF), Rgb::BLUE);
        assert_eq!(Rgb::from_hex(0x112233), Rgb::new(0x11, 0x22, 0x33));
    }
}
