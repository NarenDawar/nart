//! Public-address guard for web pages the model asks to read.
//!
//! A web page can tell the model which address to open next, so a page read
//! must never reach this computer or the local network (a router page, a dev
//! server, another app's local API). `public_url` refuses those before every
//! request, redirect hops included (see `NetDoor::get_public_limited`).
//!
//! Known gap, accepted for v1: the address is resolved here and again by the
//! HTTP client, so a host that answers DNS differently the second time (DNS
//! rebinding) could slip past.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

/// The plain message for an address that points at this computer or the
/// local network.
pub const MSG_LOCAL: &str =
    "That address points at this computer or the local network, so it was not opened.";

/// Loopback, private, link-local, unspecified, broadcast, shared (100.64/10)
/// and IPv6 unique-local addresses, including IPv4-mapped ones.
pub(crate) fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => is_local_v6(v6),
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        // 100.64.0.0/10, shared address space
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
}

fn is_local_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || (first & 0xfe00) == 0xfc00 // unique local
        || (first & 0xffc0) == 0xfe80 // link-local
        || ip.to_ipv4_mapped().is_some_and(is_local_v4)
}

/// `localhost`, `*.localhost`, a local IP literal, or no host at all.
pub(crate) fn is_local_host(u: &Url) -> bool {
    match u.host() {
        Some(Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => is_local_v4(ip),
        Some(Host::Ipv6(ip)) => is_local_v6(ip),
        None => true,
    }
}

/// `Ok` when `url` is http(s) and its host only resolves to public addresses.
/// `Err` carries a plain message fit to give the model or the person.
pub async fn public_url(url: &Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only web addresses (http or https) can be opened.".into());
    }
    if is_local_host(url) {
        return Err(MSG_LOCAL.into());
    }
    let Some(Host::Domain(domain)) = url.host() else {
        // A public IP literal: nothing to resolve.
        return Ok(());
    };
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs = tokio::net::lookup_host((domain, port))
        .await
        .map_err(|_| format!("Could not find {domain}."))?;
    let mut any = false;
    for addr in addrs {
        any = true;
        if is_local_ip(addr.ip()) {
            return Err(MSG_LOCAL.into());
        }
    }
    if any {
        Ok(())
    } else {
        Err(format!("Could not find {domain}."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn check(s: &str) -> Result<(), String> {
        public_url(&Url::parse(s).unwrap()).await
    }

    #[tokio::test]
    async fn local_addresses_are_refused() {
        for s in [
            "http://localhost/",
            "http://LOCALHOST./x",
            "http://app.localhost:3000/",
            "http://127.0.0.1/",
            "http://10.0.0.5/",
            "http://172.16.3.4/",
            "http://192.168.1.1/",
            "http://169.254.1.1/",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fc00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:192.168.0.1]/",
        ] {
            assert_eq!(check(s).await, Err(MSG_LOCAL.to_string()), "{s}");
        }
    }

    #[tokio::test]
    async fn other_schemes_are_refused() {
        for s in ["file:///c:/x", "ftp://example.com/", "data:text/plain,hi"] {
            assert!(check(s).await.is_err(), "{s}");
        }
    }

    #[tokio::test]
    async fn a_public_ip_literal_is_allowed() {
        assert_eq!(check("https://93.184.215.14/page").await, Ok(()));
        assert_eq!(check("https://[2606:4700::1111]/").await, Ok(()));
    }

    #[test]
    fn local_ips_are_spotted() {
        assert!(is_local_ip("127.0.0.1".parse().unwrap()));
        assert!(is_local_ip("::ffff:10.1.2.3".parse().unwrap()));
        assert!(!is_local_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_local_ip("2001:4860:4860::8888".parse().unwrap()));
    }
}
