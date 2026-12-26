use super::*;
use tokio::time::{sleep,Duration};

async fn selected(app:&App,label:&str)->String {
    let out=desktop(app.pid(),&["selected-text",label]).await;
    assert!(out.status.success() && !out.stdout.is_empty(),"COMP-15: expected selection in {label}, got {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// COMP-15
#[tokio::test]
async fn moving_rows_preserve_selection(){
    let app=open().await;
    let [slug,key,old,new,removed]=std::array::from_fn(|_|word());
    let label=word().repeat(4);
    let mut doc=json!({"title":word(),"body":{"type":"table","columns":[word(),word(),word()],
        "rows":[[key,label,old],[removed,word(),word()]]}});
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    act(&app,&["drag-name",&label,"0.02","0.45"]).await;
    let before=selected(&app,&label).await;
    let added=word();
    doc["body"]["rows"]=json!([[added,word(),word()],[key,label,new]]);
    put(&app,&slug,&doc,200).await;
    screen(&app,&format!("COMP-15: {doc}"),&[&added,&new,&label],&[&old,&removed]).await;
    assert_eq!(selected(&app,&label).await,before,"COMP-15: moved {key} after {added}, expected unchanged selection");
}

/// ART-2, ART-7, ART-11, ART-12, ART-13
#[tokio::test]
async fn streaming_updates(){
    let [skill,slug,first,next,last,other]=std::array::from_fn(|_|word());
    let app=scripted(&skill,r#"
import subprocess,os
child=subprocess.Popen(["sleep","60"])
with (root/"runs").open("a") as f: print(json.dumps([args,os.getpid(),child.pid]),file=f)
print(json.dumps(args["q"]),flush=True)
while not (root/"release").exists(): time.sleep(.01)
print()
print("broken",flush=True)
while not (root/"burst").exists(): time.sleep(.01)
for i in range(500): print(json.dumps(str(i)))
print(json.dumps((root/"burst").read_text()),flush=True)
child.terminate()
child.wait()
sys.exit(0)
"#).await;
    let doc=json!({"title":word(),"data":{"feed":{"stream":format!("{skill}.read"),"with":{"q":"$query","tags":[true,2]}}},
        "body":{"type":"stack","children":[{"type":"input","id":"query","value":first},
        {"type":"text","text":"Result $feed"}]}});
    let did=format!("ART-11..13: {doc}");
    put(&app,&slug,&doc,200).await;
    refresh(&app,&slug,200).await;
    act(&app,&["pick",title(&doc)]).await;
    let result=|s:&str|format!("Result {s}");
    screen(&app,&did,&[&result(&first)],&[]).await;
    let runs=||app.file("runs").lines().filter_map(|l|serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>();
    let stopped=|r:&Value|[1,2].iter().all(|&i: &usize|r[i].as_i64().is_some_and(|pid|!support::running(pid as i32)));
    refresh(&app,&slug,200).await;
    act(&app,&["type",&next,&first]).await;
    screen(&app,&did,&[&result(&next)],&[&result(&first)]).await;
    let r=runs();
    assert!(r.len()==2 && r[0][0]==json!({"q":first,"tags":[true,2]}) && r[1][0]["q"]==next,
        "{did}; expected only initial and edited {next} runs despite refresh; got {r:?}");
    assert!(eventually(async ||stopped(&r[0])).await,"{did}; edit must stop both processes, still running: {}",r[0]);
    fs::write(app.path("release"),"").unwrap();
    sleep(Duration::from_millis(400)).await;
    screen(&app,&did,&[&result(&next)],&[]).await;
    fs::write(app.path("burst"),&last).unwrap();
    screen(&app,&did,&[&result(&last)],&[&result(&next)]).await;
    sleep(Duration::from_millis(1300)).await;
    assert_eq!(runs(),r,"{did}; clean exit must not restart");
    fs::write(app.path("burst"),&other).unwrap();
    refresh(&app,&slug,200).await;
    screen(&app,&did,&[&result(&other)],&[&result(&last)]).await;
}

/// ART-11, ART-13
#[tokio::test]
async fn retry_and_stop(){
    let [skill,slug,initial,error,recovered]=std::array::from_fn(|_|word());
    let app=scripted(&skill,r#"
import os
with (root/"times").open("a") as f: print(time.monotonic(),file=f)
n=len((root/"times").read_text().splitlines())
if args!={}: sys.exit(2)
if n==1: print(json.dumps((root/"initial").read_text()))
if n<=2:
    print("detail",file=sys.stderr)
    sys.exit((root/"error").read_text())
(root/"pid").write_text(str(os.getpid()))
print(json.dumps((root/"recovered").read_text()),flush=True)
time.sleep(60)
"#).await;
    for (k,v) in [("initial",&initial),("error",&error),("recovered",&recovered)] {fs::write(app.path(k),v).unwrap();}
    let doc=json!({"title":word(),"data":{"feed":{"stream":format!("{skill}.read")}},"body":{"type":"text","text":"$feed"}});
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    let did=format!("ART-11 ART-13: {doc}");
    assert!(eventually(async || {let names=app.on_screen().await; names.contains(&initial) && names.iter().any(|s|s.contains(&error))}).await,"{did}; expected {initial} with stderr {error}, saw {:?}",app.on_screen().await);
    screen(&app,&did,&[&recovered],&[&error,&initial]).await;
    assert!(!app.on_screen().await.iter().any(|s|s.contains(&error)),"{did}; stale error {error} after recovery to {recovered}");
    let times=app.file("times").lines().filter_map(|s|s.parse::<f64>().ok()).collect::<Vec<_>>();
    assert!(times.len()==3 && (0.85..1.9).contains(&(times[1]-times[0])) && (1.85..3.5).contains(&(times[2]-times[1])),"{did}; expected retries after 1s then 2s, got {times:?}");
    let pid=app.file("pid").parse().unwrap();
    app.device(HERE).delete(&format!("/artifacts/{slug}")).await;
    assert!(eventually(async ||!support::running(pid)).await,"{did}; after deletion stream pid {pid} still running");
}

async fn chart(app:&App,name:&str,expected:&str){
    let read=async ||String::from_utf8_lossy(&desktop(app.pid(),&["description-of",name]).await.stdout).into_owned();
    assert!(eventually(async ||read().await.lines().any(|s|s.replace(" ms","ms")==expected)).await,
        "COMP-16 COMP-18: chart {name} expected {expected}, got {:?}; screen {:?}",read().await,app.on_screen().await);
}

/// COMP-16, COMP-17, COMP-18
#[tokio::test]
async fn chart_data(){
    let app=open().await;
    let [slug,name,a,b]=std::array::from_fn(|_|word());
    let mut doc=json!({"title":word(),"data":{"samples":{"value":[9,null,-2,4,null]}},
        "body":{"type":"stack","children":[{"type":"chart","title":name,"unit":"ms","kind":"bar",
        "labels":["A","B","C","D","E"],"series":[{"name":a,"values":"$samples"},{"name":b,"values":[null,null,null,null,null]}]}]}});
    for bad in [json!({"kind":"pie"}),json!({"series":[]}),json!({"series":[{"name":a,"values":[1]}]}),
        json!({"series":[{"name":"","values":[1,2,3,4,5]}]})] {
        let mut invalid=doc.clone();
        for (k,v) in bad.as_object().unwrap(){invalid["body"]["children"][0][k]=v.clone();}
        put(&app,&slug,&invalid,422).await;
    }
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    chart(&app,&name,&format!("{a}: latest 4ms, low -2ms, high 9ms; {b}: no data")).await;
    let height=async ||support::nodes(&app).await.into_iter().filter(|n|n.name==name && n.shown()).map(|n|n.at[3]).max();
    assert!(eventually(async ||height().await.is_some()).await,"COMP-17: expected visible chart {name}, got {:?}",support::nodes(&app).await);
    let before=height().await;
    doc["data"]["samples"]["value"]=json!([null,null,null,null,null]);
    put(&app,&slug,&doc,200).await;
    chart(&app,&name,&format!("{a}: no data; {b}: no data")).await;
    assert_eq!(height().await,before,"COMP-17: chart {name} should keep fixed height after all values become null");
}

/// COMP-16, COMP-18
#[tokio::test]
async fn reply_chart(){
    let session=word();
    let a=word();
    let body=json!({"type":"chart","labels":[word(),word()],"series":[{"name":a,"values":[7,1]}]});
    let app=App::start("claude",&[("OPEN_CONVERSATION",&session)],&[json!({"session":session,"time":1700000000,"said":word(),"reply":word(),"details":body.to_string()})]).await;
    chart(&app,"Chart",&format!("{a}: latest 1, low 1, high 7")).await;
}

/// COMP-16, COMP-18
#[tokio::test]
async fn chart_description_rounds_to_six_significant_digits(){
    let app=open().await;
    let [slug,name,a,b]=std::array::from_fn(|_|word());
    let doc=json!({"title":word(),"body":{"type":"chart","title":name,
        "labels":[word(),word(),word()],"series":[
            {"name":a,"values":[-0.0012345678,1234567.8,199.785316]},
            {"name":b,"values":[0,1200000.2,12.340049]}
        ]}});
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    let expected=format!("{a}: latest 199.785, low -0.00123457, high 1234568; {b}: latest 12.34, low 0, high 1200000");
    let read=async ||String::from_utf8_lossy(&desktop(app.pid(),&["description-of",&name]).await.stdout).into_owned();
    assert!(eventually(async ||read().await.lines().any(|s|s==expected)).await,
        "COMP-16 COMP-18: sent {doc}; expected six significant digits without fractional trailing zeros, whole parts in full: {expected}; got {:?}",read().await);
}
