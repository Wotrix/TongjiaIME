#!/usr/bin/env python3
"""
离线生成语料校准词频源：
  - tongjia/data/calibrated_word_freq.tsv
  - tongjia/data/calibrated_char_freq.tsv

核心设计：
  1. 流式多进程扫描本地 652MB 现代中文真实语料（raw_parquet/*.parquet），统计：
     - char_cnt: 单字真实频次
     - seg_cnt: 独立分词成词频次（jieba HMM=False，不把脏词注入分词器）
     - sub_cnt / aligned_cnt: 词典 2~4 字词的裸子串频次与左右词边界严格对齐频次
       -> boundary_rate = aligned_cnt / sub_cnt 天然区分真词/真口语短语 vs 切穿词边界的前缀碎片（如 你好小 / 代码下）
  2. 融合现代语料独立词频 + jieba 34.9万基准词频 + modern_cn 当代新词表，
     彻底打破原词典 1000~1350 / 1200 灌水平台，保留长尾词在全拼可达、不占简拼前排。
  3. 明确不把 wanxiang.gram 前缀 trie 的 exact_log_count 当独立词频。
"""

import glob
import math
import os
import re
import struct
import sys
import time
from collections import Counter
from concurrent.futures import ProcessPoolExecutor, as_completed
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TONGJIA_DIR = ROOT / "tongjia"
DATA_DIR = TONGJIA_DIR / "data"
PARQUET_DIR = ROOT / "experiments" / "neural_rerank" / "data" / "raw_parquet"
ORIG_DICT = TONGJIA_DIR / "target" / "tongjia.tjdict.orig"
FALLBACK_DICT = DATA_DIR / "tongjia.tjdict"

CJK_RUN_RE = re.compile(r"[\u4e00-\u9fff]+")
LEADING_PARTICLES = set("的地得了着过")

# 子进程全局只读状态
_G_DICT_2_4 = None
_G_MODERN_WORDS = None


def load_tjdict_words(dict_path: Path):
    """直接解析 .tjdict 二进制，提取单字和词组的原始最高 freq 与字长。"""
    with open(dict_path, "rb") as f:
        data = f.read()
    nsec = struct.unpack_from("<I", data, 28)[0]
    dir_off = struct.unpack_from("<Q", data, 32)[0]
    secs = {}
    for i in range(nsec):
        kind, count, off, sz = struct.unpack_from("<IIQQ", data, dir_off + i * 32)
        secs[kind] = (count, off, sz)
    blob_off = secs[1][1]

    def gstr(off: int, ln: int) -> str:
        return data[blob_off + off : blob_off + off + ln].decode("utf-8", "replace")

    # CharEntries (sec 3)
    ce_cnt, ce_off, _ = secs[3]
    orig_chars: dict[str, int] = {}
    for i in range(ce_cnt):
        woff, wlen, _fl, _pad, freq = struct.unpack_from("<IHBBI", data, ce_off + i * 12)
        w = gstr(woff, wlen)
        if freq > orig_chars.get(w, 0):
            orig_chars[w] = freq

    # PhraseEntries (sec 6)
    pe_cnt, pe_off, _ = secs[6]
    orig_phrases: dict[str, int] = {}
    for i in range(pe_cnt):
        woff, wlen, _fl, _sc, freq = struct.unpack_from("<IHBBI", data, pe_off + i * 12)
        w = gstr(woff, wlen)
        if freq > orig_phrases.get(w, 0):
            orig_phrases[w] = freq

    return orig_chars, orig_phrases


def load_modern_dicts(dicts_dir: Path) -> dict[str, int]:
    """读取自维护现代词表（排除 cat_wanxiang_v1822 的 14000 统一占位权重）。"""
    out: dict[str, int] = {}
    # 明确保护品牌词与人工维护现代词表
    protect_files = [
        "modern_cn.dict.yaml",
        "cat_tech_auto.dict.yaml",
        "cat_internet_finance_med.dict.yaml",
        "cat_lifestyle_brand.dict.yaml",
        "cat_acg_media.dict.yaml",
        "cat_life_people_pro.dict.yaml",
        "cat_sports.dict.yaml",
        "cat_names_geo.dict.yaml",
    ]
    for fname in protect_files:
        p = dicts_dir / fname
        if not p.exists():
            continue
        is_modern_core = fname == "modern_cn.dict.yaml"
        in_body = False
        with open(p, "r", encoding="utf-8", errors="ignore") as f:
            for line in f:
                s = line.strip()
                if not in_body:
                    if s == "...":
                        in_body = True
                    continue
                if not s or s.startswith("#"):
                    continue
                cols = s.split("\t")
                w = cols[0].strip()
                if not w or not all("\u4e00" <= c <= "\u9fff" for c in w):
                    continue
                raw_f = int(cols[2].strip()) if len(cols) >= 3 and cols[2].strip().isdigit() else 12000
                # cat_* 分类专名词按字长合理限幅，modern_cn 保留原始现代词频
                if not is_modern_core:
                    clen = len(w)
                    raw_f = min(raw_f, 5500 if clen <= 2 else (9500 if clen == 3 else 18000))
                if raw_f > out.get(w, 0):
                    out[w] = raw_f
    out["桐家"] = max(out.get("桐家", 0), 55000)
    out["桐家输入法"] = max(out.get("桐家输入法", 0), 50000)
    return out


def load_jieba_base_freq() -> dict[str, int]:
    """读取 jieba 内置 34.9 万现代汉语标准词频。"""
    import jieba

    dict_file = jieba.get_dict_file()
    out: dict[str, int] = {}
    for raw in dict_file:
        line = raw.decode("utf-8", "ignore").strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) >= 2:
            w = parts[0]
            try:
                f = int(parts[1])
            except ValueError:
                continue
            if all("\u4e00" <= c <= "\u9fff" for c in w):
                out[w] = max(out.get(w, 0), f)
    dict_file.close()
    return out


def _init_worker(dict_2_4: set[str], modern_words: list[str]):
    global _G_DICT_2_4, _G_MODERN_WORDS
    _G_DICT_2_4 = dict_2_4
    _G_MODERN_WORDS = modern_words
    import jieba

    jieba.setLogLevel(60)
    jieba.initialize()
    # 仅向分词器注入少量高置信现代新词（modern_cn），绝不注入 235 万脏词表
    for w in modern_words:
        jieba.add_word(w, freq=2000)


def _process_parquet_rg(args):
    """按 row group 切片流式统计，充分利用多核处理 Zhihu-KOL/Belle 等大文件。"""
    path_str, text_cols, rg_indices = args
    import jieba
    import pyarrow.parquet as pq

    dict_2_4 = _G_DICT_2_4
    char_cnt = Counter()
    seg_cnt = Counter()
    sub_cnt = Counter()
    aligned_cnt = Counter()
    pf = pq.ParquetFile(path_str)
    avail = set(pf.schema.names)
    cols = [c for c in text_cols if c in avail]
    n_rows = 0
    n_chars = 0

    for rg in rg_indices:
        table = pf.read_row_group(rg, columns=cols)
        py_cols = [table.column(i).to_pylist() for i in range(len(cols))]
        for row_idx in range(len(py_cols[0])):
            n_rows += 1
            for col_vals in py_cols:
                txt = col_vals[row_idx]
                if not txt or not isinstance(txt, str):
                    continue
                for run in CJK_RUN_RE.findall(txt):
                    rlen = len(run)
                    n_chars += rlen
                    char_cnt.update(run)
                    if rlen < 2:
                        continue
                    bounds = {0}
                    pos = 0
                    for tok in jieba.cut(run, HMM=False):
                        tlen = len(tok)
                        pos += tlen
                        bounds.add(pos)
                        if 2 <= tlen <= 6:
                            seg_cnt[tok] += 1
                    for i in range(rlen - 1):
                        i_in = i in bounds
                        max_l = 4 if rlen - i >= 4 else rlen - i
                        for L in range(2, max_l + 1):
                            w = run[i : i + L]
                            if w in dict_2_4:
                                sub_cnt[w] += 1
                                if i_in and (i + L) in bounds:
                                    aligned_cnt[w] += 1

    tag = f"{os.path.basename(path_str)}[rg {rg_indices[0]}..{rg_indices[-1]}]"
    return (tag, n_rows, n_chars, char_cnt, seg_cnt, sub_cnt, aligned_cnt)


def main():
    t0 = time.time()
    dict_path = ORIG_DICT if ORIG_DICT.exists() else FALLBACK_DICT
    print(f"[freq] loading base dict: {dict_path}")
    orig_chars, orig_phrases = load_tjdict_words(dict_path)
    print(
        f"[freq] base dict loaded: unique_chars={len(orig_chars):,}, unique_phrases={len(orig_phrases):,} ({time.time()-t0:.1f}s)"
    )

    modern_map = load_modern_dicts(DATA_DIR / "dicts")
    jieba_base = load_jieba_base_freq()
    print(f"[freq] modern_map={len(modern_map):,}, jieba_base={len(jieba_base):,}")

    # 只收集词典中纯中文的 2~4 字词用于滑动窗口边界对齐统计
    dict_2_4 = {
        w
        for w in orig_phrases.keys()
        if 2 <= len(w) <= 4 and all("\u4e00" <= c <= "\u9fff" for c in w)
    }
    print(f"[freq] tracked 2~4 char dict words: {len(dict_2_4):,}")

    # 按 parquet row group 切分任务（每个大文件拆成多片，充分利用所有 CPU 核心）
    import pyarrow.parquet as pq

    tasks = []
    for p in sorted(glob.glob(str(PARQUET_DIR / "*.parquet"))):
        name = os.path.basename(p)
        if "chinese_traditional" in name:
            continue
        if name.startswith("fineweb2"):
            cols = ["text"]
        elif "Zhihu-KOL" in name:
            cols = ["INSTRUCTION", "RESPONSE"]
        else:
            cols = ["instruction", "input", "output"]
        pf = pq.ParquetFile(p)
        n_rg = pf.num_row_groups
        # 每次任务处理 1 个大 row group，或打包小 row groups
        if n_rg <= 4:
            for rg in range(n_rg):
                tasks.append((p, cols, [rg]))
        else:
            # 拆成约每片 1~2 个 row group，最多约 12 片/文件，兼顾负载均衡与 IPC 开销
            step = max(1, (n_rg + 11) // 12)
            for s in range(0, n_rg, step):
                tasks.append((p, cols, list(range(s, min(s + step, n_rg)))))
    max_workers = min(len(tasks), max(2, (os.cpu_count() or 8) - 2), 10)
    print(f"[freq] scanning {len(tasks)} row-group shards across {max_workers} CPU workers...", flush=True)

    modern_core_words = [w for w, f in modern_map.items() if f >= 10000 and 2 <= len(w) <= 5]

    total_char_cnt = Counter()
    total_seg_cnt = Counter()
    total_sub_cnt = Counter()
    total_aligned_cnt = Counter()
    total_rows = 0
    total_cjk_chars = 0

    with ProcessPoolExecutor(
        max_workers=max_workers,
        initializer=_init_worker,
        initargs=(dict_2_4, modern_core_words),
    ) as ex:
        futs = {ex.submit(_process_parquet_rg, t): t[0] for t in tasks}
        done_shards = 0
        for fut in as_completed(futs):
            tag, nrows, nchars, cc, sc, subc, alc = fut.result()
            done_shards += 1
            total_rows += nrows
            total_cjk_chars += nchars
            total_char_cnt.update(cc)
            total_seg_cnt.update(sc)
            total_sub_cnt.update(subc)
            total_aligned_cnt.update(alc)
            print(
                f"  [{done_shards:2d}/{len(tasks)}] {tag:60s} rows={nrows:7,d} cjk={nchars:10,d} ({time.time()-t0:.1f}s)",
                flush=True,
            )

    print(
        f"[freq] corpus scan finished: rows={total_rows:,}, cjk_chars={total_cjk_chars:,}, "
        f"seg_vocab={len(total_seg_cnt):,}, sub_hits={len(total_sub_cnt):,} ({time.time()-t0:.1f}s)"
    )

    # 1. 自动尺度对齐：把 jieba 基准词频对齐到本语料有效量级
    anchors = ["中国", "我们", "时间", "问题", "系统", "开始", "工作", "生活", "经济", "发展", "研究", "技术"]
    ratios = []
    for a in anchors:
        c1 = total_seg_cnt.get(a, 0)
        c2 = jieba_base.get(a, 0)
        if c1 > 100 and c2 > 100:
            ratios.append(c1 / c2)
    ratios.sort()
    jieba_scale = ratios[len(ratios) // 2] if ratios else 1.0
    print(f"[freq] auto jieba_scale = {jieba_scale:.4f} (from {len(ratios)} anchors)")

    # 2. 对齐目标 u32 标尺（匹配原有 tjdict 高频词量级：如 '我们'/'中国' ~ 300k~1.2M）
    # 用高频锚点词在 orig_phrases 中的中位比值计算平滑映射比例
    orig_ratios = []
    for a in anchors:
        c1 = total_seg_cnt.get(a, 0)
        o1 = orig_phrases.get(a, 0)
        if c1 > 100 and o1 > 1000:
            orig_ratios.append(o1 / c1)
    orig_ratios.sort()
    to_u32_scale = orig_ratios[len(orig_ratios) // 2] if orig_ratios else 1.0
    print(f"[freq] auto to_u32_scale = {to_u32_scale:.4f} (from {len(orig_ratios)} anchors)")

    # 3. 输出单字校准词频表 calibrated_char_freq.tsv
    char_out = DATA_DIR / "calibrated_char_freq.tsv"
    total_char_mass = max(sum(total_char_cnt.values()), 1)
    all_chars = sorted(set(orig_chars.keys()) | set(total_char_cnt.keys()))
    with open(char_out, "w", encoding="utf-8", newline="\n") as f:
        f.write("char\tlog_prob\tmapped_freq\tcorpus_count\torig_freq\n")
        for ch in all_chars:
            if len(ch) != 1:
                continue
            cc = total_char_cnt.get(ch, 0)
            of = orig_chars.get(ch, 0)
            # 平滑概率 log_prob = ln((cc + 0.5) / total_char_mass)
            log_p = math.log((cc + 0.5) / total_char_mass)
            if cc > 0:
                # 映射到与原单字同量级（高频字 200k~2M，中频字 2k~100k，低频字 100~2k）
                est = int(round(cc * to_u32_scale * 0.85))
                if of > 0:
                    # 与原单字频率温和融合，保留原库多音字/口语字基本平衡，压制无语料生僻字
                    blended = int(round((max(est, 1) ** 0.72) * (max(of, 1) ** 0.28)))
                else:
                    blended = est
                mapped = max(50, min(blended, 4_000_000))
            else:
                # 652MB 现代语料零出现单字：压到长尾 [5, 120]，绝不污染高频常用字
                mapped = max(5, min(of // 10 if of > 0 else 5, 120))
            f.write(f"{ch}\t{log_p:.6f}\t{mapped}\t{cc}\t{of}\n")
    print(f"[freq] wrote {char_out} ({len(all_chars):,} chars)")

    # 4. 计算词组校准词频 & 系统性碎片标记
    word_out = DATA_DIR / "calibrated_word_freq.tsv"
    total_seg_mass = max(sum(total_seg_cnt.values()), 1)
    frag_count = 0
    demoted_inflated = 0
    promoted_real = 0

    with open(word_out, "w", encoding="utf-8", newline="\n") as f:
        f.write(
            "word\tlog_freq\tmapped_freq\tseg_count\tsub_count\taligned_count\tboundary_rate\torig_freq\tflags\n"
        )
        for w, orig_f in orig_phrases.items():
            wlen = len(w)
            seg_c = total_seg_cnt.get(w, 0)
            sub_c = total_sub_cnt.get(w, 0)
            ali_c = total_aligned_cnt.get(w, 0)
            b_rate = (ali_c / sub_c) if sub_c > 0 else 0.0
            jb_c = jieba_base.get(w, 0)
            mod_f = modern_map.get(w, 0)
            in_protected = (mod_f > 0) or (jb_c > 0)

            flags = []
            # --- 系统性碎片整词识别（纯统计，零 case 硬编码） ---
            is_frag = False
            if not in_protected and 3 <= wlen <= 4:
                # F1: 切穿词边界的前缀/后缀残片（典型：你好小 ← 你好小姐/小爱，代码下 ← 代码下载/下面）
                if seg_c == 0 and sub_c >= 15 and b_rate < 0.15:
                    is_frag = True
                    flags.append("FRAG_BOUNDARY")
                # F2: 助词开头的 3 字伪词碎片（典型：的模型 / 的明显 / 的某些 / 了之后等非词条）
                elif wlen == 3 and w[0] in LEADING_PARTICLES and seg_c < 3 and orig_f <= 2500:
                    is_frag = True
                    flags.append("FRAG_PARTICLE_HEAD")
                # F3: 低对齐率 + 原库灌水平台拼贴词（典型：店面小 / 都没醒 / 但卖相）
                elif wlen == 3 and seg_c == 0 and sub_c >= 5 and b_rate < 0.25 and orig_f <= 1500:
                    is_frag = True
                    flags.append("FRAG_INFLATED_CLIP")

            if is_frag:
                frag_count += 1
                log_f = math.log(0.5 / total_seg_mass)
                f.write(
                    f"{w}\t{log_f:.6f}\t0\t{seg_c}\t{sub_c}\t{ali_c}\t{b_rate:.4f}\t{orig_f}\t{','.join(flags)}\n"
                )
                continue

            # --- 多源真实语料词频融合 ---
            # 1) 现代语料有效独立频次
            c_corpus = 0.0
            if seg_c > 0:
                c_corpus = max(float(seg_c), float(ali_c) * 0.85)
                flags.append("CORPUS_SEG")
            elif 2 <= wlen <= 4 and ali_c >= 3 and b_rate >= 0.45:
                # 未进 jieba 词表但左右词边界对齐良好（如现代复合词、口语真短语）
                c_corpus = float(ali_c) * 0.65
                flags.append("CORPUS_ALIGNED")

            # 2) jieba 34.9万基准频次（尺度对齐）
            c_jb = float(jb_c) * jieba_scale if jb_c > 0 else 0.0
            if c_jb > 0:
                flags.append("JIEBA")

            # 3) 综合语料计数
            if c_corpus > 0 and c_jb > 0:
                c_eff = 0.72 * c_corpus + 0.28 * c_jb
            elif c_corpus > 0:
                c_eff = c_corpus
            elif c_jb > 0:
                # 仅在 jieba 出现、652MB 现代语料未出现：温和折减，体现时代性
                c_eff = c_jb * 0.45
            else:
                c_eff = 0.0

            if c_eff > 0.0:
                est_u32 = c_eff * to_u32_scale
                # 按词长温和归一化：避免 2 字极高频词与 3~4 字常用词之间过度拉大或倒挂
                if wlen == 3:
                    est_u32 *= 1.15
                elif wlen >= 4:
                    est_u32 *= 1.35

                # 对原库中本来就是高可信高频词（远高于 1200 灌水平台，且非低对齐碎片）做几何平滑
                if orig_f >= 5000 and (sub_c < 10 or b_rate >= 0.35):
                    mapped_f = int(round((max(est_u32, 1.0) ** 0.75) * (float(orig_f) ** 0.25)))
                else:
                    mapped_f = int(round(est_u32))

                mapped_f = max(350, min(mapped_f, 4_500_000))
                if orig_f < 1000 and mapped_f >= 1500:
                    promoted_real += 1
            else:
                # 现代语料与 jieba 基准均零独立覆盖：彻底打散原库 1000~1350 灌水平台！
                if mod_f > 0:
                    mapped_f = mod_f
                    flags.append("MODERN_ONLY")
                elif orig_f >= 10_000:
                    # 原库极高置信词（可能是口语/专名），温和保留但降权
                    mapped_f = max(400, min(int(round(orig_f * 0.25)), 6000))
                    flags.append("ORIG_HIGH_DAMP")
                elif orig_f >= 400:
                    # 典型灌水档（东门溪 1350 / 东明相 1280 / 地魔星 1260 / 督脉穴 1215）-> 压回长尾 [40, 240]
                    # 保留全拼可达，不再霸占简拼前 32 席
                    mapped_f = max(40, min(int(round(orig_f * 0.14)), 240))
                    demoted_inflated += 1
                    flags.append("LONGTAIL_DEMOTED")
                else:
                    mapped_f = max(20, min(orig_f, 200))
                    flags.append("LONGTAIL")

            # 现代核心新词表保底（确保 大模型 / 智能体 / 多模态 / 桐家 等当代热词不被旧语料压低）
            if mod_f > mapped_f:
                mapped_f = mod_f
                flags.append("MODERN_FLOOR")

            eff_for_log = max(c_eff, mapped_f / max(to_u32_scale, 1e-6), 0.5)
            log_f = math.log(eff_for_log / total_seg_mass)
            f.write(
                f"{w}\t{log_f:.6f}\t{mapped_f}\t{seg_c}\t{sub_c}\t{ali_c}\t{b_rate:.4f}\t{orig_f}\t{','.join(flags)}\n"
            )

    print(
        f"[freq] wrote {word_out}: total={len(orig_phrases):,}, "
        f"fragments_filtered={frag_count:,}, inflated_demoted={demoted_inflated:,}, "
        f"real_promoted={promoted_real:,} ({time.time()-t0:.1f}s)"
    )

    # 打印关键探针词前后对照
    probes = [
        "大模型", "大明星", "大冒险", "多面性", "大猫熊", "当明星", "但梦想",
        "东门溪", "东明相", "东茗乡", "地魔星", "督脉穴", "都没醒", "店面小",
        "你好小", "你好笑", "你好", "代码下", "代码", "都没", "对面",
    ]
    probe_set = set(probes)
    print("\n[freq] === Key Probe Calibration Audit ===")
    with open(word_out, "r", encoding="utf-8") as f:
        next(f)
        for line in f:
            cols = line.rstrip("\n").split("\t")
            if cols[0] in probe_set:
                print(
                    f"  {cols[0]:8s} orig={int(cols[7]):7d} -> cal={int(cols[2]):7d} "
                    f"(seg={int(cols[3]):6d} sub={int(cols[4]):6d} ali={int(cols[5]):6d} br={float(cols[6]):.3f}) [{cols[8]}]"
                )


if __name__ == "__main__":
    main()
