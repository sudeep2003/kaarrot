use std::borrow::Cow;
use std::fmt::{self, Write as _};
use std::io::{self, Write};

#[derive(Debug)]
pub(crate) enum Outcome {
    Written,
    Closed,
    Failed(io::Error),
}

pub(crate) fn write_to(w: &mut impl Write, args: fmt::Arguments<'_>, newline: bool) -> Outcome {
    let result = w
        .write_fmt(args)
        .and_then(|()| if newline { w.write_all(b"\n") } else { Ok(()) });
    match result {
        Ok(()) => Outcome::Written,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Outcome::Closed,
        Err(e) => Outcome::Failed(e),
    }
}

pub(crate) fn emit(args: fmt::Arguments<'_>, newline: bool) {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    match write_to(&mut lock, args, newline) {
        Outcome::Written => {}
        Outcome::Closed => std::process::exit(0),
        Outcome::Failed(e) => {
            let _ = writeln!(io::stderr(), "error: could not write output: {e}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn terminal_safe(text: &str) -> Cow<'_, str> {
    let needs_escape = |c: char| c.is_control() && c != '\n' && c != '\t';
    if !text.chars().any(needs_escape) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        if !needs_escape(c) {
            out.push(c);
        } else if c == '\r' {
            out.push_str("\\r");
        } else if u32::from(c) < 0x100 {
            let _ = write!(out, "\\x{:02x}", u32::from(c));
        } else {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_are_shown_not_sent() {
        let hostile = "invoice \x1b]0;PWNED\x07\x1b[2K\x1b[1Afake\r\u{9b}31m \x7f";
        let shown = terminal_safe(hostile);
        assert!(!shown.chars().any(|c| c.is_control()), "{shown:?}");
        assert_eq!(shown, r"invoice \x1b]0;PWNED\x07\x1b[2K\x1b[1Afake\r\x9b31m \x7f");
    }

    #[test]
    fn ordinary_text_passes_through_untouched() {
        let text = "Subject: Grüße — 你好\n\tline two";
        assert!(matches!(terminal_safe(text), Cow::Borrowed(t) if t == text));
    }

    struct Failing(io::ErrorKind);

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(self.0))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_pipe_is_the_end_of_output_not_a_failure() {
        let outcome = write_to(&mut Failing(io::ErrorKind::BrokenPipe), format_args!("x"), true);
        assert!(matches!(outcome, Outcome::Closed), "{outcome:?}");
    }

    #[test]
    fn any_other_write_error_is_a_failure() {
        let outcome = write_to(&mut Failing(io::ErrorKind::PermissionDenied), format_args!("x"), true);
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    }

    #[test]
    fn output_is_written_exactly_as_println_would() {
        let mut buf = Vec::new();
        let name = "shop";
        assert!(matches!(write_to(&mut buf, format_args!("site {name}"), true), Outcome::Written));
        assert!(matches!(write_to(&mut buf, format_args!("a{}", 1), false), Outcome::Written));
        assert_eq!(String::from_utf8(buf).unwrap(), "site shop\na1");
    }

    #[cfg(windows)]
    #[test]
    fn windows_pipe_errors_map_to_broken_pipe() {
        for code in [109, 232] {
            assert_eq!(io::Error::from_raw_os_error(code).kind(), io::ErrorKind::BrokenPipe, "os error {code}");
        }
    }
}
