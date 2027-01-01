//! Decides what is on screen. Time is passed in, so all of it can be tested.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::{
    config::Config,
    framebuffer::Framebuffer,
    menu::{Action, Menu},
    metrics::Snapshot,
    screens::{self, Screen, View},
};

const CPU_HISTORY: usize = 76;
/// Right after we start, the rack may report a press that nobody made.
const IGNORE_BUTTON_FOR: Duration = Duration::from_secs(5);
const IDENTIFY_FOR: Duration = Duration::from_secs(30);

pub struct App {
    config: Config,
    snapshot: Snapshot,
    alerts: Vec<String>,
    cpu_history: VecDeque<f32>,
    started: Instant,
    menu: Menu,
    identifying_since: Option<Instant>,
    /// Index into `config.pages`; one past the end is the alert page.
    page: usize,
    page_until: Instant,
}

impl App {
    pub fn new(config: Config, snapshot: Snapshot, now: Instant) -> Self {
        let mut app = Self {
            config,
            snapshot: Snapshot::default(),
            alerts: Vec::new(),
            cpu_history: VecDeque::new(),
            started: now,
            menu: Menu::default(),
            identifying_since: None,
            page: 0,
            page_until: now,
        };
        app.turn_to(0, now);
        app.update(snapshot, now);
        app
    }

    pub fn update(&mut self, snapshot: Snapshot, now: Instant) {
        if let Some(percent) = snapshot.cpu_percent {
            self.cpu_history.push_back(percent);
            if self.cpu_history.len() > CPU_HISTORY {
                self.cpu_history.pop_front();
            }
        }
        let alerts = screens::alerts(&self.config, &snapshot);
        if self.alerts.is_empty() && !alerts.is_empty() {
            self.turn_to(self.config.pages.len(), now);
        } else if alerts.is_empty() && self.page == self.config.pages.len() {
            self.turn_to(0, now);
        }
        self.alerts = alerts;
        self.snapshot = snapshot;
    }

    /// Flashes the display for a while so the Pi can be found in the rack.
    pub fn identify(&mut self, now: Instant) {
        self.identifying_since = Some(now);
    }

    /// Ends `identify`, or else operates the power menu.
    pub fn press_button(&mut self, now: Instant) {
        if now - self.started >= IGNORE_BUTTON_FOR && self.identifying_since.take().is_none() {
            self.menu.press(now);
        }
    }

    /// Call if the action that `tick` asked for could not be carried out.
    pub fn close_menu(&mut self) {
        self.menu.close();
    }

    /// Applies the passage of time. Returns an action when it is time to carry it out.
    pub fn tick(&mut self, now: Instant, display_works: bool) -> Option<Action> {
        if let Some(since) = self.identifying_since {
            if now - since >= IDENTIFY_FOR {
                self.identifying_since = None;
                self.turn_to(self.page, now);
            }
        } else if now >= self.page_until {
            self.next_page(now);
        }
        self.menu.tick(now, display_works)
    }

    /// The longest the caller may wait before the next `tick`.
    pub fn next_change(&self, now: Instant) -> Duration {
        if self.identifying_since.is_some() || self.menu.screen(now).is_some() {
            return Duration::from_secs(1);
        }
        self.page_until.saturating_duration_since(now)
    }

    pub fn draw(&self, now: Instant) -> Framebuffer {
        self.draw_screen(self.screen(now))
    }

    /// What to leave on the display when the daemon exits.
    pub fn draw_last(&self, now: Instant) -> Framebuffer {
        self.draw_screen(self.menu.screen(now).unwrap_or(Screen::Stopped))
    }

    fn draw_screen(&self, screen: Screen) -> Framebuffer {
        screens::draw(
            screen,
            &View {
                config: &self.config,
                snapshot: &self.snapshot,
                alerts: &self.alerts,
                cpu_history: &self.cpu_history,
            },
        )
    }

    fn screen(&self, now: Instant) -> Screen {
        if let Some(since) = self.identifying_since {
            return Screen::Identify {
                lit: (now - since).as_secs().is_multiple_of(2),
            };
        }
        if let Some(screen) = self.menu.screen(now) {
            return screen;
        }
        match self.config.pages.get(self.page) {
            Some(page) => Screen::Page(*page),
            None => Screen::Alerts,
        }
    }

    fn next_page(&mut self, now: Instant) {
        let count = self.config.pages.len() + usize::from(!self.alerts.is_empty());
        self.turn_to((self.page + 1) % count, now);
    }

    fn turn_to(&mut self, page: usize, now: Instant) {
        self.page = page;
        self.page_until = now + Duration::from_secs(self.config.page_seconds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{metrics::Network, screens::Page};

    fn healthy() -> Snapshot {
        Snapshot {
            network: Some(Network {
                interface: "eth0".into(),
                address: None,
                link_mbps: None,
                receive_rate: None,
                transmit_rate: None,
            }),
            ..Default::default()
        }
    }

    fn app(now: Instant) -> App {
        let config = Config {
            pages: vec![Page::Overview, Page::Network],
            page_seconds: 8,
            ..Default::default()
        };
        App::new(config, healthy(), now)
    }

    fn seconds(seconds: f32) -> Duration {
        Duration::from_secs_f32(seconds)
    }

    #[test]
    fn pages_cycle_on_schedule() {
        let start = Instant::now();
        let mut app = app(start);
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
        assert_eq!(app.next_change(start + seconds(3.0)), seconds(5.0));
        app.tick(start + seconds(7.9), true);
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
        app.tick(start + seconds(8.0), true);
        assert_eq!(app.screen(start), Screen::Page(Page::Network));
        app.tick(start + seconds(16.0), true);
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
    }

    #[test]
    fn a_new_alert_interrupts_then_joins_the_rotation_until_it_clears() {
        let start = Instant::now();
        let mut app = app(start);
        let broken = Snapshot {
            under_voltage: true,
            ..healthy()
        };
        app.update(broken.clone(), start + seconds(2.0));
        assert_eq!(app.screen(start), Screen::Alerts);
        app.tick(start + seconds(10.0), true);
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
        app.update(broken, start + seconds(11.0));
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
        app.tick(start + seconds(18.0), true);
        app.tick(start + seconds(26.0), true);
        assert_eq!(app.screen(start), Screen::Alerts);
        app.update(healthy(), start + seconds(27.0));
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
    }

    #[test]
    fn identify_flashes_then_returns() {
        let start = Instant::now();
        let mut app = app(start);
        app.identify(start);
        assert_eq!(app.screen(start), Screen::Identify { lit: true });
        let later = start + seconds(1.0);
        app.tick(later, true);
        assert_eq!(app.screen(later), Screen::Identify { lit: false });
        app.tick(start + seconds(30.0), true);
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
    }

    #[test]
    fn the_button_opens_the_menu_and_acts_on_a_second_press() {
        let start = Instant::now();
        let mut app = app(start);
        app.press_button(start + seconds(6.0));
        app.tick(start + seconds(8.0), false);
        app.tick(start + seconds(17.0), true);
        let now = start + seconds(17.0);
        assert!(matches!(app.screen(now), Screen::Offer { .. }));
        app.press_button(start + seconds(20.0));
        let action = app.tick(start + seconds(31.0), true);
        assert_eq!(action, Some(Action::Restart));
        app.close_menu();
        assert!(matches!(app.screen(now), Screen::Page(_)));
    }

    #[test]
    fn a_press_right_after_starting_is_not_trusted() {
        let start = Instant::now();
        let mut app = app(start);
        app.press_button(start + seconds(0.1));
        app.tick(start + seconds(7.0), true);
        assert_eq!(app.screen(start), Screen::Page(Page::Overview));
    }

    #[test]
    fn the_button_ends_identify_without_opening_the_menu() {
        let start = Instant::now();
        let mut app = app(start);
        app.identify(start);
        app.press_button(start + seconds(6.0));
        app.tick(start + seconds(7.0), true);
        app.tick(start + seconds(18.0), true);
        assert!(matches!(app.screen(start), Screen::Page(_)));
    }

    #[test]
    fn cpu_history_is_bounded() {
        let start = Instant::now();
        let mut app = app(start);
        for _ in 0..200 {
            let snapshot = Snapshot {
                cpu_percent: Some(5.0),
                ..healthy()
            };
            app.update(snapshot, start);
        }
        assert_eq!(app.cpu_history.len(), CPU_HISTORY);
    }
}
