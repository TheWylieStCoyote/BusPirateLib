//! Rendering. Reads only from [`App`]; never touches the device.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::app::{App, Panel};

pub fn draw(frame: &mut Frame, app: &App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    draw_header(frame, header, app);
    draw_body(frame, body, app);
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
        let waiting = if app.error.is_some() {
            "no reading"
        } else {
            "waiting for the first reading..."
        };
        frame.render_widget(Paragraph::new(waiting).block(block), area);
        return;
    };
    let s = &snapshot.status;

    let firmware = Line::from(vec![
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
    ]);

    // The supply is the one field worth colouring even before general colour
    // support: a live rail is the thing you most want to notice.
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

    let power = Line::from(vec![
        dim("supply "),
        supply,
        dim("   pull-ups "),
        Span::raw(if s.pullup_enabled { "on" } else { "off" }),
        dim("   pins "),
        Span::raw(pin_glyphs(s.io_direction, s.io_value)),
    ]);

    let adc = Line::from(vec![
        dim("adc "),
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
        Paragraph::new(vec![firmware, power, adc]).block(block),
        area,
    );
}

/// Filled = driven high, hollow = driven low, half = input. Reading a bit
/// pattern off eight characters is faster than off two hex bytes.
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
        .collect()
}

fn draw_body(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {} ", app.panel.title()));

    let text = match app.panel {
        // Each of these is a build-order step that has not been taken yet.
        // Naming what is missing beats an empty box that looks broken.
        Panel::Pins => "Pins and ADC controls: build order step 2.",
        Panel::I2c => "I2C scan grid: build order step 3.",
        Panel::Uart => "UART terminal: build order step 4.",
        Panel::Log => "Log capture: build order step 5.",
    };

    let mut lines = vec![Line::from(dim(text))];
    if let Some(error) = &app.error {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("last error: {error}"),
            Style::default().fg(Color::Red),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    let mut spans = Vec::new();
    for (index, panel) in Panel::ALL.iter().enumerate() {
        let label = format!(" [{}]{} ", index + 1, panel.title().to_lowercase());
        spans.push(if *panel == app.panel {
            Span::styled(label, Style::default().add_modifier(Modifier::REVERSED))
        } else {
            dim_owned(label)
        });
    }
    spans.push(dim("  [q]uit"));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn dim(text: &str) -> Span<'_> {
    Span::styled(text, Style::default().fg(Color::DarkGray))
}

fn dim_owned(text: String) -> Span<'static> {
    Span::styled(text, Style::default().fg(Color::DarkGray))
}
