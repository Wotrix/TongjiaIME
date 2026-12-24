//! 前台进程/应用识别、游戏防打扰追踪与全局热键解析注册。
use super::*;

/// 获取指定窗口所属进程的 `(完整路径, 纯小写可执行文件名)`
pub(crate) fn hwnd_process_info(hwnd: HWND) -> Option<(String, String)> {
    unsafe {
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        process_info(pid)
    }
}

pub(crate) fn process_info(pid: u32) -> Option<(String, String)> {
    unsafe {
        if pid == 0 {
            return None;
        }
        let hproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if hproc.is_null() {
            return None;
        }
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(hproc, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(hproc);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let name = full.rsplit(['\\', '/']).next()?.to_ascii_lowercase();
        if name.is_empty() {
            None
        } else {
            Some((full, name))
        }
    }
}

/// 获取当前系统前台窗口所属进程的 `(完整路径, 纯小写可执行文件名)`
pub(crate) fn foreground_process_info() -> Option<(String, String)> {
    unsafe { hwnd_process_info(GetForegroundWindow()) }
}

/// 迟到的后台模式通知可以更新自己的会话，但不能抢走前台工具栏和候选窗。
pub(crate) fn session_is_foreground(session_id: u64) -> bool {
    let pid = (session_id >> 32) as u32;
    if pid == 0 {
        return true;
    }
    let mut foreground = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut foreground) };
    pid == foreground
}

/// 获取当前系统前台窗口所属进程的纯小写可执行文件名（如 code.exe / weixin.exe）
pub(crate) fn foreground_process_exe() -> Option<String> {
    foreground_process_info().map(|(_, exe)| exe)
}

/// 过滤输入法自身、系统锁屏/壳与截图遮罩进程，避免污染按应用记忆表
pub(crate) fn should_remember_app_exe(exe_lower: &str) -> bool {
    if exe_lower.is_empty() || is_screenshot_tool_exe(exe_lower) {
        return false;
    }
    !matches!(
        exe_lower,
        "tj-win-svc.exe"
            | "tj-win-ui.exe"
            | "tj-settings.exe"
            | "applicationframehost.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "lockapp.exe"
            | "dwm.exe"
    )
}

#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(lptstrfilename: *const u16, lpdwhandle: *mut u32) -> u32;
    fn GetFileVersionInfoW(
        lptstrfilename: *const u16,
        dwhandle: u32,
        dwlen: u32,
        lpdata: *mut core::ffi::c_void,
    ) -> i32;
    fn VerQueryValueW(
        pblock: *const core::ffi::c_void,
        lpsubblock: *const u16,
        lplpbuffer: *mut *mut core::ffi::c_void,
        pulen: *mut u32,
    ) -> i32;
}

fn is_generic_engine_label(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    low.is_empty()
        || low.len() > 32
        || matches!(
            low.as_str(),
            "unrealgame"
                | "unreal engine"
                | "unrealengine"
                | "bootstrappackagedgame"
                | "unityplayer"
                | "unity"
                | "electron"
                | "cefclient"
                | "application"
                | "microsoft"
                | "windows"
                | "game"
                | "client"
                | "launcher"
                | "shipping"
                | "win64"
                | "binaries"
        )
        || low.starts_with("microsoft®")
        || low.starts_with("windows®")
        || low.ends_with(".exe")
}

/// 通过 Win32 `version.dll` 自动读取任意可执行文件的 `FileDescription` / `ProductName`（按路径缓存）
fn read_exe_product_name(full_path: &str) -> Option<String> {
    if full_path.is_empty() {
        return None;
    }
    static CACHE: OnceLock<Mutex<FxHashMap<String, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(FxHashMap::default()));
    if let Some(hit) = cache.lock().unwrap().get(full_path) {
        return hit.clone();
    }

    let resolved = unsafe {
        let wide_path = to_wide(full_path);
        let mut handle: u32 = 0;
        let sz = GetFileVersionInfoSizeW(wide_path.as_ptr(), &mut handle);
        if sz == 0 || sz > 2 * 1024 * 1024 {
            None
        } else {
            let mut buf = vec![0u8; sz as usize];
            if GetFileVersionInfoW(
                wide_path.as_ptr(),
                0,
                sz,
                buf.as_mut_ptr() as *mut core::ffi::c_void,
            ) == 0
            {
                None
            } else {
                let mut langs: Vec<(u16, u16)> = Vec::new();
                let trans_q = to_wide("\\VarFileInfo\\Translation");
                let mut trans_ptr: *mut core::ffi::c_void = null_mut();
                let mut trans_len: u32 = 0;
                if VerQueryValueW(
                    buf.as_ptr() as *const core::ffi::c_void,
                    trans_q.as_ptr(),
                    &mut trans_ptr,
                    &mut trans_len,
                ) != 0
                    && !trans_ptr.is_null()
                    && trans_len >= 4
                {
                    let pairs = (trans_len as usize) / 4;
                    let slice = std::slice::from_raw_parts(trans_ptr as *const u16, pairs * 2);
                    for i in 0..pairs.min(4) {
                        langs.push((slice[i * 2], slice[i * 2 + 1]));
                    }
                }
                // 补充常见简中 / 英文 Unicode 码页兜底
                for pair in [(0x0804u16, 0x04b0u16), (0x0409, 0x04b0), (0x0409, 0x04e4)] {
                    if !langs.contains(&pair) {
                        langs.push(pair);
                    }
                }

                let mut found: Option<String> = None;
                'outer: for field in ["FileDescription", "ProductName"] {
                    for &(lang, cp) in &langs {
                        let q = to_wide(&format!(
                            "\\StringFileInfo\\{lang:04x}{cp:04x}\\{field}"
                        ));
                        let mut val_ptr: *mut core::ffi::c_void = null_mut();
                        let mut val_len: u32 = 0;
                        if VerQueryValueW(
                            buf.as_ptr() as *const core::ffi::c_void,
                            q.as_ptr(),
                            &mut val_ptr,
                            &mut val_len,
                        ) != 0
                            && !val_ptr.is_null()
                            && val_len > 1
                        {
                            let raw = std::slice::from_raw_parts(
                                val_ptr as *const u16,
                                val_len as usize,
                            );
                            let s = String::from_utf16_lossy(raw)
                                .trim_matches('\0')
                                .trim()
                                .to_string();
                            if !is_generic_engine_label(&s) {
                                found = Some(s);
                                break 'outer;
                            }
                        }
                    }
                }
                found
            }
        }
    };

    let mut guard = cache.lock().unwrap();
    if guard.len() > 256 {
        guard.clear();
    }
    guard.insert(full_path.to_string(), resolved.clone());
    resolved
}

pub(crate) fn is_screenshot_tool_exe(exe_lower: &str) -> bool {
    matches!(
        exe_lower,
        "screenclippinghost.exe"
            | "snippingtool.exe"
            | "snipaste.exe"
            | "pixpin.exe"
            | "sharex.exe"
            | "fscapture.exe"
            | "greenshot.exe"
            | "lightshot.exe"
            | "flameshot.exe"
            | "qqscreencapture.exe"
            | "wechatocr.exe"
            | "gamebar.exe"
            | "nvidia share.exe"
            | "nvcontainer.exe"
    )
}

pub(crate) fn is_shell_or_self_exe(exe_lower: &str) -> bool {
    matches!(
        exe_lower,
        "explorer.exe"
            | "applicationframehost.exe"
            | "shellexperiencehost.exe"
            | "searchhost.exe"
            | "startmenuexperiencehost.exe"
            | "lockapp.exe"
            | "dwm.exe"
            | "tj-settings.exe"
            | "tj-win-svc.exe"
    )
}

pub(crate) fn is_likely_game_exe(exe_lower: &str, full_path: Option<&str>) -> bool {
    if exe_lower.contains("win64-shipping")
        || exe_lower.contains("deltaforce")
        || matches!(
            exe_lower,
            "tslgame.exe"
                | "valorant-win64-shipping.exe"
                | "league of legends.exe"
                | "leagueclientux.exe"
                | "yuanshen.exe"
                | "genshinimpact.exe"
                | "starrail.exe"
                | "zenlesszonezero.exe"
                | "cs2.exe"
                | "dota2.exe"
                | "narakabladepoint.exe"
                | "crossfire.exe"
                | "dnf.exe"
                | "overwatch.exe"
                | "r5apex.exe"
                | "r5apex_dx12.exe"
                | "eldenring.exe"
                | "cyberpunk2077.exe"
                | "gta5.exe"
                | "minecraft.windows.exe"
        )
    {
        return true;
    }
    if let Some(p) = full_path {
        let low = p.to_ascii_lowercase();
        if low.contains("\\steamapps\\common\\")
            || low.contains("\\wegameapps\\")
            || low.contains("\\epic games\\")
            || low.contains("\\riot games\\")
            || low.contains("\\binaries\\win64\\")
        {
            return true;
        }
    }
    false
}

/// 从游戏/软件路径向上推断有意义的目录名（如 `...\DeltaForce\Binaries\Win64\...` -> `DeltaForce`）
fn infer_app_from_path_ancestors(full_path: &str) -> Option<String> {
    let low_full = full_path.to_ascii_lowercase();
    if low_full.contains("deltaforce") || low_full.contains("三角洲") {
        return Some("三角洲行动".to_string());
    }
    if low_full.contains("wuthering") || low_full.contains("mingchao") || low_full.contains("鸣潮") {
        return Some("鸣潮".to_string());
    }
    if low_full.contains("blackmyth") || low_full.contains("wukong") {
        return Some("黑神话：悟空".to_string());
    }
    if low_full.contains("minecraft") {
        return Some("Minecraft".to_string());
    }
    let path = Path::new(full_path);
    let mut cur = path.parent();
    for _ in 0..4 {
        let Some(dir) = cur else {
            break;
        };
        if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
            let low = name.to_ascii_lowercase();
            let skip = matches!(
                low.as_str(),
                "win64"
                    | "win32"
                    | "binaries"
                    | "bin"
                    | "game"
                    | "client"
                    | "app"
                    | "common"
                    | "program files"
                    | "program files (x86)"
                    | "windows"
                    | "system32"
                    | "steamapps"
                    | "wegameapps"
            );
            if !skip && name.len() >= 2 && name.len() <= 28 {
                return Some(name.to_string());
            }
        }
        cur = dir.parent();
    }
    None
}

/// 将进程名与完整路径映射为简洁友好的应用名（支持热门游戏中文名 + Win32 FileDescription 自动读取）
pub(crate) fn friendly_app_name_with_path(exe: &str, full_path: Option<&str>) -> String {
    let lower = exe.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "chrome.exe" => Some("Chrome"),
        "msedge.exe" => Some("Edge"),
        "firefox.exe" => Some("Firefox"),
        "brave.exe" => Some("Brave"),
        "arc.exe" => Some("Arc"),
        "wechat.exe" | "weixin.exe" => Some("微信"),
        "qq.exe" => Some("QQ"),
        "dingtalk.exe" => Some("钉钉"),
        "feishu.exe" | "lark.exe" => Some("飞书"),
        "telegram.exe" => Some("Telegram"),
        "discord.exe" => Some("Discord"),
        "slack.exe" => Some("Slack"),
        "code.exe" => Some("VS Code"),
        "cursor.exe" => Some("Cursor"),
        "windsurf.exe" => Some("Windsurf"),
        "antigravity.exe" => Some("Antigravity"),
        "windowsterminal.exe" | "wt.exe" => Some("终端"),
        "pwsh.exe" | "powershell.exe" => Some("PowerShell"),
        "cmd.exe" => Some("命令提示符"),
        "notepad.exe" => Some("记事本"),
        "explorer.exe" => Some("资源管理器"),
        "wps.exe" => Some("WPS"),
        "winword.exe" => Some("Word"),
        "excel.exe" => Some("Excel"),
        "powerpnt.exe" => Some("PowerPoint"),
        "obsidian.exe" => Some("Obsidian"),
        "notion.exe" => Some("Notion"),
        "typora.exe" => Some("Typora"),
        "figma.exe" => Some("Figma"),
        "bilibili.exe" => Some("哔哩哔哩"),
        "cloudmusic.exe" => Some("网易云音乐"),
        "qqmusic.exe" => Some("QQ音乐"),
        "potplayermini64.exe" | "potplayermini.exe" => Some("PotPlayer"),
        "obs64.exe" => Some("OBS"),
        "steam.exe" | "steamwebhelper.exe" => Some("Steam"),
        "wegame.exe" | "tgp_daemon.exe" => Some("WeGame"),
        "epicgameslauncher.exe" => Some("Epic Games"),
        // 常见热门游戏
        "deltaforceclient-win64-shipping.exe"
        | "deltaforce.exe"
        | "df_launcher.exe"
        | "deltaforce_launcher.exe" => Some("三角洲行动"),
        "tslgame.exe" => Some("PUBG"),
        "valorant-win64-shipping.exe" => Some("无畏契约"),
        "league of legends.exe" | "leagueclientux.exe" => Some("英雄联盟"),
        "yuanshen.exe" | "genshinimpact.exe" => Some("原神"),
        "starrail.exe" => Some("崩坏：星穹铁道"),
        "zenlesszonezero.exe" => Some("绝区零"),
        "b1-win64-shipping.exe" => Some("黑神话：悟空"),
        "cs2.exe" => Some("CS2"),
        "dota2.exe" => Some("Dota 2"),
        "narakabladepoint.exe" => Some("永劫无间"),
        "crossfire.exe" => Some("穿越火线"),
        "dnf.exe" => Some("地下城与勇士"),
        "overwatch.exe" => Some("守望先锋"),
        "r5apex.exe" | "r5apex_dx12.exe" => Some("Apex 英雄"),
        "eldenring.exe" => Some("艾尔登法环"),
        "cyberpunk2077.exe" => Some("赛博朋克 2077"),
        "gta5.exe" => Some("GTA V"),
        "minecraft.windows.exe" => Some("Minecraft"),
        "screenclippinghost.exe"
        | "snippingtool.exe"
        | "snipaste.exe"
        | "pixpin.exe"
        | "sharex.exe"
        | "qqscreencapture.exe" => Some("系统截图"),
        _ => None,
    };
    if let Some(name) = mapped {
        return name.to_string();
    }
    if lower.contains("deltaforce") {
        return "三角洲行动".to_string();
    }
    if let Some(p) = full_path {
        // 先检查知名游戏路径关键词（处理通用的 Client-Win64-Shipping.exe 等）
        if lower.contains("win64-shipping") || lower == "javaw.exe" {
            if let Some(inferred) = infer_app_from_path_ancestors(p) {
                return inferred;
            }
        }
        if let Some(desc) = read_exe_product_name(p) {
            return desc;
        }
        if lower.contains("win64-shipping") {
            if let Some(inferred) = infer_app_from_path_ancestors(p) {
                return inferred;
            }
        }
    }
    let stem = exe
        .strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".EXE"))
        .unwrap_or(exe);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// 将前台进程名映射为简洁友好的应用名（对外兼容接口）
pub(crate) fn friendly_app_name(exe: &str) -> String {
    friendly_app_name_with_path(exe, None)
}

pub(crate) fn current_foreground_app_name() -> Option<String> {
    let (full, exe) = foreground_process_info()?;
    if is_shell_or_self_exe(&exe) && exe != "explorer.exe" {
        return None;
    }
    let name = friendly_app_name_with_path(&exe, Some(&full));
    if name.is_empty()
        || name.eq_ignore_ascii_case("Tj-settings")
        || name.eq_ignore_ascii_case("Tj-win-svc")
    {
        None
    } else {
        Some(name)
    }
}

/// 轻量前台应用追踪器：用于准确溯源游戏/全屏应用截图来源，防止截图工具或刚切回的编辑器被误标
#[derive(Debug, Default)]
pub(crate) struct ForegroundTracker {
    pub(crate) last_hwnd: isize,
    pub(crate) current_real: Option<(String, String, bool, Instant)>, // (exe_lower, display_name, is_game, switched_at)
    pub(crate) prev_real: Option<(String, String, bool, Instant)>,
    pub(crate) last_game: Option<(String, Instant)>,
}

impl ForegroundTracker {
    pub(crate) fn poll_foreground(&mut self) {
        let fg = unsafe { GetForegroundWindow() };
        let fg_id = fg as isize;
        if fg_id == 0 || fg_id == self.last_hwnd {
            return;
        }
        self.last_hwnd = fg_id;
        let Some((full, exe)) = hwnd_process_info(fg) else {
            return;
        };
        self.observe_process(&exe, Some(&full));
    }

    pub(crate) fn observe_process(&mut self, exe_lower: &str, full_path: Option<&str>) {
        if is_screenshot_tool_exe(exe_lower) || is_shell_or_self_exe(exe_lower) {
            return;
        }
        let name = friendly_app_name_with_path(exe_lower, full_path);
        if name.is_empty() {
            return;
        }
        let is_game = is_likely_game_exe(exe_lower, full_path);
        let now = Instant::now();
        if is_game {
            self.last_game = Some((name.clone(), now));
        }
        if let Some(ref cur) = self.current_real {
            if cur.0 == exe_lower {
                return;
            }
            self.prev_real = self.current_real.take();
        }
        self.current_real = Some((exe_lower.to_string(), name, is_game, now));
    }
}

/// 解析全局快捷键字符串（如 `"Alt+W"` / `"Ctrl+Shift+V"`）为 `(Win32 modifiers, vk, 规范化显示名)`；
/// 同时执行桐家内部热键与高危系统保留键冲突检查！
pub(crate) fn parse_global_hotkey(spec: &str) -> Result<Option<(u32, u32, String)>, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    let mut has_ctrl = false;
    let mut has_alt = false;
    let mut has_shift = false;
    let mut has_win = false;
    let mut key_tok: Option<String> = None;

    for raw_part in trimmed.split('+') {
        let p = raw_part.trim();
        if p.is_empty() {
            continue;
        }
        match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => has_ctrl = true,
            "alt" | "option" => has_alt = true,
            "shift" => has_shift = true,
            "win" | "meta" | "super" | "cmd" => has_win = true,
            _ => {
                if key_tok.is_some() {
                    return Err("仅支持「修饰键 + 单个主键」的组合".to_string());
                }
                key_tok = Some(p.to_string());
            }
        }
    }

    let Some(kraw) = key_tok else {
        return Err("请同时按下修饰键（Ctrl / Alt / Shift / Win）与一个主键".to_string());
    };
    if !(has_ctrl || has_alt || has_shift || has_win) {
        return Err("全局快捷键至少需要包含 Ctrl、Alt、Shift 或 Win 修饰键".to_string());
    }

    let (vk, key_label): (u32, String) = {
        let up = kraw.to_ascii_uppercase();
        if up.len() == 1 {
            let b = up.as_bytes()[0];
            if b.is_ascii_uppercase() || b.is_ascii_digit() {
                (b as u32, up)
            } else {
                match b {
                    b'`' | b'~' => (0xC0, "`".to_string()),
                    b'-' | b'_' => (0xBD, "-".to_string()),
                    b'=' | b'+' => (0xBB, "=".to_string()),
                    b'[' | b'{' => (0xDB, "[".to_string()),
                    b']' | b'}' => (0xDD, "]".to_string()),
                    b'\\' | b'|' => (0xDC, "\\".to_string()),
                    b';' | b':' => (0xBA, ";".to_string()),
                    b'\'' | b'"' => (0xDE, "'".to_string()),
                    b',' | b'<' => (0xBC, ",".to_string()),
                    b'.' | b'>' => (0xBE, ".".to_string()),
                    b'/' | b'?' => (0xBF, "/".to_string()),
                    _ => return Err(format!("暂不支持将该按键设为全局热键：{kraw}")),
                }
            }
        } else if let Some(num) = up.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
            if (1..=12).contains(&num) {
                (0x70 + num - 1, format!("F{num}"))
            } else {
                return Err(format!("不支持的功能键：{kraw}"));
            }
        } else {
            match up.as_str() {
                "SPACE" => (0x20, "Space".to_string()),
                "TAB" => (0x09, "Tab".to_string()),
                "INSERT" | "INS" => (0x2D, "Insert".to_string()),
                "DELETE" | "DEL" => (0x2E, "Delete".to_string()),
                "HOME" => (0x24, "Home".to_string()),
                "END" => (0x23, "End".to_string()),
                "PAGEUP" | "PGUP" => (0x21, "PageUp".to_string()),
                "PAGEDOWN" | "PGDN" => (0x22, "PageDown".to_string()),
                "BACKQUOTE" => (0xC0, "`".to_string()),
                "MINUS" => (0xBD, "-".to_string()),
                "EQUAL" => (0xBB, "=".to_string()),
                "PERIOD" => (0xBE, ".".to_string()),
                "COMMA" => (0xBC, ",".to_string()),
                "SLASH" => (0xBF, "/".to_string()),
                "SEMICOLON" => (0xBA, ";".to_string()),
                _ => return Err(format!("暂不支持将该按键设为全局热键：{kraw}")),
            }
        }
    };

    // 禁止纯 Shift + 常规打字键（会拦截正常大写字母与符号输入）
    if has_shift && !has_ctrl && !has_alt && !has_win && !(0x70..=0x7B).contains(&vk) {
        return Err("不能仅使用 Shift + 常规字符，否则会影响正常输入大写字母与标点".to_string());
    }

    let mut parts: Vec<&str> = Vec::with_capacity(5);
    let mut mods: u32 = MOD_NOREPEAT;
    if has_ctrl {
        mods |= MOD_CONTROL;
        parts.push("Ctrl");
    }
    if has_alt {
        mods |= MOD_ALT;
        parts.push("Alt");
    }
    if has_shift {
        mods |= MOD_SHIFT;
        parts.push("Shift");
    }
    if has_win {
        mods |= MOD_WIN;
        parts.push("Win");
    }
    parts.push(&key_label);
    let norm = parts.join("+");

    // 1. 桐家输入法内部固定快捷键冲突检查
    let internal_conflict = match norm.as_str() {
        "Ctrl+Space" => Some("游戏 / 全局切中英"),
        "Ctrl+." => Some("中英标点切换"),
        "Ctrl+Shift+F" => Some("简繁切换"),
        _ => None,
    };
    if let Some(who) = internal_conflict {
        return Err(format!("与桐家内置快捷键「{who}」（{norm}）冲突，请换一个组合"));
    }

    // 2. 高危系统/编辑通用快捷键冲突检查
    let sys_reserved = match norm.as_str() {
        "Ctrl+C" => Some("复制"),
        "Ctrl+V" => Some("粘贴"),
        "Ctrl+X" => Some("剪切"),
        "Ctrl+Z" => Some("撤销"),
        "Ctrl+Y" => Some("重做"),
        "Ctrl+A" => Some("全选"),
        "Ctrl+S" => Some("保存"),
        "Ctrl+F" => Some("查找"),
        "Ctrl+W" => Some("关闭标签页"),
        "Ctrl+T" => Some("新建标签页"),
        "Ctrl+N" => Some("新建窗口"),
        "Alt+F4" => Some("关闭窗口"),
        "Alt+Tab" => Some("切换窗口"),
        "Alt+Space" => Some("系统窗口菜单"),
        "Ctrl+Alt+Delete" => Some("系统安全选项"),
        "Win+L" => Some("锁屏"),
        "Win+D" => Some("显示桌面"),
        "Win+E" => Some("文件资源管理器"),
        "Win+R" => Some("运行对话框"),
        "Win+V" => Some("Windows 系统剪贴板"),
        _ => None,
    };
    if let Some(who) = sys_reserved {
        return Err(format!("「{norm}」为系统常用快捷键（{who}），建议改用 Alt / Ctrl+Shift 组合"));
    }

    Ok(Some((mods, vk, norm)))
}

pub(crate) struct HotkeySyncRequest {
    pub(crate) panel_spec: String,
    pub(crate) clip_spec: String,
    pub(crate) result: Result<(String, String), String>,
}

static CURRENT_ACTIVE_HOTKEYS: OnceLock<Mutex<(String, String)>> = OnceLock::new();

pub(crate) fn active_hotkeys_store() -> &'static Mutex<(String, String)> {
    CURRENT_ACTIVE_HOTKEYS.get_or_init(|| Mutex::new(("Alt+V".to_string(), "Alt+W".to_string())))
}

/// 在 UI 主消息线程上真实执行 Win32 `RegisterHotKey` 试注册与冲突检测；
/// 若任一热键已被系统或其他软件全局占用，自动完整回滚恢复旧热键并返回明确冲突提示。
pub(crate) unsafe fn sync_global_hotkeys_on_ui_thread(
    hwnd: HWND,
    panel_spec: &str,
    clip_spec: &str,
) -> Result<(String, String), String> {
    let parsed_panel = parse_global_hotkey(panel_spec)?;
    let parsed_clip = parse_global_hotkey(clip_spec)?;

    let norm_panel = parsed_panel
        .as_ref()
        .map(|(_, _, n)| n.clone())
        .unwrap_or_default();
    let norm_clip = parsed_clip
        .as_ref()
        .map(|(_, _, n)| n.clone())
        .unwrap_or_default();

    if !norm_panel.is_empty() && norm_panel == norm_clip {
        return Err(format!(
            "「综合输入板」与「独立剪贴板」不能设为同一个快捷键（{norm_panel}）"
        ));
    }

    let (old_panel, old_clip) = active_hotkeys_store().lock().unwrap().clone();

    // 先注销当前已注册热键（避免自我冲突）
    let _ = UnregisterHotKey(hwnd, HOTKEY_INPUT_PANEL_ID);
    let _ = UnregisterHotKey(hwnd, HOTKEY_CLIPBOARD_PANEL_ID);

    let mut reg_panel_ok = true;
    let mut failed_msg: Option<String> = None;

    if let Some((mods, vk, ref norm)) = parsed_panel {
        if RegisterHotKey(hwnd, HOTKEY_INPUT_PANEL_ID, mods, vk) == 0 {
            reg_panel_ok = false;
            failed_msg = Some(format!(
                "「综合输入板」快捷键 {norm} 已被 Windows 系统或其他软件占用，请换一个组合"
            ));
        }
    }

    if failed_msg.is_none() {
        if let Some((mods, vk, ref norm)) = parsed_clip {
            if RegisterHotKey(hwnd, HOTKEY_CLIPBOARD_PANEL_ID, mods, vk) == 0 {
                if reg_panel_ok && parsed_panel.is_some() {
                    let _ = UnregisterHotKey(hwnd, HOTKEY_INPUT_PANEL_ID);
                }
                failed_msg = Some(format!(
                    "「独立剪贴板」快捷键 {norm} 已被 Windows 系统或其他软件占用，请换一个组合"
                ));
            }
        }
    }

    if let Some(err) = failed_msg {
        // 完整回滚到先前的可用热键
        if let Ok(Some((mods, vk, _))) = parse_global_hotkey(&old_panel) {
            let _ = RegisterHotKey(hwnd, HOTKEY_INPUT_PANEL_ID, mods, vk);
        }
        if let Ok(Some((mods, vk, _))) = parse_global_hotkey(&old_clip) {
            let _ = RegisterHotKey(hwnd, HOTKEY_CLIPBOARD_PANEL_ID, mods, vk);
        }
        return Err(err);
    }

    *active_hotkeys_store().lock().unwrap() = (norm_panel.clone(), norm_clip.clone());
    Ok((norm_panel, norm_clip))
}

/// 跨线程同步更新并校验全局热键（供设置中心 RPC 调用）
pub(crate) fn apply_global_hotkeys_sync(
    panel_spec: &str,
    clip_spec: &str,
) -> Result<(String, String), String> {
    // 先在调用线程做快速语法 & 内部/系统保留键校验
    let parsed_panel = parse_global_hotkey(panel_spec)?;
    let parsed_clip = parse_global_hotkey(clip_spec)?;
    let norm_panel = parsed_panel.map(|x| x.2).unwrap_or_default();
    let norm_clip = parsed_clip.map(|x| x.2).unwrap_or_default();
    if !norm_panel.is_empty() && norm_panel == norm_clip {
        return Err(format!(
            "「综合输入板」与「独立剪贴板」不能设为同一个快捷键（{norm_panel}）"
        ));
    }

    let hwnd_raw = UI_HWND.load(Ordering::Acquire);
    if hwnd_raw == 0 {
        return Ok((norm_panel, norm_clip));
    }
    let mut req = HotkeySyncRequest {
        panel_spec: norm_panel,
        clip_spec: norm_clip,
        result: Err("热键同步超时".to_string()),
    };
    unsafe {
        SendMessageW(
            hwnd_raw as HWND,
            WM_APP_SYNC_HOTKEYS,
            0,
            &mut req as *mut HotkeySyncRequest as LPARAM,
        );
    }
    req.result
}
