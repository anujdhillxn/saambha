//! The Saambhas the UI can show: the one it started with, and those on other machines saved to reach over SSH.

use std::cell::RefCell;

use serde::{Deserialize, Serialize};

use crate::settings::{REMOTE_BIN, Ssh};
use crate::status::Activity;
use crate::ui::saved::Saved;
use crate::ui::server::Address;

const CONNECTING: &str = "Connecting…";

#[derive(Clone, Debug, PartialEq)]
pub enum Host {
    /// The server in this process.
    Here,
    There(Address),
}

/// A machine saved to reach over SSH.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedHost {
    pub destination: String,
    pub name: Option<String>,
    pub remote_port: Option<u16>,
    pub remote_binary: Option<String>,
}

impl SavedHost {
    fn ssh(&self) -> Ssh {
        Ssh { dest: self.destination.clone(), port: self.remote_port, bin: self.remote_binary.clone().unwrap_or_else(|| REMOTE_BIN.into()) }
    }

    fn label(&self) -> &str {
        self.name.as_ref().unwrap_or(&self.destination)
    }
}

/// What's typed to save a host.
#[derive(Default)]
pub struct Form {
    pub destination: String,
    pub name: String,
    pub remote_port: String,
    pub remote_binary: String,
}

impl Form {
    fn read(self) -> Result<SavedHost, String> {
        let given = |text: String| Some(text.trim().to_string()).filter(|text| !text.is_empty());
        let destination = given(self.destination).ok_or("Enter a destination, as ssh takes it: [user@]host")?;
        if destination.starts_with('-') || destination.contains(char::is_whitespace) {
            return Err(format!("{destination:?} isn't a destination ssh takes: [user@]host"));
        }
        let remote_port = given(self.remote_port).map(|port| match port.parse() {
            Ok(port) if port != 0 => Ok(port),
            _ => Err("The remote port is a number from 1 to 65535"),
        }).transpose()?;
        Ok(SavedHost { destination, name: given(self.name), remote_port, remote_binary: given(self.remote_binary) })
    }
}

/// A host to pick.
#[derive(Debug, PartialEq)]
pub struct Choice {
    pub host: Host,
    pub label: String,
    /// Its destination, by which it's removed, if it's a saved one.
    pub saved: Option<String>,
}

pub struct Hosts {
    hostname: String,
    first: Host,
    saved: Saved<Vec<SavedHost>>,
    shown: RefCell<Host>,
    connecting: RefCell<Option<Host>>,
}

impl Hosts {
    /// Those kept in [saved], and the [first] shown.
    pub fn new(hostname: String, first: Host, saved: Saved<Vec<SavedHost>>) -> Hosts {
        Hosts { hostname, shown: RefCell::new(first.clone()), first, saved, connecting: RefCell::default() }
    }

    pub fn shown(&self) -> Host {
        self.shown.borrow().clone()
    }

    pub(super) fn show(&self, host: Host) {
        self.shown.replace(host);
        self.connecting.take();
    }

    /// The host being connected to, while the one shown stays, or none.
    pub(super) fn connect(&self, host: Option<Host>) {
        self.connecting.replace(host);
    }

    /// [activity] of the host shown, as the dot and the window's header, which stands in for it, show it.
    pub fn seen(&self, activity: &Activity) -> Activity {
        match *self.connecting.borrow() {
            Some(_) => Activity { model_cold: Some(CONNECTING.into()), ..Activity::default() },
            None => activity.clone(),
        }
    }

    fn kept(&self) -> Vec<SavedHost> {
        self.saved.load().unwrap_or_default()
    }

    /// The first, unless it's saved too, then those saved.
    pub fn choices(&self) -> Vec<Choice> {
        let saved: Vec<Choice> = self.kept().iter().map(|host| Choice {
            host: Host::There(Address::Ssh(host.ssh())), label: host.label().into(), saved: Some(host.destination.clone()),
        }).collect();
        let first = Some(&self.first).filter(|first| saved.iter().all(|choice| choice.host != **first));
        first.map(|first| Choice { host: first.clone(), label: self.label(first), saved: None }).into_iter().chain(saved).collect()
    }

    pub fn label(&self, host: &Host) -> String {
        match host {
            Host::Here => self.hostname.clone(),
            Host::There(Address::Url { url, .. }) => url.clone(),
            Host::There(Address::Ssh(ssh)) => self.kept().iter().find(|kept| kept.ssh() == *ssh).map_or(&*ssh.dest, SavedHost::label).into(),
        }
    }

    /// Saves the host [form] describes, or says what's wrong with it.
    pub fn add(&self, form: Form) -> Result<(), String> {
        let host = form.read()?;
        let mut kept = self.kept();
        if kept.iter().any(|kept| kept.destination == host.destination) {
            return Err(format!("{} is already saved", host.destination));
        }
        kept.push(host);
        self.saved.save(&kept);
        Ok(())
    }

    pub fn remove(&self, destination: &str) {
        let mut kept = self.kept();
        kept.retain(|host| host.destination != destination);
        self.saved.save(&kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::State;

    fn form(destination: &str, name: &str, remote_port: &str, remote_binary: &str) -> Form {
        Form { destination: destination.into(), name: name.into(), remote_port: remote_port.into(), remote_binary: remote_binary.into() }
    }

    fn over(dest: &str, port: Option<u16>, bin: &str) -> Host {
        Host::There(Address::Ssh(Ssh { dest: dest.into(), port, bin: bin.into() }))
    }

    fn labels(hosts: &Hosts) -> Vec<String> {
        hosts.choices().into_iter().map(|choice| choice.label).collect()
    }

    // SRV-10
    #[test]
    fn hosts_are_kept_across_restarts_till_removed() {
        let dir = tempfile::tempdir().unwrap();
        let hosts = |first| Hosts::new("desk".into(), first, Saved::new(dir.path().join("saambha/hosts.json")));
        let before = hosts(Host::Here);
        assert_eq!(labels(&before), ["desk"]);
        before.add(form(" me@box ", "Work", "9000", "~/saambha")).unwrap();
        before.add(form("lab", " ", "", "")).unwrap();

        let after = hosts(Host::Here);
        let choices = after.choices();
        assert_eq!(labels(&after), ["desk", "Work", "lab"]);
        assert_eq!((choices[1].host.clone(), choices[2].host.clone()), (over("me@box", Some(9000), "~/saambha"), over("lab", None, "saambha")));
        assert_eq!(choices.iter().map(|choice| choice.saved.as_deref()).collect::<Vec<_>>(), [None, Some("me@box"), Some("lab")]);
        after.remove("me@box");
        assert_eq!(labels(&hosts(Host::Here)), ["desk", "lab"]);
        assert_eq!(after.label(&choices[1].host), "me@box", "still shown, it goes by its destination");
    }

    // SRV-10
    #[test]
    fn a_host_that_cant_be_reached_or_is_saved_already_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let hosts = Hosts::new("desk".into(), Host::Here, Saved::new(dir.path().join("hosts.json")));
        hosts.add(form("box", "", "", "")).unwrap();
        for wrong in [form("", "", "", ""), form("  ", "Work", "", ""), form("-oProxyCommand=x", "", "", ""), form("a b", "", "", ""),
                      form("box", "Another", "9000", ""), form(" box", "", "", ""),
                      form("lab", "", "0", ""), form("lab", "", "ssh", ""), form("lab", "", "65536", ""), form("lab", "", "-1", "")] {
            assert!(hosts.add(wrong).is_err());
        }
        assert_eq!(labels(&hosts), ["desk", "box"]);
    }

    // SRV-12
    #[test]
    fn one_started_with_elsewhere_is_listed_once_in_place_of_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        let hosts = |first| Hosts::new("desk".into(), first, Saved::new(dir.path().join("hosts.json")));
        let url = Host::There(Address::Url { url: "https://box:1".into(), ca: Vec::new() });
        hosts(Host::Here).add(form("box", "Work", "", "")).unwrap();

        assert_eq!(labels(&hosts(url)), ["https://box:1", "Work"]);
        assert_eq!(labels(&hosts(over("me@lab", None, "saambha"))), ["me@lab", "Work"]);
        assert_eq!(labels(&hosts(over("box", None, "saambha"))), ["Work"]);
        assert_eq!(labels(&hosts(over("box", Some(9000), "saambha"))), ["box", "Work"]);
    }

    // SRV-11
    #[test]
    fn while_connecting_whatever_goes_on_the_dot_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let hosts = Hosts::new("desk".into(), Host::Here, Saved::new(dir.path().join("hosts.json")));
        let busy = Activity { speaking: true, ..Activity::default() };

        hosts.connect(Some(over("box", None, "saambha")));
        assert_eq!(hosts.seen(&busy).look(), (State::Cold, CONNECTING.into()));
        assert_eq!(hosts.shown(), Host::Here);
        hosts.show(over("box", None, "saambha"));
        assert_eq!(hosts.seen(&busy).look().0, State::Working);
    }
}
