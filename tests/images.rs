//! The `image` reply component (specs/components.md COMP-2..COMP-4): accepted and validated over HTTPS
//! (`POST /command`, with a fake Claude that always gives the same reply), and drawn in the chat, checked
//! through the accessibility tree: the image's accessible name and description, its size, and what a click
//! on it opens (a fake default viewer and browser, which log what they were given).

mod support;

use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use support::{App, HERE, desktop, eventually};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A fresh lower-case word, so nothing can be special-cased to pass.
fn word() -> String {
    let mut n = RandomState::new().hash_one(0u8);
    (0..8).map(|_| { let c = (b'a' + (n % 26) as u8) as char; n /= 26; c }).collect()
}

/// A fake Claude CLI that answers every run with the reply in its workspace's `image_reply` (kept, so
/// retries get it too), logging each run's arguments and prompt to `image_calls.jsonl`.
const FAKE_CLAUDE: &str = r#"#!/usr/bin/env bash
set -euo pipefail
input=$(cat)
session=$(cat /proc/sys/kernel/random/uuid)
jq -nc --arg input "$input" '{args: $ARGS.positional, input: $input}' --args -- "$@" >> image_calls.jsonl
reply=$(jq -c 'tojson' image_reply)
echo '{"type": "system", "subtype": "init"}'
jq -nc --argjson r "$reply" '{type: "assistant", message: {content: [{type: "text", text: $r}]}}'
jq -nc --argjson r "$reply" --arg s "$session" '{type: "result", subtype: "success", is_error: false, result: $r, session_id: $s,
  total_cost_usd: 0.01, duration_ms: 1000, num_turns: 1, usage: {input_tokens: 1, output_tokens: 1, cache_read_input_tokens: 0, cache_creation_input_tokens: 0}}'
"#;

/// Starts the app with [FAKE_CLAUDE] (in [dir]) answering [reply].
async fn with_reply(dir: &Path, reply: &Value) -> App {
    let bin = dir.join("claude");
    std::fs::write(&bin, FAKE_CLAUDE).unwrap();
    std::process::Command::new("chmod").arg("+x").arg(&bin).status().unwrap();
    let work = support::prepare_work(&[]);
    std::fs::remove_file(work.path().join("agent/system-prompt.md")).unwrap(); // the app's own prompt, not the fixture's
    let app = App::start_with_files(work, "claude", &[("CLAUDE_BIN", bin.to_str().unwrap())]).await;
    app.write("agent/image_reply", &reply.to_string());
    app
}

/// Sends a command and returns the reply's status and body.
async fn command(app: &App) -> (reqwest::StatusCode, Value) {
    let body = json!({"text": format!("show me {}", word()), "speak": "none"});
    app.device(HERE, None).post("/command", Some(body)).await
}

/// COMP-2
#[tokio::test]
async fn image_is_a_valid_component_at_top_level_and_nested() {
    let dir = tempfile::tempdir().unwrap();
    let image = |src: String| json!({"type": "image", "src": src, "alt": word(), "caption": word()});
    let srcs = [format!("/tmp/{}.png", word()), format!("~/{}.png", word()),
        format!("http://127.0.0.1:9/{}.png", word()), format!("https://example.com/{}.jpg", word())];
    let mut uis: Vec<(String, Value)> = srcs.iter().map(|s| (format!("a top-level image with src {s:?}"), image(s.clone()))).collect();
    uis.push(("a top-level image with only src".into(), json!({"type": "image", "src": format!("/tmp/{}.png", word())})));
    let one = image(format!("/tmp/{}.png", word()));
    uis.push(("an image in a stack".into(), json!({"type": "stack", "children": [one]})));
    uis.push(("an image in a card".into(), json!({"type": "card", "title": word(), "children": [one]})));
    uis.push(("an image in a grid".into(), json!({"type": "grid", "children": [one]})));
    uis.push(("an image in a list".into(), json!({"type": "list", "items": [one]})));

    let app = with_reply(dir.path(), &json!({"say": word()})).await;
    for (what, ui) in uis {
        let say = format!("Here {}", word());
        let reply = json!({"say": say, "reply": ui});
        app.write("agent/image_reply", &reply.to_string());
        let (status, body) = command(&app).await;
        assert!(status.is_success() && body["text"] == say.as_str(),
            "COMP-2: the agent replied {reply} ({what}); expected a valid reply, POST /command answering 200 with text {say:?}; got {status} {body}");
        let calls = app.file("agent/image_calls.jsonl").lines().count();
        assert!(body.get("ui").is_some_and(|u| u.to_string().contains("\"image\"")),
            "COMP-2: the agent replied {reply} ({what}); expected the reply's ui to hold the image component; got {body} after {calls} agent runs");
    }
}

/// COMP-2, CHAT-25
#[tokio::test]
async fn an_image_with_an_empty_src_is_an_invalid_reply() {
    let dir = tempfile::tempdir().unwrap();
    let say = format!("Here {}", word());
    let alt = word();
    for ui in [json!({"type": "image", "src": "", "alt": alt}), json!({"type": "stack", "children": [{"type": "image", "src": "", "alt": alt}]})] {
        let reply = json!({"say": say, "reply": ui});
        let app = with_reply(dir.path(), &reply).await;
        let (status, body) = command(&app).await;
        let runs = app.file("agent/image_calls.jsonl").lines().count();
        assert!(body["text"] != say.as_str() && !body.to_string().contains(&alt),
            "COMP-2: the agent always replied {reply} (an image with an empty src); expected it rejected as invalid, only a short error answered (CHAT-25); got {status} {body} after {runs} agent runs");
        drop(app);
    }
}

/// A PNG [width] x [height] of one colour, made by hand (stored deflate blocks).
fn png(width: u32, height: u32) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 { c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 }; }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    let row: Vec<u8> = std::iter::once(0).chain([0x30u8, 0x80, 0xc0].repeat(width as usize)).collect();
    let raw = row.repeat(height as usize);
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw { a = (a + u32::from(x)) % 65521; b = (b + a) % 65521; }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, block) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        let n = block.len() as u16;
        z.extend(n.to_le_bytes());
        z.extend((!n).to_le_bytes());
        z.extend(*block);
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = width.to_be_bytes().to_vec();
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// One node of the accessibility tree.
#[derive(Debug)]
struct Node { role: String, name: String, description: String, size: Option<(i64, i64, i64, i64)> }

fn unquote(s: &str) -> String {
    s.trim_matches(|c| c == '\'' || c == '"').to_string()
}

async fn tree(app: &App) -> Vec<Node> {
    let out = desktop(app.pid(), &["tree"]).await;
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|line| {
        let f: Vec<&str> = line.split('\t').collect();
        (f.len() >= 5).then(|| {
            let n: Vec<i64> = f[4].trim_matches(|c| c == '(' || c == ')').split(',').filter_map(|s| s.trim().parse().ok()).collect();
            Node { role: f[0].into(), name: unquote(f[1]), description: unquote(f[2]), size: (n.len() == 4).then(|| (n[0], n[1], n[2], n[3])) }
        })
    }).collect()
}

fn is_picture(node: &Node) -> bool {
    ["image", "icon", "picture"].iter().any(|r| node.role.contains(r))
}

/// The loaded image named [alt] (a picture in the tree, with a size), and the window's size.
async fn picture(app: &App, alt: &str) -> Option<((i64, i64), (i64, i64))> {
    let nodes = tree(app).await;
    let image = nodes.iter().find(|n| n.name == alt && is_picture(n))?.size?;
    let window = nodes.iter().filter(|n| n.role == "frame").filter_map(|n| n.size).max_by_key(|s| s.2 * s.3)?; // the chat, not the dot
    (image.2 > 1 && image.3 > 1).then_some(((image.2, image.3), (window.2, window.3)))
}

/// The app showing a conversation whose reply holds [ui] (said "Here." plus [say]).
async fn showing(ui: &Value, say: &str) -> App {
    let session = format!("conversation-{}", word());
    let history = [json!({"time": 1_700_000_000, "said": "Show me", "reply": say, "details": ui.to_string(), "session": session})];
    App::start("claude", &[("OPEN_CONVERSATION", &session)], &history).await
}

fn home_of(app: &App) -> PathBuf {
    app.work.path().to_path_buf()
}

/// The size the image named [alt] is drawn at, the colour of [png]'s pixels found by screenshot
/// (support/picture.py), and where the screenshot is kept.
async fn drawn(app: &App, alt: &str, what: &str) -> Option<(String, (i64, i64))> {
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("target/comp-3-{what}.png"));
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    let mut cmd = std::process::Command::new("python3");
    cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("support/picture.py"))
        .arg(app.pid().to_string()).arg(alt).arg(&at).args(["48", "128", "192"]);
    app.apply_display_env(&mut cmd);
    let out = cmd.output().unwrap();
    let seen: Value = serde_json::from_slice(&out.stdout).ok().filter(|_| out.status.success())?;
    Some((at.display().to_string(), (seen["drawn"][0].as_i64()?, seen["drawn"][1].as_i64()?)))
}

/// COMP-3
#[tokio::test]
async fn a_local_image_fits_its_width_keeps_its_shape_and_is_capped_in_height() {
    let pics = tempfile::tempdir().unwrap();
    for (w, h, what) in [(3000u32, 750u32, "wide"), (300, 3000, "tall")] {
        let file = pics.path().join(format!("{}.png", word()));
        std::fs::write(&file, png(w, h)).unwrap();
        let (alt, caption, say) = (word(), word(), word());
        let ui = json!({"type": "image", "src": file, "alt": alt, "caption": caption});
        let app = showing(&ui, &say).await;
        let sent = format!("a reply {ui} (a {what} {w}x{h} PNG on disk)");
        assert!(eventually(async || picture(&app, &alt).await.is_some()).await,
            "COMP-3: sent {sent}; expected the image shown, a picture whose accessible name is its alt {alt:?}; the tree: {:?}", tree(&app).await);
        let want = f64::from(w) / f64::from(h);
        let ratio = |(dw, dh): (i64, i64)| dw as f64 / dh.max(1) as f64;
        // Drawn, not just laid out: wait for its pixels to take the expected shape.
        let _ = eventually(async || drawn(&app, &alt, what).await.is_some_and(|(_, d)| (ratio(d) / want - 1.0).abs() < 0.08)).await;
        let ((iw, ih), (ww, wh)) = picture(&app, &alt).await.unwrap();
        let (png_at, (dw, dh)) = drawn(&app, &alt, what).await
            .unwrap_or_else(|| panic!("COMP-3: sent {sent}; couldn't find the image named {alt:?} on screen to screenshot it"));
        let got = ratio((dw, dh));
        assert!((got / want - 1.0).abs() < 0.08,
            "COMP-3: sent {sent}; expected its aspect ratio kept ({want:.2}); it's drawn {dw}x{dh} ({got:.2}) in a {iw}x{ih} box (screenshot: {png_at})");
        assert!(iw <= ww, "COMP-3: sent {sent}; expected it scaled to fit its container's width; shown {iw} px wide in a {ww} px window");
        if what == "tall" {
            assert!(ih < wh && ih < i64::from(h), "COMP-3: sent {sent}; expected its height capped so it doesn't dominate the chat; shown {ih} px high in a {wh} px window");
        }
        let nodes = tree(&app).await;
        let image = nodes.iter().find(|n| n.name == alt && is_picture(n)).unwrap();
        assert!(image.description.contains(&alt) || nodes.iter().any(|n| n.description == alt),
            "COMP-3: sent {sent}; expected alt {alt:?} as its tooltip; its description is {:?}", image.description);
        let shown = app.on_screen().await;
        assert!(shown.iter().any(|s| s.contains(&caption)), "COMP-3: sent {sent}; expected its caption {caption:?} shown below it; on screen: {shown:?}");
        let (_, cy) = nodes.iter().find(|n| n.name.contains(&caption)).and_then(|n| n.size).map(|s| (s.0, s.1)).unwrap_or((0, i64::MAX));
        let (_, iy, _, ih) = image.size.unwrap();
        assert!(cy >= iy + ih - 2, "COMP-3: sent {sent}; expected the caption {caption:?} below the image (image y {iy} to {}); caption at y {cy}", iy + ih);
    }
}

/// COMP-2, COMP-3: a `~`-prefixed path loads from the home folder.
#[tokio::test]
async fn a_home_relative_image_loads() {
    let (alt, name) = (word(), format!("{}.png", word()));
    let ui = json!({"type": "image", "src": format!("~/{name}"), "alt": alt});
    let session = format!("conversation-{}", word());
    let history = [json!({"time": 1_700_000_000, "said": "Show me", "reply": "Here.", "details": ui.to_string(), "session": session})];
    let work = support::prepare_work(&history);
    std::fs::write(work.path().join(&name), png(400, 200)).unwrap();
    let app = App::start_with_files(work, "claude", &[("OPEN_CONVERSATION", &session)]).await;
    assert!(eventually(async || picture(&app, &alt).await.is_some()).await,
        "COMP-2: sent a reply {ui}, ~/{name} a 400x200 PNG in HOME ({}); expected it loaded and shown; the tree: {:?}", home_of(&app).display(), tree(&app).await);
}

/// A one-shot-per-connection HTTP server on a free port: [answer] for every path, after [delay].
async fn serve(answer: Vec<u8>, delay: Duration) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            let answer = answer.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                tokio::time::sleep(delay).await;
                let _ = s.write_all(&answer).await;
            });
        }
    });
    port
}

fn http(status: &str, body: &[u8], kind: &str) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
    out.extend(body);
    out
}

/// COMP-4: every way an image can fail, in one reply, with a marker text after each image, so each
/// fallback is found between its own markers.
#[tokio::test]
async fn an_image_that_fails_shows_a_fallback_and_the_rest_of_the_reply() {
    let port = serve(http("404 Not Found", b"no", "text/plain"), Duration::ZERO).await;
    let junk = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(junk.path(), format!("not an image {}", word())).unwrap();
    let failing = [
        ("a missing file", format!("/tmp/{}/{}.png", word(), word())),
        ("an unsupported format", junk.path().display().to_string()),
        ("an HTTP 404", format!("http://127.0.0.1:{port}/{}.png", word())),
        ("a refused connection", format!("http://127.0.0.1:9/{}.png", word())),
    ];
    let start = word().to_uppercase();
    let mut children = vec![json!({"type": "text", "text": start})];
    let mut cases = Vec::new(); // (what, alt, the marker before its image, the marker after it)
    let mut before = start.clone();
    for (what, src) in &failing {
        for alt in [word(), String::new()] {
            let after = word().to_uppercase();
            children.push(json!({"type": "image", "src": src, "alt": alt}));
            children.push(json!({"type": "text", "text": after}));
            cases.push((*what, alt, before.clone(), after.clone()));
            before = after;
        }
    }
    let ui = json!({"type": "stack", "children": children});
    let app = showing(&ui, "Here.").await;
    let sent = format!("a reply {ui}");
    let all_shown = async || {
        let shown = app.on_screen().await;
        cases.iter().all(|(_, _, _, after)| shown.iter().any(|s| s.contains(after.as_str())))
    };
    assert!(eventually(all_shown).await,
        "COMP-4: sent {sent}; expected the rest of the reply (the text after each failing image) shown despite the images failing; on screen: {:?}", app.on_screen().await);
    let between = |shown: &[String], from: &str, to: &str| -> Vec<String> {
        let i = shown.iter().position(|s| s.contains(from));
        let j = shown.iter().position(|s| s.contains(to));
        match (i, j) {
            (Some(i), Some(j)) if i < j => shown[i + 1..j].iter().filter(|s| !s.trim().is_empty()).cloned().collect(),
            _ => Vec::new(),
        }
    };
    let in_place = |shown: &[String], alt: &str, from: &str, to: &str| {
        let there = between(shown, from, to);
        if alt.is_empty() { !there.is_empty() } else { there.iter().any(|s| s.contains(alt)) }
    };
    let _ = eventually(async || { let shown = app.on_screen().await; cases.iter().all(|(_, alt, from, to)| in_place(&shown, alt, from, to)) }).await;
    let shown = app.on_screen().await;
    for (what, alt, from, to) in &cases {
        let there = between(&shown, from, to);
        if alt.is_empty() {
            assert!(in_place(&shown, alt, from, to), "COMP-4: sent {sent}; expected the image failing with {what} (alt empty) to show a short error message in its place, between {from:?} and {to:?}; nothing is there; on screen: {shown:?}");
        } else {
            assert!(in_place(&shown, alt, from, to), "COMP-4: sent {sent}; expected the image failing with {what} to show a fallback with its alt {alt:?} in its place, between {from:?} and {to:?}; there: {there:?}; on screen: {shown:?}");
        }
    }
}

/// A fake default app for PNGs and http(s) links (the desktop's system viewer and browser, as GIO picks
/// them: mimeapps.list and a .desktop file), and fake openers on PATH, all logging what they're asked to
/// open to [log].
fn fake_openers(dir: &Path, log: &Path) {
    let opener = dir.join("bin/opener");
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(&opener, format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display())).unwrap();
    std::process::Command::new("chmod").arg("+x").arg(&opener).status().unwrap();
    for name in ["xdg-open", "gio", "gnome-open", "kde-open", "sensible-browser", "x-www-browser"] {
        std::os::unix::fs::symlink(&opener, dir.join("bin").join(name)).unwrap();
    }
    let (data, config) = (dir.join("data"), dir.join("config"));
    std::fs::create_dir_all(data.join("applications")).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let kinds = "image/png;x-scheme-handler/http;x-scheme-handler/https;";
    std::fs::write(data.join("applications/fake-opener.desktop"), format!(
        "[Desktop Entry]\nType=Application\nName=Fake opener\nExec={} %u\nMimeType={kinds}\nNoDisplay=true\n", opener.display())).unwrap();
    let defaults: String = kinds.split(';').filter(|k| !k.is_empty()).map(|k| format!("{k}=fake-opener.desktop\n")).collect();
    std::fs::write(config.join("mimeapps.list"), format!("[Default Applications]\n{defaults}")).unwrap();
    std::fs::write(data.join("applications/mimeapps.list"), format!("[Default Applications]\n{defaults}")).unwrap();
    let _ = std::process::Command::new("update-desktop-database").arg(data.join("applications")).status();
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    // SAFETY: nextest runs each test in its own process, and nothing else here reads the environment yet.
    unsafe {
        std::env::set_var("PATH", path);
        std::env::set_var("BROWSER", dir.join("bin/sensible-browser"));
        std::env::set_var("XDG_DATA_HOME", &data);
        std::env::set_var("XDG_CONFIG_HOME", &config);
        std::env::set_var("XDG_CURRENT_DESKTOP", "X-Generic"); // no desktop-specific mimeapps list
        std::env::set_var("GTK_USE_PORTAL", "0");
    }
}

/// Whether the app's windows answer on the accessibility bus within [limit] (a query in its own process,
/// killed if they don't, so a frozen app fails the test instead of hanging it).
fn answers_within(app: &App, limit: Duration) -> bool {
    let mut cmd = std::process::Command::new("python3");
    cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("support/desktop.py")).arg(app.pid().to_string()).arg("names")
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    app.apply_display_env(&mut cmd);
    let mut child = cmd.spawn().unwrap();
    let deadline = std::time::Instant::now() + limit;
    while std::time::Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return status.success();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// COMP-3, COMP-4: an http image loads without holding up the rest of the reply; then clicking a loaded
/// image opens its src, a local file in the system viewer and a URL in the browser.
#[tokio::test]
async fn a_url_image_loads_asynchronously_and_clicking_an_image_opens_its_src() {
    let bins = tempfile::tempdir().unwrap();
    let log = bins.path().join("opened.log");
    fake_openers(bins.path(), &log);
    let file = bins.path().join(format!("{}.png", word()));
    std::fs::write(&file, png(400, 300)).unwrap();
    let delay = Duration::from_secs(6); // well past the app's start, so the rest of the reply can only beat it by not waiting
    let port = serve(http("200 OK", &png(800, 400), "image/png"), delay).await;
    let url = format!("http://127.0.0.1:{port}/{}.png", word());
    let (a, b, other) = (word(), word(), word().to_uppercase());
    let ui = json!({"type": "stack", "children": [{"type": "image", "src": file, "alt": a}, {"type": "image", "src": url, "alt": b}, {"type": "text", "text": other}]});
    let started = tokio::time::Instant::now();
    let app = showing(&ui, "Here.").await;
    let sent = format!("a reply {ui}, the server answering an 800x400 PNG after {delay:?}");
    assert!(eventually(async || app.on_screen().await.iter().any(|s| s.contains(&other))).await,
        "COMP-3: sent {sent}; expected the rest of the reply ({other:?}) shown while the image loads; on screen: {:?}", app.on_screen().await);
    assert!(started.elapsed() < delay,
        "COMP-3: sent {sent}; expected the rest of the reply ({other:?}) shown without waiting for the image; it took {:?}", started.elapsed());
    let loaded = async || picture(&app, &b).await.is_some_and(|((w, h), _)| (w as f64 / h as f64 - 2.0).abs() < 0.1);
    assert!(eventually(loaded).await, "COMP-3: sent {sent}; expected the image shown (2:1, named {b:?}) once loaded; the tree: {:?}", tree(&app).await);

    for (alt, src, how) in [(&a, file.display().to_string(), "the system viewer"), (&b, url.clone(), "the browser")] {
        let sent = format!("a reply {ui}, clicked the image named {alt:?}");
        assert!(eventually(async || picture(&app, alt).await.is_some()).await,
            "COMP-4: sent {sent}; expected the image loaded first; the tree: {:?}", tree(&app).await);
        let mut cmd = std::process::Command::new("python3");
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("support/picture.py")).arg(app.pid().to_string()).arg(alt).arg("--click");
        app.apply_display_env(&mut cmd);
        let clicked = cmd.output().unwrap();
        assert!(clicked.status.success(), "COMP-4: sent {sent}; couldn't click it: {}", String::from_utf8_lossy(&clicked.stderr));
        let answers = answers_within(&app, Duration::from_secs(5));
        if !answers {
            let report = app.report();
            let _ = std::process::Command::new("kill").arg("-9").arg(app.pid().to_string()).status(); // frozen: SIGTERM alone won't end it
            panic!("COMP-4: sent {sent}; expected the app still running and drawn after the click; its window stopped answering on the accessibility bus within 5 s; the app reported: {report}");
        }
        let opened = || std::fs::read_to_string(&log).unwrap_or_default();
        let name = src.rsplit('/').next().unwrap().to_string();
        assert!(eventually(async || opened().contains(&name)).await,
            "COMP-4: sent {sent}; expected its src {src} opened in {how} (the default app for it); they were asked to open: {:?}; the app reported: {}", opened(), app.report());
    }
}
