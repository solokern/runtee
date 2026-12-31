//! What a log cannot say about its own run. Kept in a small file next to it.

#![forbid(unsafe_code)]

use crate::{Error, Outcome, Result, Runner, guard};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::Duration,
};

const HEADER: &str = "runtee-record 1";
const MAX_BYTES: u64 = 4096;

/// The result of a recorded run, so that a later look at the log shows the same status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// How the command ended.
    pub outcome: Outcome,
    /// The name shown for the command.
    pub label: String,
    /// The runner that was guessed from the command line.
    pub hint: Option<Runner>,
}

impl Record {
    /// Writes the record next to the log. The log itself stays exactly as the command wrote it.
    ///
    /// # Errors
    ///
    /// If the file cannot be created, or exists already.
    pub fn save(&self, log: &Path) -> Result<()> {
        let path = log.with_extension("meta");
        let context = || Error::io(format!("write {}", path.display()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(context())?;
        file.write_all(self.encode().as_bytes()).map_err(context())
    }

    /// Reads the record of a log. `None` if there is none, or if it is not one of ours.
    #[must_use]
    pub fn load(log: &Path) -> Option<Self> {
        let file = guard::open_regular(&log.with_extension("meta")).ok()?;
        let mut text = String::new();
        file.take(MAX_BYTES).read_to_string(&mut text).ok()?;
        Self::decode(&text)
    }

    fn encode(&self) -> String {
        let Outcome {
            exit_code,
            signal,
            timed_out,
            duration,
        } = self.outcome;
        format!(
            "{HEADER}\n{exit_code}\n{}\n{timed_out}\n{}\n{}\n{}\n",
            signal.unwrap_or(0),
            duration.as_millis(),
            self.hint.map_or("-", Runner::name),
            self.label.replace('\n', " "),
        )
    }

    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        Some(Self {
            outcome: Outcome {
                exit_code: lines.next()?.parse().ok()?,
                signal: lines.next()?.parse().ok().filter(|s| *s != 0),
                timed_out: lines.next()?.parse().ok()?,
                duration: Duration::from_millis(lines.next()?.parse().ok()?),
            },
            hint: {
                let name = lines.next()?;
                Runner::ALL.into_iter().find(|r| r.name() == name)
            },
            label: lines.next()?.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut record = Record {
            outcome: Outcome {
                exit_code: 143,
                signal: Some(15),
                timed_out: false,
                duration: Duration::from_millis(1234),
            },
            label: "unit tests".into(),
            hint: Some(Runner::Cargo),
        };
        assert_eq!(Record::decode(&record.encode()), Some(record.clone()));
        record.hint = None;
        record.outcome.signal = None;
        assert_eq!(Record::decode(&record.encode()), Some(record));
    }

    #[test]
    fn anything_else_is_ignored() {
        for text in ["", "x", "runtee-record 2\n0\n0\nfalse\n1\n-\na\n", HEADER] {
            assert_eq!(Record::decode(text), None, "{text:?}");
        }
    }
}
