//! Local migration, reports and bounded history. The keyboard path never enters this module.
use super::*;
use crate::{
    backup_file::write_atomic,
    typing_stats::{self, TypingStatsDisk},
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Read, path::Path, sync::Mutex};

const FORMAT: &str = "tongjia_migration_v3";
const LIMIT: usize = 128 * 1024 * 1024;
const DAILY: usize = 7;
const SAFETY: usize = 3;
static BUSY: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
enum Section {
    Prefs,
    AppModes,
    TypingStats,
    Userdb,
    Phrases,
    ClipboardPins,
    Model,
}
use Section::*;
const ALL: &[Section] = &[
    Prefs,
    AppModes,
    TypingStats,
    Userdb,
    Phrases,
    ClipboardPins,
    Model,
];

#[derive(Default, Deserialize)]
#[serde(default)]
struct Request {
    path: String,
    history: String,
    sections: Option<Vec<Section>>,
    digest: String,
    replace: bool,
    enabled: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Bundle {
    format: String,
    version: u32,
    #[serde(default)]
    created_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    prefs: Option<PrefsDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_modes: Option<BTreeMap<String, bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default, deserialize_with = "read_stats")]
    typing_stats: Option<TypingStatsDisk>,
    #[serde(skip_serializing_if = "Option::is_none")]
    userdb: Option<tj_userdb::UserBackup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippets: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    custom_phrases: Option<Vec<CustomPhraseDto>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clipboard_pins: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
}

// Disk loading deliberately accepts incomplete legacy records. A migration
// always writes the full schema. A truncated record must never reset counters.
fn read_stats<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<TypingStatsDisk>, D::Error> {
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    for key in [
        "version",
        "total_chars",
        "total_commits",
        "top1_commits",
        "clip_chars",
        "voice_chars",
        "symbol_chars",
        "peak_cpm",
        "daily",
    ] {
        if value.get(key).is_none() {
            return Err(D::Error::custom("统计数据不完整"));
        }
    }
    if let Some(days) = value["daily"].as_object() {
        for day in days.values() {
            for key in [
                "chars",
                "commits",
                "top1",
                "keyboard_chars",
                "voice_chars",
                "clip_chars",
                "symbol_chars",
                "peak_cpm",
                "active_minutes",
                "hourly_keyboard",
                "hourly_voice",
                "apps",
            ] {
                if day.get(key).is_none() {
                    return Err(D::Error::custom("每日统计不完整"));
                }
            }
        }
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(D::Error::custom)
}

impl Bundle {
    fn snapshot(core: &ServiceCore, selection: &[Section]) -> Result<Self> {
        ensure!(!selection.is_empty(), "请先选择要备份的数据");
        let mut b = Self {
            format: FORMAT.into(),
            version: 3,
            created_ms: now_epoch_ms(),
            ..Self::default()
        };
        if selection.contains(&Prefs) {
            let mut p = PrefsDto::from(&core.snapshot_prefs());
            // Provider URLs may contain credentials. Never restore a remote destination from a bundle.
            p.voice_cloud_base_url.clear();
            p.voice_ai_base_url.clear();
            b.prefs = Some(p);
        }
        if selection.contains(&AppModes) {
            b.app_modes = Some(
                core.app_modes
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.clone(), *v))
                    .collect(),
            );
        }
        if selection.contains(&TypingStats) {
            b.typing_stats = Some(core.typing_stats.backup());
        }
        if selection.contains(&Userdb) {
            b.userdb = Some(core.userdb.read().unwrap().backup_snapshot());
        }
        if selection.contains(&Phrases) {
            b.snippets = Some(core.snapshot_snippets());
            b.custom_phrases = Some(read_custom_phrases_file(core));
        }
        if selection.contains(&ClipboardPins) {
            b.clipboard_pins = Some(core.snapshot_clipboard_pins());
        }
        if selection.contains(&Model) {
            b.model = Some(core.learning.backup_model()?);
        }
        b.validate()?;
        Ok(b)
    }

    fn sections(&self) -> Vec<Section> {
        ALL.iter()
            .copied()
            .filter(|k| match k {
                Prefs => self.prefs.is_some(),
                AppModes => self.app_modes.is_some(),
                TypingStats => self.typing_stats.is_some(),
                Userdb => self.userdb.is_some(),
                Phrases => self.snippets.is_some() || self.custom_phrases.is_some(),
                ClipboardPins => self.clipboard_pins.is_some(),
                Model => self.model.is_some(),
            })
            .collect()
    }
    fn validate(&self) -> Result<()> {
        ensure!(!self.sections().is_empty(), "备份中没有可恢复的数据");
        if let Some(modes) = &self.app_modes {
            ensure!(
                modes.keys().all(|k| k.len() <= 512
                    && !k.trim().is_empty()
                    && !k.starts_with('#')
                    && !k.contains(['=', '/', '\\', ':'])
                    && !k.chars().any(char::is_control)),
                "应用记忆格式错误"
            );
        }
        if let Some(s) = &self.typing_stats {
            s.validate()?;
        }
        if let Some(db) = &self.userdb {
            db.validate()?;
        }
        if let Some(m) = &self.model {
            tj_reranker::Store::validate_model(m).context("个性化模型版本或校验值不匹配")?;
        }
        if let Some(items) = &self.custom_phrases {
            ensure!(
                items.iter().all(|it| !it.code.is_empty()
                    && it.code.bytes().all(|b| b.is_ascii_alphabetic())
                    && !it.word.trim().is_empty()),
                "自定义短语格式错误"
            );
        }
        Ok(())
    }
    fn parse(bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Header {
            format: Option<String>,
            version: u32,
        }
        let h: Header = serde_json::from_slice(bytes).context("无法读取备份版本")?;
        let bundle = match (h.format.as_deref(), h.version) {
            (Some(FORMAT), 3) | (Some("tongjia_migration_v2"), 2) => {
                serde_json::from_slice::<Self>(bytes).context("备份内容不完整")?
            }
            (None, 1) => Self {
                version: 1,
                userdb: Some(serde_json::from_slice(bytes).context("旧版词库无效")?),
                ..Self::default()
            },
            _ => bail!("无法识别该备份版本"),
        };
        bundle.validate()?;
        Ok(bundle)
    }
    fn save(&self, path: &Path) -> Result<()> {
        let data = serde_json::to_vec(self)?;
        ensure!(data.len() <= LIMIT, "备份超过 128 MiB，请分项导出");
        write_atomic(path, &data).context("写入备份失败，请检查空间和目录权限")
    }

    fn apply(self, core: &ServiceCore, selected: &[Section], replace: bool) -> Result<()> {
        if let Some(text) = self.model.filter(|_| selected.contains(&Model)) {
            core.learning
                .restore_model(text, replace)
                .context("个性化模型恢复失败")?;
        }
        if let Some(stats) = self
            .typing_stats
            .filter(|_| selected.contains(&TypingStats))
        {
            core.typing_stats.restore(stats, replace)?;
        }
        if let Some(apps) = self.app_modes.filter(|_| selected.contains(&AppModes)) {
            let mut current = core.app_modes.lock().unwrap();
            let mut next = if replace {
                Default::default()
            } else {
                current.clone()
            };
            for (exe, chinese) in apps {
                let exe = exe.trim().to_ascii_lowercase();
                if crate::should_remember_app_exe(&exe) {
                    next.entry(exe).or_insert(chinese);
                }
            }
            crate::save_app_modes(&core.app_modes_path, &next)?;
            *current = next;
        }
        if selected.contains(&Phrases) {
            if let Some(items) = self.snippets {
                let mut merged = if replace {
                    Vec::new()
                } else {
                    core.snapshot_snippets()
                };
                for item in items {
                    let clean = item
                        .replace("\r\n", "\\n")
                        .replace(['\r', '\n'], "\\n")
                        .trim()
                        .to_string();
                    if !clean.is_empty() && !merged.contains(&clean) {
                        merged.push(clean);
                    }
                }
                write_snippets_list(core, merged).map_err(anyhow::Error::msg)?;
            }
            if let Some(items) = self.custom_phrases {
                let mut merged = if replace {
                    Vec::new()
                } else {
                    read_custom_phrases_file(core)
                };
                for item in items {
                    if !merged
                        .iter()
                        .any(|x| x.word == item.word && x.code.eq_ignore_ascii_case(&item.code))
                    {
                        merged.push(item);
                    }
                }
                write_custom_phrases_list(core, merged).map_err(anyhow::Error::msg)?;
            }
        }
        if let Some(pins) = self
            .clipboard_pins
            .filter(|_| selected.contains(&ClipboardPins))
        {
            let mut current = core.clipboard_pins.lock().unwrap();
            let mut next = if replace { Vec::new() } else { current.clone() };
            for item in pins {
                if !item.is_empty() && !next.contains(&item) {
                    next.push(item);
                }
            }
            write_atomic(&core.clipboard_pins_path, &serde_json::to_vec(&next)?)?;
            *current = next;
            drop(current);
            let items = core.clipboard_items_flat();
            core.display.lock().unwrap().clipboard_items = items;
        }
        if let Some(db) = self.userdb.filter(|_| selected.contains(&Userdb)) {
            core.userdb.write().unwrap().restore_snapshot(db, replace)?;
        }
        if let Some(prefs) = self.prefs.filter(|_| selected.contains(&Prefs)) {
            let mut p = prefs.into_user_prefs();
            let local = core.snapshot_prefs();
            p.voice_cloud_base_url = local.voice_cloud_base_url;
            p.voice_ai_base_url = local.voice_ai_base_url;
            p.voice_engine = local.voice_engine;
            p.voice_local_model = local.voice_local_model;
            p.voice_ai_polish = local.voice_ai_polish;
            core.apply_prefs_checked(p)?;
            broadcast_panel_prefs_sync();
        }
        Ok(())
    }
}

fn folder(core: &ServiceCore) -> Result<PathBuf> {
    Ok(core
        .prefs_path
        .parent()
        .filter(|p| p.is_absolute())
        .context("找不到本机数据目录")?
        .join("backups"))
}
fn marker(core: &ServiceCore) -> Result<PathBuf> {
    Ok(folder(core)?.join("daily.enabled"))
}
pub(super) fn enabled(core: &ServiceCore) -> bool {
    marker(core).is_ok_and(|p| p.is_file())
}

fn owned_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    if let Some(date) = stem.strip_prefix("daily-") {
        date.len() == 10
            && date.bytes().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    c == b'-'
                } else {
                    c.is_ascii_digit()
                }
            })
    } else {
        stem.strip_prefix("before-")
            .is_some_and(|ts| ts.len() == 13 && ts.bytes().all(|b| b.is_ascii_digit()))
    }
}
fn history(root: &Path) -> Result<Vec<(String, u64, u64)>> {
    let mut files = Vec::new();
    if !root.try_exists()? {
        return Ok(files);
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !owned_file(&name) || !entry.file_type()?.is_file() {
            continue;
        }
        let meta = entry.metadata()?;
        let time = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as u64;
        files.push((name, time, meta.len()));
    }
    files.sort_by_key(|v| std::cmp::Reverse(v.1));
    Ok(files)
}
fn retain(root: &Path, prefix: &str, limit: usize) -> Result<()> {
    for (name, _, _) in history(root)?
        .into_iter()
        .filter(|x| x.0.starts_with(prefix))
        .skip(limit)
    {
        fs::remove_file(root.join(name))?;
    }
    Ok(())
}
fn daily(core: &ServiceCore) -> Result<()> {
    let dir = folder(core)?;
    let file = dir.join(format!("daily-{}.json", typing_stats::today()));
    if !file.try_exists()? {
        Bundle::snapshot(core, ALL)?.save(&file)?;
    }
    retain(&dir, "daily-", DAILY)
}
pub(crate) fn tick(core: &ServiceCore) {
    if !enabled(core) {
        return;
    }
    if let Ok(_guard) = BUSY.try_lock() {
        if enabled(core) {
            let _ = daily(core);
        }
    }
}

fn source(core: &ServiceCore, req: &Request) -> Result<PathBuf> {
    if !req.history.is_empty() {
        ensure!(owned_file(&req.history), "无效的历史版本");
        let path = folder(core)?.join(&req.history);
        ensure!(fs::symlink_metadata(&path)?.is_file(), "历史备份不可用");
        return Ok(path);
    }
    let path = PathBuf::from(&req.path);
    ensure!(path.is_absolute(), "请选择本地备份文件");
    Ok(path)
}

fn export_path(core: &ServiceCore, req: &Request, extension: &str) -> Result<PathBuf> {
    let path = PathBuf::from(&req.path);
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(extension)),
        "请选择 .{extension} 文件"
    );
    let dir = path.parent().context("保存目录不可用")?.canonicalize()?;
    if let Some(config) = core.prefs_path.parent().and_then(|p| p.canonicalize().ok()) {
        ensure!(!dir.starts_with(config), "请选择输入法数据目录之外的位置");
    }
    Ok(path)
}

fn dispatch(core: &ServiceCore, action: &str, req: Request) -> Result<Value> {
    let _guard = BUSY
        .try_lock()
        .map_err(|_| anyhow::anyhow!("另一项备份操作正在进行"))?;
    match action {
        "backup_history" => Ok(json!({"files":history(&folder(core)?)?,"enabled":enabled(core)})),
        "set_auto_backup" => {
            let file = marker(core)?;
            if req.enabled {
                daily(core)?;
                write_atomic(&file, b"daily\n")?;
            } else if file.try_exists()? {
                fs::remove_file(file)?;
            }
            Ok(json!({"enabled":enabled(core)}))
        }
        "export_stats_csv" | "export_stats_json" => {
            let csv = action == "export_stats_csv";
            let path = export_path(core, &req, if csv { "csv" } else { "json" })?;
            write_atomic(&path, &core.typing_stats.backup().report(csv)?)?;
            Ok(json!(true))
        }
        "export_backup" => {
            let path = export_path(core, &req, "json")?;
            let bundle = Bundle::snapshot(core, req.sections.as_deref().unwrap_or(ALL))?;
            bundle.save(&path)?;
            Ok(
                json!({"exported":bundle.userdb.as_ref().map_or(0,|b|b.word_count()), "full_bundle":true}),
            )
        }
        "inspect_backup" | "import_backup" => {
            let path = source(core, &req)?;
            let mut raw = Vec::new();
            let f = fs::File::open(path).context("无法打开备份文件")?;
            ensure!(f.metadata()?.is_file(), "不是常规文件");
            f.take(LIMIT as u64 + 1).read_to_end(&mut raw)?;
            ensure!(raw.len() <= LIMIT, "备份文件超过 128 MiB");
            let digest = format!("{:x}", Sha256::digest(&raw));
            let b = Bundle::parse(&raw)?;
            let sections = b.sections();
            let n = b.userdb.as_ref().map_or(0, |db| db.word_count());
            if action == "inspect_backup" {
                return Ok(
                    json!({"digest":digest,"sections":sections,"created_ms":b.created_ms,"words":n,"empty_model":b.model.as_deref() == Some("")}),
                );
            }
            ensure!(
                req.digest == digest
                    || (req.digest.is_empty()
                        && !req.replace
                        && req.history.is_empty()
                        && req.sections.is_none()),
                "文件已变化，请重新选择"
            );
            let selected = req.sections.as_deref().unwrap_or(&sections);
            ensure!(
                !selected.is_empty() && selected.iter().all(|s| sections.contains(s)),
                "请选择备份内的数据"
            );
            let dir = folder(core)?;
            let before = Bundle::snapshot(core, selected)?;
            let name = format!("before-{}.json", now_epoch_ms());
            before
                .save(&dir.join(&name))
                .context("无法创建恢复前的安全副本")?;
            let _ = retain(&dir, "before-", SAFETY);
            let full = b.version != 1;
            if let Err(e) = b.apply(core, selected, req.replace) {
                if before.apply(core, selected, true).is_err() {
                    bail!("恢复中断，请从历史版本中恢复操作前的副本")
                }
                bail!("恢复失败，已回退：{e}");
            }
            Ok(json!({"imported":if selected.contains(&Userdb){n}else{0},"full_bundle":full}))
        }
        _ => bail!("未知备份操作"),
    }
}
pub(super) fn handle(core: &ServiceCore, action: &str, payload: &str) -> String {
    match serde_json::from_str(payload)
        .context("无效参数")
        .and_then(|r| dispatch(core, action, r))
    {
        Ok(v) => ok_json(&v),
        Err(e) => err_json(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::RwLock;

    #[test]
    fn backup_roundtrip_history_and_reports() {
        let Some(mut service) = crate::session_tests::test_core() else {
            return;
        };
        let root = std::env::temp_dir().join(format!(
            "tj-backup-{}-{}",
            std::process::id(),
            now_epoch_ms()
        ));
        let config = root.join("测试 配置");
        fs::create_dir_all(&config).unwrap();
        let core = Arc::get_mut(&mut service).unwrap();
        core.prefs_path = config.join("prefs.ini");
        core.app_modes_path = config.join("app_modes.ini");
        core.snippets_path = config.join("snippets.txt");
        core.clipboard_pins_path = config.join("clipboard_pins.json");
        core.typing_stats = crate::typing_stats::TypingStatsStore::load(Some(&config));
        core.userdb = Arc::new(RwLock::new(
            tj_userdb::UserDb::open(config.join("userdb.json")).unwrap(),
        ));
        core.prefs.write().unwrap().voice_cloud_base_url =
            "https://private.invalid/api?token=example-secret".into();
        core.app_modes
            .lock()
            .unwrap()
            .insert("code.exe".into(), false);
        core.typing_stats
            .record_keyboard_commit("桐家", Some(0), Some("editor.exe"));
        core.typing_stats.record_voice_commit("打字", None);
        core.snippets.lock().unwrap().push("短语样例".into());
        core.clipboard_pins.lock().unwrap().push("剪贴样例".into());
        let copy = root.join("完整 备份.json");
        let save = |file: &Path, sections: Option<Vec<Section>>| {
            dispatch(
                core,
                "export_backup",
                Request {
                    path: file.display().to_string(),
                    sections,
                    ..Request::default()
                },
            )
        };
        let load = |file: &Path| Request {
            path: file.display().to_string(),
            ..Request::default()
        };
        let stats = || {
            serde_json::to_value(core.typing_stats.backup()).unwrap()["total_chars"]
                .as_u64()
                .unwrap()
        };
        assert!(!enabled(core));
        tick(core);
        assert!(!folder(core).unwrap().exists());
        save(&copy, None).unwrap();
        let payload = fs::read_to_string(&copy).unwrap();
        assert!(!payload.contains("example-secret"));
        assert!(payload.contains("短语样例") && payload.contains("剪贴样例"));
        assert!(save(&config.join("userdb.json"), None).is_err());
        let single = root.join("stats.json");
        save(&single, Some(vec![TypingStats])).unwrap();
        let single_raw = fs::read_to_string(&single).unwrap();
        assert!(!single_raw.contains("code.exe") && !single_raw.contains("剪贴样例"));
        assert_eq!(
            Bundle::parse(single_raw.as_bytes()).unwrap().sections(),
            vec![TypingStats]
        );
        let mut incomplete: Value = serde_json::from_str(&single_raw).unwrap();
        incomplete["typing_stats"]
            .as_object_mut()
            .unwrap()
            .remove("daily");
        assert!(Bundle::parse(&serde_json::to_vec(&incomplete).unwrap()).is_err());
        let preview = dispatch(core, "inspect_backup", load(&copy)).unwrap();
        let digest = preview["digest"].as_str().unwrap().to_string();
        assert_eq!(preview["sections"].as_array().unwrap().len(), ALL.len());
        assert!(dispatch(
            core,
            "import_backup",
            Request {
                digest: "changed".into(),
                ..load(&copy)
            }
        )
        .is_err());
        assert!(dispatch(
            core,
            "import_backup",
            Request {
                history: "../data.json".into(),
                ..Request::default()
            }
        )
        .is_err());
        assert_eq!(stats(), 4);
        assert!(!folder(core).unwrap().exists());
        for (action, suffix) in [("export_stats_csv", "csv"), ("export_stats_json", "json")] {
            let file = root.join(format!("report.{suffix}"));
            dispatch(core, action, load(&file)).unwrap();
            let text = fs::read_to_string(file).unwrap();
            assert!(text.contains(&typing_stats::today()) && !text.contains("editor.exe"));
            assert!(Bundle::parse(text.as_bytes()).is_err());
        }
        core.app_modes
            .lock()
            .unwrap()
            .insert("code.exe".into(), true);
        core.typing_stats.record_keyboard_commit("新增", None, None);
        for _ in 0..2 {
            dispatch(
                core,
                "import_backup",
                Request {
                    sections: Some(vec![TypingStats, AppModes]),
                    digest: digest.clone(),
                    ..load(&copy)
                },
            )
            .unwrap();
        }
        assert!(core.app_modes.lock().unwrap()["code.exe"]);
        assert_eq!(stats(), 6);
        dispatch(
            core,
            "import_backup",
            Request {
                replace: true,
                digest,
                ..load(&copy)
            },
        )
        .unwrap();
        assert!(!crate::load_app_modes(&core.app_modes_path)["code.exe"]);
        assert_eq!(stats(), 4);
        assert_eq!(
            crate::typing_stats::TypingStatsStore::load(Some(&config))
                .snapshot(&[])
                .total_chars,
            4
        );
        let dir = folder(core).unwrap();
        let old = history(&dir).unwrap()[0].0.clone();
        let req = Request {
            history: old,
            ..Request::default()
        };
        let check = dispatch(
            core,
            "inspect_backup",
            Request {
                history: req.history.clone(),
                ..Request::default()
            },
        )
        .unwrap();
        dispatch(
            core,
            "import_backup",
            Request {
                digest: check["digest"].as_str().unwrap().into(),
                sections: Some(vec![TypingStats]),
                replace: true,
                ..req
            },
        )
        .unwrap();
        assert_eq!(stats(), 6);
        assert!(history(&dir).unwrap().len() <= SAFETY);
        dispatch(
            core,
            "set_auto_backup",
            Request {
                enabled: true,
                ..Request::default()
            },
        )
        .unwrap();
        assert!(enabled(core));
        tick(core);
        assert_eq!(
            history(&dir)
                .unwrap()
                .iter()
                .filter(|f| f.0.starts_with("daily-"))
                .count(),
            1
        );
        for i in 1..=10 {
            fs::write(dir.join(format!("daily-2023-01-{i:02}.json")), b"test").unwrap();
        }
        let unrelated = dir.join("manual.json");
        fs::write(&unrelated, b"user file").unwrap();
        retain(&dir, "daily-", DAILY).unwrap();
        assert_eq!(
            history(&dir)
                .unwrap()
                .iter()
                .filter(|f| f.0.starts_with("daily-"))
                .count(),
            DAILY
        );
        assert!(unrelated.is_file());
        dispatch(core, "set_auto_backup", Request::default()).unwrap();
        assert!(!enabled(core));
        let mut legacy =
            serde_json::to_value(core.userdb.read().unwrap().backup_snapshot()).unwrap();
        legacy.as_object_mut().unwrap().remove("profile");
        legacy.as_object_mut().unwrap().remove("external");
        assert_eq!(
            Bundle::parse(&serde_json::to_vec(&legacy).unwrap())
                .unwrap()
                .sections(),
            vec![Userdb]
        );
        let v2 = json!({"version":2,"format":"tongjia_migration_v2","userdb":legacy,"snippets":["保留"]});
        assert_eq!(
            Bundle::parse(&serde_json::to_vec(&v2).unwrap())
                .unwrap()
                .sections(),
            vec![Userdb, Phrases]
        );
        assert!(Bundle::parse(br#"{"format":"tongjia_migration_v4","version":4}"#).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
