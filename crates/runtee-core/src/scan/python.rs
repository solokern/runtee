//! Python tracebacks, shared by pytest and the generic rules.

#![forbid(unsafe_code)]

use super::Line;
use crate::Location;

pub(super) const TITLE: &str = "Traceback (most recent call last):";

/// A traceback that is being read.
#[derive(Default)]
pub(super) struct Traceback {
    /// The innermost frame that belongs to the project, or the innermost of all.
    place: Option<Location>,
}

impl Traceback {
    /// Returns true at the line that names the exception, which ends the traceback.
    pub(super) fn is_over(&mut self, line: &Line<'_>) -> bool {
        if let Some(frame) = frame(line.text) {
            if self.place.is_none() || !frame.is_foreign() {
                self.place = Some(frame);
            }
            return false;
        }
        !line.text.is_empty() && line.indent() == 0
    }

    pub(super) fn into_place(self) -> Option<Location> {
        self.place
    }
}

/// `File "a.py", line 4, in load`
fn frame(text: &str) -> Option<Location> {
    let (file, rest) = text.strip_prefix("File \"")?.split_once("\", line ")?;
    let line = rest.split(',').next()?.parse().ok();
    Some(Location::new(file, line, None))
}
