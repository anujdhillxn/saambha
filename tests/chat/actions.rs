use super::*;
use std::fs;

async fn setup(url: &str, skill: &str) -> App {
    streaming_in(url, profile(skill, &[]), &[("SKILLS_DIR","")]).await
}

fn profile(skill: &str, history: &[Value]) -> tempfile::TempDir {
    let work = support::prepare_work(history);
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
    work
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

/// COMP-7, COMP-9, SKILL-5, COMP-13, COMP-14
#[tokio::test]
async fn invalid_actions(){
    let titles = Model::start(Answer::Fail).await;
    let skill = word();
    let app = setup(&titles.url,&skill).await;
    let button = |label:&str,action:&str|json!({"type":"button","label":label,"action":action});
    let action = format!("{skill}.save");
    let prefs: Value = serde_json::from_str(&app.file(".local/share/saambha/preferences.json")).unwrap();
    let base = prefs["advanced"]["skills_dir"][1].as_str().unwrap();
    let command = json!(["python3",format!("{base}/{skill}/save.py")]);
    for (i,bad) in [
        json!({"type":"select","options":[]}),
        json!({"type":"select","options":[word()],"value":word()}),
        json!({"type":"text","text":word(),"when":"$name"}),
        json!({"type":"stack","children":[],"each":"$name"}),
        json!({"type":"stack","children":[],"template":{"type":"text","text":word()}}),
        json!({"type":"stack","children":[],"search":"$name"}),
        json!({"type":"stack","children":[],"empty":{"type":"text","text":word()}}),
        json!({"type":"card","title":word(),"check":{"done":false},"action":action}),
        json!({"type":"card","title":word(),"check":{"done":false},"inputs":["name"]}),
        json!({"type":"card","title":word(),"check":{"done":false,"action":word()}}),
        json!({"type":"card","title":word(),"check":{"done":false,"on_done":command}}),
        json!({"type":"check","text":word(),"done":false,"on_done":command}),
        button("",&format!("{skill}.save")),button(&word(),""),
        button(&word(),&format!("{skill}.{}",word())),
        button(&word(),&format!("{skill}.missing")),
        button(&word(),&format!("{skill}.outside")),
        json!({"type":"input","action":word()}),
        json!({"type":"check","text":word(),"done":false,"action":word()})
    ].into_iter().enumerate(){
        app.type_in_chat(&word()).await;
        let run = 2*i+1;
        let reply = json!({"type":"stack","children":[{"type":"input","id":"name","value":word()},bad]});
        finish(&app,run,1,&json!({"say":word(),"reply":reply})).await;
        let sent=format!("COMP-7 COMP-9 COMP-13 COMP-14 SKILL-5: {bad}");
        assert!(eventually(async || app.path(&format!("run{}",run+1)).exists()).await,
            "{sent}; expected rejection and retry; got {:?}",app.on_screen().await);
        let ok = word();
        finish(&app,run+1,1,&json!({"say":ok,"reply":{"type":"text","text":ok}})).await;
        shown(&app,&sent,&[&ok,"Send"],&["Stop"]).await;
    }
}

/// ART-4, ART-6, COMP-8, COMP-9, SKILL-5
#[tokio::test]
async fn artifact_action_receives_edited_state() {
    let titles = Model::start(Answer::Fail).await;
    let skill = word();
    let app = setup(&titles.url, &skill).await;
    fs::create_dir_all(app.path(".local/share/saambha/out")).unwrap();
    let [slug, title, initial, edited, label, save] = std::array::from_fn(|_| word());
    let action = format!("{skill}.save");
    let button = json!({"type":"button","label":save,"action":action,"inputs":["name","ok"]});
    let check = json!({"type":"check","id":"ok","text":label,"done":false,"action":action,"inputs":["ok"]});
    let card = json!({"type":"card","title":word(),"id":"card","check":{"done":false,"action":action,"inputs":["name"]}});
    // The unnamed checkbox click targets the first check; the standalone one has its own label.
    let mut doc = json!({"title":title,"body":{"type":"stack","children":[
        {"type":"input","id":"name","value":initial},card,check,
        {"type":"text","text":"Hello ${name} $ok $card"},button
    ]}});
    let sent = format!("ART-4 ART-6 COMP-9: PUT {slug} {doc}");
    let c = app.device(HERE);
    let put = async |body:&Value| {
        let (status,saved) = c.send(c.http.put(format!("{}/artifacts/{slug}",app.url)).json(body)).await;
        assert_eq!(status,StatusCode::OK,"{sent}; expected {body} accepted; got {status} {saved}");
        saved
    };
    let saved = put(&doc).await;
    let unchanged = async || {
        let (code,latest) = c.get(&format!("/artifacts/{slug}")).await;
        assert!(code == StatusCode::OK && latest == saved,
            "{sent}; expected unchanged {saved}; GET returned {code} {latest}");
    };
    let verify = async |source:Value, inputs:Value| {
        let expected = json!({"action":action,"source":source,"inputs":inputs});
        assert!(eventually(async || {
            let mut data = serde_json::from_str::<Value>(&app.file("received")).unwrap_or_default();
            if matches!(source["type"].as_str(), Some("check" | "card"))
                && let Some(fields) = data["source"].as_object_mut()
            {
                fields.retain(|key, v| source.get(key).is_some()
                    || !(v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty)));
            }
            data == expected
        }).await,"{sent}; expected {expected}, got {:?}",app.file("received"));
        unchanged().await;
    };
    let open = async || {
        app.click("Artifacts").await;
        app.pick(&title).await;
        shown(&app,&sent,&[&save,&format!("Hello {initial} false false"),"Chat","Send"],&[]).await;
    };
    open().await;
    interact(&app,&["type",&edited,&initial],&sent).await;
    for done in [true,false,true] {
        interact(&app,&["click",&label],&sent).await;
        shown(&app,&sent,&[&format!("Hello {edited} {done} {}",!done)],&[]).await;
        let mut source = check.clone();
        source["done"] = json!(done);
        verify(source,json!({"ok":done})).await;

        interact(&app,&["click-check"],&sent).await;
        shown(&app,&sent,&[&format!("Hello {edited} {done} {done}")],&[]).await;
        let mut source = card.clone();
        source["check"]["done"] = json!(done);
        verify(source,json!({"name":edited})).await;
    }
    interact(&app,&["click",&save],&sent).await;
    verify(button,json!({"name":edited,"ok":true})).await;
    app.click("Conversations").await;
    shown(&app,&sent,&["Send"],&[&save]).await;
    open().await;
    unchanged().await;
    for done in [true,false] {
        doc["body"]["children"][1]["check"]["done"] = json!(done);
        doc["body"]["children"][2]["done"] = json!(done);
        put(&doc).await;
        shown(&app,&format!("{sent}; updated to {doc}"),&[&format!("Hello {initial} {done} {done}")],&[]).await;
    }
}

/// SKILL-3, COMP-6, COMP-9
#[tokio::test]
async fn refs_from_both_skill_directories() {
    let titles = Model::start(Answer::Fail).await;
    let skill = word();
    let work = profile(&skill, &[]);
    let prefs: Value = serde_json::from_slice(&fs::read(work.path().join(".local/share/saambha/preferences.json")).unwrap()).unwrap();
    let labels = [word(), word()];
    let mut refs = vec![];
    for (dir, label) in prefs["advanced"]["skills_dir"].as_array().unwrap().iter().zip(&labels) {
        let path = std::path::Path::new(dir.as_str().unwrap()).join(&skill).join(format!("{}.json",word()));
        fs::write(&path,json!({"type":"text","text":label}).to_string()).unwrap();
        refs.push(json!({"type":"ref","path":path}));
    }
    let app = streaming_in(&titles.url,work,&[("SKILLS_DIR","")]).await;
    let title = word();
    let action = format!("{skill}.save");
    refs.push(json!({"type":"input","id":"field","value":word()}));
    refs.push(json!({"type":"card","title":title,"id":"ok","check":{"done":false,"action":action,"inputs":["field"]}}));
    let reply = json!({"say":word(),"reply":{"type":"stack","children":refs}});
    app.type_in_chat(&word()).await;
    finish(&app,1,1,&reply).await;
    let sent = format!("SKILL-3 COMP-6 COMP-9: {reply}");
    shown(&app,&sent,&[&labels[0],&labels[1],&title,"Send"],&["Stop"]).await;
    verify_card(&app,&sent,&title,&action,refs[2]["value"].as_str().unwrap()).await;
}

/// COMP-9: legacy saved card alongside its check, not a new reply.
#[tokio::test]
async fn saved_card_action() {
    let [skill, title, value] = std::array::from_fn(|_| word());
    let action = format!("{skill}.save");
    let card = json!({"type":"card","title":title,"id":"box","check":{"done":false},"action":action,"inputs":["field"]});
    let details = json!({"type":"stack","children":[{"type":"input","id":"field","value":value},card]});
    let (session,_,mut history) = conversation(5);
    history[0]["details"] = json!(details.to_string());
    let app = App::start_with_files(profile(&skill,&history),"claude",&[("SKILLS_DIR",""),("OPEN_CONVERSATION",&session)]).await;
    let sent = format!("COMP-9: loaded saved {details}");
    shown(&app,&sent,&[&title],&[]).await;
    verify_card(&app,&sent,&title,&action,&value).await;
}

async fn verify_card(app:&App,sent:&str,title:&str,action:&str,value:&str) {
    interact(app,&["click-check"],sent).await;
    assert!(eventually(async || {
        let data = serde_json::from_str::<Value>(&app.file("received")).unwrap_or_default();
        data["action"] == action && data["inputs"] == json!({"field":value})
            && data["source"]["title"] == title && data["source"]["check"]["done"] == true
    }).await,"{sent}; expected ticked card invoking {action} with field={value} only, got {:?}",app.file("received"));
}

/// ART-4, ART-6, ART-14, ART-15
#[tokio::test]
async fn artifact_choices_answer_in_artifact_chat() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let [slug,title,marker,answer,previous] = std::array::from_fn(|_| word());
    app.type_in_chat(&previous).await;
    finish(&app,1,1,&json!({"say":word()})).await;
    shown(&app,"ART-6: established open conversation",&[&previous,"Send"],&["Stop"]).await;
    let doc = json!({"title":title,"body":{"type":"stack","children":[
        {"type":"text","text":marker},{"type":"choices","options":[word(),answer]}]}});
    let sent = format!("ART-4 ART-6: PUT {slug} {doc}");
    let c = app.device(HERE);
    let (status,saved) = c.send(c.http.put(format!("{}/artifacts/{slug}",app.url)).json(&doc)).await;
    assert_eq!(status,StatusCode::OK,"{sent}; expected choices accepted, got {status} {saved}");
    app.click("Artifacts").await;
    app.pick(&title).await;
    shown(&app,&sent,&[&marker,&answer,"Submit","Send"],&[&previous]).await;
    interact(&app,&["click",&answer],&sent).await;
    interact(&app,&["click","Submit"],&sent).await;
    assert!(eventually(async || app.path("run2").exists()).await,
        "{sent}; submitting {answer} should start a run, saw {:?}",app.on_screen().await);
    let reply = word();
    finish(&app,2,1,&json!({"say":reply})).await;
    assert!(eventually(async || {
        let h = app.history();
        h.len()==2 && h[0]["session"]!=h[1]["session"] && h[1]["said"].as_str().is_some_and(|s|s.contains(&answer))
    }).await,"{sent}; expected {answer} in separate conversation from {previous}, got {:?}",app.history());
    shown(&app,&sent,&[&marker,&reply,"Send"],&[&previous]).await;
    let (code,latest) = c.get(&format!("/artifacts/{slug}")).await;
    assert!(code==StatusCode::OK && latest==saved,
        "{sent}; expected unchanged {saved} after submitting {answer}, got {code} {latest}");
}

/// COMP-8, COMP-13, COMP-14
#[tokio::test]
async fn reply_select_keeps_dots_literal() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let [a,b]=[word(),word()];
    let reply=json!({"say":word(),"reply":{"type":"stack","children":[
        {"type":"select","id":"choice","options":[a,b]},
        {"type":"text","text":"Pick $choice.name $unmatched.path"}
    ]}});
    let did=format!("COMP-8 COMP-13 COMP-14: {reply}");
    app.type_in_chat(&word()).await;
    finish(&app,1,1,&reply).await;
    let line=|s:&str|format!("Pick {s}.name $unmatched.path");
    shown(&app,&did,&[&line(&a),"Send"],&["Stop"]).await;
    interact(&app,&["clicknode",&a],&did).await;
    interact(&app,&["clicknode",&b],&did).await;
    shown(&app,&did,&[&line(&b)],&[&line(&a)]).await;
}

/// ART-14, ART-15
#[tokio::test]
async fn artifact_stream_finishes_away_from_board() {
    let titles = Model::start(Answer::Fail).await;
    let app = streaming(&titles.url).await;
    let [slug,title,marker,message,partial,reply] = std::array::from_fn(|_| word());
    let doc = json!({"title":title,"body":{"type":"text","text":marker}});
    let sent = format!("ART-14 ART-15: sent {message} beside {slug} {doc}");
    let c = app.device(HERE);
    let (status,saved) = c.send(c.http.put(format!("{}/artifacts/{slug}",app.url)).json(&doc)).await;
    assert_eq!(status,StatusCode::OK,"{sent}; expected board accepted, got {status} {saved}");
    app.click("Artifacts").await;
    app.pick(&title).await;
    shown(&app,&sent,&[&marker,"Send"],&[]).await;
    app.type_in_chat(&message).await;
    shown(&app,&sent,&[&marker,"Thinking","Stop"],&[]).await;
    delta(&app,1,1,&format!(r#"{{"say":"{partial}"#)).await;
    shown(&app,&sent,&[&marker,&partial],&["Thinking"]).await;
    app.click("Conversations").await;
    shown(&app,&sent,&["New conversation"],&[&marker,&partial]).await;
    finish(&app,1,2,&json!({"say":reply})).await;
    assert!(eventually(async || app.history().iter().any(|e|e["said"]==message && e["reply"]==reply)).await,
        "{sent}; expected background completion {reply}, got {:?}",app.history());
    shown(&app,&sent,&["New conversation"],&[&message,&reply]).await;
    app.click("Artifacts").await;
    app.pick(&title).await;
    shown(&app,&sent,&[&marker,&message,&reply,"Send"],&["Stop",&partial]).await;
}
