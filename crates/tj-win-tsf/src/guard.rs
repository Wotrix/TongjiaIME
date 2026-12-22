//! TSF COM / FFI 边界崩溃隔离层。
//!
//! TSF DLL 直接运行在 Word、浏览器、记事本等宿主进程地址空间内。
//! Rust panic 若跨过 `extern "system"` 边界会直接 abort 整个宿主进程并造成文档丢失。
//! 本模块为全部 DLL 导出、Win32 回调与 COM 接口方法提供 `catch_unwind` 防护：
//! 1. 拦住一切 panic（含 RefCell 重入、索引越界、意外 unwrap）；
//! 2. 将调用点、版本与时间戳追加写入 `%APPDATA%\Tongjia\logs\tsf_crash.log`（512 KB 轮转）；
//! 3. 向宿主返回安全降级结果（按键入口放行原始按键 `Ok(BOOL(0))`），绝不拉崩宿主。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::E_FAIL;
use windows_core::{HRESULT, Result};

const MAX_LOG_BYTES: u64 = 512 * 1024;
static PANIC_COUNT: AtomicU64 = AtomicU64::new(0);
static TEST_PANIC_SITE: OnceLock<Option<String>> = OnceLock::new();

#[inline]
fn maybe_inject_test_panic(site: &'static str) {
    let target = TEST_PANIC_SITE
        .get_or_init(|| std::env::var("TJ_TSF_TEST_PANIC_SITE").ok())
        .as_deref();
    if target == Some(site) {
        panic!("synthetic TSF isolation probe at {site}");
    }
}

fn crash_log_path() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("TJ_TSF_CRASH_LOG") {
        if !custom.is_empty() {
            return Some(PathBuf::from(custom));
        }
    }
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Tongjia")
            .join("logs")
            .join("tsf_crash.log"),
    )
}

fn log_caught_panic(site: &'static str) {
    let seq = PANIC_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let Some(path) = crash_log_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = path.with_extension("log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&path, &rotated);
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(
            f,
            "[ts={ts}][seq={seq}][site={site}] caught panic {}", env!("CARGO_PKG_VERSION")
        );
    }
}

/// 保护返回 `windows_core::Result<T>` 的 COM 方法；若发生 panic 则记录日志并返回 `Ok(fallback)`。
#[inline]
pub fn guard_com<T, F>(site: &'static str, fallback: T, f: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    match catch_unwind(AssertUnwindSafe(|| {
        maybe_inject_test_panic(site);
        f()
    })) {
        Ok(res) => res,
        Err(_) => {
            log_caught_panic(site);
            Ok(fallback)
        }
    }
}

/// 保护无法提供默认成功值的 COM 方法；若发生 panic 则记录日志并返回 `Err(err)`。
#[inline]
pub fn guard_com_err<T, F>(site: &'static str, err: HRESULT, f: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    match catch_unwind(AssertUnwindSafe(|| {
        maybe_inject_test_panic(site);
        f()
    })) {
        Ok(res) => res,
        Err(_) => {
            log_caught_panic(site);
            Err(err.into())
        }
    }
}

/// 保护 `extern "system" fn() -> HRESULT` 导出函数；若发生 panic 则返回 `E_FAIL`。
#[inline]
pub fn guard_hresult<F>(site: &'static str, f: F) -> HRESULT
where
    F: FnOnce() -> HRESULT,
{
    match catch_unwind(AssertUnwindSafe(|| {
        maybe_inject_test_panic(site);
        f()
    })) {
        Ok(hr) => hr,
        Err(_) => {
            log_caught_panic(site);
            E_FAIL
        }
    }
}

/// 保护 `DllMain`、`WH_KEYBOARD` 钩子与 `WndProc` 等裸 Win32 回调；若发生 panic 则返回安全默认值。
#[inline]
pub fn guard_value<T, F>(site: &'static str, fallback: T, f: F) -> T
where
    F: FnOnce() -> T,
{
    match catch_unwind(AssertUnwindSafe(|| {
        maybe_inject_test_panic(site);
        f()
    })) {
        Ok(val) => val,
        Err(_) => {
            log_caught_panic(site);
            fallback
        }
    }
}
