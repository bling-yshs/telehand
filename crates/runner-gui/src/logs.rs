//! The log shown in the window: tracing writes each line to a channel that
//! the UI drains.

use std::io;
use std::sync::mpsc::{self, Receiver, Sender};

use tracing_subscriber::fmt::MakeWriter;

/// Sends the log to the returned receiver, a line at a time.
pub fn init() -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_timer(tracing_subscriber::fmt::time::ChronoLocal::new(
            "%H:%M:%S".into(),
        ))
        .with_target(false)
        .with_ansi(false)
        .with_writer(Lines(tx))
        .init();
    rx
}

struct Lines(Sender<String>);

impl<'a> MakeWriter<'a> for Lines {
    type Writer = LineWriter;

    fn make_writer(&'a self) -> LineWriter {
        LineWriter {
            tx: self.0.clone(),
            buf: Vec::new(),
        }
    }
}

/// Collects one event's output and sends its lines when dropped.
struct LineWriter {
    tx: Sender<String>,
    buf: Vec<u8>,
}

impl io::Write for LineWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for LineWriter {
    fn drop(&mut self) {
        for line in String::from_utf8_lossy(&self.buf).lines() {
            let _ = self.tx.send(line.to_string());
        }
    }
}
