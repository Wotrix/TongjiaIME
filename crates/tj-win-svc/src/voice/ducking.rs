//! 录音期间系统媒体自动轻柔降音（Audio Ducking）：
//! - 开麦时扫描默认播放设备的活跃音频会话（跳过自身进程），将外放音乐/视频柔和压低至原音量的 18%；
//! - RAII 守卫在松手、取消或异常退出时无条件恢复原音量，杜绝音乐串麦，也绝不会把用户音量永久变小。

use std::collections::HashMap;
use std::sync::Mutex;
use windows::core::Interface;
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionEnumerator,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

const DUCK_FACTOR: f32 = 0.18;

/// 同一时刻只保留一份还原表（按进程 PID 记录原始音量），防止连续快按覆盖真实原音量。
static ACTIVE_DUCKS: Mutex<Option<HashMap<u32, f32>>> = Mutex::new(None);

pub struct AudioDuckGuard {
    active: bool,
}

impl AudioDuckGuard {
    /// 立刻压低其他活跃播放会话的音量；若无活跃播放会话或系统不支持则静默无操作。
    pub fn engage() -> Self {
        let ok = unsafe { duck_other_sessions() };
        Self { active: ok }
    }

    /// 显式恢复音量（幂等）。
    pub fn restore(&mut self) {
        if self.active {
            self.active = false;
            unsafe {
                restore_other_sessions();
            }
        }
    }
}

impl Drop for AudioDuckGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

unsafe fn with_session_enumerator<R>(f: impl FnOnce(&IAudioSessionEnumerator) -> R) -> Option<R> {
    let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
    let com_inited = com_hr.is_ok();
    let res = (|| {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()?;
        let mgr: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
        let list = mgr.GetSessionEnumerator().ok()?;
        Some(f(&list))
    })();
    if com_inited {
        CoUninitialize();
    }
    res
}

unsafe fn duck_other_sessions() -> bool {
    let Ok(mut slot) = ACTIVE_DUCKS.lock() else {
        return false;
    };
    if slot.is_some() {
        return false;
    }
    let self_pid = GetCurrentProcessId();
    let mut saved: HashMap<u32, f32> = HashMap::new();

    let _ = with_session_enumerator(|list| {
        let count = list.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(ctrl) = list.GetSession(i) else {
                continue;
            };
            if ctrl.GetState().ok() != Some(AudioSessionStateActive) {
                continue;
            }
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let pid = ctrl2.GetProcessId().unwrap_or(0);
            if pid == 0 || pid == self_pid || saved.contains_key(&pid) {
                continue;
            }
            let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            if vol.GetMute().map(|b| b.as_bool()).unwrap_or(false) {
                continue;
            }
            let Ok(orig) = vol.GetMasterVolume() else {
                continue;
            };
            if orig <= 0.04 {
                continue;
            }
            let target = (orig * DUCK_FACTOR).clamp(0.02, orig);
            if vol.SetMasterVolume(target, std::ptr::null()).is_ok() {
                saved.insert(pid, orig);
            }
        }
    });

    if saved.is_empty() {
        false
    } else {
        *slot = Some(saved);
        true
    }
}

unsafe fn restore_other_sessions() {
    let saved = {
        let Ok(mut slot) = ACTIVE_DUCKS.lock() else {
            return;
        };
        slot.take()
    };
    let Some(saved) = saved else {
        return;
    };
    let _ = with_session_enumerator(|list| {
        let count = list.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(ctrl) = list.GetSession(i) else {
                continue;
            };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let pid = ctrl2.GetProcessId().unwrap_or(0);
            let Some(&orig) = saved.get(&pid) else {
                continue;
            };
            if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                let _ = vol.SetMasterVolume(orig.clamp(0.0, 1.0), std::ptr::null());
            }
        }
    });
}
