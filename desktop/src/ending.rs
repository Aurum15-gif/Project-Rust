//! Turning the computer off and restarting it. The windows close first, as if someone closed each.

use std::time::{Duration, Instant};

use crate::desktop::Desktop;
use crate::layout::End;

/// A window can ask what to do with unsaved work, and stay. After this time the wish is forgotten,
/// so that the computer does not turn off when someone closes the last window much later.
const PATIENCE: Duration = Duration::from_secs(60);

/// Someone wants to end.
#[derive(Clone, Copy, Debug)]
pub struct Ending {
    end: End,
    since: Instant,
    /// Whether it does not wait for windows any more.
    now: bool,
}

impl Desktop {
    /// Close all windows, and end after that. If some are still open, a second time ends at once.
    pub(crate) fn wish_end(&mut self, end: End) {
        self.close_launcher();
        let now = self.wished().is_some();
        self.ending = Some(Ending { end, since: Instant::now(), now });
        if !now {
            for window in self.windows.iter().map(|window| window.number).collect::<Vec<_>>() {
                self.close(window);
            }
        }
    }

    /// What the desktop waits for windows to do.
    pub(crate) fn wished(&self) -> Option<End> {
        self.ending.filter(|ending| ending.since.elapsed() < PATIENCE).map(|ending| ending.end)
    }

    /// Whether the desktop is done, and how it ends.
    pub fn ended(&self) -> Option<End> {
        let now = self.ending.is_some_and(|ending| ending.now);
        self.wished().filter(|_| now || !self.windows.iter().any(|window| window.mapped))
    }
}
