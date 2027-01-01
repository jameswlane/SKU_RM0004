//! Status display daemon for the UCTRONICS Pi Rack Pro (SKU RM0004).

pub mod app;
pub mod button;
pub mod config;
pub mod framebuffer;
pub mod menu;
pub mod metrics;
pub mod panel;
pub mod screens;
pub mod systemd;

/// What can interrupt the display's schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Button,
    Identify,
    Stop,
}
