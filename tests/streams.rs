use super::*;
use std::{fs,io::Write,process::Stdio,time::Duration};
use tokio::{io::{AsyncBufReadExt,BufReader,Lines},process::{Child,ChildStdout},time::timeout};

struct Feed(String,reqwest::Response,Vec<u8>);
impl Feed {
async fn connect(s:&str,path:&str,r:reqwest::RequestBuilder)->Self{
 let label=format!("{s} SRV-3 {path}");
 let res=timeout(Duration::from_secs(6),r.send()).await.unwrap_or_else(|_|panic!("{label}: no SSE headers")).unwrap_or_else(|e|panic!("{label}: expected SSE: {e}"));
 let h=res.headers();
 assert!(res.status()==200 && h.get("content-type").is_some_and(|v|v.as_bytes().starts_with(b"text/event-stream")) && h.get("cache-control").is_some_and(|v|v=="no-cache"),"{label}: expected 200 text/event-stream no-cache, got {res:?}");
 Self(label,res,vec![])
}
async fn next(&mut self,event:&str)->Value{
 self.next_within(event,Duration::from_secs(6)).await
}
async fn next_within(&mut self,event:&str,limit:Duration)->Value{
 let label=self.0.clone();
 timeout(limit,async{
 let mut name=String::new();
 let mut data=vec![];
 loop{
 if let Some(i)=self.2.iter().position(|b|*b==10){
 let bytes=self.2.drain(..=i).collect::<Vec<_>>();
 let line=String::from_utf8_lossy(&bytes);
 let line=line.trim_end_matches(['\r','\n']);
 if line.starts_with(':') && event==":"{return Value::Null}
 if let Some(v)=line.strip_prefix("event:"){name=v.trim_start().into()}
 if let Some(v)=line.strip_prefix("data:"){data.push(v.trim_start().to_owned())}
 if line.is_empty()&&!data.is_empty(){
 assert_eq!(name,event,"{label}: expected {event}, got {name} {data:?}");
 return serde_json::from_str(&data.join("\n")).unwrap_or_else(|_|panic!("{label}: expected JSON {event}, got {data:?}"))
 }
 }else{
 match self.1.chunk().await{
 Ok(Some(b))=>self.2.extend(b),
 other=>panic!("{label}: expected {event}, got {other:?}")
 }
 }
 }
 }).await.unwrap_or_else(|_|panic!("{label}: timed out after {limit:?} awaiting {event}, pending {:?}",self.2))
}
}
struct Pipe(String,Child,Lines<BufReader<ChildStdout>>);
impl Pipe{
fn new(a:&App,args:&[&str])->Self{
 let mut child=tokio::process::Command::from(a.cli_command(args,&[],None)).kill_on_drop(true).stdout(Stdio::piped()).spawn().unwrap();
 let lines=BufReader::new(child.stdout.take().unwrap()).lines();
 Self(format!("CMD-9 SRV-3 {args:?}"),child,lines)
}
async fn expect(&mut self,v:&Value){
 let got=timeout(Duration::from_secs(6),self.2.next_line()).await;
 assert!(matches!(&got,Ok(Ok(Some(line))) if serde_json::from_str::<Value>(line).ok().as_ref()==Some(v) || v.as_str()==Some(line.as_str())),"{} expected live line {v}, got {got:?}",self.0)
}
}

fn status_shape(source:&str,v:&Value){
 let s=format!("API-11 API-18 {source}");
 fields(&s,v,"ok open new_picks listening speaking model_cold working drafts running waiting unsteerable watching titled artifacts refreshed changes branch_failures");
 let check=|key:&str,valid:bool|assert!(valid,"{s}: expected API-11 {key} shape, got {v}");
 let integer=|n:&Value|n.is_i64()||n.is_u64();
 check("ok",v["ok"]==true);
 for key in ["open","model_cold"]{check(key,v[key].is_null()||v[key].is_string());}
 for key in ["listening","speaking"]{check(key,v[key].is_boolean());}
 for key in ["titled","artifacts","changes","branch_failures"]{check(key,integer(&v[key]));}
 for key in ["harness","model","effort"]{check(key,v["new_picks"][key].is_string());}
 check("working",v["working"].as_array().is_some_and(|rows|rows.iter().all(|row|
     row["conversation"].is_string() && row["task"].is_string() &&
     row["steps"].as_array().is_some_and(|steps|steps.iter().all(|step|
         step["note"].is_boolean() && step["what"].is_string() && step["done"].is_boolean())))));
 check("drafts",v["drafts"].as_object().is_some_and(|map|map.values().all(|d|
     d.get("component").is_some() && d["saved"].is_boolean())));
 check("running",v["running"].as_array().is_some_and(|ids|ids.iter().all(Value::is_string)));
 check("waiting",v["waiting"].as_array().is_some_and(|rows|rows.iter().all(|row|
     integer(&row["id"]) && row["conversation"].is_string() && row["said"].is_string() && row["given"].is_boolean())));
 check("unsteerable",v["unsteerable"].as_object().is_some_and(|map|map.values().all(Value::is_string)));
 check("watching",v["watching"].as_array().is_some_and(|rows|rows.iter().all(|row|
     integer(&row["id"]) && row["conversation"].is_string() && row["command"].is_string())));
 check("refreshed",v["refreshed"].as_object().is_some_and(|map|map.values().all(integer)));
}

/// API-11 API-18 API-2 CMD-9 SRV-3
#[tokio::test]
async fn events(){
 let id=word();
 let a=App::server(&[json!({"session":id,"time":1700000000,"said":word(),"reply":word()})],&[],&["server"]).await;
 let c=a.device(HERE);
 let remote=a.device(LAN);
 let r=remote.http.get(format!("{}/events",remote.url)).send().await.unwrap();
 assert_eq!(r.status(),403,"API-2 API-18 remote /events expected forbidden got {r:?}");
 let s="API-11 API-18";
 let mut f=Feed::connect(s,"/events",c.http.get(format!("{}/events",c.url))).await;
 let mut p=Pipe::new(&a,&["events"]);
 let mut j=Pipe::new(&a,&["events","--json"]);
 for open in [false,true]{
 if open{cli(&a,&["open",&id]);}
 let v=get(&a,s,"/status").await;
 status_shape("GET /status",&v);
 if !open{
 assert_eq!(f.next("status").await,v,"{s}: expected initial /status");
 p.expect(&v).await;
 j.expect(&v).await;
 continue;
 }
 // Each subscriber may see a different subset of intermediate snapshots.
 let deadline=tokio::time::Instant::now()+Duration::from_secs(6);
 for source in [None,Some(&mut p),Some(&mut j)]{
 let label=source.as_ref().map_or_else(||f.0.clone(),|pipe|pipe.0.clone());
 let mut last=Value::Null;
 let mut source=source;
 loop{
 let got=tokio::time::timeout_at(deadline,async{
 let Some(pipe)=source.as_mut() else{return f.next("status").await};
 match pipe.2.next_line().await{
 Ok(Some(line))=>serde_json::from_str(&line).unwrap_or_else(|_|panic!("{label}: open {id} expected status JSON, got {line:?}")),
 other=>panic!("{label}: open {id} expected {v}, got {other:?}")
 }
 }).await.unwrap_or_else(|_|panic!("{label}: open {id} expected convergence to {v}, last snapshot {last}"));
 status_shape(&format!("{label} open {id}"),&got);
 if got==v{break}
 last=got;
 }
 }
 }
 // API-18: allow one extra second for scheduling the server and test on shared CI.
 let idle_limit=Duration::from_secs(20);
 let scheduling_slack=Duration::from_secs(1);
 f.next_within(":",idle_limit+scheduling_slack).await;
}

/// API-20 CMD-9 SRV-3
#[tokio::test]
async fn refs(){
 let a=App::server(&[],&[],&["server"]).await;
 let s="API-20";
 let dir=a.path("skills");
 fs::create_dir_all(&dir).unwrap();
 let file=dir.join(format!("{}.json",word()));
 let path=file.to_str().unwrap();
 let link=dir.join(word());
 std::os::unix::fs::symlink(a.path("agent"),&link).unwrap();
 for suffix in [String::new(),format!("?path={}/missing",link.display()),format!("?path={}",a.path("cert.pem").display())]{
 request(&a,s,"GET",&format!("/refs/stream{suffix}"),Value::Null,400).await;
 }
 let c=a.device(HERE);
 let mut f=Feed::connect(s,path,c.http.get(format!("{}/refs/stream?path={path}",c.url))).await;
 let mut p=Pipe::new(&a,&["refs","stream",path]);
 let mut j=Pipe::new(&a,&["refs","stream",path,"--json"]);
 let err=f.next("error").await;
 string(s,&err,"detail");
 p.expect(&err).await;j.expect(&err).await;
 for step in ["create","replace","remove","recreate","invalid"]{
 let tmp=dir.join(word());
 if step=="remove"{fs::remove_file(path).unwrap()}else{
 let body=if step=="invalid"{json!({})}else{json!({"type":"text","text":word()})};
 fs::write(&tmp,body.to_string()).unwrap();fs::rename(tmp,path).unwrap();
 }
 let v=if matches!(step,"remove"|"invalid"){
 let err=f.next("error").await;string(s,&err,"detail");err
 }else{
 let slot=get(&a,s,&format!("/refs?path={path}")).await;
 assert_eq!(f.next("ref").await,slot,"{s} {step} {path} expected GET /refs Slot");slot
 };
 p.expect(&v).await;j.expect(&v).await;
 }
}

/// API-21 CMD-9 SRV-3
#[tokio::test]
async fn logs(){
 let s="API-21";
 let a=App::server(&[],&[],&["server"]).await;
 request(&a,s,"GET","/logs/stream?offset=-1",Value::Null,400).await;
 rejected(&a,&["logs","stream","--offset","bad"]);
 let file=a.path("saambha.log");
 let mut log=fs::OpenOptions::new().create(true).append(true).open(&file).unwrap();
 let start=log.metadata().unwrap().len();
 let token=word();
 writeln!(log,"{token}").unwrap();
 let c=a.device(HERE);
 let url=format!("{}/logs/stream",c.url);
 let mut backlog=Feed::connect(s,&url,c.http.get(&url)).await;
 // Connecting can itself append an access log. Compare each reader at its own offset.
 let initial=backlog.next("log").await;
 let tail=get(&a,s,"/logs").await;
 let text=string(s,&initial,"text");
 assert!(text.contains(&token)&&string(s,&tail,"text").starts_with(text)&&initial["offset"]==text.len(),"{s} backlog after {token}: {initial} expected prefix of {tail}");
 let offset=start.to_string();
 let out=a.cli(&["logs","get","--offset",&offset],&[],None);
 let disk=fs::read(&file).unwrap();
 let tail=disk.get(start as usize..).unwrap_or_default();
 assert!(out.status.success() && out.stdout.starts_with(format!("{token}\n").as_bytes()) && tail.starts_with(&out.stdout),
     "CMD-9 logs get from {start} expected contiguous prefix of {:?} starting with {token}, got {out:?}",String::from_utf8_lossy(tail));
 let mut f=Feed::connect(s,&url,c.http.get(format!("{url}?offset={start}"))).await;
 let mut p=Pipe::new(&a,&["logs","stream","--offset",&offset]);
 let mut j=Pipe::new(&a,&["logs","stream","--offset",&offset,"--json"]);
 let mut cursors=[start as usize;3];
 for step in ["initial","append","rotate","again"]{
 let line=if step=="initial"{token.clone()}else{word()};
 if step=="rotate"{
 cursors.fill(0);
 fs::rename(&file,a.path("old")).unwrap();
 fs::write(&file,format!("{line}\n")).unwrap();
 log=fs::OpenOptions::new().append(true).open(&file).unwrap();
 }else if step!="initial"{writeln!(log,"{line}").unwrap();}
 let disk=a.file("saambha.log");
 for (reader,pos) in cursors.iter_mut().enumerate(){
 while *pos<disk.len(){
 let label=format!("API-21 CMD-9 {step} {line} reader {reader} from {pos}");
 if reader==2{
 let raw=disk[*pos..].lines().next().unwrap();
 p.expect(&json!(raw)).await;
 *pos+=raw.len()+1;
 continue;
 }
 let got=if reader==0{f.next("log").await}else{
 let result=timeout(Duration::from_secs(6),j.2.next_line()).await;
 match &result{
 Ok(Ok(Some(raw)))=>serde_json::from_str(raw).unwrap_or_else(|_|panic!("{label} expected JSON got {raw}")),
 _=>panic!("{label} expected live log JSON got {result:?}")
 }
 };
 let chunk=string(&label,&got,"text");
 let end=*pos+chunk.len();
 let disk=a.file("saambha.log");
 assert!(disk.get(*pos..end)==Some(chunk)&&got["offset"]==end,"{label} expected contiguous log up to {end} in {disk:?}, got {got}");
 *pos=end;
 }
 }
 }
}

/// API-19 CMD-9 SRV-3
#[tokio::test]
async fn providers(){
 let s="API-19";
 let work=support::prepare_work(&[]);
 let skill=word();
 let dir=work.path().join("skills").join(&skill);
 fs::create_dir_all(&dir).unwrap();
 fs::write(dir.join("SKILL.md"),format!("---\nname: {skill}\ndescription: Echo\ndata:\n  read: {{run: [python3, echo.py], stream: false}}\n  live: {{run: [python3, echo.py, live], stream: true}}\n---\nEcho.")).unwrap();
 fs::write(dir.join("echo.py"),r#"import sys,json
v=json.load(sys.stdin)
if v.get("fail"):
 sys.exit("provider failed")
if v.get("hold"):
 import os,subprocess,time
 child=subprocess.Popen(["sleep","20"])
 print(json.dumps([os.getpid(),child.pid]),flush=True)
 for _ in range(200):
  time.sleep(.1)
  print(1,flush=True)
print(json.dumps(v), flush=True)
if len(sys.argv)>1:
 print(42,flush=True)
 print("invalid",flush=True)
"#).unwrap();
 let a=App::server_with_files(work,&[],&["server"]).await;
 let c=a.device(HERE);
 request(&a,s,"POST",&format!("/providers/{skill}.{}/stream",word()),json!({}),404).await;
 rejected(&a,&["providers","stream",&format!("{skill}.missing")]);
 let input=json!({"token":word()});
 for verb in ["read","live"]{
 let name=format!("{skill}.{verb}");
 let url=format!("{}/providers/{name}/stream",c.url);
 let bad=c.http.post(&url).header("content-type","application/json").body("{").send().await.unwrap();
 assert_eq!(bad.status(),422,"{s}: {url} malformed JSON expected 422 got {bad:?}");
 let live=verb=="live";
 let body=if live{input.clone()}else{json!({})};
 let req=c.http.post(&url);
 let mut f=Feed::connect(s,&url,if live{req.json(&body)}else{req}).await;
 let first=json!({"data":body});
 assert_eq!(f.next("data").await,first,"{s} {url} echo {body}");
 if live{
 assert_eq!(f.next("data").await,json!({"data":42}),"{s} {url} second output 42");
 string(s,&f.next("error").await,"detail");
 }
 let eof=timeout(Duration::from_secs(5),f.1.chunk()).await;
 assert!(matches!(eof,Ok(Ok(None)))&&f.2.is_empty(),"{s} {url} expected EOF after exit got {eof:?} {:?}",f.2);
 let file=dir.join("args.json");
 fs::write(&file,input.to_string()).unwrap();
 for arg in [input.to_string(),format!("@{}",file.display())]{
 let mut args=vec!["providers","stream",&name];
 if live{args.push(&arg);}
 if arg.starts_with('@'){args.push("--json");}
 let mut p=Pipe::new(&a,&args);
 p.expect(&first).await;
 if live{
 p.expect(&json!({"data":42})).await;
 let got=timeout(Duration::from_secs(5),p.2.next_line()).await;
 assert!(matches!(&got,Ok(Ok(Some(line))) if serde_json::from_str::<Value>(line).is_ok_and(|v|v["detail"].is_string())),"CMD-9 {args:?}: invalid output expected detail got {got:?}");
 }
 let exit=timeout(Duration::from_secs(5),p.1.wait()).await;
 assert!(matches!(exit,Ok(Ok(_))),"CMD-9 {args:?} expected exit at EOF got {exit:?}");
 }
 }

 let url=format!("{}/providers/{skill}.live/stream",c.url);
 let mut failed=Feed::connect(s,&url,c.http.post(&url).json(&json!({"fail":true}))).await;
 string("API-19 provider exit 1",&failed.next("error").await,"detail");
 let mut held=Feed::connect(s,&url,c.http.post(&url).json(&json!({"hold":true}))).await;
 let first=held.next("data").await;
 let pids=first["data"].as_array().filter(|v|v.len()==2&&v.iter().all(Value::is_u64))
 .unwrap_or_else(|| panic!("{s} {url} expected provider and child PIDs got {first}"));
 drop(held);
 assert!(support::eventually(async ||pids.iter().all(|pid|{
 fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true,|stat|stat.contains(") Z "))
 })).await,"{s} {url} disconnect expected provider and child {pids:?} stopped");
}
