use std::sync::OnceLock;
use std::time::Duration;

/// Single shared HTTP/TLS client across all workspace crates to avoid
/// duplicating rustls root certificate stores and Hyper connection pools.
pub fn shared_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent("LastWave-Desktop/1.0 (https://github.com/clash-projects/lastwave-desktop)")
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(15))
            .tcp_nodelay(true)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}
