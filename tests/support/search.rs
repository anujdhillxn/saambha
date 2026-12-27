use crate::support::{App,desktop,eventually,nodes};

pub async fn action(app:&App,args:&[&str]) {
    assert!(eventually(async ||desktop(app.pid(),args).await.status.success()).await,
        "CHAT-35: expected {args:?} available; saw {:?}",app.on_screen().await);
}

pub async fn rows(app:&App,did:&str,yes:&[&str],no:&[&str]) {
    assert!(eventually(async || {
        let tree=nodes(app).await;
        let has=|s:&&str|tree.iter().any(|n|n.name==*s && tree.iter().any(|r|r.role=="list item" && r.holds(n)));
        yes.iter().all(has) && !no.iter().any(has)
            && app.on_screen().await.iter().any(|s|s=="No matching conversations")==yes.is_empty()
    }).await,"CHAT-35: {did}; expected rows {yes:?}, excluded {no:?}, empty message iff no matches; saw {:?}",nodes(app).await);
}
