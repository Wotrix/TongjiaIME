//! Manual checks and verified downloads. Never invoke an installer.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::*;

pub(super) mod voice;
static DOWNLOAD: Mutex<()> = Mutex::new(());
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
    fn endpoint(&self) -> Option<(&'static str, String)> {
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
            )),
            "cnb" => Some((
                "cnb.cool",
                format!("/{repo}/-/git/raw/main/updates/windows-x64.json"),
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
#[derive(Clone, Deserialize, PartialEq, Eq)]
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

fn evaluate(bytes: &[u8], local: &str, edition: &str) -> Option<Option<Release>> {
    if bytes.len() > LIMIT {
        return None;
    }
    let feed: Feed = serde_json::from_slice(bytes).ok()?;
    if feed.schema != 1 || feed.product != "tongjia-ime" {
        return None;
    }
    let current = version(local)?;
    let mut best = None;
    for mut item in feed.releases {
        let v = version(&item.version)?;
        let prefix = match item.edition.as_str() {
            "full" => "",
            "keyboard" => "Keyboard-",
            _ => return None,
        };
        if item.file != format!("TongjiaIME-{prefix}Setup-{}-x64.exe", item.version)
            || !(1..=2_147_483_648).contains(&item.size)
            || item.sha256.len() != 64
            || !item.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        item.sha256.make_ascii_lowercase();
        // Stable installations never opt into previews.
        if item.edition != edition || (current[3] == u16::MAX && v[3] != u16::MAX) {
            continue;
        }
        if best
            .as_ref()
            .is_some_and(|(key, old)| v == *key && old != &item)
        {
            return None;
        }
        if best.as_ref().is_none_or(|(key, _)| v > *key) {
            best = Some((v, item));
        }
    }
    Some(best.map(|(_, item)| item))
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

const SAMPLE: u64 = 512 * 1024;

#[derive(Clone, Copy)]
enum Request {
    Feed,
    Probe(u64),
    File,
}

fn stream(
    host: &str,
    path: &str,
    kind: Request,
    mut accept: impl FnMut(&[u8]) -> Option<()>,
) -> Option<()> {
    use super::to_wide;
    let agent = to_wide("TongjiaIME");
    let host = to_wide(host);
    let path = to_wide(path);
    let method = to_wide("GET");
    let header = match kind {
        Request::Feed => {
            to_wide("Accept: application/vnd.github.raw+json\r\nCache-Control: no-cache\r\n")
        }
        Request::Probe(n) => to_wide(&format!("Range: bytes=0-{}\r\n", n - 1)),
        Request::File => to_wide("Accept: application/octet-stream\r\n"),
    };
    let start = Instant::now();
    let timeout = if matches!(kind, Request::File) {
        1800
    } else {
        8
    };
    unsafe {
        let session = Handle::new(WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(
            session.0,
            3500,
            3500,
            3500,
            if matches!(kind, Request::File) {
                20000
            } else {
                5000
            },
        )
        .ok()?;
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
        if status != 200 && !(matches!(kind, Request::Probe(_)) && status == 206) {
            return None;
        }
        let mut chunk = [0u8; 65536];
        let mut received = 0;
        while start.elapsed() < Duration::from_secs(timeout) {
            let mut read = 0;
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            )
            .ok()?;
            if read == 0 {
                return (!matches!(kind, Request::Probe(_))).then_some(());
            }
            if let Request::Probe(n) = kind {
                let count = (n - received).min(u64::from(read));
                accept(&chunk[..count as usize])?;
                received += count;
                if received == n {
                    return Some(());
                }
                continue;
            }
            accept(&chunk[..read as usize])?;
        }
        None
    }
}

fn fetch(host: &str, path: &str) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    stream(host, path, Request::Feed, |chunk| {
        if data.len() + chunk.len() > LIMIT {
            return None;
        }
        data.extend_from_slice(chunk);
        Some(())
    })?;
    Some(data)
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

#[derive(Clone)]
struct Asset {
    host: &'static str,
    path: String,
}

impl Source {
    fn asset(&self, release: &Release) -> Option<Asset> {
        self.named_asset(&format!("v{}", release.version), &release.file)
    }

    fn named_asset(&self, tag: &str, file: &str) -> Option<Asset> {
        self.endpoint()?;
        let (host, part) = match self.provider.as_str() {
            "github" => ("github.com", "releases"),
            "cnb" => ("cnb.cool", "-/releases"),
            _ => return None,
        };
        Some(Asset {
            host,
            path: format!("/{}/{part}/download/{tag}/{file}", self.repository),
        })
    }
}

struct Plan {
    release: Release,
    mirrors: Vec<Asset>,
}

static PENDING: Mutex<Option<Plan>> = Mutex::new(None);
static PROGRESS: AtomicU8 = AtomicU8::new(0);

pub(super) fn progress() -> String {
    json!({"percent": PROGRESS.load(Ordering::Relaxed)}).to_string()
}

fn read_source(
    source: &Source,
    local: &str,
    edition: &str,
    get: impl Fn(&str, &str) -> Option<Vec<u8>>,
) -> Option<Option<Release>> {
    let (host, path) = source.endpoint()?;
    let read = |host: &str, path: &str| evaluate(&get(host, path)?, local, edition);
    read(host, &path).or_else(|| {
        if source.provider != "github" {
            return None;
        }
        read(
            "raw.githubusercontent.com",
            &format!("/{}/main/updates/windows-x64.json", source.repository),
        )
    })
}

fn check_with(
    local: &str,
    edition: &str,
    sources: &str,
    get: impl Fn(&str, &str) -> Option<Vec<u8>> + Copy + Send + 'static,
) -> Option<(Value, Option<Plan>)> {
    let sources: Vec<Source> = serde_json::from_str(sources).ok()?;
    let (tx, rx) = mpsc::channel();
    for source in sources {
        let tx = tx.clone();
        let (local, edition) = (local.to_owned(), edition.to_owned());
        std::thread::spawn(move || {
            if let Some(result) = read_source(&source, &local, &edition, get) {
                let _ = tx.send((source, result));
            }
        });
    }
    drop(tx);
    // An empty or stale mirror must not hide a newer release on another one.
    let until = Instant::now() + Duration::from_secs(12);
    let mut valid = false;
    let mut rows = Vec::new();
    while let Ok((source, item)) = rx.recv_timeout(until.saturating_duration_since(Instant::now()))
    {
        valid = true;
        if let Some(item) = item {
            rows.push((version(&item.version)?, source, item));
        }
    }
    if !valid {
        return None;
    }
    let Some((latest, _, release)) = rows.iter().max_by_key(|(v, _, _)| *v) else {
        return Some((json!({"ok":true,"status":"empty"}), None));
    };
    if *latest <= version(local)? {
        return Some((json!({"ok":true,"status":"current"}), None));
    }
    let mut mirrors = Vec::new();
    for (v, source, other) in &rows {
        if v == latest {
            if release != other {
                return None;
            }
            mirrors.push(source.asset(release)?);
        }
    }
    let info = json!({"ok":true,"status":"available","version":release.version,"edition":edition});
    Some((
        info,
        Some(Plan {
            release: release.clone(),
            mirrors,
        }),
    ))
}

pub(super) fn check() -> String {
    let result = installed_edition()
        .and_then(|edition| check_with(env!("CARGO_PKG_VERSION"), &edition, SOURCES, fetch));
    let (info, plan) = result.unwrap_or_else(|| (json!({"ok":false}), None));
    if let Ok(mut pending) = PENDING.lock() {
        *pending = plan;
    }
    info.to_string()
}

// The first complete sample wins. A server which rejects Range can still be a fallback.
fn fastest_first(sources: &mut [Asset], sample: impl Fn(&Asset) -> bool + Clone + Send + 'static) {
    if sources.len() < 2 {
        return;
    }
    let (tx, rx) = mpsc::channel();
    for (i, source) in sources.iter().cloned().enumerate() {
        let sample = sample.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            if sample(&source) {
                let _ = tx.send(i);
            }
        });
    }
    drop(tx);
    if let Ok(i) = rx.recv_timeout(Duration::from_secs(8)) {
        sources.swap(0, i);
    }
}

fn downloads() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};
    let mut ptr = null_mut();
    unsafe {
        if SHGetKnownFolderPath(&FOLDERID_Downloads, 0, null_mut(), &mut ptr) < 0 {
            return None;
        }
        let result = PCWSTR(ptr).to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(ptr.cast()));
        result
    }
}

fn save(
    plan: &Plan,
    folder: &Path,
    transfer: impl Fn(&Asset, &mut dyn FnMut(&[u8]) -> Option<()>) -> Option<()>,
) -> Option<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let item = &plan.release;
    let dest = folder.join(&item.file);
    if dest.exists() {
        let mut file = fs::File::open(&dest).ok()?;
        if file.metadata().ok()?.len() != item.size {
            return None;
        }
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher).ok()?;
        return (format!("{:x}", hasher.finalize()) == item.sha256).then_some(());
    }
    let tmp = folder.join(format!("{}.{}.part", item.file, std::process::id()));
    for source in &plan.mirrors {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .ok()?;
        PROGRESS.store(0, Ordering::Relaxed);
        let mut remaining = item.size;
        let mut hasher = Sha256::new();
        let received = transfer(source, &mut |data| {
            remaining = remaining.checked_sub(data.len() as u64)?;
            file.write_all(data).ok()?;
            hasher.update(data);
            PROGRESS.store(
                ((item.size - remaining) * 100 / item.size).min(99) as u8,
                Ordering::Relaxed,
            );
            Some(())
        });
        let verified = received.is_some()
            && remaining == 0
            && format!("{:x}", hasher.finalize()) == item.sha256
            && file.sync_all().is_ok();
        drop(file);
        if verified && item.edition == "voice" {
            return fs::rename(tmp, dest).ok();
        }
        if verified {
            // Preserve the Windows internet zone and never replace an existing file.
            let from = super::to_wide(tmp.to_str()?);
            let to = super::to_wide(dest.to_str()?);
            if fs::write(
                format!("{}:Zone.Identifier", tmp.to_str()?),
                b"[ZoneTransfer]\r\nZoneId=3\r\n",
            )
            .is_ok()
                && unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0
            {
                return Some(());
            }
        }
        fs::remove_file(&tmp).ok()?;
    }
    None
}

pub(super) fn download(payload: &str) -> String {
    let run = || -> Option<()> {
        let _guard = DOWNLOAD.try_lock().ok()?;
        let requested: Value = serde_json::from_str(payload).ok()?;
        let mut plan = PENDING.lock().ok()?.take()?;
        if requested["version"] != plan.release.version {
            return None;
        }
        PROGRESS.store(0, Ordering::Relaxed);
        let n = SAMPLE.min(plan.release.size);
        fastest_first(&mut plan.mirrors, move |src| {
            let mut first = true;
            stream(src.host, &src.path, Request::Probe(n), |bytes| {
                if first && bytes.first() != Some(&b'M') {
                    return None;
                }
                first = false;
                Some(())
            })
            .is_some()
        });
        save(&plan, &downloads()?, |src, write| {
            stream(src.host, &src.path, Request::File, write)
        })
    };
    json!({"ok":run().is_some()}).to_string()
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
        let pick = |v, e| {
            check_with(v, e, SOURCES, |_, _| {
                Some(feed(json!([
                    row("1.0.2-beta.1", "full"),
                    row("1.0.1", "full"),
                    row("1.0.1-rc.1", "keyboard")
                ])))
            })
            .unwrap()
            .0
        };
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
        let sources: Vec<Source> = serde_json::from_str(SOURCES).unwrap();
        assert_eq!(sources.len(), 2);
        let data = include_bytes!("../../../updates/windows-x64.json");
        assert!(check_with("1.0.0", "keyboard", SOURCES, |_, _| Some(data.to_vec())).is_some());
        let (_, plan) = check_with("1.0.0", "full", SOURCES, |host, _| {
            if host == "cnb.cool" {
                return Some(b"broken".to_vec());
            }
            Some(feed(json!([row("1.0.1", "full")])))
        })
        .unwrap();
        let plan = plan.unwrap();
        assert_eq!(plan.mirrors.len(), 1);
        assert_eq!(plan.mirrors[0].host, "github.com");
        assert_eq!(
            plan.mirrors[0].path,
            "/Wotrix/TongjiaIME/releases/download/v1.0.1/TongjiaIME-Setup-1.0.1-x64.exe"
        );
        assert!(check_with("1.0.0", "full", SOURCES, |_, _| None).is_none());
        assert!(evaluate(&vec![b' '; LIMIT + 1], "1.0.0", "full").is_none());
        let mut item = row("1.0.1", "full");
        item["url"] = json!("https://example.com/file");
        assert!(evaluate(&feed(json!([item])), "1.0.0", "full").is_none());
    }
    #[test]
    fn rate_limited_api_falls_back_to_the_same_repository() {
        let result = check_with("1.0.0", "keyboard", SOURCES, |host, path| {
            if host != "raw.githubusercontent.com" {
                return None;
            }
            assert_eq!(path, "/Wotrix/TongjiaIME/main/updates/windows-x64.json");
            Some(feed(json!([])))
        })
        .unwrap();
        assert_eq!(result.0["status"], "empty");
    }
    #[test]
    fn newer_release_beats_stale_source_and_conflicts_fail_closed() {
        let (_, p) = check_with("1.0.0", "full", SOURCES, |host, _| {
            let version = if host == "cnb.cool" { "1.2.0" } else { "1.1.0" };
            Some(feed(json!([row(version, "full")])))
        })
        .unwrap();
        let p = p.unwrap();
        assert_eq!(p.release.version, "1.2.0");
        assert_eq!(p.mirrors.len(), 1);
        assert_eq!(
            p.mirrors[0].path,
            "/NTZ-333/TongjiaIME/-/releases/download/v1.2.0/TongjiaIME-Setup-1.2.0-x64.exe"
        );
        assert!(check_with("1.0.0", "full", SOURCES, |host, _| {
            let mut r = row("1.0.1", "full");
            if host == "cnb.cool" {
                r["sha256"] = json!("f".repeat(64));
            }
            Some(feed(json!([r])))
        })
        .is_none());
    }
    #[test]
    fn second_mirror_wins_then_bad_file_retries_safely() {
        let mut p = check_with("1.0.0", "full", SOURCES, |_, _| {
            Some(feed(json!([row("1.0.1", "full")])))
        })
        .unwrap()
        .1
        .unwrap();
        p.mirrors.sort_by_key(|m| m.host == "cnb.cool");
        fastest_first(&mut p.mirrors, |m| {
            if m.host == "github.com" {
                std::thread::sleep(Duration::from_millis(150));
            }
            true
        });
        assert_eq!(p.mirrors[0].host, "cnb.cool");
        let dir = std::env::temp_dir().join(format!("tongjia-update-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        p.release.size = 4;
        p.release.sha256 = format!("{:x}", Sha256::digest(b"good"));
        let path = dir.join(&p.release.file);
        assert!(save(&p, &dir, |_, w| w(b"wrong size")).is_none());
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        assert!(save(&p, &dir, |m, w| w(if m.host == "cnb.cool" {
            b"bad!"
        } else {
            b"good"
        }))
        .is_some());
        assert_eq!(fs::read(&path).unwrap(), b"good");
        fs::write(&path, b"mine").unwrap();
        assert!(save(&p, &dir, |_, w| w(b"good")).is_none());
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    #[ignore = "Explicit integration check against the published feed"]
    fn live_update_source() {
        let sources: Vec<Source> = serde_json::from_str(SOURCES).unwrap();
        for source in sources {
            let result = read_source(&source, env!("CARGO_PKG_VERSION"), "full", fetch)
                .expect("reachable feed");
            eprintln!(
                "{} reachable, applicable release: {}",
                source.provider,
                result.is_some()
            );
        }
    }
}
