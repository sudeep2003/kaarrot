use std::path::Path;

pub const TERMINAL_SPECS: &[(&str, &[&str])] = &[
    ("gnome-terminal", &["--working-directory"]),
    ("konsole", &["--workdir"]),
    ("xfce4-terminal", &["--working-directory"]),
    ("kitty", &["--directory"]),
    ("alacritty", &["--working-directory"]),
    ("wezterm", &["start", "--cwd"]),
];

#[must_use]
pub fn working_dir_flags(program: &str) -> Option<&'static [&'static str]> {
    let file_name = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program);
    let name = file_name.strip_suffix(".wrapper").unwrap_or(file_name);
    TERMINAL_SPECS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, flags)| *flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_programs_map_to_their_flags() {
        let cases = [
            ("konsole", Some(&["--workdir"][..])),
            ("gnome-terminal", Some(&["--working-directory"][..])),
            ("kitty", Some(&["--directory"][..])),
            ("alacritty", Some(&["--working-directory"][..])),
            ("xfce4-terminal", Some(&["--working-directory"][..])),
            ("wezterm", Some(&["start", "--cwd"][..])),
            ("x-terminal-emulator", None),
            ("xterm", None),
            ("", None),
        ];
        for (program, expected) in cases {
            assert_eq!(working_dir_flags(program), expected, "program: {program}");
        }
    }

    #[test]
    fn absolute_paths_match_on_the_file_name() {
        let cases = [
            ("/usr/bin/konsole", Some(&["--workdir"][..])),
            ("/opt/kitty/bin/kitty", Some(&["--directory"][..])),
            ("/usr/local/bin/xterm", None),
        ];
        for (program, expected) in cases {
            assert_eq!(working_dir_flags(program), expected, "program: {program}");
        }
    }

    #[test]
    fn debian_wrapper_scripts_match_the_terminal_they_wrap() {
        let cases = [
            ("gnome-terminal.wrapper", Some(&["--working-directory"][..])),
            (
                "/usr/bin/gnome-terminal.wrapper",
                Some(&["--working-directory"][..]),
            ),
            ("xterm.wrapper", None),
        ];
        for (program, expected) in cases {
            assert_eq!(working_dir_flags(program), expected, "program: {program}");
        }
    }

    #[test]
    fn every_spec_resolves_to_its_own_flags() {
        for (program, flags) in TERMINAL_SPECS {
            assert_eq!(working_dir_flags(program), Some(*flags));
        }
    }
}
