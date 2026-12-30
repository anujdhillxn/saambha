//! Cross-check CLI writes with HTTPS reads and vice versa.
mod support;
mod streams;
mod remote;
mod scheduler;
use support::{App,HERE,LAN,word};
use serde_json::{Value,json};

fn cli(app:&App,args:&[&str])->Value {
 let mut flags=args.to_vec();
 flags.insert(if args.starts_with(&["commands","run"]){2}else{args.len()},"--json");
 let out=app.cli(&flags,&[],None);
 assert!(out.status.success(),"CMD-9: {args:?} --json expected success, got {out:?}");
 serde_json::from_slice(&out.stdout).unwrap_or_else(|_|panic!("CMD-9: {args:?} --json expected JSON, got {out:?}"))
}
fn rejected(app:&App,args:&[&str]){
 let out=app.cli(args,&[],None);
 assert!(!out.status.success()&&!out.stderr.is_empty(),"CMD-9: {args:?} expected nonzero with reason, got {out:?}");
}
async fn request(app:&App,spec:&str,method:&str,path:&str,body:Value,want:u16)->Value{
 let c=app.device(HERE);
 let req=c.http.request(method.parse().unwrap(),format!("{}{path}",c.url));
 let (code,v)=c.send(if body.is_null(){req}else{req.json(&body)}).await;
 assert_eq!(code,want,"{spec}: {method} {path} {body} expected {want}, got {code} {v}");
 v
}
async fn get(app:&App,spec:&str,path:&str)->Value{request(app,spec,"GET",path,Value::Null,200).await}
fn fields(spec:&str,v:&Value,names:&str){
 for key in names.split_whitespace(){assert!(v.get(key).is_some(),"{spec}: expected {key} in {v}");}
}
fn string<'a>(spec:&str,v:&'a Value,key:&str)->&'a str{
 v[key].as_str().filter(|s|!s.is_empty()).unwrap_or_else(||panic!("{spec}: expected nonempty {key} in {v}"))
}

/// API-2, API-5, API-11, API-12, CMD-9, SRV-3
#[tokio::test]
async fn controls(){
 let id=word();
 let a=App::server(&[json!({"session":id,"time":1700000000,"said":word(),"reply":word()})],&[],&["server"]).await;
 let remote=a.device(LAN);
 for path in ["/watches","/logs","/settings","/conversations","/preferences","/tasks","/agents","/harnesses","/artifacts","/unknown"]{
 let got=remote.get(path).await;
 assert_eq!(got.0,403,"API-2: remote GET {path} expected 403, got {got:?}");
 }
 let s="API-5 API-11 /status";
 request(&a,s,"PUT","/open",json!({"conversation":id}),200).await;
 let v=cli(&a,&["status"]);
 fields(s,&v,"ok open new_picks listening speaking model_cold working drafts running waiting unsteerable watching titled artifacts refreshed changes branch_failures");
 fields(s,&v["new_picks"],"harness model effort");
 assert!(v["ok"]==true&&v["open"]==id&&v["running"].is_array()&&v["waiting"].is_array(),"{s}: expected idle with {id} open, got {v}");
 cli(&a,&["close"]);
 assert_eq!(get(&a,s,"/status").await["open"],Value::Null,"{s}: close {id} expected null");
 cli(&a,&["open",&id]);
 assert_eq!(get(&a,s,"/status").await["open"],id,"{s}: CLI open {id}");
 for (method,path,verb) in [("POST","/waiting/987654/steer","steer"),("DELETE","/waiting/987654","delete")]{
 request(&a,"API-12",method,path,Value::Null,404).await;
 rejected(&a,&["waiting",verb,"987654"]);
 }
 for (verb,paused) in [("pause",true),("resume",false)]{
 request(&a,"API-12","PATCH","/speech",json!({"paused":paused}),200).await;
 cli(&a,&["speech",verb]);
 }
 request(&a,"API-12","DELETE","/speech",Value::Null,200).await;
 cli(&a,&["speech","stop"]);
}

/// API-13, API-5, CMD-9, SRV-3
#[tokio::test]
async fn history(){
 let s="API-13";
 let id=word();
 let answer=word();
 let ui=json!({"type":"stack","children":[{"type":"check","text":word(),"done":false},{"type":"choices","options":[word(),answer]}]});
 let row=|time|json!({"session":id,"time":time,"said":word(),"reply":word(),"details":ui.to_string()});
 let a=App::server(&[row(1700000000),row(1700000001)],&[],&["server"]).await;
 let p=format!("/conversations/{id}");
 let list=get(&a,s,"/conversations").await;
 assert_eq!(list[0]["session"],id,"{s}: expected {id} first in {list}");
 fields(s,&list[0],"kind title first_at last_at first_answered agent task artifact subtasks");
 assert_eq!(cli(&a,&["conversations","list"]),list,"{s}: CLI list should match GET for {id}");
 let detail=get(&a,s,&p).await;
 fields(s,&detail,"branchable picks context worker run_task artifact subtasks");
 assert_eq!(cli(&a,&["conversations","get",&id])["session"],id,"{s}: CLI get {id}");
 let picks=format!("{p}/picks");
 assert_eq!(cli(&a,&["conversations","picks",&id]),get(&a,s,&picks).await,"{s}: CLI picks {id}");
 for path in ["/picks",&picks]{
 request(&a,s,"PATCH",path,json!({"harness":word()}),400).await;
 request(&a,s,"PATCH",path,json!({"harness":"agy"}),200).await;
 }
 cli(&a,&["conversations","picks",&id,"--effort","high"]);
 assert_eq!(get(&a,s,&picks).await["effort"],"high","{s}: expected high for {id}");
 cli(&a,&["picks","--effort","medium"]);
 assert_eq!(cli(&a,&["picks"])["effort"],"medium","{s}: expected medium for new chats");
 let page=get(&a,s,&format!("{p}/exchanges?limit=1")).await;
 fields(s,&page,"entries earlier later");
 assert_eq!(page["entries"].as_array().map(Vec::len),Some(1),"{s}: {id} limit=1 got {page}");
 assert_eq!(cli(&a,&["conversations","exchanges",&id,"--limit","1"]),page,"{s}: expected matching exchange page for {id}");
 for q in ["limit=0","before=2&after=1"]{request(&a,s,"GET",&format!("{p}/exchanges?{q}"),Value::Null,400).await;}
 let e=page["entries"][0]["id"].as_i64().unwrap_or_else(||panic!("{s}: expected exchange ID in {page}")).to_string();
 let base=format!("{p}/exchanges/{e}");
 for (verb,body) in [("check",json!({"path":[99],"done":true})),("choose",json!({"path":[99],"chosen":[answer]}))]{
 request(&a,s,"POST",&format!("{base}/{verb}"),body,422).await;
 }
 let check=cli(&a,&["conversations","check",&id,&e,"--path","0","--done","true"]);
 assert_eq!(check["ui"]["children"][0]["done"],true,"{s}: expected checked {base}/0, got {check}");
 let chosen=cli(&a,&["conversations","choose",&id,&e,"--path","1",&answer]);
 assert!(string(s,&chosen,"answer").contains(&answer),"{s}: expected {answer} in {chosen}");
 cli(&a,&["conversations","stop",&id]);
 request(&a,s,"POST",&format!("{p}/stop"),Value::Null,200).await;
 let branch=cli(&a,&["conversations","branch",&id]);
 let new=string(s,&branch,"conversation");
 assert!(new!=id&&get(&a,s,"/status").await["open"]==new,"{s}: branch {id} should open fresh conversation, got {branch}");
 cli(&a,&["conversations","delete",new]);
 request(&a,s,"GET",&format!("/conversations/{new}"),Value::Null,404).await;
 for verb in ["compact","branch"]{
 request(&a,s,"POST",&format!("/conversations/{new}/{verb}"),json!({}),404).await;
 rejected(&a,&["conversations",verb,new]);
 }
 request(&a,s,"DELETE",&p,Value::Null,200).await;
 request(&a,s,"DELETE",&p,Value::Null,404).await;
}

/// CMD-1, CMD-5, API-14, ART-2, CMD-9, SRV-3
#[tokio::test]
async fn revisions_and_chats(){
 let s="API-14 ART-2";
 let id=word();
 let a=App::server(&[json!({"session":id,"time":1700000000,"said":word(),"reply":word()})],&[],&["server"]).await;
 let slug=word();
 let p=format!("/artifacts/{slug}");
 let chats=format!("{p}/chats");
 let doc=||json!({"title":word(),"body":{"type":"text","text":word()}});
 let first=doc();
 request(&a,s,"PUT",&p,first.clone(),200).await;
 request(&a,s,"PUT",&p,doc(),200).await;
 request(&a,s,"DELETE",&format!("{p}?version=1"),Value::Null,409).await;
 let text=word();
 cli(&a,&["commands","run","--artifact",&format!("{slug}:1"),"--history=false",&text]);
 let calls=a.file("agent/claude_calls.jsonl");
 assert!(calls.lines().any(|l|l.contains(&text)&&l.contains(&slug)&&l.contains(string(s,&first,"title"))),"CMD-1 CMD-9: --artifact {slug}:1 {text} expected context {first}, got {calls}");
 for body in [json!({"artifact":{"slug":""}}),json!({"artifact":{"slug":slug,"version":0}}),json!({"artifact":{"slug":slug},"raw":true}),json!({"artifact":{"slug":slug},"task":word()})]{
 let mut bad=body;bad["text"]=json!(word());request(&a,"CMD-5","POST","/commands",bad,400).await;
 }
 let v=request(&a,s,"POST",&format!("{p}/versions/1/restore"),Value::Null,200).await;
 assert!(v["version"]==3&&v["body"]==first["body"]&&v["title"]==first["title"],"{s}: restore {slug} v1 {first} as v3, got {v}");
 cli(&a,&["artifacts","restore",&slug,"2"]);
 cli(&a,&["artifacts","refresh",&slug]);
 assert_eq!(get(&a,s,&p).await["versions"],json!([4,3,2,1]),"{s}: expected four revisions after CLI restore {slug}");
 let new=request(&a,s,"POST",&chats,Value::Null,200).await;
 let child=string(s,&new,"conversation");
 assert_eq!(cli(&a,&["artifacts","chats",&slug,"new"])["conversation"],child,"{s}: expected reuse of empty {child}");
 cli(&a,&["artifacts","chats",&slug,"attach",&id]);
 let state=get(&a,s,&chats).await;
 assert!(state["selected"]==id&&state["owned"].as_array().is_some_and(|o|o.contains(&json!(child))&&o.contains(&json!(id))),"{s}: expected {id} selected alongside {child}, got {state}");
 request(&a,s,"PUT",&format!("{chats}/selected"),json!({"conversation":child}),200).await;
 assert_eq!(cli(&a,&["artifacts","chats",&slug])["selected"],child,"{s}: expected selected {child}");
 cli(&a,&["artifacts","chats",&slug,"select",&id]);
 assert_eq!(get(&a,s,&chats).await["selected"],id,"{s}: expected selected {id}");
 rejected(&a,&["artifacts","delete",&slug,"--version","3"]);
 cli(&a,&["artifacts","delete",&slug,"--version","4"]);
 request(&a,s,"GET",&p,Value::Null,404).await;
}

/// API-15, WATCH-1, WATCH-4, WATCH-5, CMD-9, SRV-3
#[tokio::test]
async fn watches_and_tasks(){
 let s="API-15 WATCH-4 WATCH-5";
 let id=word();
 let a=App::server(&[json!({"session":id,"time":1700000000,"said":word(),"reply":word()})],&[],&["server"]).await;
 let cmd=format!("echo {}; sleep 60",word());
 let v=request(&a,s,"POST","/watches",json!({"conversation":id,"command":cmd}),200).await;
 let n=v["id"].as_i64().unwrap_or_else(||panic!("{s}: watch {cmd} expected id, got {v}")).to_string();
 let p=format!("/watches/{n}");
 let got=a.device(LAN).delete(&p).await;
 assert_eq!(got.0,403,"{s}: remote DELETE {p} expected 403 got {got:?}");
 cli(&a,&["stop"]);
 let list=cli(&a,&["watches","list"]);
 assert!(list[0]["conversation"]==id&&list[0]["id"]==v["id"]&&list[0]["command"]==cmd,"{s}: expected {v} {cmd} in {id} after stop, got {list}");
 assert_eq!(get(&a,s,"/watches").await,list,"{s}: expected CLI and HTTP same watches for {id}");
 cli(&a,&["watches","delete",&n]);
 request(&a,s,"DELETE",&p,Value::Null,404).await;
 assert_eq!(get(&a,s,"/watches").await,json!([]),"{s}: expected no watches after deleting {n}");
 assert_eq!(cli(&a,&["tasks","list"]),get(&a,s,"/tasks").await,"{s}: expected same tasks via CLI and HTTP");
 let name=word();
 let task=format!("/tasks/{name}");
 request(&a,s,"GET",&task,Value::Null,404).await;
 request(&a,s,"PATCH",&task,json!({"on":true}),404).await;
 request(&a,s,"POST",&format!("{task}/run"),Value::Null,404).await;
 for args in [&["tasks","get",&name][..],&["tasks","set",&name,"--on","true"],&["tasks","run",&name]]{rejected(&a,args);}
}

/// API-16, CMD-9, SRV-3
#[tokio::test]
async fn configuration(){
 let a=App::server(&[],&[],&["server"]).await;
 let s="API-16";
 for (path,args) in [("/settings",&["settings"][..]),("/agents",&["agents"]),("/preferences",&["preferences","get"]),("/harnesses",&["harnesses","list"])]{
 let v=get(&a,s,path).await;
 assert_eq!(cli(&a,args),v,"{s}: {args:?} expected GET {path}");
 }
 let probes=cli(&a,&["harnesses","list","--probe"]);
 fields(s,&probes[0],"name installed offered default_model efforts ready unready");
 let path="/harnesses/agy/models";
 let models=get(&a,s,&format!("{path}?all=true")).await;
 assert_eq!(cli(&a,&["harnesses","models","agy","--all"]),models,"{s}: expected all agy models");
 let name=string(s,&models[0],"name");
 fields(s,&models[0],"properties roles");
 let model=format!("{path}/{name}");
 request(&a,s,"PATCH",&model,json!({"auto_compact":0}),400).await;
 request(&a,s,"PATCH",&model,json!({"auto_compact":0.5}),200).await;
 let v=cli(&a,&["harnesses","set-model","agy",name,"--effort","high"]);
 assert!(v["auto_compact"]==0.5&&v["effort"]=="high","{s}: expected high and retained compact 0.5 for {name}, got {v}");
 request(&a,s,"PATCH","/preferences",json!({"roles":{"new_chats":null}}),400).await;
 request(&a,s,"PATCH","/preferences",json!({"voice":{"disabled":true}}),200).await;
 cli(&a,&["preferences","set","--agent-timeout","123"]);
 let v=get(&a,s,"/preferences").await;
 fields(s,&v,"auto_compact roles voice advanced");
 assert!(v["voice"]["disabled"]==true&&v["advanced"]["agent_timeout"]==123,"{s}: expected voice disabled and timeout 123, got {v}");
}

/// API-17, CMD-9
#[tokio::test]
async fn skills_and_logs(){
 let s="API-17";
 let baseline=App::start("claude",&[],&[]).await;
 let builtins=get(&baseline,s,"/providers").await;
 let mut expected=builtins.as_array().unwrap_or_else(||panic!("{s}: expected built-in provider array, got {builtins}")).clone();
 assert!(expected.iter().all(|row| matches!(row["mode"].as_str(),Some("once"|"stream")))
     && expected.windows(2).all(|pair|string(s,&pair[0],"name")<string(s,&pair[1],"name")),
     "{s}: expected sorted built-in providers with modes, got {builtins}");
 let work=baseline.stop();
 let skill=word();
 let dir=work.path().join("skills").join(&skill);
 std::fs::create_dir_all(&dir).unwrap();
 std::fs::write(dir.join("echo.py"),"import sys; print(sys.stdin.read())").unwrap();
 std::fs::write(dir.join("SKILL.md"),format!("---\nname: {skill}\ndescription: Echo\ndata:\n  read: {{run: [python3, echo.py], stream: false}}\n  live: {{run: [python3, echo.py], stream: true}}\nactions:\n  save: [python3, echo.py]\n---\nEcho.")).unwrap();
 let a=App::start_with_files(work,"claude",&[]).await;
 let listed=get(&a,s,"/providers").await;
 expected.push(json!({"name":format!("{skill}.live"),"mode":"stream"}));
 expected.push(json!({"name":format!("{skill}.read"),"mode":"once"}));
 expected.sort_by(|a,b|string(s,a,"name").cmp(string(s,b,"name")));
 assert_eq!(listed,Value::Array(expected),"{s}: GET /providers expected exactly the built-ins plus {skill}.live and {skill}.read in name order");
 assert_eq!(cli(&a,&["providers","list"]),listed,"CMD-9: providers list --json should match GET /providers");
 let input=json!({"message":word()});
 for (kind,verb,key) in [("actions","save","output"),("providers","read","data")]{
 let name=format!("{skill}.{verb}");
 let path=format!("/{kind}/{name}");
 let v=request(&a,s,"POST",&path,input.clone(),200).await;
 let got=cli(&a,&[kind,"run",&name,&input.to_string()]);
 for result in [v,got]{
 let data=if key=="output"{serde_json::from_str(result[key].as_str().unwrap_or("")).unwrap_or(Value::Null)}else{result[key].clone()};
 assert_eq!(data,input,"{s}: {path} expected echo via {key}, got {result}");
 }
 request(&a,s,"POST",&format!("/{kind}/{skill}.{}",word()),json!({}),404).await;
 }
 let file=dir.join("live.json");
 let path=file.to_str().unwrap();
 let body=json!({"type":"text","text":word()});
 std::fs::write(path,body.to_string()).unwrap();
 // API-17 returns a Slot, not just the component. Its envelope is unspecified.
 fn contains_component(value: &Value, expected: &Value) -> bool {
     value == expected || match value {
         Value::Object(fields) => fields.values().any(|v| contains_component(v, expected)),
         Value::Array(items) => items.iter().any(|v| contains_component(v, expected)),
         _ => false,
     }
 }
 let slot=get(&a,s,&format!("/refs?path={path}")).await;
 assert!(slot.is_object() && contains_component(&slot, &body),
     "{s}: GET /refs?path={path} expected Slot containing {body}, got {slot}");
 assert_eq!(cli(&a,&["refs","get",path]),slot,"{s}: expected same Slot for {path} via CLI");
 std::fs::write(path,"{}").unwrap();
 request(&a,s,"GET",&format!("/refs?path={path}"),Value::Null,422).await;
 request(&a,s,"GET","/refs",Value::Null,400).await;
 let logs=get(&a,s,"/logs").await;
 let offset=logs["offset"].as_u64().unwrap_or_else(||panic!("{s}: expected log offset, got {logs}"));
 let tail=cli(&a,&["logs","get","--offset",&offset.to_string()]);
 assert!(tail["text"].is_string()&&tail["offset"].as_u64().is_some_and(|n|n>=offset),"{s}: expected log continuation from {offset}, got {tail}");
}

/// CMD-3, SRV-3
#[tokio::test]
async fn harness_failure(){
 let a=App::server(&[],&[],&["server"]).await;
 a.write("agent/claude_mode","fail");
 for background in [false,true]{
 let body=json!({"text":word(),"history":false,"ui":false,"async":background});
 let v=request(&a,"CMD-3","POST","/commands",body.clone(),if background{202}else{500}).await;
 if !background{string("CMD-3: failed sync run",&v,"detail");continue;}
 let path=format!("/commands/{}",string("CMD-3",&v,"id"));
 assert!(support::eventually(async || get(&a,"CMD-3",&path).await["status"]=="failed").await,"CMD-3: {body} harness exit 1 expected failed, got {}",get(&a,"CMD-3",&path).await);
 string("CMD-3: failed async run",&get(&a,"CMD-3",&path).await,"error");
 }
}

/// API-13, API-15, CMD-9, SRV-3
#[tokio::test]
async fn scheduled_history(){
 let a=App::server(&[],&[],&["server"]).await;
 let name=word();
 let text=word();
 cli(&a,&["commands","run","--task",&name,&text]);
 let s="API-15";
 let task=get(&a,s,&format!("/tasks/{name}")).await;
 fields(s,&task,"name on running about runs last subtasks");
 fields(s,&task["about"],"description schedule command");
 let run=&task["runs"][0];
 fields(s,run,"session time finished preview subtasks");
 let id=string(s,run,"session");
 assert!(run["finished"]==true&&cli(&a,&["tasks","get",&name])["runs"][0]["session"]==id,"{s}: expected finished {name} {text} in {id}, got {task}");
 let list=get(&a,s,"/tasks").await;
 assert!(list.as_array().is_some_and(|rows|rows.iter().any(|r|r["name"]==name&&r["runs"]==json!([id]))),"{s}: expected task {name} listing with run {id}, got {list}");
 request(&a,"API-13","DELETE",&format!("/conversations/{id}"),Value::Null,409).await;
}

/// SRV-3, SRV-4, SRV-7, CMD-9. Run explicitly with SAAMBHA_BIN pointing at the no-default-features build.
#[tokio::test]
#[ignore = "requires a build without ui"]
async fn no_ui_binary(){
 remote::invalid(&["--connect","https://127.0.0.1:443"]).await;
 remote::ssh_invalid(&["--ssh",&word()],"SRV-3 SRV-7").await;
 let out=std::process::Command::new("ldd").arg(support::binary()).output().expect("SRV-3: need ldd to inspect headless binary");
 let libs=String::from_utf8_lossy(&out.stdout).to_lowercase();
 assert!(out.status.success()&&!["libgtk","libglib","libx11"].iter().any(|lib|libs.contains(lib)),"SRV-3: expected no GTK, GLib or X11 links, got {out:?}");
 for args in [&[][..],&["server"]]{
 let a=App::server(&[],&[],args).await;
 assert_eq!(cli(&a,&["status"])["ok"],true,"SRV-3: expected CLI status OK with {args:?}");
 for cmd in ["settings","agents","picks"]{cli(&a,&[cmd]);}
 cli(&a,&["logs","get"]);
 for cmd in ["watches","conversations","tasks","artifacts","harnesses"]{cli(&a,&[cmd,"list"]);}
 cli(&a,&["preferences","get"]);
 for cmd in ["listen","commands","waiting","speech","actions","providers","refs","open"]{rejected(&a,&[cmd,"--unknown"]);}
 }
}

/// API-11, API-12, CMD-9
#[tokio::test]
async fn steer_and_remove_waiting_messages(){
 let a=App::start("claude",&[],&[]).await;
 a.write("agent/claude_tool","");
 a.click_dot().await;
 let [first,remove,steer]=std::array::from_fn(|_|word());
 a.type_in_chat(&first).await;
 assert!(support::eventually(async || a.file("agent/claude_calls.jsonl").contains(&first)).await,
 "API-12: typed {first}, expected active turn, got {}",a.report());
 for msg in [&remove,&steer]{
    a.type_in_chat(msg).await;
    assert!(support::eventually(async || support::desktop(a.pid(),&["field",""]).await.status.success()
        && a.on_screen().await.contains(msg)).await,
        "API-12: sent {msg}, expected queued message and cleared field, got {:?}",a.on_screen().await);
 }
 let s="API-11 API-12 /status";
 assert!(support::eventually(async || get(&a,s,"/status").await["waiting"].as_array().is_some_and(|w|w.len()==2)).await,
 "{s}: typed {remove} and {steer} during {first}, expected two waiting, got {}",get(&a,s,"/status").await);
 let status=get(&a,s,"/status").await;
 let id=|msg:&str| status["waiting"].as_array().into_iter().flatten().find(|m|m["said"]==msg&&m["conversation"]==status["open"]).and_then(|m|m["id"].as_i64()).unwrap_or_else(||panic!("{s}: expected waiting ID for {msg}, got {status}")).to_string();
 let deleted=cli(&a,&["waiting","delete",&id(&remove)]);
 assert!(deleted["ok"]==true&&deleted["said"]==remove,"API-12: delete waiting {remove} expected ok and original text, got {deleted}");
 let given=cli(&a,&["waiting","steer",&id(&steer)]);
 assert_eq!(given["ok"],true,"API-12: expected steer {steer} ok, got {given}");
 std::fs::remove_file(a.path("agent/claude_tool")).unwrap();
 let combined=format!("{first}\n{steer}");
 assert!(support::eventually(async || a.history().iter().any(|e|e["said"]==steer&&e["reply"].as_str().is_some_and(|r|r.replace("[typed] ","").ends_with(&combined)))).await,
 "API-12: expected joint answer for {combined} without {remove}, got {:?}",a.history());
}
