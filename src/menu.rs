//! The power menu behind the front button.
//!
//! The only thing the rack reports is that the button was pressed, and each press blanks
//! the display for about ten seconds. So the first press opens a menu that offers one
//! option at a time, and a second press picks the one on screen. Needing two presses also
//! keeps the false signals described in `button` from doing anything.

use std::time::{Duration, Instant};

use crate::screens::Screen;

/// The display takes a moment to go dark; before this it has not really come back.
const SETTLE: Duration = Duration::from_secs(5);
/// Forget a press if the display has not come back by then.
const GIVE_UP: Duration = Duration::from_secs(60);
const OFFER_FOR: Duration = Duration::from_secs(10);
/// A press this soon after the option changed was meant for the previous one.
const REACTION: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Restart,
    ShutDown,
}

/// The harmless option comes first.
const OFFERS: [Action; 2] = [Action::Restart, Action::ShutDown];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Closed,
    /// Waiting for the display to come back after the first press.
    Opening {
        pressed: Instant,
    },
    Offering {
        opened: Instant,
    },
    /// Waiting for the display to come back after the second press. Until then the
    /// microcontroller may hold GPIO3 low, which would wake a Pi that has shut down.
    Chosen {
        action: Action,
        pressed: Instant,
    },
    Acting {
        action: Action,
    },
}

#[derive(Default)]
pub struct Menu(State);

impl Menu {
    pub fn press(&mut self, now: Instant) {
        match self.0 {
            State::Closed => self.0 = State::Opening { pressed: now },
            State::Offering { opened } => {
                let meant = (now - opened).saturating_sub(REACTION);
                if let Some(action) = offer(meant) {
                    self.0 = State::Chosen {
                        action,
                        pressed: now,
                    };
                }
            }
            State::Opening { .. } | State::Chosen { .. } | State::Acting { .. } => {}
        }
    }

    /// Applies the passage of time. Returns the chosen action once, when it is time to act.
    pub fn tick(&mut self, now: Instant, display_works: bool) -> Option<Action> {
        match self.0 {
            State::Opening { pressed } | State::Chosen { pressed, .. }
                if now - pressed >= GIVE_UP =>
            {
                self.0 = State::Closed;
            }
            State::Opening { pressed } if display_works && now - pressed >= SETTLE => {
                self.0 = State::Offering { opened: now };
            }
            State::Chosen { action, pressed } if display_works && now - pressed >= SETTLE => {
                self.0 = State::Acting { action };
                return Some(action);
            }
            State::Offering { opened } if offer(now - opened).is_none() => {
                self.0 = State::Closed;
            }
            _ => {}
        }
        None
    }

    pub fn close(&mut self) {
        self.0 = State::Closed;
    }

    /// What to show instead of the pages, if anything.
    pub fn screen(&self, now: Instant) -> Option<Screen> {
        match self.0 {
            State::Closed | State::Opening { .. } => None,
            State::Offering { opened } => {
                let elapsed = now - opened;
                let into = Duration::from_secs(elapsed.as_secs() % OFFER_FOR.as_secs());
                offer(elapsed).map(|action| Screen::Offer {
                    action,
                    seconds_left: (OFFER_FOR - into).as_secs(),
                })
            }
            State::Chosen { action, .. } | State::Acting { action } => Some(Screen::Acting(action)),
        }
    }
}

fn offer(elapsed: Duration) -> Option<Action> {
    let index = elapsed.as_secs() / OFFER_FOR.as_secs();
    OFFERS.get(index as usize).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A menu driven by seconds since the first press, with the display dark from
    /// second 1 to 11 after every press, as measured on a rack.
    struct Rack {
        start: Instant,
        menu: Menu,
        last_press: f32,
    }

    impl Rack {
        fn pressed() -> Self {
            let mut rack = Self {
                start: Instant::now(),
                menu: Menu::default(),
                last_press: 0.0,
            };
            rack.press(0.0);
            rack
        }

        fn at(&self, seconds: f32) -> Instant {
            self.start + Duration::from_secs_f32(seconds)
        }

        fn press(&mut self, seconds: f32) {
            self.last_press = seconds;
            self.menu.press(self.at(seconds));
        }

        /// Ticks every half second over the range and returns every action taken.
        fn run(&mut self, from: u32, to: u32) -> Vec<(f32, Action)> {
            (from * 2..=to * 2)
                .filter_map(|half| {
                    let seconds = half as f32 / 2.0;
                    let dark = (1.0..11.0).contains(&(seconds - self.last_press));
                    let action = self.menu.tick(self.at(seconds), !dark)?;
                    Some((seconds, action))
                })
                .collect()
        }

        fn offered(&self, seconds: f32) -> Option<Action> {
            match self.menu.screen(self.at(seconds)) {
                Some(Screen::Offer { action, .. }) => Some(action),
                _ => None,
            }
        }
    }

    #[test]
    fn one_press_offers_both_options_and_then_cancels() {
        let mut rack = Rack::pressed();
        assert!(rack.run(0, 11).is_empty());
        assert_eq!(rack.offered(11.0), Some(Action::Restart));
        assert!(rack.run(12, 21).is_empty());
        assert_eq!(rack.offered(21.0), Some(Action::ShutDown));
        assert!(rack.run(22, 120).is_empty());
        assert!(rack.menu.0 == State::Closed);
    }

    #[test]
    fn a_second_press_picks_the_option_once_the_display_is_back() {
        for (second_press, action) in [(15, Action::Restart), (25, Action::ShutDown)] {
            let mut rack = Rack::pressed();
            rack.run(0, second_press);
            rack.press(second_press as f32);
            let acted = rack.run(second_press, 120);
            assert_eq!(acted, [(second_press as f32 + 11.0, action)]);
            assert_eq!(
                rack.menu.screen(rack.at(120.0)),
                Some(Screen::Acting(action))
            );
        }
    }

    #[test]
    fn a_press_just_after_the_change_counts_for_the_previous_option() {
        let mut rack = Rack::pressed();
        rack.run(0, 21);
        rack.press(22.0);
        assert_eq!(rack.run(22, 60), [(33.0, Action::Restart)]);
    }

    #[test]
    fn presses_while_the_display_is_dark_are_ignored() {
        let mut rack = Rack::pressed();
        rack.menu.press(rack.at(3.0));
        rack.menu.press(rack.at(6.0));
        assert!(rack.run(6, 120).is_empty());
    }

    #[test]
    fn nothing_happens_if_the_display_never_comes_back() {
        for presses in [&[0.0][..], &[0.0, 15.0]] {
            let mut rack = Rack::pressed();
            rack.run(0, 15);
            for &press in presses {
                rack.press(press);
            }
            for seconds in 16..200 {
                let now = rack.at(seconds as f32);
                assert_eq!(rack.menu.tick(now, false), None);
            }
            assert!(rack.menu.0 == State::Closed);
        }
    }
}
