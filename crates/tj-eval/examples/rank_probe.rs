//! Offline paired ranking test. Run from the workspace root with a four-column
//! TSV (group, context, input, target). An optional second model scores the
//! same candidate list as the service's deferred worker. No personal data.
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    env, fs,
    io::{BufWriter, Write},
    sync::Arc,
    time::Instant,
};
use tj_core::{AppDomain, Candidate, EngineConfig};
use tj_dict::TjDict;
use tj_filter::nnlm_fusion::{apply_linear_fusion, NnlmFusionPolicy};
use tj_lm::{GramLm, NeuralBudgetPolicy, NeuralReranker, NnlmModel};
use tj_session::InputSession;
use tj_userdb::UserDb;

fn top(candidates: &[Candidate]) -> Vec<&str> {
    candidates.iter().take(8).map(|c| c.text.as_str()).collect()
}

fn rank(candidates: &[Candidate], target: &str) -> Option<usize> {
    candidates
        .iter()
        .position(|c| target.split(',').any(|t| c.text == t))
        .map(|i| i + 1)
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    ensure!(
        (5..=7).contains(&args.len()),
        "rank_probe INPUT.tsv OUTPUT.jsonl FAST_DIR|- full|uncalibrated|no-context|initials [SLOW_DIR [LIMIT]]"
    );
    let mut config = EngineConfig::default();
    match args[4].as_str() {
        "uncalibrated" => config.disable_rank_calibration = true,
        "full" | "no-context" | "initials" => {}
        _ => anyhow::bail!("unknown mode"),
    }
    let dict = Arc::new(TjDict::open("data/tongjia.tjdict", false)?);
    let lm = Arc::new(GramLm::open("data/wanxiang-lts-zh-hans.gram")?);
    let fast = if args[3] == "-" {
        config.enable_neural_rerank = false;
        None
    } else {
        let m = NeuralReranker::open_dir(&args[3], NeuralReranker::recommended_threads())?;
        eprintln!("{} disc={}", m.dim_label(), m.has_discriminator());
        Some(Arc::new(
            m.with_budget_policy(NeuralBudgetPolicy::unbounded()),
        ))
    };
    let slow = args
        .get(5)
        .map(|path| NnlmModel::open_dir(path, 2))
        .transpose()?;
    let limit = args
        .get(6)
        .map(|s| s.parse::<usize>())
        .transpose()?
        .unwrap_or(usize::MAX);
    ensure!(
        limit >= 2,
        "slow shortlist requires at least two candidates"
    );
    let session =
        InputSession::new(dict.clone(), lm, UserDb::in_memory(), config).with_neural(fast.clone());
    for q in [
        "nihao",
        "buyaole",
        "jintiantianqizhenbucuo",
        "shejiui",
        "bugaime",
    ] {
        let _ = session.query_once(q, "");
    }
    if let Some(model) = &slow {
        model
            .score_candidates("今天", &["下午", "下雨"])
            .context("slow model warmup")?;
    }
    let rows = fs::read_to_string(&args[1])?;
    let mut out = BufWriter::new(fs::File::create(&args[2])?);
    for (index, line) in rows.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<_> = line.split('\t').collect();
        let [group, ctx, raw, gold] = cols.as_slice() else {
            anyhow::bail!("expected four columns at row {}", index + 1)
        };
        let context = if args[4] == "no-context" {
            String::new()
        } else {
            ctx.replace("\\n", "\n")
        };
        let start = Instant::now();
        let candidates = session.query_once(raw, &context);
        let us = start.elapsed().as_micros();
        let mut row = json!({
            "id":index, "group":group, "rank":rank(&candidates,gold), "head":top(&candidates),
            "count":candidates.len(), "us":us,
            "nn":candidates.iter().any(|c| c.evidence.neural_raw != 0.0),
            "disc":candidates.iter().any(|c| c.evidence.disc_score != 0.0),
        });
        if args[4] == "initials" {
            let model = fast
                .as_ref()
                .context("initials probe requires neural model")?;
            let start = Instant::now();
            let model = model.initials_model().unwrap_or(model);
            let hits = tj_filter::CandidateComposer::initials_pool(raw, &dict, model);
            let words: Vec<_> = hits.iter().map(|h| h.word).collect();
            if !words.is_empty() {
                let scores = model
                    .score_candidates(&context, &words)
                    .context("initials scoring")?;
                let mut ids: Vec<_> = (0..words.len()).collect();
                ids.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
                row["jp"] = json!({
                    "us":start.elapsed().as_micros(), "n":words.len(),
                    "dict_rank": words.iter().position(|w| w == gold).map(|i| i+1),
                    "rank":ids.iter().position(|&i| words[i] == *gold).map(|i| i+1),
                    "scores":ids.iter().take(2).map(|&i|scores[i]).collect::<Vec<_>>(),
                    "head":ids.iter().take(8).map(|&i| words[i]).collect::<Vec<_>>()
                });
            }
        }
        if let Some(model) = slow.as_ref().filter(|_| candidates.len() > 1) {
            let list: Vec<_> = candidates
                .iter()
                .take(limit)
                .map(|c| c.text.as_str())
                .collect();
            let start = Instant::now();
            let scores = model
                .score_candidates(&context, &list)
                .with_context(|| format!("slow inference at row {}", index + 1))?;
            let us = start.elapsed().as_micros();
            let values: Vec<_> = scores
                .iter()
                .map(|s| s.is_valid().then_some(s.norm_score))
                .collect();
            let policy = NnlmFusionPolicy::default();
            let mut fused = candidates[..list.len()].to_vec();
            apply_linear_fusion(&mut fused, &values, AppDomain::General, policy);
            fused.extend_from_slice(&candidates[list.len()..]);
            ensure!(
                fused[0].text == candidates[0].text,
                "late update changed top result"
            );
            // Same length normalization and protection, but no neural signal.
            let mut placebo = candidates[..list.len()].to_vec();
            let neutral = vec![Some(0.0); list.len()];
            apply_linear_fusion(&mut placebo, &neutral, AppDomain::General, policy);
            placebo.extend_from_slice(&candidates[list.len()..]);
            row["slow"] = json!({"rank":rank(&fused,gold),"head":top(&fused),"us":us,
                "scored":list.len(), "valid":values.iter().flatten().count(), "control_rank":rank(&placebo,gold),
                "control_head":top(&placebo)});
        }
        serde_json::to_writer(&mut out, &row)?;
        writeln!(out)?;
        if (index + 1) % 50 == 0 {
            out.flush()?;
        }
    }
    out.flush()?;
    if let Some(m) = fast {
        eprintln!("{:?}", m.telemetry());
    }
    Ok(())
}
