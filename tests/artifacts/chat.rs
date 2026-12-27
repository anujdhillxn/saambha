use super::*;

async fn show(app:&App,d:&Value) {
    act(app,&["pick",title(d)]).await;
    screen(app,"ART-15: selected artifact",&[body(d),"Chat"],&[]).await;
}

pub(super) async fn send(app:&App,d:&Value)->String {
    let message=word();
    let component=word();
    app.write("agent/claude_reply",&json!({"say":word(),"reply":{"type":"text","text":component}}).to_string());
    act(app,&["send",&message]).await;
    screen(app,&format!("ART-15: sent {message} beside {}",title(d)),&[body(d),&message,&component,"Send"],&["Stop"]).await;
    message
}

/// ART-6, ART-14, ART-15
#[tokio::test]
async fn switch_owned_chats_and_submit_to_older_selection() {
    let app=open().await;
    let session=app.history()[0]["session"].as_str().unwrap().to_owned();
    let (slug,a,b)=(word(),document(),document());
    put(&app,&slug,&a,200).await;
    put(&app,&word(),&b,200).await;
    show(&app,&a).await;
    let first=send(&app,&a).await;
    act(&app,&["click","New chat"]).await;
    screen(&app,"ART-15: fresh owned chat",&[body(&a),"Send"],&[&first]).await;
    let draft=word();
    act(&app,&["type",&draft]).await;
    act(&app,&["click","New chat"]).await;
    act(&app,&["field","",&draft]).await;
    act(&app,&["click","Send"]).await;
    screen(&app,"ART-15: second owned chat",&[&draft,"Send"],&[&first,"Stop"]).await;
    let h=app.history();
    let id=|msg:&str|h.iter().find(|e|e["said"]==msg).map(|e|&e["session"]);
    assert!(id(&first).is_some() && id(&draft).is_some() && id(&first)!=id(&draft),
        "ART-15: expected distinct sessions for {first} and {draft}, got {h:?}");
    choose(&app,&draft,&first).await;
    screen(&app,"ART-15: switched back",&[&first],&[&draft]).await;
    let unsent=word();
    act(&app,&["type",&unsent]).await;
    show(&app,&b).await;
    screen(&app,"ART-15: second artifact",&["Send"],&[&first]).await;
    act(&app,&["field","",""]).await;
    let second=send(&app,&b).await;
    show(&app,&a).await;
    act(&app,&["field","",&unsent]).await;
    screen(&app,"ART-14: back to first",&[&first],&[&second,&draft]).await;
    act(&app,&["click","Chat"]).await;
    show(&app,&b).await;
    screen(&app,"ART-15: hid chat on first",&[body(&b)],&["Send",&second]).await;
    act(&app,&["click","Conversations"]).await;
    screen(&app,"ART-14: conversations list",&["New conversation"],&[&first,&second,&draft]).await;
    let app=app.restart(&[("OPEN_CONVERSATION",&session)]).await;
    screen(&app,"ART-14: restarted outside artifact",&["New conversation"],&[&first,&draft,&second]).await;
    act(&app,&["click","Artifacts"]).await;
    for (d,yes,no) in [(&b,&second,&first),(&a,&first,&second)] {
        show(&app,d).await;
        if d==&b {
            screen(&app,"ART-15: restarted hidden",&[body(d)],&["Send",yes]).await;
            act(&app,&["click","Chat"]).await;
        }
        screen(&app,"ART-14: reopened after restart",&[yes,"Send"],&[no,&draft]).await;
    }
    let answer=word();
    let saved=put(&app,&slug,&json!({"title":title(&a),"body":{"type":"choices","options":[word(),answer]}}),200).await;
    act(&app,&["click",&answer]).await;
    act(&app,&["click","Submit"]).await;
    assert!(eventually(async || app.history().iter().any(|e|Some(&e["session"])==id(&first)
        && e["said"].as_str().is_some_and(|s|s.contains(&answer)))).await,
        "ART-6: expected {answer} in selected {first}, not {draft}; got {:?}",app.history());
    screen(&app,"ART-6: submitted beside artifact",&["Chat",&first,"Send"],&[&draft,"Stop"]).await;
    assert_eq!(get(&app,&format!("/{slug}"),200).await,saved,"ART-6: submitting {answer} must not change {slug}");
    choose(&app,&first,&draft).await;
    screen(&app,"ART-15: second persisted",&[&draft],&[&first]).await;
    let result=app.device(HERE).delete(&format!("/artifacts/{slug}")).await;
    assert!(result.0==200 && eventually(async || {
        let remaining=app.history();
        remaining.len()==2 && remaining.iter().any(|e|e["session"]==session)
            && remaining.iter().any(|e|e["said"]==second)
    }).await,
        "ART-14: DELETE {slug} expected {session} and other artifact message {second} left, got {result:?} {:?}",app.history());
}

fn version_number(word:&str)->Option<u64> {
    word.strip_prefix(['v','V']).unwrap_or(word).parse().ok()
}

pub(super) async fn check_context(app:&App,slug:&str,d:&Value,version:u64) {
    let msg=send(app,d).await;
    let calls=app.file("agent/claude_calls.jsonl");
    let request=calls.lines().rev().filter_map(|line|serde_json::from_str::<Value>(line).ok())
        .find(|call|call["input"].as_str().is_some_and(|s|s.contains(&msg))).unwrap_or_default();
    let input=request["input"].as_str().unwrap_or_default();
    // Ignore punctuation and layout. Prefer a labelled version over unrelated numbers;
    // a bare number is unambiguous when it is the only one in this random-word prompt.
    let words:Vec<_>=input.split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).collect();
    let labelled=words.windows(2).find(|pair|pair[0].eq_ignore_ascii_case("version"))
        .map(|pair|pair[1]);
    let numbers:Vec<_>=words.iter().filter_map(|w|version_number(w)).collect();
    let viewed=match labelled {
        Some(value)=>version_number(value),
        None=>match numbers.as_slice() { [only]=>Some(*only), _=>None },
    };
    assert!(words.contains(&slug) && words.contains(&title(d)) && viewed==Some(version),
        "ART-16: sent {msg}; expected {slug} {} v{version} in agent request; got {request}",title(d));
}

/// ART-15, CHAT-3, CHAT-4
#[tokio::test]
async fn compact_beside_board() {
    let app=App::start("agy",&[],&[]).await;
    app.click_dot().await;
    let d=document();
    put(&app,&word(),&d,200).await;
    act(&app,&["click","Artifacts"]).await;
    show(&app,&d).await;
    let message=word();
    act(&app,&["send",&message]).await;
    screen(&app,"ART-15: message completed",&[body(&d),&message,"Send"],&["Stop"]).await;
    act(&app,&["click","Context"]).await;
    assert!(eventually(async || {
        let calls=app.file("agy/agy_calls.jsonl");
        let mut requests=calls.lines().filter_map(|line|serde_json::from_str::<Value>(line).ok());
        let Some(turn)=requests.find(|r|r["input"].as_str().is_some_and(|s|s.contains(&message))) else {return false};
        requests.any(|r|r["conversation"]==turn["conversation"] &&
            serde_json::from_str::<Value>(r["input"].as_str().unwrap_or_default())
                .is_ok_and(|input|input["message"]["content"]=="/compact"))
    }).await,"ART-15 CHAT-3 CHAT-4: clicked context after {message}; expected /compact in that conversation, got {}",app.file("agy/agy_calls.jsonl"));
    screen(&app,"ART-15: compacted beside board",&[body(&d),"Send"],&["Stop","Compacting"]).await;
}

async fn choose(app:&App,menu:&str,target:&str) {
    act(app,&["clicknode",menu]).await;
    screen(app,&format!("ART-15 ART-17: opened {menu}"), &[target],&[]).await;
    assert!(eventually(async || desktop(app.pid(),&["press",target]).await.status.success()
        || desktop(app.pid(),&["clicknode",target]).await.status.success()).await,
        "ART-15 ART-17: expected selectable {target} under {menu}, saw {:?}",app.on_screen().await);
}

/// ART-14, ART-15, ART-16, ART-17, CHAT-9
#[tokio::test]
async fn shared_link_context_unlink_and_deletion() {
    let app=open().await;
    let seed=&app.history()[0];
    let name=seed["said"].as_str().unwrap();
    let reply=seed["reply"].as_str().unwrap();
    let (a,b,x,y)=(document(),document(),word(),word());
    for (d,slug) in [(&a,&x),(&b,&y)] {
        put(&app,slug,d,200).await;
        show(&app,d).await;
        choose(&app,"Link",name).await;
        screen(&app,"ART-17: linked and selected",&[body(d),reply],&[]).await;
        check_context(&app,slug,d,1).await;
    }
    let app=app.restart(&[("OPEN_CONVERSATION",seed["session"].as_str().unwrap())]).await;
    act(&app,&["click","Artifacts"]).await;
    for d in [&b,&a] {
        show(&app,d).await;
        screen(&app,"ART-17: shared link after restart",&[reply],&[]).await;
    }
    choose(&app,"Link","Unlink").await;
    screen(&app,"ART-17: detached from first",&[body(&a),"Send"],&[reply,name]).await;
    show(&app,&b).await;
    screen(&app,"ART-17: still attached to second",&[reply],&[]).await;
    act(&app,&["click","Conversations"]).await;
    act(&app,&["pick",name]).await;
    let msg=word();
    act(&app,&["send",&msg]).await;
    screen(&app,"ART-16: ordinary turn while still linked",&[&msg,"Send"],&["Stop"]).await;
    let calls=app.file("agent/claude_calls.jsonl");
    let request=calls.lines().rev().filter_map(|s|serde_json::from_str::<Value>(s).ok())
        .find(|r|r["input"].as_str().is_some_and(|s|s.contains(&msg))).unwrap_or_default();
    assert!(request["input"].as_str().is_some_and(|s|[&x,&y,title(&a),title(&b)].iter().all(|w|!s.contains(w))),
        "ART-16: sent {msg} from Conversations; expected no context for {x} or {y}, got {request}");
    let result=app.device(HERE).delete(&format!("/artifacts/{y}")).await;
    assert!(result.0==200 && app.history().iter().any(|e|e["said"]==msg && e["session"]==seed["session"]),
        "ART-17: DELETE {y} should retain {name} with {msg}, got {result:?} {:?}",app.history());

    act(&app,&["click","Artifacts"]).await;
    show(&app,&a).await;
    let owned=send(&app,&a).await;
    choose(&app,"Link",name).await;
    screen(&app,"ART-17: linked",&[&msg],&[&owned]).await;
    act(&app,&["click","New chat"]).await;
    screen(&app,"ART-15: fresh after link",&["Send"],&[reply,&owned]).await;
    let second=send(&app,&a).await;
    act(&app,&["rowclick",title(&a),"0","artifact"]).await;
    act(&app,&["press","Delete"]).await;
    act(&app,&["click","Undo"]).await;
    show(&app,&a).await;
    screen(&app,"ART-14: Undo restored second chat",&[&second],&[]).await;
    choose(&app,&second,&owned).await;
    for undo in [true,false] {
        choose(&app,&owned,name).await;
        screen(&app,"ART-17: restored link",&[&msg],&[&owned]).await;
        choose(&app,name,&owned).await;
        act(&app,&["click","Conversations"]).await;
        act(&app,&["rowclick",name,"0"]).await;
        act(&app,&["press","Delete"]).await;
        screen(&app,"ART-17 CHAT-9: deleted linked row",&["Undo"],&[name]).await;
        if undo {
            act(&app,&["click","Undo"]).await;
            act(&app,&["click","Artifacts"]).await;
            show(&app,&a).await;
        }
    }
    let app=app.restart(&[("OPEN_CONVERSATION",&word())]).await;
    act(&app,&["click","Artifacts"]).await;
    show(&app,&a).await;
    act(&app,&["clicknode",&owned]).await;
    screen(&app,"ART-17: exited during Delete; switcher should retain only owned chats",
        &[&second],&[name]).await;
}

async fn toggle_filter(app:&App,name:&str) {
    use search::action;
    if !app.on_screen().await.iter().any(|s|s=="Linked"){
        action(app,&["click","Show"]).await;
    }
    action(app,&["filter-option",name]).await;
    if app.on_screen().await.iter().any(|s|s=="Linked"){
        action(app,&["clickaway"]).await;
    }
}

async fn open_filtered(app:&App,title:&str,reply:&str,owned:bool) {
    if owned {
        let row=app.hover(title,"0").await;
        assert!(row.as_ref().is_some_and(|r|!r.iter().any(|s|s=="Conversation menu")),
            "CHAT-35: hovered {title}, expected row without Conversation menu; got {row:?}");
    }
    search::action(app,&["pick",title]).await;
    screen(app,&format!("CHAT-35: opened {title}"),&[reply,"Send"],&[]).await;
}

/// CHAT-35
#[tokio::test]
async fn conversation_filter_union_search_and_open() {
    use search::{action,rows};
    let (session,regular,name,response)=(word(),word(),word(),word());
    let linked=name.as_str();
    let reply=response.as_str();
    let app=App::start("claude",&[("OPEN_CONVERSATION",&session)],&[
        json!({"time":1700000000,"session":session,"said":linked,"reply":reply}),
        json!({"time":1700000001,"session":word(),"said":regular,"reply":word()})
    ]).await;
    action(&app,&["click","Artifacts"]).await;
    let d=document();
    put(&app,&word(),&d,200).await;
    show(&app,&d).await;
    let (owned,answer)=(word(),word());
    app.write("agent/claude_reply",&json!({"say":word(),"reply":{"type":"text","text":answer}}).to_string());
    action(&app,&["send",&owned]).await;
    screen(&app,"CHAT-35: owned chat",&[&answer,"Send"],&["Stop"]).await;
    choose(&app,"Link",linked).await;
    screen(&app,"CHAT-35: linked seed",&[reply],&[]).await;
    let name=word();
    let task=format!("{}{}",name[..1].to_uppercase(),&name[1..]);
    let task_reply=word();
    app.write("agent/claude_reply",&json!({"say":word(),"reply":{"type":"text","text":task_reply}}).to_string());
    let request=json!({"text":word(),"task":name,"speak":"none"});
    let result=app.device(HERE).post("/command",Some(request.clone())).await;
    assert_eq!(result.0,200,"CHAT-35: POST /command {request} expected task run; got {result:?}");
    let app=app.restart(&[("OPEN_CONVERSATION",&session)]).await;
    let all=[linked,&owned,&task,&regular];
    rows(&app,"default",&[linked,&regular],&[&owned,&task]).await;
    action(&app,&["click","Show"]).await;
    let defaults=["filter-option","checked","Conversations"];
    assert!(eventually(async ||desktop(app.pid(),&defaults).await.status.success()).await,
        "CHAT-35: opened Show; expected Conversations checked and Tasks, Artifacts, Linked unchecked; got {:?}",
        desktop(app.pid(),&defaults).await);
    toggle_filter(&app,"Tasks").await;
    rows(&app,"Conversations + Tasks",&[linked,&regular,&task],&[&owned]).await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"Conversations + Tasks + Artifacts",&all,&[]).await;
    toggle_filter(&app,"Conversations").await;
    rows(&app,"Tasks + Artifacts only",&[&task,&owned],&[linked,&regular]).await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"Tasks",&[&task],&[linked,&owned,&regular]).await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"Tasks + Artifacts",&[&task,&owned],&[linked]).await;
    action(&app,&["click","Search"]).await;
    for (query,yes) in [(owned.as_str(),vec![owned.as_str()]),(linked,vec![])] {
        action(&app,&["search-text",query]).await;
        let no=all.into_iter().filter(|s|!yes.contains(s)).collect::<Vec<_>>();
        rows(&app,&format!("Tasks + Artifacts searching {query}"),&yes,&no).await;
    }
    action(&app,&["key","Escape"]).await;
    rows(&app,"Escape keeps filters",&[&task,&owned],&[linked]).await;
    toggle_filter(&app,"Tasks").await;
    rows(&app,"Artifacts",&[&owned],&[linked,&task]).await;
    open_filtered(&app,&owned,&answer,true).await;
    toggle_filter(&app,"Linked").await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"Linked",&[linked],&[&owned,&task,&regular]).await;
    open_filtered(&app,linked,reply,false).await;
    toggle_filter(&app,"Linked").await;
    rows(&app,"nothing checked",&[],&all).await;
    toggle_filter(&app,"Tasks").await;
    rows(&app,"Tasks again",&[&task],&[&owned,linked]).await;
    open_filtered(&app,&task,&task_reply,true).await;
}
