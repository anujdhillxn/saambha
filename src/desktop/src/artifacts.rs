//! The artifacts (specs/artifacts.md): components kept under a slug, apart from any conversation, each with
//! its latest revisions, in Saambha's database (database/artifacts.sql).

use std::collections::HashMap;
use std::sync::Arc;

use json_blocks::{Component, Rules, saved};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::database::Database;

const SLUG_CHARS: usize = 64;

/// An artifact, as the sidebar lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Listed {
    pub slug: String,
    pub title: String,
    pub subtitle: String,
    pub version: i64,
    pub updated_at: f64,
}

/// An artifact's latest revision, and which are kept.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Artifact {
    pub slug: String,
    pub title: String,
    pub subtitle: String,
    pub body: Value,
    pub version: i64,
    pub updated_at: f64,
    /// The newest first.
    pub versions: Vec<i64>,
}

/// One of an artifact's revisions.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Revision {
    pub slug: String,
    pub title: String,
    pub subtitle: String,
    pub body: Value,
    pub version: i64,
    pub created_at: f64,
}

/// What an artifact is saved as, checked.
#[derive(Debug, PartialEq)]
pub struct Draft {
    slug: String,
    title: String,
    subtitle: String,
    body: String,
}

impl Draft {
    /// The draft these make, with [body]'s component put together by [rules], in which it can have no refs.
    pub fn new(slug: &str, title: &str, subtitle: &str, body: Value, rules: &Rules) -> Result<Draft, String> {
        check_slug(slug)?;
        if title.trim().is_empty() {
            return Err("the title is empty".into());
        }
        let no_refs = |value: &mut Value, _: &Rules| if value["type"] == "ref" { Err("an artifact can't have a ref: write the component itself".into()) } else { Ok(()) };
        let body = json_blocks::assemble(body, "body", &Rules { resolve: Arc::new(no_refs), ..rules.clone() })?;
        let component = Component::deserialize(&body).map_err(|e| format!("the body isn't a valid component: {e}"))?;
        component.validate(rules)?;
        saved::to_json(&component)?; // it can be read back
        Ok(Draft { slug: slug.into(), title: title.into(), subtitle: subtitle.into(), body: body.to_string() })
    }
}

fn check_slug(slug: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    if slug.len() <= SLUG_CHARS && slug.starts_with(allowed) && slug.chars().all(|c| allowed(c) || c == '_' || c == '-') {
        return Ok(());
    }
    Err(format!("the slug {slug:?} isn't 1 to {SLUG_CHARS} lowercase letters, digits, dashes and underscores, starting with a letter or digit"))
}

/// What `saambha artifact` is asked to do.
#[derive(Debug, PartialEq)]
pub enum Asked {
    List,
    /// [version]'s revision, or the latest.
    Get { slug: String, version: Option<i64> },
    /// The body is in [file], or on the input.
    Set { slug: String, title: String, subtitle: String, file: Option<String> },
    Delete { slug: String },
}

impl Asked {
    /// What [args], after "artifact", ask for.
    pub fn new(args: &[String]) -> Result<Asked, String> {
        let (mut flags, mut rest, mut args) = (HashMap::new(), Vec::new(), args.iter());
        while let Some(arg) = args.next() {
            match arg.strip_prefix("--") {
                Some(flag) => {
                    let (name, value) = match flag.split_once('=') {
                        Some((name, value)) => (name, value),
                        None => (flag, args.next().ok_or_else(|| format!("--{flag} needs a value"))?.as_str()),
                    };
                    flags.insert(name, value);
                }
                None => rest.push(arg.as_str()),
            }
        }
        let asked = match rest[..] {
            ["list"] => Asked::List,
            ["get", slug] => Asked::Get {
                slug: slug.into(),
                version: flags.remove("version").map(|n| n.parse().map_err(|_| format!("{n:?} isn't a version"))).transpose()?,
            },
            ["set", slug] | ["set", slug, _] => Asked::Set {
                slug: slug.into(), title: flags.remove("title").ok_or("say what its title is, with --title")?.into(),
                subtitle: flags.remove("subtitle").unwrap_or_default().into(), file: rest.get(2).map(|file| file.to_string()),
            },
            ["delete", slug] => Asked::Delete { slug: slug.into() },
            _ => return Err("Usage: saambha artifact [set <slug> --title <title> [--subtitle <subtitle>] [<file>] | list | get <slug> [--version <n>] | delete <slug>]".into()),
        };
        if let Some(flag) = flags.keys().next() {
            return Err(format!("{} takes no --{flag}", rest[0]));
        }
        if let Asked::Get { slug, .. } | Asked::Set { slug, .. } | Asked::Delete { slug } = &asked {
            check_slug(slug)?;
        }
        Ok(asked)
    }
}

pub struct Artifacts {
    db: Arc<Database>,
    /// The most revisions kept of each.
    kept: u64,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
}

impl Artifacts {
    pub fn new(db: Arc<Database>, kept: u64, clock: impl Fn() -> f64 + Send + Sync + 'static) -> Artifacts {
        Artifacts { db, kept: kept.max(1), clock: Box::new(clock) }
    }

    /// Every artifact, by title whatever its case, then slug.
    pub fn list(&self) -> Vec<Listed> {
        let mut listed: Vec<Listed> = self.db.read(|db| {
            let mut query = db.prepare_cached(
                "SELECT a.slug, v.title, v.subtitle, v.version, a.updated_at FROM artifacts a \
                 JOIN artifact_versions v ON v.slug = a.slug AND v.version = a.latest_version")?;
            query.query_map([], |row| Ok(Listed {
                slug: row.get(0)?, title: row.get(1)?, subtitle: row.get(2)?, version: row.get(3)?, updated_at: row.get(4)?,
            }))?.collect()
        }).unwrap_or_default();
        listed.sort_by_cached_key(|artifact| (artifact.title.to_lowercase(), artifact.slug.clone()));
        listed
    }

    pub fn get(&self, slug: &str) -> Option<Artifact> {
        self.db.read(|db| latest(db, slug)).flatten()
    }

    /// The revision [version] of the artifact [slug], if it's kept.
    pub fn revision(&self, slug: &str, version: i64) -> Option<Revision> {
        self.db.read(|db| revision(db, slug, version)).flatten()
    }

    /// Saves [draft] as its artifact's latest revision.
    pub fn save(&self, draft: &Draft) -> Result<Artifact, String> {
        let Draft { slug, title, subtitle, body } = draft;
        self.db.write(|tx| {
            self.add(tx, slug, title, subtitle, body)?;
            latest(tx, slug)
        }).map_err(|e| format!("Can't save the artifact {slug}: {e}"))?.ok_or_else(|| format!("The artifact {slug} wasn't kept"))
    }

    /// Saves the revision [version] of the artifact [slug] again as its latest: whether it was there.
    pub fn restore(&self, slug: &str, version: i64) -> bool {
        self.db.write(|tx| {
            let kept: Option<(String, String, String)> = tx.query_row(
                "SELECT title, subtitle, body_json FROM artifact_versions WHERE slug = ?1 AND version = ?2",
                params![slug, version], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).optional()?;
            let Some((title, subtitle, body)) = kept else { return Ok(false) };
            self.add(tx, slug, &title, &subtitle, &body)?;
            Ok(true)
        }).unwrap_or_else(|e| {
            log::error!("Can't restore version {version} of the artifact {slug}: {e}");
            false
        })
    }

    /// Adds a revision of the artifact [slug], and lets the oldest beyond those kept go.
    fn add(&self, tx: &Transaction, slug: &str, title: &str, subtitle: &str, body: &str) -> rusqlite::Result<()> {
        let now = (self.clock)();
        let version: i64 = tx.query_row(
            "INSERT INTO artifacts(slug, latest_version, updated_at) VALUES (?1, 1, ?2) \
             ON CONFLICT(slug) DO UPDATE SET latest_version = latest_version + 1, updated_at = excluded.updated_at RETURNING latest_version",
            params![slug, now], |row| row.get(0))?;
        tx.execute("INSERT INTO artifact_versions(slug, version, title, subtitle, body_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                   params![slug, version, title, subtitle, body, now])?;
        tx.execute(
            "DELETE FROM artifact_versions WHERE slug = ?1 AND version <= \
             (SELECT version FROM artifact_versions WHERE slug = ?1 ORDER BY version DESC LIMIT 1 OFFSET ?2)",
            params![slug, i64::try_from(self.kept).unwrap_or(i64::MAX)])?;
        Ok(())
    }

    /// Changes the body of the artifact [slug] in place with [change], as using it does, if [version] is its
    /// latest: what [change] gives beside the body.
    pub fn change<T>(&self, slug: &str, version: i64, change: impl FnOnce(&str) -> Option<(String, T)>) -> Option<T> {
        self.db.write(|tx| {
            let body: Option<String> = tx.query_row(
                "SELECT v.body_json FROM artifacts a JOIN artifact_versions v ON v.slug = a.slug AND v.version = a.latest_version \
                 WHERE a.slug = ?1 AND a.latest_version = ?2", params![slug, version], |row| row.get(0)).optional()?;
            let Some((body, given)) = body.and_then(|body| change(&body)) else { return Ok(None) };
            tx.execute("UPDATE artifact_versions SET body_json = ?1 WHERE slug = ?2 AND version = ?3", params![body, slug, version])?;
            Ok(Some(given))
        }).unwrap_or_else(|e| {
            log::error!("Can't change the artifact {slug}: {e}");
            None
        })
    }

    /// Deletes the artifact [slug] and its revisions, only if [version], if given, is its latest: whether it did.
    pub fn delete(&self, slug: &str, version: Option<i64>) -> Result<bool, String> {
        self.db.write(|tx| tx.execute("DELETE FROM artifacts WHERE slug = ?1 AND latest_version = coalesce(?2, latest_version)", params![slug, version]))
            .map(|deleted| deleted > 0).map_err(|e| format!("Can't delete the artifact {slug}: {e}"))
    }
}

fn latest(db: &Connection, slug: &str) -> rusqlite::Result<Option<Artifact>> {
    let Some(version) = db.query_row("SELECT latest_version FROM artifacts WHERE slug = ?1", [slug], |row| row.get(0)).optional()? else { return Ok(None) };
    // A revision is made as its artifact is updated.
    let Some(Revision { slug, title, subtitle, body, version, created_at }) = revision(db, slug, version)? else { return Ok(None) };
    let versions = db.prepare_cached("SELECT version FROM artifact_versions WHERE slug = ?1 ORDER BY version DESC")?
        .query_map([&slug], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(Some(Artifact { slug, title, subtitle, body, version, updated_at: created_at, versions }))
}

fn revision(db: &Connection, slug: &str, version: i64) -> rusqlite::Result<Option<Revision>> {
    db.prepare_cached("SELECT title, subtitle, body_json, created_at FROM artifact_versions WHERE slug = ?1 AND version = ?2")?
        .query_row(params![slug, version], |row| {
            let body = serde_json::from_str(&row.get::<_, String>(2)?)
                .map_err(|e| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, e.into()))?;
            Ok(Revision { slug: slug.into(), title: row.get(0)?, subtitle: row.get(1)?, body, version, created_at: row.get(3)? })
        }).optional()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde_json::json;

    use super::*;
    use crate::database::tests::database;

    fn artifacts(dir: &tempfile::TempDir, kept: u64) -> Artifacts {
        let now = AtomicU64::new(1000);
        Artifacts::new(database(dir.path()), kept, move || now.fetch_add(1, Ordering::SeqCst) as f64)
    }

    fn draft(slug: &str, title: &str, body: Value) -> Result<Draft, String> {
        let rules = crate::agent::reply::rules(&[], std::path::Path::new("/nowhere"), Arc::new(json_blocks::ActionRegistry::default));
        Draft::new(slug, title, "", body, &rules)
    }

    fn text(text: &str) -> Value {
        json!({"type": "text", "text": text})
    }

    fn save(artifacts: &Artifacts, slug: &str, title: &str, says: &str) -> Artifact {
        artifacts.save(&draft(slug, title, text(says)).unwrap()).unwrap()
    }

    // ART-1
    #[test]
    fn only_valid_slugs_titles_and_components_make_an_artifact() {
        for slug in ["a", "0", "job-board_2", &"a".repeat(64)] {
            assert!(draft(slug, "T", text("x")).is_ok(), "{slug}");
        }
        for slug in ["", "-a", "_a", "A", "aB", "a b", "a.b", "a/b", "é", &"a".repeat(65)] {
            assert!(draft(slug, "T", text("x")).unwrap_err().contains("slug"), "{slug}");
        }
        for title in ["", "  "] {
            assert!(draft("a", title, text("x")).unwrap_err().contains("title"));
        }
        for (body, why) in [
            (json!({"type": "nothing"}), "nothing"), (json!("text"), ""), (json!(null), ""), (json!([]), "empty list"),
            (json!({"type": "ref", "path": "/a.json"}), "ref"),
            (json!({"type": "stack", "children": [{"type": "card", "title": "A", "children": [{"type": "ref", "path": "/a.json"}]}]}), "ref"),
            (json!({"type": "button", "label": "Go", "action": "jobs.mark"}), "isn't registered"),
        ] {
            let refused = draft("a", "T", body.clone()).expect_err(&body.to_string());
            assert!(refused.contains(why), "{body}: {refused}");
        }
        assert!(draft("a", "T", json!({"type": "fields", "fields": {"type": "ref"}})).is_ok(), "a field's name is only data");
    }

    // ART-2
    #[test]
    fn the_cli_asks_for_what_its_arguments_say() {
        let asked = |line: &str| Asked::new(&line.split_whitespace().map(String::from).collect::<Vec<_>>());
        let set = |title: &str, subtitle: &str, file: Option<&str>| Ok(Asked::Set { slug: "a".into(), title: title.into(), subtitle: subtitle.into(), file: file.map(String::from) });
        assert_eq!(asked("set a --title T"), set("T", "", None));
        assert_eq!(asked("set --title=T a --subtitle S b.json"), set("T", "S", Some("b.json")));
        assert_eq!(asked("list"), Ok(Asked::List));
        assert_eq!(asked("get a"), Ok(Asked::Get { slug: "a".into(), version: None }));
        assert_eq!(asked("get a --version 3"), Ok(Asked::Get { slug: "a".into(), version: Some(3) }));
        assert_eq!(asked("delete a"), Ok(Asked::Delete { slug: "a".into() }));
        for wrong in ["", "set", "set a", "set a --title", "set a b c --title T", "list a", "list --title T", "get", "get a --version x", "get ../b", "delete", "rename a"] {
            assert!(asked(wrong).is_err(), "{wrong}");
        }
    }

    // ART-1
    #[test]
    fn each_save_is_the_next_version_and_only_the_latest_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let kept = artifacts(&dir, 2);
        assert_eq!(kept.get("a"), None);

        assert_eq!(save(&kept, "a", "A", "one"), Artifact { slug: "a".into(), title: "A".into(), subtitle: String::new(), body: text("one"), version: 1, updated_at: 1000.0, versions: vec![1] });
        save(&kept, "b", "B", "other");
        save(&kept, "a", "A", "two");
        assert_eq!(save(&kept, "a", "A3", "three").versions, [3, 2]);

        drop(kept);
        let kept = artifacts(&dir, 2);
        let latest = kept.get("a").unwrap();
        assert_eq!((latest.title.as_str(), latest.body, latest.version, latest.versions), ("A3", text("three"), 3, vec![3, 2]));
        assert_eq!(kept.revision("a", 2).unwrap(), Revision { slug: "a".into(), title: "A".into(), subtitle: String::new(), body: text("two"), version: 2, created_at: 1002.0 });
        assert_eq!((kept.revision("a", 1), kept.revision("a", 4), kept.revision("c", 1)), (None, None, None));
        assert_eq!(kept.get("b").unwrap().versions, [1]);
    }

    // ART-1
    #[test]
    fn a_lower_cap_applies_from_the_next_save_and_is_at_least_one() {
        let dir = tempfile::tempdir().unwrap();
        for says in ["one", "two", "three"] {
            save(&artifacts(&dir, 50), "a", "A", says);
        }
        assert_eq!(save(&artifacts(&dir, 0), "a", "A", "four").versions, [4]);
    }

    // ART-2
    #[test]
    fn they_are_listed_by_title_whatever_its_case_then_slug() {
        let dir = tempfile::tempdir().unwrap();
        let kept = artifacts(&dir, 50);
        for (slug, title) in [("z", "same"), ("c", "Zoo"), ("b", "Same"), ("d", "apple"), ("e", "Élan")] {
            save(&kept, slug, title, "x");
        }
        assert_eq!(kept.list().into_iter().map(|a| a.slug).collect::<Vec<_>>(), ["d", "b", "z", "c", "e"]);
    }

    // ART-4
    #[test]
    fn a_restored_revision_is_saved_as_the_latest() {
        let dir = tempfile::tempdir().unwrap();
        let kept = artifacts(&dir, 2);
        save(&kept, "a", "First", "one");
        save(&kept, "a", "Second", "two");

        assert!(kept.restore("a", 1));

        let latest = kept.get("a").unwrap();
        assert_eq!((latest.title.as_str(), latest.body, latest.versions), ("First", text("one"), vec![3, 2]));
        assert!(!kept.restore("a", 1), "it's gone");
    }

    // ART-4
    #[test]
    fn using_an_artifact_changes_its_latest_revision_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let kept = artifacts(&dir, 50);
        for _ in 0..2 {
            kept.save(&draft("a", "A", json!({"type": "check", "text": "x", "done": false})).unwrap()).unwrap();
        }
        let tick = |version| kept.change("a", version, |body| Some((saved::set_done(body, &[], true)?, ())));

        assert_eq!((tick(1), tick(2)), (None, Some(())));

        let latest = kept.get("a").unwrap();
        assert_eq!((&latest.body["done"], latest.versions), (&json!(true), vec![2, 1]));
        assert_eq!(kept.revision("a", 1).unwrap().body["done"], json!(false));
    }

    // ART-2, ART-3
    #[test]
    fn deleting_takes_the_revisions_too_unless_its_been_saved_since() {
        let dir = tempfile::tempdir().unwrap();
        let kept = artifacts(&dir, 50);
        save(&kept, "a", "A", "one");
        save(&kept, "a", "A", "two");

        assert_eq!(kept.delete("a", Some(1)), Ok(false));
        assert_eq!(kept.get("a").unwrap().versions, [2, 1]);
        assert_eq!(kept.delete("a", Some(2)), Ok(true));
        assert_eq!((kept.get("a"), kept.revision("a", 1)), (None, None));
        assert_eq!(kept.delete("a", None), Ok(false));
        assert_eq!(save(&kept, "a", "A", "again").versions, [1]);
    }
}
