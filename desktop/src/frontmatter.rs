//! The `key: value` lines between the `---` lines that start a markdown file (a skill's SKILL.md, an
//! agent's AGENT.md), and the text after them.

/// [text]'s fields, in order, values unquoted, and its body; None if it doesn't start with frontmatter.
pub fn parse(text: &str) -> Option<(Vec<(String, String)>, &str)> {
    let rest = text.strip_prefix("---")?.strip_prefix('\n').or_else(|| text.strip_prefix("---\r\n"))?;
    let (head, body) = match rest.split_once("\n---") {
        Some((head, after)) => (head, after.split_once('\n').map_or("", |(_, body)| body)),
        None if rest.starts_with("---") => ("", rest.split_once('\n').map_or("", |(_, body)| body)),
        None => return None,
    };
    let fields = head.lines().filter_map(|line| {
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
        Some((key.trim().to_string(), value.to_string()))
    }).collect();
    Some((fields, body))
}

/// The value of [key] among [fields].
pub fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_then_body() {
        let (fields, body) = parse("---\nname: code\ndescription: \"Says: hi\"\ntools: Read, Bash\n---\nYou implement.\n").unwrap();

        assert_eq!(field(&fields, "name"), Some("code"));
        assert_eq!(field(&fields, "description"), Some("Says: hi"));
        assert_eq!(field(&fields, "tools"), Some("Read, Bash"));
        assert_eq!(body, "You implement.\n");
    }

    #[test]
    fn none_without_frontmatter() {
        assert_eq!(parse("# Just text\n"), None);
        assert_eq!(parse("---\nname: never closed\n"), None);
    }

    #[test]
    fn empty_frontmatter_and_body() {
        assert_eq!(parse("---\n---\n"), Some((vec![], "")));
    }
}
