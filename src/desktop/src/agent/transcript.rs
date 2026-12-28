use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

const CHUNK: usize = 8192;

/// Like lines().rev().find_map(), bounded by the longest line examined.
pub(super) fn latest<T>(path: impl AsRef<Path>, mut find: impl FnMut(&str) -> Option<T>) -> Option<T> {
    let file = File::open(path).ok()?;
    // Ignore anything appended while scanning.
    let end = file.metadata().ok()?.len();
    let mut offset = end;
    let mut chunk = [0; CHUNK];
    let mut line = Vec::new();
    let mut terminated = false;
    let mut visit = |bytes: &mut Vec<u8>, terminated| {
        bytes.reverse();
        if terminated && bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        std::str::from_utf8(bytes).ok().and_then(&mut find)
    };
    while offset > 0 {
        let len = offset.min(CHUNK as u64) as usize;
        offset -= len as u64;
        file.read_exact_at(&mut chunk[..len], offset).ok()?;
        for (i, &byte) in chunk[..len].iter().enumerate().rev() {
            if byte != b'\n' {
                line.push(byte);
            } else {
                if offset + i as u64 + 1 != end && let Some(found) = visit(&mut line, terminated) {
                    return Some(found);
                }
                line.clear();
                terminated = true;
            }
        }
    }
    if end == 0 { None } else { visit(&mut line, terminated) }
}

/// Copies the session [old] in [source] into [into] as the session [new]: all of it, or with [last], a field and its
/// value, up to the record that has it, which it must have.
pub(super) fn copy(source: &Path, into: &Path, old: &str, new: &str, last: Option<(&str, &str)>) -> io::Result<()> {
    let file = File::open(source)?;
    let len = file.metadata()?.len();
    let mut reader = BufReader::new(file.take(len));
    let mut temp = tempfile::NamedTempFile::new_in(into.parent().unwrap())?;
    let mut writer = BufWriter::new(&mut temp);
    let mut line = String::new();
    let mut cut = false;
    while !cut && reader.read_line(&mut line)? != 0 {
        let mut record = serde_json::from_str::<serde_json::Value>(&line).unwrap_or_default();
        cut = last.is_some_and(|(field, value)| record[field] == value);
        // Session IDs inside messages and tool arguments are part of the conversation.
        if record["sessionId"] == old {
            record["sessionId"] = new.into();
            writeln!(writer, "{record}")?;
        } else {
            writer.write_all(line.as_bytes())?;
        }
        line.clear();
    }
    if last.is_some() && !cut {
        return Err(io::Error::new(io::ErrorKind::NotFound, "the session no longer has that point"));
    }
    if !cut && reader.get_ref().limit() != 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    writer.flush()?;
    drop(writer);
    temp.persist(into)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn matches_reversed_lines_even_across_chunks() {
        let file = NamedTempFile::new().unwrap();
        let long = format!("first\n{}é{}", "x".repeat(CHUNK * 2), "y".repeat(CHUNK - 1));
        for text in ["", "\n", "\n\n", "a\r\nb\r", "a\nb\n", &long] {
            std::fs::write(file.path(), text).unwrap();
            let mut expected = text.lines().rev();
            latest(file.path(), |line| {
                assert_eq!(Some(line), expected.next());
                None::<()>
            });
            assert_eq!(expected.next(), None);
        }
        let path = file.path().to_owned();
        drop(file);
        assert_eq!(latest(path, |_| Some(())), None);
    }

    #[test]
    fn scans_a_large_file_without_a_match_then_stops_at_the_latest_match() {
        let mut file = NamedTempFile::new().unwrap();
        let block = "not json\n".repeat(1024);
        for _ in 0..2048 {
            file.write_all(block.as_bytes()).unwrap();
        }
        let mut seen = 0;
        assert_eq!(latest(file.path(), |line| {
            seen += 1;
            line.parse::<usize>().ok()
        }), None);
        assert_eq!(seen, 2048 * 1024);
        write!(file, "1\n2\n{}", block).unwrap();
        let path = file.path().to_owned();
        let mut calls = 0;
        assert_eq!(latest(path, |line| {
            calls += 1;
            if calls == 1 {
                writeln!(file, "3").unwrap();
            }
            line.parse::<usize>().ok()
        }), Some(2));
        assert_eq!(calls, 1025);
    }
}
