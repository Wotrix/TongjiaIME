---
name: tj-verify-gates
description: Run Tongjia IME core unit tests and all 10 release quality, latency, and stress gates to verify zero regression. Use after modifying decoder, ranker, filter, session, lm, or service code before declaring work complete or deploying.
---

# 桐家全量门禁与单测验收协议

## 执行步骤

1. 在仓库根目录运行一键验收脚本（串行执行以防 CPU 争抢干扰 P95 延迟）：
   ```powershell
   .\scripts\verify_gates.ps1
   ```
   如需仅跑快速门禁（跳过耗时单测或 10,040 压测），传入 `-Quick`；如需包含 `TYPO_R2_1566` 与 `JP_134` 对照基准，传入 `-IncludeBench`。
2. 逐项核对输出结果，全部项必须为 `PASS` / `exit=0`：
   - 6 大核心 crate 单元测试：`tj-lm`、`tj-decoder`、`tj-ranker`、`tj-filter`、`tj-session`、`tj-win-svc`；
   - `tj-eval` 6 大门禁：`--gate-cleanliness`、`--gate-mixed`、`--gate-typing`、`--gate-personal`、`--gate-interactive`、`--compare-baseline data/eval_baseline.json`；
   - `scripts/check_quality.py`（`--check --contexts` 与 `--plain --check`）；
   - `scripts/ranking_stress.py --check`（10,040 条全组 0 退步）；
   - `data/eval/context_ranking.tsv`（144/144）。

## 完成标准

- 所有准确度与质量门禁 100% 通过、0 违规、0 退步；
- 如遇本机后台高负载（如大型游戏/视频渲染）导致单一套件 P95 轻度抖动，需在汇报中如实标注实测毫秒数与负载情况，不隐瞒、不伪造。
