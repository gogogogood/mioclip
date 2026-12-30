//! HTTP clients use the same certificate trust as the host operating system.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig},
};

const MAX_CACHED_AGENTS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AgentPolicy {
    General,
    HttpsOnly,
    LoopbackNoRedirect,
    Stream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct AgentKey {
    policy: AgentPolicy,
    status_as_error: bool,
    timeout_ms: u64,
    response_timeout_ms: u64,
}

fn duration_ms(d: Duration) -> u64 {
    d.as_millis().min(u128::from(u64::MAX)) as u64
}

pub fn shared_tls_config() -> TlsConfig {
    static TLS: OnceLock<TlsConfig> = OnceLock::new();
    TLS.get_or_init(|| {
        #[allow(deprecated)]
        // Keep lightweight `ring` backend (avoids heavy `aws-lc-rs` C/CMake dep)
        let _ = rustls::crypto::ring::default_provider().install_default();
        TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .build()
    })
    .clone()
}

fn agent_pool() -> &'static Mutex<HashMap<AgentKey, Agent>> {
    static POOL: OnceLock<Mutex<HashMap<AgentKey, Agent>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn get_or_build_agent(key: AgentKey, build: impl FnOnce() -> Agent) -> Agent {
    let mut guard = agent_pool().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(&key) {
        return existing.clone();
    }
    let created = build();
    if guard.len() >= MAX_CACHED_AGENTS {
        guard.clear();
    }
    guard.insert(key, created.clone());
    created
}

pub fn agent(timeout: Duration, status_as_error: bool) -> Agent {
    let key = AgentKey {
        policy: AgentPolicy::General,
        status_as_error,
        timeout_ms: duration_ms(timeout),
        response_timeout_ms: 0,
    };
    get_or_build_agent(key, || {
        Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(status_as_error)
            .tls_config(shared_tls_config())
            .build()
            .into()
    })
}

/// Builds an HTTPS-only HTTP agent that refuses redirects downgrading to plaintext `http://`.
pub fn https_agent(timeout: Duration, status_as_error: bool) -> Agent {
    let key = AgentKey {
        policy: AgentPolicy::HttpsOnly,
        status_as_error,
        timeout_ms: duration_ms(timeout),
        response_timeout_ms: 0,
    };
    get_or_build_agent(key, || {
        Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(status_as_error)
            .https_only(true)
            .tls_config(shared_tls_config())
            .build()
            .into()
    })
}

/// Builds a loopback HTTP agent with redirects disabled so local endpoints cannot
/// redirect requests to external or link-local plaintext HTTP targets.
pub fn loopback_http_agent(timeout: Duration, status_as_error: bool) -> Agent {
    let key = AgentKey {
        policy: AgentPolicy::LoopbackNoRedirect,
        status_as_error,
        timeout_ms: duration_ms(timeout),
        response_timeout_ms: 0,
    };
    get_or_build_agent(key, || {
        Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(status_as_error)
            .max_redirects(0)
            .tls_config(shared_tls_config())
            .build()
            .into()
    })
}

/// Builds an HTTP agent for streaming responses.
///
/// `response_timeout` bounds connect, request send, and waiting for response headers;
/// `max_total_timeout` acts as the hard end-to-end ceiling. Per-chunk idle timeouts are
/// enforced separately by the reader loop because `ureq::timeout_recv_body` caps the
/// entire body duration rather than silence between chunks.
pub fn stream_agent(
    response_timeout: Duration,
    max_total_timeout: Duration,
    status_as_error: bool,
) -> Agent {
    let key = AgentKey {
        policy: AgentPolicy::Stream,
        status_as_error,
        timeout_ms: duration_ms(max_total_timeout),
        response_timeout_ms: duration_ms(response_timeout),
    };
    get_or_build_agent(key, || {
        Agent::config_builder()
            .timeout_connect(Some(response_timeout))
            .timeout_send_request(Some(response_timeout))
            .timeout_send_body(Some(response_timeout))
            .timeout_recv_response(Some(response_timeout))
            .timeout_global(Some(max_total_timeout))
            .http_status_as_error(status_as_error)
            .tls_config(shared_tls_config())
            .build()
            .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_pool_reuses_matching_policy_and_separates_variants() {
        let a1 = agent(Duration::from_secs(7), false);
        let a2 = agent(Duration::from_secs(7), false);
        let a3 = https_agent(Duration::from_secs(7), false);
        let a4 = agent(Duration::from_secs(9), false);

        assert!(std::ptr::eq(a1.config(), a2.config()));
        assert!(!std::ptr::eq(a1.config(), a3.config()));
        assert!(!std::ptr::eq(a1.config(), a4.config()));
    }
}
