//! Draws each screen into a framebuffer. Pure: same input, same picture.

use std::{collections::VecDeque, time::Duration};

use embedded_graphics::{
    mono_font::{
        MonoFont, MonoTextStyle,
        iso_8859_1::{FONT_6X10, FONT_7X13_BOLD, FONT_8X13_BOLD, FONT_10X20},
    },
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};
use serde::Deserialize;

use crate::{
    config::Config,
    framebuffer::{Framebuffer, HEIGHT, WIDTH},
    menu::Action,
    metrics::Snapshot,
};

const TEXT: Rgb565 = Rgb565::WHITE;
const DIM: Rgb565 = Rgb565::CSS_DARK_GRAY;
const TRACK: Rgb565 = Rgb565::CSS_DARK_SLATE_GRAY;
const HEADER: Rgb565 = Rgb565::CSS_MIDNIGHT_BLUE;
const GOOD: Rgb565 = Rgb565::CSS_LIME_GREEN;
const WARN: Rgb565 = Rgb565::CSS_GOLD;
const BAD: Rgb565 = Rgb565::CSS_RED;
const GRAPH: Rgb565 = Rgb565::CSS_DEEP_SKY_BLUE;

/// Fraction of an alert limit at which a value turns yellow.
const WARN_FRACTION: f32 = 0.85;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Page {
    Overview,
    System,
    Network,
    Storage,
}

impl Page {
    pub const ALL: [Self; 4] = [Self::Overview, Self::System, Self::Network, Self::Storage];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Page(Page),
    /// Lists everything that is currently wrong.
    Alerts,
    /// Flashes so the Pi can be found in the rack.
    Identify {
        lit: bool,
    },
    /// Pressing the button now will do this.
    Offer {
        action: Action,
        seconds_left: u64,
    },
    Acting(Action),
    /// Left on the panel after the daemon exits.
    Stopped,
}

pub struct View<'a> {
    pub config: &'a Config,
    pub snapshot: &'a Snapshot,
    pub alerts: &'a [String],
    /// CPU percentages, oldest first.
    pub cpu_history: &'a VecDeque<f32>,
}

/// Everything currently wrong, worded to fit one line of the alert page.
pub fn alerts(config: &Config, snapshot: &Snapshot) -> Vec<String> {
    let limits = &config.alerts;
    let mut alerts = Vec::new();
    if snapshot.under_voltage {
        alerts.push("Under-voltage".to_owned());
    }
    if let Some(celsius) = snapshot.temperature.filter(|t| *t >= limits.temperature) {
        alerts.push(format!("Hot: {}", temperature(celsius, config.fahrenheit)));
    }
    if snapshot.network.is_none() {
        alerts.push("No network".to_owned());
    }
    if let Some(percent) = snapshot
        .memory_percent
        .filter(|p| *p >= limits.memory_percent)
    {
        alerts.push(format!("Memory {percent:.0}% used"));
    }
    for disk in &snapshot.disks {
        if disk.percent >= limits.disk_percent {
            alerts.push(format!(
                "{} {:.0}% full",
                disk.mount.display(),
                disk.percent
            ));
        }
    }
    alerts
}

pub fn draw(screen: Screen, view: &View) -> Framebuffer {
    let mut canvas = Canvas(Framebuffer::default());
    match screen {
        Screen::Page(page) => {
            canvas.header(view);
            match page {
                Page::Overview => overview(&mut canvas, view),
                Page::System => system(&mut canvas, view),
                Page::Network => network(&mut canvas, view),
                Page::Storage => storage(&mut canvas, view),
            }
        }
        Screen::Alerts => {
            canvas.header(view);
            for (row, alert) in view.alerts.iter().take(4).enumerate() {
                canvas.text(alert, 4, 18 + row as i32 * 15, &FONT_8X13_BOLD, WARN);
            }
        }
        Screen::Identify { lit } => {
            let (background, text) = if lit {
                (WARN, Rgb565::BLACK)
            } else {
                (Rgb565::BLACK, WARN)
            };
            canvas.fill(0, 0, WIDTH as u32, HEIGHT as u32, background);
            canvas.centered(&view.snapshot.hostname, 20, &FONT_10X20, text);
            canvas.centered(&address(view.snapshot), 45, &FONT_8X13_BOLD, text);
        }
        Screen::Offer {
            action,
            seconds_left,
        } => {
            let (name, color) = match action {
                Action::Restart => ("RESTART", WARN),
                Action::ShutDown => ("SHUT DOWN", BAD),
            };
            canvas.centered("Press again to", 6, &FONT_8X13_BOLD, TEXT);
            canvas.fill(0, 24, WIDTH as u32, 28, color);
            canvas.centered(name, 28, &FONT_10X20, Rgb565::BLACK);
            canvas.centered(
                &format!("or wait  {seconds_left:>2}"),
                60,
                &FONT_8X13_BOLD,
                DIM,
            );
        }
        Screen::Acting(action) => {
            let text = match action {
                Action::Restart => "Restarting...",
                Action::ShutDown => "Shutting down...",
            };
            canvas.centered(&view.snapshot.hostname, 14, &FONT_10X20, TEXT);
            canvas.centered(text, 44, &FONT_8X13_BOLD, WARN);
        }
        Screen::Stopped => {
            canvas.centered(&view.snapshot.hostname, 20, &FONT_10X20, DIM);
            canvas.centered("display stopped", 45, &FONT_6X10, DIM);
        }
    }
    canvas.0
}

fn overview(canvas: &mut Canvas, view: &View) {
    let Snapshot {
        cpu_percent,
        memory_percent,
        temperature: celsius,
        disks,
        ..
    } = view.snapshot;
    let limits = &view.config.alerts;
    let percent = |value: f32| format!("{value:.0}%");

    canvas.centered(&address(view.snapshot), 16, &FONT_10X20, TEXT);
    canvas.gauge(0, 40, "CPU", *cpu_percent, percent, 100.0, 100.0);
    canvas.gauge(
        82,
        40,
        "RAM",
        *memory_percent,
        percent,
        limits.memory_percent,
        100.0,
    );
    let fahrenheit = view.config.fahrenheit;
    canvas.gauge(
        0,
        61,
        "TMP",
        *celsius,
        |value| temperature(value, fahrenheit),
        limits.temperature,
        100.0,
    );
    // Disks that cannot be read are missing from the snapshot.
    let first = view.config.disks.first();
    let disk = disks.iter().find(|disk| Some(&disk.mount) == first);
    let disk = disk.map(|disk| disk.percent);
    canvas.gauge(82, 61, "DSK", disk, percent, limits.disk_percent, 100.0);
}

fn system(canvas: &mut Canvas, view: &View) {
    let snapshot = view.snapshot;
    // Two pixels per sample, newest on the right.
    let (left, top, height) = (4, 17, 24);
    canvas.fill(left, top + height, 152, 1, TRACK);
    let skip = view.cpu_history.len().saturating_sub(76);
    let samples = view.cpu_history.iter().skip(skip);
    let first = left + 2 * (76 - samples.len() as i32);
    for (index, percent) in samples.enumerate() {
        let bar = (percent / 100.0 * height as f32).round().max(1.0) as i32;
        canvas.fill(
            first + 2 * index as i32,
            top + height - bar,
            2,
            bar as u32,
            GRAPH,
        );
    }

    let cpu = snapshot
        .cpu_percent
        .map_or("--".into(), |p| format!("{p:.0}%"));
    let heat = snapshot
        .temperature
        .map_or("--".into(), |t| temperature(t, view.config.fahrenheit));
    canvas.row(45, "CPU", &format!("{cpu}  {heat}"));
    let load = snapshot
        .load
        .map_or("--".into(), |[a, b, c]| format!("{a:.2} {b:.2} {c:.2}"));
    canvas.row(56, "Load", &load);
    let mut up = snapshot.uptime.map_or("--".into(), duration);
    if let Some(count) = snapshot.containers {
        up += &format!("  {count} ctr");
    }
    canvas.row(67, "Up", &up);
}

fn network(canvas: &mut Canvas, view: &View) {
    let Some(network) = &view.snapshot.network else {
        canvas.centered("No network", 34, &FONT_10X20, BAD);
        return;
    };
    canvas.centered(&address(view.snapshot), 16, &FONT_10X20, TEXT);
    let link = network
        .link_mbps
        .map_or("no link".into(), |mbps| format!("{mbps} Mb/s"));
    canvas.row(38, &network.interface, &link);
    for (y, label, rate) in [
        (50, "Down", network.receive_rate),
        (65, "Up", network.transmit_rate),
    ] {
        canvas.text(label, 4, y + 2, &FONT_6X10, DIM);
        let value = rate.map_or("--".into(), |r| format!("{}B/s", scaled(r)));
        canvas.right(&value, 156, y, &FONT_8X13_BOLD, GRAPH);
    }
}

fn storage(canvas: &mut Canvas, view: &View) {
    if view.snapshot.disks.is_empty() {
        canvas.centered("No disks", 34, &FONT_10X20, DIM);
    }
    for (index, disk) in view.snapshot.disks.iter().take(3).enumerate() {
        let y = 17 + index as i32 * 21;
        let size = format!("{}/{}", scaled(disk.used as f64), scaled(disk.total as f64));
        canvas.right(&size, 156, y, &FONT_6X10, TEXT);
        // Leave room for the sizes; keep the end of long paths, which tells them apart.
        let room = 25 - size.chars().count().min(24) - 1;
        let mount = disk.mount.display().to_string();
        let start = mount.chars().count().saturating_sub(room);
        let mount: String = mount.chars().skip(start).collect();
        canvas.text(&mount, 4, y, &FONT_6X10, DIM);
        let color = level(disk.percent, view.config.alerts.disk_percent);
        canvas.bar(4, y + 12, 152, 5, disk.percent / 100.0, color);
    }
}

fn address(snapshot: &Snapshot) -> String {
    match &snapshot.network {
        Some(network) => network
            .address
            .map_or("no IPv4".to_owned(), |address| address.to_string()),
        None => "no network".to_owned(),
    }
}

fn level(value: f32, limit: f32) -> Rgb565 {
    if value >= limit {
        BAD
    } else if value >= limit * WARN_FRACTION {
        WARN
    } else {
        GOOD
    }
}

fn temperature(celsius: f32, fahrenheit: bool) -> String {
    if fahrenheit {
        format!("{:.0}°F", celsius * 1.8 + 32.0)
    } else {
        format!("{celsius:.0}°C")
    }
}

/// "82d 19h", "19h 36m" or "36m".
fn duration(duration: Duration) -> String {
    let minutes = duration.as_secs() / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, _) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h"),
    }
}

/// Binary prefixes with at most three digits: "0", "1.5K", "917G".
fn scaled(mut value: f64) -> String {
    for unit in ["", "K", "M", "G"] {
        // 999.5 would round up to four digits.
        if value < 999.5 {
            return if value < 9.95 && !unit.is_empty() {
                format!("{value:.1}{unit}")
            } else {
                format!("{value:.0}{unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{value:.1}T")
}

struct Canvas(Framebuffer);

impl Canvas {
    fn header(&mut self, view: &View) {
        let alert = !view.alerts.is_empty();
        self.fill(0, 0, WIDTH as u32, 14, if alert { BAD } else { HEADER });
        self.text(&view.snapshot.hostname, 4, 1, &FONT_7X13_BOLD, TEXT);
        if alert {
            self.right("ALERT", 156, 1, &FONT_7X13_BOLD, TEXT);
        }
    }

    /// A label, a value and a bar in a 78x19 cell.
    #[allow(clippy::too_many_arguments)]
    fn gauge(
        &mut self,
        x: i32,
        y: i32,
        label: &str,
        value: Option<f32>,
        format: impl Fn(f32) -> String,
        limit: f32,
        full: f32,
    ) {
        let color = value.map_or(DIM, |value| level(value, limit));
        self.text(label, x + 4, y + 2, &FONT_6X10, DIM);
        let text = value.map_or("--".to_owned(), format);
        self.right(&text, x + 74, y, &FONT_8X13_BOLD, color);
        self.bar(x + 4, y + 14, 70, 3, value.unwrap_or(0.0) / full, color);
    }

    fn row(&mut self, y: i32, label: &str, value: &str) {
        self.text(label, 4, y, &FONT_6X10, DIM);
        self.right(value, 156, y, &FONT_6X10, TEXT);
    }

    fn bar(&mut self, x: i32, y: i32, width: u32, height: u32, fraction: f32, color: Rgb565) {
        let filled = (width as f32 * fraction.clamp(0.0, 1.0)).round() as u32;
        self.fill(x, y, width, height, TRACK);
        self.fill(x, y, filled, height, color);
    }

    fn fill(&mut self, x: i32, y: i32, width: u32, height: u32, color: Rgb565) {
        let Ok(()) = Rectangle::new(Point::new(x, y), Size::new(width, height))
            .into_styled(PrimitiveStyle::with_fill(color))
            .draw(&mut self.0);
    }

    fn text(&mut self, text: &str, x: i32, y: i32, font: &MonoFont, color: Rgb565) {
        self.aligned(text, x, y, font, color, Alignment::Left);
    }

    /// `x` is the first column after the text.
    fn right(&mut self, text: &str, x: i32, y: i32, font: &MonoFont, color: Rgb565) {
        self.aligned(text, x - 1, y, font, color, Alignment::Right);
    }

    fn centered(&mut self, text: &str, y: i32, font: &MonoFont, color: Rgb565) {
        self.aligned(text, WIDTH as i32 / 2, y, font, color, Alignment::Center);
    }

    fn aligned(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        font: &MonoFont,
        color: Rgb565,
        alignment: Alignment,
    ) {
        let style = TextStyleBuilder::new()
            .alignment(alignment)
            .baseline(Baseline::Top)
            .build();
        let Ok(_) = Text::with_text_style(
            text,
            Point::new(x, y),
            MonoTextStyle::new(font, color),
            style,
        )
        .draw(&mut self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{Disk, Network};

    fn healthy() -> Snapshot {
        Snapshot {
            hostname: "PiRack1".into(),
            memory_percent: Some(7.0),
            temperature: Some(52.0),
            network: Some(Network {
                interface: "eth0".into(),
                address: Some([192, 168, 100, 100].into()),
                link_mbps: Some(1000),
                receive_rate: Some(0.0),
                transmit_rate: Some(0.0),
            }),
            disks: vec![Disk {
                mount: "/".into(),
                used: 4 << 30,
                total: 917 << 30,
                percent: 1.0,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn healthy_system_has_no_alerts() {
        assert!(alerts(&Config::default(), &healthy()).is_empty());
    }

    #[test]
    fn every_problem_is_listed() {
        let mut snapshot = healthy();
        snapshot.under_voltage = true;
        snapshot.temperature = Some(80.0);
        snapshot.network = None;
        snapshot.memory_percent = Some(95.0);
        snapshot.disks[0].percent = 91.0;
        assert_eq!(
            alerts(&Config::default(), &snapshot),
            [
                "Under-voltage",
                "Hot: 80°C",
                "No network",
                "Memory 95% used",
                "/ 91% full"
            ]
        );
    }

    #[test]
    fn unknown_readings_do_not_alert() {
        let mut snapshot = healthy();
        snapshot.temperature = None;
        snapshot.memory_percent = None;
        snapshot.disks.clear();
        assert!(alerts(&Config::default(), &snapshot).is_empty());
    }

    #[test]
    fn overview_never_shows_another_disk_as_the_first() {
        let config = Config {
            disks: vec!["/mnt/backup".into(), "/".into()],
            ..Default::default()
        };
        let drawn = |snapshot: &Snapshot| {
            draw(
                Screen::Page(Page::Overview),
                &View {
                    config: &config,
                    snapshot,
                    alerts: &[],
                    cpu_history: &VecDeque::new(),
                },
            )
        };
        let only_root = healthy();
        let mut no_disks = healthy();
        no_disks.disks.clear();
        assert!(drawn(&only_root) == drawn(&no_disks));

        let mut both = healthy();
        both.disks[0].mount = "/mnt/backup".into();
        assert!(drawn(&both) != drawn(&no_disks));
    }

    #[test]
    fn levels() {
        assert_eq!(level(10.0, 90.0), GOOD);
        assert_eq!(level(80.0, 90.0), WARN);
        assert_eq!(level(90.0, 90.0), BAD);
    }

    #[test]
    fn numbers_fit_their_columns() {
        for (value, expected) in [
            (0.0, "0"),
            (999.0, "999"),
            (999.9, "1.0K"),
            (1536.0, "1.5K"),
            (917.0 * 1073741824.0, "917G"),
            (1000.0 * 1073741824.0, "1.0T"),
        ] {
            assert_eq!(scaled(value), expected);
        }
        assert_eq!(duration(Duration::from_secs(59)), "0m");
        assert_eq!(duration(Duration::from_secs(70_560)), "19h 36m");
        assert_eq!(duration(Duration::from_secs(7_153_200)), "82d 19h");
        assert_eq!(temperature(100.0, true), "212°F");
    }

    /// Long names and missing readings must neither panic nor leave a screen blank.
    #[test]
    fn all_screens_draw_something() {
        let config = Config::default();
        let mut extreme = healthy();
        extreme.hostname = "a-very-long-hostname-that-cannot-fit".into();
        extreme.cpu_percent = Some(100.0);
        extreme.uptime = Some(Duration::from_secs(u32::MAX.into()));
        extreme.disks = vec![
            Disk {
                mount: "/mnt/a/really/long/mount/point/indeed".into(),
                used: u64::MAX,
                total: u64::MAX,
                percent: 100.0,
            };
            5
        ];
        let alerts = vec!["x".repeat(50); 9];
        let history = VecDeque::from(vec![150.0; 500]);
        let blank = Framebuffer::default();
        for snapshot in [&Snapshot::default(), &healthy(), &extreme] {
            let view = View {
                config: &config,
                snapshot,
                alerts: &alerts,
                cpu_history: &history,
            };
            let screens = Page::ALL.map(Screen::Page).into_iter().chain([
                Screen::Alerts,
                Screen::Identify { lit: true },
                Screen::Identify { lit: false },
                Screen::Offer {
                    action: Action::Restart,
                    seconds_left: 10,
                },
                Screen::Offer {
                    action: Action::ShutDown,
                    seconds_left: 1,
                },
                Screen::Acting(Action::Restart),
                Screen::Acting(Action::ShutDown),
                Screen::Stopped,
            ]);
            for screen in screens {
                assert!(draw(screen, &view) != blank, "{screen:?} is blank");
            }
        }
    }
}
