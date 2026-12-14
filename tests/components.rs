//! How the chat draws a reply's components (specs/components.md), checked by screenshot: the app shows a
//! conversation (SAAMBHA_OPEN_CONVERSATION) whose reply holds the component, support/screen.py grabs the
//! X display and reports the lines, backgrounds and text it finds, and the checks here judge them.
//! Needs an X display (xvfb-run) with its accessibility bus; the screenshot is kept under target/.

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use serde_json::{Value, json};
use support::{App, eventually};

/// Summed RGB difference over which two backgrounds are distinct.
const DISTINCT: i64 = 8;
/// The least space between a cell's text and its lines that counts as padding.
const PADDING: i64 = 3;

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..7).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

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

    let png = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/comp-1.png");
    std::fs::create_dir_all(png.parent().unwrap()).unwrap();
    let shot = || {
        let mut cmd = std::process::Command::new("python3");
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("support/screen.py"))
            .arg(app.pid().to_string()).arg("table").arg(&png).args(&columns);
        app.apply_display_env(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(matches!(out.status.code(), Some(0 | 2)), "support/screen.py failed: {}", String::from_utf8_lossy(&out.stderr));
        (out.status.code() == Some(0)).then(|| serde_json::from_slice::<Value>(&out.stdout).unwrap())
    };
    assert!(eventually(async || shot().is_some()).await, "COMP-1: sent {sent}; expected the table on screen, its header showing {columns:?}; on screen: {:?}", app.on_screen().await);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await; // drawn, not just laid out
    let seen = shot().unwrap();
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
