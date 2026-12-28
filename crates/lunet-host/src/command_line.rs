//! Argument boundaries for the CLI, background launcher and Windows sign-in settings.

pub const FLAGS: &[&str] = &[
    "require-d3d11",
    "auto-approve",
    "no-audio",
    "no-gamepad",
    "render-silence",
    "exit-after-session",
    "no-start",
    "no-wait",
    "tray",
    "hdr",
    "allow-clipboard",
    "match-client-mode",
    "clipboard-test",
];

/// Keep the original word so unknown options and stray text survive migration.
/// An option value can itself look like a flag.
pub fn options(arguments: &[String]) -> impl Iterator<Item = (&str, Option<&str>)> {
    let mut words = arguments.iter().map(String::as_str);
    std::iter::from_fn(move || {
        let word = words.next()?;
        let value = match word.strip_prefix("--") {
            Some(name) if !FLAGS.contains(&name) => words.next(),
            _ => None,
        };
        Some((word, value))
    })
}

/// Escape quotes and trailing backslashes for a Windows command argument.
pub fn quote_argument(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return argument.to_owned();
    }
    let mut quoted = String::from('"');
    let mut backslashes = 0;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(character);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

pub fn join_command_line(program: &str, arguments: &[String]) -> String {
    let mut line = quote_argument(program);
    for argument in arguments {
        line.push(' ');
        line.push_str(&quote_argument(argument));
    }
    line
}

/// Windows splits the program name at its closing quote or the first unquoted blank.
pub fn split_program(line: &str) -> (&str, &str) {
    let line = line.trim_start_matches([' ', '\t']);
    match line.strip_prefix('"') {
        Some(rest) => match rest.find('"') {
            Some(end) => (&rest[..end], &rest[end + 1..]),
            None => (rest, ""),
        },
        None => match line.find([' ', '\t']) {
            Some(end) => (&line[..end], &line[end..]),
            None => (line, ""),
        },
    }
}

pub fn split_command_line(line: &str) -> (String, Vec<String>) {
    let (program, rest) = split_program(line);
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut in_argument = false;
    let mut quoted = false;
    let mut backslashes = 0usize;
    for character in rest.chars() {
        match character {
            '\\' => {
                backslashes += 1;
                in_argument = true;
            }
            '"' => {
                current.extend(std::iter::repeat_n('\\', backslashes / 2));
                if backslashes % 2 == 1 {
                    current.push('"');
                } else {
                    quoted = !quoted;
                }
                backslashes = 0;
                in_argument = true;
            }
            ' ' | '\t' if !quoted => {
                current.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                if in_argument {
                    arguments.push(std::mem::take(&mut current));
                    in_argument = false;
                }
            }
            other => {
                current.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                current.push(other);
                in_argument = true;
            }
        }
    }
    current.extend(std::iter::repeat_n('\\', backslashes));
    if in_argument {
        arguments.push(current);
    }
    (program.to_owned(), arguments)
}
