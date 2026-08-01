//! Rendering, kept apart from the commands so `--json` cannot leak prose into
//! stdout and every command gets both formats for free.

use buspiratelib::{Status, device::DeviceInfo};
use serde_json::{Value, json};

pub struct Output {
    json: bool,
}

impl Output {
    pub fn new(json: bool) -> Self {
        Self { json }
    }

    fn emit(&self, value: Value) {
        println!(
            "{}",
            serde_json::to_string_pretty(&value).expect("serialisable")
        );
    }

    /// Errors go to stderr, as JSON when `--json` is set so a script never has
    /// to parse prose.
    pub fn error(&self, message: &str) {
        if self.json {
            eprintln!("{}", json!({ "error": message }));
        } else {
            eprintln!("error: {message}");
        }
    }

    pub fn note(&self, message: &str) {
        if self.json {
            self.emit(json!({ "note": message }));
        } else {
            println!("{message}");
        }
    }

    pub fn devices(&self, devices: &[DeviceInfo]) {
        if self.json {
            self.emit(json!({
                "devices": devices.iter().map(|d| json!({
                    "port": d.port,
                    "usb_serial": d.usb_serial,
                    "product": d.product,
                })).collect::<Vec<_>>()
            }));
            return;
        }

        if devices.is_empty() {
            println!("no Bus Pirate found");
            return;
        }

        for d in devices {
            println!(
                "{:16} {}",
                d.port,
                d.product.as_deref().unwrap_or("Bus Pirate")
            );
        }

        // Saying nothing here would imply the listing distinguishes devices.
        if devices.len() > 1 {
            println!(
                "\nnote: these cannot be told apart by serial — the Bus Pirate reports a\n\
                 constant USB serial and BPIO2 carries none. Identity is effectively\n\
                 which USB socket each is plugged into."
            );
        }
    }

    pub fn status(&self, s: &Status) {
        if self.json {
            self.emit(json!({
                "hardware": format!("{}.{}", s.hardware_version.0, s.hardware_version.1),
                "bpio": format!("{}.{}", s.bpio_version.0, s.bpio_version.1),
                "firmware": { "hash": s.firmware_git_hash, "date": s.firmware_date },
                "mode": s.mode_current,
                "modes_available": s.modes_available,
                "pin_labels": s.mode_pin_labels,
                "limits": { "max_write": s.mode_max_write, "max_read": s.mode_max_read,
                            "max_packet": s.mode_max_packet_size },
                "psu": { "enabled": s.psu.enabled, "set_mv": s.psu.set_mv,
                         "set_ma": s.psu.set_ma, "measured_mv": s.psu.measured_mv,
                         "measured_ma": s.psu.measured_ma,
                         "current_error": s.psu.current_error },
                "pullups": s.pullup_enabled,
                "pins": { "direction": s.io_direction, "value": s.io_value },
                "adc_mv": s.adc_mv,
                "disk": { "used_mb": s.disk_used_mb, "size_mb": s.disk_size_mb },
                "leds": s.led_count,
            }));
            return;
        }

        println!(
            "device     Bus Pirate {} rev {}",
            s.hardware_version.0, s.hardware_version.1
        );
        println!(
            "firmware   {}  ({})   BPIO {}.{}",
            s.firmware_git_hash.as_deref().unwrap_or("?"),
            s.firmware_date.as_deref().unwrap_or("?"),
            s.bpio_version.0,
            s.bpio_version.1
        );
        println!("mode       {}", s.mode_current.as_deref().unwrap_or("?"));
        if s.psu.enabled {
            println!(
                "supply     on   {:.3} V  {} mA  (set {} mV){}",
                s.psu.measured_mv as f32 / 1000.0,
                s.psu.measured_ma,
                s.psu.set_mv,
                if s.psu.current_error {
                    "  CURRENT LIMIT TRIPPED"
                } else {
                    ""
                }
            );
        } else {
            println!("supply     off");
        }
        println!("pull-ups   {}", if s.pullup_enabled { "on" } else { "off" });
        println!(
            "pins       dir 0b{:08b}   val 0b{:08b}",
            s.io_direction, s.io_value
        );
        println!(
            "adc        {}  V",
            s.adc_mv
                .iter()
                .map(|mv| format!("{:.3}", *mv as f32 / 1000.0))
                .collect::<Vec<_>>()
                .join("  ")
        );
        println!(
            "limits     write {}   read {}   packet {}",
            s.mode_max_write, s.mode_max_read, s.mode_max_packet_size
        );
        println!(
            "disk       {:.2} / {:.2} MB",
            s.disk_used_mb, s.disk_size_mb
        );
    }

    pub fn modes(&self, s: &Status, usable: &[String], rejected: &[String]) {
        if self.json {
            self.emit(json!({
                "firmware": s.firmware_git_hash,
                "bpio": format!("{}.{}", s.bpio_version.0, s.bpio_version.1),
                "enterable": usable,
                "rejected": rejected,
            }));
            return;
        }

        println!(
            "firmware {}   BPIO {}.{}\n",
            s.firmware_git_hash.as_deref().unwrap_or("?"),
            s.bpio_version.0,
            s.bpio_version.1
        );
        println!("  ok   {}", usable.join("  "));
        if !rejected.is_empty() {
            println!("  no   {}", rejected.join("  "));
            println!(
                "\n{} of {} advertised modes are refused by this firmware.\n\
                 Which ones work changes between builds, so re-run after updating.",
                rejected.len(),
                s.modes_available.len()
            );
        }
    }
}

impl Output {
    pub fn warn(&self, message: &str) {
        if self.json {
            eprintln!("{}", json!({ "warning": message }));
        } else {
            eprintln!("warning: {message}");
        }
    }

    pub fn psu(&self, psu: &buspiratelib::power::PsuStatus) {
        if self.json {
            self.emit(json!({
                "enabled": psu.enabled,
                "set_mv": psu.set_mv,
                "set_ma": psu.set_ma,
                "measured_mv": psu.measured_mv,
                "measured_ma": psu.measured_ma,
                "current_error": psu.current_error,
            }));
            return;
        }

        if psu.enabled {
            println!(
                "supply on    {:.3} V   {} mA   (set {} mV, limit {} mA)",
                psu.measured_mv as f32 / 1000.0,
                psu.measured_ma,
                psu.set_mv,
                psu.set_ma
            );
        } else {
            println!(
                "supply off   {:.3} V residual",
                psu.measured_mv as f32 / 1000.0
            );
        }
        if psu.current_error {
            println!("CURRENT LIMIT TRIPPED");
        }
    }

    pub fn pins(&self, s: &buspiratelib::logic::PinState) {
        if self.json {
            self.emit(json!({
                "direction": s.direction,
                "value": s.value,
                "adc_mv": s.adc_mv,
            }));
            return;
        }

        println!("     IO7 IO6 IO5 IO4 IO3 IO2 IO1 IO0");
        print!("dir ");
        for bit in (0..8).rev() {
            print!(
                "   {}",
                if s.direction & (1 << bit) != 0 {
                    "O"
                } else {
                    "i"
                }
            );
        }
        println!("      O = output, i = input");
        print!("val ");
        for bit in (0..8).rev() {
            print!("   {}", (s.value >> bit) & 1);
        }
        println!();
    }

    /// Print only what changed, with which pins moved — a wall of identical
    /// lines would bury the event.
    pub fn pin_change(&self, elapsed: std::time::Duration, previous: Option<u8>, value: u8) {
        let changed = previous.map(|p| p ^ value).unwrap_or(0xFF);

        if self.json {
            self.emit(json!({
                "t": elapsed.as_secs_f64(),
                "value": value,
                "changed_mask": changed,
            }));
            return;
        }

        let bits: String = (0..8)
            .rev()
            .map(|b| {
                if changed & (1 << b) != 0 {
                    // Mark the pins that moved.
                    if (value >> b) & 1 == 1 { '^' } else { 'v' }
                } else if (value >> b) & 1 == 1 {
                    '1'
                } else {
                    '0'
                }
            })
            .collect();
        println!("{:>8.3}s  {bits}", elapsed.as_secs_f64());
    }

    pub fn adc(&self, mv: &[u32]) {
        if self.json {
            self.emit(json!({ "adc_mv": mv }));
            return;
        }
        println!(
            "{}  V",
            mv.iter()
                .map(|v| format!("{:6.3}", *v as f32 / 1000.0))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}

impl Output {
    /// Raw bytes, with an ASCII gutter because most reads are register dumps
    /// and the printable characters are often the point.
    pub fn bytes(&self, data: &[u8]) {
        if self.json {
            self.emit(json!({
                "bytes": data,
                "hex": data.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "),
            }));
            return;
        }
        if data.is_empty() {
            println!("(no data)");
            return;
        }
        for (offset, chunk) in data.chunks(16).enumerate() {
            let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
            let ascii: String = chunk
                .iter()
                .map(|&b| {
                    if (0x20..0x7f).contains(&b) {
                        b as char
                    } else {
                        '.'
                    }
                })
                .collect();
            println!("{:04x}  {:<47}  {ascii}", offset * 16, hex.join(" "));
        }
    }

    /// Received UART data, which may arrive in fragments.
    pub fn received(&self, data: &[u8], hex: bool) {
        if self.json {
            self.emit(json!({
                "received": data,
                "text": String::from_utf8_lossy(data),
            }));
            return;
        }
        if hex {
            println!(
                "{}",
                data.iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        } else {
            print!("{}", String::from_utf8_lossy(data));
            use std::io::Write;
            let _ = std::io::stdout().flush();
        }
    }

    pub fn rom(&self, rom: &[u8; 8]) {
        if self.json {
            self.emit(json!({
                "rom": rom,
                "hex": rom.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(""),
                "family": rom[0],
            }));
            return;
        }
        println!(
            "ROM  {}   family 0x{:02x}",
            rom.iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" "),
            rom[0]
        );
    }

    /// An I2C scan, with the floating-bus case called out.
    ///
    /// Every address answering is the single most misleading result this
    /// hardware produces: with no pull-ups SDA floats and reads as an
    /// acknowledgement, so a naive tool reports 112 devices.
    pub fn i2c_scan(&self, found: &[u8], looks_floating: bool, powered: bool, pullups: bool) {
        if self.json {
            self.emit(json!({
                "found": found,
                "addresses": found.iter().map(|a| format!("0x{a:02x}")).collect::<Vec<_>>(),
                "looks_unpowered": looks_floating,
                "supply_enabled": powered,
                "pullups_enabled": pullups,
            }));
            return;
        }

        if looks_floating {
            println!(
                "{} of 112 addresses answered — the bus looks unpowered rather than busy.",
                found.len()
            );
            println!("With no supply or pull-ups, SDA floats and every address reads as an ACK.");
            if !powered || !pullups {
                println!(
                    "\nsupply {}, pull-ups {}. Try:\n  buspirate i2c scan --power",
                    if powered { "on" } else { "off" },
                    if pullups { "on" } else { "off" }
                );
            }
            return;
        }

        if found.is_empty() {
            println!("no devices responded");
            if !powered || !pullups {
                println!("(supply and pull-ups are off; try `buspirate i2c scan --power`)");
            }
            return;
        }
        for address in found {
            println!("device at 0x{address:02x}");
        }
    }
}
