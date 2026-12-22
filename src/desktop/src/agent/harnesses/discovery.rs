use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::Agent;
use crate::agent::model::ollama::Ollama;

/// The models a harness can be switched to.
pub enum Models {
    #[cfg(test)]
    Listed(Vec<String>),
    /// Every model Ollama has installed; the one switched from is unloaded.
    Local(Arc<dyn Ollama>),
    /// What `agy models` (this command) lists, without the effort each name ends in, as agy takes that
    /// apart.
    Agy(Vec<String>),
    /// What `codex app-server` returns from `model/list`.
    Codex(String),
    /// What `claude -p --input-format stream-json --output-format stream-json --verbose` returns from `initialize`.
    Claude(String),
}

#[derive(Default)]
pub(super) struct Discovery {
    /// What the CLIs listed, as listing takes them seconds.
    listed: Mutex<HashMap<&'static str, Vec<String>>>,
}

impl Discovery {
    pub(super) async fn models_of(&self, agent: &Agent) -> Vec<String> {
        match &agent.models {
            #[cfg(test)]
            Models::Listed(models) => models.clone(),
            Models::Local(ollama) => match ollama.installed_models().await {
                Ok(models) => models,
                Err(e) => {
                    log::warn!("Can't list Ollama's models: {e}");
                    Vec::new()
                }
            },
            Models::Agy(command) => self.cached(agent.name, agy_models(command)).await,
            Models::Codex(binary) => self.cached(agent.name, codex_models(binary)).await,
            Models::Claude(binary) => self.cached(agent.name, claude_models(binary)).await,
        }
    }

    async fn cached(&self, name: &'static str, discover: impl Future<Output = Vec<String>>) -> Vec<String> {
        if let Some(models) = self.listed.lock().unwrap().get(name) {
            return models.clone();
        }
        let models = discover.await;
        if !models.is_empty() {
            self.listed.lock().unwrap().insert(name, models.clone());
        }
        models
    }
}

/// The models `agy models` ([command]) lists, as "<model>\t<description>" lines, each name without its
/// effort.
async fn agy_models(command: &[String]) -> Vec<String> {
    let run = tokio::time::timeout(std::time::Duration::from_secs(30), tokio::process::Command::new(&command[0]).args(&command[1..]).output()).await;
    let output = match run {
        Ok(Ok(output)) if output.status.success() => output.stdout,
        failed => {
            log::warn!("Can't list agy's models: {failed:?}");
            return Vec::new();
        }
    };
    let mut models: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&output).lines() {
        let Some((id, _)) = line.split_once('\t') else { continue };
        let model = ["-low", "-medium", "-high", "-xhigh", "-max"].iter().find_map(|effort| id.strip_suffix(effort)).unwrap_or(id);
        if !models.iter().any(|m| m == model) {
            models.push(model.to_string());
        }
    }
    models
}

/// The models `codex app-server` reports from `model/list`.
async fn codex_models(binary: &str) -> Vec<String> {
    let run = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let child = tokio::process::Command::new(binary)
            .arg("app-server")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("can't run {binary} app-server: {e}"))?;
        let mut server = crate::agent::codex::app_server::AppServer::start(child).await?;
        let result = server.request("model/list", serde_json::json!({})).await?;
        Ok::<Vec<String>, String>(result["data"].as_array().into_iter().flatten()
            .filter_map(|m| m["id"].as_str().map(String::from))
            .collect())
    }).await;
    match run {
        Ok(Ok(models)) => models,
        Ok(Err(e)) => {
            log::warn!("Can't list Codex's models: {e}");
            Vec::new()
        }
        Err(_) => {
            log::warn!("Can't list Codex's models: timed out");
            Vec::new()
        }
    }
}

/// The models `claude` reports from its stream-json `initialize` control request.
async fn claude_models(binary: &str) -> Vec<String> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let run = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let mut child = tokio::process::Command::new(binary)
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("can't run {binary}: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let mut stdout = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
        let req = "{\"type\":\"control_request\",\"request_id\":\"1\",\"request\":{\"subtype\":\"initialize\"}}\n";
        stdin.write_all(req.as_bytes()).await.map_err(|e| format!("can't write to {binary}: {e}"))?;
        stdin.flush().await.map_err(|e| format!("can't flush {binary}: {e}"))?;
        while let Some(line) = stdout.next_line().await.map_err(|e| format!("can't read {binary}: {e}"))? {
            let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            if msg["type"] != "control_response" || msg["response"]["request_id"] != "1" {
                continue;
            }
            if msg["response"]["subtype"] == "error" {
                return Err(msg["response"]["error"].as_str().unwrap_or("initialize failed").to_string());
            }
            return Ok(msg["response"]["response"]["models"].as_array().into_iter().flatten()
                .filter_map(|m| m["value"].as_str().map(String::from))
                .collect());
        }
        Err(format!("{binary} exited before answering initialize"))
    }).await;
    match run {
        Ok(Ok(models)) => models,
        Ok(Err(e)) => {
            log::warn!("Can't list Claude's models: {e}");
            Vec::new()
        }
        Err(_) => {
            log::warn!("Can't list Claude's models: timed out");
            Vec::new()
        }
    }
}
