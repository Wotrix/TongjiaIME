//! Prepare immutable ORT sidecars offline. Never convert models on the microphone path.
use ort::session::{builder::GraphOptimizationLevel, Session};
use std::path::PathBuf;
use tj_asr::{mapped_graph_path, x_asr};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("expected data directory")?,
    )
    .canonicalize()?;
    let env = tj_lm::ensure_ort_env(&data.join("neural"))?;
    for (dir, file) in [
        ("x-asr", x_asr::ENCODER_FILE),
        ("x-asr", x_asr::DECODER_FILE),
        ("x-asr", x_asr::JOINER_FILE),
    ] {
        let source = data.join("asr").join(dir).join(file);
        if !source.is_file() {
            continue;
        }
        let graph = mapped_graph_path(&source)?;
        if graph.exists() {
            continue;
        }
        let tmp = graph.with_extension(format!("{}.tmp.ort", std::process::id()));
        let mut builder = Session::builder(env)?
            .with_intra_threads(2)?
            .with_optimization_level(GraphOptimizationLevel::Disable)?
            .with_optimized_model_path(&tmp)?;
        drop(builder.commit_from_file(&source)?);
        let probe = tj_lm::ModelSession::open(
            Session::builder(env)?.with_optimization_level(GraphOptimizationLevel::Disable)?,
            &source,
            Some(&tmp),
        )?;
        if !probe.is_mapped() {
            return Err("failed to verify mapped graph".into());
        }
        drop(probe);
        std::fs::rename(&tmp, &graph)?;
        println!("{}", graph.display());
    }
    Ok(())
}
