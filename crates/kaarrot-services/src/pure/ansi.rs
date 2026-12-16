pub fn strip(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c != '\u{1b}' {
            out.push(c);
            i += 1;
            continue;
        }
        match chars.get(i + 1) {
            Some('[') => {
                let mut j = i + 2;
                while matches!(chars.get(j), Some(c) if ('0'..='?').contains(c)) {
                    j += 1;
                }
                while matches!(chars.get(j), Some(c) if (' '..='/').contains(c)) {
                    j += 1;
                }
                if matches!(chars.get(j), Some(c) if ('@'..='~').contains(c)) {
                    j += 1;
                }
                i = j;
            }
            Some(']' | 'P' | 'X' | '^' | '_') => {
                let mut j = i + 2;
                loop {
                    match chars.get(j) {
                        None => break,
                        Some('\u{7}') => {
                            j += 1;
                            break;
                        }
                        Some('\u{1b}') if chars.get(j + 1) == Some(&'\\') => {
                            j += 2;
                            break;
                        }
                        Some(_) => j += 1,
                    }
                }
                i = j;
            }
            Some(_) => i += 2,
            None => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_plain_text_through_unchanged() {
        assert_eq!(
            strip("Creating Laravel application..."),
            "Creating Laravel application..."
        );
    }

    #[test]
    fn strips_sgr_color_codes() {
        assert_eq!(strip("\x1b[36mCreating\x1b[39m"), "Creating");
    }

    #[test]
    fn strips_cursor_hide_show() {
        assert_eq!(strip("\x1b[?25lworking\x1b[?25h"), "working");
    }

    #[test]
    fn strips_cursor_movement_and_column_reset() {
        assert_eq!(strip("\x1b[2A\x1b[999Ddone"), "done");
    }

    #[test]
    fn strips_osc_terminated_by_bel() {
        assert_eq!(strip("\x1b]0;title\x07visible"), "visible");
    }

    #[test]
    fn strips_osc_terminated_by_string_terminator() {
        assert_eq!(strip("\x1b]0;title\x1b\\visible"), "visible");
    }

    #[test]
    fn strips_dcs_terminated_by_string_terminator() {
        assert_eq!(strip("\x1bPsome device payload\x1b\\visible"), "visible");
    }

    #[test]
    fn strips_apc_terminated_by_bel() {
        assert_eq!(strip("\x1b_app payload\x07visible"), "visible");
    }

    #[test]
    fn strips_two_byte_escape() {
        assert_eq!(strip("\x1b=visible"), "visible");
    }

    #[test]
    fn preserves_multi_byte_utf8_around_escapes() {
        assert_eq!(
            strip("\x1b[32m✔\x1b[39m Creating Laravel application…"),
            "✔ Creating Laravel application…"
        );
    }

    #[test]
    fn dangling_escape_at_end_of_input_is_dropped() {
        assert_eq!(strip("done\x1b"), "done");
    }

    #[test]
    fn stripping_restores_a_colourised_severity_field() {
        let coloured = "2026/09/05 18:27:06 \x1b[31m[error]\x1b[0m 1#2: bind() failed";
        assert_eq!(
            strip(coloured),
            "2026/09/05 18:27:06 [error] 1#2: bind() failed"
        );
        assert_eq!(
            crate::pure::severity::classify(&strip(coloured)),
            kaarrot_core::LogLevel::Error
        );
    }
}
