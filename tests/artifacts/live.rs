use super::*;
use std::fs;

async fn refresh(app:&App, slug:&str, expected:u16) {
    let (status,got)=app.device(HERE).post(&format!("/artifacts/{slug}/refresh"),None).await;
    assert!(status==expected && (expected!=200 || got==json!({"ok":true})),
        "ART-2: refresh {slug}; expected {expected} (ok on success), got {status} {got}");
}

/// ART-2, ART-7, COMP-11, SKILL-6
#[tokio::test]
async fn data_validation() {
    let app=App::start("claude",&[],&[]).await;
    let slug=word();
    refresh(&app,&slug,404).await;
    let mut doc=json!({"title":word(),"body":{"type":"stack","children":[
        {"type":"select","id":"state","options":["open","closed"]},
        {"type":"text","text":"Found $prs.length"}
    ]},"data":{"prs":{"source":"saambha-agents.prs","with":{"state":"$state"}}}});
    let saved=put(&app,&slug,&doc,200).await;
    refresh(&app,&slug,200).await;
    let valid=doc["data"].clone();
    for bad in [json!(null),json!([]),json!({}),json!({"prs":5}),
        json!({"prs":{"stream":"saambha-agents.prs"}}),
        json!({"prs":{"source":format!("{}.fetch",word())}}),
        json!({"prs":{"source":"saambha-agents.prs","with":{"state":"$unknown"}}}),
        json!({"prs":{"source":"saambha-agents.prs","value":[]}}),
        json!({"prs":{"source":"saambha-agents.prs","with":[]}})] {
        doc["data"]=bad;
        put(&app,&slug,&doc,422).await;
    }
    for key in ["item","state","_bad","2bad","bad-name","Upper",""] {
        doc["data"]=valid.clone();
        doc["data"][key]=json!({"value":null});
        put(&app,&slug,&doc,422).await;
    }
    doc["data"]=valid;
    doc["body"]["children"][0]["options"]=json!("$prs");
    put(&app,&slug,&doc,422).await;
    doc["data"]=json!({"prs":{"value":[word()]}});
    doc["body"]=json!({"type":"stack","each":"$prs","template":{"type":"input","id":"state"}});
    put(&app,&slug,&doc,422).await;
    assert_eq!(get(&app,&format!("/{slug}"),200).await,saved,"ART-7: invalid data writes and closed refresh must leave {slug} unchanged");
}

/// COMP-10, COMP-11, COMP-12, COMP-13
#[tokio::test]
async fn filtered_entries_and_conditions() {
    let app=open().await;
    let [slug,first,second,empty,query,other]=std::array::from_fn(|_|word());
    let doc=json!({"title":word(),"data":{
        "board":{"value":{"rows":[{"name":first,"city":"Pune","show":true},{"name":second,"city":"Delhi","show":1},{"name":"Hidden","show":[]}] }},
        "literal":{"value":"$filter"},"zero":{"value":0},"nothing":{"value":null}
    },"body":{"type":"stack","children":[
        {"type":"input","id":"filter","value":query},
        {"type":"select","id":"choice","options":[first,other],"value":other},
        {"type":"text","text":"Pick $choice"},
        {"type":"text","text":"$literal"},
        {"type":"text","when":["$nothing","$zero","$board.nope"],"text":"Unexpected"},
        {"type":"text","when":["$nothing","!$zero"],"text":"Rows $rows.count of $board.rows.length"},
        {"type":"stack","each":"$board.rows","id":"rows","search":"$filter",
         "template":{"type":"text","when":"$item.show","text":"Entry ${item.name}:${item.missing}"},
         "empty":{"type":"text","text":empty}}
    ]}});
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    let did=format!("COMP-10..13: {doc}");
    screen(&app,&did,&[&empty,"Rows 0 of 3","$filter",&format!("Pick {other}")],&["Unexpected"]).await;
    let search=format!("PUNE {}",first.to_uppercase());
    act(&app,&["type",&search,&query]).await;
    let a=format!("Entry {first}:");
    let b=format!("Entry {second}:");
    screen(&app,&did,&[&a,"Rows 1 of 3"],&[&empty,&b]).await;
    act(&app,&["type","",&search]).await;
    screen(&app,&did,&[&a,&b,"Rows 2 of 3"],&[&empty,"Entry Hidden:"]).await;
    let names=app.on_screen().await;
    assert!(names.iter().position(|s|s==&a)<names.iter().position(|s|s==&b),"{did}; expected {a} before {b}, got {names:?}");
    act(&app,&["clicknode",&other]).await;
    act(&app,&["clicknode",&first]).await;
    screen(&app,&did,&[&format!("Pick {first}")],&[&format!("Pick {other}")]).await;
}

// A user skill with a controllable upstream. Each call snapshots its result
// before waiting, so a later refresh can finish with different data.
async fn fixture(skill:&str)->App { scripted(skill,"").await }

async fn scripted(skill:&str, script:&str)->App {
    let session=word();
    let work=support::prepare_work(&[json!({"session":session,"time":1700000000,"said":word(),"reply":word()})]);
    let home=work.path();
    let dir=home.join("skills").join(skill);
    fs::create_dir_all(&dir).unwrap();
    let stream=!script.is_empty();
    fs::write(dir.join("SKILL.md"),format!("---\nname: {skill}\ndescription: Board\ndata:\n  read: {{run: [python3, run.py], stream: {stream}}}\nactions:\n  save: [python3, run.py]\n---\nBoard.")).unwrap();
    fs::write(dir.join("run.py"),format!(r#"import sys,json,pathlib,time
root=pathlib.Path({home:?})
args=json.load(sys.stdin)
{script}
key="save" if "action" in args else "query" if args else "all"
value=(root/key).read_text()
with (root/(key+".log")).open("a") as log:
    print(json.dumps(args), file=log)
for i in range(400):
    if not (root/("hold-"+value)).exists(): break
    time.sleep(.01)
if value=="fail": sys.exit(1)
if value=="broken": print("not json")
else: print(json.dumps(dict(label=value,done=False,options=[value])))
(root/("finished-"+value)).touch()
"#)).unwrap();
    let app=App::start_with_files(work,"claude",&[("OPEN_CONVERSATION",&session)]).await;
    act(&app,&["click","Artifacts"]).await;
    app
}

async fn calls(app:&App,key:&str,want:&[Value]) {
    let path=format!("{key}.log");
    assert!(eventually(async || app.file(&path).lines().map(serde_json::from_str::<Value>).collect::<Result<Vec<_>,_>>().ok().as_deref()==Some(want)).await,
        "ART-8: expected {key} stdin sequence {want:?}; got {:?}, screen {:?}",app.file(&path),app.on_screen().await);
}

/// ART-2, ART-7, ART-8, ART-9, COMP-13
#[tokio::test]
async fn dependent_runs_and_latest_result() {
    let [skill,slug,initial,edited,one,two,three,slow,last]=std::array::from_fn(|_|word());
    let app=fixture(&skill).await;
    let action=format!("{skill}.read");
    let doc=json!({"title":word(),"data":{"opts":{"source":action},"row":{"source":action,"with":{"q":"$query","tags":[true,7]}}},
        "body":{"type":"stack","children":[
            {"type":"input","id":"query","value":initial},
            {"type":"select","id":"pick","options":"$opts.options"},
            {"type":"text","text":"Picked $pick"},
            {"type":"text","text":"Result $row.label for $query"}
        ]}});
    let did=format!("ART-8 ART-9 COMP-13: {doc}");
    app.write("all",&one);
    app.write("query",&two);
    let saved=put(&app,&slug,&doc,200).await;
    refresh(&app,&slug,200).await;
    act(&app,&["pick",title(&doc)]).await;
    let result=|v:&str,q:&str|format!("Result {v} for {q}");
    screen(&app,&did,&[&format!("Picked {one}"),&result(&two,&initial)],&[]).await;
    app.write("query",&three);
    act(&app,&["focus-field",&initial]).await;
    act(&app,&["type",&edited,&initial]).await;
    screen(&app,&did,&[&result(&three,&edited)],&[]).await;
    let focused=desktop(app.pid(),&["focused-value"]).await;
    assert_eq!(String::from_utf8_lossy(&focused.stdout).trim(),edited,"{did}; expected focus retained after result, got {focused:?}");
    calls(&app,"query",&[json!({"q":initial,"tags":[true,7]}),json!({"q":edited,"tags":[true,7]})]).await;
    calls(&app,"all",&[json!({})]).await;
    app.write("query",&slow);
    app.write(&format!("hold-{slow}"),"");
    app.write("all",&three);
    refresh(&app,&slug,200).await;
    screen(&app,&did,&[&format!("Picked {three}"),&result(&three,&edited)],&[]).await;
    assert!(eventually(async ||app.file("query.log").lines().count()==3).await,"{did}; expected slow refresh started, got {}",app.file("query.log"));
    app.write("query",&last);
    cli(&app,&["artifacts","refresh",&slug],&[]);
    screen(&app,&did,&[&result(&last,&edited)],&[]).await;
    fs::remove_file(app.path(&format!("hold-{slow}"))).unwrap();
    assert!(eventually(async ||app.path(&format!("finished-{slow}")).exists()).await,"{did}; expected held source {slow} to finish; log {}",app.file("query.log"));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    screen(&app,&did,&[&result(&last,&edited)],&[&result(&slow,&edited)]).await;
    assert_eq!(get(&app,&format!("/{slug}"),200).await,saved,"{did}; refresh must not write a revision");
}

/// ART-8, ART-9, ART-10, COMP-10
#[tokio::test]
async fn optimistic_tick_and_recovery() {
    let [skill,slug,label,one,two,three]=std::array::from_fn(|_|word());
    let app=fixture(&skill).await;
    let doc=json!({"title":word(),"data":{"row":{"source":format!("{skill}.read")}},
        "body":{"type":"stack","children":[
            {"type":"check","id":"ok","text":label,"done":"$row.done","action":format!("{skill}.save")},
            {"type":"text","text":"State $ok: $row.label"}
        ]}});
    let did=format!("ART-8..10: {doc}");
    let state=|v:&str,b:bool|format!("State {b}: {v}");
    app.write("all",&one);
    app.write("save","fail");
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    screen(&app,&did,&[&state(&one,false)],&[]).await;
    let before=app.on_screen().await;
    act(&app,&["click",&label]).await;
    assert!(eventually(async ||app.file("save.log").contains("true")).await,"{did}; expected tick sent, got {}",app.file("save.log"));
    screen(&app,&did,&[&state(&one,false)],&[]).await;
    assert!(eventually(async ||app.on_screen().await.iter().any(|s|!before.contains(s)&&!s.contains("State "))).await,
        "{did}; expected failed tick error in addition to {before:?}, got {:?}",app.on_screen().await);
    app.write("save","success");
    app.write("all",&two);
    app.write(&format!("hold-{two}"),"");
    act(&app,&["click",&label]).await;
    calls(&app,"all",&[json!({}),json!({})]).await;
    screen(&app,&did,&[&state(&one,true)],&[]).await;
    fs::remove_file(app.path(&format!("hold-{two}"))).unwrap();
    screen(&app,&did,&[&state(&two,false)],&[]).await;
    let healthy=app.on_screen().await;
    for bad in ["broken","fail"] {
        app.write("all",bad);
        refresh(&app,&slug,200).await;
        let errors=async ||app.on_screen().await.into_iter().filter(|s|!healthy.contains(s)).collect::<Vec<_>>();
        assert!(eventually(async ||!errors().await.is_empty()).await,
            "{did}; expected error for {bad} alongside {healthy:?}, got {:?}",app.on_screen().await);
        screen(&app,&did,&[&state(&two,false)],&[]).await;
        let error=errors().await;
        app.write("all",&three);
        refresh(&app,&slug,200).await;
        screen(&app,&did,&[&state(&three,false)],&error.iter().map(String::as_str).collect::<Vec<_>>()).await;
        app.write("all",&two);
        refresh(&app,&slug,200).await;
        screen(&app,&did,&[&state(&two,false)],&[&state(&three,false)]).await;
    }
}

/// SKILL-6, ART-8, COMP-10, COMP-11
#[tokio::test]
async fn built_in_pr_board() {
    use std::os::unix::fs::PermissionsExt;
    let session=word();
    let work=support::prepare_work(&[json!({"session":session,"time":1700000000,"said":word(),"reply":word()})]);
    let bin=work.path().join("test-bin");
    fs::create_dir_all(&bin).unwrap();
    let gh=bin.join("gh");
    // Serve gh's PR list interface, not the board's transformed fields.
    fs::write(&gh,r#"#!/usr/bin/env python3
import json,pathlib,sys
root=pathlib.Path(__file__).parent.parent
args=sys.argv[1:]
with (root/'calls').open('a') as log: print(args,file=log)
def option(*keys):
    for i,a in enumerate(args):
        for key in keys:
            if a==key: return args[i+1]
            if a.startswith(key+'='): return a.split('=',1)[1]
    return ''
if (root/'offline').exists(): sys.exit(1)
assert option('-R','--repo')=='anujdhillxn/saambha'
state=option('-s','--state') or 'open'
label=option('-l','--label')
rows=json.loads((root/'prs').read_text())[state]
print(json.dumps([r for r in rows if not label or label in [x['name'] for x in r['labels']]][:int(option('-L','--limit') or 30)]))
"#).unwrap();
    fs::set_permissions(&gh,fs::Permissions::from_mode(0o755)).unwrap();
    let app=App::start_with_files(work,"claude",&[("OPEN_CONVERSATION",&session)]).await;
    act(&app,&["click","Artifacts"]).await;
    let mut rows=json!({});
    let mut expected=vec![];
    for state in ["open","merged","closed"] {
        let mut lines=vec![];
        let mut prs=vec![];
        for (i,(label,kind,status,conclusion,checks)) in [
            ("cleanup","Code cleanup","COMPLETED","SUCCESS","passed"),
            ("bug","Bug hunt","COMPLETED","FAILURE","failed"),
            ("cleanup","Code cleanup","IN_PROGRESS","","running"),
            ("bug","Bug hunt","","","none")
        ].into_iter().enumerate() {
            let number=410-i;
            let title=word();
            let link=format!("https://github.com/anujdhillxn/saambha/pull/{number}");
            let rollup=if status.is_empty(){json!([])}else{json!([{"__typename":"CheckRun","status":status,"conclusion":conclusion}])};
            prs.push(json!({"number":number,"title":title,"url":link,"labels":[{"name":label}],
                "createdAt":"2025-01-02T02:00:00Z","updatedAt":format!("2025-01-0{}T02:00:00Z",8-i),
                "additions":number,"deletions":i,"statusCheckRollup":rollup,"state":state.to_uppercase()}));
            lines.push(format!("{number} {title} {kind} +{number} −{i} {checks} {link}"));
        }
        rows[state]=json!(prs);
        expected.push((state,lines));
    }
    app.write("prs",&rows.to_string());
    for (state,lines) in expected {
        let doc=json!({"title":word(),"data":{"prs":{"source":"saambha-agents.prs","with":{"state":state}}},
            "body":{"type":"stack","each":"$prs","template":{"type":"text",
            "text":"$item.number $item.title $item.kind $item.changes $item.checks $item.link"}}});
        let slug=word();
        put(&app,&slug,&doc,200).await;
        act(&app,&["pick",title(&doc)]).await;
        let got=async ||app.on_screen().await.into_iter().filter(|s|s.contains("/saambha/pull/")).collect::<Vec<_>>();
        assert!(eventually(async ||got().await==lines).await,
            "SKILL-6: {doc} with {rows}; expected {lines:?} newest first; got {:?}, GitHub calls {}",app.on_screen().await,app.file("calls"));
        if state=="closed" {
            let before=app.on_screen().await;
            app.write("offline","");
            refresh(&app,&slug,200).await;
            assert!(eventually(async ||got().await==lines && app.on_screen().await.iter().any(|n|!before.contains(n))).await,
                "SKILL-6 ART-9: GitHub unavailable for {doc}; expected prior results plus error, saw {:?}",app.on_screen().await);
        }
    }
}

/// ART-4, ART-8, ART-9, DOT-5
#[tokio::test]
async fn old_revision_refreshes_on_selection_and_panel_reopen() {
    let [skill,slug,now,second]=std::array::from_fn(|_|word());
    let app=fixture(&skill).await;
    let old=json!({"title":word(),"data":{"row":{"source":format!("{skill}.read")}},
        "body":{"type":"text","text":"Current $row.label"}});
    let new=document();
    app.write("all",&word());
    put(&app,&slug,&old,200).await;
    put(&app,&slug,&new,200).await;
    act(&app,&["pick",title(&new)]).await;
    screen(&app,"ART-8: opened static latest",&[body(&new),"v2"],&[]).await;
    app.write("all",&now);
    act(&app,&["clicknode","v2"]).await;
    act(&app,&["clicknode","v1"]).await;
    screen(&app,&format!("ART-8: selected {old} with current result {now}"),
        &["Restore",&format!("Current {now}")],&[body(&new)]).await;
    calls(&app,"all",&[json!({})]).await;

    let previous=format!("Current {now}");
    act(&app,&["click","Close"]).await;
    screen(&app,"ART-8 DOT-5: closed panel on v1",&[],&["Pop out",&previous]).await;
    app.write("all",&second);
    app.click_dot().await;
    screen(&app,&format!("ART-8 DOT-5: reopened panel on v1 {old} after source changed"),
        &["Restore",&format!("Current {second}")],&[&previous,body(&new)]).await;
    calls(&app,"all",&[json!({}),json!({})]).await;
}

#[path="streams.rs"]
mod streams;

/// SKILL-2, SKILL-5, SKILL-7, ART-1, ART-7, ART-8, COMP-9
#[tokio::test]
async fn provider_registration() {
    let [skill,slug,label,value,marker,session]=std::array::from_fn(|_|word());
    let work=support::prepare_work(&[json!({"session":session,"time":1700000000,"said":word(),"reply":word()})]);
    let home=work.path();
    let dirs=[home.join(word()),home.join(word())];
    let prefs=home.join(".local/share/saambha/preferences.json");
    fs::create_dir_all(prefs.parent().unwrap()).unwrap();
    fs::write(prefs,json!({"harness":null,"effort":null,"models":{},"conversations":{},
        "advanced":{"skills_dir":dirs}}).to_string()).unwrap();
    for (base,result) in dirs.iter().zip([word(),value.clone()]) {
        let dir=base.join(&skill);
        fs::create_dir_all(&dir).unwrap();
        fs::write(base.join("outside.py"),"pass").unwrap();
        fs::write(dir.join("SKILL.md"),format!(r#"---
name: {skill}
description: Board
actions:
  both: [python3, act.py]
  save: [python3, act.py]
data:
  both: [python3, read.py, "{result}"]
  read: [python3, read.py]
  missing: [python3, missing.py]
  outside: [python3, ../outside.py]
---
Board."#)).unwrap();
        fs::write(dir.join("read.py"),"import json,sys\nprint(json.dumps(dict(label=sys.argv[-1]), indent=2))").unwrap();
        fs::write(dir.join("act.py"),format!("import pathlib\n(pathlib.Path({home:?})/'acted').write_text('{marker}')")).unwrap();
    }
    let app=App::start_with_files(work,"claude",&[("SKILLS_DIR",""),("OPEN_CONVERSATION",&session)]).await;
    let both=format!("{skill}.both");
    let mut doc=json!({"title":word(),"data":{"row":{"source":both}},
        "body":{"type":"stack","children":[{"type":"text","text":"$row.label"},
            {"type":"button","label":label,"action":both}]}});
    for name in ["missing","outside","save"] {
        doc["data"]["row"]["source"]=json!(format!("{skill}.{name}"));
        put(&app,&slug,&doc,422).await;
    }
    doc["data"]["row"]["source"]=json!(both);
    for name in [format!("{skill}.read"),"saambha-agents.prs".into()] {
        doc["body"]["children"][1]["action"]=json!(name);
        put(&app,&slug,&doc,422).await;
    }
    doc["body"]["children"][1]["action"]=json!(both);
    put(&app,&slug,&doc,200).await;
    act(&app,&["click","Artifacts"]).await;
    act(&app,&["pick",title(&doc)]).await;
    let did=format!("SKILL-7: {doc} with later provider returning {value}");
    screen(&app,&did,&[&value,&label],&[]).await;
    assert!(!app.path("acted").exists(),"{did}; opening ran the action");
    act(&app,&["click",&label]).await;
    assert!(eventually(async ||app.file("acted")==marker).await,
        "{did}; clicked {label}, expected action marker {marker}, got {:?}",app.file("acted"));
    fs::remove_file(dirs[1].join(&skill).join("read.py")).unwrap();
    put(&app,&slug,&doc,422).await;
}
