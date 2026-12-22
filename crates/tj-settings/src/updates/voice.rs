//! The UI can only request the pinned offline recognizer. The model folder
//! becomes visible to the service only when every member has been verified.
use super::*;
use std::collections::BTreeMap;

const MODELS: &str = include_str!("../../../../updates/models.json");
const MODEL_PREFIX: &str = "data/asr/x-asr/";
const LICENSE_PREFIX: &str = "data/model-licenses/voice/";
const MAX_CONTENTS: u64 = 512 * 1024 * 1024;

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
    files: BTreeMap<String, String>,
}

fn package() -> Option<(Package, Plan)> {
    let catalog: Catalog = serde_json::from_str(MODELS).ok()?;
    let p = catalog.packages.into_iter().find(|p| p.name == "voice")?;
    let sources: Vec<Source> = serde_json::from_str(SOURCES).ok()?;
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

fn extract(package: &Package, archive: &Path, dest: &Path) -> Option<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive).ok()?).ok()?;
    if zip.len() != package.files.len() {
        return None;
    }
    let mut remaining = MAX_CONTENTS;
    for (path, expected) in &package.files {
        let (dir, name) = if let Some(file) = path.strip_prefix(MODEL_PREFIX) {
            ("x-asr", file)
        } else {
            ("licenses", path.strip_prefix(LICENSE_PREFIX)?)
        };
        if name.is_empty()
            || name.starts_with('.')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        {
            return None;
        }
        let mut input = zip.by_name(path).ok()?;
        remaining = remaining.checked_sub(input.size())?;
        let folder = dest.join(dir);
        fs::create_dir_all(&folder).ok()?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(folder.join(name))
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

fn install_at(dest: &Path, mut plan: Plan, pack: &Package) -> Option<()> {
    if dest.exists() {
        return None;
    }
    let root = dest.parent()?;
    fs::create_dir_all(root).ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let stage = root.join(format!(".voice-{}-{now}", std::process::id()));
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
        fs::rename(&stage, dest).ok()
    })();
    if result.is_none() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

pub(crate) fn install() -> String {
    let run = || -> Option<()> {
        let _guard = DOWNLOAD.try_lock().ok()?;
        PROGRESS.store(0, Ordering::Relaxed);
        let (pack, plan) = package()?;
        install_at(&tj_ipc::voice_package_dir()?, plan, &pack)
    };
    json!({"ok":run().is_some()}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_voice_package_is_exact_and_uses_both_repositories() {
        let (pack, plan) = package().unwrap();
        assert_eq!(plan.mirrors.len(), 2);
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
            assert!(pack.files.contains_key(&format!("{MODEL_PREFIX}{file}")));
        }
        assert_eq!(pack.files.len(), 6);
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
