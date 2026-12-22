//! Windows 11 任务栏原生「中/英」语言栏指示按钮（ITfLangBarItemButton + ITfSource）
//! 配合 GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT 与 GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT，
//! 与右侧 LanguageProfile 紫色品牌 Logo 组成完整的 Win11 原生双槽位：[ 中/英 ] [ 紫色 Logo ]。

use crate::guard::{guard_com, guard_com_err, guard_value};
use crate::guids::CLSID_TONGJIA_RUST_TIP;
use std::cell::RefCell;
use std::rc::Rc;
use tj_ipc::SpecialAction;
use windows::Win32::Foundation::{HINSTANCE, POINT, RECT};
use windows::Win32::Graphics::Gdi::HBITMAP;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::TextServices::{
    ITfLangBarItem, ITfLangBarItemButton, ITfLangBarItemButton_Impl, ITfLangBarItemMgr,
    ITfLangBarItemSink, ITfLangBarItem_Impl, ITfMenu, ITfSource, ITfSource_Impl, ITfThreadMgr,
    TfLBIClick, GUID_LBI_INPUTMODE, TF_LANGBARITEMINFO, TF_LBI_CLK_RIGHT, TF_LBI_ICON,
    TF_LBI_STATUS, TF_LBI_STATUS_HIDDEN, TF_LBI_STYLE_BTN_BUTTON, TF_LBI_STYLE_SHOWNINTRAY,
    TF_LBI_TEXT, TF_LBI_TOOLTIP, TF_LBMENUF_CHECKED, TF_LBMENUF_SEPARATOR,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetSystemMetrics, LoadImageW, ASFW_ANY, HICON,
    IMAGE_ICON, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON,
};
use windows_core::{implement, w, BOOL, BSTR, GUID, IUnknown, Interface, PCWSTR, Ref, Result};

const IDI_MODE_ZH: u16 = 101;
const IDI_MODE_EN: u16 = 102;
const IDI_MODE_CAPS: u16 = 103;
const IDI_MODE_ZH_TRAD: u16 = 104;
const IDI_MODE_ZH_DARK: u16 = 201;
const IDI_MODE_EN_DARK: u16 = 202;
const IDI_MODE_CAPS_DARK: u16 = 203;
const IDI_MODE_ZH_TRAD_DARK: u16 = 204;

const MENU_CHINESE: u32 = 1;
const MENU_ENGLISH: u32 = 2;
const MENU_SIMPLIFIED: u32 = 3;
const MENU_TRADITIONAL: u32 = 4;
const MENU_TOGGLE_PUNCT: u32 = 5;
const MENU_SNIPPETS: u32 = 6;
const MENU_DICT: u32 = 7;
const MENU_SETTINGS: u32 = 8;

/// 读取 Windows 任务栏浅/深色主题（SystemUsesLightTheme: 0=深色任务栏，1=浅色任务栏）
fn is_taskbar_dark_theme() -> bool {
    unsafe {
        let mut val: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        );
        status.is_ok() && val == 0
    }
}

/// 读取任务栏所在窗口的真实 DPI，避免低 DPI 宿主进程返回 96 DPI 导致指示器图标偏小/模糊
fn taskbar_icon_target_px() -> i32 {
    unsafe {
        let dpi = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
            .ok()
            .filter(|h| !h.is_invalid())
            .map(|h| GetDpiForWindow(h))
            .filter(|&d| d >= 96)
            .unwrap_or_else(|| GetDpiForSystem().max(96));
        // Win11 任务栏 InputIndicator 槽位标准为 24 DIP（100%=24px, 125%=30px, 150%=36px, 200%=48px）
        ((24 * dpi + 48) / 96).clamp(20, 64) as i32
    }
}

pub struct ModeButtonState {
    pub chinese: bool,
    pub caps_on: bool,
    pub traditional: bool,
    pub shown: bool,
    /// 支持 Win11 任务栏多订阅者（经典语言栏 + Modern Systray InputIndicator），防止后者覆盖前者导致切换无变化！
    pub sinks: Vec<(u32, ITfLangBarItemSink)>,
    pub next_cookie: u32,
    /// 使用 Rc 以便在释放 RefCell 借用后再调用，彻底杜绝 COM 同步回调重入 borrow_mut() 炸崩 explorer.exe！
    pub on_mode_click: Option<Rc<dyn Fn(bool)>>,
    pub on_traditional_click: Option<Rc<dyn Fn(bool)>>,
    pub on_special_action: Option<Rc<dyn Fn(SpecialAction)>>,
}

#[implement(ITfLangBarItemButton, ITfSource)]
pub struct LangBarModeButton {
    inner: Rc<RefCell<ModeButtonState>>,
}

impl LangBarModeButton {
    fn create(inner: Rc<RefCell<ModeButtonState>>) -> ITfLangBarItemButton {
        crate::dll_add_ref();
        Self { inner }.into()
    }
}

impl Drop for LangBarModeButton {
    fn drop(&mut self) {
        guard_value("LangBarModeButton::drop", (), || {
            crate::dll_release();
        });
    }
}

pub struct LangBarHandle {
    inner: Rc<RefCell<ModeButtonState>>,
}

impl LangBarHandle {
    pub fn update_state(&self, chinese: bool, caps_on: bool, traditional: bool, force: bool) {
        let sinks: Vec<ITfLangBarItemSink> = {
            let mut st = self.inner.borrow_mut();
            if !force && st.chinese == chinese && st.caps_on == caps_on && st.traditional == traditional {
                return;
            }
            st.chinese = chinese;
            st.caps_on = caps_on;
            st.traditional = traditional;
            st.sinks.iter().map(|(_, s)| s.clone()).collect()
        };
        for s in sinks {
            unsafe {
                let _ = s.OnUpdate(TF_LBI_ICON | TF_LBI_TEXT | TF_LBI_TOOLTIP | TF_LBI_STATUS);
            }
        }
    }
}

pub struct LangBarController {
    mgr: Option<ITfLangBarItemMgr>,
    item: Option<ITfLangBarItem>,
    inner: Rc<RefCell<ModeButtonState>>,
}

impl LangBarController {
    pub fn attach(
        tm: &ITfThreadMgr,
        chinese: bool,
        caps_on: bool,
        traditional: bool,
        on_mode_click: impl Fn(bool) + 'static,
        on_traditional_click: impl Fn(bool) + 'static,
        on_special_action: impl Fn(SpecialAction) + 'static,
    ) -> Self {
        let inner = Rc::new(RefCell::new(ModeButtonState {
            chinese,
            caps_on,
            traditional,
            shown: true,
            sinks: Vec::new(),
            next_cookie: 0x544A_0001,
            on_mode_click: Some(Rc::new(on_mode_click)),
            on_traditional_click: Some(Rc::new(on_traditional_click)),
            on_special_action: Some(Rc::new(on_special_action)),
        }));
        let btn: ITfLangBarItemButton = LangBarModeButton::create(Rc::clone(&inner));
        let item: ITfLangBarItem = match btn.cast() {
            Ok(i) => i,
            Err(_) => {
                return Self {
                    mgr: None,
                    item: None,
                    inner,
                };
            }
        };

        let mgr = tm.cast::<ITfLangBarItemMgr>().ok();
        if let Some(m) = &mgr {
            unsafe {
                if m.AddItem(&item).is_ok() {
                    return Self {
                        mgr,
                        item: Some(item),
                        inner,
                    };
                }
            }
        }
        Self {
            mgr: None,
            item: None,
            inner,
        }
    }

    pub fn clone_handle(&self) -> LangBarHandle {
        LangBarHandle {
            inner: Rc::clone(&self.inner),
        }
    }

    pub fn detach(&mut self) {
        let mgr = self.mgr.take();
        let item = self.item.take();
        if let Ok(mut st) = self.inner.try_borrow_mut() {
            st.sinks.clear();
            st.on_mode_click = None;
            st.on_traditional_click = None;
            st.on_special_action = None;
        }
        if let (Some(mgr), Some(item)) = (mgr, item) {
            unsafe {
                let _ = mgr.RemoveItem(&item);
            }
        }
    }
}

impl Drop for LangBarController {
    fn drop(&mut self) {
        guard_value("LangBarController::drop", (), || {
            self.detach();
        });
    }
}

impl ITfLangBarItem_Impl for LangBarModeButton_Impl {
    fn GetInfo(&self, pinfo: *mut TF_LANGBARITEMINFO) -> Result<()> {
        guard_com_err(
            "ITfLangBarItem::GetInfo",
            windows::Win32::Foundation::E_FAIL,
            || {
                if pinfo.is_null() {
                    return Err(windows::Win32::Foundation::E_INVALIDARG.into());
                }
                unsafe {
                    let info = &mut *pinfo;
                    info.clsidService = CLSID_TONGJIA_RUST_TIP;
                    info.guidItem = GUID_LBI_INPUTMODE;
                    info.dwStyle = TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_SHOWNINTRAY;
                    info.ulSort = 0;
                    let desc = "桐家输入法";
                    let wide: Vec<u16> = desc.encode_utf16().collect();
                    let n = wide.len().min(info.szDescription.len() - 1);
                    info.szDescription.fill(0);
                    info.szDescription[..n].copy_from_slice(&wide[..n]);
                }
                Ok(())
            },
        )
    }

    fn GetStatus(&self) -> Result<u32> {
        guard_com("ITfLangBarItem::GetStatus", TF_LBI_STATUS_HIDDEN, || {
            let st = self.inner.borrow();
            Ok(if st.shown { 0 } else { TF_LBI_STATUS_HIDDEN })
        })
    }

    fn Show(&self, fshow: BOOL) -> Result<()> {
        guard_com("ITfLangBarItem::Show", (), || {
            let sinks: Vec<ITfLangBarItemSink> = {
                let mut st = self.inner.borrow_mut();
                st.shown = fshow.as_bool();
                st.sinks.iter().map(|(_, s)| s.clone()).collect()
            };
            for s in sinks {
                unsafe {
                    let _ = s.OnUpdate(TF_LBI_STATUS);
                }
            }
            Ok(())
        })
    }

    fn GetTooltipString(&self) -> Result<BSTR> {
        guard_com_err(
            "ITfLangBarItem::GetTooltipString",
            windows::Win32::Foundation::E_FAIL,
            || {
                let st = self.inner.borrow();
                let tip = if st.caps_on {
                    "桐家输入法 · 大写英文 (CapsLock)"
                } else if st.chinese && st.traditional {
                    "桐家输入法 · 通用繁体 (Ctrl+Shift+F 切简体)"
                } else if st.chinese {
                    "桐家输入法 · 简体中文 (Ctrl+Shift+F 切繁体)"
                } else {
                    "桐家输入法 · 英文"
                };
                Ok(BSTR::from(tip))
            },
        )
    }
}

impl ITfLangBarItemButton_Impl for LangBarModeButton_Impl {
    fn OnClick(&self, click: TfLBIClick, pt: &POINT, _prcarea: *const RECT) -> Result<()> {
        guard_com("ITfLangBarItemButton::OnClick", (), || {
            if click == TF_LBI_CLK_RIGHT {
                unsafe {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                }
                let cb_opt = {
                    let st = self.inner.borrow();
                    st.on_special_action.clone()
                };
                if let Some(cb) = cb_opt {
                    cb(SpecialAction::ShowTrayMenu { x: pt.x, y: pt.y });
                }
                return Ok(());
            }
            let (target_cn, cb_opt) = {
                let st = self.inner.borrow();
                (!st.chinese, st.on_mode_click.clone())
            };
            if let Some(cb) = cb_opt {
                cb(target_cn);
            }
            Ok(())
        })
    }

    fn InitMenu(&self, pmenu: Ref<'_, ITfMenu>) -> Result<()> {
        guard_com("ITfLangBarItemButton::InitMenu", (), || {
            let Some(menu) = pmenu.as_ref() else {
                return Ok(());
            };
            let (chinese, traditional) = {
                let st = self.inner.borrow();
                (st.chinese, st.traditional)
            };
            let add_item = |id: u32, flags: u32, label: &str| unsafe {
                let wide: Vec<u16> = label.encode_utf16().collect();
                let _ = menu.AddMenuItem(
                    id,
                    flags,
                    HBITMAP::default(),
                    HBITMAP::default(),
                    &wide,
                    std::ptr::null_mut(),
                );
            };
            let add_sep = || unsafe {
                let _ = menu.AddMenuItem(
                    0,
                    TF_LBMENUF_SEPARATOR,
                    HBITMAP::default(),
                    HBITMAP::default(),
                    &[],
                    std::ptr::null_mut(),
                );
            };

            add_item(MENU_CHINESE, if chinese { TF_LBMENUF_CHECKED } else { 0 }, "中文");
            add_item(MENU_ENGLISH, if !chinese { TF_LBMENUF_CHECKED } else { 0 }, "英文");
            add_sep();
            add_item(MENU_SIMPLIFIED, if !traditional { TF_LBMENUF_CHECKED } else { 0 }, "简体中文");
            add_item(
                MENU_TRADITIONAL,
                if traditional { TF_LBMENUF_CHECKED } else { 0 },
                "通用繁体 (Ctrl+Shift+F)",
            );
            add_item(MENU_TOGGLE_PUNCT, 0, "切换中/英标点 (Ctrl+.)");
            add_sep();
            add_item(MENU_SNIPPETS, 0, "常用语和剪贴板");
            add_item(MENU_DICT, 0, "词库与数据");
            add_item(MENU_SETTINGS, 0, "设置");
            Ok(())
        })
    }

    fn OnMenuSelect(&self, wid: u32) -> Result<()> {
        guard_com("ITfLangBarItemButton::OnMenuSelect", (), || {
            match wid {
                MENU_CHINESE | MENU_ENGLISH => {
                    let want_cn = wid == MENU_CHINESE;
                    let cb_opt = {
                        let st = self.inner.borrow();
                        if st.chinese != want_cn {
                            st.on_mode_click.clone()
                        } else {
                            None
                        }
                    };
                    if let Some(cb) = cb_opt {
                        cb(want_cn);
                    }
                }
                MENU_SIMPLIFIED | MENU_TRADITIONAL => {
                    let want_trad = wid == MENU_TRADITIONAL;
                    let cb_opt = {
                        let st = self.inner.borrow();
                        if st.traditional != want_trad {
                            st.on_traditional_click.clone()
                        } else {
                            None
                        }
                    };
                    if let Some(cb) = cb_opt {
                        cb(want_trad);
                    }
                }
                MENU_TOGGLE_PUNCT | MENU_SNIPPETS | MENU_DICT | MENU_SETTINGS => {
                    let action = match wid {
                        MENU_TOGGLE_PUNCT => SpecialAction::TogglePunct,
                        MENU_SNIPPETS => SpecialAction::OpenSnippets,
                        MENU_DICT => SpecialAction::OpenDict,
                        _ => SpecialAction::OpenSettings,
                    };
                    if matches!(wid, MENU_SNIPPETS | MENU_DICT | MENU_SETTINGS) {
                        unsafe {
                            let _ = AllowSetForegroundWindow(ASFW_ANY);
                        }
                    }
                    let cb_opt = {
                        let st = self.inner.borrow();
                        st.on_special_action.clone()
                    };
                    if let Some(cb) = cb_opt {
                        cb(action);
                    }
                }
                _ => {}
            }
            Ok(())
        })
    }

    fn GetIcon(&self) -> Result<HICON> {
        guard_com_err(
            "ITfLangBarItemButton::GetIcon",
            windows::Win32::Foundation::E_FAIL,
            || {
                let (caps_on, chinese, traditional) = {
                    let st = self.inner.borrow();
                    (st.caps_on, st.chinese, st.traditional)
                };
                let hinst: HINSTANCE = crate::dll_hinstance();
                let dark = is_taskbar_dark_theme();
                let res_id = if caps_on {
                    if dark { IDI_MODE_CAPS_DARK } else { IDI_MODE_CAPS }
                } else if chinese && traditional {
                    if dark { IDI_MODE_ZH_TRAD_DARK } else { IDI_MODE_ZH_TRAD }
                } else if chinese {
                    if dark { IDI_MODE_ZH_DARK } else { IDI_MODE_ZH }
                } else if dark {
                    IDI_MODE_EN_DARK
                } else {
                    IDI_MODE_EN
                };
                unsafe {
                    let target_px = taskbar_icon_target_px();
                    let sm_sz = GetSystemMetrics(SM_CXSMICON).max(16);
                    let lg_sz = GetSystemMetrics(SM_CXICON).max(32);
                    for sz in [target_px, 32i32, 24i32, lg_sz, sm_sz] {
                        if let Ok(h) = LoadImageW(
                            Some(hinst),
                            PCWSTR(res_id as usize as *const u16),
                            IMAGE_ICON,
                            sz,
                            sz,
                            LR_DEFAULTCOLOR,
                        ) {
                            if !h.is_invalid() {
                                return Ok(HICON(h.0));
                            }
                        }
                    }
                }
                Err(windows::Win32::Foundation::E_FAIL.into())
            },
        )
    }

    fn GetText(&self) -> Result<BSTR> {
        guard_com_err(
            "ITfLangBarItemButton::GetText",
            windows::Win32::Foundation::E_FAIL,
            || {
                let st = self.inner.borrow();
                let txt = if st.caps_on {
                    "A"
                } else if st.chinese && st.traditional {
                    "繁"
                } else if st.chinese {
                    "中"
                } else {
                    "英"
                };
                Ok(BSTR::from(txt))
            },
        )
    }
}

impl ITfSource_Impl for LangBarModeButton_Impl {
    fn AdviseSink(&self, riid: *const GUID, punk: Ref<'_, IUnknown>) -> Result<u32> {
        guard_com_err(
            "ITfSource::AdviseSink",
            windows::Win32::Foundation::E_FAIL,
            || {
                if riid.is_null() {
                    return Err(windows::Win32::Foundation::E_INVALIDARG.into());
                }
                unsafe {
                    if *riid != ITfLangBarItemSink::IID {
                        return Err(windows::Win32::Foundation::E_NOINTERFACE.into());
                    }
                }
                let Some(unk) = punk.as_ref() else {
                    return Err(windows::Win32::Foundation::E_INVALIDARG.into());
                };
                let sink: ITfLangBarItemSink = unk.cast()?;
                let mut st = self.inner.borrow_mut();
                let cookie = st.next_cookie;
                st.next_cookie = st.next_cookie.wrapping_add(1).max(1);
                st.sinks.push((cookie, sink));
                Ok(cookie)
            },
        )
    }

    fn UnadviseSink(&self, dwcookie: u32) -> Result<()> {
        guard_com("ITfSource::UnadviseSink", (), || {
            self.inner.borrow_mut().sinks.retain(|(c, _)| *c != dwcookie);
            Ok(())
        })
    }
}
