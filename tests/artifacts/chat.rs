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

/// ART-14, ART-15, ART-16, ART-17, CHAT-8, CHAT-35
#[tokio::test]
async fn move_pinned_conversation_to_artifact() {
    let session=word();
    let seed=&json!({"session":word(),"time":1700000000,"said":word(),"reply":word()});
    let app=App::start("claude",&[("OPEN_CONVERSATION",&session)],&[
        seed.clone(),json!({"session":session,"time":1700000001,"said":word(),"reply":word()})
    ]).await;
    act(&app,&["click","Artifacts"]).await;
    let name=seed["said"].as_str().unwrap();
    let reply=seed["reply"].as_str().unwrap();
    let mut docs=[document(),document(),document()];
    docs.sort_by_key(|d|title(d).to_owned());
    let [a,b,c]=&docs;
    let slug=word();
    put(&app,&slug,b,200).await;
    put(&app,&word(),c,200).await;
    put(&app,&word(),a,200).await;
    show(&app,b).await;
    let original=send(&app,b).await;
    act(&app,&["click","Chat"]).await;
    screen(&app,"ART-15: hid side chat",&[body(b)],&["Send"]).await;
    act(&app,&["click","Conversations"]).await;
    act(&app,&["click","New conversation"]).await;
    app.row_menu(name,"0","Pin").await.unwrap_or_else(|why|panic!("CHAT-8: pin {name}: {why}"));
    screen(&app,"CHAT-8: pinned source",&["Pinned",name],&[]).await;
    let open="Open in artifact";
    let titles=docs.each_ref().map(title);
    act(&app,&["rowclick",name,"0"]).await;
    act(&app,&["menu-hover",open]).await;
    screen(&app,"ART-17: hovered Open in artifact",&titles,&[]).await;
    let boxes=std::cell::RefCell::new(Vec::new());
    assert!(eventually(async || {
        let out=desktop(app.pid(),&["screen-boxes",open,title(a),title(b),title(c)]).await;
        let rects=serde_json::from_slice::<Vec<[i32;4]>>(&out.stdout).unwrap_or_default();
        *boxes.borrow_mut()=rects;
        let rects=boxes.borrow();
        let [[x,_,w,_],items @ ..]=rects.as_slice() else {return false};
        items.len()==3 && (items.iter().all(|r|r[0]>=x+w) || items.iter().all(|r|r[0]+r[2]<=*x))
            && items.windows(2).all(|pair|pair[0][1]<pair[1][1])
    }).await,"ART-17: hovered {open} on {name}; expected {titles:?} top to bottom beside it; trigger and title boxes (x,y,width,height): {:?}",boxes.borrow());
    act(&app,&["menu-hover","Unpin"]).await;
    screen(&app,"ART-17: hovering Unpin closes only the flyout",&[open,"Unpin"],&titles).await;
    act(&app,&["menu-hover",open]).await;
    screen(&app,"ART-17: hovered Open in artifact again",&titles,&[]).await;
    assert!(eventually(async || desktop(app.pid(),&["press",title(b)]).await.status.success()
        || desktop(app.pid(),&["clicknode",title(b)]).await.status.success()).await,
        "ART-17: moving {name}; expected selectable {}, saw {:?}",title(b),app.on_screen().await);
    screen(&app,&format!("ART-17: moved {name} to {}",title(b)),&[body(b),reply,"Send"],&[&original]).await;
    check_context(&app,&slug,b,1).await;
    act(&app,&["click","Conversations"]).await;
    act(&app,&["click","New conversation"]).await;
    screen(&app,"ART-17: moved out of Conversations",&["New conversation"],&[name,"Pinned"]).await;
    let app=app.restart(&[("OPEN_CONVERSATION",&session)]).await;
    screen(&app,"ART-17: restarted after move",&["New conversation"],&[name,"Pinned"]).await;
    toggle_filter(&app,"Artifacts").await;
    search::rows(&app,"ART-17: moved chat under Artifacts",&[name,&original],&[]).await;
    screen(&app,"ART-17: moved chat unpinned",&[name],&["Pinned","Recent"]).await;
    act(&app,&["click","Artifacts"]).await;
    show(&app,b).await;
    screen(&app,"ART-14 ART-17: restored selection",&[body(b),reply,"Send"],&[&original]).await;
    choose(&app,name,&original).await;
    screen(&app,"ART-17: original chat retained",&[&original],&[reply]).await;
    choose(&app,&original,name).await;
    screen(&app,"ART-17: moved chat in switcher",&[reply],&[&original]).await;
}

async fn toggle_filter(app:&App,name:&str) {
    use search::action;
    if !desktop(app.pid(),&["filter-option","visible"]).await.status.success(){
        action(app,&["click","Show"]).await;
    }
    action(app,&["filter-option",name]).await;
    if desktop(app.pid(),&["filter-option","visible"]).await.status.success(){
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

async fn row_icon(app:&App,title:&str,expected:Option<&str>) {
    assert!(eventually(async || {
        let tree=support::nodes(app).await;
        let Some(row)=tree.iter().find(|r|r.role=="list item" &&
            tree.iter().any(|n|n.name==title && r.holds(n))) else {return false};
        let mut cells=tree.iter().filter(|n|n.shown() && row.holds(n));
        let mut icons=cells.clone().filter(|n|matches!(n.name.as_str(),"Task"|"Artifact"));
        match (expected,icons.next()) {
            (None,None)=>true,
            (Some(name),Some(icon)) if icon.name==name && icons.next().is_none()=>{
                // These fresh runs have only title and timestamp labels.
                cells.any(|n|n.role=="label" && n.name!=title &&
                    n.level_with(icon) && n.right()<=icon.at[0])
            }
            _=>false,
        }
    }).await,"CHAT-35: showing all categories, row {title:?}; expected category icon {expected:?} to the right of the timestamp (None means neither Task nor Artifact); got {:?}",support::nodes(app).await);
}

/// CHAT-35
#[tokio::test]
async fn conversation_filter_union_search_and_open() {
    use search::{action,rows};
    let (session,regular,name,response)=(word(),word(),word(),word());
    let ordinary=name.as_str();
    let reply=response.as_str();
    let app=App::start("claude",&[("OPEN_CONVERSATION",&session)],&[
        json!({"time":1700000000,"session":session,"said":ordinary,"reply":reply}),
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
    let name=word();
    let task=format!("{}{}",name[..1].to_uppercase(),&name[1..]);
    let task_reply=word();
    app.write("agent/claude_reply",&json!({"say":word(),"reply":{"type":"text","text":task_reply}}).to_string());
    let request=json!({"text":word(),"task":name,"speak":"none"});
    let result=app.device(HERE).post("/commands",Some(request.clone())).await;
    assert_eq!(result.0,200,"CHAT-35: POST /commands {request} expected task run; got {result:?}");
    let app=app.restart(&[("OPEN_CONVERSATION",&session)]).await;
    let all=[ordinary,&owned,&task,&regular];
    rows(&app,"default",&[ordinary,&regular],&[&owned,&task]).await;
    open_filtered(&app,ordinary,reply,false).await;
    action(&app,&["click","Show"]).await;
    let defaults=["filter-option","checked","Conversations"];
    assert!(eventually(async ||desktop(app.pid(),&defaults).await.status.success()).await,
        "CHAT-35: opened Show; expected Conversations checked and Tasks and Artifacts unchecked; got {:?}",
        desktop(app.pid(),&defaults).await);
    toggle_filter(&app,"Tasks").await;
    rows(&app,"Conversations + Tasks",&[ordinary,&regular,&task],&[&owned]).await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"Conversations + Tasks + Artifacts",&all,&[]).await;
    row_icon(&app,&task,Some("Task")).await;
    row_icon(&app,&owned,Some("Artifact")).await;
    row_icon(&app,ordinary,None).await;
    row_icon(&app,&regular,None).await;
    toggle_filter(&app,"Conversations").await;
    rows(&app,"Tasks + Artifacts only",&[&task,&owned],&[ordinary,&regular]).await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"Tasks",&[&task],&[ordinary,&owned,&regular]).await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"Tasks + Artifacts",&[&task,&owned],&[ordinary]).await;
    action(&app,&["click","Search"]).await;
    for (query,yes) in [(owned.as_str(),vec![owned.as_str()]),(ordinary,vec![])] {
        action(&app,&["search-text",query]).await;
        let no=all.into_iter().filter(|s|!yes.contains(s)).collect::<Vec<_>>();
        rows(&app,&format!("Tasks + Artifacts searching {query}"),&yes,&no).await;
    }
    action(&app,&["key","Escape"]).await;
    rows(&app,"Escape keeps filters",&[&task,&owned],&[ordinary]).await;
    toggle_filter(&app,"Tasks").await;
    rows(&app,"Artifacts",&[&owned],&[ordinary,&task]).await;
    open_filtered(&app,&owned,&answer,true).await;
    toggle_filter(&app,"Artifacts").await;
    rows(&app,"nothing checked",&[],&all).await;
    toggle_filter(&app,"Tasks").await;
    rows(&app,"Tasks again",&[&task],&[&owned,ordinary]).await;
    open_filtered(&app,&task,&task_reply,true).await;
}
