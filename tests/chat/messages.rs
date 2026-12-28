use super::*;

async fn ui(app:&App,args:&[&str])->String {
    let out=desktop(app.pid(),args).await;
    assert!(out.status.success(),"CHAT-37..40: expected {args:?} to work; got {out:?}, screen {:?}",app.on_screen().await);
    String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').into()
}

async fn bar(app:&App,message:&str,want:&[&str]) {
    let buttons=|nodes:&[support::Node]| nodes.iter()
        .filter(|n| n.shown() && matches!(n.role.as_str(),"button"|"push button") && matches!(n.name.as_str(),"Copy"|"Use again"|"Steer"|"Edit"|"Remove"))
        .cloned().collect::<Vec<_>>();
    assert!(eventually(async || {
        // Re-locate the message on every poll: the bar may move after activation.
        if !desktop(app.pid(),&["mouseover",message]).await.status.success() {return false;}
        let nodes=support::nodes(app).await;
        let got=buttons(&nodes);
        // These user messages are fully visible: the buttons straddle their top edge.
        // The only reply has a unique Copy-only bar below its multi-component body.
        let aligned=want==["Copy"] || nodes.iter().rev().find(|n|n.shown() && n.name==message)
            .is_some_and(|m|got.iter().all(|b| b.at[1]<=m.at[1] && m.at[1]<=b.bottom()));
        aligned && got.len()==want.len() && want.iter().all(|s|got.iter().any(|b| b.name==*s))
    }).await,"CHAT-37: hovering {message:?}, expected only {want:?} on that message, saw {:?}, screen {:?}",buttons(&support::nodes(app).await),app.on_screen().await);
}

async fn copy(app:&App,message:&str)->String {
    ui(app,&["click","Copy"]).await;
    assert!(eventually(async || clipboard(app,message).contains(message)).await,
        "CHAT-40: expected clipboard to contain {message:?}, got {:?}",clipboard(app,message));
    clipboard(app,message)
}

fn clipboard(app:&App,message:&str)->String {
    let mut cmd=std::process::Command::new("/usr/bin/python3");
    app.apply_display_env(&mut cmd);
    let out=cmd.args(["-c","import gi; gi.require_version('Gtk','3.0'); from gi.repository import Gtk,Gdk; print(Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).wait_for_text(),end='')"]).output().unwrap();
    assert!(out.status.success(),"CHAT-40: reading clipboard after copying {message:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into()
}

/// CHAT-37, CHAT-40
#[tokio::test]
async fn message_actions_and_markdown() {
    let titles=Model::start(Answer::Fail).await;
    let app=streaming(&titles.url).await;
    let [user,intro,a,b,x,y,last,draft]=std::array::from_fn(|_|word());
    let user=format!("{user} **{}**",word());
    let reply=json!({"say":word(),"reply":[{"children":[{"type":"text","text":format!("**{intro}**")},
        {"type":"table","columns":[a,b],"rows":[[x,y]]},{"type":"check","text":last,"done":true}]}]});
    send(&app,&user).await;
    finish(&app,1,1,&reply).await;
    shown(&app,&format!("CHAT-37: {reply}"),&[&intro,&last],&["Stop"]).await;
    bar(&app,&user,&["Copy","Use again"]).await;
    assert_eq!(copy(&app,&user).await,user,"CHAT-40: Copy should preserve user input");
    bar(&app,&intro,&["Copy"]).await;
    let got=copy(&app,&intro).await;
    let lines:Vec<_>=got.lines().map(|l|l.trim().trim_matches('|').replace(' ',"")).collect();
    assert!(got.contains(&format!("**{intro}**")) && lines.windows(3).any(|w|w[0]==format!("{a}|{b}") && w[1].contains("---") && w[1].contains('|') && w[2]==format!("{x}|{y}"))
        && got.find(&intro)<got.find(&a) && got.find(&y)<got.find(&last) && !got.contains("\"type\""),
        "CHAT-40: copied {reply}, expected original markdown, markdown table then check text; got {got:?}");
    app.pointer_away().await;
    ui(&app,&["type",&draft]).await;
    bar(&app,&user,&["Copy","Use again"]).await;
    ui(&app,&["click","Use again"]).await;
    let field=changed_field(&app,&user).await;
    assert!(field.starts_with(&draft)&&field.ends_with(&user)&&agy_runs(&app).len()==1,
        "CHAT-37: Use again {user:?} after {draft:?}, expected unsent append, got {field:?}, runs {:?}",agy_runs(&app));
}

/// CHAT-37, CHAT-38, CHAT-39
#[tokio::test]
async fn waiting_messages() {
    let titles=Model::start(Answer::Fail).await;
    let app=streaming(&titles.url).await;
    let [first,second,edit,remove,third,draft]=std::array::from_fn(|_|word());
    let waiting=["Steer","Edit","Copy","Remove"];
    send(&app,&first).await;
    assert!(eventually(async || app.path("run1").exists()).await,"CHAT-38: sent {first}, expected agy run, got {:?}",agy_runs(&app));
    for msg in [&second,&edit,&remove] {send(&app,msg).await;}
    bar(&app,&remove,&waiting).await;
    assert_eq!(ui(&app,&["sensitive","Steer"]).await,"False","CHAT-39: waiting {remove} on agy, expected insensitive Steer");
    ui(&app,&["click","Remove"]).await;
    shown(&app,&format!("CHAT-38: removed {remove}"),&[&edit,&second],&[&remove]).await;
    send(&app,&third).await;
    ui(&app,&["type",&draft]).await;
    bar(&app,&edit,&waiting).await;
    ui(&app,&["click","Edit"]).await;
    let field=changed_field(&app,&edit).await;
    assert!(field.starts_with(&edit)&&field.ends_with(&draft),"CHAT-38: Edit {edit} before draft {draft}, got {field:?}");
    let sent=format!("CHAT-38: {first}, {second}, edited {edit}, removed {remove}, {third}");
    shown(&app,&sent,&[&second,&third],&[&remove]).await;
    for (i,msg) in [&first,&second,&third].into_iter().enumerate(){
        assert!(eventually(async || agy_runs(&app).len()>i).await,"{sent}: expected run for {msg}, got {:?}",agy_runs(&app));
        bar(&app,msg,&["Copy","Use again"]).await;
        let calls=agy_runs(&app);
        assert!(calls.len()==i+1 && calls[i]["input"].as_str().unwrap_or_default().contains(msg),"{sent}: expected only through {msg}, got {calls:?}");
        finish(&app,i+1,1,&json!({"say":word()})).await;
    }
    shown(&app,&sent,&["Send"],&["Stop"]).await;
    let history=app.history();
    assert_eq!(history.iter().map(|h|&h["said"]).collect::<Vec<_>>(),[&first,&second,&third],"{sent}: expected only completed messages in order, got {history:?}");
}

/// CHAT-39
#[tokio::test]
async fn steer_before_next_builtin_step() {
    use support::model::Step;
    let model=Model::start(Answer::Fail).await;
    let name=format!("{}:latest",word());
    model.install(std::slice::from_ref(&name));
    model.context(&name,Context { num_ctx:Some(100_000),..Default::default() });
    model.hold();
    let app=App::start("builtin",&[("OLLAMA_URL",&model.url),("BUILTIN_MODEL",&name)],&[]).await;
    app.click_dot().await;
    let [first,later,steer,tool,one,two]=std::array::from_fn(|_|word());
    let sent=format!("CHAT-39: builtin {first}, queued {later}, steered {steer} before echo {tool}");
    let steps=||model.requests().into_iter().map(|(_,v)|v).filter(|v|v["tools"].as_array().is_some_and(|a|!a.is_empty())).collect::<Vec<_>>();
    send(&app,&first).await;
    assert!(eventually(async || !steps().is_empty()).await,"{sent}: expected model call, saw {:?}",app.on_screen().await);
    let shell=steps()[0]["tools"].as_array().unwrap().iter().find(|t|t["function"]["parameters"]["properties"]["command"]["type"]=="string")
        .and_then(|t|t["function"]["name"].as_str()).unwrap_or_else(||panic!("{sent}: expected shell tool, got {:?}",steps())).to_owned();
    model.script(&[Step::Call(shell,json!({"command":format!("echo {tool}")})),Step::Say(json!({"say":one}).to_string()),Step::Say(json!({"say":two}).to_string())]);
    send(&app,&later).await;
    send(&app,&steer).await;
    bar(&app,&steer,&["Steer","Edit","Copy","Remove"]).await;
    steer_message(&app,&steer).await;
    model.release();
    shown(&app,&sent,&[&one,&two,"Send"],&["Stop"]).await;
    let steps=steps();
    let msgs=&steps.get(1).unwrap_or(&Value::Null)["messages"];
    let order=msgs.as_array().into_iter().flatten().filter_map(|m|{
        let text=m["content"].to_string();
        [&first,&tool,&steer,&later].into_iter().find(|s|text.contains(*s))
    }).collect::<Vec<_>>();
    assert!(steps.len()==3 && order==[&first,&tool,&steer] && steps[2]["messages"].to_string().contains(&later),
        "{sent}: expected first, tool result, steering input then separate waiting run; got {} steps, second messages {msgs}",steps.len());
    let screen=app.on_screen().await;
    let sequence=screen.iter().filter(|s|[&steer,&one,&later,&two].contains(s)).collect::<Vec<_>>();
    assert_eq!(sequence,[&steer,&one,&later,&two],"{sent}: expected one joint answer {one} under steering message then waiting exchange; saw {screen:?}");
}

async fn steer_cli(harness:&'static str,late:bool) {
    let titles=Model::start(Answer::Fail).await;
    let work=support::prepare_work(&[]);
    let bin=work.path().join("steer-codex");
    std::fs::write(&bin,format!("#!/bin/bash\ncd \"$HOME\"\nexec '{}' \"$@\"\n",support::fake("codex"))).unwrap();
    std::fs::set_permissions(&bin,std::fs::Permissions::from_mode(0o755)).unwrap();
    let app=App::start_with_files(work,harness,&[("OLLAMA_URL",&titles.url),("CODEX_BIN",bin.to_str().unwrap())]).await;
    let gate=match (harness,late) {
        ("codex",_)=>"codex_tool",
        (_,true)=>"agent/claude_replying",
        _=>"agent/claude_tool",
    };
    app.write(gate,"");
    app.click_dot().await;
    let [first,other,given]=std::array::from_fn(|_|word());
    let sent=format!("CHAT-39: {harness} {first}, waiting {other}, steer {given} during {gate}");
    send(&app,&first).await;
    assert!(eventually(async || if harness=="codex" {app.file("codex_rpc.jsonl").contains("turn/start")} else {!runs(&app).is_empty()}).await,
        "{sent}: expected first turn, saw {:?}, {}",app.on_screen().await,app.report());
    send(&app,&other).await;
    send(&app,&given).await;
    bar(&app,&given,&["Steer","Edit","Copy","Remove"]).await;
    steer_message(&app,&given).await;
    bar(&app,&other,&["Steer","Edit","Copy","Remove"]).await;
    std::fs::remove_file(app.path(gate)).unwrap();
    let expected=if late {vec![first.clone(),given.clone(),other.clone()]} else {vec![format!("{first}\n{given}"),other.clone()]};
    let replies=||app.history().into_iter().filter_map(|h|h["reply"].as_str().filter(|s|!s.is_empty()).map(str::to_owned)).collect::<Vec<_>>();
    assert!(eventually(async || {
        let got=replies();
        got.len()==expected.len() && got.iter().zip(&expected).all(|(r,s)|r.replace("[typed] ","").ends_with(s)) && !app.on_screen().await.iter().any(|s|s=="Stop")
    }).await,"{sent}: expected replies ending in {expected:?} exactly once in order; history {:?}, screen {:?}",app.history(),app.on_screen().await);
    let history=app.history();
    assert!(history.len()==3 && history.iter().zip([&first,&given,&other]).all(|(h,text)|h["said"]==*text && h["session"]==history[0]["session"])
        && (late || history[0]["reply"].as_str().is_none_or(str::is_empty)),
        "{sent}: expected each message once in the same conversation, reply under last message of each run; got {history:?}");
    if late {
        // A process can handle multiple turns; count actual user turns, not CLI launches.
        let turns:Vec<_>=std::fs::read_dir(app.path(".claude/projects")).into_iter().flatten().flatten()
            .flat_map(|p|std::fs::read_dir(p.path()).into_iter().flatten().flatten())
            .filter_map(|f|std::fs::read_to_string(f.path()).ok())
            .flat_map(|log|log.lines().filter_map(|l|serde_json::from_str::<Value>(l).ok())
                .filter(|v|v["type"]=="user").map(|v|v["message"]["content"].to_string()).collect::<Vec<_>>()).collect();
        assert_eq!(turns.iter().filter(|t|t.contains(&given)).count(),1,
            "{sent}: expected exactly one turn for late message, saw {turns:?}");
    }
}

/// CHAT-39
#[tokio::test]
async fn steer_claude(){steer_cli("claude",false).await}

/// CHAT-39
#[tokio::test]
async fn steer_codex(){steer_cli("codex",false).await}

/// CHAT-39
#[tokio::test]
async fn late_steer_runs_next_once(){steer_cli("claude",true).await}

async fn send(app:&App,text:&str) {
    app.type_in_chat(text).await;
    assert!(eventually(async || desktop(app.pid(),&["field",""]).await.status.success() && app.on_screen().await.iter().any(|s|s==text)).await,
        "CHAT-37, CHAT-38: sent {text:?}, expected message and cleared field, saw {:?}",app.on_screen().await);
}

async fn changed_field(app:&App,addition:&str)->String {
    assert!(eventually(async || {
        let out=desktop(app.pid(),&["field"]).await;
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains(addition)
    }).await,"CHAT-37, CHAT-38: expected {addition:?} added to draft, got {:?}",ui(app,&["field"]).await);
    ui(app,&["field"]).await
}

async fn steer_message(app:&App,message:&str) {
    ui(app,&["click","Steer"]).await;
    bar(app,message,&["Copy","Use again"]).await;
}
