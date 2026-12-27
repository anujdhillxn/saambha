//! What's kept by name (a subtask's parent, an artifact's conversations), in a JSON file written as it changes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use serde::de::DeserializeOwned;

pub struct KeptMap<V = String> {
    path: PathBuf,
    entries: Mutex<HashMap<String, V>>,
}

impl<V: Clone + Serialize + DeserializeOwned> KeptMap<V> {
    /// Those kept at [path]: none if there's no file there yet.
    pub fn new(path: PathBuf) -> KeptMap<V> {
        let entries = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        KeptMap { path, entries: Mutex::new(entries) }
    }

    pub fn get(&self, key: &str) -> Option<V> {
        self.entries.lock().unwrap().get(key).cloned()
    }

    pub fn all(&self) -> HashMap<String, V> {
        self.entries.lock().unwrap().clone()
    }

    pub fn insert(&self, key: &str, value: V) {
        let mut entries = self.entries.lock().unwrap();
        entries.insert(key.into(), value);
        self.write(&entries);
    }

    pub fn get_or_insert(&self, key: &str, make: impl FnOnce() -> V) -> V {
        let mut entries = self.entries.lock().unwrap();
        if let Some(value) = entries.get(key) {
            return value.clone();
        }
        let value = make();
        entries.insert(key.into(), value.clone());
        self.write(&entries);
        value
    }

    pub fn change(&self, key: &str, change: impl FnOnce(&mut V)) {
        let mut entries = self.entries.lock().unwrap();
        if let Some(value) = entries.get_mut(key) {
            change(value);
            self.write(&entries);
        }
    }

    pub fn remove(&self, key: &str) -> Option<V> {
        let mut entries = self.entries.lock().unwrap();
        let removed = entries.remove(key)?;
        self.write(&entries);
        Some(removed)
    }

    fn write(&self, entries: &HashMap<String, V>) {
        let written = self.path.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&self.path, serde_json::to_string_pretty(entries).expect("plain data")));
        if let Err(e) = written {
            log::error!("Can't keep {}: {e}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changes_is_kept_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/map.json");
        let map: KeptMap = KeptMap::new(path.clone());
        map.insert("a", "0".into());
        map.change("a", |value| *value = "1".into());
        map.change("c", |_| unreachable!());
        assert_eq!(map.get_or_insert("a", || unreachable!()), "1");
        assert_eq!(map.get_or_insert("b", || "2".into()), "2");
        assert_eq!((map.remove("a").as_deref(), map.remove("a")), (Some("1"), None));

        assert_eq!(KeptMap::<String>::new(path).all(), HashMap::from([("b".to_string(), "2".to_string())]));
    }
}
