//! Rendering. Reads only from [`App`]; never touches the device.

use buspiratelib::safety;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line as TLine, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::{App, Panel};

pub fn draw(frame: &mut Frame, app: &App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(5),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    draw_header(frame, header, app);
    match app.panel {
        Panel::Pins => draw_pins(frame, body, app),
        Panel::I2c => draw_i2c(frame, body, app),
        Panel::Spi => draw_spi(frame, body, app),
        Panel::OneWire => draw_onewire(frame, body, app),
        Panel::Uart => draw_uart(frame, body, app),
        Panel::Log => draw_log(frame, body, app),
    }
    draw_footer(frame, footer, app);
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let title = format!(
        " {} {} ",
        app.target.product.as_deref().unwrap_or("Bus Pirate"),
        app.target.port
    );
    let block = Block::default().borders(Borders::ALL).title(title);

    let Some(snapshot) = &app.snapshot else {
        frame.render_widget(
            Paragraph::new("waiting for the first reading...").block(block),
            area,
        );
        return;
    };
    let s = &snapshot.status;

    let mut first = vec![
        dim("firmware "),
        Span::raw(s.firmware_git_hash.as_deref().unwrap_or("?").to_string()),
        dim("  BPIO "),
        Span::raw(format!("{}.{}", s.bpio_version.0, s.bpio_version.1)),
        dim("  mode "),
        Span::raw(s.mode_current.as_deref().unwrap_or("-").to_string()),
        dim("  poll "),
        Span::raw(format!(
            "{:.1}ms",
            snapshot.round_trip.as_secs_f64() * 1000.0
        )),
    ];
    if app.busy {
        first.push(Span::styled(
            "  working...",
            Style::default().fg(Color::Cyan),
        ));
    }

    // The supply is the one field worth colouring: a live rail is the thing you
    // most want to notice from across the room.
    let supply = if s.psu.enabled {
        Span::styled(
            format!(
                "{:.2}V {}mA",
                s.psu.measured_mv as f64 / 1000.0,
                s.psu.measured_ma
            ),
            Style::default().fg(Color::Yellow),
        )
    } else {
        Span::styled("off", Style::default().fg(Color::DarkGray))
    };

    let mut power = vec![
        dim("supply "),
        supply,
        dim("   pull-ups "),
        Span::raw(if s.pullup_enabled { "on" } else { "off" }),
    ];
    if s.psu.current_error {
        power.push(Span::styled(
            "   CURRENT LIMIT TRIPPED",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ));
    }

    let pins = TLine::from(vec![
        dim("pins "),
        Span::raw(pin_glyphs(s.io_direction, s.io_value)),
        dim("   (IO0 leftmost)"),
    ]);

    let adc = TLine::from(vec![
        dim("adc  "),
        Span::raw(
            s.adc_mv
                .iter()
                .map(|mv| format!("{:.2}", *mv as f64 / 1000.0))
                .collect::<Vec<_>>()
                .join(" "),
        ),
        dim(" V"),
    ]);

    frame.render_widget(
        Paragraph::new(vec![TLine::from(first), TLine::from(power), pins, adc]).block(block),
        area,
    );
}

/// Filled = driven high, hollow = driven low, half = input reading high.
/// Eight glyphs are quicker to read than two hex bytes.
fn pin_glyphs(direction: u8, value: u8) -> String {
    (0..8)
        .map(|pin| {
            let bit = 1 << pin;
            match (direction & bit != 0, value & bit != 0) {
                (true, true) => '●',
                (true, false) => '○',
                (false, true) => '◐',
                (false, false) => '◌',
            }
        })
        .collect::<String>()
}

fn draw_pins(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default().borders(Borders::ALL).title(" Pins ");
    let Some(snapshot) = &app.snapshot else {
        frame.render_widget(Paragraph::new("waiting...").block(block), area);
        return;
    };
    let s = &snapshot.status;

    let mut lines = Vec::new();
    for pin in 0..safety::PIN_COUNT {
        let bit = 1 << pin;
        let output = s.io_direction & bit != 0;
        let high = s.io_value & bit != 0;
        let mv = s.adc_mv.get(pin as usize).copied().unwrap_or(0);

        let selected = pin == app.selected_pin;
        let marker = if selected { "> " } else { "  " };
        let style = if selected {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };

        // A bar rather than only a number: the useful question is usually
        // "roughly what voltage", and 3.3 V rails are recognisable by shape.
        let filled = ((mv as f64 / 3300.0) * 20.0).round().clamp(0.0, 20.0) as usize;
        let bar: String = "█".repeat(filled) + &"·".repeat(20 - filled);

        lines.push(TLine::from(vec![
            Span::styled(
                format!(
                    "{marker}IO{pin}  {:<6}  {}  {:>5.3} V  ",
                    if output { "output" } else { "input" },
                    if output {
                        if high { "high" } else { "low " }
                    } else if high {
                        "high"
                    } else {
                        "low "
                    },
                    mv as f64 / 1000.0
                ),
                style,
            ),
            dim_owned(bar),
        ]));
    }

    lines.push(TLine::from(""));
    lines.push(TLine::from(dim(
        "up/down select   h drive high   l drive low   i release to input",
    )));
    lines.push(TLine::from(dim(
        "p supply on (prompts for mV)   o supply off   u toggle pull-ups",
    )));
    // Measured, and surprising enough to be worth stating where it is read.
    lines.push(TLine::from(dim(
        "a driven-low pin reads about 25 mV, a floating one 60-75 mV",
    )));
    if !app.supply_on() {
        // Measured: driving IO2 high reads 3.319 V with the supply on and
        // 0.070 V without. The pin reports itself as an output either way, so
        // without this the panel contradicts the ADC beside it.
        lines.push(TLine::from(Span::styled(
            " ! the supply is off, so a driven pin will not actually move: \
             the IO buffers are unpowered",
            Style::default().fg(Color::Red),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_i2c(frame: &mut Frame, area: Rect, app: &App) {
    // The grid only earns its space once a scan has run.
    let grid_rows = if app.i2c.found.is_some() { 12 } else { 7 };
    let warn = u16::from(!app.pullups_on());
    let [grid_area, history_area, warn_area, input_area, help_area] = Layout::vertical([
        Constraint::Length(grid_rows),
        Constraint::Min(2),
        Constraint::Length(warn),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(area);

    let mut lines = Vec::new();
    match &app.i2c.found {
        None => {
            lines.push(TLine::from(dim("s scan   P scan with supply and pull-ups")));
            lines.push(TLine::from(""));
            lines.push(TLine::from(dim(
                "Then pick an address with up/down and type hex to talk to it.",
            )));
            lines.push(TLine::from(dim(
                "Enter writes those bytes and reads back — the register read",
            )));
            lines.push(TLine::from(dim("that nearly every I2C part expects.")));
        }
        Some(found) => {
            lines.push(TLine::from(dim(
                "     0  1  2  3  4  5  6  7  8  9  a  b  c  d  e  f",
            )));
            for row in 0..8u8 {
                let mut spans = vec![dim_owned(format!(" {:02x}  ", row * 16))];
                for col in 0..16u8 {
                    let address = row * 16 + col;
                    // 0x00-0x07 and 0x78-0x7f are reserved and never probed.
                    if !(0x08..=0x77).contains(&address) {
                        spans.push(dim("   "));
                    } else if found.contains(&address) {
                        let style = if address == app.i2c.address {
                            Style::default()
                                .fg(Color::Black)
                                .bg(Color::Green)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                                .fg(Color::Green)
                                .add_modifier(Modifier::BOLD)
                        };
                        spans.push(Span::styled(format!("{address:02x} "), style));
                    } else if address == app.i2c.address {
                        spans.push(Span::styled(
                            format!("{address:02x} "),
                            Style::default().add_modifier(Modifier::REVERSED),
                        ));
                    } else {
                        spans.push(dim(" . "));
                    }
                }
                lines.push(TLine::from(spans));
            }

            if safety::looks_floating(found.len()) {
                // The single most misleading result this hardware produces.
                lines.push(TLine::from(Span::styled(
                    format!(
                        "{} addresses answered: the bus looks unpowered. With no pull-ups \
                         SDA floats and every address appears to acknowledge. Press P.",
                        found.len()
                    ),
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )));
            } else if found.is_empty() {
                lines.push(TLine::from(dim(
                    "nothing responded. If the bus is unpowered, press P.",
                )));
            } else {
                lines.push(TLine::from(format!("{} device(s) found", found.len())));
            }
        }
    }

    frame.render_widget(
        Paragraph::new(lines).block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" I2C — talking to 0x{:02x} ", app.i2c.address)),
        ),
        grid_area,
    );

    let rows = history_area.height as usize;
    let history: Vec<TLine> = app
        .i2c
        .history
        .iter()
        .rev()
        .take(rows)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|line| {
            let (prefix, colour) = if line.sent {
                ("> ", Color::Cyan)
            } else {
                ("< ", Color::Green)
            };
            TLine::from(Span::styled(
                format!("{prefix}{}", line.text),
                Style::default().fg(colour),
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(history), history_area);

    if warn == 1 {
        // I2C is open drain like 1-Wire; without pull-ups nothing works and the
        // scan lies rather than failing.
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                " ! pull-ups are off — I2C needs them; a scan will report every address",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ))),
            warn_area,
        );
    }

    frame.render_widget(
        Paragraph::new(format!("{}_", app.i2c.input)).block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!(" send to 0x{:02x} (hex) ", app.i2c.address)),
        ),
        input_area,
    );

    frame.render_widget(
        Paragraph::new(dim(
            "enter write+read   ^R read only   ^N read len   up/down address   s scan   P powered scan   ^L clear",
        )),
        help_area,
    );
}

fn draw_spi(frame: &mut Frame, area: Rect, app: &App) {
    let warn = u16::from(app.spi.connected && !app.supply_on());
    let [history_area, warn_area, input_area, help_area] = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(warn),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(area);

    let title = format!(
        " SPI {} Hz  mode {}  {}{} ",
        app.spi.speed_hz,
        app.spi.mode,
        if app.spi.duplex {
            "full duplex".to_string()
        } else {
            format!("write then read {}", app.spi.read_length)
        },
        if app.spi.connected {
            ""
        } else {
            "  (not connected)"
        }
    );

    let rows = history_area.height.saturating_sub(2) as usize;
    let lines: Vec<TLine> = app
        .spi
        .history
        .iter()
        .rev()
        .take(rows)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|line| {
            let (prefix, colour) = if line.sent {
                ("> ", Color::Cyan)
            } else {
                ("< ", Color::Green)
            };
            TLine::from(Span::styled(
                format!("{prefix}{}", line.text),
                Style::default().fg(colour),
            ))
        })
        .collect();

    let body = if lines.is_empty() {
        vec![
            TLine::from(dim(
                "type hex and press enter. SPI has nothing to discover —",
            )),
            TLine::from(dim(
                "no addresses to scan, no unsolicited data — so this is a",
            )),
            TLine::from(dim(
                "transfer console. ^J sends 9f, the near-universal flash",
            )),
            TLine::from(dim("JEDEC ID probe.")),
        ]
    } else {
        lines
    };

    frame.render_widget(
        Paragraph::new(body)
            .block(Block::default().borders(Borders::ALL).title(title))
            .wrap(Wrap { trim: false }),
        history_area,
    );

    if warn == 1 {
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                " ! the supply is off, so nothing will be clocked: the IO buffers are unpowered",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ))),
            warn_area,
        );
    }

    frame.render_widget(
        Paragraph::new(format!("{}_", app.spi.input))
            .block(Block::default().borders(Borders::ALL).title(" send (hex) ")),
        input_area,
    );

    let help = if app.spi.connected {
        "enter transfer   ^D duplex   ^R read len   ^M mode   ^S speed   ^J jedec   ^L clear"
    } else {
        "press enter to connect   ^M mode   ^S speed   tab panel   ^C quit"
    };
    frame.render_widget(Paragraph::new(dim(help)), help_area);
}

fn draw_onewire(frame: &mut Frame, area: Rect, app: &App) {
    // The pull-up warning matters more here than anywhere: without it the bus
    // does not report "no device", it reports a device that is not there.
    let warn = u16::from(app.onewire.connected && !app.pullups_on());
    let [history_area, warn_area, input_area, help_area] = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(warn),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(area);

    let title = format!(
        " 1-Wire on IO0  read {} bytes{} ",
        app.onewire.read_length,
        if app.onewire.connected {
            ""
        } else {
            "  (not connected)"
        }
    );

    let rows = history_area.height.saturating_sub(2) as usize;
    let lines: Vec<TLine> = app
        .onewire
        .history
        .iter()
        .rev()
        .take(rows)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|line| {
            let (prefix, colour) = if line.sent {
                ("> ", Color::Cyan)
            } else {
                ("< ", Color::Green)
            };
            TLine::from(Span::styled(
                format!("{prefix}{}", line.text),
                Style::default().fg(colour),
            ))
        })
        .collect();

    let body = if lines.is_empty() {
        vec![
            TLine::from(dim("^R reset and report presence.  ^O read the ROM code.")),
            TLine::from(dim(
                "Or type hex and press enter to reset, write, then read.",
            )),
            TLine::from(""),
            // Worth saying up front: someone will look for a scan key.
            TLine::from(dim(
                "There is no device search. The firmware implements the ROM",
            )),
            TLine::from(dim(
                "search, but only as a terminal command — BPIO2 offers whole",
            )),
            TLine::from(dim(
                "bytes, and the search needs bit-level control. So one device",
            )),
            TLine::from(dim("at a time, or SKIP ROM to address them all at once.")),
        ]
    } else {
        lines
    };

    frame.render_widget(
        Paragraph::new(body)
            .block(Block::default().borders(Borders::ALL).title(title))
            .wrap(Wrap { trim: false }),
        history_area,
    );

    if warn == 1 {
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                format!(" ! {}", safety::ONEWIRE_NEEDS_PULLUP),
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ))),
            warn_area,
        );
    }

    frame.render_widget(
        Paragraph::new(format!("{}_", app.onewire.input))
            .block(Block::default().borders(Borders::ALL).title(" send (hex) ")),
        input_area,
    );

    let help = if app.onewire.connected {
        "enter transfer   ^R reset   ^O read rom   ^K skip rom   ^N read len   ^L clear"
    } else {
        "press enter to connect   tab panel   ^C quit"
    };
    frame.render_widget(Paragraph::new(dim(help)), help_area);
}

fn draw_uart(frame: &mut Frame, area: Rect, app: &App) {
    let warn = if app.uart.connected && !app.supply_on() {
        1
    } else {
        0
    };
    let [scroll_area, warn_area, input_area, help_area] = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(warn),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(area);

    let title = format!(
        " UART {} 8N1{} ",
        app.uart.baud,
        if app.uart.connected {
            ""
        } else {
            "  (not connected)"
        }
    );

    // Only the tail fits, and the tail is what matters in a terminal.
    let rows = scroll_area.height.saturating_sub(2) as usize;
    let lines: Vec<TLine> = app
        .uart
        .scrollback
        .iter()
        .rev()
        .take(rows)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|line| {
            if line.sent {
                TLine::from(Span::styled(
                    format!("> {}", line.text),
                    Style::default().fg(Color::Cyan),
                ))
            } else {
                TLine::from(line.text.clone())
            }
        })
        .collect();

    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::default().borders(Borders::ALL).title(title))
            .wrap(Wrap { trim: false }),
        scroll_area,
    );

    if warn == 1 {
        // Measured with a jumper from IO4 to IO5: supply off, nothing ever
        // arrives. Silent, and identical to a broken connection.
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                format!(" ! {}", safety::UART_NEEDS_SUPPLY),
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ))),
            warn_area,
        );
    }

    frame.render_widget(
        Paragraph::new(format!("{}_", app.uart.input))
            .block(Block::default().borders(Borders::ALL).title(" send ")),
        input_area,
    );

    let help = if app.uart.connected {
        "enter send   ^H hex/text   ^B baud   ^L clear   tab panel   ^C quit"
    } else {
        "press enter to connect   ^B baud   tab panel   ^C quit"
    };
    frame.render_widget(Paragraph::new(dim(help)), help_area);
}

fn draw_log(frame: &mut Frame, area: Rect, app: &App) {
    let rows = area.height.saturating_sub(2) as usize;
    let lines = app.log.with_lines(|entries| {
        entries
            .iter()
            .rev()
            .take(rows)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|entry| {
                let colour = match entry.level {
                    log::Level::Error => Color::Red,
                    log::Level::Warn => Color::Yellow,
                    log::Level::Info => Color::White,
                    _ => Color::DarkGray,
                };
                TLine::from(vec![
                    Span::styled(
                        format!("{:<5} ", entry.level.as_str().to_lowercase()),
                        Style::default().fg(colour),
                    ),
                    Span::raw(entry.message.clone()),
                ])
            })
            .collect::<Vec<_>>()
    });

    let body = if lines.is_empty() {
        vec![TLine::from(dim(
            "nothing yet. Actions appear here; -v adds request detail, -vv full frame dumps.",
        ))]
    } else {
        lines
    };

    frame.render_widget(
        Paragraph::new(body).block(Block::default().borders(Borders::ALL).title(" Log ")),
        area,
    );
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    if let Some(prompt) = &app.prompt {
        frame.render_widget(
            Paragraph::new(TLine::from(vec![
                Span::styled(
                    format!(" {} ", prompt.label),
                    Style::default().add_modifier(Modifier::REVERSED),
                ),
                Span::raw(format!(" {}_", prompt.input)),
                dim("   enter confirm   esc cancel"),
            ])),
            area,
        );
        return;
    }

    // Ahead of `error`: a complaint about what was just typed is more use than
    // a device error the user has probably already seen.
    if let Some(alert) = &app.alert {
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                format!(" {alert}"),
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ))),
            area,
        );
        return;
    }

    if let Some(error) = &app.error {
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(Color::Red),
            ))),
            area,
        );
        return;
    }

    if app.device_stopped {
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                " the device thread has stopped; press q to exit",
                Style::default().fg(Color::Red),
            ))),
            area,
        );
        return;
    }

    if let Some(note) = &app.note {
        frame.render_widget(
            Paragraph::new(TLine::from(Span::styled(
                format!(" {note}"),
                Style::default().fg(Color::Green),
            ))),
            area,
        );
        return;
    }

    let mut spans = Vec::new();
    for (index, panel) in Panel::ALL.iter().enumerate() {
        let label = format!(" {}:{} ", index + 1, panel.title());
        spans.push(if *panel == app.panel {
            Span::styled(label, Style::default().add_modifier(Modifier::REVERSED))
        } else {
            dim_owned(label)
        });
    }
    // The UART panel eats printable keys, so tab is the escape hatch that
    // always works. Saying so is cheaper than a user getting stuck.
    spans.push(dim("  tab next   ^C quit"));
    frame.render_widget(Paragraph::new(TLine::from(spans)), area);
}

fn dim(text: &str) -> Span<'_> {
    Span::styled(text, Style::default().fg(Color::DarkGray))
}

fn dim_owned(text: String) -> Span<'static> {
    Span::styled(text, Style::default().fg(Color::DarkGray))
}
