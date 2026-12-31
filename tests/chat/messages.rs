use super::*;

async fn ui(app:&App,args:&[&str])->String {
    let out=desktop(app.pid(),args).await;
    assert!(out.status.success(),"CHAT-37..40: expected {args:?} to work; got {out:?}, screen {:?}",app.on_screen().await);
    String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').into()
}

use support::Node;

fn message_box<'a>(nodes:&'a [Node],text:&str)->Option<&'a Node> {
    // The conversation title may repeat the first message.
    nodes.iter().rev().find(|n|n.shown() && n.name==text)
}

fn buttons(nodes:&[Node])->Vec<&Node> {
    nodes.iter().filter(|n| n.shown() && matches!(n.role.as_str(),"button"|"push button")
        && matches!(n.name.as_str(),"Copy"|"Branch from here"|"Use again"|"Steer"|"Edit"|"Remove")).collect()
}

async fn painted(app:&App,hints:Value)->Vec<[i64;4]> {
    let out=desktop(app.pid(),&["painted",&hints.to_string()]).await;
    serde_json::from_slice(&out.stdout).unwrap_or_default()
}

async fn below(app:&App,nodes:&[Node],first:&str,last:&str,want:&[&str],others:&[&str])->bool {
    let got=buttons(nodes);
    if got.len()!=want.len() || !want.iter().all(|s|got.iter().any(|b| b.name==*s)) {return false;}
    let (Some(start),Some(end))=(message_box(nodes,first),message_box(nodes,last)) else {return false;};
    let mut bar=got.iter().min_by_key(|n|n.at[0]).unwrap().at;
    bar[2]=got.iter().map(|n|n.right()).max().unwrap()-bar[0];
    let mut hints=vec![json!(["bar",bar]),json!(["bubble",start.at])];
    if first!=last {
        hints[1]=json!(["label",start.at]);
        hints.push(json!(["label",end.at]));
    }
    for text in others.iter().filter(|&&text| text!=first) {
        let Some(row)=message_box(nodes,text) else {return false;};
        hints.push(json!(["bubble",row.at]));
    }
    let boxes=painted(app,json!(hints)).await;
    if boxes.len()!=hints.len() {return false;}
    let [x,y,w,h]=boxes[0];
    let end=boxes[if first==last {1} else {2}];
    let gap=y-end[1]-end[3];
    let alignment=if want==["Copy","Branch from here"] {x-boxes[1][0]} else {x+w-end[0]-end[2]};
    // In these fixtures the whole bar should fit in the chat viewport.
    let visible=nodes.iter().any(|p|p.role=="scroll pane" && p.at[0]<=x && p.at[1]<=y
        && p.right()>=x+w && p.bottom()>=y+h);
    let ok=visible && (0..=h/2).contains(&gap) && alignment.abs()<=h/2
        && boxes[1..].iter().all(|r|y>=r[1]+r[3] || y+h<=r[1]);
    if !ok {eprintln!("CHAT-37: expected {want:?} directly below {first:?}; painted bar then message bounds {boxes:?}");}
    ok
}

async fn bar(app:&App,message:&str,want:&[&str]) {
    check_bar(app,message,message,want).await;
}

async fn check_bar(app:&App,first:&str,last:&str,want:&[&str]) {
    assert!(eventually(async || {
        // Re-locate the message on every poll: the bar may move after activation.
        desktop(app.pid(),&["mouseover",first]).await.status.success()
            && below(app,&support::nodes(app).await,first,last,want,&[]).await
    }).await,"CHAT-37: hovering {first:?} through {last:?}, expected only {want:?} below its {} end, saw {:?}, last label (AT-SPI) {:?}",
        if want==["Copy","Branch from here"] {"left"} else {"right"},
        buttons(&support::nodes(app).await),message_box(&support::nodes(app).await,last));
}

async fn adjacent(app:&App,messages:[&str;4]) {
    app.pointer_away().await;
    let boxes=|nodes:&[Node]|messages.each_ref().map(|text|message_box(nodes,text).map(|n|n.at));
    let before=boxes(&support::nodes(app).await);
    assert!(before.iter().all(Option::is_some),"CHAT-37: sent four short messages {messages:?}, expected all visible; got {before:?}");
    // In particular go straight up from one waiting message to the one above.
    for i in [3,2,1,0,1,2,3] {
        let text=messages[i];
        let want:&[&str]=if i==0 {&["Copy","Use again","Branch from here"]} else {&["Steer","Edit","Copy","Remove"]};
        ui(app,&["mouseover",text]).await;
        assert!(eventually(async || {
            let nodes=support::nodes(app).await;
            below(app,&nodes,text,text,want,&messages).await
        }).await,
            "CHAT-37: moved directly to {text} in {messages:?} at {before:?}; expected only {want:?} below its right end without covering any row, got {:?}",buttons(&support::nodes(app).await));
        assert_eq!(boxes(&support::nodes(app).await),before,"CHAT-37: hovering {text} moved messages {messages:?}");
    }
    ui(app,&["walk-to-button","Copy"]).await;
    let nodes=support::nodes(app).await;
    assert!(below(app,&nodes,messages[3],messages[3],&["Steer","Edit","Copy","Remove"],&messages).await,
        "CHAT-37: moved from {} to Copy, expected its bar to remain, got {:?}",messages[3],buttons(&nodes));
    app.pointer_away().await;
    assert!(eventually(async || {
        let nodes=support::nodes(app).await;
        buttons(&nodes).is_empty() && boxes(&nodes)==before
    }).await,"CHAT-37: moved away from {messages:?}; expected no bar and unchanged boxes {before:?}, got {:?} and {:?}",
        buttons(&support::nodes(app).await),boxes(&support::nodes(app).await));
}

async fn copy(app:&App,message:&str)->String {
    ui(app,&["click","Copy"]).await;
    assert!(eventually(async || clipboard(app,message).contains(message)).await,
        "CHAT-40: expected clipboard to contain {message:?}, got {:?}",clipboard(app,message));
    clipboard(app,message)
}

pub(super) fn clipboard(app:&App,message:&str)->String {
    let mut cmd=std::process::Command::new("/usr/bin/python3");
    app.apply_display_env(&mut cmd);
    let out=cmd.args(["-c","import gi; gi.require_version('Gtk','3.0'); from gi.repository import Gtk,Gdk; print(Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD).wait_for_text(),end='')"]).output().unwrap();
    assert!(out.status.success(),"CHAT-40, CHAT-44: reading clipboard after copying {message:?}: {out:?}");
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
    bar(&app,&user,&["Copy","Use again","Branch from here"]).await;
    assert_eq!(copy(&app,&user).await,user,"CHAT-40: Copy should preserve user input");
    check_bar(&app,&intro,&last,&["Copy","Branch from here"]).await;
    let got=copy(&app,&intro).await;
    let lines:Vec<_>=got.lines().map(|l|l.trim().trim_matches('|').replace(' ',"")).collect();
    assert!(got.contains(&format!("**{intro}**")) && lines.windows(3).any(|w|w[0]==format!("{a}|{b}") && w[1].contains("---") && w[1].contains('|') && w[2]==format!("{x}|{y}"))
        && got.find(&intro)<got.find(&a) && got.find(&y)<got.find(&last) && !got.contains("\"type\""),
        "CHAT-40: copied {reply}, expected original markdown, markdown table then check text; got {got:?}");
    app.pointer_away().await;
    ui(&app,&["type",&draft]).await;
    bar(&app,&user,&["Copy","Use again","Branch from here"]).await;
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
    adjacent(&app,[&first,&second,&edit,&remove]).await;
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
        bar(&app,msg,&["Copy","Use again","Branch from here"]).await;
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

async fn with_codex(harness:&'static str,titles:&Model)->App {
    let work=support::prepare_work(&[]);
    let bin=work.path().join("steer-codex");
    std::fs::write(&bin,format!("#!/bin/bash\ncd \"$HOME\"\nexec '{}' \"$@\"\n",support::fake("codex"))).unwrap();
    std::fs::set_permissions(&bin,std::fs::Permissions::from_mode(0o755)).unwrap();
    App::start_with_files(work,harness,&[("OLLAMA_URL",&titles.url),("CODEX_BIN",bin.to_str().unwrap())]).await
}

async fn steer_cli(harness:&'static str,late:bool) {
    let titles=Model::start(Answer::Fail).await;
    let app=with_codex(harness,&titles).await;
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
    bar(app,message,&["Copy","Use again","Branch from here"]).await;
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
    // GTK's padding offsets cancel when comparing the two displacements.
    let initial=std::cell::OnceCell::new();
    for fraction in ["1","0","1"] {
        let scroll=ui(&app,&["scroll",&marker,fraction]).await;
        assert!(eventually(async || {
            let nodes=support::nodes(&app).await;
            let Some(m)=message_box(&nodes,&reply) else {return false;};
            let Some(pane)=nodes.iter().find(|p|p.role=="scroll pane" && p.at[2]>0
                && (m.at[0]..m.right()).contains(&(p.at[0]+p.at[2]/2))
                && (m.at[1]..m.bottom()).contains(&(p.at[1]+p.at[3]/2))) else {return false;};
            let got=buttons(&nodes);
            let [copy,_]=got.as_slice() else {return false;};
            if copy.name!="Copy" {return false;}
            if fraction=="0" {
                if m.bottom()<=pane.bottom() || copy.at[1]<pane.bottom() {return false;}
            } else if !below(&app,&nodes,&reply,&reply,&["Copy","Branch from here"],&[]).await {
                return false;
            }
            let &(reply_y,copy_y)=initial.get_or_init(||(m.at[1],copy.at[1]));
            copy.at[1]-copy_y==m.at[1]-reply_y
        }).await,"{case}; scrolled to {fraction} ({scroll}), expected Copy to move as far as the reply, out of view at the top and visible at the bottom; initial (reply, Copy) y {:?}, reply {:?}, panes and buttons {:?}",initial.get(),
            message_box(&support::nodes(&app).await,&reply).map(|n|n.at),
            support::nodes(&app).await.iter().filter(|n|n.role=="scroll pane" || n.name=="Copy").collect::<Vec<_>>());
    }
}

async fn branch_at(app:&App,text:&str,user:bool) {
    let actions:&[&str]=if user {&["Copy","Use again","Branch from here"]} else {&["Copy","Branch from here"]};
    bar(app,text,actions).await;
    ui(app,&["click","Branch from here"]).await;
    let draft=if user {text} else {""};
    assert!(eventually(async || desktop(app.pid(),&["field",draft]).await.status.success()).await,
        "CHAT-41: branched at {text:?}; expected draft {draft:?}, got {:?}",ui(app,&["field"]).await);
}

/// CHAT-37, CHAT-41, CHAT-42
#[tokio::test]
async fn branch_from_reply_hands_off_only_the_prefix() {
    let titles=Model::start(Answer::Fail).await;
    let app=streaming(&titles.url).await;
    let [first,answer,later,last,next,reply]=std::array::from_fn(|_|word());
    let case=format!("CHAT-41, CHAT-42: agy {first}/{answer}, {later}/{last}; branch at {answer}");
    for (n,q,a) in [(1,&first,&answer),(2,&later,&last)] {
        send(&app,q).await;
        finish(&app,n,1,&json!({"say":a})).await;
        shown(&app,&case,&[a],&["Stop"]).await;
    }
    branch_at(&app,&answer,false).await;
    shown(&app,&case,&[&first,&answer],&[&later,&last]).await;
    assert_eq!(agy_runs(&app).len(),2,"{case}: expected no new run");
    send(&app,&next).await;
    finish(&app,3,1,&json!({"say":reply})).await;
    shown(&app,&case,&[&reply],&[&last]).await;
    let calls=agy_runs(&app);
    let input=calls.last().and_then(|c|c["input"].as_str()).unwrap_or_default();
    assert!(calls.len()==3 && [&first,&answer,&next].iter().all(|s|input.contains(s.as_str()))
        && !input.contains(&later) && !input.contains(&last),
        "{case}: sent {next}, expected only the prefix and new message, got {calls:?}");
    branch_at(&app,&first,true).await;
    shown(&app,&case,&["New conversation"],&[&answer,&reply]).await;
    assert_eq!(agy_runs(&app).len(),3,"{case}: branching again at {first} must send nothing");
}

/// CHAT-37, CHAT-41, CHAT-42
#[tokio::test]
async fn branch_before_user_message_keeps_the_tool_result() {
    let bin=support::fake_claude();
    let settings=[("CLAUDE_BIN",bin.as_str())];
    let app=App::start("claude",&settings,&[]).await;
    app.click_dot().await;
    let [first,answer,later,last,next]=std::array::from_fn(|_|word());
    let case=format!("CHAT-41, CHAT-42: Claude {first}/{answer}, {later}/{last}; branch before {later}");
    for (q,a) in [(&first,&answer),(&later,&last)] {
        app.write("agent/claude_reply",&json!({"say":a}).to_string());
        send(&app,q).await;
        shown(&app,&case,&[a],&["Stop"]).await;
    }
    let app=app.restart(&settings).await;
    app.click_dot().await;
    shown(&app,&case,&[&last],&[]).await;
    branch_at(&app,&later,true).await;
    shown(&app,&case,&[&first,&answer],&[&last]).await;
    assert_eq!(runs(&app).len(),2,"{case}: expected no new run");
    app.type_in_chat(&next).await;
    assert!(eventually(async || runs(&app).len()==3).await,
        "{case}: sent {next}, expected third run, got {:?}",runs(&app));
    let calls=runs(&app);
    let tool=calls[1]["history"].as_str().unwrap_or_default().lines()
        .filter_map(|s|serde_json::from_str::<Value>(s).ok())
        .find_map(|v|v.pointer("/message/content/0/content")?.as_str().map(String::from));
    let copy=calls[2]["history"].as_str().unwrap_or_default();
    assert!(calls[2]["session"]!=calls[1]["session"] && copy.contains(&first) && copy.contains(&answer)
        && tool.is_some_and(|t|copy.contains(&t)) && !copy.contains(&later) && !copy.contains(&last),
        "{case}: expected independent session through first tool result and reply only, got {calls:?}");
}

/// CHAT-41, CHAT-42
#[tokio::test]
async fn codex_branch_of_a_branch_keeps_only_the_selected_turns() {
    let titles=Model::start(Answer::Fail).await;
    let app=with_codex("codex",&titles).await;
    app.click_dot().await;
    let [first,answer,later,last,next,reply,end,done]=std::array::from_fn(|_|word());
    let case=format!("CHAT-42: codex {first}/{answer}, {later}/{last}; branch at {answer}, send {next}/{reply}, branch again at {answer}");
    for (q,a) in [(&first,&answer),(&later,&last),(&next,&reply),(&end,&done)] {
        if q==&next || q==&end {
            branch_at(&app,&answer,false).await;
            shown(&app,&case,&[&first,&answer],&[&last,&reply]).await;
        }
        app.write("codex_reply",&json!({"say":a}).to_string());
        send(&app,q).await;
        shown(&app,&case,&[a],&["Stop"]).await;
    }
    let log=app.file("codex_knows.jsonl");
    let calls=log.lines().filter_map(|l|serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>();
    assert!(calls.len()==4 && calls[1]["knows"].to_string().contains(&answer)
        && calls[1]["knows"].to_string().contains(&first)
        && (2..4).all(|i|calls[i]["knows"]==calls[1]["knows"] && calls[..i].iter().all(|c|c["thread"]!=calls[i]["thread"])),
        "{case}: expected both new threads to know exactly what the second turn knew, got {log}");
}

/// CHAT-41, CHAT-42
#[tokio::test]
async fn builtin_branch_keeps_tool_context() {
    use support::model::Step;
    let model=Model::start(Answer::Text(word())).await;
    let name=format!("{}:latest",word());
    model.install(std::slice::from_ref(&name));
    model.context(&name,Context {num_ctx:Some(100_000),..Default::default()});
    let [first,answer,later,last,next,reply,tool]=std::array::from_fn(|_|word());
    let case=format!("CHAT-42: builtin {first}/{answer} with tool {tool}, {later}/{last}, branch at {answer}, send {next}");
    model.hold();
    let app=App::start("builtin",&[("OLLAMA_URL",&model.url),("BUILTIN_MODEL",&name)],&[]).await;
    app.click_dot().await;
    let say=|a:&str|Step::Say(json!({"say":a}).to_string());
    send(&app,&first).await;
    let shell=||model.requests().into_iter().find_map(|(_,r)|r["tools"].as_array()?.iter()
        .find(|t|t["function"]["parameters"]["properties"]["command"]["type"]=="string")
        .and_then(|t|t["function"]["name"].as_str()).map(String::from));
    assert!(eventually(async || shell().is_some()).await,"{case}: expected tool taking a command, got {:?}",model.requests());
    model.script(&[Step::Call(shell().unwrap(),json!({"command":format!("echo {tool}")})),say(&answer),say(&last),say(&reply)]);
    model.release();
    shown(&app,&case,&[&answer],&["Stop"]).await;
    for (q,a) in [(&later,&last),(&next,&reply)] {
        if q==&next {
            branch_at(&app,&answer,false).await;
            shown(&app,&case,&[&answer,"Send"],&[&last]).await;
        }
        send(&app,q).await;
        shown(&app,&case,&[a],&["Stop"]).await;
    }
    let msgs=model.requests().into_iter().rev().find(|(_,r)|r["tools"].as_array().is_some_and(|a|!a.is_empty()))
        .map(|(_,r)|r["messages"].clone()).unwrap_or_default();
    let text=msgs.to_string();
    assert!([&first,&answer,&next].iter().all(|s|text.contains(s.as_str())) && !text.contains(&later) && !text.contains(&last)
        && msgs.as_array().into_iter().flatten().any(|m|m["role"]=="tool" && m["content"].to_string().contains(&tool)),
        "{case}: expected first exchange including tool result, then new prompt only; got {msgs}");
}

/// CHAT-41, CHAT-42
#[tokio::test]
async fn branch_after_switch_hands_prefix_to_current_harness() {
    let app=App::start("claude",&[("CLAUDE_MODEL","claude-haiku-5-5")],&[]).await;
    app.click_dot().await;
    let [first,answer,later,last,next]=std::array::from_fn(|_|word());
    let case=format!("CHAT-42: Claude {first}/{answer}, {later}/{last}; switched to agy, branched at {answer}, sent {next}");
    for (q,a) in [(&first,&answer),(&later,&last)] {
        app.write("agent/claude_reply",&json!({"say":a}).to_string());
        send(&app,q).await;
        shown(&app,&case,&[a],&["Stop"]).await;
    }
    app.click("claude · claude-haiku-5-5 ▾").await;
    app.click("agy").await;
    app.click("gemini-4-neon").await;
    shown(&app,&case,&["agy · gemini-4-neon"],&[]).await;
    branch_at(&app,&answer,false).await;
    shown(&app,&case,&["agy · gemini-4-neon",&answer],&[&last]).await;
    send(&app,&next).await;
    assert!(eventually(async || !agy_runs(&app).is_empty()).await,"{case}: expected agy run, saw {:?}",app.on_screen().await);
    let calls=agy_runs(&app);
    let input=calls[0]["input"].as_str().unwrap_or_default();
    assert!(calls.len()==1 && [&first,&answer,&next].iter().all(|s|input.contains(s.as_str()))
        && !input.contains(&later) && !input.contains(&last) && calls[0]["args"].to_string().contains("gemini-4-neon"),
        "{case}: expected selected model and only prefix and new prompt; got {calls:?}");
}
