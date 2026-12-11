//! An agent's role, from <repo>/.saambha/agents/<name>/AGENT.md: its frontmatter says what it gets, its
//! body is its prompt. Everything it isn't given, it doesn't have; it works on the repo it's in.
//!
//! ---
//! name: saambha-code
//! description: Implements a spec change in Saambha's code and its unit tests
//! harness: claude
//! model: opus                          (optional: the harness's own otherwise)
//! tools: Read, Edit, Write, Bash, Grep, Glob
//! credentials: claude                  (the logins it may use)
//! network: on                          (on or off)
//! writes: desktop, android, agent      (the repo's paths it may change: folders or files)
//! reads: specs                         (and those it may only read; the rest aren't in its copy)
//! watches: saambha-test                (other agents whose work it may read: their state and workspaces)
//! cpus: 4                              (optional limits)
//! memory: 8G
//! time: 2h
//! ---
//! You implement changes to match the specs...

use std::time::Duration;

use crate::agent::sandbox::Limits;
use crate::frontmatter::{self, field};

#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub name: String,
    pub description: String,
    pub harness: String,
    pub model: Option<String>,
    pub tools: Vec<String>,
    pub credentials: Vec<String>,
    pub network: bool,
    pub writes: Vec<String>,
    pub reads: Vec<String>,
    pub watches: Vec<String>,
    pub limits: Limits,
    pub time: Option<Duration>,
    pub prompt: String,
}

impl Definition {
    /// The repo's paths it can see: those it writes, then those it only reads.
    pub fn sees(&self) -> Vec<String> {
        self.writes.iter().chain(&self.reads).cloned().collect()
    }
}

pub fn parse(text: &str) -> Result<Definition, String> {
    let (fields, body) = frontmatter::parse(text).ok_or("it doesn't start with --- frontmatter")?;
    let known = ["name", "description", "harness", "model", "tools", "credentials", "network", "writes", "reads", "watches", "cpus", "memory", "time"];
    if let Some((key, _)) = fields.iter().find(|(key, _)| !known.contains(&key.as_str())) {
        return Err(format!("unknown field {key:?}"));
    }
    let needed = |key: &str| field(&fields, key).filter(|v| !v.is_empty()).map(String::from).ok_or(format!("{key} is missing"));
    let list = |key: &str| field(&fields, key).map_or(Vec::new(), |v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect::<Vec<_>>());
    let paths = |key: &str| {
        let paths: Vec<String> = list(key).iter().map(|p| p.trim_end_matches('/').to_string()).collect();
        match paths.iter().find(|p| p.is_empty() || p.starts_with('/') || p.split('/').any(|part| part == ".." || part == ".")) {
            Some(bad) => Err(format!("{key}: {bad:?} isn't a path in the repo")),
            None => Ok(paths),
        }
    };
    let network = match field(&fields, "network").unwrap_or("off") {
        "on" => true,
        "off" => false,
        other => return Err(format!("network is on or off, not {other:?}")),
    };
    let cpus = field(&fields, "cpus").map(|v| v.parse::<f64>().ok().filter(|c| *c > 0.0).ok_or(format!("cpus {v:?} isn't a number of cores"))).transpose()?;
    let memory_mb = field(&fields, "memory").map(megabytes).transpose()?;
    let definition = Definition {
        name: needed("name")?,
        description: needed("description")?,
        harness: needed("harness")?,
        model: field(&fields, "model").filter(|m| !m.is_empty()).map(String::from),
        tools: list("tools"),
        credentials: list("credentials"),
        network,
        writes: paths("writes")?,
        reads: paths("reads")?,
        watches: list("watches"),
        limits: Limits { cpus, memory_mb },
        time: field(&fields, "time").map(duration).transpose()?,
        prompt: body.trim().to_string(),
    };
    if definition.writes.is_empty() && definition.reads.is_empty() {
        return Err("it names nothing to write or read: it would have nothing to work on".into());
    }
    Ok(definition)
}

/// "8G", "512M" in MB.
fn megabytes(text: &str) -> Result<u64, String> {
    let (number, unit) = text.split_at(text.len().saturating_sub(1));
    let scale = match unit {
        "G" => 1024,
        "M" => 1,
        _ => return Err(format!("memory {text:?} isn't like 8G or 512M")),
    };
    number.parse::<u64>().map(|n| n * scale).map_err(|_| format!("memory {text:?} isn't like 8G or 512M"))
}

/// "2h", "30m", "90s".
fn duration(text: &str) -> Result<Duration, String> {
    let (number, unit) = text.split_at(text.len().saturating_sub(1));
    let scale = match unit {
        "h" => 3600,
        "m" => 60,
        "s" => 1,
        _ => return Err(format!("time {text:?} isn't like 2h, 30m or 90s")),
    };
    number.parse::<u64>().map(|n| Duration::from_secs(n * scale)).map_err(|_| format!("time {text:?} isn't like 2h, 30m or 90s"))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const CODE: &str = "---\nname: saambha-code\ndescription: Implements a spec change\nharness: claude\nmodel: opus\n\
        tools: Read, Edit, Bash\ncredentials: claude\nnetwork: on\nwrites: desktop, scripts/gen_certs.sh\nreads: specs/\n\
        cpus: 4\nmemory: 8G\ntime: 2h\n---\nYou implement changes to match the specs.\n";

    #[test]
    fn what_it_gets_and_its_prompt() {
        let code = parse(CODE).unwrap();

        assert_eq!(code, Definition {
            name: "saambha-code".into(),
            description: "Implements a spec change".into(),
            harness: "claude".into(),
            model: Some("opus".into()),
            tools: vec!["Read".into(), "Edit".into(), "Bash".into()],
            credentials: vec!["claude".into()],
            network: true,
            writes: vec!["desktop".into(), "scripts/gen_certs.sh".into()],
            reads: vec!["specs".into()],
            watches: Vec::new(),
            limits: Limits { cpus: Some(4.0), memory_mb: Some(8192) },
            time: Some(Duration::from_secs(7200)),
            prompt: "You implement changes to match the specs.".into(),
        });
        assert_eq!(code.sees(), ["desktop", "scripts/gen_certs.sh", "specs"]);
    }

    #[test]
    fn what_it_isnt_given_it_doesnt_have() {
        let least = parse("---\nname: n\ndescription: d\nharness: claude\nwrites: desktop\n---\n").unwrap();

        assert_eq!((least.tools.len(), least.credentials.len(), least.network, least.reads.len(), least.model, least.time),
                   (0, 0, false, 0, None, None));
        assert_eq!(least.limits, Limits::default());
    }

    #[test]
    fn mistakes_say_what_is_wrong() {
        let base = "name: n\ndescription: d\nharness: claude\nwrites: desktop\n";
        for (extra, why) in [("network: yes\n", "network is on or off"), ("memory: 8GB\n", "memory \"8GB\""), ("time: 2 hours\n", "time \"2 hours\""),
                             ("cpus: none\n", "cpus \"none\""), ("sees: code\n", "unknown field \"sees\""),
                             ("reads: ../secrets\n", "isn't a path in the repo"), ("reads: /etc\n", "isn't a path in the repo")] {
            assert!(parse(&format!("---\n{base}{extra}---\n")).unwrap_err().contains(why), "{extra}");
        }
        assert!(parse("---\nname: n\ndescription: d\nwrites: desktop\n---\n").unwrap_err().contains("harness is missing"));
        assert!(parse("---\nname: n\ndescription: d\nharness: claude\n---\n").unwrap_err().contains("nothing to write or read"));
        let auditor = parse("---\nname: n\ndescription: d\nharness: claude\nreads: desktop\nwatches: a, b\n---\n").unwrap();
        assert_eq!((auditor.writes.len(), auditor.watches.clone()), (0, vec!["a".to_string(), "b".into()]));
    }
}
