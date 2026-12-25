//! 剪贴板读取/隐私检测、常用语加载与解析、设置页拉起及前台窗口文本注入。

use crate::{
    clip_image, settings_ui, to_wide, ServiceCore, CF_UNICODETEXT, GLOBAL_CORE,
    SUPPRESS_CLIP_CAPTURE,
};
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::thread;
use tj_dict::TjDict;
use tj_ipc::WM_APP_TSF_SYNC;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VK_CONTROL, VK_LEFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GetAncestor, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowRect, GetWindowThreadProcessId, PostMessageW, SetForegroundWindow, ASFW_ANY,
    GA_ROOT, GUITHREADINFO,
};

pub(crate) fn post_tsf_sync(host_hwnd: usize) {
    if host_hwnd != 0 {
        unsafe {
            PostMessageW(host_hwnd as HWND, WM_APP_TSF_SYNC, 0, 0);
        }
    }
}

/// 检测当前剪贴板是否携带 Windows 标准隐私/防监控标记（1Password、Bitwarden、KeePass 等密码管理器通用）
pub(crate) unsafe fn clipboard_is_sensitive() -> bool {
    static FMT_EXCLUDE: OnceLock<u32> = OnceLock::new();
    static FMT_CAN_HISTORY: OnceLock<u32> = OnceLock::new();
    static FMT_VIEWER_IGNORE: OnceLock<u32> = OnceLock::new();

    let fmt_exclude = *FMT_EXCLUDE.get_or_init(|| {
        let w = to_wide("ExcludeClipboardContentFromMonitorProcessing");
        RegisterClipboardFormatW(w.as_ptr())
    });
    if fmt_exclude != 0 && IsClipboardFormatAvailable(fmt_exclude) != 0 {
        return true;
    }

    let fmt_ignore = *FMT_VIEWER_IGNORE.get_or_init(|| {
        let w = to_wide("Clipboard Viewer Ignore");
        RegisterClipboardFormatW(w.as_ptr())
    });
    if fmt_ignore != 0 && IsClipboardFormatAvailable(fmt_ignore) != 0 {
        return true;
    }

    let fmt_history = *FMT_CAN_HISTORY.get_or_init(|| {
        let w = to_wide("CanIncludeInClipboardHistory");
        RegisterClipboardFormatW(w.as_ptr())
    });
    if fmt_history != 0 && IsClipboardFormatAvailable(fmt_history) != 0 {
        let handle = GetClipboardData(fmt_history);
        if !handle.is_null() {
            let ptr = GlobalLock(handle) as *const u32;
            let allow = if !ptr.is_null() {
                let v = *ptr;
                GlobalUnlock(handle);
                v != 0
            } else {
                true
            };
            if !allow {
                return true;
            }
        }
    }
    false
}

pub(crate) fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        if clipboard_is_sensitive() {
            CloseClipboard();
            return None;
        }
        let mut result = None;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if !handle.is_null() {
            let ptr = GlobalLock(handle) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 4096 && *ptr.add(len) != 0 {
                    len += 1;
                }
                if len > 0 {
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let text = String::from_utf16_lossy(slice);
                    if !text.trim().is_empty() {
                        result = Some(text);
                    }
                }
                GlobalUnlock(handle);
            }
        }
        CloseClipboard();
        result
    }
}

pub(crate) fn single_line_preview(text: &str) -> String {
    if let Some((_, w, h)) = clip_image::parse_image_meta(text) {
        return format!("[图片 {w}×{h}]");
    }
    let mut out = String::with_capacity(text.len().min(128));
    let mut prev_space = false;
    for ch in text.trim().chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
        if out.chars().count() >= 48 {
            out.push('…');
            break;
        }
    }
    out
}

pub(crate) fn load_or_init_snippets(path: &Path) -> Vec<String> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let default_content =
            "# 桐家输入法 · 常用语配置文件（每行一条，# 开头为注释，保存后立即生效）\n";
        let _ = std::fs::write(path, default_content);
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// 解析单行常用语配置：支持 `内容`（默认首字母触发）与 `触发词\t内容`（自定义触发词），
/// 并将存盘转义的 `\\n` 还原为真实换行符
pub(crate) fn parse_snippet_line(raw: &str) -> (String, String) {
    let (trigger, body) = match raw.split_once('\t') {
        Some((t, b)) => (t.trim().to_string(), b.trim().to_string()),
        None => (String::new(), raw.trim().to_string()),
    };
    let text = body.replace("\\n", "\n");
    (trigger, text)
}

pub(crate) fn snippet_commit_text(raw: &str) -> String {
    let (_, text) = parse_snippet_line(raw);
    tj_filter::vmode::expand_macro_vars(&text)
}

/// 为每条常用语建立触发索引：
/// - 若填写了自定义触发词（支持英文/中文/数字，<=8 字），按触发词注册；
/// - 若留空，则自动提取前 2~3 个汉字（或英文）最高频拼音首字母简码（如「桐家输入法…」-> "tjs" / "tj"）
pub(crate) fn build_snippet_triggers(dict: &TjDict, snippets: &[String]) -> Vec<(String, String)> {
    if snippets.is_empty() {
        return Vec::new();
    }
    let parsed: Vec<(String, String)> = snippets.iter().map(|s| parse_snippet_line(s)).collect();
    let mut needed: rustc_hash::FxHashSet<char> = rustc_hash::FxHashSet::default();
    for (trigger, text) in &parsed {
        if !trigger.is_empty() {
            continue;
        }
        for ch in text
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !matches!(c, '，' | '。' | '！' | '？' | '、' | '；' | '：' | '（' | '）' | '“' | '”'))
            .take(3)
        {
            if !ch.is_ascii() {
                needed.insert(ch);
            }
        }
    }
    let mut char_initial: FxHashMap<char, (char, u32)> = FxHashMap::default();
    if !needed.is_empty() {
        let tbl = tj_core::SyllableTable::global();
        for b in b'a'..=b'z' {
            let letter = b as char;
            let prefix = [b];
            let p_str = std::str::from_utf8(&prefix).unwrap_or("");
            for &sid in tbl.completions_for_prefix(p_str) {
                for hit in dict.lookup_chars(sid, 256) {
                    let mut chars = hit.word.chars();
                    if let (Some(c), None) = (chars.next(), chars.next()) {
                        if needed.contains(&c) {
                            let entry = char_initial.entry(c).or_insert((letter, 0));
                            if hit.freq > entry.1 {
                                *entry = (letter, hit.freq);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut pairs = Vec::new();
    for (trigger, text) in parsed {
        if text.is_empty() {
            continue;
        }
        if !trigger.is_empty() {
            let key = if trigger.is_ascii() {
                trigger.to_ascii_lowercase()
            } else {
                trigger
            };
            pairs.push((key, text));
            continue;
        }
        let mut code = String::with_capacity(3);
        for ch in text
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !matches!(c, '，' | '。' | '！' | '？' | '、' | '；' | '：' | '（' | '）' | '“' | '”'))
            .take(3)
        {
            if ch.is_ascii_alphabetic() {
                code.push(ch.to_ascii_lowercase());
            } else if let Some(&(init, _)) = char_initial.get(&ch) {
                code.push(init);
            }
        }
        if code.len() >= 2 {
            pairs.push((code.clone(), text.clone()));
            if code.len() >= 3 {
                pairs.push((code[..2].to_string(), text));
            }
        }
    }
    pairs
}

pub(crate) fn open_file_in_notepad(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
}

pub(crate) fn open_snippets_file(path: &Path) {
    let _ = load_or_init_snippets(path);
    open_file_in_notepad(path);
}

pub(crate) fn open_native_settings() {
    if let Some(core) = GLOBAL_CORE.get() {
        settings_ui::open_settings_window(Arc::clone(core));
    }
}

/// 写入系统剪贴板文本（带内部抑制，供长文本/多行代码跨应用粘贴使用）
pub(crate) unsafe fn write_clipboard_text_raw(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();
    let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if hmem.is_null() {
        return false;
    }
    let ptr = GlobalLock(hmem) as *mut u16;
    if ptr.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
    GlobalUnlock(hmem);
    if OpenClipboard(null_mut()) == 0 {
        return false;
    }
    EmptyClipboard();
    let ok = !SetClipboardData(CF_UNICODETEXT, hmem).is_null();
    CloseClipboard();
    ok
}

/// 计算当前前台应用的光标/鼠标锚点坐标（供 Alt+V 与工具菜单唤起输入板浮窗定位）
/// 严格过滤默认 (200,200)、过期跨窗口缓存以及 Chromium/Electron (0,0) 假 Caret，避免浮窗乱漂
pub(crate) fn current_panel_anchor_and_target(core: &ServiceCore) -> (i32, i32, isize) {
    unsafe {
        let fg = GetForegroundWindow();
        let target_hwnd = fg as isize;
        let fg_root = if !fg.is_null() {
            let r = GetAncestor(fg, GA_ROOT);
            if r.is_null() { fg } else { r }
        } else {
            null_mut()
        };
        let mut fg_rect: RECT = std::mem::zeroed();
        let has_fg_rect = !fg_root.is_null()
            && GetWindowRect(fg_root, &mut fg_rect) != 0
            && (fg_rect.right - fg_rect.left) >= 64
            && (fg_rect.bottom - fg_rect.top) >= 64;

        let valid_in_fg = |x: i32, y: i32| -> bool {
            if !has_fg_rect {
                return x != 0 || y != 0;
            }
            let in_bounds = x >= fg_rect.left - 12
                && x <= fg_rect.right + 12
                && y >= fg_rect.top - 12
                && y <= fg_rect.bottom + 12;
            // 排除 Chromium/Electron 常见的左上角死角假 Caret
            let is_top_left_corner = x <= fg_rect.left + 8 && y <= fg_rect.top + 8;
            in_bounds && !is_top_left_corner
        };

        // 1. 第一优先：TSF 刚上报的同窗口新鲜光标（12 秒内有效，且坐标确实落在当前前台窗口内）
        {
            let disp = core.display.lock().unwrap();
            let fresh = disp
                .caret_updated_at
                .map(|t| t.elapsed() <= std::time::Duration::from_secs(12))
                .unwrap_or(false);
            if fresh && (disp.caret.x != 0 || disp.caret.y != 0) {
                let same_window = if disp.caret_hwnd != 0 && !fg_root.is_null() {
                    let ch = disp.caret_hwnd as HWND;
                    let cr = GetAncestor(ch, GA_ROOT);
                    ch == fg_root || (!cr.is_null() && cr == fg_root)
                } else {
                    true
                };
                if same_window && valid_in_fg(disp.caret.x, disp.caret.y) {
                    let h = disp.caret.h.clamp(16, 40);
                    return (disp.caret.x, disp.caret.y + h + 6, target_hwnd);
                }
            }
        }

        // 2. 第二优先：原生 Win32 Caret（必须有合理高度且非客户区原点 (0,0) 假 Caret）
        if !fg.is_null() {
            let tid = GetWindowThreadProcessId(fg, null_mut());
            if tid != 0 {
                let mut gti: GUITHREADINFO = std::mem::zeroed();
                gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
                if GetGUIThreadInfo(tid, &mut gti) != 0 && !gti.hwndCaret.is_null() {
                    let caret_h = gti.rcCaret.bottom - gti.rcCaret.top;
                    let has_nonzero_pos = gti.rcCaret.left > 0 || gti.rcCaret.top > 0;
                    if (8..=96).contains(&caret_h) && has_nonzero_pos {
                        let mut pt = POINT {
                            x: gti.rcCaret.left,
                            y: gti.rcCaret.bottom,
                        };
                        if ClientToScreen(gti.hwndCaret, &mut pt) != 0 && valid_in_fg(pt.x, pt.y) {
                            return (pt.x, pt.y + 6, target_hwnd);
                        }
                    }
                }
            }
        }

        // 3. 兜底：鼠标当前实时位置（与 Windows 11 Win+V 在现代应用中的直觉一致）
        let mut pt = POINT { x: 400, y: 300 };
        GetCursorPos(&mut pt);
        (pt.x, pt.y + 14, target_hwnd)
    }
}

/// 符号与光标移动放进同一批，避免焦点回到面板后才收到方向键。
pub(crate) fn panel_text_inputs(text: &str, from_symbols: bool) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(text.len() * 2 + 2);
    let mut key = |vk, scan, flags| {
        for dw_flags in [flags, flags | KEYEVENTF_KEYUP] {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: dw_flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
    };
    for unit in text.encode_utf16() {
        key(0, unit, KEYEVENTF_UNICODE);
    }
    if from_symbols && tj_ipc::SYMBOL_PAIRS.contains(&text) {
        key(VK_LEFT, 0, KEYEVENTF_EXTENDEDKEY);
    }
    inputs
}

/// 跨应用 Win+V 级文本/图片注入引擎：
/// - 归还目标应用前台焦点
/// - 图片条目：写回原图 CF_DIB 到剪贴板并发送 Ctrl+V 原生粘贴
/// - 短文本 / Emoji / 颜文字 / 符号（无换行且 ≤ 48 UTF-16 单元）走 SendInput KEYEVENTF_UNICODE，零污染剪贴板
/// - 含换行或长文本走临时剪贴板 Ctrl+V 粘贴并自动还原原剪贴板
pub(crate) fn inject_text_to_target_window(
    target_hwnd: isize,
    text: String,
    keep_open: bool,
    center_symbols: bool,
    clip_images_dir: Option<PathBuf>,
) {
    if text.is_empty() {
        return;
    }
    thread::spawn(move || unsafe {
        if target_hwnd != 0 {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            SetForegroundWindow(target_hwnd as HWND);
            thread::sleep(std::time::Duration::from_millis(45));
        }

        if clip_image::is_image_entry(&text) {
            if let Some(dir) = clip_images_dir {
                SUPPRESS_CLIP_CAPTURE.store(true, Ordering::SeqCst);
                let wrote = clip_image::write_image_to_clipboard(&dir, &text);
                if wrote {
                    thread::sleep(std::time::Duration::from_millis(20));
                    let ctrl_v = [
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_CONTROL,
                                    wScan: 0,
                                    dwFlags: 0,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: b'V' as u16,
                                    wScan: 0,
                                    dwFlags: 0,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: b'V' as u16,
                                    wScan: 0,
                                    dwFlags: KEYEVENTF_KEYUP,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_CONTROL,
                                    wScan: 0,
                                    dwFlags: KEYEVENTF_KEYUP,
                                    time: 0,
                                    dwExtraInfo: 0,
                                },
                            },
                        },
                    ];
                    SendInput(
                        ctrl_v.len() as u32,
                        ctrl_v.as_ptr(),
                        std::mem::size_of::<INPUT>() as i32,
                    );
                    thread::sleep(std::time::Duration::from_millis(120));
                }
                SUPPRESS_CLIP_CAPTURE.store(false, Ordering::SeqCst);
            }
            if keep_open {
                thread::sleep(std::time::Duration::from_millis(20));
                settings_ui::refocus_input_panel();
            }
            return;
        }

        let has_newline = text.contains('\n') || text.contains('\r');
        if !has_newline && text.encode_utf16().take(49).count() <= 48 {
            let mut center = center_symbols && tj_ipc::SYMBOL_PAIRS.contains(&text.as_str());
            if center {
                // Ctrl+点击支持连续插入。等修饰键松开，避免把左移变成按词跳转或选区。
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                    GetAsyncKeyState, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
                };
                let held = || [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                    .iter().any(|&vk| GetAsyncKeyState(vk as i32) < 0);
                for _ in 0..30 {
                    if !held() { break; }
                    thread::sleep(std::time::Duration::from_millis(10));
                }
                if target_hwnd == 0 || GetForegroundWindow() as isize != target_hwnd {
                    return;
                }
                center = !held();
            }
            let inputs = panel_text_inputs(&text, center);
            if !inputs.is_empty() {
                SendInput(
                    inputs.len() as u32,
                    inputs.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                );
            }
            if keep_open {
                thread::sleep(std::time::Duration::from_millis(28));
                settings_ui::refocus_input_panel();
            }
            return;
        }

        // 长文本 / 多行代码：临时剪贴板 Ctrl+V 粘贴并静默恢复原剪贴板
        let prev_clip = read_clipboard_text();
        SUPPRESS_CLIP_CAPTURE.store(true, Ordering::SeqCst);
        let wrote = write_clipboard_text_raw(&text);
        if wrote {
            thread::sleep(std::time::Duration::from_millis(18));
            let ctrl_v = [
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_CONTROL,
                            wScan: 0,
                            dwFlags: 0,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: b'V' as u16,
                            wScan: 0,
                            dwFlags: 0,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: b'V' as u16,
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_CONTROL,
                            wScan: 0,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                },
            ];
            SendInput(
                ctrl_v.len() as u32,
                ctrl_v.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
            thread::sleep(std::time::Duration::from_millis(110));
            if let Some(old) = prev_clip {
                let _ = write_clipboard_text_raw(&old);
                thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        SUPPRESS_CLIP_CAPTURE.store(false, Ordering::SeqCst);
        if keep_open {
            thread::sleep(std::time::Duration::from_millis(20));
            settings_ui::refocus_input_panel();
        }
    });
}
