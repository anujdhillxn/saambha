//! Requests to a Saambha server elsewhere, over HTTPS checked against the CA it's given, and the events it streams.

use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::de::DeserializeOwned;
use serde_json::Value;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A stream says something at least every 20 seconds: one silent for longer is cut off.
const SILENCE: Duration = Duration::from_secs(45);

/// Why a request came to nothing.
#[derive(Debug)]
pub enum Failure {
    /// It never got to the server.
    Unsent(String),
    /// The connection was lost with it on its way, so it may have been done.
    Cut(String),
    /// The server's own answer.
    Refused(StatusCode, String),
    /// An answer that isn't what the API says.
    Garbled(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failure::Unsent(why) | Failure::Cut(why) | Failure::Refused(_, why) | Failure::Garbled(why) => f.write_str(why),
        }
    }
}

impl From<reqwest::Error> for Failure {
    fn from(error: reqwest::Error) -> Failure {
        let why = std::iter::successors(Some(&error as &dyn std::error::Error), |error| error.source()).last().expect("the error itself");
        let why = format!("{error}: {why}");
        if error.is_connect() { Failure::Unsent(why) } else { Failure::Cut(why) }
    }
}

pub type Answered<T> = Result<T, Failure>;

/// None for what the server says isn't there.
pub fn if_there<T>(answer: Answered<T>) -> Answered<Option<T>> {
    match answer {
        Err(Failure::Refused(StatusCode::NOT_FOUND, _)) => Ok(None),
        answer => answer.map(Some),
    }
}

pub struct Client {
    http: reqwest::Client,
    /// With no slash at its end.
    url: String,
}

impl Client {
    /// One for the server at [url], trusting only the certificates in [ca], a PEM file's text.
    pub fn new(url: &str, ca: &[u8]) -> Result<Client, String> {
        let parsed = reqwest::Url::parse(url).map_err(|e| format!("{url:?} isn't a URL: {e}"))?;
        if parsed.scheme() != "https" || parsed.host().is_none() {
            return Err(format!("{url:?} isn't an https:// URL"));
        }
        if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(format!("{url:?} is more than a server's address: give https://<host>:<port>"));
        }
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_slice_iter(ca) {
            certificate.map_err(|e| e.to_string()).and_then(|certificate| roots.add(certificate).map_err(|e| e.to_string()))
                .map_err(|e| format!("the CA certificate can't be read: {e}"))?;
        }
        if roots.is_empty() {
            return Err("the CA certificate's file holds no certificate".into());
        }
        let tls = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions().expect("ring's protocol versions").with_root_certificates(roots).with_no_client_auth();
        let http = reqwest::Client::builder().tls_backend_preconfigured(tls).connect_timeout(CONNECT_TIMEOUT).no_proxy().build().map_err(|e| e.to_string())?;
        Ok(Client { http, url: parsed.as_str().trim_end_matches('/').into() })
    }

    async fn send(&self, method: Method, path: &str, body: Option<&Value>) -> Answered<Response> {
        let mut request = self.http.request(method, format!("{}/{path}", self.url));
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let said = response.text().await.unwrap_or_default();
        let why = serde_json::from_str::<Value>(&said).ok().and_then(|said| said["detail"].as_str().map(String::from));
        Err(Failure::Refused(status, why.unwrap_or_else(|| format!("Saambha refused it (HTTP {status})"))))
    }

    /// What [method] [path], with [body] if there's one, answers.
    pub async fn ask<T: DeserializeOwned>(&self, method: Method, path: &str, body: Option<&Value>) -> Answered<T> {
        let answer = self.send(method, path, body).await?.bytes().await?;
        serde_json::from_slice(&answer).map_err(|e| Failure::Garbled(format!("{path}: {e}")))
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Answered<T> {
        self.ask(Method::GET, path, None).await
    }

    pub async fn events(&self, method: Method, path: &str, body: Option<&Value>) -> Answered<Events> {
        Ok(Events { response: self.send(method, path, body).await?, read: Vec::new() })
    }
}

/// The events of a stream as they come.
pub struct Events {
    response: Response,
    read: Vec<u8>,
}

impl Events {
    /// The next event's name and data: None once the server has ended the stream.
    pub async fn next(&mut self) -> Answered<Option<(String, Value)>> {
        loop {
            while let Some(end) = self.read.windows(2).position(|two| two == b"\n\n") {
                let event: Vec<u8> = self.read.drain(..end + 2).collect();
                if let Some(event) = read(&String::from_utf8_lossy(&event)) {
                    return Ok(Some(event));
                }
            }
            let more = tokio::time::timeout(SILENCE, self.response.chunk()).await.map_err(|_| Failure::Cut("the stream went silent".into()))??;
            match more {
                Some(more) => self.read.extend_from_slice(&more),
                None => return Ok(None),
            }
        }
    }
}

/// The name and data of [event]: None for a comment, which only keeps the stream alive.
fn read(event: &str) -> Option<(String, Value)> {
    let field = |name: &str| event.lines().find_map(|line| line.strip_prefix(name)).map(str::trim);
    Some((field("event:")?.into(), serde_json::from_str(field("data:")?).ok()?))
}

#[cfg(test)]
mod tests {
    use super::super::remote::tests::ca;
    use super::*;

    // SRV-4
    #[test]
    fn only_an_https_servers_address_is_connected_to_with_a_ca_certificate_that_can_be_read() {
        for good in ["https://localhost:8765", "https://10.0.0.2:8765/", "https://[::1]:1", "https://box.example"] {
            assert!(Client::new(good, &ca()).is_ok(), "{good}");
        }
        for wrong in ["", "localhost:8765", "http://localhost:8765", "https://", "https://a:b", "https://a/x", "https://a?b", "https://a#b"] {
            assert!(Client::new(wrong, &ca()).is_err(), "{wrong}");
        }
        for ca in ["", "not one", "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n"] {
            assert!(Client::new("https://localhost:8765", ca.as_bytes()).is_err(), "{ca}");
        }
    }

    #[test]
    fn an_event_is_read_and_a_comment_isnt() {
        assert_eq!(read("event: status\ndata: {\"a\":1}\n\n"), Some(("status".into(), serde_json::json!({ "a": 1 }))));
        assert_eq!(read(": still here\n\n"), None);
    }
}
