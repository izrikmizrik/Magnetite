//! The internet through the control API, for the assistant and agents (`[ai] web = true`, docs/hosting.md):
//!
//! - `POST /api/v1/web/fetch` `{"url"}`: a page as text (tags dropped, at most [`MAX_PAGE`]).
//! - `POST /api/v1/web/download` `{"url", "name"}`: a file into `downloads/`, a quarantine: at most
//!   [`MAX_DOWNLOAD`], its SHA-256 answered, nothing in it run or loaded. Moving it to `mods/` is the owner's
//!   own step (the Files page, or by hand).
//!
//! Only public addresses: a name that resolves to this computer, the local network or a link-local address is
//! refused (the API itself, a router's page, a cloud's metadata), and so is any redirect.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

/// The largest page read, and the text kept of it.
pub const MAX_PAGE: u64 = 4 * 1024 * 1024;
const MAX_TEXT: usize = 100_000;
/// The largest file downloaded.
pub const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;
pub const QUARANTINE: &str = "downloads";

/// Whether an address is on the public internet.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || a == 0
                || (a == 100 && (64..128).contains(&b)) // carrier-grade NAT, tailnets
                || a >= 224)
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || (first & 0xfe00) == 0xfc00 // unique local
                || (first & 0xffc0) == 0xfe80 // link local
                || (first & 0xff00) == 0xff00
                || v6.to_ipv4_mapped().is_some_and(|v4| !public(IpAddr::V4(v4))))
        }
    }
}

/// Checks a URL: http or https, a host whose every address is public.
pub fn check(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or("only http and https addresses")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') || authority.is_empty() {
        return Err("an address with a host and no user".into());
    }
    let port = if url.starts_with("https") { 443 } else { 80 };
    let host_port = if authority.starts_with('[')
        || authority
            .rsplit_once(':')
            .is_none_or(|(_, p)| p.parse::<u16>().is_err())
    {
        format!("{authority}:{port}")
    } else {
        authority.to_owned()
    };
    let addresses: Vec<_> = host_port
        .to_socket_addrs()
        .map_err(|e| format!("{authority}: {e}"))?
        .collect();
    if addresses.is_empty() || addresses.iter().any(|a| !public(a.ip())) {
        return Err(format!("{authority} isn't a public address"));
    }
    Ok(())
}

fn get(url: &str) -> Result<ureq::Response, String> {
    check(url)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(60))
        // A redirect could lead anywhere: the caller fetches the new address itself, checked again.
        .redirects(0)
        .user_agent("Magnetite-server")
        // Checked again where it connects: a name that resolved to a public address a moment ago and to this
        // computer now still doesn't reach it.
        .resolver(
            |netloc: &str| -> std::io::Result<Vec<std::net::SocketAddr>> {
                let addresses: Vec<_> = netloc.to_socket_addrs()?.collect();
                if addresses.iter().any(|a| !public(a.ip())) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "not a public address",
                    ));
                }
                Ok(addresses)
            },
        )
        .build();
    match agent.get(url).call() {
        Ok(r) if (300..400).contains(&r.status()) => Err(format!(
            "redirected to {}: fetch that address",
            r.header("location").unwrap_or("?")
        )),
        Ok(r) => Ok(r),
        Err(ureq::Error::Status(code, _)) => Err(format!("{url} answered {code}")),
        Err(e) => Err(format!("{url}: {e}")),
    }
}

/// Text of an HTML page: scripts, styles and tags dropped, entities for the common characters, blank runs
/// collapsed.
pub fn text_of(html: &str) -> String {
    let mut out = String::new();
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while i < html.len() {
        if lower[i..].starts_with("<script") || lower[i..].starts_with("<style") {
            let close = if lower[i..].starts_with("<script") {
                "</script>"
            } else {
                "</style>"
            };
            i = lower[i..]
                .find(close)
                .map_or(html.len(), |e| i + e + close.len());
            continue;
        }
        if html.as_bytes()[i] == b'<' {
            let end = html[i..].find('>').map_or(html.len(), |e| i + e + 1);
            let tag = &lower[i..end];
            if [
                "<p", "<br", "<div", "<li", "<h1", "<h2", "<h3", "<tr", "</p", "</div",
            ]
            .iter()
            .any(|t| tag.starts_with(t))
            {
                out.push('\n');
            }
            i = end;
            continue;
        }
        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let mut lines: Vec<String> = Vec::new();
    for line in out.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// `POST /api/v1/web/fetch`.
pub fn fetch(body: &Value) -> Result<Value, (u16, String)> {
    let url = body["url"]
        .as_str()
        .ok_or((400, "send {\"url\"}".to_owned()))?;
    let response = get(url).map_err(|e| (502, e))?;
    let kind = response.content_type().to_owned();
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_PAGE)
        .read_to_end(&mut bytes)
        .map_err(|e| (502, e.to_string()))?;
    let raw = String::from_utf8_lossy(&bytes);
    let mut text = if kind.contains("html") {
        text_of(&raw)
    } else {
        raw.into_owned()
    };
    let cut = text.len() > MAX_TEXT;
    if cut {
        let mut end = MAX_TEXT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    Ok(json!({ "url": url, "type": kind, "text": text, "cut": cut }))
}

/// A file name for the quarantine: the asked one, or the URL's last part; letters, digits, `.-_` only.
fn file_name(url: &str, asked: Option<&str>) -> Result<String, String> {
    let from_url = url
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let name: String = asked
        .unwrap_or(from_url)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let name = name.trim_start_matches('.').to_owned();
    if name.is_empty() || name.len() > 120 {
        return Err("name the file (letters, digits, . - _)".into());
    }
    Ok(name)
}

/// `POST /api/v1/web/download`.
pub fn download(dir: &Path, body: &Value) -> Result<Value, (u16, String)> {
    let url = body["url"]
        .as_str()
        .ok_or((400, "send {\"url\", \"name\"}".to_owned()))?;
    let name = file_name(url, body["name"].as_str()).map_err(|e| (400, e))?;
    let folder = dir.join(QUARANTINE);
    std::fs::create_dir_all(&folder).map_err(|e| (500, e.to_string()))?;
    let path = folder.join(&name);
    if path.exists() {
        return Err((
            409,
            format!("{QUARANTINE}/{name} is there already: name it otherwise"),
        ));
    }
    let response = get(url).map_err(|e| (502, e))?;
    if response
        .header("content-length")
        .and_then(|l| l.parse::<u64>().ok())
        .is_some_and(|l| l > MAX_DOWNLOAD)
    {
        return Err((413, "over 256 MB".into()));
    }
    let part = folder.join(format!("{name}.part"));
    let mut file = std::fs::File::create(&part).map_err(|e| (500, e.to_string()))?;
    let mut reader = response.into_reader().take(MAX_DOWNLOAD + 1);
    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    let mut buf = vec![0; 64 * 1024];
    let failed = loop {
        match reader.read(&mut buf) {
            Ok(0) => break None,
            Ok(n) => {
                bytes += n as u64;
                if bytes > MAX_DOWNLOAD {
                    break Some((413, "over 256 MB".to_owned()));
                }
                hash.update(&buf[..n]);
                if let Err(e) = std::io::Write::write_all(&mut file, &buf[..n]) {
                    break Some((500, e.to_string()));
                }
            }
            Err(e) => break Some((502, e.to_string())),
        }
    };
    drop(file);
    if let Some(e) = failed {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &path).map_err(|e| (500, e.to_string()))?;
    let sha256: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(json!({ "path": format!("{QUARANTINE}/{name}"), "bytes": bytes, "sha256": sha256 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_are_fetched() {
        for url in [
            "http://127.0.0.1:8080/api/v1/status",
            "http://localhost/",
            "http://10.0.0.1/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://[::1]/",
            "http://100.100.1.1/",
            "file:///etc/passwd",
            "ftp://example.com/",
            "http://user@example.com/",
        ] {
            assert!(check(url).is_err(), "{url}");
        }
        assert!(public("93.184.216.34".parse().unwrap()));
        assert!(public("2606:2800:220:1::".parse().unwrap()));
    }

    #[test]
    fn a_page_becomes_its_text() {
        let html = "<html><head><style>p{}</style><script>alert(1)</script></head><body><h1>Mods</h1><p>Fast &amp; light</p><p>x</p></body></html>";
        assert_eq!(text_of(html), "Mods\nFast & light\nx");
    }

    #[test]
    fn a_downloaded_file_gets_a_plain_name() {
        assert_eq!(
            file_name("https://cdn.example/m/sodium-1.2.jar?x=1", None).unwrap(),
            "sodium-1.2.jar"
        );
        assert_eq!(
            file_name("https://x/", Some("../../evil.sh")).unwrap(),
            "_.._evil.sh"
        );
        assert!(file_name("https://x/", None).is_err());
    }
}
