use super::*;
use tokio::time::{sleep,Duration,Instant};

/// COMP-19, COMP-15
#[tokio::test]
async fn flash_fades() { check(true).await; }
/// COMP-19
#[tokio::test]
async fn flash_without_animation() { check(false).await; }
fn distance(a:&Value,b:&Value)->i64 {
    (0..3).map(|i|(a[i].as_i64().unwrap()-b[i].as_i64().unwrap()).abs()).sum()
}

async fn check(animate:bool){
    let session=word();
    let work=support::prepare_work(&[json!({"session":session,"time":1700000000,"said":word(),"reply":word()})]);
    let gtk=work.path().join(".config/gtk-4.0");
    std::fs::create_dir_all(&gtk).unwrap();
    std::fs::write(gtk.join("settings.ini"),format!("[Settings]\ngtk-enable-animations={animate}\n")).unwrap();
    let app=App::start_with_files(work,"claude",&[("OPEN_CONVERSATION",&session)]).await;
    act(&app,&["click","Artifacts"]).await;
    let [slug,a,b,c,d]=std::array::from_fn(|_|word());
    let cols=[word(),word(),word(),word(),word()];
    let old=json!([[a,-1204.5,-305,1.001,11],[b,null,22,20,11],[c,30,70,12,11],[word(),55,15,25,11]]);
    let new=json!([[a,-1203.5,-306,1.002,22],[b,100,null,{"value":25,"format":{"prefix":"€"}},11],[d,31,69,33,11],[c,30,70,12,11]]);
    let mut doc=json!({"title":word(),"body":{"type":"table","columns":[cols[0],
        {"name":cols[1],"format":{}},{"name":cols[2],"format":{"suffix":"%","decimals":2}},
        {"name":cols[3],"format":{"prefix":"$","decimals":2}},
        {"name":cols[4],"format":{}}],"rows":old}});
    for i in 1..=3 {doc["body"]["columns"][i]["flash"]=json!(true);}
    if !animate {doc["body"]["columns"][4]["flash"]=json!(false);}
    put(&app,&slug,&doc,200).await;
    // Establish version controls before measuring table geometry.
    put(&app,&slug,&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    screen(&app,"COMP-19 initial table",&[&a,&b,&c],&[]).await;
    sleep(Duration::from_millis(350)).await;
    let why=format!("COMP-19: {doc} -> {new}, animations={animate}");
    let shot=|mode:&str,args:&[String]|{
        let mut cmd=std::process::Command::new("python3");
        cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"),"/support/screen.py")).arg(app.pid().to_string()).arg(mode).arg(app.work.path().join("flash.png")).args(args);
        app.apply_display_env(&mut cmd);
        let out=cmd.output().unwrap();
        assert!(out.status.success(),"{why}: expected visible {mode}, got {out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let grid=shot("table",&cols);
    let cells=grid["rows"].as_array().into_iter().flatten().skip(1).flat_map(|r|r["cells"].as_array().unwrap()).collect::<Vec<_>>();
    assert_eq!(cells.len(),20,"{why}: expected 20 body cells, got {grid}");
    for cell in &cells {
        assert!(distance(&cell["background"],&cells[0]["background"])<8,"{why}: expected no initial flash, got {grid}");
    }
    let edges=json!(cells.iter().map(|c|&c["edges"]).collect::<Vec<_>>()).to_string();
    let sample=||shot("cells",std::slice::from_ref(&edges));
    let base=sample();
    doc["body"]["rows"]=new;
    put(&app,&slug,&doc,200).await;
    let mut start=Instant::now();
    sleep(Duration::from_millis(65)).await;
    let first=sample();
    let strength=|s:&Value,i:usize|distance(&s[i][0],&base[i][0]);
    let verify=|s:&Value,green:usize,red:usize|{
        for i in 0..20 {
            let bg=&s[i][0];
            let expected=if i==green || (i==3 && green==1){"green"}else if i==red || (i==3 && red==1){"red"}else{"plain"};
            let ok=match expected {
                "green"=>strength(s,i)>8 && bg[1].as_i64()>bg[2].as_i64() && bg[1].as_i64()>bg[0].as_i64(),
                "red"=>strength(s,i)>8 && bg[0].as_i64()>bg[1].as_i64() && bg[0].as_i64()>bg[2].as_i64(),
                _=>strength(s,i)<8
            };
            assert!(ok,"{why}: expected {expected} cell {i} (zero-based row major), got {bg} from {}",base[i][0]);
        }
    };
    verify(&first,1,2);
    // Reverse immediately, before waiting to observe any fade.
    let active=if animate {
        doc["body"]["rows"][0]=old[0].clone();
        put(&app,&slug,&doc,200).await;
        start=Instant::now();
        sleep(Duration::from_millis(65)).await;
        let reversed=sample();
        verify(&reversed,2,1);
        reversed
    }else{first};
    let deadline=start+Duration::from_secs(1);
    let mut pending=vec![1,2,3];
    while !pending.is_empty() && Instant::now()<deadline {
        let frame=sample();
        pending.retain(|&i|{
            let (early,later)=(strength(&active,i),strength(&frame,i));
            if animate {
                assert!(later>0,"{why}: cell {i} vanished without a partial fade; RGB distance {early} -> 0");
                later>=early
            } else {
                assert!(later==early || later==0,
                    "{why}: expected constant colour until cleared, cell {i} RGB distance {early} -> {later}");
                later!=0
            }
        });
    }
    assert!(!animate || pending.is_empty(),"{why}: no partial fade observed within one second for cells {pending:?}");
    tokio::time::sleep_until(start+Duration::from_millis(1010)).await;
    let end=sample();
    screen(&app,&why,&[&d,if animate {"-305.00%"}else{"-306.00%"}],&[]).await;
    for i in [1,2,3] {
        assert!(strength(&end,i)<8,"{why}: expected cell {i} clear after one second, got {} vs {}",end[i],base[i]);
        assert!(distance(&end[i][1],&active[i][1])<20 && end[i][2]==active[i][2],
            "{why}: expected identical opaque ink position and unchanged colour in cell {i}, flashing {} vs settled {}",active[i],end[i]);
    }
}
