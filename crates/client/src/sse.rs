//! Server-sent events from the audit stream, read as the body arrives.
//!
//! Pure. [`Reader`] takes the body in whatever chunks it arrives and returns the
//! frames each chunk completes, following the event stream format: `field: value`
//! lines, a blank line ending an event, and `:` lines as comments and keep-alives.
//! [`decode`] turns a frame into what the stream delivers: an audit event, or the
//! `ruse/failure` problem that ends it. [`reconnect_delay`] is how long to wait
//! before reconnecting with `Last-Event-ID` after a disconnect.

use std::time::Duration;

use mttx_api::Problem;
use mttx_domain::audit::AuditEvent;

/// The event name the server gives the problem that ends a stream.
pub const FAILURE_EVENT: &str = "ruse/failure";

/// The first reconnect delay. Each further attempt doubles it.
pub const RECONNECT_FLOOR: Duration = Duration::from_millis(500);

/// The longest a reconnect waits.
pub const RECONNECT_CEILING: Duration = Duration::from_secs(30);

/// One complete event from the stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The event's `id` field, if it sent one.
    pub id: Option<String>,
    /// The event's `event` field. Absent for the default event.
    pub event: Option<String>,
    /// The `data` lines joined with newlines.
    pub data: String,
}

/// What a stream delivers, decoded from a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Event(Box<AuditEvent>),
    Failure(Box<Problem>),
}

/// Splits a body into frames. Feed it the bytes in any chunking; the frames are
/// the same however the bytes are split.
#[derive(Debug, Default)]
pub struct Reader {
    /// The line that hasn't ended yet.
    line: Vec<u8>,
    /// Whether the last byte was a carriage return, so a CRLF split across
    /// chunks ends one line.
    after_cr: bool,
    id: Option<String>,
    event: Option<String>,
    data: Vec<String>,
}

impl Reader {
    /// Reads `chunk` and returns the frames it completes.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Frame> {
        let mut frames = Vec::new();
        for &byte in chunk {
            match byte {
                b'\n' if self.after_cr => self.after_cr = false,
                b'\n' => self.end_line(&mut frames),
                b'\r' => {
                    self.end_line(&mut frames);
                    self.after_cr = true;
                }
                other => {
                    self.after_cr = false;
                    self.line.push(other);
                }
            }
        }
        frames
    }

    fn end_line(&mut self, frames: &mut Vec<Frame>) {
        let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
        if line.is_empty() {
            if let Some(frame) = self.dispatch() {
                frames.push(frame);
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line.as_str(), ""),
        };
        match field {
            "id" if !value.contains('\0') => self.id = Some(value.to_owned()),
            "event" => self.event = Some(value.to_owned()),
            "data" => self.data.push(value.to_owned()),
            _ => {}
        }
    }

    /// Ends the event being read. An event with no data lines is not delivered.
    fn dispatch(&mut self) -> Option<Frame> {
        let id = self.id.take();
        let event = self.event.take();
        let lines = std::mem::take(&mut self.data);
        (!lines.is_empty()).then(|| Frame {
            id,
            event,
            data: lines.join("\n"),
        })
    }
}

/// What a frame delivers. `Ok(None)` for a frame of an event the stream doesn't
/// define, which is skipped.
pub fn decode(frame: &Frame) -> Result<Option<Item>, serde_json::Error> {
    match frame.event.as_deref() {
        None | Some("message") => {
            serde_json::from_str(&frame.data).map(|event| Some(Item::Event(event)))
        }
        Some(FAILURE_EVENT) => {
            serde_json::from_str(&frame.data).map(|problem| Some(Item::Failure(Box::new(problem))))
        }
        Some(_) => Ok(None),
    }
}

/// How long to wait before reconnect attempt `attempt` (counted from zero):
/// the floor, doubling each attempt, never more than the ceiling.
pub fn reconnect_delay(attempt: u32) -> Duration {
    let doubled = RECONNECT_FLOOR.saturating_mul(2_u32.saturating_pow(attempt.min(16)));
    doubled.min(RECONNECT_CEILING)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]
mod tests {
    use std::fmt::Write as _;

    use http::StatusCode;

    use super::*;

    fn without(text: &str, banned: &[char]) -> String {
        text.chars().filter(|c| !banned.contains(c)).collect()
    }

    /// The wire form of `frames`: each field on its own line, a blank line after each event.
    fn encode(frames: &[Frame]) -> String {
        let mut out = String::new();
        for frame in frames {
            if let Some(id) = &frame.id {
                writeln!(out, "id: {id}").unwrap();
            }
            if let Some(event) = &frame.event {
                writeln!(out, "event: {event}").unwrap();
            }
            for line in frame.data.split('\n') {
                writeln!(out, "data: {line}").unwrap();
            }
            out.push('\n');
        }
        out
    }

    fn read_in_two(text: &[u8], split: usize) -> Vec<Frame> {
        let split = split % (text.len() + 1);
        let mut reader = Reader::default();
        let mut frames = reader.push(&text[..split]);
        frames.extend(reader.push(&text[split..]));
        frames
    }

    #[tear_pbt::test]
    fn frames_read_back_the_same_however_the_body_is_chunked(
        events: Vec<(String, String)>,
        split: u32,
    ) {
        let frames: Vec<Frame> = events
            .iter()
            .map(|(id, data)| Frame {
                id: Some(without(id, &['\r', '\n', '\0'])),
                event: None,
                data: without(data, &['\r']),
            })
            .collect();
        let text = encode(&frames);

        let whole = Reader::default().push(text.as_bytes());
        assert_eq!(whole, frames);
        assert_eq!(read_in_two(text.as_bytes(), split as usize), frames);
    }

    #[tear_pbt::test]
    fn a_crlf_body_reads_the_same_as_an_lf_body(events: Vec<(String, String)>) {
        let frames: Vec<Frame> = events
            .iter()
            .map(|(id, data)| Frame {
                id: Some(without(id, &['\r', '\n', '\0'])),
                event: Some(without(id, &['\r', '\n', '\0'])),
                data: without(data, &['\r']),
            })
            .collect();
        let lf = encode(&frames);
        let crlf = lf.replace('\n', "\r\n");

        assert_eq!(Reader::default().push(crlf.as_bytes()), frames);
        assert_eq!(read_in_two(crlf.as_bytes(), crlf.len() / 2), frames);
    }

    #[tear_pbt::test]
    fn comments_and_keep_alives_deliver_nothing(text: String) {
        let comment = format!(": {}\n\n", without(&text, &['\r', '\n']));
        assert!(Reader::default().push(comment.as_bytes()).is_empty());
        assert!(Reader::default().push(b":\n\n").is_empty());
    }

    #[tear_pbt::test]
    fn an_event_without_data_is_not_delivered(id: String) {
        let text = format!(
            "id: {}\nevent: ruse/failure\n\n",
            without(&id, &['\r', '\n', '\0'])
        );
        assert!(Reader::default().push(text.as_bytes()).is_empty());
    }

    #[tear_pbt::test]
    fn a_failure_decodes_to_the_problem_it_was_sent_as(code: String, detail: String) {
        let problem = Problem::new(StatusCode::UNAUTHORIZED, code, detail);
        let frame = Frame {
            id: None,
            event: Some(FAILURE_EVENT.to_owned()),
            data: serde_json::to_string(&problem).unwrap(),
        };
        assert_eq!(
            decode(&frame).unwrap(),
            Some(Item::Failure(Box::new(problem)))
        );
    }

    #[tear_pbt::test]
    fn an_event_the_stream_does_not_define_is_skipped(data: String) {
        let frame = Frame {
            id: None,
            event: Some("something/else".to_owned()),
            data,
        };
        assert_eq!(decode(&frame).unwrap(), None);
    }

    #[tear_pbt::test]
    fn reconnect_delays_grow_and_stay_within_the_ceiling(attempt: u32) {
        let delay = reconnect_delay(attempt);
        assert!(delay <= RECONNECT_CEILING);
        assert!(delay <= reconnect_delay(attempt.saturating_add(1)));
        assert_eq!(reconnect_delay(0), RECONNECT_FLOOR);
    }
}
