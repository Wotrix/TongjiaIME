---
name: tj-ranking-diagnose
description: Diagnose and improve Tongjia IME decoding, typo recovery, jianpin, half-pinyin, or neural reranking without hardcoded patches. Use when investigating misranked candidates, recall misses, false corrections, or tuning ranking pipelines.
---

# 桐家排序归因与架构优化协议

## 第一步：先定责，不盲改

1. 用 `tj-eval --trace` 或 `rank_probe` 的 `compact` / `quality-pool` / `no-mixed` / `-`（无神经）模式，把问题精确定位到 4 个阶段之一：
   - **L2 召回缺失**（`tj-decoder`）：候选在 `quality-pool` 里根本没生成，或被 `append_english_candidates` 误判英文清场；
   - **L4 锚定/限分压死**（`tj-ranker/src/exact.rs` & `order.rs`）：生成了但被 `ExactAnchor::ceiling` 打成 `weak` 或被 `exact_head` 踢出首屏；
   - **L5 神经精排未入围或权重失衡**（`tj-filter/src/neural.rs` / `composer.rs`）：进池但 `nn == 0.0`（未入竞争槽）或策略权重未匹配结构类型；
   - **L6 过滤/紧凑截断误伤**（`tj-filter/src/quality.rs` / `display_quality.rs` / `compact.rs` / `mixed_initials.rs`）。
2. 查看单条全链路归因：
   ```powershell
   $env:TJ_DATA_DIR = (Resolve-Path data).Path
   $env:ORT_DYLIB_PATH = (Resolve-Path data/neural/onnxruntime.dll).Path
   .\target\release\tj-eval.exe --trace <pinyin> "<可选上文>"
   ```

## 第二步：结构化设计（禁止补丁）

- 优先在 **唯一事实源**（`PathEvidence` 显式字段、`ExactAnchor` 准入协议、`NeuralRerankPolicy` 策略表）解决问题，不在多处复制相似判断。
- 长句精确覆盖下的 1-Edit 恢复统一走 `long_exact_rival` 软竞争通道，由 `8×448` 做全句语义终审（原句需存在显著语义瑕疵或强静态恢复获神经赞成票）。
- 任何改动必须同时检视**正常句反例**（如 `dakaidoubaowenyixia`、`nanshenbiaozhunbushiweidagaoma`、`xiwangmingtiandetianqinengqinglangyixie`、`doubaoshurufa`）确保 0 误纠。

## 第三步：对照实验与闭环验收

- 改动前后必须用同一 TSV 跑 `target/release/examples/rank_probe.exe`，精确输出 `Top1 / Miss / +gains / -losses`。
- 完成标准：目标场景显著净增且核心压力集与门禁零退步；随后交由 `tj-verify-gates` 完成全套发版验收。
