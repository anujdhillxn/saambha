use super::*;

/// COMP-20 COMP-21, COMP-10, COMP-16
#[tokio::test]
async fn formatted_columns_from_data() {
    let app=open().await;
    let cols=[word(),word(),word(),word()];
    let key=word();
    let doc=json!({"title":word(),"body":{"type":"table","columns":"$head","rows":"$values"},
        "data":{"head":{"value":[{"name":cols[0]},
            {"name":cols[1],"format":{"signed":true}},
            {"name":cols[2],"format":{"prefix":"£","decimals":2,"signed":true}},
            {"name":cols[3],"format":{"suffix":"%","decimals":2}}]},
        "values":{"value":[[format!("**{key}**"),1234567.8,0.126,0.95],
            [7345,-199.785316,{"value":-1204.5,"format":{"prefix":"$"}},-234.567],
            [word(),0,{"value":133,"format":{"prefix":"ILS "}},0],
            [word(),null,{"value":null,"format":{"prefix":"¥"}},null]]}}});
    put(&app,&word(),&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    let why=format!("COMP-20 COMP-21: {doc}");
    screen(&app,&why,&[&key,"7345","+1,234,568","-199.785","0","+£0.13","-$1,204.50",
        "+ILS 133.00","0.95%","-234.57%","0.00%","–"],&[&format!("**{key}**")]).await;
    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    let mut cmd=std::process::Command::new("python3");
    cmd.arg(concat!(env!("CARGO_MANIFEST_DIR"),"/support/screen.py")).arg(app.pid().to_string())
        .arg("aligned").arg(app.work.path().join("formatted.png")).args(cols);
    app.apply_display_env(&mut cmd);
    let out=cmd.output().unwrap();
    assert!(out.status.success(),"{why}: expected visible table, got {out:?}");
    let grid:Value=serde_json::from_slice(&out.stdout).unwrap();
    for col in 1..=3 {
        let mut gaps=vec![];
        for row in 0..5 {
            let cell=&grid["rows"][row]["cells"][col];
            let (Some(edge),Some(ink))=(cell["edges"][2].as_i64(),cell["text"][2].as_i64()) else {
                panic!("{why}: expected heading or value at ({row},{col}), got {grid}");
            };
            gaps.push(edge-ink);
        }
        assert!(gaps.iter().max().unwrap()-gaps.iter().min().unwrap()<=5,
            "{why}: expected right-aligned heading and values in column {col}; right gaps in pixels {gaps:?}");
    }
}

/// COMP-20, COMP-21
#[tokio::test]
async fn precision_signs_and_separators() {
    let app=open().await;
    let unit=word();
    let doc=json!({"title":word(),"body":{"type":"table","columns":[word(),
        {"name":word(),"format":{}},
        {"name":word(),"format":{"signed":true,"decimals":2,"prefix":"$"}},
        {"name":word(),"format":{"separator":"::","suffix":unit,"decimals":0}}],
        "rows":[[word(),1234567.8,-0.001,1234567.8],
            [word(),199.785316,0.001,{"value":12345,"format":{"separator":"","decimals":10}}],
            [word(),null,{"value":1234.5,"format":{"signed":false}},-1234.8],
            [word(),42,1204.5,0]]}});
    put(&app,&word(),&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    screen(&app,&format!("COMP-20 COMP-21: {doc}"),&["1,234,568","199.785","–","$0.00","$1,234.50",
        "+$1,204.50",&format!("1::234::568{unit}"),&format!("12345.0000000000{unit}"),
        &format!("-1::235{unit}")],&["-$0.00","+$0.00"]).await;
}

/// COMP-20, COMP-21
#[tokio::test]
async fn compact_before_suffix() {
    let app=open().await;
    let doc=json!({"title":word(),"body":{"type":"table","columns":[word(),
        {"name":word(),"format":{"compact":true}},
        {"name":word(),"format":{"compact":true,"signed":true,"prefix":"€","suffix":"x","decimals":2}}],
        "rows":[[word(),1234567,1200],[word(),-4567,-3214000000_i64],
            [word(),2346000000_i64,{"value":1234567,"format":{"decimals":4}}],
            [word(),5432000000000_i64,{"value":4500,"format":{"compact":false}}]]}});
    put(&app,&word(),&doc,200).await;
    act(&app,&["pick",title(&doc)]).await;
    screen(&app,&format!("COMP-20 COMP-21: {doc}"),&["1.23M","-4.57K","2.35B","5.43T",
        "+€1.20Kx","-€3.21Bx","+€1.2346Mx","+€4,500.00x"],&[]).await;
}

/// COMP-19, COMP-20, COMP-21
#[tokio::test]
async fn invalid_formats_and_cells() {
    let app=App::start("claude",&[],&[]).await;
    let name=word();
    for (column,cell) in [
        (json!({"name":name,"flash":true}),json!(word())),
        (json!({"name":name,"format":"number"}),json!(5)),
        (json!({"name":name,"format":{"type":"money"}}),json!(5)),
        (json!({"name":name,"format":{"decimals":-1}}),json!(5)),
        (json!({"name":name,"format":{"decimals":11}}),json!(5)),
        (json!({"name":name,"format":{"decimals":1.5}}),json!(5)),
        (json!({"name":name,"format":{}}),json!("12")),
        (json!({"name":name,"format":{}}),json!({"value":1,"format":{(word()):true}})),
        (json!({"name":name,"format":{}}),json!({"value":"4","format":{}})),
        (json!({"name":name,"format":{}}),json!({"value":4})),
        (json!(name),json!(true)),
    ] {
        let doc=json!({"title":word(),"body":{"type":"table","columns":[word(),column],"rows":[[word(),cell]]}});
        let c=app.device(HERE);
        let (code,got)=c.send(c.http.put(format!("{}/artifacts/{}",app.url,word())).json(&doc)).await;
        assert_eq!(code,422,"COMP-19 COMP-20 COMP-21: PUT {doc}; expected invalid table (422), got {code} {got}");
    }
}
