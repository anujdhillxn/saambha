use super::*;

async fn ui(app:&App,args:&[&str])->String {
    let out=desktop(app.pid(),args).await;
    assert!(out.status.success(),"CHAT-37..40: expected {args:?} to work; got {out:?}, screen {:?}",app.on_screen().await);
    String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').into()
}

use support::Node;

// GTK reports the content origin with the outer size for padded widgets.
// Undo the inset, not the size, so even a one-pixel overlap still fails.
fn drawn(n:&Node,x:i64,y:i64)->Node {
    let mut rect=n.clone();
    rect.at[0]-=x;
    rect.at[1]-=y;
    rect
}

fn label_box(nodes:&[Node],text:&str)->Option<Node> {
    // The conversation title may repeat the first message.
    nodes.iter().rev().find(|n|n.shown() && n.name==text).cloned()
}

fn message_box(nodes:&[Node],text:&str)->Option<Node> {
    label_box(nodes,text).map(|n|drawn(&n,12,8))
}

fn buttons(nodes:&[Node])->Vec<Node> {
    nodes.iter().filter(|n| n.shown() && matches!(n.role.as_str(),"button"|"push button")
        && matches!(n.name.as_str(),"Copy"|"Use again"|"Steer"|"Edit"|"Remove"))
        .map(|n|drawn(n,4,2)).collect()
}

fn below(nodes:&[Node],first:&str,last:&str,want:&[&str])->bool {
    let got=buttons(nodes);
    if got.len()!=want.len() || !want.iter().all(|s|got.iter().any(|b| b.name==*s)) {return false;}
    // In the composite reply these are unpadded labels inside the stack,
    // not single text bubbles (whose own boxes include their padding).
    let bounds=if first==last {message_box} else {label_box};
    let (Some(start),Some(end))=(bounds(nodes,first),bounds(nodes,last)) else {return false;};
    let reply=want==["Copy"];
    got.iter().all(|b| (0..=4).contains(&(b.at[1]-end.bottom())))
        && got.iter().any(|b| {
            let offset=if reply {b.at[0]-start.at[0]} else {b.right()-end.right()};
            offset.abs()<=4
        })
}

async fn bar(app:&App,message:&str,want:&[&str]) {
    check_bar(app,message,message,want).await;
}

async fn check_bar(app:&App,first:&str,last:&str,want:&[&str]) {
    assert!(eventually(async || {
        // Re-locate the message on every poll: the bar may move after activation.
        desktop(app.pid(),&["mouseover",first]).await.status.success()
            && below(&support::nodes(app).await,first,last,want)
    }).await,"CHAT-37: hovering {first:?} through {last:?}, expected only {want:?} below its {} end, saw {:?}, last label (AT-SPI) {:?}",
        if want==["Copy"] {"left"} else {"right"},
        buttons(&support::nodes(app).await),label_box(&support::nodes(app).await,last));
}

/// CHAT-37
#[tokio::test]
async fn pointer_reaches_each_adjacent_message_and_its_buttons() {
    let titles=Model::start(Answer::Fail).await;
    let app=streaming(&titles.url).await;
    let messages:[String;4]=std::array::from_fn(|_|word());
    for text in &messages {send(&app,text).await;}
    app.pointer_away().await;
    let boxes=|nodes:&[Node]|messages.each_ref().map(|text|message_box(nodes,text).map(|n|n.at));
    let before=boxes(&support::nodes(&app).await);
    assert!(before.iter().all(Option::is_some),"CHAT-37: sent four short messages {messages:?}, expected all visible; got {before:?}");
    // In particular go straight up from one waiting message to the one above.
    for i in [3,2,1,0,1,2,3] {
        let text=&messages[i];
        let want:&[&str]=if i==0 {&["Copy","Use again"]} else {&["Steer","Edit","Copy","Remove"]};
        ui(&app,&["mouseover",text]).await;
        assert!(eventually(async || {
            let nodes=support::nodes(&app).await;
            below(&nodes,text,text,want) && buttons(&nodes).iter().all(|button|
                messages.iter().all(|m|message_box(&nodes,m).is_some_and(|row|!button.level_with(&row))))
        }).await,
            "CHAT-37: moved directly to {text} in {messages:?} at {before:?}; expected only {want:?} below its right end without covering any row, got {:?}",buttons(&support::nodes(&app).await));
        assert_eq!(boxes(&support::nodes(&app).await),before,"CHAT-37: hovering {text} moved messages {messages:?}");
    }
    ui(&app,&["walk-to-button","Copy"]).await;
    let nodes=support::nodes(&app).await;
    assert!(below(&nodes,&messages[3],&messages[3],&["Steer","Edit","Copy","Remove"]),
        "CHAT-37: moved from {} to Copy, expected its bar to remain, got {:?}",messages[3],buttons(&nodes));
    app.pointer_away().await;
    assert!(eventually(async || {
        let nodes=support::nodes(&app).await;
        buttons(&nodes).is_empty() && boxes(&nodes)==before
    }).await,"CHAT-37: moved away from {messages:?}; expected no bar and unchanged boxes {before:?}, got {:?} and {:?}",
        buttons(&support::nodes(&app).await),boxes(&support::nodes(&app).await));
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
    check_bar(&app,&intro,&last,&["Copy"]).await;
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

/// CHAT-37
#[tokio::test]
async fn reply_buttons_scroll_out_with_the_end_of_a_long_reply() {
    let (session,_,mut history)=conversation(60);
    let marker=word();
    let reply=format!("{marker} {}",(0..320).map(|_|word()).collect::<Vec<_>>().join(" "));
    history[0]["reply"]=json!(reply);
    let app=App::start("claude",&[("OPEN_CONVERSATION",&session)],&history).await;
    let case=format!("CHAT-37: opened {session} with a long reply beginning {marker}");
    assert!(eventually(async || desktop(app.pid(),&["hover-pane",&reply]).await.status.success()).await,
        "{case}; expected to hover the conversation, got {:?}",app.on_screen().await);

    // Keep the pointer fixed inside this same reply throughout. At the top its
    // last line is below the viewport, so Copy must not float over the text.
    for fraction in ["1","0","1"] {
        let scroll=ui(&app,&["scroll",&marker,fraction]).await;
        assert!(eventually(async || {
            let nodes=support::nodes(&app).await;
            let Some(m)=message_box(&nodes,&reply) else {return false;};
            let Some(pane)=nodes.iter().find(|p|p.role=="scroll pane" && p.at[2]>0
                && (m.at[0]..m.right()).contains(&(p.at[0]+p.at[2]/2))
                && (m.at[1]..m.bottom()).contains(&(p.at[1]+p.at[3]/2))) else {return false;};
            if fraction=="0" {
                m.bottom()>pane.bottom() && buttons(&nodes).iter().all(|b|b.at[1]>=m.bottom())
            } else {
                below(&nodes,&reply,&reply,&["Copy"]) && buttons(&nodes).iter().all(|b|pane.holds(b))
            }
        }).await,"{case}; scrolled to {fraction} ({scroll}), expected Copy below the reply, out of view at the top and visible at the bottom; reply {:?}, panes and buttons {:?}",
            message_box(&support::nodes(&app).await,&reply).map(|n|n.at),
            support::nodes(&app).await.iter().filter(|n|n.role=="scroll pane" || n.name=="Copy").collect::<Vec<_>>());
    }
}
