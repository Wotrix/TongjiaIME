//! Single writer. A monotonically increasing sequence survives window compaction.
//! Only the event schema (numbers and flags) crosses the persistence boundary.
use crate::{Event, Model, Report, Runtime};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
pub const WINDOW: usize = 30_000;
const EVENTS: &str = "selection_events.jsonl";
const ACTIVE: &str = "user_reranker.txt";
const BACKUP: &str = "user_reranker.bak.txt";
const NEW: &str = "user_reranker.new.txt";
const META: &str = "reranker_meta.json";
const STAGE: &str = "reranker.tmp";
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Default, Serialize, Deserialize, Debug, Clone)]
#[serde(default)]
pub struct State {
    pub total: u64,
    pub attempt: u64,
    pub success_total: u64,
    pub success_time: u64,
    pub shadow: Option<u64>,
    pub last_report: Option<Report>,
}
#[derive(Serialize, Deserialize)]
struct Line<'a> {
    seq: u64,
    event: std::borrow::Cow<'a, Event>,
}

pub struct Store {
    root: PathBuf,
}
impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
    pub fn reset(&self) -> Result<()> {
        let mut error = None;
        for name in [EVENTS, ACTIVE, BACKUP, NEW, META, STAGE] {
            if let Err(e) = fs::remove_file(self.path(name)) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    error = Some(e)
                }
            }
        }
        if let Some(e) = error {
            return Err(e.into());
        }
        Ok(())
    }
    fn commit(
        &self,
        name: &str,
        write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
    ) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        let stage = self.path(STAGE);
        let mut file = BufWriter::new(File::create(&stage)?);
        write(&mut file)?;
        file.flush()?;
        file.get_ref().sync_all()?;
        drop(file);
        fs::rename(stage, self.path(name))?;
        Ok(())
    }
    pub fn save_state(&self, s: &State) -> Result<()> {
        self.commit(META, |out| Ok(serde_json::to_writer(out, s)?))
    }
    pub fn append(&self, s: &mut State, event: &Event) -> Result<()> {
        ensure!(event.valid(), "invalid snapshot");
        fs::create_dir_all(&self.root)?;
        let seq = s.total.checked_add(1).context("counter overflow")?;
        let mut line = serde_json::to_vec(&Line {
            seq,
            event: std::borrow::Cow::Borrowed(event),
        })?;
        line.push(b'\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(EVENTS))?
            .write_all(&line)?;
        s.total = seq;
        if seq % 2000 == 0 && seq > WINDOW as u64 {
            self.read(true, 0, &|| false)?;
        }
        Ok(())
    }
    pub(crate) fn read(
        &self,
        compact: bool,
        after: u64,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(u64, Vec<Event>)> {
        let path = self.path(EVENTS);
        if !path.try_exists()? {
            return Ok((0, vec![]));
        }
        let mut buf = VecDeque::new();
        let mut total = 0u64;
        let mut dirty = false;
        let mut reader = BufReader::new(File::open(&path)?);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if total.is_multiple_of(128) {
                ensure!(!cancel(), "interrupted")
            }
            dirty |= line.last() != Some(&b'\n');
            let Ok(item) = serde_json::from_slice::<Line>(&line) else {
                dirty = true;
                continue;
            };
            if item.seq <= total || !item.event.valid() {
                dirty = true;
                continue;
            }
            total = item.seq;
            if total <= after {
                continue;
            }
            if buf.len() == WINDOW {
                buf.pop_front();
                dirty = true
            }
            buf.push_back((item.seq, item.event.into_owned()));
        }
        drop(reader);
        if dirty && compact && after == 0 {
            self.commit(EVENTS, |w| {
                for (seq, event) in &buf {
                    serde_json::to_writer(
                        &mut *w,
                        &Line {
                            seq: *seq,
                            event: std::borrow::Cow::Borrowed(event),
                        },
                    )?;
                    w.write_all(b"\n")?;
                }
                Ok(())
            })?;
        }
        let mut events: Vec<_> = buf.into_iter().map(|(_, e)| e).collect();
        events.sort_by_key(|e| e.ts);
        Ok((total, events))
    }
    pub fn state(&self) -> Result<State> {
        let mut s: State = fs::read(self.path(META))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let (total, _) = self.read(true, 0, &|| false)?;
        s.total = total;
        s.attempt = s.attempt.min(total);
        s.success_total = s.success_total.min(total);
        s.shadow = s.shadow.filter(|&n| n <= total && self.path(NEW).is_file());
        Ok(s)
    }
    pub fn window(&self) -> Result<Vec<Event>> {
        Ok(self.read(false, 0, &|| false)?.1)
    }
    pub fn stage(&self, m: &Model) -> Result<()> {
        let payload = format!("{}\n# tj-v{} samples={}", m.text, crate::SCHEMA, m.samples);
        let text = format!(
            "{payload} sha256={:x}\n",
            Sha256::digest(payload.as_bytes())
        );
        self.commit(NEW, |w| Ok(w.write_all(text.as_bytes())?))
    }
    pub fn discard(&self) -> Result<()> {
        if self.path(NEW).try_exists()? {
            fs::remove_file(self.path(NEW))?;
        }
        Ok(())
    }
    fn load(&self, rt: &Arc<Runtime>, name: &str) -> Result<Model> {
        let path = self.path(name);
        ensure!(
            fs::metadata(&path)?.len() < 5 * 1024 * 1024,
            "oversized booster"
        );
        let text = fs::read_to_string(path)?;
        let (raw, samples) = Self::model_data(&text)?;
        Model::load(rt, raw.to_owned(), samples)
    }

    fn model_data(text: &str) -> Result<(&str, u64)> {
        ensure!(text.len() < 5 * 1024 * 1024, "oversized booster");
        let (payload, digest) = text
            .trim_end()
            .rsplit_once(" sha256=")
            .context("missing checksum")?;
        ensure!(
            format!("{:x}", Sha256::digest(payload.as_bytes())) == digest,
            "corrupt model"
        );
        let marker = format!("\n# tj-v{} samples=", crate::SCHEMA);
        let (raw, n) = payload
            .rsplit_once(&marker)
            .context("feature schema mismatch")?;
        let samples = n.parse()?;
        ensure!(
            (crate::MIN_EVENTS..=WINDOW as u64).contains(&samples),
            "invalid sample count"
        );
        Ok((raw, samples))
    }

    /// Only the last approved booster is portable. Training logs and shadow models stay local.
    pub fn backup_model(&self) -> Result<String> {
        let mut found = false;
        for name in [ACTIVE, BACKUP] {
            let path = self.path(name);
            if !path.try_exists()? { continue; }
            found = true;
            if fs::metadata(&path)?.len() < 5 * 1024 * 1024 {
                let data = fs::read_to_string(path)?;
                if Self::model_data(&data).is_ok() { return Ok(data); }
            }
        }
        ensure!(!found, "本地模型损坏");
        Ok(String::new())
    }

    pub fn validate_model(text: &str) -> Result<()> {
        if !text.is_empty() {
            let (raw, _) = Self::model_data(text)?;
            ensure!(raw.starts_with("tree\n") && raw.contains("\nobjective=lambdarank\n")
                && raw.contains("\nend of trees") && !raw.contains('\0'), "invalid model");
        }
        Ok(())
    }

    pub fn restore_model(&self, rt: Option<&Arc<Runtime>>, text: &str, replace: bool) -> Result<bool> {
        Self::validate_model(text)?;
        if !replace && (text.is_empty() || !self.backup_model()?.is_empty()) { return Ok(false); }
        if text.is_empty() {
            for name in [BACKUP, ACTIVE] {
                let path = self.path(name);
                if path.try_exists()? { fs::remove_file(path)?; }
            }
        } else {
            let (raw, n) = Self::model_data(text)?;
            Model::load(rt.context("个性化重排运行库不可用")?, raw.to_owned(), n)?;
            self.commit(ACTIVE, |w| Ok(w.write_all(text.as_bytes())?))?;
            if self.path(BACKUP).try_exists()? { fs::remove_file(self.path(BACKUP))?; }
        }
        self.discard()?;
        Ok(true)
    }

    pub fn current(&self, rt: &Arc<Runtime>) -> Option<Model> {
        self.load(rt, ACTIVE)
            .or_else(|_| self.load(rt, BACKUP))
            .ok()
    }
    pub fn pending(&self, rt: &Arc<Runtime>) -> Result<Model> {
        self.load(rt, NEW)
    }
    pub fn promote(&self, rt: &Arc<Runtime>) -> Result<Model> {
        let next = self.pending(rt)?;
        let a = self.path(ACTIVE);
        if self.load(rt, ACTIVE).is_ok() {
            replace(&a, &self.path(NEW), &self.path(BACKUP))?;
        } else {
            // First installation or damaged primary: keep any good backup intact.
            fs::rename(self.path(NEW), a)?;
        }
        Ok(next)
    }
}

#[cfg(windows)]
fn replace(dest: &Path, new: &Path, bak: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (dest, new, bak) = (wide(dest), wide(new), wide(bak));
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::ReplaceFileW(
            dest.as_ptr(),
            new.as_ptr(),
            bak.as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[cfg(not(windows))]
fn replace(dest: &Path, new: &Path, bak: &Path) -> Result<()> {
    let tmp = bak.with_extension("tmp");
    fs::copy(dest, &tmp)?;
    fs::rename(tmp, bak)?;
    fs::rename(new, dest)?;
    Ok(())
}
