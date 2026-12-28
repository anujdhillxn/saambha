//! Markdown as Pango markup for labels, parsed by pulldown-cmark:
//! headings, bold, italics, strikethrough, code, links, lists, quotes and tables, one row a line or as grids.

use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd, TextMergeStream};

#[derive(Debug, PartialEq)]
pub(crate) enum Block {
    Text(String),
    Table(Table),
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Table {
    pub alignments: Vec<Alignment>,
    pub headings: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// [text] (markdown) as Pango markup.
pub fn to_pango(text: &str) -> String {
    to_pango_with(text, str::to_string)
}

/// As to_pango, with the words in [text] as [fill] makes them, plain even where they'd be markdown.
pub(crate) fn to_pango_with(text: &str, fill: impl Fn(&str) -> String) -> String {
    write(text, fill, None)
}

pub(crate) fn blocks(text: &str, fill: impl Fn(&str) -> String) -> Vec<Block> {
    let mut blocks = Vec::new();
    let rest = write(text, fill, Some(&mut blocks));
    if !rest.is_empty() || blocks.is_empty() {
        blocks.push(Block::Text(rest));
    }
    blocks
}

/// What's after the last table is returned rather than put in [blocks], as without them it's the whole text.
fn write(text: &str, fill: impl Fn(&str) -> String, mut blocks: Option<&mut Vec<Block>>) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut out = String::new();
    let mut lists: Vec<Option<u64>> = Vec::new(); // each open list's next number, None if bulleted
    let mut quotes = 0;
    let mut cells = 0; // in the table row being written
    let mut table: Option<Table> = None;
    let mut as_is = 0; // inside links and code blocks, where bare web addresses aren't made links
    for event in TextMergeStream::new(Parser::new_ext(text, options)) {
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
                Tag::CodeBlock(_) => {
                    as_is += 1;
                    out.push_str("<tt>");
                }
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
                Tag::Link { dest_url, .. } => {
                    as_is += 1;
                    out.push_str(&format!("<a href=\"{}\">", escape(&dest_url)));
                }
                Tag::Table(alignments) => if let Some(blocks) = blocks.as_mut().filter(|_| lists.is_empty() && quotes == 0) {
                    let before = std::mem::take(&mut out);
                    if !before.is_empty() {
                        blocks.push(Block::Text(before.trim_end().to_string()));
                    }
                    table = Some(Table { alignments, ..Table::default() });
                },
                Tag::TableHead | Tag::TableCell if table.is_some() => {}
                Tag::TableRow if let Some(table) = &mut table => table.rows.push(Vec::new()),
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
                    as_is -= 1;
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
                TagEnd::Link => {
                    as_is -= 1;
                    out.push_str("</a>");
                }
                TagEnd::TableCell => if let Some(Table { headings, rows, .. }) = &mut table {
                    rows.last_mut().unwrap_or(headings).push(std::mem::take(&mut out));
                },
                TagEnd::TableHead | TagEnd::TableRow if table.is_some() => {}
                TagEnd::Table if let Some((table, blocks)) = table.take().zip(blocks.as_mut()) => blocks.push(Block::Table(table)),
                TagEnd::TableHead => {
                    out.push_str("</b>");
                    line(&mut out);
                }
                TagEnd::TableRow => line(&mut out),
                TagEnd::Table => block(&mut out, false),
                _ => {}
            },
            Event::Text(text) if as_is == 0 => out.push_str(&linkify(&fill(&text))),
            Event::Text(text) => out.push_str(&escape(&fill(&text))),
            Event::Html(text) | Event::InlineHtml(text) => out.push_str(&escape(&text)),
            Event::Code(code) => out.push_str(&format!("<tt>{}</tt>", escape(&fill(&code)))),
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

/// [text] escaped, its bare web addresses (http:// or https://) made links.
fn linkify(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = ["http://", "https://"].iter().filter_map(|scheme| rest.find(scheme)).min() {
        out.push_str(&escape(&rest[..at]));
        let end = rest[at..].find(char::is_whitespace).map_or(rest.len(), |end| at + end);
        // not the punctuation that ends a sentence or closes brackets around it
        let url = rest[at..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '"']);
        out.push_str(&format!("<a href=\"{0}\">{0}</a>", escape(url)));
        rest = &rest[at + url.len()..];
    }
    out.push_str(&escape(rest));
    out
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

    // COMP-22
    #[test]
    fn tables_are_apart_from_the_text_around_them() {
        let text = |text: &str| Block::Text(text.into());
        let table = |alignments: &[Alignment], headings: &[&str], rows: &[&[&str]]| {
            let texts = |texts: &[&str]| texts.iter().map(|text| text.to_string()).collect::<Vec<_>>();
            Block::Table(Table { alignments: alignments.to_vec(), headings: texts(headings), rows: rows.iter().map(|row| texts(row)).collect() })
        };
        let blocks = |text: &str| blocks(text, |text| text.replace("$n", "*4* | <5>"));
        assert_eq!(blocks("Two:\n\n| a | **b** |\n|---|--:|\n| `1\\|2` | [x](https://x.y) $n |\n\nand\n\n| c |\n|:-:|\n"), [
            text("Two:"),
            table(&[Alignment::None, Alignment::Right], &["a", "<b>b</b>"], &[&["<tt>1|2</tt>", "<a href=\"https://x.y\">x</a> *4* | &lt;5&gt;"]]),
            text("and"),
            table(&[Alignment::Center], &["c"], &[]),
        ]);
        assert_eq!(blocks("Right above:\n| a | b |\n|:--|---|\n| 1 |\n| 1 | 2 | 3 |\n# After"), [
            text("Right above:"),
            table(&[Alignment::Left, Alignment::None], &["a", "b"], &[&["1", ""], &["1", "2"]]),
            text("<span size=\"large\" weight=\"bold\">After</span>"),
        ]);
    }

    // COMP-22
    #[test]
    fn text_without_tables_of_its_own_is_one_block() {
        for whole in ["", "one\n\ntwo", "- in a list\n\n  | a | b |\n  |---|---|\n  | 1 | 2 |", "> | a | b |\n> |---|---|\n> | 1 | 2 |", "| a | b |"] {
            assert_eq!(blocks(whole, str::to_string), [Block::Text(to_pango(whole))], "{whole}");
        }
        assert!(to_pango("> | a | b |\n> |---|---|\n> | 1 | 2 |").contains("1  │  2"));
    }

    #[test]
    fn paragraphs_keep_a_blank_line() {
        assert_eq!(to_pango("one\n\ntwo\nthree"), "one\n\ntwo\nthree");
    }

    #[test]
    fn bare_web_addresses_are_links() {
        assert_eq!(to_pango("See https://x.y/a?b=1&c. Or [z](https://z.z)"),
                   "See <a href=\"https://x.y/a?b=1&amp;c\">https://x.y/a?b=1&amp;c</a>. Or <a href=\"https://z.z\">z</a>");
        assert_eq!(to_pango("`https://x.y`"), "<tt>https://x.y</tt>");
    }

    #[test]
    fn what_is_filled_in_is_plain_text() {
        let fill = |text: &str| text.replace("$my_id", "*a* <b>");
        assert_eq!(to_pango_with("Hi **$my_id** `$my_id`", fill), "Hi <b>*a* &lt;b&gt;</b> <tt>*a* &lt;b&gt;</tt>");
    }

    #[test]
    fn markup_is_always_valid() {
        for text in ["**open", "`open", "[a](b", "a **b *c** d*", "```\nx", "> q\n> > r", "<b>raw</b>", "- [x] done"] {
            assert!(gtk::pango::parse_markup(&to_pango(text), '\0').is_ok(), "{text}: {}", to_pango(text));
        }
    }
}
