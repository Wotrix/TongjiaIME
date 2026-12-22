//! A user-initiated release check. Only version information is read from the
//! feed. A web page is opened on a separate click, never an executable.
use serde::Deserialize;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

const SOURCES: &str = include_str!("../../../updates/sources.json");
const LIMIT: usize = 32 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    provider: String,
    repository: String,
    #[serde(default)]
    id: Option<u64>,
}

impl Source {
    fn endpoint(&self) -> Option<(&'static str, String, String)> {
        let repo = &self.repository;
        if !repo.contains('/')
            || !repo.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            })
        {
            return None;
        }
        match self.provider.as_str() {
            "github" if repo.split('/').count() == 2 => Some((
                "api.github.com",
                format!(
                    "/repositories/{}/contents/updates/windows-x64.json?ref=main",
                    self.id?
                ),
                format!("https://github.com/{repo}/releases"),
            )),
            "cnb" => Some((
                "cnb.cool",
                format!("/{repo}/-/git/raw/main/updates/windows-x64.json"),
                format!("https://cnb.cool/{repo}/-/releases"),
            )),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed {
    schema: u8,
    product: String,
    releases: Vec<Release>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    version: String,
    edition: String,
    file: String,
    sha256: String,
    size: u64,
}

fn version(raw: &str) -> Option<[u16; 4]> {
    fn number(text: &str) -> Option<u16> {
        let n = text.parse::<u16>().ok()?;
        (n.to_string() == text).then_some(n)
    }
    let (core, revision) = match raw.split_once('-') {
        None => (raw, u16::MAX),
        Some((core, pre)) => {
            let (name, n) = pre.split_once('.')?;
            let n = number(n)?;
            if !(1..=29999).contains(&n) {
                return None;
            }
            (
                core,
                match name {
                    "beta" => n,
                    "rc" => 30000 + n,
                    _ => return None,
                },
            )
        }
    };
    let mut parts = core.split('.');
    let result = [
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
        revision,
    ];
    parts.next().is_none().then_some(result)
}

fn evaluate(bytes: &[u8], local: &str, edition: &str, page: &str) -> Option<Value> {
    if bytes.len() > LIMIT {
        return None;
    }
    let feed: Feed = serde_json::from_slice(bytes).ok()?;
    if feed.schema != 1 || feed.product != "tongjia-ime" {
        return None;
    }
    let current = version(local)?;
    let mut best = None;
    for item in feed.releases {
        let v = version(&item.version)?;
        let prefix = match item.edition.as_str() {
            "full" => "",
            "keyboard" => "Keyboard-",
            _ => return None,
        };
        if item.file != format!("TongjiaIME-{prefix}Setup-{}-x64.exe", item.version)
            || item.size == 0
            || item.sha256.len() != 64
            || !item.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        // Stable installations never opt into previews.
        if item.edition != edition || (current[3] == u16::MAX && v[3] != u16::MAX) {
            continue;
        }
        if best.as_ref().is_none_or(|(key, _)| v > *key) {
            best = Some((v, item));
        }
    }
    Some(match best {
        Some((v, item)) if v > current => json!({"ok":true,"status":"available",
            "version":item.version,"page":page,"edition":edition}),
        Some(_) => json!({"ok":true,"status":"current"}),
        None => json!({"ok":true,"status":"empty"}),
    })
}

struct Handle(*mut c_void);
impl Handle {
    fn new(ptr: *mut c_void) -> Option<Self> {
        (!ptr.is_null()).then(|| Self(ptr))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn fetch(host: &str, path: &str) -> Option<Vec<u8>> {
    use super::to_wide;
    let agent = to_wide("TongjiaIME");
    let host = to_wide(host);
    let path = to_wide(path);
    let method = to_wide("GET");
    let header = to_wide("Accept: application/vnd.github.raw+json\r\nCache-Control: no-cache\r\n");
    unsafe {
        let session = Handle::new(WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 3500, 3500, 3500, 5000).ok()?;
        let conn = Handle::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), 443, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            conn.0,
            PCWSTR(method.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpAddRequestHeaders(
            request.0,
            &header[..header.len() - 1],
            WINHTTP_ADDREQ_FLAG_ADD,
        )
        .ok()?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, null_mut()).ok()?;
        let mut status = 0u32;
        let mut len = 4;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut len,
            null_mut(),
        )
        .ok()?;
        if status != 200 {
            return None;
        }
        let mut data = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let mut read = 0;
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            )
            .ok()?;
            if read == 0 {
                return Some(data);
            }
            if data.len() + read as usize > LIMIT {
                return None;
            }
            data.extend_from_slice(&chunk[..read as usize]);
        }
    }
}

fn installed_edition() -> Option<String> {
    let path = std::env::current_exe()
        .ok()?
        .parent()?
        .join("manifest.json");
    if !path.exists() {
        return Some("full".into());
    }
    let manifest: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    match manifest
        .get("edition")
        .and_then(Value::as_str)
        .unwrap_or("full")
    {
        s @ ("keyboard" | "full") => Some(s.to_owned()),
        _ => None,
    }
}

fn check_with(
    local: &str,
    edition: &str,
    sources: &str,
    get: impl Fn(&str, &str) -> Option<Vec<u8>>,
) -> Option<Value> {
    let sources: Vec<Source> = serde_json::from_str(sources).ok()?;
    sources.into_iter().find_map(|s| {
        let (host, path, page) = s.endpoint()?;
        let read = |host: &str, path: &str| evaluate(&get(host, path)?, local, edition, &page);
        read(host, &path).or_else(|| {
            if s.provider != "github" {
                return None;
            }
            // Anonymous API limits may be shared by an entire network.
            let path = format!("/{}/main/updates/windows-x64.json", s.repository);
            read("raw.githubusercontent.com", &path)
        })
    })
}

pub(super) fn check() -> String {
    installed_edition()
        .and_then(|edition| check_with(env!("CARGO_PKG_VERSION"), &edition, SOURCES, fetch))
        .unwrap_or_else(|| json!({"ok":false,"error":"无法检查更新，请稍后重试"}))
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(version: &str, edition: &str) -> Value {
        let prefix = if edition == "keyboard" {
            "Keyboard-"
        } else {
            ""
        };
        json!({"edition":edition,"version":version,
            "file":format!("TongjiaIME-{prefix}Setup-{version}-x64.exe"),
            "sha256":"a".repeat(64),"size":123})
    }
    fn feed(items: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"schema":1,"product":"tongjia-ime","releases":items})).unwrap()
    }
    #[test]
    fn release_order_and_edition() {
        let data = feed(json!([
            row("1.0.2-beta.1", "full"),
            row("1.0.1", "full"),
            row("1.0.1-rc.1", "keyboard")
        ]));
        let pick = |v, e| evaluate(&data, v, e, "trusted").unwrap();
        assert_eq!(pick("1.0.0", "full")["version"], "1.0.1");
        assert_eq!(pick("1.0.1", "full")["status"], "current");
        assert_eq!(pick("1.0.1-beta.1", "full")["version"], "1.0.2-beta.1");
        assert_eq!(pick("1.0.1-beta.1", "keyboard")["version"], "1.0.1-rc.1");
        assert_eq!(pick("1.0.0", "keyboard")["status"], "empty");
        assert!(version("1.0.1-rc.0").is_none());
        assert!(version("1.1.0-beta.30000").is_none());
        assert!(version("0.0.0.1").is_none());
    }
    #[test]
    fn source_check_and_fallback() {
        let data = include_bytes!("../../../updates/windows-x64.json");
        let configured = check_with("1.0.0", "keyboard", SOURCES, |_, _| Some(data.to_vec()));
        assert!(configured.is_some());
        let sources = r#"[{"provider":"cnb","repository":"example/ime"},{"provider":"github","repository":"example/test","id":42}]"#;
        let result = check_with("1.0.0", "full", sources, |host, path| {
            if host == "cnb.cool" {
                return Some(b"broken".to_vec());
            }
            assert_eq!(host, "api.github.com");
            assert_eq!(
                path,
                "/repositories/42/contents/updates/windows-x64.json?ref=main"
            );
            Some(feed(json!([row("1.0.1", "full")])))
        })
        .unwrap();
        assert_eq!(result["page"], "https://github.com/example/test/releases");
        assert!(check_with("1.0.0", "full", sources, |_, _| None).is_none());
        assert!(evaluate(&vec![b' '; LIMIT + 1], "1.0.0", "full", "").is_none());
        let mut item = row("1.0.1", "full");
        item["url"] = json!("https://example.com/file");
        assert!(evaluate(&feed(json!([item])), "1.0.0", "full", "").is_none());
    }
    #[test]
    fn rate_limited_api_falls_back_to_the_same_repository() {
        let result = check_with("1.0.0", "keyboard", SOURCES, |host, path| {
            if host == "api.github.com" {
                return None;
            }
            assert_eq!(host, "raw.githubusercontent.com");
            assert_eq!(path, "/Wotrix/TongjiaIME/main/updates/windows-x64.json");
            Some(feed(json!([])))
        })
        .unwrap();
        assert_eq!(result["status"], "empty");
    }

    #[test]
    #[ignore = "Explicit integration check against the published feed"]
    fn live_update_source() {
        let result =
            check_with(env!("CARGO_PKG_VERSION"), "full", SOURCES, fetch).expect("reachable feed");
        eprintln!("source status {}", result["status"]);
        assert_eq!(result["ok"], true);
    }
}
