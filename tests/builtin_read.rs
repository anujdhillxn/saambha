mod support;

use serde_json::{Value, json};
use support::{App, HERE, word, mcp::base64, model::{Answer, Model, Step}};

async fn ask(app: &App, model: &Model) -> Vec<Value> {
    let from = model.requests().len();
    let body = json!({"text":word(), "raw":true, "history":false,"tools":["read"]});
    let (status, reply)=app.device(HERE).post("/commands", Some(body.clone())).await;
    assert_eq!(status, 200, "CHAT-43: POST /commands {body} on builtin expected 200, got {status} {reply}");
    model.requests().into_iter().skip(from).map(|(_, b)| b).collect()
}

/// CHAT-43: use the advertised read argument and inspect the very next model request.
#[tokio::test]
async fn read_recognises_images_by_header_and_keeps_text_as_text() {
    let model = Model::start(Answer::Text(word())).await;
    let app = App::start("builtin", &[("OLLAMA_URL", &model.url), ("BUILTIN_MODEL", &word())], &[]).await;
    let probe = ask(&app, &model).await;
    let read = probe.iter().flat_map(|b|b["tools"].as_array().into_iter().flatten())
        .map(|t|&t["function"]).find(|f|f["name"] == "read")
        .unwrap_or_else(||panic!("CHAT-43: expected builtin to offer read, got {probe:?}"));
    let desc = read["description"].as_str().unwrap_or_default().to_lowercase();
    assert!(desc.contains("text") && desc.contains("image"), "CHAT-43: expected read description to mention text and images, got {read}");
    let params = &read["parameters"];
    let arg = params["properties"].as_object().and_then(|props|props.keys().find(|k|k.to_lowercase().contains("path")))
        .map(String::as_str).or_else(||params["required"][0].as_str())
        .unwrap_or_else(||panic!("CHAT-43: expected a file argument for read, got {read}"));
    let text = word();
    for (kind, bytes) in [
        ("png", include_bytes!("read/png").as_slice()),
        ("jpeg", include_bytes!("read/jpeg")),
        ("gif", include_bytes!("read/gif")),
        ("webp", include_bytes!("read/webp")),
        ("text", text.as_bytes())
    ] {
        let ext = if kind == "text" {"png"} else {"txt"};
        let path = app.path(&format!("{}.{ext}", word()));
        std::fs::write(&path, bytes).unwrap();
        let args = json!({(arg):path});
        model.script(&[Step::Call("read".into(), args.clone()), Step::Say(word())]);
        let requests = ask(&app, &model).await;
        let given = format!("CHAT-43: builtin read {args} containing {kind}");
        let messages = requests.iter().find_map(|b|b["messages"].as_array().filter(|ms|ms.iter().any(|m|m["role"] == "tool")))
            .unwrap_or_else(||panic!("{given}: expected tool result sent to model, got {requests:?}"));
        let result = &messages.iter().rev().find(|m|m["role"] == "tool").unwrap()["content"];
        let mut images = messages.iter().flat_map(|m|m["content"].as_array().into_iter().flatten())
            .filter(|p|p["type"] == "image_url").map(|p|&p["image_url"]["url"]);
        if kind == "text" {
            assert!(result.to_string().contains(&text) && images.next().is_none(), "{given}: expected text {text:?} without image, got {messages:?}");
        } else {
            let uri = format!("data:image/{kind};base64,{}", base64(bytes));
            assert!(images.any(|url|url == &uri), "{given}: expected image_url {uri}, got {messages:?}");
            let note = result.as_str().or_else(||result[0]["text"].as_str()).unwrap_or_default();
            assert!(!note.trim().is_empty() && !note.contains(['�', '\0']) && !note.contains(&base64(bytes)),
                "{given}: expected non-empty text note without binary data or base64 image payload, got {result}");
        }
    }
}
