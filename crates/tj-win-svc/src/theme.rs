//! 候选浮窗配色主题与 Windows 浅/深色系统主题探测。

use crate::{argb, rgb, to_wide};
use std::ptr::null_mut;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::COLORREF;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) struct Theme {
    pub(crate) surface: u32,
    pub(crate) dwm_border: COLORREF,
    pub(crate) hairline: u32,
    pub(crate) brand: u32,
    pub(crate) brand_strong: u32,
    pub(crate) selected_bg: u32,
    pub(crate) selected_border: u32,
    pub(crate) hover_bg: u32,
    pub(crate) selected_text: COLORREF,
    pub(crate) selected_num: COLORREF,
    pub(crate) cell_bg: u32,
    pub(crate) text: COLORREF,
    pub(crate) text_dim: COLORREF,
    pub(crate) text_dim_argb: u32,
    pub(crate) text_faint: COLORREF,
    pub(crate) toast_bg: u32,
}

impl Theme {
    pub(crate) fn for_accent(accent: u8, light: bool) -> Self {
        let mut t = if light { Self::light() } else { Self::dark() };
        match accent {
            1 => {
                // 浅粉（清透樱花浅粉：浅粉高亮胶囊配深玫红文字，既柔和又高对比）
                if light {
                    t.brand = argb(255, 242, 162, 188);
                    t.brand_strong = argb(255, 194, 72, 114);
                    t.selected_bg = argb(255, 250, 214, 226);
                    t.selected_text = rgb(122, 35, 66);
                    t.selected_num = rgb(156, 62, 96);
                    t.dwm_border = rgb(249, 226, 234);
                    t.hairline = argb(255, 248, 228, 236);
                    t.hover_bg = argb(255, 254, 245, 248);
                } else {
                    t.brand = argb(255, 236, 162, 188);
                    t.brand_strong = argb(255, 246, 186, 208);
                    t.selected_bg = argb(255, 234, 164, 188);
                    t.selected_text = rgb(58, 17, 33);
                    t.selected_num = rgb(92, 34, 56);
                    t.dwm_border = rgb(96, 64, 78);
                }
            }
            2 => {
                // 玫红
                t.brand = argb(255, 208, 84, 122);
                t.brand_strong = argb(255, 192, 68, 106);
                t.selected_bg = argb(255, 208, 84, 122);
                if light {
                    t.dwm_border = rgb(246, 221, 230);
                    t.hairline = argb(255, 246, 226, 234);
                    t.hover_bg = argb(255, 253, 242, 246);
                } else {
                    t.dwm_border = rgb(92, 56, 72);
                }
            }
            3 => {
                // 青色
                t.brand = argb(255, 31, 168, 154);
                t.brand_strong = argb(255, 22, 146, 134);
                t.selected_bg = argb(255, 31, 168, 154);
                if light {
                    t.dwm_border = rgb(214, 239, 236);
                    t.hairline = argb(255, 222, 241, 238);
                    t.hover_bg = argb(255, 238, 250, 248);
                } else {
                    t.dwm_border = rgb(50, 82, 80);
                }
            }
            4 => {
                // 曜石灰
                if light {
                    t.brand = argb(255, 46, 50, 64);
                    t.brand_strong = argb(255, 32, 35, 46);
                    t.selected_bg = argb(255, 46, 50, 64);
                    t.dwm_border = rgb(224, 226, 232);
                    t.hairline = argb(255, 230, 232, 238);
                    t.hover_bg = argb(255, 242, 243, 247);
                } else {
                    t.brand = argb(255, 114, 122, 146);
                    t.brand_strong = argb(255, 138, 146, 170);
                    t.selected_bg = argb(255, 92, 100, 124);
                    t.dwm_border = rgb(72, 76, 88);
                }
            }
            _ => {} // 0: 桐家紫（默认）
        }
        t
    }

    fn light() -> Self {
        Self {
            surface: argb(255, 252, 252, 255),       // #FCFCFF 极纯净微冷霜白毛玻璃基准底
            dwm_border: rgb(224, 220, 240),          // 柔和通透 Win11 淡紫玻璃边
            hairline: argb(255, 230, 225, 243),      // 细腻分隔线
            brand: argb(255, 161, 135, 226),         // #A187E2 桐家品牌紫
            brand_strong: argb(255, 132, 110, 222),  // #846EDE
            selected_bg: argb(255, 161, 135, 226),   // #A187E2
            selected_border: 0,
            hover_bg: argb(255, 243, 239, 252),      // #F3EFFC
            selected_text: rgb(255, 255, 255),
            selected_num: rgb(242, 236, 255),
            cell_bg: argb(255, 248, 247, 253),       // #F8F7FD
            text: rgb(42, 41, 52),                   // #2A2934 高对比清透深墨字
            text_dim: rgb(138, 134, 158),            // #8A869E
            text_dim_argb: argb(255, 138, 134, 158),
            text_faint: rgb(146, 142, 166),
            toast_bg: argb(255, 252, 252, 255),
        }
    }

    fn dark() -> Self {
        Self {
            surface: argb(255, 34, 34, 46),          // #22222E 优雅深烟紫毛玻璃基准底
            dwm_border: rgb(78, 76, 98),
            hairline: argb(255, 66, 64, 80),         // #424050
            brand: argb(255, 161, 135, 226),         // #A187E2
            brand_strong: argb(255, 188, 174, 248),  // #BCAEF8
            selected_bg: argb(255, 161, 135, 226),
            selected_border: 0,
            hover_bg: argb(255, 54, 53, 68),         // #363544
            selected_text: rgb(255, 255, 255),
            selected_num: rgb(242, 236, 255),
            cell_bg: argb(255, 46, 45, 59),          // #2E2D3B
            text: rgb(246, 245, 250),                // #F6F5FA
            text_dim: rgb(174, 171, 188),            // #AEABBC
            text_dim_argb: argb(255, 174, 171, 188),
            text_faint: rgb(144, 141, 158),          // #908D9E
            toast_bg: argb(255, 34, 34, 46),
        }
    }
}

pub(crate) fn is_system_light_theme() -> bool {
    // 2 秒 TTL 缓存系统主题，避免每次击键和 100Hz 动画循环重复查询 Windows 注册表
    static CACHE: OnceLock<Mutex<(std::time::Instant, bool)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        Mutex::new((
            std::time::Instant::now() - std::time::Duration::from_secs(10),
            true,
        ))
    });
    if let Ok(mut guard) = cache.lock() {
        if guard.0.elapsed() < std::time::Duration::from_secs(2) {
            return guard.1;
        }
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let name = to_wide("AppsUseLightTheme");
        let mut val: u32 = 1;
        let mut sz: u32 = std::mem::size_of::<u32>() as u32;
        unsafe {
            let _ = RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                &mut val as *mut u32 as *mut _,
                &mut sz,
            );
        }
        let light = val != 0;
        *guard = (std::time::Instant::now(), light);
        return light;
    }
    true
}

pub(crate) fn resolve_light_theme(theme_mode: &str) -> bool {
    match theme_mode {
        "light" => true,
        "dark" => false,
        _ => is_system_light_theme(),
    }
}

