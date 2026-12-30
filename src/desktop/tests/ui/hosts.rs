use saambha::settings::Ssh;
use saambha::ui::desktop::Desktop;
use saambha::ui::hosts::{Form, Host, Hosts};
use saambha::ui::panel::Asks;
use saambha::ui::server::Address;

use super::*;

pub(super) fn hosts(dir: &Path) -> Rc<Hosts> {
    Rc::new(Hosts::new("desk".into(), Host::Here, Saved::new(dir.join("hosts.json"))))
}

/// Those of a panel in nothing that heeds it.
pub(super) fn asks() -> Asks {
    Asks { close: Box::new(|| {}), pop: Box::new(|| {}), logs: Box::new(|| {}), resized: Box::new(|| {}), switch: Box::new(|_| {}) }
}

fn click(widget: &gtk::Widget) {
    widget.downcast_ref::<gtk::Button>().unwrap().emit_clicked();
}

fn words(widget: &gtk::Widget) -> String {
    first_of::<gtk::Label>(widget).unwrap().label().into()
}

fn popup(card: &gtk::Widget) -> gtk::Widget {
    first_of::<gtk::Popover>(&find(card, "host").unwrap()).unwrap().upcast()
}

/// The hosts offered, by name.
fn offered(card: &gtk::Widget) -> Vec<String> {
    all(&popup(card), "item").iter().map(words).filter(|label| label != "+ Add host").collect()
}

/// SRV-10: what's typed is saved once it can be, listed with a button to remove it, and refused with a reason till then.
pub(super) fn hosts_are_saved_and_removed_in_the_header(w: &World) -> Result<(), String> {
    let host = find(&find(&w.card, "header").unwrap(), "host").unwrap();
    assert_eq!(words(&host), "desk");
    click(&host);
    assert_eq!(offered(&w.card), ["desk"]);
    let popup = popup(&w.card);
    let reveal = all(&popup, "item").into_iter().find(|button| words(button) == "+ Add host").unwrap();
    let form = find(&popup, "add-host").unwrap();
    assert!(!form.get_visible() && reveal.get_visible());
    click(&reveal);
    assert!(form.get_visible());
    let entries: Vec<gtk::Entry> = entries_in(&popup);
    let (add, wrong) = (find(&popup, "primary").unwrap(), find(&popup, "wrong").unwrap());
    let fill = |texts: [&str; 4]| for (entry, text) in entries.iter().zip(texts) { entry.set_text(text); };

    for typed in [["", "Work", "", ""], ["me@box", "", "0", ""], ["me@box", "", "ssh", ""]] {
        fill(typed);
        click(&add);
        assert!(wrong.get_visible() && offered(&w.card).len() == 1, "{typed:?} is saved");
    }
    fill(["me@box", "A machine with a rather long name", "9000", "~/saambha"]);
    click(&add);
    assert!(!wrong.get_visible() && entries.iter().all(|entry| entry.text().is_empty()));
    assert!(!form.get_visible() && reveal.get_visible());
    click(&reveal);
    fill(["me@box", "", "", ""]);
    click(&add);
    assert!(wrong.get_visible(), "saved twice");
    assert_eq!(offered(&w.card), ["desk", "A machine with a rather long name"]);

    let removes: Vec<_> = all(&popup, "icon").into_iter().filter(|b| b.tooltip_text().as_deref() == Some("Remove")).collect();
    assert_eq!(removes.len(), 1, "only saved ones are removed");
    click(&removes[0]);
    assert_eq!(offered(&w.card), ["desk"]);
    fill([""; 4]);
    let popup = popup.downcast::<gtk::Popover>().unwrap();
    popup.popdown();
    click(&host);
    assert!(!form.get_visible() && reveal.get_visible());
    popup.popdown();
    Ok(())
}

fn entries_in(widget: &gtk::Widget) -> Vec<gtk::Entry> {
    if let Some(entry) = widget.downcast_ref::<gtk::Entry>() { return vec![entry.clone()]; }
    std::iter::successors(widget.first_child(), |child| child.next_sibling()).flat_map(|child| entries_in(&child)).collect()
}


/// A Saambha in [dir] whose one conversation starts with [said].
fn saambha(dir: &Path, said: &str, vars: &[(&str, String)]) -> (Settings, std::sync::Arc<saambha::services::Services>) {
    let vars: HashMap<String, String> = vars.iter().map(|(name, value)| (format!("SAAMBHA_{name}"), value.clone()))
        .chain([("SAAMBHA_LOG_FILE".to_string(), dir.join("saambha.log").display().to_string())]).collect();
    let settings = Settings::new(dir, dir, |name| vars.get(name).cloned()).unwrap();
    seed_history(&settings.database, &[json!({"session": said, "time": 1, "said": said, "reply": "ok"}).to_string()]);
    std::fs::write(&settings.log_file, format!("log of {said}\n")).unwrap();
    let services = compose::services(&settings, false).unwrap();
    services.resume(said);
    (settings, services)
}

/// SRV-11, SRV-12: another machine's Saambha takes the place of this one's in the card and the window, and back, with no
/// tunnel left; one that can't be reached leaves the one shown, saying why.
pub(super) fn another_host_is_shown_in_place() -> Result<(), String> {
    let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(std::process::Command::new("bash").arg(repo.join("../../scripts/gen_certs.sh")).arg(there.path()).output().unwrap().status.success());
    std::fs::copy(repo.join("tests/fakes/ssh"), there.path().join("ssh")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::write(there.path().join("port"), port.to_string()).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (remote_settings, remote) = saambha(there.path(), "far away", &[("PORT", port.to_string())]);
    runtime.block_on(compose::start(&remote_settings, remote.clone())).unwrap();
    let (settings, local) = saambha(here.path(), "right here", &[("SSH_BIN", there.path().join("ssh").display().to_string())]);
    let hosts = hosts(here.path());
    for (destination, name) in [("me@box", "Work"), ("down", "")] {
        hosts.add(Form { destination: destination.into(), name: name.into(), ..Form::default() }).unwrap();
    }

    let app = gtk::Application::builder().application_id("org.saambha.HostsTest").flags(gtk::gio::ApplicationFlags::NON_UNIQUE).build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let kept = |name: &str| here.path().join(name);
    let desktop = Desktop::start(&app, Server::new(local.clone(), runtime.handle().clone(), &settings).into(), hosts.clone(),
                                 Saved::new(kept("dot.json")), Saved::new(kept("conversations.json")), Saved::new(kept("window.json")), true);
    let card = || app.windows().iter().find_map(|window| find(window.upcast_ref(), "card"));
    let title = || card().and_then(|card| find(&find(&card, "header")?, "title")).map(|title| words(&title)).unwrap_or_default();
    let message = || words(&find(&card().unwrap(), "said").unwrap());
    let shows = |said: &str, host: &str| {
        wait_for(|| title() == said, said);
        assert_eq!((message(), words(&find(&card().unwrap(), "host").unwrap())), (said.to_string(), host.to_string()));
    };
    let pick = |name: &str| {
        let card = card().unwrap();
        click(&find(&card, "host").unwrap());
        click(all(&popup(&card), "item").iter().find(|item| words(item) == name).unwrap());
    };
    let tunnels = || std::fs::read_to_string(there.path().join("tunnels")).unwrap_or_default().lines().map(String::from).collect::<Vec<_>>();
    let running = |pid: &str| Path::new("/proc").join(pid).exists();
    let logged = || app.windows().iter().find(|window| window.widget_name() == "logs").and_then(|window| first_of::<gtk::TextView>(window.upcast_ref()))
        .map(|view| view.buffer()).map(|text| text.text(&text.start_iter(), &text.end_iter(), false).to_string()).unwrap_or_default();

    shows("right here", "desk");
    click(&button(&card().unwrap(), "Logs").unwrap());
    wait_for(|| logged().contains("log of right here"), "the log");
    let typed = first_of::<gtk::TextView>(&card().unwrap()).unwrap().buffer();
    typed.set_text("for this machine");
    let released = card().unwrap().downgrade();
    pick("Work");
    assert!(title() == "right here" && hosts.seen(&Activity::default()).model_cold.is_some(), "it stays while connecting");
    shows("far away", "Work");
    wait_for(|| released.upgrade().is_none(), "the panel left to be released");
    assert_eq!(typed.char_count(), 0, "what's typed stays with its conversation");
    wait_for(|| logged().contains("log of far away") && !logged().contains("log of right here"), "the other log");
    assert!(running(&tunnels()[0]));

    pick("down");
    let toast = || find(&card().unwrap(), "toast").filter(|toast| toast.get_visible()).map(|toast| words(&toast)).unwrap_or_default();
    wait_for(|| toast().contains("No route to host"), "why it can't be shown");
    shows("far away", "Work");

    click(&button(&card().unwrap(), "Pop out").unwrap());
    pick("desk");
    shows("right here", "desk");
    assert!(button(&card().unwrap(), "Maximize").unwrap().get_visible(), "it stays in its window");
    wait_for(|| !running(&tunnels()[0]), "the tunnel to end");
    assert_eq!(typed.text(&typed.start_iter(), &typed.end_iter(), false), "for this machine");

    pick("Work");
    pick("desk"); // before it's connected
    while glib::MainContext::default().iteration(false) {}
    shows("right here", "desk");
    pick("Work");
    shows("far away", "Work");
    assert_eq!(hosts.shown(), Host::There(Address::Ssh(Ssh { dest: "me@box".into(), port: None, bin: "saambha".into() })));
    runtime.block_on(desktop.disconnect().unwrap().close());
    wait_for(|| tunnels().iter().all(|tunnel| !running(tunnel)), "every tunnel to end");
    for window in app.windows() { window.destroy(); }
    Ok(())
}
