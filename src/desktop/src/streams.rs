//! An artifact's streams as they run (specs/artifacts.md, ART-11 to ART-13): a skill's action that goes on
//! printing data, started again if it fails, and what it's told of so far.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::sources::printed;

/// How long after it fails a stream is started again, at first.
const SOONEST: Duration = Duration::from_secs(1);
/// And at most, each time it fails without giving data taking twice as long.
const LATEST: Duration = Duration::from_secs(30);

/// Given each line that's printed.
pub type OnLine<'a> = &'a mut (dyn FnMut(&[u8]) + Send);

/// What prints the data.
pub trait Script: Send + Sync {
    /// Runs it till it ends, or this is dropped: why it failed, if it does.
    fn run<'a>(&'a self, on_line: OnLine<'a>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

/// What a stream has come to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    /// What it last gave, if it has.
    pub gave: Option<Arc<Value>>,
    /// What's gone wrong since.
    pub failed: Option<String>,
}

/// A stream that's running, till it finishes or this is dropped.
pub struct Stream {
    told: watch::Receiver<Told>,
    run: JoinHandle<()>,
}

impl Stream {
    /// Starts [script] on [runtime].
    pub fn start(script: impl Script + 'static, runtime: &tokio::runtime::Handle) -> Stream {
        let (sender, told) = watch::channel(Told::default());
        Stream { told, run: runtime.spawn(async move { keep_running(&script, &sender).await }) }
    }

    /// What it comes to, as that changes.
    pub fn told(&self) -> watch::Receiver<Told> {
        self.told.clone()
    }

    pub fn has_finished(&self) -> bool {
        self.run.is_finished()
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.run.abort();
    }
}

async fn keep_running(script: &dyn Script, told: &watch::Sender<Told>) {
    let mut wait = SOONEST;
    loop {
        let before = told.borrow().clone();
        let mut gave = false;
        let ended = script.run(&mut |line| {
            let line = printed(line);
            gave |= line.is_ok();
            told.send_modify(|told| match line {
                Ok(value) => *told = Told { gave: Some(value.into()), failed: None },
                Err(why) => told.failed = Some(why),
            });
        }).await;
        let Err(why) = ended else {
            // Why an earlier run failed no longer matters.
            told.send_if_modified(|told| told.failed.is_some() && told.failed == before.failed && std::mem::take(&mut told.failed).is_some());
            return;
        };
        told.send_modify(|told| told.failed = Some(why));
        if gave {
            wait = SOONEST;
        }
        tokio::time::sleep(wait).await;
        wait = (2 * wait).min(LATEST);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;
    use tokio::time::Instant;

    use super::*;

    /// Prints each run's lines, then ends as it says; past those, it goes on for ever.
    struct Runs {
        runs: Vec<(&'static [&'static str], Result<(), String>)>,
        started: Arc<Mutex<Vec<Instant>>>,
    }

    impl Script for Runs {
        fn run<'a>(&'a self, on_line: OnLine<'a>) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            Box::pin(async move {
                let run = {
                    let mut started = self.started.lock().unwrap();
                    started.push(Instant::now());
                    self.runs.get(started.len() - 1)
                };
                let Some((lines, ended)) = run else { return std::future::pending().await };
                lines.iter().for_each(|line| on_line(line.as_bytes()));
                ended.clone()
            })
        }
    }

    fn start(runs: Vec<(&'static [&'static str], Result<(), String>)>) -> (Stream, Arc<Mutex<Vec<Instant>>>) {
        let started = Arc::<Mutex<Vec<Instant>>>::default();
        (Stream::start(Runs { runs, started: started.clone() }, &tokio::runtime::Handle::current()), started)
    }

    fn failed() -> Result<(), String> {
        Err("offline".into())
    }

    fn told(stream: &Stream) -> (Option<Value>, Option<String>) {
        let Told { gave, failed } = stream.told().borrow().clone();
        (gave.as_deref().cloned(), failed)
    }

    // ART-13
    #[tokio::test(start_paused = true)]
    async fn one_that_fails_starts_again_later_each_time_till_it_gives_data() {
        let mut runs = vec![(&[][..], failed()); 7];
        runs.push((&["1"], failed()));
        runs.push((&[], failed()));
        let (_stream, started) = start(runs);
        tokio::time::sleep(Duration::from_secs(200)).await;
        let started = started.lock().unwrap();
        assert_eq!(started.windows(2).map(|pair| (pair[1] - pair[0]).as_secs()).collect::<Vec<_>>(), [1, 2, 4, 8, 16, 30, 30, 1, 2]);
    }

    // ART-13
    #[tokio::test(start_paused = true)]
    async fn what_it_last_gave_stays_with_why_it_failed_till_it_gives_more() {
        let (stream, _) = start(vec![(&["1", "[2]"], failed()), (&["oops"], failed()), (&["3", "oops"], failed()), (&["4"], Ok(()))]);
        for (after, expected, wrong) in [(500, json!([2]), Some("offline")), (1000, json!([2]), Some("offline")), (2000, json!(3), Some("offline")), (1000, json!(4), None)] {
            tokio::time::sleep(Duration::from_millis(after)).await;
            assert_eq!(told(&stream), (Some(expected), wrong.map(String::from)));
        }
        assert!(stream.has_finished());
    }

    // ART-13
    #[tokio::test(start_paused = true)]
    async fn a_line_that_isnt_json_is_wrong_till_the_next_that_is() {
        for (lines, expected, wrong) in [(&["1", "oops"][..], json!(1), true), (&["1", "oops", "2"], json!(2), false)] {
            let (stream, _) = start(vec![(lines, Ok(()))]);
            tokio::time::sleep(Duration::from_millis(1)).await;
            let (gave, failed) = told(&stream);
            assert_eq!((gave, failed.is_some_and(|why| why.contains("isn't JSON")), stream.has_finished()), (Some(expected), wrong, true));
        }
    }

    // ART-13
    #[tokio::test(start_paused = true)]
    async fn finishing_ends_an_earlier_runs_error() {
        let (stream, started) = start(vec![(&["1"], failed()), (&[], Ok(()))]);
        tokio::time::sleep(Duration::from_secs(100)).await;
        assert_eq!((told(&stream), started.lock().unwrap().len()), ((Some(json!(1)), None), 2));
    }

    // ART-11
    #[tokio::test(start_paused = true)]
    async fn dropping_it_stops_it() {
        let (stream, started) = start(vec![(&[], failed()); 9]);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut told = stream.told();
        drop(stream);
        told.borrow_and_update();
        assert!(told.changed().await.is_err());
        tokio::time::sleep(Duration::from_secs(100)).await;
        assert_eq!(started.lock().unwrap().len(), 1);
    }
}
