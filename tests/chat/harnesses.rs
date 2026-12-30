use super::*;
use notes::activity;

struct Feed {
    harness: &'static str,
    index: usize,
    sse: Option<tokio::sync::mpsc::UnboundedSender<Value>>,
}

impl Feed {
    fn emit(&mut self, app: &App, value: Value) {
        if let Some(tx) = &self.sse {
            assert!(tx.send(value.clone()).is_ok(),"CHAT-33, CHAT-34: builtin closed stream before {value}");
        } else {
            self.index += 1;
            app.write("pending",&value.to_string());
            std::fs::rename(app.path("pending"),app.path(&format!("chunk{}",self.index))).unwrap();
        }
    }

    fn text(&mut self, app:&App, id:&str, prefix:&str, delta:&str, done:bool) {
        let full = format!("{prefix}{delta}");
        let value = match self.harness {
            "codex" => {
                self.emit(app,json!({"method":"item/agentMessage/delta","params":{"itemId":id,"delta":delta}}));
                if !done { return }
                json!({"method":"item/completed","params":{"item":{"id":id,"type":"agentMessage","text":full,"phase":if id=="answer" {"final_answer"} else {"commentary"}}}})
            }
            "claude" => {
                if prefix.is_empty() {
                    self.emit(app,json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}));
                }
                self.emit(app,json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":delta}}}));
                if !done {return}
                self.emit(app,json!({"type":"stream_event","event":{"type":"content_block_stop","index":0}}));
                json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":full}]}})
            }
            _ => json!({"index":0,"delta":{"content":delta},"finish_reason":null}),
        };
        self.emit(app,value);
    }

    fn tool(&mut self,app:&App,model:&Model,command:&str) {
        match self.harness {
            "codex" => for (kind,status) in [("item/started","inProgress"),("item/completed","completed")] {
                self.emit(app,json!({"method":kind,"params":{"item":{"type":"commandExecution","id":command,"command":command,"status":status}}}));
            },
            "claude" => {
                self.emit(app,json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tool","name":"Bash","input":{"command":command}}]}}));
                self.emit(app,json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool","content":"ok"}]}}));
            }
            _ => {
                let tools: Vec<_> = model.requests().into_iter()
                    .flat_map(|(_,body)|body["tools"].as_array().cloned().unwrap_or_default())
                    .map(|t|t["function"].clone()).collect();
                let shell=tools.iter().find(|t|t["parameters"]["properties"]["command"]["type"]=="string")
                    .unwrap_or_else(||panic!("CHAT-34: expected builtin to offer a shell for {command}; got {tools:?}"));
                let args=json!({"command":command});
                self.emit(app,json!({"index":0,"delta":{"tool_calls":[{"index":0,"id":"tool","type":"function","function":{"name":shell["name"],"arguments":args.to_string()}}]},"finish_reason":null}));
                self.emit(app,json!({"index":0,"delta":{},"finish_reason":"tool_calls"}));
                self.sse=Some(model.stream());
            }
        }
    }
}

async fn exercise(harness:&'static str) {
    let model=Model::start(Answer::Fail).await;
    let mut feed=Feed{harness,index:0,sse:(harness=="builtin").then(||model.stream())};
    let work=support::prepare_work(&[]);
    let bin=work.path().join("stream");
    let mut env=vec![("OLLAMA_URL",model.url.as_str())];
    let name=format!("{}:latest",word());
    if harness=="builtin" {
        model.install(std::slice::from_ref(&name));
        model.context(&name,Context { num_ctx: Some(100_000), ..Default::default() });
        env.push(("BUILTIN_MODEL",&name));
    } else {
        // Keep login and model discovery from the paired fake. Isolate its CLI logs too.
        let fake=std::fs::read_to_string(support::fake(harness)).unwrap()
            .replacen("set -euo pipefail", "set -euo pipefail\ncd \"$HOME\"", 1);
        let (start,tail)=if harness=="codex" {
            let (head,rest)=fake.split_once("if [ -f codex_turn_rollout ];").unwrap();
            (head,format!(";;\nthread/resume){}",rest.split_once("thread/resume)").unwrap().1))
        } else if let Some((start,_))=fake.rsplit_once("\n    turn\ndone") {
            (start,"break\ndone".to_string())
        } else {
            (fake.split_once("reply=$(mktemp)").unwrap().0,String::new())
        };
        let driver=r#"
if [[ -z "${thread:-}" ]]; then echo '{"type":"system","subtype":"init"}'; fi
for ((i=1; ; i++)); do
    f="$HOME/chunk$i"
    until [[ -f "$f" ]]; do sleep .03; done
    jq -c --arg s "${new:-}" --arg t "${thread:-}" --arg turn "${turn:-}" '
        if .method then .params += {threadId:$t,turnId:$turn} | if .params.turn then .params.turn.id=$turn else . end
        elif .type=="result" then .session_id=$s else . end' "$f"
    if jq -e '.type=="result" or .method=="turn/completed"' "$f" >/dev/null; then break; fi
done
"#;
        std::fs::write(&bin,format!("{start}{driver}{tail}")).unwrap();
        std::fs::set_permissions(&bin,std::fs::Permissions::from_mode(0o755)).unwrap();
        env.push((if harness=="claude" {"CLAUDE_BIN"} else {"CODEX_BIN"},bin.to_str().unwrap()));
    }
    let app=App::start_with_files(work,harness,&env).await;
    let here=app.device(HERE);
    let request=tokio::spawn(async move {here.post("/commands",Some(json!({"text":word()}))).await});
    let note=format!("Checking {}",word());
    let more=format!(" for {}",word());
    let grown=format!("{note}{more}");
    feed.text(&app,"note","",&note,false);
    app.click_dot().await;
    activity(&app,&format!("{harness} first prose delta"),&[&note],&[]).await;
    feed.text(&app,"note",&note,&more,false);
    activity(&app,&format!("{harness} second prose delta"),&[&grown],&[]).await;
    feed.text(&app,"note",&grown,".",true);
    let tool=word();
    feed.tool(&app,&model,&format!("echo {tool}"));
    activity(&app,&format!("{harness} prose then echo"),&[&grown,&tool],&[]).await;
    let between=format!("Found {}",word());
    feed.text(&app,"between","",&between,true);
    activity(&app,&format!("{harness} prose, echo, prose"),&[&grown,&tool,&between],&[]).await;
    let second=word();
    feed.tool(&app,&model,&format!("echo {second}"));
    let ordered=[&*grown,&tool,&between,&second];
    activity(&app,&format!("{harness} note between echo steps"),&ordered,&[]).await;
    let say=word();
    let first=word();
    let last=word();
    let prefix=format!(r#"{{"say":"{say}"#);
    feed.text(&app,"answer","",&prefix,false);
    activity(&app,&format!("{harness} {prefix}"),&[&say],&[]).await;
    let (middle,end)=if harness=="codex" {
        (format!(r#"","reply":{{"type":"fields","fields":[{{"name":"Status","value":"{first}"#),format!(r#" {last}"}}]}},"next":"","branch":""}}"#))
    } else {
        (format!(r#"","reply":{{"type":"text","text":"{first}"#),format!(r#" {last}"}}}}"#))
    };
    feed.text(&app,"answer",&prefix,&middle,false);
    let partial=format!("{prefix}{middle}");
    activity(&app,&format!("{harness} {partial}"),&[&first],&[&say]).await;
    activity(&app,&format!("{harness} tools alongside draft"),&ordered,&[&say]).await;
    assert!(app.spoken().is_empty() && !json!(app.history()).to_string().contains(&say),"CHAT-33: {harness} before validation of {partial}, expected no speech or saved answer; got {:?} {:?}",app.spoken(),app.history());
    feed.text(&app,"answer",&partial,&end,true);
    let answer=format!("{partial}{end}");
    let finish=match harness {
        "claude"=>json!({"type":"result","subtype":"success","result":answer,"is_error":false}),
        "codex"=>json!({"method":"turn/completed","params":{"turn":{"status":"completed"}}}),
        _=>json!({"index":0,"delta":{},"finish_reason":"stop"}),
    };
    feed.emit(&app,finish);
    drop(feed);
    let response=request.await.unwrap();
    assert!(response.0==StatusCode::OK && response.1["text"]==say,
        "CHAT-33: {harness} sent {answer}; expected 200 with validated text {say}, got {response:?}");
    let visible=format!("{first} {last}");
    activity(&app,&format!("{harness} validated {answer}, response {response:?}"),&[&visible],&[&note,&between,&tool,&second,"Thinking"]).await;
    assert!(app.on_screen().await.join("\n").matches(&first).count()==1,"CHAT-33: {harness} validated {answer}; expected partial {first} replaced, saw {:?}",app.on_screen().await);
    assert!(eventually(async || app.spoken().trim()==say && app.history().iter().any(|e|e["reply"]==say) && !app.history().iter().any(|e|["said","reply"].iter().any(|k|[&note,&between].iter().any(|s|e[*k].to_string().contains(*s))))).await,
        "CHAT-33, CHAT-34: {harness} note {note}, validated {answer}; expected only final speech and saved message, got {:?} {:?}",app.spoken(),app.history());
}

/// CHAT-33, CHAT-34, CHAT-5
#[tokio::test]
async fn live_claude(){exercise("claude").await}

/// CHAT-33, CHAT-34, CHAT-5
#[tokio::test]
async fn live_codex(){exercise("codex").await}

/// CHAT-33, CHAT-34, CHAT-5
#[tokio::test]
async fn live_builtin(){exercise("builtin").await}
