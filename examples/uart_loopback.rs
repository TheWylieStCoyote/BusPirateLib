//! Verify UART receive against a physical loopback.
//!
//! **Wiring: a jumper from IO4 (TX) to IO5 (RX).** Nothing else.
//!
//! Usage: `cargo run --example uart_loopback -- /dev/ttyACM2`
//!
//! A spurious leading `0x00` sometimes appears before the real data. It turned
//! up on four consecutive runs and then on none of the next ten, so if you see
//! one it is not your wiring — and if you do not, that does not mean it is
//! gone. It has only been seen on the unsolicited path.
//!
//! This exists because `Uart::monitor` cannot be tested any other way. It
//! listens for data the device pushes on its own, so verifying it needs
//! something transmitting into RX, and a loopback is the only source that needs
//! no second device.
//!
//! # The supply must be on
//!
//! The IO pins run through direction buffers powered from Vout. With the supply
//! off, TX cannot drive the pin and the loopback silently does nothing — reads
//! fail with `Protocol request failed`, which is the firmware's way of saying
//! its receive timeout expired. This example enables the supply first for that
//! reason, and puts it back afterwards.

use std::time::Duration;

use buspiratelib::{BusPirate, uart::UartConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::init();

    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/dev/ttyACM2".to_string());

    let mut bp = BusPirate::open(&path)?;

    // Recorded before anything is switched on, so it can be put back.
    let previous = bp.power().measure()?;
    bp.power().enable(3300, 300)?;
    std::thread::sleep(Duration::from_millis(200));

    let result = run(&mut bp);

    if !previous.enabled {
        let _ = bp.power().disable();
    }
    result
}

fn run(bp: &mut BusPirate) -> Result<(), Box<dyn std::error::Error>> {
    // A second per byte, which is what the firmware allows itself.
    bp.set_timeout(Duration::from_secs(10))?;
    let mut uart = bp.uart(UartConfig::default())?;

    // 1. Solicited: transmit and read the same bytes back in one transaction.
    let sent = b"LOOPBACK";
    let mut got = [0u8; 8];
    uart.write_read(sent, &mut got)?;
    println!(
        "write_read  sent {:?}  got {:?}  {}",
        String::from_utf8_lossy(sent),
        String::from_utf8_lossy(&got),
        if &got == sent { "MATCH" } else { "DIFFERENT" }
    );

    // 2. Unsolicited: transmit, then send nothing and listen. The firmware
    //    pushes received bytes on its own, but only while no request is
    //    outstanding — which is why `monitor` must stay silent to hear them.
    uart.write(b"ASYNC PUSH\r\n")?;
    println!("wrote 12 bytes, now listening without sending...");

    let mut total = 0;
    for _ in 0..10 {
        for frame in uart.monitor(Duration::from_millis(200))? {
            total += frame.len();
            println!(
                "  pushed {} bytes: {:?}",
                frame.len(),
                String::from_utf8_lossy(&frame)
            );
        }
    }

    if total == 0 {
        println!("  nothing pushed — the device did not send unsolicited data");
    } else {
        println!("  {total} bytes arrived unsolicited");
    }
    Ok(())
}
