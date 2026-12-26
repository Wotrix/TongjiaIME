//! The UI can only request the pinned offline recognizer. The model folder
//! becomes visible to the service only when every member has been verified.
use super::*;
use std::collections::BTreeMap;

const MODELS: &str = include_str!("../../../../updates/models.json");
const MODEL_PREFIX_STANDARD: &str = "data/asr/x-asr/";
const MODEL_PREFIX_LARGE: &str = "data/asr/qwen3-asr/";
const LICENSE_PREFIX: &str = "data/model-licenses/voice/";
const MAX_CONTENTS: u64 = 2048 * 1024 * 1024;

#[derive(Deserialize)]
struct Catalog {
    tag: String,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    file: String,
    sha256: String,
    size: u64,
    sample_sha256: String,
    #[serde(default)]
    display_name: Option<String>,
    files: BTreeMap<String, String>,
}

fn model_sources() -> Vec<Source> {
    let mut list: Vec<Source> = serde_json::from_str(MODEL_SOURCES).unwrap_or_default();
    // 过渡期兼容：若旧模型包仍托管在主仓库，作为次选兜底镜像自动探测。
    if let Ok(legacy) = serde_json::from_str::<Vec<Source>>(SOURCES) {
        for s in legacy {
            let dup = list
                .iter()
                .any(|x| x.provider == s.provider && x.repository == s.repository);
            if !dup {
                list.push(s);
            }
        }
    }
    list
}

fn package_for_tier(tier: &str) -> Option<(Package, Plan)> {
    let pkg_name = match tier {
        "large" => "voice-large",
        _ => "voice",
    };
    let catalog: Catalog = serde_json::from_str(MODELS).ok()?;
    let p = catalog.packages.into_iter().find(|p| p.name == pkg_name)?;
    let sources = model_sources();
    let mirrors = sources
        .iter()
        .filter_map(|s| s.named_asset(&catalog.tag, &p.file))
        .collect();
    let release = Release {
        version: catalog.tag,
        edition: p.name.clone(),
        file: p.file.clone(),
        sha256: p.sha256.clone(),
        size: p.size,
    };
    Some((p, Plan { release, mirrors }))
}

#[cfg(test)]
fn package() -> Option<(Package, Plan)> {
    package_for_tier("standard")
}

fn safe_rel_path(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\\') || rel.starts_with('/') {
        return None;
    }
    let mut out = PathBuf::new();
    for seg in rel.split('/') {
        if seg.is_empty()
            || seg.starts_with('.')
            || matches!(seg, "." | "..")
            || !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            return None;
        }
        out.push(seg);
    }
    Some(out)
}

fn extract(package: &Package, archive: &Path, dest: &Path) -> Option<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive).ok()?).ok()?;
    if zip.len() != package.files.len() {
        return None;
    }
    let mut remaining = MAX_CONTENTS;
    for (path, expected) in &package.files {
        let (dir, rel) = if let Some(file) = path.strip_prefix(MODEL_PREFIX_LARGE) {
            ("qwen3-asr", file)
        } else if let Some(file) = path.strip_prefix(MODEL_PREFIX_STANDARD) {
            ("x-asr", file)
        } else {
            ("licenses", path.strip_prefix(LICENSE_PREFIX)?)
        };
        let rel_path = safe_rel_path(rel)?;
        let mut input = zip.by_name(path).ok()?;
        remaining = remaining.checked_sub(input.size())?;
        let target_path = dest.join(dir).join(&rel_path);
        let parent = target_path.parent()?;
        fs::create_dir_all(parent).ok()?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&target_path)
            .ok()?;
        let mut hash = Sha256::new();
        let mut left = input.size();
        let mut chunk = [0u8; 65536];
        loop {
            use std::io::Read;
            let n = input.read(&mut chunk).ok()?;
            if n == 0 {
                break;
            }
            left = left.checked_sub(n as u64)?;
            hash.update(&chunk[..n]);
            file.write_all(&chunk[..n]).ok()?;
        }
        if left != 0 || format!("{:x}", hash.finalize()) != *expected {
            return None;
        }
    }
    Some(())
}

fn install_at_tier(dest: &Path, tier: &str, mut plan: Plan, pack: &Package) -> Option<()> {
    let model_subdir = if tier == "large" { "qwen3-asr" } else { "x-asr" };
    if dest.join(model_subdir).exists() {
        return None;
    }
    let root = dest.parent()?;
    fs::create_dir_all(root).ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let stage = root.join(format!(".voice-{tier}-{}-{now}", std::process::id()));
    fs::create_dir(&stage).ok()?;
    let result = (|| {
        let sample = pack.sample_sha256.clone();
        let n = SAMPLE.min(pack.size);
        fastest_first(&mut plan.mirrors, move |src| {
            let mut hasher = Sha256::new();
            stream(src.host, &src.path, Request::Probe(n), |chunk| {
                hasher.update(chunk);
                Some(())
            })
            .is_some()
                && format!("{:x}", hasher.finalize()) == sample
        });
        save(&plan, &stage, |src, write| {
            stream(src.host, &src.path, Request::File, write)
        })?;
        let archive = stage.join(&pack.file);
        extract(pack, &archive, &stage)?;
        fs::remove_file(&archive).ok()?;
        if !dest.exists() {
            fs::rename(&stage, dest).ok()
        } else {
            // 已有另一种规格时，仅原子移入新规格目录与补充许可证，实现双规格和平共存。
            let src_model = stage.join(model_subdir);
            let dst_model = dest.join(model_subdir);
            fs::rename(&src_model, &dst_model).ok()?;
            let src_lic = stage.join("licenses");
            if src_lic.is_dir() {
                let dst_lic = dest.join("licenses");
                let _ = fs::create_dir_all(&dst_lic);
                if let Ok(entries) = fs::read_dir(&src_lic) {
                    for entry in entries.flatten() {
                        let target = dst_lic.join(entry.file_name());
                        if !target.exists() {
                            let _ = fs::rename(entry.path(), target);
                        }
                    }
                }
            }
            let _ = fs::remove_dir_all(&stage);
            Some(())
        }
    })();
    if result.is_none() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

#[allow(dead_code)]
fn install_at(dest: &Path, plan: Plan, pack: &Package) -> Option<()> {
    install_at_tier(dest, "standard", plan, pack)
}

pub(crate) fn catalog() -> String {
    let std_pkg = package_for_tier("standard").map(|(p, _)| p);
    let large_pkg = package_for_tier("large").map(|(p, _)| p);
    let mb = |sz: u64| ((sz as f64 / (1024.0 * 1024.0)).round()) as u64;
    let items = vec![
        json!({
            "tier": "standard",
            "name": std_pkg
                .as_ref()
                .and_then(|p| p.display_name.as_deref())
                .unwrap_or("X-ASR-zh-en"),
            "available": std_pkg.is_some(),
            "size_mb": std_pkg.as_ref().map(|p| mb(p.size)).unwrap_or(131),
        }),
        json!({
            "tier": "large",
            "name": large_pkg
                .as_ref()
                .and_then(|p| p.display_name.as_deref())
                .unwrap_or("Qwen3-ASR-0.6B"),
            "available": large_pkg.is_some(),
            "size_mb": large_pkg.as_ref().map(|p| mb(p.size)).unwrap_or(803),
        }),
    ];
    json!({"ok": true, "data": {"models": items}}).to_string()
}

pub(crate) fn install_with_payload(payload: &str) -> String {
    let tier = serde_json::from_str::<Value>(payload)
        .ok()
        .and_then(|v| v.get("tier").and_then(|t| t.as_str()).map(|s| s.to_string()))
        .unwrap_or_else(|| "standard".to_string());
    let norm = if tier == "large" { "large" } else { "standard" };
    let run = || -> Option<()> {
        let _guard = DOWNLOAD.try_lock().ok()?;
        PROGRESS.store(0, Ordering::Relaxed);
        let (pack, plan) = package_for_tier(norm)?;
        install_at_tier(&tj_ipc::voice_package_dir()?, norm, plan, &pack)
    };
    json!({"ok": run().is_some(), "tier": norm}).to_string()
}

#[allow(dead_code)]
pub(crate) fn install() -> String {
    install_with_payload("")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_voice_package_is_exact_and_uses_both_repositories() {
        let (pack, plan) = package().unwrap();
        assert!(plan.mirrors.len() >= 2);
        assert!(plan.mirrors[0]
            .path
            .starts_with("/NTZ-333/TongjiaIME-Models/-/releases/download/models-v1/"));
        assert!(plan.mirrors[1]
            .path
            .starts_with("/3threes/TongjiaIME-Models/releases/download/models-v1/"));
        assert!(plan
            .mirrors
            .iter()
            .all(|a| a.path.ends_with("/download/models-v1/tongjia-voice-v1.zip")));
        for file in [
            "encoder.int8.onnx",
            "decoder.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ] {
            assert!(pack
                .files
                .contains_key(&format!("{MODEL_PREFIX_STANDARD}{file}")));
        }
        assert_eq!(pack.files.len(), 6);
    }
    #[test]
    fn voice_catalog_reports_standard_available_and_large_slot() {
        let val: Value = serde_json::from_str(&catalog()).unwrap();
        assert_eq!(val["ok"], true);
        let models = val["data"]["models"].as_array().unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0]["tier"], "standard");
        assert_eq!(models[0]["name"], "X-ASR-zh-en");
        assert_eq!(models[0]["available"], true);
        assert_eq!(models[1]["tier"], "large");
        assert_eq!(models[1]["name"], "Qwen3-ASR-0.6B");
        assert_eq!(models[1]["available"], true);
    }
    #[test]
    fn mismatched_archive_never_installs() {
        let temp = std::env::temp_dir().join(format!("tongjia-test-voice-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let archive = temp.join("fake.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let path = "data/asr/x-asr/tokens.txt";
        zip.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"modified").unwrap();
        drop(zip.finish().unwrap());
        let (mut pack, _) = package().unwrap();
        pack.files.retain(|name, _| name == path);
        assert!(extract(&pack, &archive, &temp.join("stage")).is_none());
        assert!(!temp.join("voice").exists());
        fs::remove_dir_all(temp).unwrap();
    }
    #[test]
    #[ignore = "downloads the public model into a disposable folder"]
    fn live_voice_download() {
        let (pack, plan) = package().unwrap();
        let dir = std::env::temp_dir().join(format!("tongjia-live-voice-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dest = dir.join("voice");
        install_at(&dest, plan, &pack).expect("verified download");
        assert!(dest.join("x-asr/encoder.int8.onnx").is_file());
        assert!(dest.join("licenses/xasr-LICENSE.txt").is_file());
        assert!(!dest.join(&pack.file).exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
