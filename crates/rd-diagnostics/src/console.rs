//! Where the plain log lines go: standard error, without the archive password a quoted release
//! name may carry (RD-1640-03).
//!
//! The capture layer redacts field by field (`capture::redact_field`); the formatter that writes
//! for a terminal or a service manager has no such step. It hands over one whole line per event,
//! which is what is masked here.

use std::io::{self, Write};

/// The writer of the service's formatter: `fmt::layer().with_writer(rd_diagnostics::console)`.
#[must_use]
pub fn console() -> Console<io::Stderr> {
    Console(io::stderr())
}

/// Passes each write on with [`rd_core::mask_password_marker`] applied.
pub struct Console<W>(W);

impl<W: Write> Write for Console<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .write_all(rd_core::mask_password_marker(&String::from_utf8_lossy(bytes)).as_bytes())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        sync::{Arc, Mutex},
    };

    use super::Console;

    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl Write for Written {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("lines").extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_formatted_line_loses_the_password_of_a_name_in_a_field_a_span_and_an_error() {
        let written = Written::default();
        let lines = written.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || Console(lines.clone()))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!("job", package = "Span{{rd1640-marker}}");
            let _entered = span.enter();
            tracing::warn!(
                path = ?std::path::Path::new("/in/Field{{rd1640-marker}}.nzb"),
                error = %"move /in/Error{{rd1640-marker}}.nzb: denied",
                "not moved"
            );
        });
        let written = String::from_utf8(written.0.lock().expect("lines").clone()).expect("text");
        assert!(written.contains("not moved"), "{written}");
        assert!(written.contains("[redacted]"), "{written}");
        assert!(!written.contains("rd1640-marker"), "{written}");
    }
}
