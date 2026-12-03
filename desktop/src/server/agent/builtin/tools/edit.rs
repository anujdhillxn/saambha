//! The edit tool, as pi's: each edit's old text must be in the file once. Where it isn't exactly, it's
//! looked for again as fuzzy matching sees the file (see [normalize]), and the lines it touches are
//! rewritten from that view, while the rest of the file stays as it was.

use std::path::Path;

use serde_json::Value;

use super::text;

/// Applies [edits] to the file at [path], all matched against the file as it was, or none of them.
pub fn apply(path: &Path, edits: Option<&Vec<Value>>) -> Result<String, String> {
    let edits = edits.filter(|edits| !edits.is_empty()).ok_or("no edits")?;
    let original = std::fs::read_to_string(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let fuzzy = normalize(&original);
    let mut replacements = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        let (old, new) = (text(edit, "oldText")?, text(edit, "newText")?);
        if old.is_empty() {
            return Err(format!("edits[{i}].oldText is empty"));
        }
        let unique = |found: Vec<usize>| match found[..] {
            [at] => Ok(Some(at)),
            [] => Ok(None),
            _ => Err(format!("edits[{i}].oldText is in {} {} times: include more of the text around it", path.display(), found.len())),
        };
        if let Some(at) = unique(original.match_indices(old).map(|(at, _)| at).collect())? {
            replacements.push((at, at + old.len(), new.to_string()));
            continue;
        }
        let old = normalize(old);
        match unique(fuzzy.match_indices(&old).map(|(at, _)| at).collect())? {
            Some(at) => replacements.push(widen(&original, &fuzzy, at, at + old.len(), new)),
            None => return Err(format!("edits[{i}].oldText isn't in {}", path.display())),
        }
    }
    replacements.sort_by_key(|(start, ..)| *start);
    if replacements.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err("edits overlap: merge them into one".into());
    }
    let mut edited = original;
    for (start, end, new) in replacements.iter().rev() {
        edited.replace_range(start..end, new);
    }
    std::fs::write(path, edited).map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(format!("Successfully replaced {} block(s) in {}.", edits.len(), path.display()))
}

/// [text] as fuzzy matching sees it: without spaces at the ends of lines, and with typographic quotes,
/// dashes and spaces as plain ones. Each line stays a line, so a line of it is that line of [text].
fn normalize(text: &str) -> String {
    let plain = |c| match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
        c => c,
    };
    text.split('\n').map(|line| line.trim_end().chars().map(plain).collect::<String>()).collect::<Vec<_>>().join("\n")
}

/// The replacement of [fuzzy]'s [start..end] by [new], made on [original]: the whole lines it touches,
/// rewritten from [fuzzy].
fn widen(original: &str, fuzzy: &str, start: usize, end: usize, new: &str) -> (usize, usize, String) {
    let from = fuzzy[..start].rfind('\n').map_or(0, |at| at + 1);
    let to = fuzzy[end..].find('\n').map_or(fuzzy.len(), |at| end + at);
    let text = format!("{}{new}{}", &fuzzy[from..start], &fuzzy[end..to]);
    let (first, last) = (fuzzy[..from].matches('\n').count(), fuzzy[..to].matches('\n').count());
    (line(original, first).0, line(original, last).1, text)
}

/// Where line [n] (from 0) of [text] starts and ends, without its newline.
fn line(text: &str, n: usize) -> (usize, usize) {
    let start = if n == 0 { 0 } else { text.match_indices('\n').nth(n - 1).map_or(text.len(), |(at, _)| at + 1) };
    (start, text[start..].find('\n').map_or(text.len(), |at| start + at))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// [text] after [edits], or why they weren't made (and then the file is unchanged).
    fn edit(text: &str, edits: Value) -> Result<String, String> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, text).unwrap();
        let done = apply(&file, edits.as_array());
        let after = std::fs::read_to_string(&file).unwrap();
        if done.is_err() {
            assert_eq!(after, text);
        }
        done.map(|_| after)
    }

    fn replace(old: &str, new: &str) -> Value {
        json!({"oldText": old, "newText": new})
    }

    #[test]
    fn each_unique_text_is_replaced() {
        let edits = json!([replace("Be brief.", "Be very brief."), replace("kind", "nice")]);

        assert_eq!(edit("Be brief.\nUse bash.\nBe kind.\n", edits), Ok("Be very brief.\nUse bash.\nBe nice.\n".into()));
    }

    #[test]
    fn nothing_changes_unless_every_text_is_found_once() {
        assert!(edit("a b a", json!([replace("a", "x")])).unwrap_err().contains("2 times"));
        assert!(edit("a b a", json!([replace("b", "x"), replace("c", "y")])).unwrap_err().contains("edits[1].oldText isn't in"));
        assert!(edit("a b a", json!([replace("a b", "x"), replace("b a", "y")])).unwrap_err().contains("overlap"));
        assert_eq!(edit("a", json!([replace("", "x")])), Err("edits[0].oldText is empty".into()));
    }

    #[test]
    fn spaces_at_line_ends_dont_stop_a_match_and_other_lines_keep_theirs() {
        let text = "keep   \nalarm at 7  \nsnooze 5\t\nkeep too  \n";

        let edited = edit(text, json!([replace("alarm at 7\nsnooze 5", "alarm at 8\nsnooze 10")]));

        assert_eq!(edited, Ok("keep   \nalarm at 8\nsnooze 10\nkeep too  \n".into()));
    }

    #[test]
    fn typographic_quotes_dashes_and_spaces_match_plain_ones() {
        let text = "Say \u{201C}done\u{201D} \u{2014} it\u{2019}s\u{00A0}fine.\nnext";

        assert_eq!(edit(text, json!([replace("Say \"done\" - it's fine.", "Say ok.")])), Ok("Say ok.\nnext".into()));
        assert!(edit("it\u{2019}s, it\u{2019}s", json!([replace("it's", "x")])).unwrap_err().contains("2 times"));
    }

    #[test]
    fn a_fuzzy_match_widens_to_whole_lines() {
        assert_eq!(edit("a\nb  c  \nd", json!([replace("c\n", "x\n"), replace("a", "y")])), Ok("y\nb  x\nd".into()));
        assert_eq!(edit("a\nprefix x  \nd", json!([replace("x\nd", "z")])), Ok("a\nprefix z".into()));
    }
}
