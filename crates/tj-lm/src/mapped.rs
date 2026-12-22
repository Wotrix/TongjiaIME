//! Read-only ORT graphs. The inference session must drop before its mapped bytes.
use memmap2::Mmap;
use ort::session::{
    builder::SessionBuilder, InMemorySession, Session, SessionInputs, SessionOutputs,
};
use std::path::Path;

self_cell::self_cell! {
    struct MappedGraph {
        owner: Mmap,
        #[covariant]
        dependent: InMemorySession,
    }
}

enum Backing {
    Mapped(MappedGraph),
    File(Session),
}

pub struct ModelSession(Backing);

impl ModelSession {
    /// Use a prebuilt ORT graph if available. Keep the original model as a fallback
    /// for older packages, incompatible runtimes or systems without file mapping.
    pub fn open(
        mut builder: SessionBuilder,
        source: &Path,
        graph: Option<&Path>,
    ) -> ort::Result<Self> {
        if let Some(path) = graph {
            let mut options = std::fs::OpenOptions::new();
            options.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.share_mode(1 | 4); // FILE_SHARE_READ | FILE_SHARE_DELETE
            }
            if let Ok(file) = options.open(path) {
                // SAFETY: packaged model files are immutable. Updates replace the
                // file by rename, never by writing into the active mapping.
                if let Ok(map) = unsafe { Mmap::map(&file) } {
                    if map.get(4..8) == Some(b"ORTM") {
                        // 语音大模型避免另存一份预打包的权重。逐键重排保留预打包，
                        // 否则每个按键都要重新处理矩阵。
                        let mut mapped_builder = if path != source {
                            builder
                                .clone()
                                .with_config_entry("session.disable_prepacking", "1")
                                .unwrap_or_else(|_| builder.clone())
                        } else {
                            builder.clone()
                        };
                        if let Ok(cell) = MappedGraph::try_new(map, |bytes| {
                            mapped_builder.commit_from_memory_directly(bytes)
                        }) {
                            return Ok(Self(Backing::Mapped(cell)));
                        }
                    }
                }
            }
        }
        builder
            .commit_from_file(source)
            .map(|s| Self(Backing::File(s)))
    }

    pub fn is_mapped(&self) -> bool {
        matches!(self.0, Backing::Mapped(_))
    }

    pub fn run<'s, 'i, 'v: 'i, const N: usize>(
        &'s mut self,
        inputs: impl Into<SessionInputs<'i, 'v, N>>,
    ) -> ort::Result<SessionOutputs<'s>> {
        match &mut self.0 {
            Backing::Mapped(graph) => graph.with_dependent_mut(|_, session| session.run(inputs)),
            Backing::File(session) => session.run(inputs),
        }
    }
}

impl std::ops::Deref for ModelSession {
    type Target = Session;
    fn deref(&self) -> &Session {
        match &self.0 {
            Backing::Mapped(graph) => graph.borrow_dependent(),
            Backing::File(session) => session,
        }
    }
}
