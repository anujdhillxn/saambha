//! The HTTP clients Saambha reaches other services with (Ollama, MCP servers).

use std::sync::Arc;

/// A client builder whose HTTPS uses ring, as the rest of the app does, and the system's certificates.
pub fn client() -> reqwest::ClientBuilder {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone()).expect("the system's certificates");
    let tls = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().expect("ring's protocol versions")
        .dangerous().with_custom_certificate_verifier(Arc::new(verifier)).with_no_client_auth();
    reqwest::Client::builder().tls_backend_preconfigured(tls)
}
