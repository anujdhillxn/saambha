use super::*;
use support::{eventually, prepare_work, HISTORY_DATABASE};

pub(super) async fn invalid(args:&[&str]) {
    match App::start_with_args(prepare_work(&[]),"claude",&[],args).await {
        Ok(_) => panic!("SRV-4: expected rejection of {args:?}, UI started"),
        Err(e) => {
            let stderr=std::fs::read_to_string(e.work.path().join("stderr.txt")).unwrap_or_default();
            assert!(e.exited.is_some_and(|s|s.code().is_some_and(|c|c!=0)) && !stderr.trim().is_empty(),
                "SRV-4: {args:?} expected nonzero exit with reason, got {:?}, stderr {stderr}",e.exited);
        }
    }
}

/// SRV-4
#[tokio::test]
async fn invalid_connect(){
    let a=App::server(&[],&[],&["server"]).await;
    for args in [&["--connect","https://"][..], &["--connect","http://localhost"],
        &["--connect",&a.url,"--ca"], &["--connect",&a.url,"--ca",&a.path(&word()).to_string_lossy()],
        &["--connect",&a.url,"status"], &["--connect",&a.url,"server"]] {
        invalid(args).await;
    }
}

async fn connect(args:&[&str])->App {
    App::start_with_args(prepare_work(&[]),"",&[],args).await
        .unwrap_or_else(|e|panic!("SRV-4: expected UI for {args:?}, got {:?} {}",e.exited,e.report))
}

async fn shown(ui:&App,what:&str,why:&str){
    assert!(eventually(async ||ui.on_screen().await.iter().any(|n|n.contains(what))).await,
        "{why}: expected {what} on client, got {:?}, {}",ui.on_screen().await,ui.report());
}

fn isolated(ui: &App, mode: &str) {
    use std::{collections::HashSet, fs, io::ErrorKind};

    let pid = ui.pid();
    assert!(!ui.path(HISTORY_DATABASE).exists(), "{mode}: UI {pid} created a local history database");

    // A parallel server or the SSH child can claim the unused client port.
    // Match listening socket inodes only against descriptors owned by the UI.
    let mut sockets = HashSet::new();
    let fail = |e| panic!("{mode}: cannot check TCP listeners for UI {pid}: {e}");
    for entry in fs::read_dir(format!("/proc/{pid}/fd")).unwrap_or_else(fail) {
        let fd = entry.unwrap_or_else(|e| panic!("{mode}: cannot enumerate UI {pid} descriptors: {e}"));
        match fs::read_link(fd.path()) {
            Ok(target) => { sockets.insert(target); }
            Err(e) if e.kind() == ErrorKind::NotFound => continue, // closed since enumeration
            Err(e) => panic!("{mode}: cannot inspect UI {pid} descriptor {fd:?}: {e}"),
        }
    }
    for table in ["tcp", "tcp6"] {
        let rows = fs::read_to_string(format!("/proc/{pid}/net/{table}"))
            .unwrap_or_else(|e| panic!("{mode}: cannot inspect UI {pid} {table} listeners: {e}"));
        for row in rows.lines().skip(1) {
            let fields: Vec<_> = row.split_whitespace().collect();
            assert!(fields.len() >= 10, "{mode}: unexpected {table} socket row: {row}");
            if fields[3] == "0A" {
                let socket = format!("socket:[{}]", fields[9]);
                assert!(!sockets.contains(std::path::Path::new(&socket)),
                    "{mode}: expected no TCP listener, UI {pid} owns {table} listener {} ({socket})", fields[1]);
            }
        }
    }
}

/// SRV-4, SRV-5, SRV-6
#[tokio::test]
async fn resync_open_chat(){
    let id=word();
    let before=word();
    let row=json!({"session":id,"time":1700000000,"said":word(),"reply":before});
    let a=App::server(&[row],&[],&["server"]).await;
    let port=a.url.rsplit_once(':').unwrap().1.to_owned();
    let prompt=word();
    let ui=connect(&["--connect",&a.url,"--open-conversation",&id,"--prompt",&prompt]).await;
    shown(&ui,&before,"SRV-4: --open-conversation").await;
    answered(&ui,&prompt,"SRV-4: --prompt").await;
    let path=format!("/conversations/{id}/exchanges");
    let page=get(&a,"SRV-4",&path).await;
    assert!(page.to_string().contains(&prompt),"SRV-4: expected prompt {prompt} on server in {id}, got {page}");
    isolated(&ui, "SRV-4: --connect");
    let work=a.stop();
    shown(&ui,"Reconnecting…","SRV-6: stopped server").await;
    let after=word();
    let a=App::server_with_files(work,&[],&["server","--port",&port,"--open-conversation",&id,"--prompt",&after]).await;
    answered(&ui,&after,"SRV-6: restarted server with new prompt").await;
    shown(&ui,"Ready","SRV-6: reconnected to idle server").await;
    let typed=word();
    ui.type_in_chat(&typed).await;
    answered(&ui,&typed,"SRV-5 SRV-6: sent after reconnect").await;
    let page=get(&a,"SRV-6",&path).await;
    assert!(page.to_string().contains(&typed),"SRV-6: expected {typed} in remote {id}, got {page}");
    isolated(&ui, "SRV-4: --connect");
}

async fn answered(ui:&App,text:&str,why:&str){
    assert!(eventually(async ||ui.on_screen().await.iter().any(|n|n.starts_with("You said: ")&&n.contains(text))).await,
        "{why}: expected reply echoing {text}, got {:?}",ui.on_screen().await);
}

async fn live()->(App,String,String,String,String){
    let a=App::server(&[],&[],&["server"]).await;
    let path=a.path("skills/live.json").to_string_lossy().into_owned();
    let initial=word();
    let check=word();
    let choice=word();
    std::fs::write(&path,json!({"type":"text","text":initial}).to_string()).unwrap();
    let reply=json!({"say":word(),"reply":{"type":"stack","children":[
        {"type":"check","text":check,"done":false},
        {"type":"stack","children":[{"type":"ref","path":path,"live":true}]},
        {"type":"choices","options":[word(),choice]}]}});
    a.write("agent/claude_reply",&reply.to_string());
    cli(&a,&["commands","run","--async=false",&word()]);
    let list=get(&a,"API-13","/conversations").await;
    let id=string("API-13",&list[0],"session").to_owned();
    (a,id,initial,check,choice)
}

/// API-13, CMD-9
#[tokio::test]
async fn refill(){
    let (a,id,_,_,_)=live().await;
    let s="API-13 CMD-9";
    let page=format!("/conversations/{id}/exchanges");
    let v=get(&a,s,&page).await;
    let e=v["entries"][0]["id"].as_i64().unwrap_or_else(||panic!("{s}: expected live exchange in {v}")).to_string();
    let url=format!("{page}/{e}/refill");
    let file=a.path("skills/live.json");
    for mode in ["HTTP","inline","file"] {
        let label=word();
        std::fs::write(&file,json!({"type":"text","text":label}).to_string()).unwrap();
        let slot=get(&a,"API-17",&format!("/refs?path={}",file.display())).await;
        let body=json!({"path":[1,0],"slot":slot});
        let result=if mode=="HTTP"{
            for bad in [url.replace(&id,&word()),format!("{page}/999999/refill")]{
                request(&a,s,"POST",&bad,body.clone(),404).await;
            }
            for bad in [json!({"path":[99],"slot":slot}),json!({"path":[1,0],"slot":{}})]{
                request(&a,s,"POST",&url,bad,422).await;
            }
            request(&a,s,"POST",&url,body,200).await
        }else{
            let mut arg=slot.to_string();
            if mode=="file"{a.write("slot.json",&arg);arg=format!("@{}",a.path("slot.json").display());}
            cli(&a,&["conversations","refill",&id,&e,"--path","1,0",&arg])
        };
        let saved=get(&a,s,&page).await;
        for entry in [&result,&saved["entries"][0]]{
            assert!(entry["details"].as_str().is_some_and(|d|d.contains(&label))&&entry["ui"]["children"][1]["children"][0].to_string().contains(&label),
                "{s}: {mode} {url} {slot} expected {label} in details and UI at 1,0, got {entry}");
        }
    }
    rejected(&a,&["conversations","refill",&id,&e,"--path","1,0"]);
    rejected(&a,&["conversations","refill",&id,&e,"--path","1,0","{}"]);
}

/// SRV-4, SRV-5, COMP-6
#[tokio::test]
async fn remote_components(){
    let (a,id,initial,check,choice)=live().await;
    let ui=connect(&["--connect",&a.url,"--ca",&a.path("ca.pem").to_string_lossy(),"--open-conversation",&id]).await;
    let s="SRV-5: remote live ref and check";
    shown(&ui,&initial,s).await;
    let next=word();
    a.write("skills/live.json",&json!({"type":"text","text":next}).to_string());
    shown(&ui,&next,s).await;
    let path=format!("/conversations/{id}/exchanges");
    assert!(eventually(async ||get(&a,s,&path).await["entries"][0]["details"].to_string().contains(&next)).await,
        "{s}: expected {next} persisted before ticking, got {}",get(&a,s,&path).await);
    ui.click(&check).await;
    assert!(eventually(async ||get(&a,s,&path).await["entries"][0]["ui"]["children"][0]["done"]==true).await,
        "{s}: ticked {check}, expected done on server, got {}",get(&a,s,&path).await);
    ui.click(&choice).await;
    ui.click("Submit").await;
    assert!(eventually(async ||a.file("agent/claude_calls.jsonl").contains(&choice)).await,
        "{s}: submitted {choice}, expected remote run, got {}",a.file("agent/claude_calls.jsonl"));
    isolated(&ui, "SRV-4: --connect");
}

/// SRV-4, SRV-5, CHAT-39
#[tokio::test]
async fn steer_and_stop_remote_run(){
    let a=App::server(&[],&[],&["server"]).await;
    a.write("agent/claude_tool","");
    let ui=connect(&["--connect",&a.url]).await;
    let s="SRV-5 CHAT-39: remote pop-out";
    shown(&ui,"Ready",s).await;
    ui.click_dot().await;
    ui.click("Pop out").await;
    shown(&ui,"Back to the card",s).await;
    let first=word();
    ui.type_in_chat(&first).await;
    assert!(eventually(async ||a.file("agent/claude_calls.jsonl").contains(&first)).await,
        "{s}: sent {first}, expected server agent call, got {}",a.report());
    let steer=word();
    ui.type_in_chat(&steer).await;
    assert!(eventually(async ||support::desktop(ui.pid(),&["mouseover",&steer]).await.status.success() &&
        ui.on_screen().await.iter().any(|n|n=="Steer")).await,
        "{s}: queued {steer} during {first}, expected Steer on hover, got {:?}",ui.on_screen().await);
    ui.click("Steer").await;
    assert!(eventually(async ||a.file("agent/claude_given.jsonl").contains(&steer)).await,
        "{s}: expected server agent to receive {steer}, got {}",a.file("agent/claude_given.jsonl"));
    // Receipt on stdin precedes replay. Hold the reply, not the tool, so Stop
    // cannot leave an untaken message to run next (CHAT-39).
    a.write("agent/claude_replying","");
    std::fs::remove_file(a.path("agent/claude_tool")).unwrap();
    assert!(eventually(async || {
        let status=get(&a,s,"/status").await;
        status["waiting"]==json!([]) && status["running"]==json!([status["open"]])
    }).await, "{s}: expected {steer} taken while {first} still runs, got {}",get(&a,s,"/status").await);
    ui.click("Stop").await;
    assert!(eventually(async ||get(&a,s,"/status").await["running"]==json!([])).await,
        "{s}: stopped {first}, expected no running commands, got {}",get(&a,s,"/status").await);
    isolated(&ui, "SRV-4: --connect");
}

/// SRV-5
#[tokio::test]
async fn remote_artifact(){
    let work=prepare_work(&[]);
    let [skill,title,once,stream,updated,save]=std::array::from_fn(|_|word());
    let dir=work.path().join("skills").join(&skill);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"),format!("---\nname: {skill}\ndescription: Read values\ndata:\n  read: {{run: [python3, run.py, read], stream: false}}\n  feed: {{run: [python3, run.py, feed], stream: true}}\nactions:\n  save: [python3, run.py, save]\n---\nRead values.")).unwrap();
    std::fs::write(dir.join("run.py"),format!(r#"import sys,json,time,pathlib
root=pathlib.Path({:?})
mode=sys.argv[1]
if mode=="save":
    (root/"saved").write_text(sys.stdin.read())
elif mode=="read":
    print(json.dumps((root/"latest").read_text() if (root/"latest").exists() else "{once}"))
else:
    print(json.dumps("{stream}"),flush=True)
    while not (root/"update").exists(): time.sleep(.05)
    print(json.dumps((root/"update").read_text()),flush=True)
"#,work.path())).unwrap();
    let a=App::server_with_files(work,&[],&["server"]).await;
    let doc=json!({"title":title,"data":{"one":{"source":format!("{skill}.read"),"with":{}},"two":{"source":format!("{skill}.feed"),"with":{}}},
        "body":{"type":"stack","children":[{"type":"text","text":"Once $one"},{"type":"text","text":"Stream $two"},
        {"type":"button","label":save,"action":format!("{skill}.save")}] }});
    let s="SRV-5: artifact with server-only providers and action";
    request(&a,s,"PUT",&format!("/artifacts/{}",word()),doc,200).await;
    let ui=connect(&["--connect",&a.url]).await;
    shown(&ui,"Ready",s).await;
    ui.click_dot().await;
    ui.click("Artifacts").await;
    ui.pick(&title).await;
    shown(&ui,&once,s).await;
    shown(&ui,&stream,s).await;
    a.write("update",&updated);
    shown(&ui,&updated,s).await;
    let refreshed=word();
    a.write("latest",&refreshed);
    ui.click(&save).await;
    assert!(eventually(async ||a.file("saved").contains(&format!("{skill}.save"))).await,
        "{s}: clicked {save}, expected {skill}.save on server, got {}",a.file("saved"));
    shown(&ui,&refreshed,"SRV-5 ART-8: refresh after successful action").await;
}

async fn open_chat(server: &App, id: &str) -> App {
    connect(&["--connect", &server.url, "--open-conversation", id]).await
}

async fn action(ui: &App, args: &[&str]) {
    assert!(eventually(async || support::desktop(ui.pid(), args).await.status.success()).await,
        "SRV-5: expected remote UI to accept {args:?}, saw {:?}", ui.on_screen().await);
}

/// SRV-5, HIST-4, CHAT-8, CHAT-9
#[tokio::test]
async fn paginate_branch_delete() {
    let [id, title, marker] = std::array::from_fn(|_| word());
    let rows: Vec<_> = (0..150).map(|i| json!({
        "session":id, "title":title, "said":word(), "reply":format!("{marker} {i}"),
        "time":1700000000+i/3
    })).collect();
    let s = "SRV-5: remote conversation history";
    let a = App::server(&rows, &[], &["server"]).await;
    let ui = open_chat(&a, &id).await;
    shown(&ui, &format!("{marker} 149"), s).await;
    let first = format!("{marker} 0");
    let out = support::desktop(ui.pid(), &["scroll-to-first", &marker, &first]).await;
    assert!(out.status.success(), "{s}: scrolled {id} up through 150 exchanges, expected {first}, got {out:?}, {:?}", ui.on_screen().await);

    ui.row_menu(&title, "selected", "Branch").await.unwrap_or_else(|why| panic!("{s}: expected Branch on {title}: {why}"));
    let copied = async || {
        let status = get(&a, s, "/status").await;
        status["open"].as_str().filter(|v| *v != id).map(str::to_owned)
    };
    assert!(eventually(async || copied().await.is_some()).await,
        "{s}: branched {id}, expected new open server conversation, got {}", get(&a,s,"/status").await);
    let branch = copied().await.unwrap();
    let path = format!("/conversations/{branch}");
    let page = get(&a,s,&format!("{path}/exchanges")).await;
    assert!(page.to_string().contains(&format!("{marker} 149")), "{s}: expected latest reply copied to {branch}, got {page}");
    shown(&ui, &format!("{marker} 149"), s).await;
    ui.row_menu(&title, "selected", "Delete").await.unwrap_or_else(|why| panic!("{s}: expected Delete on branch {branch}: {why}"));
    shown(&ui, &format!("Deleted {title}"), s).await;
    assert!(eventually(async || a.device(HERE).get(&path).await.0 == 404).await,
        "{s}: deleted {branch} without Undo, expected 404 after toast expired, got {:?}", a.device(HERE).get(&path).await);
    get(&a, s, &format!("/conversations/{id}")).await;
}

/// SRV-5, CHAT-11
#[tokio::test]
async fn conversation_picks() {
    let id = word();
    let row = json!({"session":id,"time":1700000000,"said":word(),"reply":word()});
    let a = App::server(&[row], &[("CLAUDE_MODEL","claude-haiku-5-5")], &["server"]).await;
    let s = "SRV-5: remote chat model picker";
    let defaults = get(&a,s,"/status").await["new_picks"].clone();
    let ui = open_chat(&a, &id).await;
    let path = format!("/conversations/{id}/picks");
    action(&ui,&["click-prefix","claude · "]).await;
    ui.click("agy").await;
    ui.click("gemini-4-neon").await;
    assert!(eventually(async || {
        let picks = get(&a,s,&path).await;
        picks["harness"] == "agy" && picks["model"] == "gemini-4-neon"
    }).await, "{s}: chose agy · gemini-4-neon for {id}, got {}", get(&a,s,&path).await);
    // The picker may stay open after selecting a model.
    if !support::desktop(ui.pid(), &["slider"]).await.status.success() {
        action(&ui,&["click-prefix","agy · "]).await;
    }
    let (step, effort) = if get(&a,s,&path).await["effort"] == "high" { ("0","low") } else { ("2","high") };
    action(&ui,&["slider",step]).await;
    assert!(eventually(async || get(&a,s,&path).await["effort"] == effort).await,
        "{s}: chose {effort} for {id}, got {}",get(&a,s,&path).await);
    assert_eq!(get(&a,s,"/status").await["new_picks"],defaults,"{s}: changes for {id} should preserve server defaults");
}

/// SRV-5, CHAT-4, CHAT-15
#[tokio::test]
async fn threshold_and_compaction() {
    let a = App::server(&[], &[("HARNESS","agy")], &["server"]).await;
    let text = word();
    let ui = connect(&["--connect",&a.url]).await;
    let s = "SRV-5: remote agy context bar";
    shown(&ui,"Ready",s).await;
    ui.click_dot().await;
    ui.type_in_chat(&text).await;
    shown(&ui,"Context: 2.9K of 976.6K tokens",s).await;
    action(&ui,&["drag","Context:","0.75","0.41"]).await;
    assert!(eventually(async || get(&a,s,"/preferences").await["auto_compact"].as_f64().is_some_and(|v|(v-0.41).abs()<0.03)).await,
        "{s}: dragged to 41%, expected saved server threshold, got {}",get(&a,s,"/preferences").await);
    ui.click("Context").await;
    assert!(eventually(async || {
        let log = a.file("agy/agy_calls.jsonl");
        let mut calls = log.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        let Some(turn) = calls.find(|v| v["input"].as_str().is_some_and(|t|t.contains(&text))) else { return false };
        calls.any(|v| v["conversation"] == turn["conversation"] &&
            serde_json::from_str::<Value>(v["input"].as_str().unwrap_or_default())
                .is_ok_and(|input|input["message"]["content"]=="/compact"))
    }).await, "{s}: clicked Context after {text}, expected /compact in same session, got {}",a.file("agy/agy_calls.jsonl"));
}

/// SRV-5, TASK-3, WATCH-4
#[tokio::test]
async fn task_run_and_watch() {
    let a = App::server(&[], &[], &["server"]).await;
    let [task, prompt] = std::array::from_fn(|_|word());
    cli(&a,&["commands","run","--task",&task,&prompt]);
    let s = "SRV-5: remote scheduled task";
    let runs = get(&a,s,&format!("/tasks/{task}")).await;
    let id = string(s,&runs["runs"][0],"session");
    let ui = connect(&["--connect",&a.url]).await;
    shown(&ui,"Ready",s).await;
    ui.click_dot().await;
    ui.click("Tasks").await;
    ui.pick(&task).await;
    shown(&ui,"Run now",s).await;
    shown(&ui,&prompt,s).await;
    let link = ui.on_screen().await.into_iter().find(|n|n.contains("Finished") && n.contains(&prompt))
        .unwrap_or_else(||panic!("{s}: expected finished {task} link with {prompt}, got {runs}"));
    ui.click(&link).await;
    assert!(eventually(async || get(&a,s,"/status").await["open"] == id).await,
        "{s}: opened {link}, expected {id}, got {}",get(&a,s,"/status").await);
    let command = format!("sleep 60 # {}",word());
    request(&a,s,"POST","/watches",json!({"conversation":id,"command":command}),200).await;
    let stop = format!("Stop watching {command}");
    shown(&ui,&stop,s).await;
    ui.click(&stop).await;
    assert!(eventually(async || get(&a,s,"/watches").await == json!([])).await,
        "{s}: clicked {stop}, expected server watch removed, got {}",get(&a,s,"/watches").await);
}

/// SRV-5, CHAT-10, API-21
#[tokio::test]
async fn logs_backlog_and_tail() {
    use std::io::Write;
    let a = App::server(&[], &[], &["server"]).await;
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(a.path("saambha.log")).unwrap();
    let ui = connect(&["--connect",&a.url]).await;
    let s = "SRV-5: remote Saambha logs";
    shown(&ui,"Ready",s).await;
    ui.click_dot().await;
    let contents = async || {
        let out = support::desktop(ui.pid(), &["log-text"]).await;
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for phase in ["backlog", "tail", "second append"] {
        let token = word();
        writeln!(log,"{token}").unwrap();
        if phase == "backlog" { ui.click("Logs").await; }
        assert!(eventually(async || contents().await.contains(&token)).await,
            "{s}: wrote {token} to server log ({phase}), expected in same Logs window, got {:?}", contents().await);
    }
}

/// SRV-5, CHAT-31, API-12
#[tokio::test]
async fn remote_speech() {
    use std::os::unix::fs::PermissionsExt;
    let work = prepare_work(&[]);
    let piper = work.path().join("paced-piper");
    std::fs::write(&piper, format!(r#"#!/bin/sh
"{}" "$@" || exit 1
for chunk in $(seq 1 600); do
    echo "$chunk" >> "$HOME/chunks"
    sleep 0.05
done
"#, support::fake("piper"))).unwrap();
    std::fs::set_permissions(&piper,std::fs::Permissions::from_mode(0o755)).unwrap();
    let a = App::server_with_files(work,&[("PIPER_BIN",piper.to_str().unwrap())],&["server"]).await;
    let ui = connect(&["--connect",&a.url]).await;
    let s = "SRV-5: remote speech";
    shown(&ui,"Ready",s).await;
    ui.click_dot().await;
    shown(&ui,"Send",s).await;
    let text = word();
    request(&a,s,"POST","/commands",json!({"text":text,"speak":"desktop","async":true}),202).await;
    let pause = "Pause the reply";
    let resume = "Carry on with the reply";
    shown(&ui,pause,s).await;
    assert!(eventually(async || a.spoken().contains(&text) && !a.file("chunks").is_empty()).await,
        "{s}: requested desktop speech of {text}, got {:?}", a.spoken());
    ui.click(pause).await;
    shown(&ui,resume,s).await;
    let paused = a.file("chunks");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(a.file("chunks"),paused,"{s}: server kept speaking {text} while paused");
    ui.click(resume).await;
    shown(&ui,pause,s).await;
    assert!(eventually(async || a.file("chunks").len()>paused.len()).await,
        "{s}: resumed {text}, expected server progress beyond {paused:?}, got {:?}",a.file("chunks"));
    ui.click("Stop").await;
    assert!(eventually(async || get(&a,s,"/status").await["speaking"]==false && !ui.on_screen().await.iter().any(|n|n==pause||n==resume)).await,
        "{s}: stopped {text}, expected server silence and controls gone, got {} {:?}",get(&a,s,"/status").await,ui.on_screen().await);
}

/// SRV-5, TASK-3, TASK-4, API-15
#[tokio::test]
async fn task_controls() {
    use std::os::unix::fs::PermissionsExt;
    // Only the server has this user service manager. Never trigger a real timer.
    let work = prepare_work(&[]);
    let bin = work.path().join("test-bin");
    std::fs::create_dir(&bin).unwrap();
    let ctl = bin.join("systemctl");
    std::fs::write(&ctl, r#"#!/bin/sh
units="$HOME/.config/systemd/user"
for unit do :; done
mkdir -p "$units/timers.target.wants"
case " $* " in
  *" enable "*) ln -sf "$units/$unit" "$units/timers.target.wants/$unit";;
  *" disable "*) rm -f "$units/timers.target.wants/$unit";;
  *" is-enabled "*|*" is-active "*)
    test -f "$units/timers.target.wants/$unit" || { echo disabled; exit 1; }
    echo enabled;;
  *" start "*) echo "$*" >> "$HOME/started";;
esac
"#).unwrap();
    std::fs::set_permissions(&ctl,std::fs::Permissions::from_mode(0o755)).unwrap();
    let task = word();
    let units = work.path().join(".config/systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    std::fs::write(units.join(format!("saambha-task-{task}.timer")),"[Timer]\nOnCalendar=daily\n").unwrap();
    std::fs::write(units.join(format!("saambha-task-{task}.service")),"[Service]\nExecStart=/bin/true\n").unwrap();
    let a = App::server_with_files(work,&[],&["server"]).await;
    cli(&a,&["commands","run","--task",&task,&word()]);
    let ui = connect(&["--connect",&a.url]).await;
    let s = "SRV-5: remote timer and Run now";
    shown(&ui,"Ready",s).await;
    ui.click_dot().await;
    ui.click("Tasks").await;
    shown(&ui,&task,s).await;
    let path = format!("/tasks/{task}");
    let initial = get(&a,s,&path).await["on"].as_bool().unwrap_or_else(||panic!("{s}: expected {task} on/off state: {}",a.report()));
    for on in [!initial, initial] {
        action(&ui,&["task-switch",&task]).await;
        assert!(eventually(async || get(&a,s,&path).await["on"] == on).await,
            "{s}: toggled {task}, expected on={on}, got {}",get(&a,s,&path).await);
    }
    ui.pick(&task).await;
    let before = a.file("started");
    ui.click("Run now").await;
    assert!(eventually(async || a.file("started").strip_prefix(&before).is_some_and(|calls| calls.contains(&task)) ||
        get(&a,s,&path).await["runs"].as_array().is_some_and(|runs| runs.len()>1)).await,
        "{s}: clicked Run now for {task}, expected server task start, got {:?} and {}",a.file("started"),get(&a,s,&path).await);
}
mod ssh;
pub(super) use ssh::ssh_invalid;
