//! What the desktop keeps for next time, each in a file of its own: where the dot was left, whether the
//! chat panel lists the conversations.

use std::marker::PhantomData;
use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;

pub struct Saved<T> {
    path: PathBuf,
    kind: PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned> Saved<T> {
    pub fn new(path: PathBuf) -> Self {
        Self { path, kind: PhantomData }
    }

    /// Another kept file in the same folder.
    pub fn sibling<U>(&self, name: &str) -> Saved<U> {
        Saved { path: self.path.with_file_name(name), kind: PhantomData }
    }

    /// What was kept, if anything was.
    pub fn load(&self) -> Option<T> {
        serde_json::from_slice(&std::fs::read(&self.path).ok()?).ok()
    }

    pub(super) fn remove(&self) {
        let _ = std::fs::remove_file(&self.path);
    }

    /// Keeps [value]; if that fails, next time starts as if nothing was kept.
    pub fn save(&self, value: &T) {
        let saved = self.path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
            std::fs::write(&self.path, serde_json::to_vec(value).expect("a value serializes"))
        });
        if let Err(error) = saved {
            log::error!("Can't keep {}: {error}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::layout::Point;

    fn place(test: &str) -> Saved<Point> {
        let dir = std::env::temp_dir().join(format!("saambha-desktop-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Saved::new(dir.join("state").join("dot.json"))
    }

    #[test]
    fn nothing_until_its_kept() {
        assert_eq!(place("unmoved").load(), None);
    }

    #[test]
    fn what_was_kept() {
        let saved = place("moved");

        saved.save(&Point { x: 500, y: 300 });

        assert_eq!(saved.load(), Some(Point { x: 500, y: 300 }));
    }

    #[test]
    fn nothing_if_what_was_kept_cant_be_read() {
        let saved = place("garbled");
        saved.save(&Point { x: 1, y: 2 });
        std::fs::write(&saved.path, "{").unwrap();

        assert_eq!(saved.load(), None);
    }
}
