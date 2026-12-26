use super::*;
use std::fs;

async fn setup(url: &str, skill: &str) -> App {
    let work = support::prepare_work(&[]);
    let home = work.path();
    let dirs = [home.join(word()), home.join(word())];
    let prefs = home.join(".local/share/saambha/preferences.json");
    fs::create_dir_all(prefs.parent().unwrap()).unwrap();
    fs::write(prefs, json!({"harness":null,"effort":null,"models":{},"conversations":{},
        "advanced":{"skills_dir":dirs}}).to_string()).unwrap();
    for (base, log) in dirs.iter().zip(["shadowed","received"]) {
        let dir = base.join(skill);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), format!("---\nname: {skill}\ndescription: Record input\nactions:\n  save: [\"python3\", \"save.py\"]\n  outside: [\"python3\", \"../other.py\"]\n  missing: [\"python3\", \"missing.py\"]\n---\nRecord input.\n")).unwrap();
        fs::write(base.join("other.py"), "pass").unwrap();
        fs::write(dir.join("save.py"),format!(r#"import sys,json,pathlib
home = pathlib.Path({home:?})
data = sys.stdin.read()
(home / "{log}").write_text(data)
values = json.loads(data)["inputs"]
if "name" in values:
    (home / ".local/share/saambha/out/result.json").write_text(json.dumps(dict(type="text",text="Saved "+values["name"])))
"#)).unwrap();
    }
    streaming_in(url,work,&[("SKILLS_DIR","")]).await
}

async fn interact(app:&App, args:&[&str], sent:&str) {
    let out = support::desktop(app.pid(),args).await;
    assert!(out.status.success(),"COMP-7..9: {sent}; expected {args:?} to succeed; got {out:?}, screen {:?}",app.on_screen().await);
}

/// COMP-7, COMP-8
#[tokio::test]
async fn bindings() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let [old,new,label] = [word(),word(),word()];
    let reply = json!({"say":word(),"reply":[{"children":[
        {"type":"input","id":"name","value":old},
        {"type":"check","id":"ok","text":label,"done":false},
        {"type":"text","text":"Hello $name ${ok} $foo"},
        {"type":"text","text":"Also ${name} $ok"}]}]});
    let sent = format!("COMP-7 COMP-8: {reply}");
    app.type_in_chat(&word()).await;
    finish(&app,1,1,&reply).await;
    shown(&app,&sent,&[&format!("Hello {old} false $foo"),&format!("Also {old} false"),"Send"],&["Stop"]).await;
    interact(&app,&["type",&new,&old],&sent).await;
    shown(&app,&sent,&[&format!("Hello {new} false $foo"),&format!("Also {new} false")],&[&format!("Hello {old}")]).await;
    interact(&app,&["click",&label],&sent).await;
    shown(&app,&sent,&[&format!("Hello {new} true $foo"),&format!("Also {new} true")],&[&format!("{new} false")]).await;
}

/// COMP-6, COMP-7, COMP-9, SKILL-2, SKILL-5
#[tokio::test]
async fn skill_triggers() {
    let titles = Model::start(Answer::Fail).await;
    let skill = word();
    let app = setup(&titles.url, &skill).await;
    let action = format!("{skill}.save");
    let [first, second, third, label, save, initial] = std::array::from_fn(|_| word());
    let path = app.path(".local/share/saambha/out/result.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, json!({"type":"text","text":initial}).to_string()).unwrap();
    let input = json!({"type":"input","id":"name","value":first,"action":action});
    let mut check = json!({"type":"check","id":"ok","text":label,"done":false,"action":action});
    let button = json!({"type":"button","label":save,"action":action,"inputs":["name"]});
    let reply = json!({"say":word(),"reply":{"type":"stack","children":[
        input, check, button, {"type":"ref","path":path,"live":true}
    ]}});
    let sent = format!("COMP-7 COMP-9 SKILL-2 SKILL-5: {reply}");
    app.type_in_chat(&word()).await;
    finish(&app, 1, 1, &reply).await;
    shown(&app, &sent, &[&initial, &save, "Send"], &["Stop"]).await;

    let verify = async |source: &Value, inputs: Value, previous: &str| {
        let expected = json!({"action":action,"source":source,"inputs":inputs});
        let did = format!("{sent}; triggered {}", source["type"]);
        assert!(eventually(async || {
            serde_json::from_str::<Value>(&app.file("received")).ok().as_ref() == Some(&expected)
        }).await && !app.path("shadowed").exists(),
            "{did}; expected stdin {expected} only at later skill; later {:?}, earlier {:?}, screen {:?}",
            app.file("received"), app.file("shadowed"), app.on_screen().await);
        let updated = format!("Saved {}", inputs["name"].as_str().unwrap());
        shown(&app, &format!("COMP-6 {did}"), &[&updated], &[previous]).await;
        updated
    };

    interact(&app, &["focus-field", &first], &sent).await;
    interact(&app, &["key", "Return"], &sent).await;
    let entered = verify(&input, json!({"name":first,"ok":false}), &initial).await;

    interact(&app, &["type", &second, &first], &sent).await;
    interact(&app, &["click", &label], &sent).await;
    check["done"] = json!(true);
    let checked = verify(&check, json!({"name":second,"ok":true}), &entered).await;

    interact(&app, &["type", &third, &second], &sent).await;
    interact(&app, &["click", &save], &sent).await;
    verify(&button, json!({"name":third}), &checked).await;
}

/// COMP-7, COMP-9, SKILL-5
#[tokio::test]
async fn invalid_actions(){
    let titles = Model::start(Answer::Fail).await;
    let skill = word();
    let app = setup(&titles.url,&skill).await;
    let button = |label:&str,action:&str|json!({"type":"button","label":label,"action":action});
    for (i,bad) in [
        button("",&format!("{skill}.save")),button(&word(),""),
        button(&word(),&format!("{skill}.{}",word())),
        button(&word(),&format!("{skill}.missing")),
        button(&word(),&format!("{skill}.outside")),
        json!({"type":"input","action":word()}),
        json!({"type":"check","text":word(),"done":false,"action":word()})
    ].into_iter().enumerate(){
        app.type_in_chat(&word()).await;
        let run = 2*i+1;
        finish(&app,run,1,&json!({"say":word(),"reply":bad})).await;
        let sent=format!("COMP-7 COMP-9 SKILL-5: {bad}");
        assert!(eventually(async || app.path(&format!("run{}",run+1)).exists()).await,
            "{sent}; expected rejection and retry; got {:?}",app.on_screen().await);
        let ok = word();
        finish(&app,run+1,1,&json!({"say":ok,"reply":{"type":"text","text":ok}})).await;
        shown(&app,&sent,&[&ok,"Send"],&["Stop"]).await;
    }
}

/// ART-4, COMP-8, COMP-9, SKILL-5
#[tokio::test]
async fn artifact_action_receives_edited_state() {
    let titles = Model::start(Answer::Fail).await;
    let skill = word();
    let app = setup(&titles.url, &skill).await;
    fs::create_dir_all(app.path(".local/share/saambha/out")).unwrap();
    let [slug, title, initial, edited, label, save] = std::array::from_fn(|_| word());
    let action = format!("{skill}.save");
    let button = json!({"type":"button","label":save,"action":action,"inputs":["name","ok"]});
    let doc = json!({"title":title,"body":{"type":"stack","children":[
        {"type":"input","id":"name","value":initial},
        {"type":"check","id":"ok","text":label,"done":false},
        {"type":"text","text":"Hello ${name} $ok"},button
    ]}});
    let sent = format!("ART-4: PUT {slug} {doc}");
    let c = app.device(HERE);
    let (status, got) = c.send(c.http.put(format!("{}/artifacts/{slug}",app.url)).json(&doc)).await;
    assert_eq!(status, StatusCode::OK, "{sent}; expected registered action accepted, got {status} {got}");
    app.click("Artifacts").await;
    app.pick(&title).await;
    shown(&app,&sent,&[&save,&format!("Hello {initial} false")],&["Send"]).await;
    interact(&app,&["type",&edited,&initial],&sent).await;
    interact(&app,&["click",&label],&sent).await;
    shown(&app,&sent,&[&format!("Hello {edited} true")],&[]).await;
    interact(&app,&["click",&save],&sent).await;
    let expected = json!({"action":action,"source":button,"inputs":{"name":edited,"ok":true}});
    assert!(eventually(async || serde_json::from_str::<Value>(&app.file("received")).ok().as_ref()==Some(&expected)).await,
        "{sent}; clicked {save} after editing; expected skill stdin {expected}, got {:?}", app.file("received"));
}
