//! The agent's replies, in markdown, as Pango markup for the chat's labels, parsed by pulldown-cmark:
//! headings, bold, italics, strikethrough, code, links, lists, quotes and (one row a line) tables.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// [text] (markdown) as Pango markup.
pub fn to_pango(text: &str) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut out = String::new();
    let mut lists: Vec<Option<u64>> = Vec::new(); // each open list's next number, None if bulleted
    let mut quotes = 0;
    let mut cells = 0; // in the table row being written
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    let size = if level <= HeadingLevel::H2 { "large" } else { "medium" };
                    out.push_str(&format!("<span size=\"{size}\" weight=\"bold\">"));
                }
                Tag::BlockQuote(_) => {
                    quotes += 1;
                    out.push_str("<i>");
                }
                Tag::CodeBlock(_) => out.push_str("<tt>"),
                Tag::List(start) => {
                    line(&mut out);
                    lists.push(start);
                }
                Tag::Item => {
                    line(&mut out);
                    out.push_str(&"    ".repeat(lists.len().saturating_sub(1)));
                    match lists.last_mut() {
                        Some(Some(n)) => {
                            out.push_str(&format!("{n}. "));
                            *n += 1;
                        }
                        _ => out.push_str("• "),
                    }
                }
                Tag::Emphasis => out.push_str("<i>"),
                Tag::Strong => out.push_str("<b>"),
                Tag::Strikethrough => out.push_str("<s>"),
                Tag::Link { dest_url, .. } => out.push_str(&format!("<a href=\"{}\">", escape(&dest_url))),
                Tag::TableHead => out.push_str("<b>"),
                Tag::TableRow => cells = 0,
                Tag::TableCell => {
                    if cells > 0 {
                        out.push_str("  │  ");
                    }
                    cells += 1;
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => block(&mut out, !lists.is_empty()),
                TagEnd::Heading(_) => {
                    out.push_str("</span>");
                    block(&mut out, false);
                }
                TagEnd::BlockQuote(_) => {
                    let ends_line = out.ends_with('\n');
                    out.truncate(out.trim_end().len());
                    out.push_str("</i>");
                    quotes -= 1;
                    if ends_line {
                        block(&mut out, quotes > 0);
                    }
                }
                TagEnd::CodeBlock => {
                    out.truncate(out.trim_end_matches('\n').len());
                    out.push_str("</tt>");
                    block(&mut out, !lists.is_empty());
                }
                TagEnd::List(_) => {
                    lists.pop();
                    block(&mut out, !lists.is_empty());
                }
                TagEnd::Item => line(&mut out),
                TagEnd::Emphasis => out.push_str("</i>"),
                TagEnd::Strong => out.push_str("</b>"),
                TagEnd::Strikethrough => out.push_str("</s>"),
                TagEnd::Link => out.push_str("</a>"),
                TagEnd::TableHead => {
                    out.push_str("</b>");
                    line(&mut out);
                }
                TagEnd::TableRow => line(&mut out),
                TagEnd::Table => block(&mut out, false),
                _ => {}
            },
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => out.push_str(&escape(&text)),
            Event::Code(code) => out.push_str(&format!("<tt>{}</tt>", escape(&code))),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::Rule => {
                out.push_str("―――");
                block(&mut out, false);
            }
            Event::TaskListMarker(done) => out.push_str(if done { "☑ " } else { "☐ " }),
            _ => {}
        }
    }
    out.trim_end().to_string()
}

/// Ends the line, unless it's ended.
fn line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Ends a block: a blank line after it, or (in a list) just the line.
fn block(out: &mut String, tight: bool) {
    line(out);
    if !tight && !out.ends_with("\n\n") {
        out.push('\n');
    }
}

fn escape(text: &str) -> String {
    gtk::glib::markup_escape_text(text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_escaped() {
        assert_eq!(to_pango("a < b & c"), "a &lt; b &amp; c");
    }

    #[test]
    fn bold_italics_and_code() {
        assert_eq!(to_pango("**Done**, *really* `ls -la`"), "<b>Done</b>, <i>really</i> <tt>ls -la</tt>");
    }

    #[test]
    fn snake_case_and_lone_stars_stay() {
        assert_eq!(to_pango("open_conversation and 2 * 3"), "open_conversation and 2 * 3");
    }

    #[test]
    fn headings_lists_and_links() {
        assert_eq!(to_pango("## Steps\n- one\n  - [two](https://x.y)"),
                   "<span size=\"large\" weight=\"bold\">Steps</span>\n\n• one\n    • <a href=\"https://x.y\">two</a>");
    }

    #[test]
    fn code_blocks_are_kept_as_written() {
        assert_eq!(to_pango("Run:\n```bash\necho **hi** <x>\n```"), "Run:\n\n<tt>echo **hi** &lt;x&gt;</tt>");
    }

    #[test]
    fn numbered_lists_escapes_and_tables() {
        assert_eq!(to_pango("1. a\n2. \\*b\\*"), "1. a\n2. *b*");
        assert_eq!(to_pango("| a | b |\n|---|---|\n| 1 | 2 |"), "<b>a  │  b</b>\n1  │  2");
    }

    #[test]
    fn paragraphs_keep_a_blank_line() {
        assert_eq!(to_pango("one\n\ntwo\nthree"), "one\n\ntwo\nthree");
    }

    #[test]
    fn markup_is_always_valid() {
        for text in ["**open", "`open", "[a](b", "a **b *c** d*", "```\nx", "> q\n> > r", "<b>raw</b>", "- [x] done"] {
            assert!(gtk::pango::parse_markup(&to_pango(text), '\0').is_ok(), "{text}: {}", to_pango(text));
        }
    }
}
