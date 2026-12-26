//! A layout's sources as they run: which run when, and again if they fail, and what they've given so far. The
//! host says when the layout shows, what's done in it and what it holds, and runs the providers.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::{oneshot, watch};

use crate::board::{Data, Datum, Fed};
use crate::definitions::{Definition, Definitions};
use crate::providers::{Give, Mode, ProviderRegistry, Providing};
use crate::state::Values;

/// How long an input goes without a change before what's run with it is.
const TYPED: Duration = Duration::from_millis(300);
/// How long after a source's data shows that its next can.
const REFRESH: Duration = Duration::from_millis(100);
/// How long after it fails a stream is started again, at first.
const SOONEST: Duration = Duration::from_secs(1);
/// And at most, each time it fails without giving data taking twice as long.
const LATEST: Duration = Duration::from_secs(30);

/// Work on the thread the layout's on.
pub type Local<T> = Pin<Box<dyn Future<Output = T>>>;

/// What the sources need of the host.
pub trait DataHost {
    /// The data providers registered, as they are now.
    fn providers(&self) -> ProviderRegistry;
    /// Runs [providing] where the host runs its work, till it ends or what's returned is dropped.
    fn run(&self, providing: Providing) -> Local<Result<(), String>>;
    /// Has [task] go on, beside what called it, till it ends.
    fn spawn(&self, task: Local<()>);
    fn sleep(&self, time: Duration) -> Local<()>;
    /// What the layout's components hold.
    fn values(&self) -> Values;
    /// Shows [data] in the layout, the source [reloaded] having given its anew, if one has (see State::feed).
    fn show(&self, data: Data, reloaded: Option<&str>);
}

/// Which sources to run.
#[derive(Clone, Copy)]
enum Due<'a> {
    /// All, as the layout comes to show.
    Shown,
    /// All but the streams still running.
    Refreshed,
    /// All but the streams, once an action has succeeded.
    Acted,
    /// Those run with what the component of this id holds, if it's changed since.
    With(&'a str),
    /// Those that haven't been run, or were with something else.
    New,
}

/// The sources of the layout a host shows.
pub struct Sources {
    host: Rc<dyn DataHost>,
    its: RefCell<Its>,
}

#[derive(Default)]
struct Its {
    showing: bool,
    definitions: Definitions,
    /// The latest run of each source that's been run.
    latest: BTreeMap<String, Latest>,
    data: Data,
    runs: u64,
    /// How many times each component's value has changed, by its id.
    changes: HashMap<String, u64>,
}

struct Latest {
    number: u64,
    mode: Mode,
    given: Map<String, Value>,
    told: watch::Receiver<Told>,
    /// Stops a stream as it's dropped. What's to run once goes on to its end, though that may no longer show.
    stop: Option<oneshot::Sender<()>>,
}

/// What a source has come to since it was started.
#[derive(Clone, Default)]
struct Told {
    /// What it last gave, if it has.
    gave: Option<Arc<Value>>,
    /// What's gone wrong since.
    failed: Option<String>,
    /// Whether it won't start again by itself.
    ended: bool,
    /// Whether its provider's latest run has given data.
    run_gave: bool,
    /// And something wrong.
    run_wrong: bool,
}

impl Sources {
    pub fn new(host: impl DataHost + 'static) -> Rc<Sources> {
        Rc::new(Sources { host: Rc::new(host), its: RefCell::default() })
    }

    /// Has [definitions], another layout's, which doesn't show yet.
    pub fn open(&self, definitions: Definitions) {
        {
            let mut its = self.its.borrow_mut();
            (its.showing, its.definitions) = (false, Definitions::default());
        }
        self.define(definitions);
    }

    /// Has [definitions] in place of those there, of the same layout changed: the sources in both keep what they
    /// gave, and go on. Once the layout holds its data, start_new runs the others.
    pub fn define(&self, definitions: Definitions) {
        let its = &mut *self.its.borrow_mut();
        let was = std::mem::replace(&mut its.definitions, definitions);
        let mut data = std::mem::take(&mut its.data);
        its.data = its.definitions.0.iter().map(|(name, definition)| (name.clone(), match definition {
            Definition::Value(value) => Datum::Value(value.clone()),
            Definition::Source(_) => data.remove(name).filter(|_| was.0.get(name) == Some(definition)).unwrap_or_else(|| Datum::Source(Fed::default())),
        })).collect();
        its.latest.retain(|name, _| was.0.get(name).is_some_and(|was| its.definitions.0.get(name) == Some(was)));
    }

    pub fn start_new(self: &Rc<Self>) {
        self.start(Due::New);
    }

    pub fn data(&self) -> Data {
        self.its.borrow().data.clone()
    }

    /// The layout has come to show.
    pub fn shown(self: &Rc<Self>) {
        self.its.borrow_mut().showing = true;
        self.start(Due::Shown);
    }

    /// The layout no longer shows: its streams stop, and nothing starts till it does.
    pub fn gone(&self) {
        let mut its = self.its.borrow_mut();
        its.showing = false;
        its.latest.values_mut().for_each(|latest| latest.stop = None);
    }

    pub fn refresh(self: &Rc<Self>) {
        self.start(Due::Refreshed);
    }

    /// An action one of the layout's components triggered has succeeded.
    pub fn acted(self: &Rc<Self>) {
        self.start(Due::Acted);
    }

    /// The values of the components [ids] have changed: what's run with them is again, once any [typing] rests.
    pub fn changed(self: &Rc<Self>, ids: &[String], typing: bool) {
        for id in ids {
            let change = {
                let mut its = self.its.borrow_mut();
                let changes = its.changes.entry(id.clone()).or_default();
                *changes += 1;
                *changes
            };
            if !typing {
                self.start(Due::With(id));
                continue;
            }
            let (sources, id, rest) = (Rc::downgrade(self), id.clone(), self.host.sleep(TYPED));
            self.host.spawn(Box::pin(async move {
                rest.await;
                let Some(sources) = sources.upgrade() else { return };
                let rests = sources.its.borrow().changes.get(&id) == Some(&change);
                if rests { sources.start(Due::With(&id)); }
            }));
        }
    }

    /// Starts the sources [due], in place of their runs before, if the layout shows. One run with what waits for
    /// data itself is due once that holds something.
    fn start(self: &Rc<Self>, due: Due) {
        if !self.its.borrow().showing {
            return;
        }
        let values = self.host.values();
        let started = self.its.borrow().due(due, &values);
        if started.is_empty() {
            return;
        }
        let providers = Rc::new(self.host.providers());
        for (name, provider, given) in started {
            // Without its provider there's nothing to stream.
            let mode = providers.mode(&provider).unwrap_or(Mode::Once);
            let (sender, told) = watch::channel(Told::default());
            let (stop, stopped) = oneshot::channel();
            let number = self.its.borrow_mut().started(&name, mode, given.clone(), told.clone(), stop);
            let provide = provide(self.host.clone(), providers.clone(), provider, mode, given.into(), sender);
            let follow = follow(Rc::downgrade(self), self.host.clone(), name, number, told);
            self.host.spawn(Box::pin(async move {
                let stopped = async {
                    match mode {
                        Mode::Once => std::future::pending().await,
                        Mode::Stream => drop(stopped.await),
                    }
                };
                tokio::select! {
                    biased;
                    () = stopped => {}
                    _ = async { tokio::join!(provide, follow) } => {}
                }
            }));
        }
        self.host.show(self.data(), None);
    }
}

impl Its {
    /// The sources [due] while the components hold these [values]: each one's name, provider and what it's given.
    fn due(&self, due: Due, values: &Values) -> Vec<(String, String, Map<String, Value>)> {
        self.definitions.sources().filter_map(|(name, source)| {
            let given = source.given(values)?;
            let latest = self.latest.get(name);
            let changed = latest.is_none_or(|latest| latest.given != given);
            let is_due = match due {
                Due::Shown => true,
                Due::Refreshed => latest.is_none_or(|latest| latest.mode == Mode::Once || latest.told.borrow().ended),
                Due::Acted => latest.is_none_or(|latest| latest.mode == Mode::Once),
                Due::With(id) => changed && source.held().any(|held| held == id),
                Due::New => changed,
            };
            is_due.then(|| (name.to_string(), source.provider.clone(), given))
        }).collect()
    }

    /// Counts a run of the source [name] as started, in place of any before: which it is.
    fn started(&mut self, name: &str, mode: Mode, given: Map<String, Value>, told: watch::Receiver<Told>, stop: oneshot::Sender<()>) -> u64 {
        self.runs += 1;
        let stop = (mode == Mode::Stream).then_some(stop);
        let before = self.latest.insert(name.into(), Latest { number: self.runs, mode, given: given.clone(), told, stop });
        if let Some(Datum::Source(fed)) = self.data.get_mut(name) {
            // A stream's data goes on being the latest there is, unless it's of another value.
            fed.running |= mode == Mode::Once || before.is_some_and(|before| before.given != given);
        }
        self.runs
    }

    /// The run [number] of the source [name] has come to [told]: whether that's new data, if it shows at all. None if
    /// it isn't its latest, the only one that counts.
    fn told(&mut self, name: &str, number: u64, told: Told) -> Option<Option<bool>> {
        let latest = self.latest.get(name).filter(|latest| latest.number == number)?;
        let Some(Datum::Source(fed)) = self.data.get_mut(name) else { return None };
        let gave = told.gave.filter(|gave| !fed.gave.as_ref().is_some_and(|last| Arc::ptr_eq(last, gave)));
        let is_new = gave.is_some();
        let running = fed.running && !is_new && !(told.ended && latest.mode == Mode::Once);
        let shows = is_new || running != fed.running || told.failed != fed.failed;
        *fed = Fed { gave: gave.or(fed.gave.take()), running, failed: told.failed };
        Some(shows.then_some(is_new))
    }
}

/// Shows what the run [number] of the source [name] is [told] of as it comes, while it's its latest.
async fn follow(sources: Weak<Sources>, host: Rc<dyn DataHost>, name: String, number: u64, mut told: watch::Receiver<Told>) {
    // The last it's told of comes even once the run has ended.
    while told.changed().await.is_ok() {
        let now = told.borrow_and_update().clone();
        let shown = {
            let Some(sources) = sources.upgrade() else { return };
            let Some(shows) = sources.its.borrow_mut().told(&name, number, now) else { return };
            shows.map(|is_new| (sources.data(), is_new))
        };
        if let Some((data, is_new)) = shown {
            host.show(data, is_new.then_some(&name));
        }
        host.sleep(REFRESH).await;
    }
}

/// Runs [provider], and a stream's again each time it fails, telling of what it gives and what goes wrong.
async fn provide(host: Rc<dyn DataHost>, mut providers: Rc<ProviderRegistry>, provider: String, mode: Mode, given: Value, told: watch::Sender<Told>) {
    let mut wait = SOONEST;
    loop {
        told.send_if_modified(|told| { (told.run_gave, told.run_wrong) = (false, false); false });
        let give: Give = Box::new({
            let told = told.clone();
            move |given| told.send_modify(|told| match given {
                Ok(value) => *told = Told { gave: Some(value.into()), run_gave: true, ..Told::default() },
                Err(why) => (told.failed, told.run_wrong) = (Some(why), true),
            })
        });
        let ran = match providers.provide(&provider, given.clone(), give) {
            Some(providing) => host.run(providing).await,
            None => Err(format!("there's no data provider {provider:?} any more")),
        };
        let gave = told.borrow().run_gave;
        let ends = ran.is_ok() || mode == Mode::Once;
        told.send_modify(|told| {
            told.ended = ends;
            match ran {
                Err(why) => told.failed = Some(why),
                // Why an earlier run failed no longer matters.
                Ok(()) if !told.run_wrong => told.failed = None,
                Ok(()) => {}
            }
        });
        if ends {
            return;
        }
        if gave {
            wait = SOONEST;
        }
        host.sleep(wait).await;
        wait = (2 * wait).min(LATEST);
        providers = Rc::new(host.providers());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;
    use tokio::time::{Instant, sleep};

    use super::*;
    use crate::layout::Layout;

    /// What a run does: gives each of these, after so many ms, then ends as it says, or goes on for ever.
    type Does = (Vec<(u64, Result<Value, String>)>, Option<Result<(), String>>);

    /// Each time data showed, the source that had given its anew, and when.
    type Shown = Rc<RefCell<Vec<(Option<String>, Instant)>>>;

    #[derive(Default)]
    struct Runs {
        count: AtomicUsize,
        /// What each run was given and when.
        started: Mutex<Vec<(Value, Instant)>>,
        going: AtomicUsize,
    }

    /// Counts a run as going on till it's dropped.
    struct Going(Arc<Runs>);

    impl Drop for Going {
        fn drop(&mut self) {
            self.0.going.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct Fake {
        /// What the run that comes after so many others does.
        does: fn(usize) -> Does,
        runs: Arc<Runs>,
        values: Rc<RefCell<Values>>,
        shown: Shown,
    }

    impl DataHost for Fake {
        fn providers(&self) -> ProviderRegistry {
            let mut registry = ProviderRegistry::default();
            for (name, mode) in [("list", Mode::Once), ("watch", Mode::Stream)] {
                let (does, runs) = (self.does, self.runs.clone());
                registry.register(name.into(), mode, Box::new(move |given, mut give| {
                    let runs = runs.clone();
                    Box::pin(async move {
                        runs.started.lock().unwrap().push((given, Instant::now()));
                        let (gives, ends) = does(runs.count.fetch_add(1, Ordering::SeqCst));
                        runs.going.fetch_add(1, Ordering::SeqCst);
                        let _going = Going(runs);
                        for (after, given) in gives {
                            sleep(Duration::from_millis(after)).await;
                            give(given);
                        }
                        match ends {
                            Some(ended) => ended,
                            None => std::future::pending().await,
                        }
                    })
                }));
            }
            registry
        }

        fn run(&self, providing: Providing) -> Local<Result<(), String>> {
            providing
        }

        fn spawn(&self, task: Local<()>) {
            tokio::task::spawn_local(task);
        }

        fn sleep(&self, time: Duration) -> Local<()> {
            Box::pin(sleep(time))
        }

        fn values(&self) -> Values {
            self.values.borrow().clone()
        }

        fn show(&self, _: Data, reloaded: Option<&str>) {
            self.shown.borrow_mut().push((reloaded.map(String::from), Instant::now()));
        }
    }

    struct World {
        sources: Rc<Sources>,
        runs: Arc<Runs>,
        values: Rc<RefCell<Values>>,
        shown: Shown,
    }

    fn definitions(data: Value) -> Definitions {
        let layout = Layout::new(json!({"type": "stack", "children": [{"type": "select", "id": "board", "options": ["A"]}, {"type": "input", "id": "q"}]}));
        Definitions::read(&data, &layout).unwrap()
    }

    /// Sources of [data], open but not showing.
    fn world(data: Value, does: fn(usize) -> Does) -> World {
        let (runs, values, shown) = (Arc::<Runs>::default(), Rc::<RefCell<Values>>::default(), Rc::default());
        let sources = Sources::new(Fake { does, runs: runs.clone(), values: values.clone(), shown: Rc::clone(&shown) });
        sources.open(definitions(data));
        World { sources, runs, values, shown }
    }

    impl World {
        fn hold(&self, id: &str, value: &str, typing: bool) {
            self.values.borrow_mut().insert(id.into(), value.into());
            self.sources.changed(&[id.into()], typing);
        }

        /// What each run since the last asked for was given.
        fn started(&self) -> Vec<Value> {
            self.runs.started.lock().unwrap().drain(..).map(|(given, _)| given).collect()
        }

        /// What the source [name] last gave, whether it's running (dimmed) and why it failed.
        fn fed(&self, name: &str) -> (Option<Value>, bool, Option<String>) {
            let Datum::Source(fed) = &self.sources.data()[name] else { panic!("{name} isn't a source") };
            (fed.gave.as_deref().cloned(), fed.running, fed.failed.clone())
        }

        fn going(&self) -> usize {
            self.runs.going.load(Ordering::SeqCst)
        }
    }

    async fn after(ms: u64) {
        sleep(Duration::from_millis(ms)).await;
    }

    async fn local(test: impl Future<Output = ()>) {
        tokio::task::LocalSet::new().run_until(test).await;
    }

    fn wrong() -> Result<Value, String> {
        Err("oops".into())
    }

    fn offline() -> Option<Result<(), String>> {
        Some(Err("offline".into()))
    }

    // ART-8
    #[tokio::test(start_paused = true)]
    async fn sources_run_with_what_components_hold_as_that_changes() {
        local(async {
            let w = world(json!({"boards": {"source": "list"}, "jobs": {"source": "list", "with": {"of": "$board", "n": 1}}, "typed": {"source": "list", "with": {"q": "$q"}}, "v": {"value": 1}}),
                |n| (vec![(0, Ok(json!(n)))], Some(Ok(()))));
            w.hold("q", "", false);
            after(1).await;
            assert!(w.started().is_empty(), "it doesn't show yet");
            w.sources.shown();
            after(1).await;
            assert_eq!(w.started(), [json!({}), json!({"q": ""})], "the select has nothing yet");
            w.hold("board", "A", false);
            w.hold("board", "A", false);
            after(1).await;
            assert_eq!(w.started(), [json!({"of": "A", "n": 1})]);
            for typed in ["x", "xy", "xyz"] {
                w.hold("q", typed, true);
                after(200).await;
            }
            assert!(w.started().is_empty(), "it's still being typed");
            after(101).await;
            assert_eq!(w.started(), [json!({"q": "xyz"})]);
            w.sources.acted();
            w.sources.refresh();
            after(1).await;
            assert_eq!(w.started().len(), 6);
        }).await;
    }

    // ART-8, ART-9
    #[tokio::test(start_paused = true)]
    async fn only_a_sources_latest_run_counts() {
        local(async {
            let w = world(json!({"jobs": {"source": "list"}}), |n| match n {
                0 => (vec![(500, Ok(json!(0)))], Some(Ok(()))),
                1 => (vec![(100, Ok(json!(1)))], Some(Ok(()))),
                2 => (vec![], offline()),
                _ => (vec![(10, Ok(json!(3)))], Some(Ok(()))),
            });
            w.sources.shown();
            assert_eq!(w.fed("jobs"), (None, true, None));
            after(10).await;
            w.sources.refresh();
            after(150).await;
            assert_eq!(w.fed("jobs"), (Some(json!(1)), false, None));
            after(1000).await;
            assert_eq!((w.fed("jobs"), w.going()), ((Some(json!(1)), false, None), 0));
            assert_eq!(w.shown.borrow().iter().map(|(reloaded, _)| reloaded.as_deref()).collect::<Vec<_>>(), [None, None, Some("jobs")]);

            w.sources.refresh();
            assert_eq!(w.fed("jobs"), (Some(json!(1)), true, None));
            after(5000).await;
            assert_eq!((w.fed("jobs"), w.started().len()), ((Some(json!(1)), false, Some("offline".into())), 3), "it isn't run again by itself");
            w.sources.refresh();
            after(5).await;
            assert_eq!(w.fed("jobs"), (Some(json!(1)), true, Some("offline".into())));
            after(10).await;
            assert_eq!(w.fed("jobs"), (Some(json!(3)), false, None));
        }).await;
    }

    // ART-11, ART-13
    #[tokio::test(start_paused = true)]
    async fn a_stream_runs_while_it_shows_and_once_finished_again_on_a_refresh() {
        local(async {
            let w = world(json!({"live": {"source": "watch", "with": {"q": "$q"}}}), |n| (vec![(0, Ok(json!(n)))], (n == 3).then_some(Ok(()))));
            w.hold("q", "a", false);
            w.sources.shown();
            after(1).await;
            w.sources.acted();
            w.sources.refresh();
            w.hold("q", "a", false);
            after(1).await;
            assert_eq!((w.started(), w.going()), (vec![json!({"q": "a"})], 1));
            w.hold("q", "b", false);
            after(1).await;
            assert_eq!((w.started(), w.going()), (vec![json!({"q": "b"})], 1), "the first goes on");
            w.sources.gone();
            w.hold("q", "c", false);
            w.sources.refresh();
            after(1).await;
            assert_eq!((w.started().len(), w.going()), (0, 0));
            w.sources.shown();
            after(1).await;
            assert_eq!((w.started(), w.going()), (vec![json!({"q": "c"})], 1));

            w.sources.shown();
            after(5000).await;
            assert_eq!((w.started().len(), w.going(), w.fed("live")), (1, 0, (Some(json!(3)), false, None)), "it finished");
            w.sources.acted();
            after(1).await;
            assert!(w.started().is_empty());
            w.sources.refresh();
            assert!(!w.fed("live").1, "it's the same value");
            after(1).await;
            assert_eq!((w.started().len(), w.going()), (1, 1));

            let World { sources, runs, .. } = w;
            drop(sources);
            after(1).await;
            assert_eq!(runs.going.load(Ordering::SeqCst), 0);
        }).await;
    }

    // ART-13
    #[tokio::test(start_paused = true)]
    async fn a_stream_that_fails_starts_again_later_each_time_till_it_gives_data() {
        local(async {
            let w = world(json!({"live": {"source": "watch"}}), |n| match n {
                7 => (vec![(0, Ok(json!(1)))], offline()),
                0..9 => (vec![], offline()),
                _ => (vec![], None),
            });
            w.sources.shown();
            after(200_000).await;
            let started = w.runs.started.lock().unwrap();
            assert_eq!(started.windows(2).map(|pair| (pair[1].1 - pair[0].1).as_secs()).collect::<Vec<_>>(), [1, 2, 4, 8, 16, 30, 30, 1, 2]);
        }).await;
    }

    // ART-11
    #[tokio::test(start_paused = true)]
    async fn a_stream_waiting_to_start_again_never_does_once_its_stopped() {
        local(async {
            let failing = async || {
                let w = world(json!({"live": {"source": "watch"}}), |_| (vec![], offline()));
                w.sources.shown();
                after(500).await;
                assert_eq!((w.started().len(), w.going()), (1, 0), "it isn't waiting");
                w
            };
            let gone = failing().await;
            gone.sources.gone();
            after(100_000).await;
            assert!(gone.started().is_empty(), "it started once it no longer showed");

            let World { sources, runs, .. } = failing().await;
            drop(sources);
            after(100_000).await;
            assert_eq!(runs.count.load(Ordering::SeqCst), 1, "it started once dropped");
        }).await;
    }

    // ART-12, ART-13
    #[tokio::test(start_paused = true)]
    async fn what_a_stream_last_gave_stays_with_whats_wrong_till_it_gives_more() {
        local(async {
            let w = world(json!({"live": {"source": "watch", "with": {"q": "$q"}}}), |n| match n {
                0 => (vec![(0, Ok(json!(1))), (200, wrong()), (200, Ok(json!(2)))], offline()),
                1 => (vec![], Some(Ok(()))),
                2 => (vec![(500, wrong()), (500, Ok(json!(3))), (500, wrong())], Some(Ok(()))),
                _ => (vec![], Some(Ok(()))),
            });
            w.hold("q", "a", false);
            w.sources.shown();
            let expect = async |ms: u64, gave: i32, dimmed: bool, failed: Option<&str>| {
                after(ms).await;
                assert_eq!(w.fed("live"), (Some(json!(gave)), dimmed, failed.map(String::from)));
            };
            expect(50, 1, false, None).await;
            expect(200, 1, false, Some("oops")).await;
            expect(300, 2, false, Some("offline")).await;
            expect(1000, 2, false, None).await; // it finished
            w.hold("q", "b", false);
            expect(400, 2, true, None).await;
            expect(200, 2, true, Some("oops")).await;
            expect(500, 3, false, None).await;
            expect(5000, 3, false, Some("oops")).await;
            w.sources.refresh();
            expect(1, 3, false, None).await;
        }).await;
    }

    // ART-12
    #[tokio::test(start_paused = true)]
    async fn at_most_ten_of_a_streams_data_show_a_second_the_last_among_them() {
        local(async {
            let w = world(json!({"live": {"source": "watch"}}), |_| ((0..=100).map(|n| (10, Ok(json!(n)))).collect(), Some(Ok(()))));
            w.sources.shown();
            after(2000).await;
            assert_eq!(w.fed("live").0, Some(json!(100)));
            let shown: Vec<_> = w.shown.borrow().iter().filter(|(reloaded, _)| reloaded.is_some()).map(|(_, at)| *at).collect();
            assert!(shown.len() >= 10, "only {} shown in a second", shown.len());
            let between: Vec<_> = shown.windows(2).map(|pair| pair[1] - pair[0]).collect();
            assert!(between.iter().all(|time| *time >= Duration::from_millis(100)), "{between:?}");
        }).await;
    }

    // ART-5, ART-9
    #[tokio::test(start_paused = true)]
    async fn a_source_saved_as_it_was_keeps_what_it_gave_and_goes_on() {
        local(async {
            let w = world(json!({"jobs": {"source": "list"}, "live": {"source": "watch"}}), |_| (vec![(0, Ok(json!(1)))], None));
            w.sources.shown();
            after(1).await;
            w.started();
            w.sources.define(definitions(json!({"jobs": {"source": "list"}, "live": {"source": "watch"}, "more": {"source": "list", "with": {"n": 1}}})));
            w.sources.start_new();
            after(1).await;
            assert_eq!((w.started(), w.fed("jobs").0, w.fed("live").0), (vec![json!({"n": 1})], Some(json!(1)), Some(json!(1))));

            w.sources.define(definitions(json!({"live": {"source": "watch", "with": {"n": 2}}})));
            assert_eq!(w.fed("live"), (None, false, None));
            w.sources.start_new();
            after(1).await;
            assert_eq!((w.started(), w.fed("live").0), (vec![json!({"n": 2})], Some(json!(1))));

            w.sources.open(definitions(json!({"live": {"source": "watch", "with": {"n": 2}}})));
            after(1).await;
            assert_eq!((w.fed("live").0, w.started().len()), (None, 0), "it's another layout's");
        }).await;
    }

    // ART-9
    #[tokio::test(start_paused = true)]
    async fn a_source_whose_provider_is_gone_fails() {
        local(async {
            let w = world(json!({"jobs": {"source": "sweep"}}), |_| (vec![], None));
            w.sources.shown();
            after(1).await;
            assert_eq!(w.fed("jobs"), (None, false, Some("there's no data provider \"sweep\" any more".into())));
        }).await;
    }
}
