use super::*;
use support::desktop;

const FILE:&str="state/saambha/hosts.json";
fn hostname()->String{
 fs::read_to_string("/proc/sys/kernel/hostname").expect("SRV-10: need system hostname").trim().to_owned()
}
const ADD:&str="+ Add host";
const S:&str="SRV-11: after selecting saved SSH host";
const MODEL:&str="claude-haiku-5-5";

async fn press(ui:&App, label:&str){
 assert!(eventually(async ||desktop(ui.pid(),&["press",label]).await.status.success()).await,
 "SRV-10 SRV-11 SRV-12: expected actionable {label:?}, got {:?}",ui.on_screen().await);
}

async fn state(ui:&App)->String{
 let out=desktop(ui.pid(),&["host-state"]).await;
 String::from_utf8_lossy(&out.stdout).into_owned()
}

async fn fields(ui:&App,count:usize,why:&str){
 assert!(eventually(async ||{
 let snapshot=state(ui).await;
 !snapshot.is_empty() && snapshot.lines().filter(|l|*l=="field").count()==count
 }).await,"SRV-10: {why}, expected {count} visible Host inputs, got {}",state(ui).await);
}

async fn open(ui:&App,target:&str){
 assert!(eventually(async ||state(ui).await.lines().any(|l|l==format!("text {target}"))).await,
 "SRV-10: expected active {target} in header Host button, got {}",state(ui).await);
 press(ui,"Host").await;
 shown(ui,ADD,"SRV-10: Host popover").await;
 fields(ui,0,"opening Host").await;
 let local=hostname();
 let snapshot=state(ui).await;
 assert_eq!(snapshot.lines().any(|l|l==format!("button {local}")),target==local,
 "SRV-10 SRV-12: initial target {target}, expected selectable {local} only for local launch, got {snapshot}");
}

async fn reveal(ui:&App){
 press(ui,ADD).await;
 fields(ui,4,"selected + Add host").await;
}

async fn add(ui:&App,dest:&str,name:&str,port:&str,bin:&str){
 for (key,value) in [("destination",dest),("name",name),("port",port),("bin",bin)]{
 let out=desktop(ui.pid(),&["host-field",key,value]).await;
 assert!(out.status.success(),"SRV-10: expected editable host {key} for {value:?}, got {out:?}, {:?}",ui.on_screen().await);
 }
 let buttons=support::nodes(ui).await;
 let add=buttons.iter().find(|n|n.role.contains("button")&&n.name.starts_with("Add")).unwrap_or_else(||panic!("SRV-10: expected add host button for {dest}, got {buttons:?}"));
 press(ui,&add.name).await;
}

async fn saved(ui:&App,dest:&str,present:bool){
 assert!(eventually(async ||{
 let data=ui.file(FILE);
 (data.is_empty()&&!present)||(serde_json::from_str::<Value>(&data).is_ok()&&data.contains(dest)==present)
 }).await,"SRV-10: expected {dest} present={present} in {FILE}, got {}",ui.file(FILE));
}

async fn after_save(ui:&App,name:&str){
 shown(ui,name,"SRV-10: saved host list without reopening").await;
 shown(ui,ADD,"SRV-10: returned to list after save").await;
 fields(ui,0,&format!("saved {name}")).await;
}

/// CHAT-6, SRV-10, SRV-12
#[tokio::test]
async fn offline_hosts(){
 let work=prepare_work(&[]);
 let bin=work.path().join("test-bin");
 fs::create_dir_all(&bin).unwrap();
 let reason=word();
 script(&bin.join("ssh"),&format!("#!/bin/sh\necho 'Permission denied: {reason}' >&2\nexit 255\n"));
 let ui=App::start_with_files(work,"claude",&[]).await;
 ui.click_dot().await;
 open(&ui,&hostname()).await;
 let dest=word();
 let name=word();
 let port=support::free_port().to_string();
 let binary=word();
 for (d,p) in [("",""),(&*dest,"0"),(&*dest,&*word())]{
 rejected_host(&ui,d,&name,p).await;
 saved(&ui,&dest,false).await;
 press(&ui,"Host").await; open(&ui,&hostname()).await;
 }
 reveal(&ui).await;
 add(&ui,&dest,&name,&port,&binary).await;
 saved(&ui,&dest,true).await;
 after_save(&ui,&name).await;
 let data=ui.file(FILE);
 for value in [&name,&port,&binary]{
 assert!(data.contains(value),"SRV-10: saved {dest} with {value}, missing in {data}");
 }
 let ui=ui.restart(&[("TOAST_SECONDS","30")]).await;
 ui.click_dot().await;
 open(&ui,&hostname()).await;
 shown(&ui,&name,"SRV-10: restart offline").await;
 rejected_host(&ui,&dest,&word(),"").await;
 assert_eq!(ui.file(FILE),data,"SRV-10: duplicate {dest} modified saved hosts");
 press(&ui,"Host").await;
 open(&ui,&hostname()).await;
 press(&ui,&name).await;
 shown(&ui,"Permission denied","SRV-12: SSH rejected, expected reason toast").await;
 shown(&ui,&hostname(),"SRV-12: failed switch reverted").await;
 let msg=word();
 ui.type_in_chat(&msg).await;
 answered(&ui,&msg,"SRV-12: local chat after SSH failure").await;
 open(&ui,&hostname()).await;
 let nodes=support::nodes(&ui).await;
 let remove=nodes.iter().find(|n|n.role.contains("button")&&n.name.starts_with("Remove")).unwrap_or_else(||panic!("SRV-10: expected remove for {name}, got {nodes:?}"));
 press(&ui,&remove.name).await;
 saved(&ui,&dest,false).await;
 let ui=ui.restart(&[]).await;
 ui.click_dot().await;
 open(&ui,&hostname()).await;
 let names=ui.on_screen().await;
 assert!(!names.iter().any(|n|n.contains(&name)||n.contains(&dest)),"SRV-10: removed {dest} ({name}), still listed after restart: {names:?}");
}

async fn form_labels(ui:&App)->Vec<String>{
 let out=desktop(ui.pid(),&["host-labels"]).await;
 String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect()
}

async fn rejected_host(ui:&App,d:&str,name:&str,p:&str){
 reveal(ui).await;
 let before=form_labels(ui).await;
 assert!(!before.is_empty(),"SRV-10: expected visible Host form before submitting {d:?}/{p:?}, got {:?}",ui.on_screen().await);
 add(ui,d,name,p,"").await;
 assert!(eventually(async ||{
     form_labels(ui).await.iter().any(|label| !label.trim().is_empty() && !before.contains(label))
 }).await,"SRV-10: destination {d:?} port {p:?}, expected a new inline error in Host form; labels before {before:?}, after {:?}",form_labels(ui).await);
 fields(ui,4,&format!("rejected destination {d:?} port {p:?}")).await;
}

fn history(title:&str)->Value{
 json!({"session":word(),"title":title,"said":word(),"reply":word(),"time":1700000000})
}

fn endpoint(a:&App){
 a.write("port",a.url.rsplit_once(':').unwrap().1);
 script(&a.path("saambha"),&format!("#!/bin/sh\nexec {:?} \"$@\"\n",support::binary().canonicalize().unwrap()));
}

/// SRV-10, SRV-11, SRV-12
async fn round_trip(mode:&str){
 let [before,after,dest,initial,name]=std::array::from_fn(|_|word());
 let a=App::server(&[history(&after)],&[("CLAUDE_MODEL",MODEL)],&["server"]).await;
 endpoint(&a);
 let root=a.path("");
 let _guard=Cleanup(&root);
 let first=App::server(&[history(&before)],&[],&["server"]).await;
 endpoint(&first);
 let other=first.path("");
 let _initial_guard=Cleanup(&other);
 let work=prepare_work(&[history(&before)]);
 let bin=work.path().join("test-bin");
 fs::create_dir_all(&bin).unwrap();
 script(&bin.join("ssh"),include_str!("../../support/ssh.py"));
 let target=match mode{"--connect"=>first.url.as_str(),"--ssh"=>&initial,_=>&hostname()};
 let args=if mode.is_empty(){vec![]}else{vec![mode,target]};
 let ui=App::start_with_args(work,"claude",&[("TEST_HOST",root.to_str().unwrap()),("TEST_DEST",&dest),("TEST_INITIAL",&initial),("TEST_INITIAL_ROOT",other.to_str().unwrap())],&args).await.unwrap_or_else(|e|panic!("SRV-12: expected UI for {args:?}, got {}",e.report));
 shown(&ui,"Ready","SRV-12: initial connection").await;
 ui.click_dot().await;
 shown(&ui,&before,"SRV-12: initial conversations").await;
 open(&ui,target).await;
 reveal(&ui).await;
 add(&ui,&dest,&name,"","").await;
 saved(&ui,&dest,true).await;
 after_save(&ui,&name).await;
 a.write("offline","");
 press(&ui,&name).await;
 shown(&ui,"Connecting…",S).await;
 fs::remove_file(a.path("offline")).unwrap();
 shown(&ui,&after,S).await;
 shown(&ui,&name,S).await;
 let names=ui.on_screen().await;
 assert!(!names.contains(&before)&&!live(&root,"tunnels").is_empty()&&live(&other,"tunnels").is_empty(),"{S}: expected only {after}, not {before}, tunnel to {dest} only; got {names:?}, tunnels {:?}/{:?}",live(&root,"tunnels"),live(&other,"tunnels"));
 if mode.is_empty(){pages(&ui,&a).await;}
 press(&ui,"Host").await;
 press(&ui,target).await;
 shown(&ui,"Send","SRV-11: switching clears open settings page").await;
 press(&ui,"Conversations").await;
 shown(&ui,&before,"SRV-11 SRV-12: switched back").await;
 shown(&ui,target,"SRV-11 SRV-12: restored target").await;
 assert!(eventually(async ||live(&root,"tunnels").is_empty()).await,"SRV-11: returned to {target}, orphan tunnels to {dest}: {:?}",live(&root,"tunnels"));
 let names=ui.on_screen().await;
 assert!(!names.contains(&after),"SRV-11: returned to {target}, still showing {after}: {names:?}");
}

async fn pages(ui:&App,a:&App){
 use std::io::Write;
 let [title,body,task,token]=std::array::from_fn(|_|word());
 request(a,S,"PUT",&format!("/artifacts/{}",word()),json!({"title":title,"body":{"type":"text","text":body}}),200).await;
 cli(a,&["commands","run","--task",&task,&word()]);
 press(ui,"New conversation").await;
 shown(ui,&format!("claude · {MODEL}"),S).await;
 let msg=word();
 ui.type_in_chat(&msg).await;
 answered(ui,&msg,S).await;
 let status=get(a,S,"/status").await;
 let id=string(S,&status,"open");
 let exchanges=get(a,S,&format!("/conversations/{id}/exchanges")).await;
 assert!(exchanges.to_string().contains(&msg),"{S}: sent {msg}, expected in remote {id}, got {exchanges}");
 let command=format!("sleep 60 # {}",word());
 request(a,S,"POST","/watches",json!({"conversation":id,"command":command}),200).await;
 let stop=format!("Stop watching {command}");
 shown(ui,&stop,S).await;
 press(ui,&stop).await;
 assert!(eventually(async ||get(a,S,"/watches").await==json!([])).await,
 "{S}: stopped {command}, expected no remote watches, got {}",get(a,S,"/watches").await);
 press(ui,"Artifacts").await;
 shown(ui,&title,S).await;
 ui.pick(&title).await;
 shown(ui,&body,S).await;
 press(ui,"Tasks").await;
 shown(ui,&task,S).await;
 press(ui,"Settings").await;
 shown(ui,"Harnesses & models",S).await;
 shown(ui,MODEL,S).await;
 let mut log=fs::OpenOptions::new().create(true).append(true).open(a.path("saambha.log")).unwrap();
 writeln!(log,"{token}").unwrap();
 press(ui,"Logs").await;
 let logs=async || String::from_utf8_lossy(&desktop(ui.pid(),&["log-text"]).await.stdout).into_owned();
 assert!(eventually(async ||logs().await.contains(&token)).await,"{S}: expected remote log {token}, got {}",logs().await);
}

/// SRV-10, SRV-11
#[tokio::test]
async fn local_switch(){round_trip("").await;}

/// SRV-11, SRV-12
#[tokio::test]
async fn connect_switch(){round_trip("--connect").await;}

/// SRV-11, SRV-12
#[tokio::test]
async fn ssh_switch(){round_trip("--ssh").await;}
