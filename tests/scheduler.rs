use super::*;
use support::{HISTORY_DATABASE,eventually};
use std::time::{SystemTime, UNIX_EPOCH};

const S:&str="API-15 TASK-7 TASK-8 TASK-9 TASK-10 CMD-9";
const KEYS:&str="name on running about schedule prompt exec agent cwd catch_up next_run_at runs last subtasks";
fn now()->f64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() }

/// TASK-7, TASK-8, TASK-10, API-15
async fn validate_and_reschedule(a:&App){
 let n=format!("{}-7",word());
 let path=format!("/tasks/{n}");
 let base=json!({"name":n,"schedule":"@every 13m","prompt":word()});
 for bad in [json!({"name":"Bad_Name"}),json!({"prompt":""}),json!({"exec":"true"}),json!({"cwd":"/"}),json!({"agent":word()}),json!({"prompt":null}),json!({"prompt":null,"exec":""}),json!({"prompt":null,"exec":"true","agent":word()})]{
 let mut body=base.clone();
 body.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
 request(a,S,"POST","/tasks",body,400).await;
 }
 let start=now();
 let t=request(a,S,"POST","/tasks",base.clone(),200).await;
 fields(S,&t,KEYS);
 assert!(t["name"]==n && t["on"]==true && t["catch_up"]==true && t["about"]["command"]==base["prompt"] && t["about"]["schedule"]=="Every 13 minutes" && t["next_run_at"].as_f64().is_some_and(|v|(start+779.0..=now()+781.0).contains(&v)), "{S}: {base} expected enabled catch-up and next in 13 minutes, got {t}");
 request(a,S,"POST","/tasks",base,409).await;
 for bad in ["@every 0s","@every 1d","60 * * * *","0 24 * * *","* * * *","* * * * 8","*/0 * * * *"]{
 request(a,S,"PATCH",&path,json!({"schedule":bad}),400).await;
 request(a,S,"POST","/tasks",json!({"name":word(),"exec":"true","schedule":bad}),400).await;
 }
 assert_eq!(get(a,S,&path).await,t,"{S}: invalid edits should leave {n} intact");
 for (expr,label) in [("@hourly","Hourly"),("@daily",""),("@weekly",""),("17 4 * * *","Daily at 04:17"),("*/7 1-12/2 * jan-dec mon,wed-fri",""),("0 0 * * 7",""),("0 0 * * 0",""),("@every 2h","Every 2 hours")]{
 let t=request(a,S,"PATCH",&path,json!({"schedule":expr}),200).await;
 let next=t["next_run_at"].as_f64().unwrap_or_default();
 assert!(t["schedule"]==expr && next>now()-1. && (label.is_empty()||t["about"]["schedule"]==label),"{S}: {path} expected {expr} with future slot and label {label:?} if specified, got {t}");
 if expr=="@hourly" {
    // Cron uses local time, including zones with fractional-hour UTC offsets.
    let local=std::process::Command::new("date").args(["-d",&format!("@{next}"),"+%M:%S"]).output()
        .unwrap_or_else(|e|panic!("{S}: cannot read local time for {expr} slot {next}: {e}"));
    assert!(local.stdout==b"00:00\n" && next.fract()==0. && next<=now()+3600.,
        "{S}: {expr} expected next local hour boundary, got {t}, local minutes and seconds {local:?}");
 }
 }
 request(a,S,"DELETE",&path,Value::Null,200).await;

 let seconds = 4_294_967_296_u64;
 let body = json!({"name":n, "on":true, "schedule":format!("@every {seconds}s"), "prompt":word()});
 let earliest = now().floor() + seconds as f64;
 let task = request(a, "TASK-8", "POST", "/tasks", body.clone(), 200).await;
 let latest = now().ceil() + seconds as f64;
 assert!(
     task["on"] == true && task["next_run_at"].as_f64().is_some_and(|at| (earliest..=latest).contains(&at)),
     "TASK-8: POST /tasks {body} expected enabled task with next_run_at in {earliest}..={latest}, got {task}"
 );
 request(a,S,"DELETE",&path,Value::Null,200).await;
}

/// TASK-7, TASK-8, TASK-9, TASK-10, API-15, CMD-9
#[tokio::test]
async fn standalone_task_lifecycle(){
 let a=App::server(&[],&[],&["server"]).await;
 validate_and_reschedule(&a).await;
 let a=cli_and_http_share_prompt_runs(a).await;
 server_schedules_prompt_and_links_exec_cli(&a).await;
}

async fn cli_and_http_share_prompt_runs(a:App)->App{
 let [n,p,d]=std::array::from_fn(|_|word());
 let path=format!("/tasks/{n}");
 let t=cli(&a,&["tasks","add",&n,"--schedule","@daily","--exec","true","--cwd","/","--description",&d,"--on","false","--catch-up","false"]);
 assert_eq!(t,get(&a,S,&path).await,"{S}: add {n} expected HTTPS detail");
 assert!(t["cwd"]=="/" && t["on"]==false && t["catch_up"]==false && t["next_run_at"].is_null() && t["about"]["description"]==d,"{S}: expected paused {n} in / without catch-up, description {d}; got {t}");
 let t=cli(&a,&["tasks","set",&n,"--prompt",&p,"--schedule","@every 2h"]);
 assert!(t["prompt"]==p && t["exec"].is_null() && t["cwd"].is_null() && t["schedule"]=="@every 2h" && t["about"]["description"]==d,"{S}: set {n} prompt {p}, expected no exec/cwd and retained {d}; got {t}");
 assert_eq!(cli(&a,&["tasks","run",&n]),json!({"ok":true}),"{S}: run paused {n}");
 assert!(eventually(async || get(&a,S,&path).await["runs"][0]["finished"]==true).await,"{S}: expected finished {n} prompt {p}, got {}",get(&a,S,&path).await);
 let t=cli(&a,&["tasks","get",&n]);
 let session=&t["runs"][0]["session"];
 let list=cli(&a,&["tasks","list"]);
 fields(S,&list[0],KEYS);
 assert!(session.is_string() && list[0]["runs"]==json!([session]) && t["runs"][0]["preview"].as_str().is_some_and(|v|v.contains(&p)),"{S}: expected {n} run with {p} preview and listing session, got {t} {list}");
 let db=rusqlite::Connection::open(a.path(HISTORY_DATABASE)).unwrap();
 let links=|| db.query_row("SELECT count(*) FROM task_runs WHERE task_name=?1 AND session=?2",
    rusqlite::params![n,session.as_str().unwrap()],|row|row.get::<_,i64>(0));
 let before=links();
 assert!(matches!(before,Ok(1)),"{S}: expected stored {n} link to {session}, got {before:?}");
 let a=App::server_with_files(a.stop(),&[],&["server"]).await;
 assert_eq!(get(&a,S,&path).await,t,"{S}: expected persisted paused {n} and run");
 assert_eq!(cli(&a,&["tasks","delete",&n]),json!({"ok":true}),"{S}: delete {n}");
 request(&a,S,"GET",&path,Value::Null,404).await;
 request(&a,S,"DELETE",&path,Value::Null,404).await;
 let after=links();
 assert!(matches!(after,Ok(0)),"{S}: expected deleted {n} link to {session}, got {after:?}");
 let history=a.history();
 assert!(history.iter().any(|r|r["session"]==*session),"{S}: deleted {n}, expected retained {session}, got {history:?}");
 rejected(&a,&["tasks","delete",&n]);
 rejected(&a,&["tasks","add",&n,"--schedule","@daily"]);
 a
}

/// TASK-7, TASK-8, TASK-9, TASK-10, API-15
#[tokio::test]
async fn scheduled_exec_skips_busy_slots(){
 let a=App::start("claude",&[],&[]).await;
 let n=word();
 let path=format!("/tasks/{n}");
 let run=format!("{path}/run");
 let cmd=r#"echo "$SAAMBHA_PORT $SAAMBHA_DATABASE" >> starts; for i in $(seq 1 200); do test -f release && break; sleep .1; done; echo done >> ends; exit 7"#;
 let cwd=a.path("");
 let input=json!({"name":n,"schedule":"@every 1s","exec":cmd,"cwd":cwd});
 let t=request(&a,S,"POST","/tasks",input.clone(),200).await;
 let line=format!("{} {}\n",a.url.rsplit(':').next().unwrap(),a.path(HISTORY_DATABASE).display());
 assert!(eventually(async || a.file("starts")==line).await,"{S}: {input} expected scheduled child writing {line:?}, got {:?}",a.file("starts"));
 request(&a,S,"POST",&run,Value::Null,409).await;
 let busy=get(&a,S,&path).await;
 assert!(busy["running"]==true && busy["about"]["command"]==cmd,"{S}: {input} expected running exec, got {busy}");
 assert!(eventually(async || get(&a,S,&path).await["next_run_at"].as_f64()>busy["next_run_at"].as_f64()).await,"{S}: {t} expected slot advanced while busy, got {}",get(&a,S,&path).await);
 let off=request(&a,S,"PATCH",&path,json!({"on":false}),200).await;
 assert!(off["next_run_at"].is_null() && off["running"]==true,"{S}: disabled busy {n}, expected no next slot without cancellation, got {off}");
 a.write("release","yes");
 assert!(eventually(async || a.file("ends")=="done\n" && get(&a,S,&path).await["running"]==false).await,"{S}: {n} expected one completion after disabling; got {:?}",a.file("ends"));
 tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
 assert_eq!(a.file("starts"),line,"{S}: {n} expected no overlap or disabled firings");
 let before=now();
 let on=request(&a,S,"PATCH",&path,json!({"on":true,"schedule":"@every 1h"}),200).await;
 let after=now();
 let expected=before.floor()+3600.0..=after+3600.0;
 assert!(on["next_run_at"].as_f64().is_some_and(|v|expected.contains(&v)),"{S}: enabled {n} expected hourly slot in {expected:?}, got {on}");
 assert_eq!(request(&a,S,"POST",&run,Value::Null,200).await,json!({"ok":true}),"{S}: trigger {n}");
 assert!(eventually(async || a.file("starts")==line.repeat(2)).await,"{S}: expected second {n} start, got {:?}",a.file("starts"));
 assert_eq!(get(&a,S,&path).await["next_run_at"],on["next_run_at"],"{S}: triggering {n} should not shift next slot");
 assert!(eventually(async || get(&a,S,&path).await["running"]==false).await,"{S}: expected {n} stopped after nonzero exit, got {}",get(&a,S,&path).await);
 assert_eq!(request(&a,S,"DELETE",&path,Value::Null,200).await,json!({"ok":true}),"{S}: delete {n}");
}

/// HIST-1, TASK-7, TASK-9, API-15
#[tokio::test]
async fn overdue_on_server_start(){
 let work=support::prepare_work(&[]);
 let path=work.path().join(HISTORY_DATABASE);
 support::seed_history(&path,&[]);
 let names=[word(),word()];
 // Four hours and ten minutes overdue: the fifth interval is the first future slot.
 let overdue=now().floor()-15000.0;
 let expected=overdue+5.0*3600.0;
 let db=rusqlite::Connection::open(&path).unwrap();
 for (catch,n) in names.iter().enumerate(){
 db.execute("INSERT INTO tasks(name,schedule,exec,catch_up,next_run_at,created_at,updated_at) VALUES (?1,'@every 1h',?2,?3,?4,1,1)",rusqlite::params![n,format!("echo {n} >> \"$HOME/fired\""),catch,overdue]).unwrap();
 }
 drop(db);
 let a=App::server_with_files(work,&[],&["server"]).await;
 for (catch,n) in names.iter().enumerate() {
 let url=format!("/tasks/{n}");
 assert!(eventually(async || get(&a,S,&url).await["next_run_at"].as_f64()==Some(expected)).await,"{S}: {n} catch_up={catch} overdue since {overdue} expected hourly slot {expected}, got {}",get(&a,S,&url).await);
 }
 assert!(eventually(async || !a.file("fired").is_empty()).await,"{S}: overdue {names:?} expected catch-up for second, got no output");
 let a=App::server_with_files(a.stop(),&[],&["server"]).await;
 tokio::time::sleep(std::time::Duration::from_secs(1)).await;
 assert_eq!(a.file("fired"),format!("{}\n",names[1]),"{S}: overdue {names:?} expected only catch-up enabled task once across restarts");
}

/// TASK-7, TASK-9, TASK-10, API-15
async fn server_schedules_prompt_and_links_exec_cli(a:&App){
 let [n,p,q]=std::array::from_fn(|_|word());
 let path=format!("/tasks/{n}");
 request(a,S,"POST","/tasks",json!({"name":n,"schedule":"@every 2s","prompt":p}),200).await;
 assert!(eventually(async || get(a,S,&path).await["runs"][0]["finished"]==true).await,
    "{S}: expected timed prompt {n} {p}, got {}",get(a,S,&path).await);
 request(a,S,"PATCH",&path,json!({"on":false}),200).await;
 assert!(eventually(async || get(a,S,&path).await["running"]==false).await,
    "{S}: expected {n} settled after disable, got {}",get(a,S,&path).await);
 let cmd=format!("'{}' commands run --task {n} {q}",support::binary().canonicalize().unwrap().display());
 let t=request(a,S,"PATCH",&path,json!({"exec":cmd}),200).await;
 assert!(t["prompt"].is_null() && t["agent"].is_null() && t["exec"]==cmd && t["on"]==false,
    "{S}: switched {n} to {cmd} expected paused with no prompt or agent, got {t}");
 request(a,S,"POST",&format!("{path}/run"),Value::Null,200).await;
 for text in [&p,&q] {
    assert!(eventually(async || get(a,S,&path).await["runs"].as_array().is_some_and(|runs|
        runs.iter().any(|r|r["finished"]==true && r["preview"].as_str().is_some_and(|v|v.contains(text))))).await,
        "{S}: scheduled {p} then triggered {cmd}, expected linked run for {text}, got {}",get(a,S,&path).await);
 }
}
