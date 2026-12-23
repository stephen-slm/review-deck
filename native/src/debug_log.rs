//! Ring-buffer debug log, as `frontend/src/lib/debugLog.ts`.
//!
//! Holds the last [`MAX_ENTRIES`] entries: the app's own `dlog` calls and the core's
//! query-tracing events (Go's `debug:log`). The debug panel renders it.
//!
//! Code without access to the app state (image workers, notifications, preferences)
//! calls [`report`]; [`install_sink`] hands those reports to the app.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// A message for the debug panel from outside the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub tag: String,
    pub detail: String,
    pub level: LogLevel,
}

static SINK: Mutex<Option<UnboundedSender<Report>>> = Mutex::new(None);

/// Routes later [`report`]s to the returned receiver (replacing any earlier sink).
pub fn install_sink() -> UnboundedReceiver<Report> {
    let (tx, rx) = unbounded();
    *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    rx
}

/// Logs to stderr and, once a sink is installed, to the debug panel. Any thread.
pub fn report(tag: &str, detail: impl Into<String>, level: LogLevel) {
    let detail = detail.into();
    if level != LogLevel::Debug {
        eprintln!("review-deck: {tag}: {detail}");
    }
    if let Some(sink) = SINK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = sink.unbounded_send(Report {
            tag: tag.to_owned(),
            detail,
            level,
        });
    }
}

pub const MAX_ENTRIES: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LogLevel {
    Debug,
    Warn,
    Error,
}

impl LogLevel {
    pub const ALL: [Self; 3] = [Self::Debug, Self::Warn, Self::Error];

    /// The three-letter badge in the panel.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Debug => "DBG",
            Self::Warn => "WRN",
            Self::Error => "ERR",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Debug => "Debug",
            Self::Warn => "Warn",
            Self::Error => "Error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugEntry {
    /// Time since the log was created (`performance.now()` in the web app).
    pub at: Duration,
    pub tag: String,
    pub detail: String,
    pub level: LogLevel,
}

#[derive(Debug)]
pub struct DebugLog {
    start: Instant,
    entries: VecDeque<DebugEntry>,
    /// Entries pushed since creation, including ones that fell out of the buffer.
    seq: u64,
}

impl Default for DebugLog {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            entries: VecDeque::new(),
            seq: 0,
        }
    }
}

impl DebugLog {
    pub fn push(&mut self, tag: impl Into<String>, detail: impl Into<String>, level: LogLevel) {
        self.entries.push_back(DebugEntry {
            at: self.start.elapsed(),
            tag: tag.into(),
            detail: detail.into(),
            level,
        });
        if self.entries.len() > MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.seq += 1;
    }

    pub fn entries(&self) -> &VecDeque<DebugEntry> {
        &self.entries
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// The whole buffer as text, as `formatDebugLog` (the panel's Copy button).
    pub fn format(&self) -> String {
        if self.entries.is_empty() {
            return "(empty debug log)".into();
        }
        let first = self.seq - self.entries.len() as u64;
        self.entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                format!(
                    "[{:>10.1}ms] #{:>4} {}: {}",
                    e.at.as_secs_f64() * 1000.,
                    first + i as u64 + 1,
                    e.tag,
                    e.detail
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The panel's timestamp column (`formatTs`): `  12.3s`, or `1m05.0s` past a minute.
pub fn format_timestamp(at: Duration) -> String {
    let s = at.as_secs_f64();
    let m = (s / 60.).floor();
    let sec = format!("{:.1}", s % 60.);
    if m > 0. {
        format!("{m}m{sec:0>4}s")
    } else {
        format!("{sec:>6}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_is_bounded_and_numbers_entries_from_the_total() {
        let mut log = DebugLog::default();
        assert_eq!(log.format(), "(empty debug log)");
        for i in 0..(MAX_ENTRIES + 2) {
            log.push("tag", i.to_string(), LogLevel::Debug);
        }
        assert_eq!(log.entries().len(), MAX_ENTRIES);
        assert_eq!(log.entries()[0].detail, "2");
        let text = log.format();
        assert!(
            text.lines().next().unwrap().contains("#   3 tag: 2"),
            "{text}"
        );
    }

    #[test]
    fn timestamps_match_the_web_format() {
        assert_eq!(format_timestamp(Duration::from_millis(1234)), "   1.2s");
        assert_eq!(format_timestamp(Duration::from_millis(65_000)), "1m05.0s");
        assert_eq!(format_timestamp(Duration::from_millis(600_500)), "10m00.5s");
    }
}
