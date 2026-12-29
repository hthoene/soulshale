//! Lines of plain console input (pipes, containers, the browser's stream), read the same way by
//! every program shell.

use std::io::BufRead;

/// What [`read_line`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// A line without its line break.
    Text(String),
    /// A line that is not valid UTF-8, left out with a warning: a garbled command must not run.
    Skipped,
    /// The end of the input, or an error that ends it (with a warning).
    End,
}

/// Reads the next line of `input`.
pub fn read_line(input: &mut impl BufRead) -> Line {
    let mut bytes = Vec::new();
    match input.read_until(b'\n', &mut bytes) {
        Ok(0) => return Line::End,
        Ok(_) => {}
        Err(e) => {
            log::warn!("The console stopped reading: {e}");
            return Line::End;
        }
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if let Ok(line) = String::from_utf8(bytes) {
        Line::Text(line)
    } else {
        log::warn!("Ignored a line of console input that is not valid UTF-8");
        Line::Skipped
    }
}

/// The lines of `input` up to its end, without the skipped ones.
pub fn lines(mut input: impl BufRead) -> impl Iterator<Item = String> {
    std::iter::from_fn(move || {
        loop {
            match read_line(&mut input) {
                Line::Text(line) => return Some(line),
                Line::Skipped => {}
                Line::End => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Read};

    /// Input whose every read fails after `0`.
    struct Broken(&'static [u8]);

    impl Read for Broken {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.read(buf)? {
                0 => Err(std::io::Error::other("broken")),
                n => Ok(n),
            }
        }
    }

    #[test]
    fn reads_on_after_a_bad_line_and_ends_at_an_error() {
        let input = b"list\r\nsay gr\xfcn\n\nstop";
        let got: Vec<String> = super::lines(&input[..]).collect();
        assert_eq!(got, ["list", "", "stop"]);
        let got: Vec<String> = super::lines(BufReader::new(Broken(b"\xff\nlist\n"))).collect();
        assert_eq!(got, ["list"]);
    }
}
