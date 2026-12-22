"""阶段 4 统一 Listwise Softmax-GBDT 重排器训练脚本。

从无校准的 tj-eval --batch-pool-uncalibrated 特征池训练深度 3 的二阶牛顿 Listwise 提升树：
- 仅使用完全确定性的底层正交信号（阶段 1 校准词频、阶段 3 真条件概率 LM、物理键盘编辑代价、
  纯净 8x448 神经原分 neural_raw、分词结构、语境标志），不含文本或用户隐私数据；
- 按 (input, gold) 严格跨分片去重，训练/验证/复测完全隔离；
- 导出零堆分配、固定深度 3 的 Rust 静态树数组到 crates/tj-filter/src/rank_weights.rs。
"""
import argparse
import json
import math
from pathlib import Path

import numpy as np
from sklearn.tree import DecisionTreeRegressor

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / 'target' / 'rank-data'
NUM_FEATURES = 32


def round4(v: float) -> float:
    return round(float(v) * 10000.0) / 10000.0


def is_pure_cjk(text: str) -> bool:
    return bool(text) and all('\u4e00' <= ch <= '\u9fff' for ch in text)


def eligible_cand(c: dict, input_len: int) -> bool:
    return (
        c.get('legacy_source') == 'Sentence'
        and c.get('start', -1) == 0
        and c.get('end', -1) == input_len
        and float(c.get('personal', 0.0)) == 0.0
        and float(c.get('neural_raw', 0.0)) < 0.0
        and is_pure_cjk(c.get('text', ''))
    )


def extract_group_features(cands: list[dict], input_len: int, has_ctx: bool) -> np.ndarray:
    m = len(cands)
    ns_arr = [round4(c['neural_raw']) for c in cands]
    n_arr = [float(len(c['text'])) for c in cands]
    lm_pc = [round4(c['lm']) / n for c, n in zip(cands, n_arr)]
    lex_pc = [round4(c['lex']) / n for c, n in zip(cands, n_arr)]
    base_arr = [
        round4(c['lm']) + round4(c['lex']) + round4(c['str_s']) + round4(c['ed'])
        for c in cands
    ]
    tot_arr = [round4(c['tot']) for c in cands]

    max_ns = max(ns_arr)
    mean_ns = sum(ns_arr) / m
    max_lm_pc = max(lm_pc)
    max_lex_pc = max(lex_pc)
    max_base = max(base_arr)
    max_tot = max(tot_arr)
    min_lp_arr = [
        round4(c['neural_min_lp']) if float(c.get('neural_min_lp', 0.0)) < 0.0 else ns_arr[i]
        for i, c in enumerate(cands)
    ]
    min_nf_arr = [
        round4(c['neural_min_lp_nf']) if float(c.get('neural_min_lp_nf', 0.0)) < 0.0 else ns_arr[i]
        for i, c in enumerate(cands)
    ]
    last_lp_arr = [
        round4(c['neural_last_lp']) if float(c.get('neural_last_lp', 0.0)) < 0.0 else ns_arr[i]
        for i, c in enumerate(cands)
    ]
    max_drop_arr = [round4(c.get('neural_max_drop', 0.0)) for c in cands]
    max_min_lp = max(min_lp_arr)
    max_min_nf = max(min_nf_arr)
    max_last_lp = max(last_lp_arr)
    max_max_drop = max(max_drop_arr)
    denom = float(max(m - 1, 1))
    ctx_flag = 1.0 if has_ctx else 0.0

    feats = np.zeros((m, NUM_FEATURES), dtype=np.float32)
    for i, c in enumerate(cands):
        n = n_arr[i]
        ns = ns_arr[i]
        ns_rank = sum(1 for other in ns_arr if other > ns) / denom
        steps = max(int(c.get('steps_cnt', 1)), 1)
        min_freq = max(int(c.get('min_step_freq', 0)), 0)
        is_clean = 1.0 if c.get('is_clean', False) else 0.0
        feats[i] = [
            base_arr[i] - max_base,
            tot_arr[i] - max_tot,
            lm_pc[i],
            lm_pc[i] - max_lm_pc,
            1.0 if lm_pc[i] < -5.8 else 0.0,
            lex_pc[i],
            lex_pc[i] - max_lex_pc,
            math.log(min_freq + 1.0),
            round4(c['str_s']) / n,
            round4(c['ed']),
            ns,
            ns - max_ns,
            ns - mean_ns,
            (ns - max_ns) * min(n, 10.0),
            ns_rank,
            float(steps),
            1.0 if steps == 1 else 0.0,
            n / float(steps),
            n,
            float(input_len) / n,
            is_clean,
            float(c.get('typo_sub', 0)),
            float(c.get('total_typos', 0)),
            ctx_flag,
            min_lp_arr[i],
            min_lp_arr[i] - max_min_lp,
            min_nf_arr[i],
            min_nf_arr[i] - max_min_nf,
            last_lp_arr[i],
            last_lp_arr[i] - max_last_lp,
            max_drop_arr[i],
            max_drop_arr[i] - max_max_drop,
        ]
    return feats


def load_groups(paths: list[Path], seen: set[tuple[str, str]], weight_map: dict[str, float]):
    xs, ys, offsets, weights, clean_anchor_mask, clean_cand_mask = [], [], [0], [], [], []
    total_rows = 0
    for path in paths:
        if not path.exists():
            continue
        with path.open(encoding='utf8') as stream:
            for line in stream:
                line = line.strip()
                if not line:
                    continue
                total_rows += 1
                row = json.loads(line)
                key = (row['input'], row['gold'])
                if key in seen:
                    continue
                seen.add(key)
                inp = row['input']
                gold = row['gold']
                has_ctx = bool(row.get('context'))
                cands = [c for c in row['candidates'][:12] if eligible_cand(c, len(inp))]
                if len(cands) < 2:
                    continue
                gold_idx = next((i for i, c in enumerate(cands) if c['text'] == gold), -1)
                if gold_idx < 0:
                    continue
                bucket = row.get('bucket', '')
                w = weight_map.get(bucket, 1.0)
                if len(gold) <= 4:
                    w *= 1.35
                f = extract_group_features(cands, len(inp), has_ctx)
                y = np.zeros(len(cands), dtype=np.float64)
                y[gold_idx] = 1.0
                xs.append(f)
                ys.append(y)
                offsets.append(offsets[-1] + len(cands))
                weights.append(w)
                clean_anchor_mask.append(bool(cands[0].get('is_clean', False)))
                clean_cand_mask.append([
                    bool(c.get('is_clean', False) or c.get('neighbor_alt', False))
                    for c in cands
                ])
    X = np.vstack(xs) if xs else np.zeros((0, NUM_FEATURES), dtype=np.float32)
    Y = np.concatenate(ys) if ys else np.zeros(0, dtype=np.float64)
    return {
        'X': X,
        'Y': Y,
        'offsets': offsets,
        'weights': np.array(weights, dtype=np.float64),
        'clean_anchor': clean_anchor_mask,
        'clean_cand': clean_cand_mask,
        'rows': total_rows,
    }


def listwise_loss_and_grad(scores: np.ndarray, data: dict):
    offsets = data['offsets']
    Y = data['Y']
    W = data['weights']
    g = np.zeros_like(scores)
    h = np.zeros_like(scores)
    total_loss = 0.0
    total_w = 0.0
    for gi in range(len(offsets) - 1):
        lo, hi = offsets[gi], offsets[gi + 1]
        s = scores[lo:hi]
        s_shift = s - np.max(s)
        ex = np.exp(s_shift)
        p = ex / np.sum(ex)
        y = Y[lo:hi]
        w = W[gi]
        g[lo:hi] = w * (p - y)
        h[lo:hi] = w * np.maximum(p * (1.0 - p), 1e-4)
        gold_p = float(np.sum(p * y))
        total_loss -= w * math.log(max(gold_p, 1e-12))
        total_w += w
    return total_loss / max(total_w, 1e-9), g, h


def eval_metrics(scores: np.ndarray, data: dict, margin_top1: float = 0.0):
    offsets = data['offsets']
    Y = data['Y']
    clean_anchor = data['clean_anchor']
    clean_cand = data['clean_cand']
    n_groups = len(offsets) - 1
    base_top1 = base_top3 = new_top1 = new_top3 = fixed = lost = 0
    base_mrr = new_mrr = 0.0
    for gi in range(n_groups):
        lo, hi = offsets[gi], offsets[gi + 1]
        y = Y[lo:hi]
        gold = int(np.argmax(y))
        base_top1 += int(gold == 0)
        base_top3 += int(gold < 3)
        base_mrr += 1.0 / (gold + 1)

        s = scores[lo:hi].copy()
        # 守卫：当原 #1 为零错时，非 neighbor_alt 的 1-edit 候选不能越过 #1
        if clean_anchor[gi]:
            cap = s[0] - 0.01
            for j in range(1, len(s)):
                if not clean_cand[gi][j] and s[j] > cap:
                    s[j] = cap
        # 按 listwise 分全序排序
        order = np.argsort(-s, kind='stable')
        # 若原 #1 被挑战，检查是否满足 Top1 置信边际
        if order[0] != 0 and (s[order[0]] - s[0]) < margin_top1:
            # 保持原 #1 在首位，其余按 listwise 分排 #2..
            rest = [idx for idx in order if idx != 0]
            order = np.array([0] + rest, dtype=np.int64)
        rank = int(np.where(order == gold)[0][0]) + 1
        new_top1 += int(rank == 1)
        new_top3 += int(rank <= 3)
        new_mrr += 1.0 / rank
        if gold != 0 and rank == 1:
            fixed += 1
        elif gold == 0 and rank != 1:
            lost += 1
    return {
        'n': n_groups,
        'base_top1': base_top1 / max(n_groups, 1),
        'new_top1': new_top1 / max(n_groups, 1),
        'base_top3': base_top3 / max(n_groups, 1),
        'new_top3': new_top3 / max(n_groups, 1),
        'base_mrr': base_mrr / max(n_groups, 1),
        'new_mrr': new_mrr / max(n_groups, 1),
        'fixed': fixed,
        'lost': lost,
    }


def encode_depth3_tree(tree_obj, leaf_values: dict[int, float]):
    """将 max_depth<=3 的 sklearn 决策树编码为完全二叉树 heap 数组：7 内节点 + 8 叶子。"""
    t = tree_obj.tree_
    nodes = [(0, 0.0)] * 7
    leaves = [0.0] * 8

    def fill(sk_idx: int, heap_idx: int, depth: int):
        is_leaf = t.children_left[sk_idx] < 0 or depth == 3
        if depth == 3:
            leaves[heap_idx - 7] = leaf_values[sk_idx]
            return
        if is_leaf:
            # 提前终止的子树用恒等分裂填满后代叶子
            nodes[heap_idx] = (0, 0.0)
            fill_const(2 * heap_idx + 1, depth + 1, leaf_values[sk_idx])
            fill_const(2 * heap_idx + 2, depth + 1, leaf_values[sk_idx])
        else:
            nodes[heap_idx] = (int(t.feature[sk_idx]), float(t.threshold[sk_idx]))
            fill(int(t.children_left[sk_idx]), 2 * heap_idx + 1, depth + 1)
            fill(int(t.children_right[sk_idx]), 2 * heap_idx + 2, depth + 1)

    def fill_const(heap_idx: int, depth: int, val: float):
        if depth == 3:
            leaves[heap_idx - 7] = val
            return
        nodes[heap_idx] = (0, 0.0)
        fill_const(2 * heap_idx + 1, depth + 1, val)
        fill_const(2 * heap_idx + 2, depth + 1, val)

    fill(0, 0, 0)
    return nodes, leaves


def predict_encoded(trees, X: np.ndarray) -> np.ndarray:
    scores = np.zeros(len(X), dtype=np.float64)
    for nodes, leaves in trees:
        idx = np.zeros(len(X), dtype=np.int64)
        for _ in range(3):
            feats = np.array([nodes[k][0] for k in idx])
            cuts = np.array([nodes[k][1] for k in idx])
            vals = X[np.arange(len(X)), feats].astype(np.float64)
            right = (vals > cuts).astype(np.int64)
            idx = 2 * idx + 1 + right
        scores += np.array([leaves[k - 7] for k in idx], dtype=np.float64)
    return scores


def export_rust(trees, margin_top1: float, path: Path):
    lines = [
        '// Generated by scripts/train_rank_model.py (Stage 4 Listwise Softmax-GBDT, depth=3)',
        f'pub(super) const TOP1_SWITCH_MARGIN: f64 = {margin_top1!r};',
        '#[rustfmt::skip]',
        'pub(super) static TREES: &[Tree] = &[',
    ]
    for nodes, leaves in trees:
        n_str = ', '.join(f'({f}, {c!r})' for f, c in nodes)
        l_str = ', '.join(repr(float(v)) for v in leaves)
        lines.append(f'    ([{n_str}], [{l_str}]),')
    lines.append('];')
    path.write_text('\n'.join(lines) + '\n', encoding='utf8')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--output', type=Path, default=ROOT / 'crates' / 'tj-filter' / 'src' / 'rank_weights.rs')
    parser.add_argument('--prefix', type=str, default='v4')
    parser.add_argument('--n-trees', type=int, default=80)
    parser.add_argument('--lr', type=float, default=0.10)
    parser.add_argument('--l2', type=float, default=5.0)
    parser.add_argument('--min-leaf', type=int, default=45)
    args = parser.parse_args()

    weight_map = {
        'synth_typo1': 1.5,
        'synth_typo1_noctx': 1.5,
        'short_proper': 1.2,
    }
    seen: set[tuple[str, str]] = set()
    px = args.prefix
    train = load_groups([DATA / f'{px}_part0.jsonl', DATA / f'{px}_part1.jsonl', DATA / f'{px}_synth_train.jsonl'], seen, weight_map)
    val = load_groups([DATA / f'{px}_part2.jsonl', DATA / f'{px}_synth_val.jsonl'], seen, weight_map)
    test = load_groups([DATA / f'{px}_part3.jsonl'], seen, weight_map)
    print(
        f"Groups: train={len(train['offsets'])-1} ({len(train['Y'])} cands), "
        f"val={len(val['offsets'])-1} ({len(val['Y'])} cands), "
        f"test={len(test['offsets'])-1} ({len(test['Y'])} cands)"
    )

    tr_scores = np.zeros(len(train['Y']), dtype=np.float64)
    va_scores = np.zeros(len(val['Y']), dtype=np.float64)
    te_scores = np.zeros(len(test['Y']), dtype=np.float64)

    trees = []
    best_val_loss = float('inf')
    best_ntrees = 0
    best_va_scores = None
    best_te_scores = None

    for step in range(1, args.n_trees + 1):
        tr_loss, g, h = listwise_loss_and_grad(tr_scores, train)
        reg = DecisionTreeRegressor(
            max_depth=3,
            min_samples_leaf=args.min_leaf,
            random_state=17 + step,
        )
        # 用二阶海森 h 作为样本权重拟合牛顿目标 -g/h
        target = -g / np.maximum(h, 1e-4)
        reg.fit(train['X'], target, sample_weight=h)
        leaf_ids = reg.apply(train['X'])
        leaf_vals = {}
        for lid in np.unique(leaf_ids):
            mask = leaf_ids == lid
            v = -args.lr * float(np.sum(g[mask])) / (float(np.sum(h[mask])) + args.l2)
            leaf_vals[int(lid)] = float(np.clip(v, -1.5, 1.5))

        enc = encode_depth3_tree(reg, leaf_vals)
        trees.append(enc)

        tr_scores += predict_encoded([enc], train['X'])
        va_scores += predict_encoded([enc], val['X'])
        te_scores += predict_encoded([enc], test['X'])
        va_loss, _, _ = listwise_loss_and_grad(va_scores, val)

        if va_loss < best_val_loss:
            best_val_loss = va_loss
            best_ntrees = step
            best_va_scores = va_scores.copy()
            best_te_scores = te_scores.copy()

        if step % 10 == 0 or step == args.n_trees:
            vm = eval_metrics(va_scores, val, margin_top1=0.0)
            print(
                f"tree={step:2d} tr_loss={tr_loss:.4f} va_loss={va_loss:.4f} "
                f"val Top1={vm['base_top1']*100:.2f}%->{vm['new_top1']*100:.2f}% "
                f"MRR={vm['base_mrr']:.4f}->{vm['new_mrr']:.4f} (+{vm['fixed']}/-{vm['lost']})"
            )

    trees = trees[:best_ntrees]
    print(f"\nBest early-stop trees: {best_ntrees} (val_loss={best_val_loss:.4f})")

    # 在验证集上选择最优 Top1 切换边际：兼顾 Top1/MRR 净增与极低误翻率，防止无把握抖动
    best_margin = 0.25
    best_val_obj = -1e9
    for m_int in range(0, 16):
        margin = m_int * 0.05
        vm = eval_metrics(best_va_scores, val, margin_top1=margin)
        # 误翻惩罚权重 4.0 倍，确保 Top1 换位有极高净胜率（>= 10:1），杜绝边缘误翻
        obj = (vm['fixed'] - 4.0 * vm['lost']) / max(vm['n'], 1) + 0.35 * (vm['new_mrr'] - vm['base_mrr'])
        print(
            f"  [val margin={margin:.2f}] Top1 {vm['base_top1']*100:.2f}% -> {vm['new_top1']*100:.2f}% "
            f"(+{vm['fixed']}/-{vm['lost']}) | Top3 {vm['base_top3']*100:.2f}% -> {vm['new_top3']*100:.2f}% "
            f"| MRR {vm['base_mrr']:.4f} -> {vm['new_mrr']:.4f}"
        )
        if obj > best_val_obj:
            best_val_obj = obj
            best_margin = margin

    tm = eval_metrics(best_te_scores, test, margin_top1=best_margin)
    print(
        f"\n[TEST part3 margin={best_margin:.2f}] n={tm['n']} "
        f"Top1 {tm['base_top1']*100:.2f}% -> {tm['new_top1']*100:.2f}% (+{tm['fixed']}/-{tm['lost']}) | "
        f"Top3 {tm['base_top3']*100:.2f}% -> {tm['new_top3']*100:.2f}% | "
        f"MRR {tm['base_mrr']:.4f} -> {tm['new_mrr']:.4f}"
    )

    # 校验编码预测与逐棵累加一致
    check = predict_encoded(trees, test['X'])
    max_diff = float(np.max(np.abs(check - best_te_scores)))
    assert max_diff < 1e-9, f"encode mismatch: {max_diff}"
    export_rust(trees, best_margin, args.output)
    print(f"Exported {len(trees)} depth-3 listwise trees to {args.output}")


if __name__ == '__main__':
    main()
