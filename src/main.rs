use std::{
    path::Path,
    process::{Command, ExitCode},
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use pirack::{
    Event,
    app::App,
    button,
    config::Config,
    menu::Action,
    metrics::Sampler,
    panel::{I2cBus, MAX_QUIET, Panel},
    systemd,
};
use signal_hook::{
    consts::{SIGINT, SIGTERM, SIGUSR1},
    iterator::Signals,
};

const CONFIG: &str = "/etc/pirack.toml";
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("PIRACK_COMMIT"), ")");
const USAGE: &str = "\
Status display for the UCTRONICS Pi Rack Pro.

Usage: pirack [--check | --version | --help]

Without arguments, runs the display until stopped.
  --check    Validate /etc/pirack.toml and exit

Send SIGUSR1 to a running pirack to flash its display for 30 seconds.";

/// How often to resend the whole picture, so that no corruption can stay up for long.
const REPAINT_EVERY: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        [] => run(),
        ["--check"] => Config::load(Path::new(CONFIG)).map(|_| println!("settings are valid")),
        ["--version"] => {
            println!("pirack {VERSION}");
            Ok(())
        }
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let config = Config::load(Path::new(CONFIG))?;
    let refresh = Duration::from_secs(config.refresh_seconds);
    println!("pirack {VERSION} starting");

    let (sender, events) = mpsc::channel();
    forward_signals(sender.clone())?;
    // The display is still useful without the button.
    if let Err(error) = button::watch(&config.button, sender) {
        eprintln!("button: {error:#}");
    }

    let bus = I2cBus::open(&config.i2c_device)
        .with_context(|| format!("cannot open {}", config.i2c_device.display()))?;
    let mut panel = Panel::new(bus, config.flip);
    let mut sampler = Sampler::new("/", config.disks.clone());
    let mut sampled = Instant::now();
    let mut app = App::new(config, sampler.sample(sampled), sampled);

    panel
        .show(&app.draw(sampled))
        .context("the display is not responding")?;
    systemd::notify("READY=1");

    let mut responding = true;
    let mut repainted = sampled;
    loop {
        let now = Instant::now();
        let wait = app
            .next_change(now)
            .min((sampled + refresh).saturating_duration_since(now))
            .min(MAX_QUIET);
        match events.recv_timeout(wait) {
            Ok(Event::Stop) => break,
            Ok(Event::Button) => app.press_button(Instant::now()),
            Ok(Event::Identify) => app.identify(Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("event sources stopped"),
        }

        let now = Instant::now();
        if now - sampled >= refresh {
            sampled = now;
            app.update(sampler.sample(now), now);
        }
        let action = app.tick(now, responding);
        if now - repainted >= REPAINT_EVERY {
            repainted = now;
            panel.forget();
        }
        // Pressing the button restarts the display, which takes about ten seconds.
        match panel.show(&app.draw(now)) {
            Ok(()) if !responding => {
                println!("the display is back");
                responding = true;
            }
            Err(error) if responding => {
                eprintln!("the display stopped responding: {error}");
                responding = false;
            }
            _ => {}
        }
        if let Some(action) = action
            && let Err(error) = carry_out(action)
        {
            eprintln!("{action:?} failed: {error:#}");
            app.close_menu();
        }
        systemd::notify("WATCHDOG=1");
    }

    systemd::notify("STOPPING=1");
    if responding {
        panel.show(&app.draw_last(Instant::now()))?;
    }
    Ok(())
}

fn carry_out(action: Action) -> Result<()> {
    println!("{action:?} was chosen with the button");
    let verb = match action {
        Action::Restart => "reboot",
        Action::ShutDown => "poweroff",
    };
    let status = Command::new("systemctl")
        .args(["--no-block", verb])
        .status()?;
    ensure!(status.success(), "systemctl {verb}: {status}");
    Ok(())
}

fn forward_signals(events: Sender<Event>) -> Result<()> {
    let mut signals = Signals::new([SIGTERM, SIGINT, SIGUSR1])?;
    thread::spawn(move || {
        for signal in signals.forever() {
            let event = if signal == SIGUSR1 {
                Event::Identify
            } else {
                Event::Stop
            };
            if events.send(event).is_err() {
                return;
            }
        }
    });
    Ok(())
}
