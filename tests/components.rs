//! How the chat draws a reply's components (specs/components.md), checked by screenshot: the app shows a
//! conversation (--open-conversation) whose reply holds the component, support/screen.py grabs the
//! X display and reports the lines, backgrounds and text it finds, and the checks here judge them.
//! Needs an X display (xvfb-run) with its accessibility bus.

mod support;

use support::word;

use std::path::Path;

use serde_json::{Value, json};
use support::{App, eventually};

/// Summed RGB difference over which two backgrounds are distinct.
const DISTINCT: i64 = 8;
/// The least space between a cell's text and its lines that counts as padding.
const PADDING: i64 = 3;

/// COMP-1
#[tokio::test]
async fn a_table_reads_as_a_grid() {
    let columns = [word(), word(), word()].map(|w| format!("{}{w}", w[..1].to_uppercase()));
    let long = (0..12).map(|_| word()).collect::<Vec<_>>().join(" "); // wraps over several lines in its cell
    let rows = [[word(), word(), long.clone()], [word(), word(), word()], [word(), word(), word()]];
    let table = json!({"type": "table", "columns": columns, "rows": rows});
    let session = format!("conversation-{}", word());
    let history = [json!({"time": 1_700_000_000, "said": "Compare them", "reply": "Here.", "details": table.to_string(), "session": session})];
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    let sent = format!("a reply with the table {table}");

    let seen = screenshot(&app, &columns, "COMP-1", &sent).await;
    let png = app.work.path().join("comp-1.png");
    let at = format!("(screenshot: {})", png.display());

    let outline = &seen["outline"];
    assert!(outline.is_object(), "COMP-1: sent {sent}; expected an outline around the table, a hairline rectangle about {} px; found no such rectangle, only these lines about as wide as it (row, from x, to x): {} {at}",
        seen["size"], seen["lines_about_as_long_as_the_table"]);

    let found = seen["rows"].as_array().unwrap();
    assert_eq!(found.len(), 1 + rows.len(), "COMP-1: sent {sent}; expected a hairline line between each of its {} rows (header and {} body rows), so {} rows inside the outline; found lines at y {} inside the outline {outline} {at}",
        1 + rows.len(), rows.len(), 1 + rows.len(), seen["row_lines"]);

    for (i, row) in found.iter().enumerate() {
        let lines = row["column_lines"].as_array().unwrap();
        assert_eq!(lines.len(), columns.len() - 1, "COMP-1: sent {sent}; expected a hairline line between each of its {} columns in every row; row {i} (y {} to {}) has column lines at x {lines:?} {at}",
            columns.len(), row["top"], row["bottom"]);
        assert_eq!(lines, found[0]["column_lines"].as_array().unwrap(), "COMP-1: sent {sent}; expected the column lines to line up in every row; row {i} has them at x {lines:?}, the header at x {} {at}",
            found[0]["column_lines"]);
    }

    let header = &found[0]["background"];
    for (i, row) in found.iter().enumerate().skip(1) {
        assert!(difference(header, &row["background"]) > DISTINCT, "COMP-1: sent {sent}; expected the header row's background distinct from the body rows'; the header's is {header}, body row {i}'s {} {at}",
            row["background"]);
    }

    for (i, row) in found.iter().enumerate() {
        for (j, cell) in row["cells"].as_array().unwrap().iter().enumerate() {
            let [x0, y0, x1, y1] = numbers(&cell["edges"]);
            assert!(cell["text"].is_array(), "COMP-1: sent {sent}; expected text in the cell at row {i}, column {j} (x {x0} to {x1}, y {y0} to {y1}); found none {at}");
            let [tx0, ty0, tx1, ty1] = numbers(&cell["text"]);
            let gaps = [tx0 - x0, ty0 - y0, x1 - tx1, y1 - ty1];
            assert!(gaps.iter().all(|&gap| gap >= PADDING), "COMP-1: sent {sent}; expected padding of at least {PADDING} px between each cell's text and its lines; the cell at row {i}, column {j} has its text {gaps:?} px from its lines (left, top, right, bottom) {at}");
        }
    }

    let height = |row: &Value| row["bottom"].as_i64().unwrap() - row["top"].as_i64().unwrap();
    let (wrapped, single) = (height(&found[1]), height(&found[2]).min(height(&found[3])));
    assert!(wrapped >= 2 * single, "COMP-1: sent {sent}; expected the cell holding \"{long}\" to wrap over several lines inside its row; its row is {wrapped} px high, a one-line row {single} px {at}");
}

fn numbers(value: &Value) -> [i64; 4] {
    value.as_array().unwrap().iter().map(|n| n.as_i64().unwrap()).collect::<Vec<_>>().try_into().unwrap()
}

fn difference(a: &Value, b: &Value) -> i64 {
    numbers(&json!([a[0], a[1], a[2], 0])).iter().zip(numbers(&json!([b[0], b[1], b[2], 0]))).map(|(x, y)| (x - y).abs()).sum()
}

async fn screenshot(app: &App, columns: &[String], id: &str, sent: &str) -> Value {
    let png = app.work.path().join("comp-1.png");
    std::fs::create_dir_all(png.parent().unwrap()).unwrap();
    let shot = || {
        let mut cmd = std::process::Command::new("python3");
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("support/screen.py"))
            .arg(app.pid().to_string()).arg(if id == "COMP-22" { "markdown" } else { "table" }).arg(&png).args(columns);
        app.apply_display_env(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(matches!(out.status.code(), Some(0 | 2)), "support/screen.py failed: {}", String::from_utf8_lossy(&out.stderr));
        (out.status.code() == Some(0)).then(|| serde_json::from_slice::<Value>(&out.stdout).unwrap())
    };
    assert!(eventually(async || shot().is_some()).await, "{id}: sent {sent}; expected the table on screen, its header showing {columns:?}; on screen: {:?}", app.on_screen().await);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await; // drawn, not just laid out
    shot().unwrap_or_else(|| panic!("{id}: sent {sent}; grid disappeared"))
}

/// COMP-22, COMP-1, COMP-8
#[tokio::test]
async fn markdown_tables_in_text_card_and_nested_blocks() {
    let value = word();
    // Different heights let the screenshot probe distinguish the two grids.
    let grids = [false, true].map(|card| {
        let columns = std::array::from_fn::<_, 4, _>(|_| word());
        let [before, after, extra, short] = std::array::from_fn(|_| word());
        let bold = if card { "X" } else { "A" };
        let tail = if card { "|E|F|G|H|\n" } else { "" };
        let md = format!("{before}\n\n|{}|\n|:--|:-:|--:|---|\n|**{bold}**|B|C|D|{extra}|\n|{bold}-$name|`{short}`|\n{tail}\n{after}", columns.join("|"));
        let component = if card { json!({"type":"card","title":word(),"body":md}) }
            else { json!({"type":"text","text":md}) };
        (component, columns, before, after, extra, short, bold, if card { 4 } else { 3 })
    });
    let [a,b,c,d,e,f,g,h] = std::array::from_fn(|_| word());
    let md = format!("> |{a}|{b}|\n> |---|---|\n> |{c}|{d}|\n\n- |{e}|{f}|\n  |---|---|\n  |{g}|{h}|");
    let reply = json!({"type":"stack","children":[
        {"type":"input","id":"name","value":value},
        grids[0].0, grids[1].0, {"type":"text","text":md}
    ]});
    let session = word();
    let history = [json!({"time":1_700_000_000,"said":"Compare","reply":"Here.","details":reply.to_string(),"session":session})];
    let app = App::start("claude", &[("OPEN_CONVERSATION", &session)], &history).await;
    let rows = [format!("{a}│{b}"),format!("{c}│{d}"),format!("{e}│{f}"),format!("{g}│{h}")];
    assert!(eventually(async || {
        let out = support::desktop(app.pid(), &["name-lines"]).await;
        let screen = String::from_utf8_lossy(&out.stdout);
        rows.iter().all(|row| screen.lines().any(|line| {
            let compact = line.split_whitespace().collect::<String>();
            compact.contains(row) && rows.iter().filter(|r| compact.contains(*r)).count() == 1
        }))
    }).await, "COMP-22: sent {reply}; expected one line per quoted/list row {rows:?}; saw {:?}", app.on_screen().await);

    for (component, columns, before, after, extra, short, bold, count) in grids {
        let seen = screenshot(&app, &columns, "COMP-22", &reply.to_string()).await;
        let screen = app.on_screen().await;
        let did = format!("COMP-22: sent {reply}; checking {component}; saw {screen:?}");
        for label in [bold, &short, &format!("{bold}-{value}")] {
            assert!(screen.iter().any(|s| s == label), "{did}; expected rendered cell {label:?}");
        }
        let all = screen.join("\n");
        assert!(!all.contains(&extra) && all.contains(&before) && all.contains(&after)
            && all.find(&before) < all.find(&columns[0]) && all.find(&columns[0]) < all.find(&after),
            "{did}; expected grid between surrounding paragraphs without surplus cell {extra}");
        assert!(seen["outline"].is_object() && seen["rows"].as_array().is_some_and(|rows|
            rows.len() == count && rows.iter().all(|r| r["cells"].as_array().is_some_and(|c| c.len() == 4))),
            "{did}; expected outlined {count} by 4 grid; measured {seen}");
        for (j, align) in ["left", "centre", "right", "left"].iter().enumerate() {
            let cell = &seen["rows"][1]["cells"][j];
            assert!(cell["text"].is_array(), "{did}; expected visible cell {j}, measured {cell}");
            let [l, _, r, _] = numbers(&cell["edges"]);
            let [x, _, y, _] = numbers(&cell["text"]);
            let offset = (x-l) - (r-y);
            assert!(match *align {
                "left" => offset < -5,
                "right" => offset > 5,
                _ => offset.abs() <= 5,
            }, "{did}; expected {align} alignment in column {j}; measured {cell}");
            if j >= 2 {
                let last = &seen["rows"][2]["cells"][j];
                assert!(!last["text"].is_array(), "{did}; expected empty trailing cell {j}; measured {last}");
            }
        }
    }
}
