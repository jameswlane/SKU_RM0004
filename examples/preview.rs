//! Renders every screen to a PNG, so layouts can be checked without a rack:
//! `cargo run --example preview -- docs/screens`

use std::{collections::VecDeque, fs::File, io::BufWriter, path::Path, time::Duration};

use embedded_graphics::{pixelcolor::Rgb888, prelude::*};
use pirack::{
    config::Config,
    framebuffer::{Framebuffer, HEIGHT, WIDTH},
    menu::Action,
    metrics::{Disk, Network, Snapshot},
    screens::{self, Page, Screen, View},
};

const SCALE: usize = 3;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = std::env::args()
        .nth(1)
        .ok_or("usage: preview <directory>")?;
    std::fs::create_dir_all(&directory)?;

    let config = Config::default();
    let healthy = Snapshot {
        hostname: "PiRack1".into(),
        cpu_percent: Some(23.0),
        load: Some([0.92, 0.61, 0.44]),
        memory_percent: Some(38.0),
        temperature: Some(52.0),
        under_voltage: false,
        uptime: Some(Duration::from_secs(7_153_200)),
        containers: Some(6),
        network: Some(Network {
            interface: "eth0".into(),
            address: Some([192, 168, 100, 101].into()),
            link_mbps: Some(1000),
            receive_rate: Some(4_400_000.0),
            transmit_rate: Some(182_000.0),
        }),
        disks: vec![
            Disk {
                mount: "/".into(),
                used: 212 << 30,
                total: 917 << 30,
                percent: 24.0,
            },
            Disk {
                mount: "/mnt/backup".into(),
                used: 1500 << 30,
                total: 1800 << 30,
                percent: 83.0,
            },
        ],
    };
    let failing = Snapshot {
        temperature: Some(81.0),
        under_voltage: true,
        ..healthy.clone()
    };
    let cpu_history: VecDeque<f32> = (0..76)
        .map(|i| 25.0 + 20.0 * (i as f32 / 6.0).sin() + (i * 37 % 23) as f32)
        .collect();

    for (name, screen, snapshot) in [
        ("overview", Screen::Page(Page::Overview), &healthy),
        ("system", Screen::Page(Page::System), &healthy),
        ("network", Screen::Page(Page::Network), &healthy),
        ("storage", Screen::Page(Page::Storage), &healthy),
        ("alerts", Screen::Alerts, &failing),
        ("identify", Screen::Identify { lit: true }, &healthy),
        (
            "restart",
            Screen::Offer {
                action: Action::Restart,
                seconds_left: 7,
            },
            &healthy,
        ),
        (
            "shutdown",
            Screen::Offer {
                action: Action::ShutDown,
                seconds_left: 7,
            },
            &healthy,
        ),
        ("stopped", Screen::Stopped, &healthy),
    ] {
        let alerts = screens::alerts(&config, snapshot);
        let view = View {
            config: &config,
            snapshot,
            alerts: &alerts,
            cpu_history: &cpu_history,
        };
        let path = Path::new(&directory).join(name).with_extension("png");
        write_png(&path, &screens::draw(screen, &view))?;
        println!("{}", path.display());
    }
    Ok(())
}

fn write_png(path: &Path, frame: &Framebuffer) -> Result<(), png::EncodingError> {
    let pixels: Vec<u8> = (0..HEIGHT * SCALE)
        .flat_map(|y| (0..WIDTH * SCALE).map(move |x| (x / SCALE, y / SCALE)))
        .flat_map(|(x, y)| {
            let color = Rgb888::from(frame.pixel(x, y));
            [color.r(), color.g(), color.b()]
        })
        .collect();
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, (WIDTH * SCALE) as u32, (HEIGHT * SCALE) as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)
}
