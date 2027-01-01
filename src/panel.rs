//! Driver for the rack's LCD.
//!
//! The ST7735 panel is not on the I2C bus itself. An STM8 microcontroller at address
//! 0x18 takes 3-byte register writes `[register, high, low]` and relays them over SPI.
//! In burst mode it also accepts raw RGB565 data in writes of up to 160 bytes.
//!
//! A full frame is slow (measured: about 5 s at 100 kHz, 1.4 s at 400 kHz), so the panel
//! remembers what it last sent and transfers only the tiles that changed.
//!
//! It must never go quiet, though. The front button toggles a mode, shown by its LED, in
//! which the microcontroller takes five seconds without traffic to mean that the Pi has
//! halted, and blanks the panel. So `show` always sends something.

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::fd::AsRawFd,
    path::Path,
    thread::sleep,
    time::Duration,
};

use embedded_graphics::pixelcolor::{IntoStorage, Rgb565};

use crate::framebuffer::{Framebuffer, HEIGHT, WIDTH};

const I2C_ADDRESS: libc::c_ulong = 0x18;
/// From linux/i2c-dev.h.
const I2C_SLAVE: libc::c_ulong = 0x0703;

const REG_BURST: u8 = 0x01;
const REG_SYNC: u8 = 0x03;
const REG_COLUMNS: u8 = 0x2A;
const REG_ROWS: u8 = 0x2B;
const REG_MEMORY_WRITE: u8 = 0x2C;

/// The 80 visible rows sit in the middle of the controller's 128-row memory.
const ROW_OFFSET: u8 = 24;
const MAX_BURST: usize = 160;
const TILE: usize = 8;

// The microcontroller has no flow control; these pauses come from the vendor driver.
const COMMAND_PAUSE: Duration = Duration::from_micros(10);
const BURST_PAUSE: Duration = Duration::from_micros(700);

/// Comfortably below the five seconds after which the microcontroller gives up on us.
pub const MAX_QUIET: Duration = Duration::from_secs(3);

/// One I2C write transaction to the display controller.
pub trait Bus {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()>;
}

pub struct I2cBus(File);

impl I2cBus {
    pub fn open(device: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(device)?;
        // SAFETY: the descriptor is open, and I2C_SLAVE takes a plain integer argument.
        if unsafe { libc::ioctl(file.as_raw_fd(), I2C_SLAVE as _, I2C_ADDRESS) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(file))
    }
}

impl Bus for I2cBus {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        // i2c-dev sends each write(2) as one transaction, so it must not be split.
        let written = self.0.write(bytes)?;
        if written != bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "short I2C write to the display",
            ));
        }
        sleep(if bytes.len() == 3 {
            COMMAND_PAUSE
        } else {
            BURST_PAUSE
        });
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

pub struct Panel<B> {
    bus: B,
    flip: bool,
    /// What the panel currently shows, or `None` when that is unknown.
    shown: Option<Framebuffer>,
}

impl<B: Bus> Panel<B> {
    pub fn new(bus: B, flip: bool) -> Self {
        Self {
            bus,
            flip,
            shown: None,
        }
    }

    /// Makes the next `show` resend everything, in case the panel was blanked.
    pub fn forget(&mut self) {
        self.shown = None;
    }

    /// Makes the panel show `frame`, sending only what differs from the last frame.
    /// Call this at least every [`MAX_QUIET`], even if nothing changed.
    pub fn show(&mut self, frame: &Framebuffer) -> io::Result<()> {
        let frame = if self.flip {
            frame.rotated_180()
        } else {
            frame.clone()
        };
        // If a write fails partway the panel's content is unknown, so `shown` stays
        // empty and the next call resends everything.
        let regions = match self.shown.take() {
            Some(shown) => changed_regions(&shown, &frame),
            None => {
                // A previous process may have died mid-burst.
                self.command(REG_BURST, 0, 0)?;
                vec![Region {
                    x: 0,
                    y: 0,
                    width: WIDTH,
                    height: HEIGHT,
                }]
            }
        };
        if regions.is_empty() {
            self.command(REG_SYNC, 0, 1)?;
        }
        for region in regions {
            self.send(&frame, region)?;
        }
        self.shown = Some(frame);
        Ok(())
    }

    fn send(&mut self, frame: &Framebuffer, region: Region) -> io::Result<()> {
        let Region {
            x,
            y,
            width,
            height,
        } = region;
        let (left, right) = (x as u8, (x + width - 1) as u8);
        let (top, bottom) = (y as u8, (y + height - 1) as u8);

        self.command(REG_COLUMNS, left, right)?;
        self.command(REG_ROWS, top + ROW_OFFSET, bottom + ROW_OFFSET)?;
        self.command(REG_MEMORY_WRITE, 0, 0)?;
        self.command(REG_SYNC, 0, 1)?;

        let data: Vec<u8> = (y..y + height)
            .flat_map(|row| (x..x + width).map(move |column| (column, row)))
            .flat_map(|(column, row)| to_bytes(frame.pixel(column, row)))
            .collect();

        self.command(REG_BURST, 0, 1)?;
        for chunk in data.chunks(MAX_BURST) {
            self.bus.write(chunk)?;
        }
        self.command(REG_BURST, 0, 0)?;
        self.command(REG_SYNC, 0, 1)
    }

    fn command(&mut self, register: u8, high: u8, low: u8) -> io::Result<()> {
        self.bus.write(&[register, high, low])
    }
}

fn to_bytes(color: Rgb565) -> [u8; 2] {
    color.into_storage().to_be_bytes()
}

/// Covers every differing pixel with rectangles aligned to 8x8 tiles.
fn changed_regions(old: &Framebuffer, new: &Framebuffer) -> Vec<Region> {
    let tile_changed = |tile_x: usize, y: usize| {
        (y..y + TILE).any(|row| {
            (tile_x * TILE..(tile_x + 1) * TILE)
                .any(|column| old.pixel(column, row) != new.pixel(column, row))
        })
    };

    let mut regions: Vec<Region> = Vec::new();
    for y in (0..HEIGHT).step_by(TILE) {
        let mut tile_x = 0;
        while tile_x < WIDTH / TILE {
            if !tile_changed(tile_x, y) {
                tile_x += 1;
                continue;
            }
            let start = tile_x;
            while tile_x < WIDTH / TILE && tile_changed(tile_x, y) {
                tile_x += 1;
            }
            let run = Region {
                x: start * TILE,
                y,
                width: (tile_x - start) * TILE,
                height: TILE,
            };
            // Each region costs seven commands, so grow one from the row above if it lines up.
            match regions
                .iter_mut()
                .find(|r| r.x == run.x && r.width == run.width && r.y + r.height == y)
            {
                Some(above) => above.height += TILE,
                None => regions.push(run),
            }
        }
    }
    regions
}

#[cfg(test)]
mod tests {
    use embedded_graphics::{
        prelude::*,
        primitives::{PrimitiveStyle, Rectangle},
    };

    use super::*;

    /// Behaves like the rack's microcontroller: decodes the byte stream into pixels.
    #[derive(Default)]
    struct FakeController {
        screen: Framebuffer,
        columns: (u8, u8),
        rows: (u8, u8),
        cursor: usize,
        burst: bool,
        bytes: usize,
        fail_after: Option<usize>,
    }

    impl Bus for &mut FakeController {
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            if let Some(left) = &mut self.fail_after {
                if *left == 0 {
                    return Err(io::Error::other("bus error"));
                }
                *left -= 1;
            }
            self.bytes += bytes.len();
            if let [register, high, low] = *bytes {
                match register {
                    REG_BURST => self.burst = low == 1,
                    REG_COLUMNS => self.columns = (high, low),
                    REG_ROWS => self.rows = (high - ROW_OFFSET, low - ROW_OFFSET),
                    REG_MEMORY_WRITE => self.cursor = 0,
                    REG_SYNC => {}
                    other => panic!("unknown register {other:#x}"),
                }
                return Ok(());
            }
            assert!(self.burst, "pixel data outside burst mode");
            assert!(bytes.len() <= MAX_BURST);
            let width = (self.columns.1 - self.columns.0) as usize + 1;
            for pair in bytes.chunks_exact(2) {
                let x = self.columns.0 as usize + self.cursor % width;
                let y = self.rows.0 as usize + self.cursor / width;
                assert!(y <= self.rows.1 as usize, "wrote past the window");
                let raw = u16::from_be_bytes([pair[0], pair[1]]);
                let color = embedded_graphics::pixelcolor::raw::RawU16::new(raw).into();
                Pixel(Point::new(x as i32, y as i32), color)
                    .draw(&mut self.screen)
                    .unwrap();
                self.cursor += 1;
            }
            Ok(())
        }
    }

    fn frame_with_rect(x: i32, y: i32, w: u32, h: u32, color: Rgb565) -> Framebuffer {
        let mut frame = Framebuffer::default();
        Rectangle::new(Point::new(x, y), Size::new(w, h))
            .into_styled(PrimitiveStyle::with_fill(color))
            .draw(&mut frame)
            .unwrap();
        frame
    }

    #[test]
    fn first_frame_is_sent_in_full() {
        let mut controller = FakeController::default();
        let frame = frame_with_rect(3, 5, 150, 70, Rgb565::CSS_ORANGE);
        Panel::new(&mut controller, false).show(&frame).unwrap();
        assert!(controller.screen == frame);
        assert!(controller.bytes > WIDTH * HEIGHT * 2);
    }

    #[test]
    fn later_frames_send_only_changes_but_match_exactly() {
        let mut controller = FakeController::default();
        let first = frame_with_rect(0, 0, 160, 80, Rgb565::BLUE);
        let mut second = first.clone();
        // Two separate changes, one straddling tile boundaries.
        for (x, y) in [(0, 0), (101, 43), (115, 51)] {
            Rectangle::new(Point::new(x, y), Size::new(9, 9))
                .into_styled(PrimitiveStyle::with_fill(Rgb565::RED))
                .draw(&mut second)
                .unwrap();
        }
        let mut panel = Panel::new(&mut controller, false);
        panel.show(&first).unwrap();
        let after_first = panel.bus.bytes;
        panel.show(&second).unwrap();
        assert!(panel.bus.screen == second);
        assert!(panel.bus.bytes - after_first < 3000);
    }

    #[test]
    fn unchanged_frame_sends_only_a_keep_alive() {
        let mut controller = FakeController::default();
        let frame = frame_with_rect(1, 1, 20, 20, Rgb565::GREEN);
        let mut panel = Panel::new(&mut controller, false);
        panel.show(&frame).unwrap();
        let before = panel.bus.bytes;
        panel.show(&frame).unwrap();
        assert_eq!(panel.bus.bytes, before + 3);
    }

    #[test]
    fn forget_repaints_a_panel_that_was_blanked() {
        let mut controller = FakeController::default();
        let frame = frame_with_rect(0, 0, 160, 14, Rgb565::BLUE);
        let mut panel = Panel::new(&mut controller, false);
        panel.show(&frame).unwrap();
        panel.bus.screen = Framebuffer::default();
        panel.forget();
        panel.show(&frame).unwrap();
        assert!(panel.bus.screen == frame);
    }

    #[test]
    fn recovers_from_a_bus_error_and_from_a_stuck_burst() {
        let mut controller = FakeController {
            burst: true,
            ..Default::default()
        };
        let first = frame_with_rect(0, 0, 50, 50, Rgb565::RED);
        let second = frame_with_rect(30, 30, 90, 40, Rgb565::WHITE);
        let mut panel = Panel::new(&mut controller, false);
        panel.show(&first).unwrap();
        panel.bus.fail_after = Some(9);
        assert!(panel.show(&second).is_err());
        panel.bus.fail_after = None;
        panel.show(&second).unwrap();
        assert!(panel.bus.screen == second);
    }

    #[test]
    fn flip_rotates_the_image() {
        let mut controller = FakeController::default();
        let frame = frame_with_rect(0, 0, 10, 4, Rgb565::RED);
        Panel::new(&mut controller, true).show(&frame).unwrap();
        assert!(controller.screen == frame_with_rect(150, 76, 10, 4, Rgb565::RED));
    }
}
