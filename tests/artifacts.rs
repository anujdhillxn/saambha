//! Artifacts as seen by a local client, the CLI and the user.
mod support;
use support::{App, HERE, HISTORY_DATABASE, desktop, eventually, word};
use serde_json::{Value, json};

fn document() -> Value {
    json!({"title":word(),"subtitle":word(),"body":{"type":"text","text":word()}})
}

async fn put(app:&App, slug:&str, doc:&Value, status:u16) -> Value {
    let c = app.device(HERE);
    let (code, got) = c.send(c.http.put(format!("{}/artifacts/{slug}",app.url)).json(doc)).await;
    assert_eq!(code,status,"ART-2: PUT {slug} {doc}; expected {status}, got {code} {got}");
    got
}

async fn get(app:&App, suffix:&str, status:u16) -> Value {
    let (code,got) = app.device(HERE).get(&format!("/artifacts{suffix}")).await;
    assert_eq!(code,status,"ART-2: GET /artifacts{suffix}; expected {status}, got {code} {got}");
    got
}

fn stored(app:&App, slug:&str, versions:&[usize]) {
    let db = rusqlite::Connection::open(app.path(HISTORY_DATABASE)).unwrap();
    let sql = "SELECT a.latest_version,v.version FROM artifacts a LEFT JOIN artifact_versions v USING(slug) WHERE a.slug=? ORDER BY v.version DESC";
    let read = || -> rusqlite::Result<Vec<(usize,usize)>> {
        db.prepare(sql)?.query_map([slug],|r| Ok((r.get(0)?,r.get(1)?)))?.collect()
    };
    let expected = versions.iter().map(|&v|(versions[0],v)).collect::<Vec<_>>();
    let got = read();
    assert_eq!(got.as_ref().ok(),Some(&expected),"ART-1: {slug}; expected SQLite (latest, retained) {expected:?}, got {got:?}");
    let n:usize = db.query_row("SELECT count(*) FROM artifact_versions WHERE slug=?",[slug],|r|r.get(0)).unwrap();
    assert_eq!(n,versions.len(),"ART-1: {slug}; expected only {versions:?}, found {n} revision rows");
}

/// ART-1, ART-2
#[tokio::test]
async fn retention_and_deletion() {
    let env = [("ARTIFACT_MAX_VERSIONS","2")];
    let app = App::start("claude",&env,&[]).await;
    let slug = format!("0_-{}","a".repeat(54)+&word());
    let other = word();
    let untouched = put(&app,&other,&document(),200).await;
    let mut docs = vec![];
    for v in 1..=5 {
        let mut doc = document();
        doc["data"] = json!({"board":{"value":[word(),v,null]}});
        let got = put(&app,&slug,&doc,200).await;
        let versions = if v==1 {vec![1]} else {vec![v,v-1]};
        assert!(got["updated_at"].is_number() && got["slug"]==slug && got["version"]==v && got["versions"]==json!(versions)
            && ["body","title","subtitle","data"].iter().all(|k|got[k]==doc[k]),
            "ART-1 ART-2: PUT {slug} {doc}; expected saved v{v}, retained {versions:?}; got {got}");
        docs.push(got);
        stored(&app,&slug,&versions);
    }
    let app = app.restart(&env).await;
    assert_eq!(get(&app,&format!("/{other}"),200).await,untouched,"ART-1: pruning {slug} must not change {other}");
    assert_eq!(get(&app,&format!("/{slug}"),200).await,docs[4],"ART-1: {slug} expected latest persisted");
    for v in 1..=6 {
        let retained = (4..=5).contains(&v);
        let got = get(&app,&format!("/{slug}/versions/{v}"),if retained {200}else{404}).await;
        if retained {
            let saved = &docs[v-1];
            assert!(got["created_at"].is_number() && ["slug","version","title","subtitle","body","data"].iter().all(|k|got[k]==saved[k]),
                "ART-2: after restart expected v{v} of {slug} from {saved}, got {got}");
        }
    }
    for status in [200,404] {
        let (code,got) = app.device(HERE).delete(&format!("/artifacts/{slug}")).await;
        assert!(code==status && (status!=200 || got==json!({"ok":true})),"ART-2: DELETE {slug}; expected {status} (ok on success), got {code} {got}");
    }
    stored(&app,&slug,&[]);
    get(&app,&format!("/{slug}"),404).await;
    get(&app,&format!("/{slug}/versions/5"),404).await;
}

/// ART-1, ART-2
#[tokio::test]
async fn validation_is_atomic() {
    let app = App::start("claude",&[],&[]).await;
    let slug = word();
    let saved = put(&app,&slug,&document(),200).await;
    for bad in [format!("_{slug}"),slug.to_uppercase(),slug.repeat(10),format!("{slug}.x")] {
        put(&app,&bad,&document(),422).await;
    }
    for (key,value) in [
        ("title",json!("")),("body",json!({"type":word()})),
        ("body",json!({"type":"stack","children":[{"type":"ref","path":word()}]})),
        ("body",json!({"type":"button","label":word(),"action":format!("{}.save",word())}))
    ] {
        let mut doc = document();
        doc[key] = value;
        put(&app,&slug,&doc,422).await;
        assert_eq!(get(&app,&format!("/{slug}"),200).await,saved,"ART-2: rejected {doc} must not change {slug}");
    }
}

fn cli(app:&App,args:&[&str], wanted:&[&str]) {
    let out = app.cli(args,&[],None);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && wanted.iter().all(|s|stdout.contains(s)),
        "ART-2: saambha {args:?}; expected success and {wanted:?}, got {out:?}");
}

/// ART-1, ART-2
#[tokio::test]
async fn cli_and_http_share_revisions_and_order() {
    let app = App::start("claude",&[],&[]).await;
    let name = word();
    let slugs = ["z","a","b"].map(|p|format!("{p}{}",word()));
    let titles = [format!("a{name}"),format!("Z{name}"),format!("A{name}")];
    let mut summaries = vec![];
    for i in [1,0,2] {
        let doc = document();
        app.write("body.json",&doc["body"].to_string());
        cli(&app,&["artifacts","set",&slugs[i],"--title",&titles[i],app.path("body.json").to_str().unwrap()],&[]);
        let got = get(&app,&format!("/{}",slugs[i]),200).await;
        assert!(got["body"]==doc["body"] && got["data"]==json!({}) && got["subtitle"]=="" && got["updated_at"].is_number(),
            "ART-2: CLI set {} from {doc}; expected body and empty subtitle; got {got}",slugs[i]);
        summaries.push(json!({"slug":slugs[i],"title":titles[i],"subtitle":"","version":1,"updated_at":got["updated_at"]}));
    }
    summaries.reverse();
    assert_eq!(get(&app,"",200).await,json!(summaries),"ART-2: GET list expected case-insensitive title then slug");
    cli(&app,&["artifacts","list"],&[&titles[0],&titles[1],&titles[2]]);
    let slug = &slugs[0];
    let doc = document();
    put(&app,slug,&doc,200).await;
    cli(&app,&["artifacts","get",slug,"--version","1"],&[&titles[0]]);
    cli(&app,&["artifacts","get",slug],&[doc["title"].as_str().unwrap()]);
    cli(&app,&["artifacts","delete",slug],&[]);
    get(&app,&format!("/{slug}"),404).await;
    stored(&app,slug,&[]);
}

async fn screen(app:&App, did:&str, yes:&[&str], no:&[&str]) {
    assert!(eventually(async || {
        let names = app.on_screen().await;
        let has = |s:&&str| names.iter().any(|n|n==s);
        yes.iter().all(has) && !no.iter().any(has)
    }).await,"ART-3 ART-4 ART-5: {did}; expected {yes:?}, not {no:?}; saw {:?}",app.on_screen().await);
}

async fn act(app:&App,args:&[&str]) {
    assert!(eventually(async || desktop(app.pid(),args).await.status.success()).await,
        "ART-3 ART-4 ART-5 ART-6 ART-14–17: expected {args:?} available; saw {:?}",app.on_screen().await);
}

async fn open() -> App {
    let session = word();
    let app = App::start("claude",&[("OPEN_CONVERSATION",&session),("TOAST_SECONDS","300")],
        &[json!({"session":session,"time":1700000000,"said":word(),"reply":word()})]).await;
    act(&app,&["click","Artifacts"]).await;
    screen(&app,"opened empty section",&["No artifacts"],&[]).await;
    app
}

fn title(doc:&Value)->&str {doc["title"].as_str().unwrap()}
fn body(doc:&Value)->&str {doc["body"]["text"].as_str().unwrap()}

/// ART-3, ART-4, ART-5, ART-14, ART-15
#[tokio::test]
async fn live_sidebar_delete_and_undo() {
    let app = open().await;
    let slug = word();
    let first = document();
    put(&app,&slug,&first,200).await;
    screen(&app,"created via API",&[title(&first)],&["No artifacts"]).await;
    let second = document();
    let saved = put(&app,&slug,&second,200).await;
    screen(&app,"renamed via API",&[title(&second),second["subtitle"].as_str().unwrap()],&[title(&first)]).await;
    act(&app,&["pick",title(&second)]).await;
    screen(&app,"opened artifact",&[body(&second),"Chat","Send"],&[]).await;
    let message=chat::send(&app,&second).await;
    act(&app,&["rowclick",title(&second),"0","artifact"]).await;
    act(&app,&["press","Delete"]).await;
    let toast = format!("Deleted {}",title(&second));
    screen(&app,"Delete from hovered row",&[&toast,"Undo"],&[title(&second),body(&second)]).await;
    let pending = app.on_screen().await;
    act(&app,&["click","Undo"]).await;
    screen(&app,"Undo",&[title(&second)],&[&toast,"No artifacts"]).await;
    let restored = get(&app,&format!("/{slug}"),200).await;
    for k in ["body","title","subtitle","data","version","versions"] {
        assert_eq!(restored[k],saved[k],"ART-3: Undo {slug}; expected {k} from {saved}, got {restored}");
    }
    let old = get(&app,&format!("/{slug}/versions/1"),200).await;
    assert_eq!(old["body"],first["body"],"ART-3: Undo {slug} expected v1 {first}, got {old}");
    act(&app,&["pick",title(&second)]).await;
    screen(&app,"ART-14: reopened after Undo",&[body(&second),&message],&[]).await;
    cli(&app,&["artifacts","delete",&slug],&[]);
    screen(&app,"CLI deleted open artifact",&["Send"],&[title(&second),body(&second)]).await;
    let empty = eventually(async || app.on_screen().await.iter().any(|s|s=="No artifacts")).await;
    assert!(empty && pending.iter().any(|s|s=="No artifacts"),
        "ART-3: deleting last artifact {slug}; expected No artifacts during Undo and after CLI deletion; during Undo {pending:?}, after CLI {:?}", app.on_screen().await);
    assert!(eventually(async || !app.history().iter().any(|e|e["said"]==message)).await,
        "ART-14: CLI delete {slug} should remove {message}; history {:?}",app.history());
    put(&app,&slug,&second,200).await;
    act(&app,&["pick",title(&second)]).await;
    screen(&app,"ART-14: reused slug",&[body(&second),"Send"],&[&message]).await;
    let fresh=chat::send(&app,&second).await;
    let result=app.device(HERE).delete(&format!("/artifacts/{slug}")).await;
    assert!(result.0==200 && eventually(async || !app.history().iter().any(|e|e["said"]==fresh)).await,
        "ART-14: DELETE {slug} should remove {fresh}; got {result:?}, history {:?}",app.history());
}

// The header sits above the rail. Sidebar rows can repeat both title and subtitle.
async fn artifact_header(app:&App,doc:&Value,controls:&[&str]) {
    let subtitle = doc["subtitle"].as_str().unwrap();
    assert!(eventually(async || {
        let tree = support::nodes(app).await;
        let Some(rail) = support::named(&tree,"Conversations",&[]) else {return false};
        let Some(label) = support::named(&tree,body(doc),&[]) else {return false};
        let Some(pane) = tree.iter().filter(|n|n.role=="scroll pane" && n.holds(label))
            .min_by_key(|n|n.at[2]) else {return false};
        let in_header = |name:&str| tree.iter().any(|n|n.shown() && n.name==name
            && n.bottom()<=rail.at[1].min(pane.at[1]) && (name!="Chat" || n.role.contains("button")));
        // Only the body must scroll. Include the fixed area above it in the artifact column.
        let in_column = |n:&support::Node| n.shown() && n.at[1]>=rail.at[1] && n.at[0]+n.at[2]/2>=pane.at[0]
            && n.at[0]+n.at[2]/2<pane.right() && n.at[1]<pane.bottom();
        in_header(title(doc)) && in_header("Chat") && controls.iter().all(|name|in_header(name))
            && tree.iter().any(|n|n.name==subtitle && in_column(n))
            && !tree.iter().any(|n|n.name==title(doc) && in_column(n))
    }).await,"ART-4 ART-5 ART-15: viewing {doc}; expected title, Chat button and {controls:?} above rail and artifact pane, subtitle and body but no repeated title in pane; got {:?}",support::nodes(app).await);
}

/// ART-4, ART-5, ART-15, ART-16
#[tokio::test]
async fn older_revision_stays_put_and_restores_as_new() {
    let app = open().await;
    let slug = word();
    let [mut a,b,c] = [document(),document(),document()];
    a["data"] = json!({"note":{"value":word()}});
    put(&app,&slug,&a,200).await;
    act(&app,&["pick",title(&a)]).await;
    screen(&app,"ART-16: opened v1",&[body(&a),"Send"],&[]).await;
    artifact_header(&app,&a,&[]).await;
    chat::check_context(&app,&slug,&a,1).await;
    put(&app,&slug,&b,200).await;
    screen(&app,"opened latest",&[body(&b),"v2"],&["Restore"]).await;
    artifact_header(&app,&b,&["v2"]).await;
    chat::check_context(&app,&slug,&b,2).await;
    act(&app,&["clicknode","v2"]).await;
    act(&app,&["clicknode","v1"]).await;
    screen(&app,"selected v1",&[title(&a),body(&a),"Restore"],&[body(&b)]).await;
    artifact_header(&app,&a,&["v1","Restore"]).await;
    chat::check_context(&app,&slug,&a,1).await;
    put(&app,&slug,&c,200).await;
    screen(&app,"PUT v3 while reading v1",&[title(&c),body(&a),"Restore"],&[body(&c)]).await;
    artifact_header(&app,&a,&["v1","Restore"]).await;
    act(&app,&["click","Restore"]).await;
    screen(&app,"restored v1",&["v4",title(&a),body(&a)],&["Restore"]).await;
    artifact_header(&app,&a,&["v4"]).await;
    let got = get(&app,&format!("/{slug}"),200).await;
    assert!(got["versions"]==json!([4,3,2,1]) && ["title","subtitle","body","data"].iter().all(|k|got[k]==a[k]),
        "ART-4: restored v1 {a} over v3; expected copy as v4, got {got}");
    act(&app,&["click","Conversations"]).await;
    screen(&app,"returned to chat",&["Send","New conversation"],&[body(&a)]).await;
}

async fn scroll(app:&App, marker:&str, set:bool)->f64 {
    let mut args = vec!["scroll",marker];
    if set {args.push("1");}
    let out = desktop(app.pid(),&args).await;
    serde_json::from_slice::<Value>(&out.stdout).ok().and_then(|v|v["at"].as_f64())
        .unwrap_or_else(||panic!("ART-5: expected scroll position for {marker}, got {out:?}"))
}

/// ART-4, ART-5
#[tokio::test]
async fn live_binding_and_scrolled_focused_input() {
    let app = open().await;
    let slug = word();
    let [initial,edited,marker,new_marker] = [word(),word(),word(),word()];
    let mut children:Vec<_> = (0..48).map(|_|json!({"type":"text","text":word()})).collect();
    children.extend([json!({"type":"input","id":"name","value":initial}),
        json!({"type":"text","text":"Hello $name"}),json!({"type":"text","text":marker})]);
    let mut doc = json!({"title":word(),"body":{"type":"stack","children":children}});
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    screen(&app,"opened tall board",&[&marker],&[]).await;
    scroll(&app,&marker,true).await;
    act(&app,&["focus-field",&initial]).await;
    act(&app,&["type",&edited,&initial]).await;
    screen(&app,"edited input",&[&format!("Hello {edited}")],&[]).await;
    let focused = async || String::from_utf8_lossy(&desktop(app.pid(),&["focused-value"]).await.stdout).trim().to_owned();

    assert!(eventually(async || focused().await==edited).await,"ART-5: expected focus on {edited} before PUT, got {:?}",focused().await);
    let before = scroll(&app,&marker,false).await;
    assert!(before>0.0,"ART-4: expected tall board scrolled to input; offset {before}");
    doc["title"] = json!(word());
    doc["body"]["children"][50]["text"] = json!(new_marker);
    put(&app,&slug,&doc,200).await;
    screen(&app,"updated open board",&[title(&doc),&new_marker,"v2"],&[&marker]).await;
    let after = scroll(&app,&new_marker,false).await;
    assert!((before-after).abs()<=1.0,"ART-5: PUT {slug} changing title and final label; expected scroll {before}, got {after}");
    assert_eq!(focused().await,edited,"ART-5: PUT {slug} changing title and final label; expected edited input still focused");
}

/// ART-1, ART-2
#[tokio::test]
async fn stdin_and_default_cap() {
    let app = App::start("claude",&[],&[]).await;
    let slug = word();
    let mut doc = document();
    doc["data"] = json!({"note":{"value":word()}});
    app.write("data.json",&doc["data"].to_string());
    let path = app.path("data.json");
    app.write("stdin",&doc["body"].to_string());
    let args = ["artifacts","set",&slug,"--data",path.to_str().unwrap(),"--title",title(&doc),"--subtitle",doc["subtitle"].as_str().unwrap()];
    let out = app.cli_command(&args,&[],None).stdin(std::fs::File::open(app.path("stdin")).unwrap()).output().unwrap();
    assert!(out.status.success(),"ART-2: {args:?} stdin {}; expected success, got {out:?}",doc["body"]);
    let got = get(&app,&format!("/{slug}"),200).await;
    assert!(["body","title","subtitle","data"].iter().all(|k|got[k]==doc[k]),"ART-2: stdin expected {doc}, got {got}");
    let client = app.device(HERE);
    for v in 2..=51 {
        let (code,got) = client.send(client.http.put(format!("{}/artifacts/{slug}",app.url)).json(&doc)).await;
        assert!(code==200 && got["version"]==v,"ART-1: identical write {v} to {slug}, expected 200 v{v}; got {code} {got}");
    }
    stored(&app,&slug,&(2..=51).rev().collect::<Vec<_>>());
}

/// ART-3, ART-4, ART-5, CHAT-10
#[tokio::test]
async fn sorted_live_rows_and_full_width() {
    let app = open().await;
    let suffix = word();
    let names = [format!("z{suffix}"),format!("A{suffix}"),format!("a{suffix}")];
    let mut docs = [document(),document(),document()];
    for (i,prefix) in ["a","z","b"].iter().enumerate() {
        docs[i]["title"] = json!(names[i]);
        put(&app,&format!("{prefix}{suffix}"),&docs[i],200).await;
    }
    screen(&app,"created three boards",&[&names[0],&names[1],&names[2]],&[]).await;
    let tree = support::nodes(&app).await;
    let ys = names.each_ref().map(|name|support::named(&tree,name,&[]).map(|n|n.at[1]));
    assert!(ys[2]<ys[1] && ys[1]<ys[0] && ys[2].is_some(),
        "ART-3: saved {names:?} with slug prefixes a,z,b; expected row order 2,1,0; y positions {ys:?}");
    let top = support::named(&tree,"Conversations",&[]).unwrap().at[1];
    let toggle = tree.iter().filter(|n|n.role.contains("button") && n.shown() && n.bottom()<=top)
        .min_by_key(|n|n.at[0]).unwrap_or_else(||panic!("CHAT-6: expected header toggle above rail; got {tree:?}"));
    act(&app,&["pick",&names[0]]).await;
    let text = body(&docs[0]);
    screen(&app,"opened first saved board",&[text,"Chat","Send"],&[]).await;
    act(&app,&["click","Chat"]).await;
    act(&app,&["click",&toggle.name]).await;
    screen(&app,"closed sidebar",&[text,&names[0],docs[0]["subtitle"].as_str().unwrap()],&[&names[1],"Send"]).await;
    // The card can shrink. Its content row must allocate exactly the rail width
    // plus the artifact scroll pane width, with the pane flush right.
    let spans = async || {
        let nodes = support::nodes(&app).await;
        let (Some(top),Some(bottom),Some(label)) = (support::named(&nodes,"Conversations",&[]),
            support::named(&nodes,"Logs",&[]),support::named(&nodes,text,&[])) else {return false};
        let panels = nodes.iter().filter(|n| n.role=="panel" && n.holds(top) && n.holds(bottom));
        let rail = panels.clone().min_by_key(|n| n.at[2]);
        let row = panels.filter(|n| n.holds(label)).min_by_key(|n| n.at[2]);
        let (Some(rail),Some(row)) = (rail,row) else {return false};
        nodes.iter().any(|pane| pane.role=="scroll pane" && pane.holds(label)
            && pane.at[0]==row.at[0]+rail.at[2] && pane.right()==row.right())
    };
    assert!(eventually(spans).await,"ART-5: closed sidebar on {text}; expected artifact pane spanning the full content row minus the rail; got {:?}",support::nodes(&app).await);
}
#[path = "artifacts/live.rs"]
mod live;
#[path = "artifacts/flash.rs"]
mod flash;
#[path = "artifacts/formats.rs"]
mod formats;
#[path = "artifacts/chat.rs"]
mod chat;

#[path="support/search.rs"]
mod search;
