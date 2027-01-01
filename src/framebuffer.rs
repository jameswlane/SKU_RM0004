//! An in-memory 160x80 RGB565 image that `embedded-graphics` can draw on.

use std::convert::Infallible;

use embedded_graphics::{pixelcolor::Rgb565, prelude::*};

pub const WIDTH: usize = 160;
pub const HEIGHT: usize = 80;

#[derive(Clone, PartialEq, Eq)]
pub struct Framebuffer {
    pixels: Vec<Rgb565>,
}

impl Default for Framebuffer {
    fn default() -> Self {
        Self {
            pixels: vec![Rgb565::BLACK; WIDTH * HEIGHT],
        }
    }
}

impl Framebuffer {
    /// Panics if the coordinates are outside the panel.
    pub fn pixel(&self, x: usize, y: usize) -> Rgb565 {
        assert!(x < WIDTH && y < HEIGHT, "pixel ({x}, {y}) is off-panel");
        self.pixels[y * WIDTH + x]
    }

    /// The image as seen with the panel mounted upside down.
    pub fn rotated_180(&self) -> Self {
        Self {
            pixels: self.pixels.iter().rev().copied().collect(),
        }
    }
}

impl OriginDimensions for Framebuffer {
    fn size(&self) -> Size {
        Size::new(WIDTH as u32, HEIGHT as u32)
    }
}

impl DrawTarget for Framebuffer {
    type Color = Rgb565;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
    where
        I: IntoIterator<Item = Pixel<Rgb565>>,
    {
        for Pixel(point, color) in pixels {
            // Drawing past the edge is allowed by the trait and must be clipped.
            if let (Ok(x), Ok(y)) = (usize::try_from(point.x), usize::try_from(point.y))
                && x < WIDTH
                && y < HEIGHT
            {
                self.pixels[y * WIDTH + x] = color;
            }
        }
        Ok(())
    }
}
