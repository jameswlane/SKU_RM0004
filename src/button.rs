//! Watches the front button.
//!
//! The button goes to the rack's microcontroller, which pulls a GPIO low for 0.95 s per
//! press. It sometimes also does that by itself, when the display hears from us again after
//! five seconds of silence or longer. So one signal must never do anything destructive.

use std::{sync::mpsc::Sender, thread, time::Duration};

use anyhow::{Context, Result};
use gpiocdev::{
    Request,
    line::{Bias, EdgeDetection},
};

use crate::{Event, config::Button};

const DEBOUNCE: Duration = Duration::from_millis(30);

/// Starts a thread that reports each press to `events`.
pub fn watch(button: &Button, events: Sender<Event>) -> Result<()> {
    if !button.enabled {
        return Ok(());
    }
    let request = Request::builder()
        .on_chip(&button.gpio_chip)
        .with_line(button.gpio_line)
        .as_input()
        .as_active_low()
        .with_bias(Bias::PullUp)
        .with_edge_detection(EdgeDetection::RisingEdge)
        .with_debounce_period(DEBOUNCE)
        .with_consumer("pirack")
        .request()
        .with_context(|| format!("cannot watch GPIO {}", button.gpio_line))?;

    thread::spawn(move || {
        loop {
            if let Err(error) = request.read_edge_event() {
                eprintln!("button: {error}; no longer watching");
                return;
            }
            println!("button pressed");
            if events.send(Event::Button).is_err() {
                return;
            }
        }
    });
    Ok(())
}
