//! WASAPI 共享模式麦克风采集器：
//! - 优先以 `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY`
//!   请求系统直接输出 16 kHz / 单声道 / IEEE Float；
//! - 若驱动不支持自动转换，则回落到设备默认 MixFormat，软件混为单声道并重采样到 16 kHz；
//! - 独立线程采集，实时更新原子波形电平（0..=1000）与已录制毫秒数，最长 60 秒自动截断。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

const FMT_PCM: u16 = 1;
const FMT_IEEE_FLOAT: u16 = 3;
const FMT_EXTENSIBLE: u16 = 0xFFFE;
const SUBTYPE_PCM: GUID = GUID::from_u128(0x0000_0001_0000_0010_8000_00aa_0038_9b71);
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
pub const MAX_RECORD_SECS: u64 = 60;

/// 与 UI 共享的实时 5 频段音频电平快照（锁外原子读取，绘波形不阻塞录音线程）
pub struct LiveMeter {
    pub level_permille: AtomicU32,
    /// 5 根波形柱各自独立的真实实时能量（0..=1000），覆盖 180Hz–3200Hz 人声核心频段
    pub bands: [AtomicU32; 5],
    pub elapsed_ms: AtomicU32,
    pub auto_stopped: AtomicBool,
}

impl Default for LiveMeter {
    fn default() -> Self {
        Self {
            level_permille: AtomicU32::new(0),
            bands: [
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
            ],
            elapsed_ms: AtomicU32::new(0),
            auto_stopped: AtomicBool::new(false),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioInputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

unsafe fn read_reg_sz_hklm(subkey: &str, value_name: &str) -> Option<String> {
    let sub_w = crate::to_wide(subkey);
    let val_w = crate::to_wide(value_name);
    let mut size: u32 = 0;
    let st = RegGetValueW(
        HKEY_LOCAL_MACHINE,
        sub_w.as_ptr(),
        val_w.as_ptr(),
        RRF_RT_REG_SZ,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        &mut size,
    );
    if st != 0 || size < 2 || size > 4096 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize + 1) / 2];
    let st2 = RegGetValueW(
        HKEY_LOCAL_MACHINE,
        sub_w.as_ptr(),
        val_w.as_ptr(),
        RRF_RT_REG_SZ,
        std::ptr::null_mut(),
        buf.as_mut_ptr() as *mut _,
        &mut size,
    );
    if st2 != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

unsafe fn friendly_name_for_endpoint_id(endpoint_id: &str, fallback_idx: usize) -> String {
    // Windows 端点 ID 形如 `{0.0.1.00000000}.{guid}`，提取后半段 `{guid}` 查 MMDevices 注册表友好名
    let guid = endpoint_id
        .rsplit_once('.')
        .map(|(_, g)| g)
        .unwrap_or(endpoint_id);
    let key = format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{guid}\Properties"
    );
    let dev = read_reg_sz_hklm(&key, "{a45c254e-df1c-4efd-8020-67d146a850e0},2")
        .or_else(|| read_reg_sz_hklm(&key, "{a45c254e-df1c-4efd-8020-67d146a850e0},14"));
    let iface = read_reg_sz_hklm(&key, "{b3f8fa53-0004-438e-9003-51a46e139bfc},6");
    match (dev, iface) {
        (Some(d), Some(i)) if !d.contains(&i) => format!("{d} ({i})"),
        (Some(d), _) => d,
        (None, Some(i)) => i,
        (None, None) => format!("麦克风 #{}", fallback_idx + 1),
    }
}

/// 枚举当前系统所有可用的音频输入（麦克风）设备，默认设备排在最前。
pub fn list_input_devices() -> Vec<AudioInputDevice> {
    unsafe {
        let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let com_inited = com_hr.is_ok();
        let mut out = Vec::new();

        if let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        {
            let default_id = enumerator
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .ok()
                .and_then(|dev| {
                    let pw = dev.GetId().ok()?;
                    let s = pw.to_string().ok();
                    CoTaskMemFree(Some(pw.0 as *const _));
                    s
                });

            if let Ok(coll) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
                let count = coll.GetCount().unwrap_or(0);
                for idx in 0..count {
                    let Ok(dev) = coll.Item(idx) else { continue };
                    let Ok(pw) = dev.GetId() else { continue };
                    let id = pw.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pw.0 as *const _));
                    if id.is_empty() {
                        continue;
                    }
                    let is_default = default_id.as_deref() == Some(id.as_str());
                    let name = friendly_name_for_endpoint_id(&id, idx as usize);
                    out.push(AudioInputDevice {
                        id,
                        name,
                        is_default,
                    });
                }
            }
        }

        if com_inited {
            CoUninitialize();
        }
        out.sort_by_key(|d| !d.is_default);
        out
    }
}

/// 设置页轻量麦克风电平测试监听（只测电平与 5 频段，不保存录音也不触发识别）
pub struct MicTestMonitor {
    stop_flag: Arc<AtomicBool>,
    meter: Arc<LiveMeter>,
    handle: Option<JoinHandle<()>>,
}

impl MicTestMonitor {
    pub fn start(device_id: Option<String>) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let meter = Arc::new(LiveMeter::default());
        let stop_c = Arc::clone(&stop_flag);
        let meter_c = Arc::clone(&meter);
        let live_dummy = Arc::new(Mutex::new((TARGET_SAMPLE_RATE, Vec::new())));
        let handle = thread::Builder::new()
            .name("tj-voice-mic-test".into())
            .spawn(move || unsafe {
                let no_silence_end = AtomicBool::new(false);
                let _ = run_wasapi_capture(
                    &stop_c,
                    &no_silence_end,
                    &meter_c,
                    &live_dummy,
                    device_id.as_deref(),
                    true,
                );
            })
            .ok();
        Self {
            stop_flag,
            meter,
            handle,
        }
    }

    pub fn snapshot(&self) -> (u32, [u32; 5]) {
        let lvl = self.meter.level_permille.load(Ordering::Relaxed);
        let mut bands = [0u32; 5];
        for i in 0..5 {
            bands[i] = self.meter.bands[i].load(Ordering::Relaxed);
        }
        (lvl, bands)
    }

    pub fn stop(mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for MicTestMonitor {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

pub struct CaptureSession {
    stop_flag: Arc<AtomicBool>,
    auto_end_on_silence: Arc<AtomicBool>,
    meter: Arc<LiveMeter>,
    live_pcm: Arc<Mutex<(u32, Vec<f32>)>>,
    result: Arc<Mutex<Result<Vec<f32>, String>>>,
    handle: Option<JoinHandle<()>>,
    on_auto_stop: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl CaptureSession {
    #[cfg(test)]
    pub(super) fn stop_probe() -> (Self, std::sync::mpsc::Receiver<()>) {
        let mut session = Self::silent_fixture();
        let stop = session.stop_flag.clone();
        let (send, receive) = std::sync::mpsc::channel();
        session.handle = Some(thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(5));
            }
            let _ = send.send(());
        }));
        (session, receive)
    }

    #[cfg(test)]
    pub(super) fn silent_fixture() -> Self {
        Self {
            stop_flag: Arc::default(),
            auto_end_on_silence: Arc::default(),
            meter: Arc::default(),
            live_pcm: Arc::default(),
            result: Arc::new(Mutex::new(Ok(Vec::new()))),
            handle: None,
            on_auto_stop: None,
        }
    }

    /// 启动后台 WASAPI 采集；到达 60 秒上限时触发 `on_auto_stop` 回调。
    #[allow(dead_code)]
    pub fn start(on_auto_stop: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::start_with_device(None, auto_stop_wrap(on_auto_stop))
    }

    /// 指定麦克风设备 ID（为 `None` 或设备已断开时自动回退系统默认麦克风）启动采集。
    pub fn start_with_device(
        device_id: Option<String>,
        on_auto_stop: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let auto_end_on_silence = Arc::new(AtomicBool::new(false));
        let meter = Arc::new(LiveMeter::default());
        let live_pcm = Arc::new(Mutex::new((TARGET_SAMPLE_RATE, Vec::new())));
        let result = Arc::new(Mutex::new(Ok(Vec::new())));

        let stop_c = Arc::clone(&stop_flag);
        let silence_end_c = Arc::clone(&auto_end_on_silence);
        let meter_c = Arc::clone(&meter);
        let live_c = Arc::clone(&live_pcm);
        let res_c = Arc::clone(&result);
        let auto_cb = Arc::clone(&on_auto_stop);

        let handle = thread::Builder::new()
            .name("tj-voice-capture".into())
            .spawn(move || {
                let outcome = unsafe {
                    run_wasapi_capture(
                        &stop_c,
                        &silence_end_c,
                        &meter_c,
                        &live_c,
                        device_id.as_deref(),
                        false,
                    )
                };
                let hit_limit = meter_c.auto_stopped.load(Ordering::Relaxed) || outcome.is_err();
                if let Ok(mut guard) = res_c.lock() {
                    *guard = outcome;
                }
                if hit_limit {
                    auto_cb();
                }
            })
            .ok();

        Self {
            stop_flag,
            auto_end_on_silence,
            meter,
            live_pcm,
            result,
            handle,
            on_auto_stop: Some(on_auto_stop),
        }
    }

    /// 免提口述模式：开口说话后若连续静音 2.2 秒，自动触发完成上屏。
    pub fn set_hands_free(&self, enabled: bool) {
        self.auto_end_on_silence.store(enabled, Ordering::Release);
    }

    pub fn meter(&self) -> Arc<LiveMeter> {
        Arc::clone(&self.meter)
    }

    /// 采集与预览共用一份原始录音。最终转写取走整个缓冲区。
    pub fn live_buffer(&self) -> Arc<Mutex<(u32, Vec<f32>)>> {
        Arc::clone(&self.live_pcm)
    }

    pub fn request_stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }

    /// 停止采集并取回 16 kHz 单声道 PCM（幅度 [-1, 1]）；`tail_ms > 0` 时延录尾音防吞尾字。
    pub fn finish_with_tail(mut self, tail_ms: u64) -> Result<Vec<f32>, String> {
        if tail_ms > 0
            && self.handle.is_some()
            && !self.stop_flag.load(Ordering::Relaxed)
            && !self.meter.auto_stopped.load(Ordering::Relaxed)
        {
            thread::sleep(Duration::from_millis(tail_ms.min(260)));
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.on_auto_stop.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        match self.result.lock() {
            Ok(mut guard) => std::mem::replace(&mut *guard, Ok(Vec::new())),
            Err(_) => Err("录音线程状态异常".into()),
        }
    }

    /// 立即停止采集并取回 16 kHz 单声道 PCM。
    #[allow(dead_code)]
    pub fn finish(self) -> Result<Vec<f32>, String> {
        self.finish_with_tail(0)
    }
}

#[allow(dead_code)]
fn auto_stop_wrap(cb: Arc<dyn Fn() + Send + Sync>) -> Arc<dyn Fn() + Send + Sync> {
    cb
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy)]
enum SampleKind {
    F32,
    I16,
    I32,
}

/// 从实时录音缓冲安全截取最近 `max_tail_secs` 秒并转为 16 kHz 单声道 PCM。
/// 返回 `(原始累计采样数, 16k PCM 切片)`，供增量流式预览判定音频增长并推理。
pub fn snapshot_live_pcm_16k(
    live_pcm: &Mutex<(u32, Vec<f32>)>,
    max_tail_secs: usize,
    previous_len: usize,
) -> Option<(usize, Vec<f32>)> {
    let (sr, total_len, tail) = {
        let guard = live_pcm.lock().ok()?;
        let sr = guard.0.max(8_000);
        let total = guard.1.len();
        let min_samples = (sr as usize) * 42 / 100; // 至少 420ms 才做首次预览
        if total < min_samples || total.saturating_sub(previous_len) < sr as usize / 4 {
            return None;
        }
        let max_samples = (sr as usize).saturating_mul(max_tail_secs.max(1));
        let start = total.saturating_sub(max_samples);
        (sr, total, guard.1[start..].to_vec())
    };
    let pcm_16k = if sr == TARGET_SAMPLE_RATE {
        tail
    } else {
        tj_asr::wav::resample_to_16k(&tail, sr)
    };
    Some((total_len, pcm_16k))
}

unsafe fn run_wasapi_capture(
    stop: &AtomicBool,
    auto_end_on_silence: &AtomicBool,
    meter: &LiveMeter,
    live_pcm: &Mutex<(u32, Vec<f32>)>,
    device_id: Option<&str>,
    meter_only: bool,
) -> Result<Vec<f32>, String> {
    let com_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
    let com_inited = com_hr.is_ok();
    let res = run_wasapi_inner(
        stop,
        auto_end_on_silence,
        meter,
        live_pcm,
        device_id,
        meter_only,
    );
    if com_inited {
        CoUninitialize();
    }
    res
}

unsafe fn open_capture_device(
    enumerator: &IMMDeviceEnumerator,
    device_id: Option<&str>,
) -> Result<IMMDevice, String> {
    if let Some(id) = device_id.map(str::trim).filter(|s| !s.is_empty() && *s != "default") {
        let wide = crate::to_wide(id);
        if let Ok(dev) = enumerator.GetDevice(PCWSTR(wide.as_ptr())) {
            return Ok(dev);
        }
    }
    enumerator
        .GetDefaultAudioEndpoint(eCapture, eConsole)
        .map_err(|_| "未检测到可用的麦克风设备".to_string())
}

unsafe fn run_wasapi_inner(
    stop: &AtomicBool,
    auto_end_on_silence: &AtomicBool,
    meter: &LiveMeter,
    live_pcm: &Mutex<(u32, Vec<f32>)>,
    device_id: Option<&str>,
    meter_only: bool,
) -> Result<Vec<f32>, String> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        .map_err(|e| format!("音频系统初始化失败：{e}"))?;
    let device = open_capture_device(&enumerator, device_id)?;
    let client: IAudioClient = device
        .Activate(CLSCTX_ALL, None)
        .map_err(|e| format!("无法打开麦克风：{e}"))?;

    // 先尝试请 Windows 自动转换到 16 kHz 单声道 f32
    let desired = WAVEFORMATEX {
        wFormatTag: FMT_IEEE_FLOAT,
        nChannels: 1,
        nSamplesPerSec: TARGET_SAMPLE_RATE,
        nAvgBytesPerSec: TARGET_SAMPLE_RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let auto_flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    let buf_duration_100ns = 1_000_000i64; // 100 ms 环形缓冲

    let (sample_rate, channels, kind) = if client
        .Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            auto_flags,
            buf_duration_100ns,
            0,
            &desired,
            None,
        )
        .is_ok()
    {
        (TARGET_SAMPLE_RATE, 1usize, SampleKind::F32)
    } else {
        // 回落到系统混音器默认格式，软件下混单声道并重采样
        let mix_ptr = client
            .GetMixFormat()
            .map_err(|e| format!("读取麦克风格式失败：{e}"))?;
        let mix = *mix_ptr;
        let kind = detect_sample_kind(mix_ptr);
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            buf_duration_100ns,
            0,
            mix_ptr,
            None,
        );
        CoTaskMemFree(Some(mix_ptr as *const _));
        init_res.map_err(|e| format!("麦克风初始化失败（可能被其他应用独占或无权限）：{e}"))?;
        (mix.nSamplesPerSec, mix.nChannels.max(1) as usize, kind)
    };

    let capture: IAudioCaptureClient = client
        .GetService()
        .map_err(|e| format!("创建录音通道失败：{e}"))?;
    client
        .Start()
        .map_err(|e| format!("启动录音失败：{e}"))?;

    *live_pcm.lock().map_err(|_| "录音缓冲区不可用")? =
        (sample_rate, Vec::with_capacity(sample_rate as usize * 8));
    let started = Instant::now();
    let max_dur = Duration::from_secs(MAX_RECORD_SECS);
    let mut smooth_rms = 0.0f32;
    let mut smooth_bands = [0.0f32; 5];
    // 自适应环境底噪 + 滞回人声门限：
    // 前 120ms 快速校准当前麦克风真实底噪，彻底消除风扇/空调/麦底噪导致的「没说话波形也在动」。
    let mut noise_floor: Option<f32> = None;
    let mut voice_open = false;
    let mut below_close_since: Option<Instant> = None;
    let mut last_packet_at = Instant::now();
    // 免提口述模式：累计开口 >= 360ms 后，若连续静音 >= 2.2s 自动结束上屏
    let mut spoken_ms: f32 = 0.0;
    let mut last_voice_at: Option<Instant> = None;

    while !stop.load(Ordering::Relaxed) {
        let elapsed = started.elapsed();
        meter
            .elapsed_ms
            .store(elapsed.as_millis().min(u32::MAX as u128) as u32, Ordering::Relaxed);
        if !meter_only && elapsed >= max_dur {
            meter.auto_stopped.store(true, Ordering::SeqCst);
            break;
        }

        let mut got_packet = false;
        loop {
            let packet_frames = match capture.GetNextPacketSize() {
                Ok(n) => n,
                Err(_) => break,
            };
            if packet_frames == 0 {
                break;
            }
            got_packet = true;
            last_packet_at = Instant::now();
            let mut data_ptr = std::ptr::null_mut();
            let mut num_frames = 0u32;
            let mut flags = 0u32;
            let mut recording = live_pcm.lock().map_err(|_| "录音缓冲区不可用")?;
            let mono_raw = &mut recording.1;
            if capture
                .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                .is_err()
            {
                break;
            }
            let nf = num_frames as usize;
            let before_len = mono_raw.len();
            if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                mono_raw.resize(before_len + nf, 0.0);
            } else {
                append_mono(mono_raw, data_ptr, nf, channels, kind);
            }
            let _ = capture.ReleaseBuffer(num_frames);

            // 测麦模式走真实 dBFS 对数音量表（灵敏线性不误吞轻声）；录音模式走自适应底噪滞回门限
            let slice = &mono_raw[before_len..];
            if !slice.is_empty() && meter_only {
                let target_lvl = mic_test_db_level(slice);
                let r_alpha = if target_lvl > smooth_rms { 0.62 } else { 0.26 };
                smooth_rms = smooth_rms * (1.0 - r_alpha) + target_lvl * r_alpha;
                if smooth_rms < 0.01 {
                    smooth_rms = 0.0;
                }
                let permille = (smooth_rms * 1000.0).round().clamp(0.0, 1000.0) as u32;
                meter.level_permille.store(permille, Ordering::Relaxed);
                for i in 0..5 {
                    meter.bands[i].store(permille, Ordering::Relaxed);
                }
            } else if !slice.is_empty() {
                let sq: f32 = slice.iter().map(|v| v * v).sum();
                let rms = (sq / slice.len() as f32).sqrt();

                let floor = match noise_floor {
                    None => {
                        let init = rms.clamp(0.0025, 0.045);
                        noise_floor = Some(init);
                        init
                    }
                    Some(prev) => {
                        let next = if elapsed < Duration::from_millis(140) {
                            // 开麦头 140ms 快速收敛到当前环境真实底噪
                            if rms < prev {
                                prev * 0.65 + rms * 0.35
                            } else if rms < 0.045 {
                                prev * 0.80 + rms * 0.20
                            } else {
                                prev
                            }
                        } else if !voice_open {
                            // 静音态持续跟踪环境微变，防止底噪略涨引起误触发
                            if rms < prev {
                                prev * 0.90 + rms * 0.10
                            } else if rms < prev * 2.1 {
                                prev * 0.965 + rms * 0.035
                            } else {
                                prev
                            }
                        } else if rms < prev {
                            prev * 0.92 + rms * 0.08
                        } else {
                            prev
                        }
                        .clamp(0.0025, 0.045);
                        noise_floor = Some(next);
                        next
                    }
                };

                // 下调轻声起跳门限，确保小声/耳语说话时浮岛波形同样跟手律动
                let open_gate = (floor * 2.10).max(0.009);
                let close_gate = (floor * 1.45).max(0.006);

                // 取最近 ~24ms 窗口计算 5 个人声特征频点（Goertzel 算法，纯算术零开销）
                let win_len = ((sample_rate as usize) * 24 / 1000).clamp(64, 1536);
                let win_start = mono_raw.len().saturating_sub(win_len);
                let win = &mono_raw[win_start..];
                let raw_bands = compute_five_voice_bands(win, sample_rate as f32, open_gate * 0.65);
                let voice_band_peak = raw_bands.iter().copied().fold(0.0f32, f32::max);

                if !voice_open {
                    if rms > open_gate && voice_band_peak > 0.06 {
                        voice_open = true;
                        below_close_since = None;
                    }
                } else if rms < close_gate || voice_band_peak < 0.025 {
                    let since = *below_close_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(90) {
                        voice_open = false;
                        below_close_since = None;
                    }
                } else {
                    below_close_since = None;
                }

                let packet_ms = (slice.len() as f32 * 1000.0) / sample_rate.max(8_000) as f32;
                if voice_open || rms > open_gate {
                    spoken_ms += packet_ms;
                    last_voice_at = Some(Instant::now());
                }

                let norm_rms = if !voice_open {
                    0.0
                } else {
                    let above = (rms - close_gate).max(0.0);
                    // 适配轻声到正常人声（0.009~0.055），让小声说话也能看到清晰饱满的波形跃动
                    ((above / 0.048).clamp(0.0, 1.0)).powf(0.54)
                };
                let r_alpha = if norm_rms > smooth_rms { 0.58 } else { 0.24 };
                smooth_rms = smooth_rms * (1.0 - r_alpha) + norm_rms * r_alpha;
                if smooth_rms < 0.015 {
                    smooth_rms = 0.0;
                }
                meter
                    .level_permille
                    .store((smooth_rms * 1000.0) as u32, Ordering::Relaxed);

                for i in 0..5 {
                    let target = if !voice_open || smooth_rms < 0.015 {
                        0.0
                    } else {
                        let b_boost = raw_bands[i].clamp(0.0, 1.0).powf(0.68);
                        (b_boost * 0.62 + norm_rms * 0.38).clamp(0.0, 1.0)
                    };
                    let a = if target > smooth_bands[i] { 0.56 } else { 0.24 };
                    smooth_bands[i] = smooth_bands[i] * (1.0 - a) + target * a;
                    if smooth_bands[i] < 0.015 {
                        smooth_bands[i] = 0.0;
                    }
                    meter.bands[i].store((smooth_bands[i] * 1000.0) as u32, Ordering::Relaxed);
                }
            }
            if meter_only && mono_raw.len() > (sample_rate as usize) / 2 {
                let keep = ((sample_rate as usize) * 40 / 1000).min(mono_raw.len());
                let drain_end = mono_raw.len() - keep;
                mono_raw.drain(..drain_end);
            }
        }

        // 免提口述模式：有效开口累计 >= 360ms 后，连续停顿 >= 2.2s 自动结束并上屏
        if !meter_only
            && auto_end_on_silence.load(Ordering::Relaxed)
            && spoken_ms >= 360.0
            && last_voice_at
                .map(|t| t.elapsed() >= Duration::from_millis(2200))
                .unwrap_or(false)
        {
            meter.auto_stopped.store(true, Ordering::SeqCst);
            break;
        }

        if !got_packet {
            // 若短时无音频包，平滑衰减归零避免波形卡在半空
            if last_packet_at.elapsed() > Duration::from_millis(60) {
                smooth_rms *= 0.70;
                if smooth_rms < 0.015 {
                    smooth_rms = 0.0;
                }
                meter
                    .level_permille
                    .store((smooth_rms * 1000.0) as u32, Ordering::Relaxed);
                for i in 0..5 {
                    smooth_bands[i] *= 0.70;
                    if smooth_bands[i] < 0.015 {
                        smooth_bands[i] = 0.0;
                    }
                    meter.bands[i].store((smooth_bands[i] * 1000.0) as u32, Ordering::Relaxed);
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    let _ = client.Stop();
    finish_recording(live_pcm)
}

fn finish_recording(live_pcm: &Mutex<(u32, Vec<f32>)>) -> Result<Vec<f32>, String> {
    let (sample_rate, mono_raw) = {
        let mut guard = live_pcm.lock().map_err(|_| "录音缓冲区不可用")?;
        (guard.0, std::mem::take(&mut guard.1))
    };
    if sample_rate == TARGET_SAMPLE_RATE {
        Ok(mono_raw)
    } else {
        Ok(tj_asr::wav::resample_to_16k(&mono_raw, sample_rate))
    }
}

unsafe fn detect_sample_kind(fmt: *const WAVEFORMATEX) -> SampleKind {
    let f = *fmt;
    if f.wFormatTag == FMT_IEEE_FLOAT {
        return SampleKind::F32;
    }
    if f.wFormatTag == FMT_PCM {
        return if f.wBitsPerSample >= 24 {
            SampleKind::I32
        } else {
            SampleKind::I16
        };
    }
    if f.wFormatTag == FMT_EXTENSIBLE && f.cbSize >= 22 {
        let ext = &*(fmt as *const WAVEFORMATEXTENSIBLE);
        let sub = std::ptr::addr_of!(ext.SubFormat).read_unaligned();
        if sub == SUBTYPE_IEEE_FLOAT {
            return SampleKind::F32;
        }
        if sub == SUBTYPE_PCM {
            return if f.wBitsPerSample >= 24 {
                SampleKind::I32
            } else {
                SampleKind::I16
            };
        }
    }
    SampleKind::F32
}

unsafe fn append_mono(
    out: &mut Vec<f32>,
    ptr: *const u8,
    frames: usize,
    channels: usize,
    kind: SampleKind,
) {
    out.reserve(frames);
    let inv_ch = 1.0 / channels as f32;
    match kind {
        SampleKind::F32 => {
            let slice = std::slice::from_raw_parts(ptr as *const f32, frames * channels);
            for fr in slice.chunks_exact(channels) {
                let s: f32 = fr.iter().copied().sum();
                out.push((s * inv_ch).clamp(-1.0, 1.0));
            }
        }
        SampleKind::I16 => {
            let slice = std::slice::from_raw_parts(ptr as *const i16, frames * channels);
            for fr in slice.chunks_exact(channels) {
                let s: f32 = fr.iter().map(|&v| v as f32 / 32768.0).sum();
                out.push((s * inv_ch).clamp(-1.0, 1.0));
            }
        }
        SampleKind::I32 => {
            let slice = std::slice::from_raw_parts(ptr as *const i32, frames * channels);
            for fr in slice.chunks_exact(channels) {
                let s: f32 = fr.iter().map(|&v| v as f32 / 2_147_483_648.0).sum();
                out.push((s * inv_ch).clamp(-1.0, 1.0));
            }
        }
    }
}

/// 用轻量 Goertzel 滤波器计算 5 个人声核心频段的归一化幅度（0..1），完全随真实声音变化。
fn compute_five_voice_bands(samples: &[f32], sample_rate: f32, gate: f32) -> [f32; 5] {
    const FREQS: [f32; 5] = [220.0, 460.0, 850.0, 1600.0, 2900.0];
    const GAINS: [f32; 5] = [1.0, 1.18, 1.40, 1.85, 2.50];
    let n = samples.len();
    if n < 16 || sample_rate <= 0.0 {
        return [0.0; 5];
    }
    let inv_n = 2.0 / n as f32;
    let mut out = [0.0f32; 5];
    for (idx, (&freq, &gain)) in FREQS.iter().zip(&GAINS).enumerate() {
        let omega = 2.0 * std::f32::consts::PI * freq / sample_rate;
        let coeff = 2.0 * omega.cos();
        let mut s_prev = 0.0f32;
        let mut s_prev2 = 0.0f32;
        for &x in samples {
            let s = x + coeff * s_prev - s_prev2;
            s_prev2 = s_prev;
            s_prev = s;
        }
        let power = (s_prev2 * s_prev2 + s_prev * s_prev - coeff * s_prev * s_prev2).max(0.0);
        let mag = power.sqrt() * inv_n * gain;
        let above = (mag - gate * 0.85).max(0.0);
        out[idx] = if above <= 0.0 {
            0.0
        } else {
            ((above / 0.075).min(1.0)).powf(0.55)
        };
    }
    out
}

/// 设置页测麦音量表：基于真实 RMS + 峰值的 dBFS 对数映射（-56 dBFS .. -4 dBFS -> 0.0 .. 1.0）。
/// 轻声说话、正常说话与大声说话都有清晰平滑的层次，不再被录音人声门限误切为 0。
fn mic_test_db_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sq = 0.0f32;
    let mut peak = 0.0f32;
    for &v in samples {
        let a = v.abs();
        sq += v * v;
        if a > peak {
            peak = a;
        }
    }
    let rms = (sq / samples.len() as f32).sqrt();
    let energy = rms * 0.72 + peak * 0.28;
    if energy <= 1e-6 {
        return 0.0;
    }
    let db = 20.0 * energy.log10();
    const MIN_DB: f32 = -56.0;
    const MAX_DB: f32 = -4.0;
    ((db - MIN_DB) / (MAX_DB - MIN_DB)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_test_db_level_is_accurate_across_volume_range() {
        let silent = vec![0.0002f32; 320];
        let soft = vec![0.008f32; 320];
        let normal = vec![0.055f32; 320];
        let loud = vec![0.42f32; 320];

        let l0 = mic_test_db_level(&silent);
        let l1 = mic_test_db_level(&soft);
        let l2 = mic_test_db_level(&normal);
        let l3 = mic_test_db_level(&loud);

        assert_eq!(l0, 0.0, "near-silent noise floor should stay at 0");
        assert!(l1 > 0.20 && l1 < 0.40, "soft speech should register clearly: {l1}");
        assert!(l2 > 0.50 && l2 < 0.75, "normal speech should sit comfortably mid-high: {l2}");
        assert!(l3 > 0.85 && l3 <= 1.0, "loud speech should reach near top: {l3}");
        assert!(l0 < l1 && l1 < l2 && l2 < l3);
    }

    #[test]
    fn voice_bands_stay_zero_on_silence_and_peak_at_matching_tone() {
        let silent = vec![0.0005f32; 384];
        let b_sil = compute_five_voice_bands(&silent, 16_000.0, 0.005);
        assert!(b_sil.iter().all(|&v| v == 0.0));

        // 850 Hz 纯音应精准驱动第 2 号（中央）柱子最高
        let tone: Vec<f32> = (0..384)
            .map(|i| 0.08 * (2.0 * std::f32::consts::PI * 850.0 * i as f32 / 16_000.0).sin())
            .collect();
        let b_tone = compute_five_voice_bands(&tone, 16_000.0, 0.005);
        assert!(b_tone[2] > 0.7, "center band should peak: {b_tone:?}");
        assert!(b_tone[2] > b_tone[0] && b_tone[2] > b_tone[4]);
    }

    #[test]
    fn snapshot_live_pcm_waits_for_min_len_and_truncates_tail() {
        let buf = Mutex::new((16_000u32, vec![0.1f32; 2_000]));
        assert!(snapshot_live_pcm_16k(&buf, 10, 0).is_none());

        {
            let mut g = buf.lock().unwrap();
            g.1.resize(16_000 * 5, 0.25);
        }
        let (total, tail) = snapshot_live_pcm_16k(&buf, 2, 0).expect("should return snapshot");
        assert_eq!(total, 16_000 * 5);
        assert_eq!(tail.len(), 16_000 * 2);
        assert!(snapshot_live_pcm_16k(&buf, 2, total - 1).is_none());
        let whole = finish_recording(&buf).unwrap();
        assert_eq!(whole.len(), total);
        assert_eq!(whole[0], 0.1);
        assert_eq!(whole.last(), Some(&0.25));
        assert_eq!(buf.lock().unwrap().1.capacity(), 0);
        assert!(snapshot_live_pcm_16k(&buf, 2, 0).is_none());
    }
}
