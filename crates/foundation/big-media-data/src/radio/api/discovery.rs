//! Radio Browser API server discovery via DNS round-robin and per-call rotation.
//! Falls back to a hard-coded server list if DNS resolution fails.

use big_os_kit::http_client::{RequestHeaders, http_get_bytes_capped};
use log::{debug, info, warn};
use std::net::ToSocketAddrs;

const DNS_DISCOVERY_DOMAIN: &str = "all.api.radio-browser.info";
/// A mirror that hangs is left for the next one after this long, so a search
/// does not wait the client's full timeout on each dead server.
const MIRROR_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Radio-Browser answers with JSON lists well under this.
const MAX_ANSWER_BYTES: u64 = 5 * 1024 * 1024;
const DEFAULT_SERVERS: &[&str] = &[
    "de2.api.radio-browser.info",
    "nl1.api.radio-browser.info",
    "at1.api.radio-browser.info",
    "de1.api.radio-browser.info",
];

fn discover_servers_dns() -> Vec<String> {
    let addrs = match (DNS_DISCOVERY_DOMAIN, 443).to_socket_addrs() {
        Ok(addrs) => addrs,
        Err(error) => {
            warn!("[radio] DNS discovery failed for {DNS_DISCOVERY_DOMAIN}: {error}");
            return Vec::new();
        }
    };

    let mut seen = std::collections::HashSet::new();
    let mut servers = Vec::new();

    for addr in addrs {
        let ip = addr.ip();
        // TLS needs the host name: no certificate names a bare address.
        let Ok(hostname) = dns_lookup::lookup_addr(&ip) else {
            continue;
        };
        let hostname = hostname.trim_end_matches('.').to_string();
        if hostname.ends_with(".api.radio-browser.info") && seen.insert(hostname.clone()) {
            servers.push(hostname);
        }
    }

    if servers.is_empty() {
        warn!("[radio] DNS discovery returned no servers, using defaults");
    } else {
        info!("[radio] discovered {} servers via DNS", servers.len());
    }

    servers
}

pub(super) fn api_servers() -> Vec<String> {
    let discovered = discover_servers_dns();
    let servers = if discovered.is_empty() {
        DEFAULT_SERVERS
            .iter()
            .map(|server| (*server).to_string())
            .collect()
    } else {
        discovered
    };
    rotate_servers(servers)
}

/// The user's raw comma-separated server override (empty = DNS discovery). Cheap
/// settings read, safe on the main thread before spawning the blocking resolve.
pub fn settings_servers_raw(settings: &crate::settings::Settings) -> String {
    settings.get_string(crate::settings::keys::RADIO_API_SERVERS)
}

/// Resolve the API server list from the raw override. Falls back to blocking DNS
/// discovery when no override is set; call this off the main thread.
pub fn api_servers_from_raw(raw: &str) -> Vec<String> {
    let configured: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|server| !server.is_empty())
        .map(String::from)
        .collect();
    if configured.is_empty() {
        api_servers()
    } else {
        rotate_servers(configured)
    }
}

fn rotate_servers(mut servers: Vec<String>) -> Vec<String> {
    if servers.len() <= 1 {
        return servers;
    }
    let offset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as usize);
    let len = servers.len();
    servers.rotate_left(offset % len);
    servers
}

pub(super) fn radio_browser_get_with_fallback(path: &str, servers: &[String]) -> Option<String> {
    for server in servers {
        let url = format!("https://{server}{path}");
        debug!(
            "[radio] trying {}",
            big_media_engines::url::MediaLogTarget(&url)
        );
        let answer = http_get_bytes_capped(
            &url,
            &RequestHeaders::default(),
            MAX_ANSWER_BYTES,
            MIRROR_TIMEOUT,
        );
        match answer {
            Ok(response) if response.status == 200 => match String::from_utf8(response.bytes) {
                Ok(body) => return Some(body),
                Err(_) => {
                    debug!("[radio] server {server} sent text that is not UTF-8, trying next")
                }
            },
            Ok(response) => debug!(
                "[radio] server {server} answered {}, trying next",
                response.status
            ),
            Err(error) => debug!("[radio] server {server} failed ({error}), trying next"),
        }
    }
    warn!("[radio] all servers failed for path: {path}");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_servers_all_valid_hostnames() {
        for server in DEFAULT_SERVERS {
            assert!(
                server.contains("api.radio-browser.info"),
                "invalid server: {server}"
            );
            assert!(
                !server.starts_with("https://"),
                "server should be hostname only: {server}"
            );
        }
    }

    #[test]
    fn rotate_servers_preserves_elements() {
        let original = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let rotated = rotate_servers(original.clone());
        assert_eq!(rotated.len(), 3);
        assert!(rotated.contains(&"a".to_string()));
        assert!(rotated.contains(&"b".to_string()));
        assert!(rotated.contains(&"c".to_string()));
    }

    #[test]
    fn rotate_single_server_unchanged() {
        assert_eq!(rotate_servers(vec!["only".to_string()]), vec!["only"]);
    }

    #[test]
    fn rotate_empty_list_unchanged() {
        assert!(rotate_servers(Vec::new()).is_empty());
    }
}
