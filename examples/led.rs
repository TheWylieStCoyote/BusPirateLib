//! Drive addressable LEDs.
//!
//! Defaults to the Bus Pirate's own RGB LED, so it works with nothing attached.
//! Pass `ws2812 <count>` to drive an external strip on IO0 instead.
//!
//! Usage:
//!   cargo run --example led                     # on-board RGB LED
//!   cargo run --example led -- ws2812 8         # 8-pixel WS2812 strip on IO0
//!   cargo run --example led -- /dev/ttyACM2

use std::{thread::sleep, time::Duration};

use buspiratelib::{
    BusPirate,
    led::{LedType, Rgb},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port = args
        .iter()
        .find(|a| a.starts_with('/'))
        .cloned()
        .map(Ok)
        .unwrap_or_else(BusPirate::find)?;

    let external = args.iter().any(|a| a.eq_ignore_ascii_case("ws2812"));
    let count: usize = args
        .iter()
        .find_map(|a| a.parse().ok())
        .unwrap_or(if external { 8 } else { 1 });

    let led_type = if external {
        LedType::Ws2812
    } else {
        // The on-board type is a single RGB LED, whatever `led_count` says.
        LedType::Onboard
    };

    let mut bp = BusPirate::open_checked(&port)?;
    let mut led = bp.led(led_type)?;
    println!("{led_type:?}, {count} pixel(s)");

    for (name, color) in [
        ("red", Rgb::RED),
        ("green", Rgb::GREEN),
        ("blue", Rgb::BLUE),
        ("white", Rgb::WHITE),
    ] {
        println!("  {name}");
        led.fill(count, color)?;
        sleep(Duration::from_millis(500));
    }

    // A gradient makes a wrong byte order obvious on a strip.
    if count > 1 {
        println!("  gradient");
        let ramp: Vec<Rgb> = (0..count)
            .map(|i| {
                let x = (i * 255 / (count - 1)) as u8;
                Rgb::new(x, 0, 255 - x)
            })
            .collect();
        led.set(&ramp)?;
        sleep(Duration::from_millis(1500));
    }

    println!("  off");
    led.clear(count)?;
    Ok(())
}
