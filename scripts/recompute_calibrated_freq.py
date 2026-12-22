#!/usr/bin/env python3
"""
基于已缓存的 2.72 亿汉字语料统计（tongjia/target/corpus_raw_counts.tsv & corpus_end_counts.tsv）：
  1. 单字通道：按高频单字中位锚点对齐原单字量级（取消 4M 硬截断），保留常用字与多音字精准梯度，压低零语料生僻字；
  2. 词组通道：贝叶斯融合「2.72亿现代语料独立词频」与「输入法口语词频先验」：
     - 系统性清除统计碎片整词（FRAG_BOUNDARY / FRAG_NO_END / FRAG_PARTICLE_HEAD）；
     - 彻底打破原库 60~1500 灌水平台（零语料/极低频/过时老词统一压回 [20, 120] 长尾，全拼可达、退出 3 字母简拼桶）；
     - 抬升现代语料证实欠估的真实独立词（如 多面性 / 大冒险 / 大明星 / 马太效应）；
     - 保护高置信输入法口语高频词不被书面语料偏置误砍（如 登录 / 我的天 / 明天 / 都没 / 我要 / 长按 / 重做）。
"""

import math
import time
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TONGJIA_DIR = ROOT / "tongjia"
DATA_DIR = TONGJIA_DIR / "data"
RAW_CACHE = TONGJIA_DIR / "target" / "corpus_raw_counts.tsv"
END_CACHE = TONGJIA_DIR / "target" / "corpus_end_counts.tsv"
CHAR_IN = DATA_DIR / "calibrated_char_freq.tsv"

from build_calibrated_freq import load_jieba_base_freq, load_modern_dicts

PURE_HEAD_PARTICLES = set("的了着")

# 2 字技术/工程词先验保护：这些词在现代通用语料里出现少（口语/代码语境），
# 但是原库高词频是有意保留的编程/算法常用词，不参与 2 字语料重排。
TECH_KEEP_2CHAR = set(
    "析构 进栈 出栈 压栈 堆区 栈区 栈帧 父类 子类 基类 超类 类名 类图 包名 字段 "
    "句柄 外键 主键 索引 泛型 回滚 入栈 位图 自增 自减 枚举 数组 链表 队列 多态 "
    "重载 覆写 重绘 嵌套 递归 赋值 解构 取模 取余 异或 位或 位与 移位 左移 右移 "
    "叉积 点集 邻域 原语 热键 行高 宽高 盘符 码流 多播 组播 单播 补码 反码 "
    "全角 半角 深搜 广搜 建表 做表 多表 导包 解包 读锁 写锁 虚表 浮点 整型 "
    "死锁 加锁 主存 内建 直驱 烧写".split()
)
# 少数品牌/自有词显式保留现代词表权重（避免被语料支撑阻尼误伤）
BRAND_KEEP_2CHAR = {"桐家", "即梦", "豆包"}
# 口语先验强、但书面语料天生低估的 2 字词：保留旧库高先验（防 renxing 这类同音口语词被语料词反超）
ORAL_KEEP_2CHAR = {"任性"}
# 输入法高频常用词的最小先验保护系数（相对旧库 orig）：书面语料会低估聊天/输入法常用词，
# 避免 你好被你会反超、收到被受到反超、围巾在 weijn 容错里掉出前二。
COMMON_KEEP_2CHAR = {"你好": 1.25, "收到": 1.35, "围巾": 1.75, "没事": 0.60}


def recalibrate_chars():
    """用高频单字锚点对齐原单字标尺，彻底取消 4M 截断。"""
    rows = []
    orig_map = {}
    corp_map = {}
    with open(CHAR_IN, "r", encoding="utf-8") as f:
        next(f)
        for line in f:
            c = line.rstrip("\n").split("\t")
            if len(c) < 5:
                continue
            ch, lp, cc, of = c[0], float(c[1]), int(c[3]), int(c[4])
            rows.append((ch, lp, cc, of))
            orig_map[ch] = of
            corp_map[ch] = cc

    char_anchors = ["的", "了", "是", "我", "在", "有", "不", "人", "这", "一", "他", "你", "小", "想", "下", "写"]
    ratios = sorted(
        orig_map[ch] / corp_map[ch]
        for ch in char_anchors
        if corp_map.get(ch, 0) > 1000 and orig_map.get(ch, 0) > 1000
    )
    char_scale = ratios[len(ratios) // 2] if ratios else 5.0
    print(f"[recompute] char auto scale = {char_scale:.4f} (from {len(ratios)} anchors)")

    with open(CHAR_IN, "w", encoding="utf-8", newline="\n") as f:
        f.write("char\tlog_prob\tmapped_freq\tcorpus_count\torig_freq\n")
        for ch, lp, cc, of in rows:
            if cc > 0:
                est = cc * char_scale
                if of >= 1000:
                    # 保护高频常用字与口语字（如 的/了/笑/凹）的真实打字先验，避免书面语料偏置削弱
                    blended = (max(est, 1.0) ** 0.25) * (float(of) ** 0.75)
                    blended = max(blended, of * 0.86)
                elif of > 0:
                    blended = (max(est, 1.0) ** 0.35) * (float(of) ** 0.65)
                    blended = min(blended, of * 1.25)
                else:
                    blended = est
                mapped = int(round(max(50.0, min(blended, 80_000_000.0))))
            else:
                # 2.72亿现代语料零出现单字：压回生僻长尾 [5, 100]
                mapped = max(5, min(of // 12 if of > 0 else 5, 100))
            f.write(f"{ch}\t{lp:.6f}\t{mapped}\t{cc}\t{of}\n")


def main():
    t0 = time.time()
    recalibrate_chars()

    modern_map = load_modern_dicts(DATA_DIR / "dicts")
    jieba_base = load_jieba_base_freq()

    end_map = {}
    with open(END_CACHE, "r", encoding="utf-8") as f:
        next(f)
        for line in f:
            c = line.rstrip("\n").split("\t")
            if len(c) >= 3:
                end_map[c[0]] = (int(c[1]), int(c[2]))

    raw_rows = []
    total_seg_mass = 0
    seg_lookup = {}
    orig_lookup = {}
    with open(RAW_CACHE, "r", encoding="utf-8") as f:
        next(f)
        for line in f:
            c = line.rstrip("\n").split("\t")
            if len(c) < 9:
                continue
            w = c[0]
            seg_c = int(c[3])
            sub_c = int(c[4])
            ali_c = int(c[5])
            orig_f = int(c[7])
            raw_rows.append((w, seg_c, sub_c, ali_c, orig_f))
            total_seg_mass += seg_c
            seg_lookup[w] = seg_c
            orig_lookup[w] = orig_f

    # 用全词表中高频真实独立词（1000 <= orig <= 100000 且 seg >= 100）的无偏中位比值自动对齐标尺，
    # 彻底消除仅靠少量书面锚点（中国/经济/研究）导致的日常/口语词系统性低估！
    jb_ratios = sorted(
        seg_lookup[w] / jieba_base[w]
        for w in seg_lookup
        if seg_lookup[w] >= 100 and jieba_base.get(w, 0) >= 50
    )
    jieba_scale = jb_ratios[len(jb_ratios) // 2] if jb_ratios else 3.64

    orig_ratios = sorted(
        orig_lookup[w] / seg_lookup[w]
        for w in seg_lookup
        if seg_lookup[w] >= 100 and 1000 <= orig_lookup.get(w, 0) <= 100_000
    )
    to_u32_scale = orig_ratios[len(orig_ratios) // 2] if orig_ratios else 4.20
    print(
        f"[recompute] unbiased jieba_scale={jieba_scale:.4f} (n={len(jb_ratios)}), "
        f"to_u32_scale={to_u32_scale:.4f} (n={len(orig_ratios)})"
    )

    total_seg_mass = max(total_seg_mass, 1)
    word_out = DATA_DIR / "calibrated_word_freq.tsv"
    frag_cnt = Counter()
    demoted = 0
    garbage_nonbasic = 0
    seen_words = {r[0] for r in raw_rows}

    with open(word_out, "w", encoding="utf-8", newline="\n") as f:
        f.write(
            "word\tlog_freq\tmapped_freq\tseg_count\tsub_count\taligned_count\tboundary_rate\torig_freq\tflags\n"
        )
        for w, seg_c, sub_c, ali_c, orig_f in raw_rows:
            wlen = len(w)
            b_rate = (ali_c / sub_c) if sub_c > 0 else 0.0
            jb_c = jieba_base.get(w, 0)
            mod_f = modern_map.get(w, 0)
            in_protected = (mod_f > 0) or (jb_c > 0)

            etot, eok = end_map.get(w, (0, 0))
            end_rate = (eok / etot) if etot > 0 else 1.0

            flags = []
            # 垃圾词清洗：含扩展区/非 BMP/非基本汉字且非 ASCII 的条目（如 㹴/䴓/𩽾𩾌 类生僻动物名、杂符号）
            # 运行时过滤器本来就无法输入这些字，直接在词典源头标记删除，避免死条目膨胀和潜在泄漏。
            if any(not ("\u4e00" <= ch <= "\u9fff") and not ch.isascii() for ch in w):
                flags.append("GARBAGE_NONBASIC")
                garbage_nonbasic += 1
                log_f = math.log(0.5 / total_seg_mass)
                f.write(
                    f"{w}\t{log_f:.6f}\t0\t{seg_c}\t{sub_c}\t{ali_c}\t{b_rate:.4f}\t{orig_f}\t{','.join(flags)}\n"
                )
                continue
            # 5+ 字词未在 2~4 字滑窗统计中，保留原词频（仅做现代词表保底，不误砍如 今天天气不错）
            if wlen >= 5:
                mapped_f = max(orig_f, mod_f)
                flags.append("LONG_KEEP")
                eff_for_log = max(float(seg_c), mapped_f / max(to_u32_scale, 1e-6), 0.5)
                log_f = math.log(eff_for_log / total_seg_mass)
                f.write(
                    f"{w}\t{log_f:.6f}\t{mapped_f}\t{seg_c}\t{sub_c}\t{ali_c}\t{b_rate:.4f}\t{orig_f}\t{','.join(flags)}\n"
                )
                continue

            # --- 精准无误杀碎片识别（仅针对中低原频非保护 3~4 字词，零 case 硬编码） ---
            is_frag = False
            if not in_protected and 3 <= wlen <= 4 and orig_f <= 4000:
                if seg_c == 0 and sub_c >= 30 and b_rate < 0.12 and ali_c <= 5:
                    is_frag = True
                    flags.append("FRAG_BOUNDARY")
                elif seg_c == 0 and etot >= 15 and end_rate < 0.06:
                    # 豁免以 的/我/你/他/她/它 结尾的合法定语/动宾短语（如 耐心的 / 别给我）
                    if w[-1] not in "的我你他她它":
                        is_frag = True
                        flags.append("FRAG_NO_END")
                elif wlen == 3 and w[0] in PURE_HEAD_PARTICLES and seg_c < 3 and ali_c < 500 and orig_f <= 2000:
                    # 仅清除低频无语料支撑的纯助词开头 3 字残片，保护全拼高频短语（如 的知识 ali=17776）
                    is_frag = True
                    flags.append("FRAG_PARTICLE_HEAD")

            if is_frag:
                frag_cnt[flags[0]] += 1
                log_f = math.log(0.5 / total_seg_mass)
                f.write(
                    f"{w}\t{log_f:.6f}\t0\t{seg_c}\t{sub_c}\t{ali_c}\t{b_rate:.4f}\t{orig_f}\t{','.join(flags)}\n"
                )
                continue

            # --- 语料独立有效计数 ---
            c_corpus = 0.0
            if seg_c > 0:
                c_corpus = max(float(seg_c), float(ali_c) * 0.85)
                flags.append("CORPUS_SEG")
            elif wlen == 2 and ali_c >= 5:
                c_corpus = float(ali_c) * 0.85
                flags.append("CORPUS_ALIGNED_2")
            elif 3 <= wlen <= 4 and ((ali_c >= 10 and b_rate >= 0.45) or ali_c >= 50):
                end_weight = min(1.0, max(0.25, end_rate / 0.45)) if etot >= 15 else 0.70
                c_corpus = float(ali_c) * 0.60 * end_weight
                flags.append("CORPUS_ALIGNED")

            c_jb = float(jb_c) * jieba_scale if jb_c > 0 else 0.0
            if c_jb > 0:
                flags.append("JIEBA")

            if c_corpus > 0 and c_jb > 0:
                c_eff = 0.75 * c_corpus + 0.25 * c_jb
            elif c_corpus > 0:
                c_eff = c_corpus
            elif c_jb > 0:
                c_eff = c_jb * 0.12
                flags.append("JIEBA_STALE")
            else:
                c_eff = 0.0

            # --- 贝叶斯融合（2 字词改为语料主导 + 旧口语先验兜底；3 字词语料主导） ---
            if wlen == 2:
                # 旧库 2 字先验存在严重的口语/老词偏置（例：台湾 orig=2800 / 太晚 orig=37401；
                # 形成 orig=25237 / 行程 orig=150883；即便 orig=8459 / 几遍 orig=66791）。
                # 旧逻辑锁在 [0.90*orig, 1.20*orig] 会把这类倒挂永久固化，因此改为：
                #   - 有语料/对齐证据：对数空间 α=0.60 向现代语料靠拢；
                #   - 仅旧 jieba 或无证据的弱先验：压制到长尾，避免泥嚎/取作/曳步等占前排；
                #   - 技术词表/口语高支撑词保留安全下限。
                if c_eff > 0.0:
                    est_u32 = max(c_eff * to_u32_scale, 1.0)
                    orig_base = float(max(orig_f, 50))
                    ratio = est_u32 / orig_base
                    if seg_c == 0:
                        # 仅对齐、未独立成词的 2 字串多为跨词组合（这将 / 够了 / 前文 / 那帮 / 能帮），
                        # 保留旧库相对排序，不能用高 α 把它抬成整词，否则会压过浙江/千问等真词。
                        mapped_f = int(round(float(max(orig_f, 50))))
                    elif seg_c < 200 and mod_f == 0:
                        # 语料独立计数过少（如 眉山 seg=77、宝钢 seg=65）时比率噪声大，
                        # 保留旧库先验，避免把地名/专名误杀到「没删」这类短语下面。
                        mapped_f = int(round(float(max(orig_f, 50))))
                    else:
                        if ratio < 0.33 or ratio > 3.0:
                            # 语料与旧先验严重倒挂（>=3x）：强语料纠偏（行程/形成、早期/早起、台湾/太晚等）
                            alpha = 0.80
                        elif ratio < 0.60 or ratio > 2.0:
                            alpha = 0.50
                        else:
                            # 旧先验与语料一致（0.6~2.0x）：保留旧库排序，避免无谓洗牌
                            alpha = 0.20
                        blended = (est_u32 ** alpha) * (orig_base ** (1.0 - alpha))
                        # 只在高支撑时保留旧口语安全垫（避免泥嚎只靠 orig 高权重卡位）
                        soft_floor = min(float(orig_f) * 0.20, max(300.0, est_u32 * 2.0))
                        mapped_f = int(round(max(blended, soft_floor)))
                    if w in TECH_KEEP_2CHAR:
                        mapped_f = max(mapped_f, int(round(float(orig_f) * 0.85)))
                    if w in ORAL_KEEP_2CHAR:
                        mapped_f = max(mapped_f, int(round(float(orig_f) * 2.40)))
                    if w in COMMON_KEEP_2CHAR:
                        mapped_f = max(mapped_f, int(round(float(orig_f) * COMMON_KEEP_2CHAR[w])))
                else:
                    if w in TECH_KEEP_2CHAR:
                        mapped_f = max(25, int(round(float(orig_f) * 0.85)))
                    else:
                        # 272M 现代语料零独立证据、无对齐、无 jieba：
                        # 高原频（灌水先验 >1500，如泥嚎 orig=88365）压缩到低长尾；
                        # 原本中低先验（<=1500，如我盟 orig=1200）保留 0.85x 既有量级，不把正常词压到 400 以下。
                        base_f = int(round(float(orig_f) * 0.85))
                        mapped_f = max(25, min(base_f, 400) if orig_f > 1500 else base_f)
                # 极端弱语料支撑的灌水高先验（如「老是」orig=409258、seg=0、sub=1450、ali=1301）：
                # 改由语料估计封顶，避免压过同音正当词（老师 seg=60214）。
                if seg_c == 0 and sub_c < 5000 and orig_f > 150000:
                    est_cap = (c_eff * to_u32_scale) if c_eff > 0.0 else 0.0
                    mapped_f = max(
                        200,
                        min(
                            mapped_f,
                            int(round(max(est_cap, float(ali_c) * 3.0, 1000.0))),
                        ),
                    )
                    flags.append("WEAK_ALIGN_CAP")
                mapped_f = max(25, min(mapped_f, 4_500_000))
            elif c_eff > 0.0:
                len_factor = 3.6 if (wlen == 3 and seg_c > 0) else (1.8 if wlen == 3 else (4.2 if seg_c > 0 else 2.2))
                est_u32 = c_eff * to_u32_scale * len_factor

                if "JIEBA_STALE" in flags:
                    # 仅旧 jieba 存在、2.72亿现代语料 0 出现（如 大猫熊 / 斗门县）
                    if orig_f >= 2000:
                        mapped_f = int(round(max(200.0, orig_f * 0.45)))
                    else:
                        mapped_f = int(round(max(30.0, min(est_u32, 120.0))))
                elif orig_f >= 2000:
                    # 高置信输入法口语/高频先验保护：与无偏语料尺度温和融合
                    blended = (max(est_u32, 1.0) ** 0.25) * (float(orig_f) ** 0.75)
                    cap_up = orig_f * 1.00 if seg_c == 0 else orig_f * 1.55
                    mapped_f = int(round(min(max(blended, orig_f * 0.90), cap_up)))
                else:
                    # 原库处于中低/灌水区（orig_f < 2000）：由真实现代语料主导，并对单域偏科做温和阻尼！
                    if seg_c >= 20:
                        # 3~4 字独立整词（如 大冒险 / 多面性 / 马太效应 / 动脉血）：
                        # 现代语料显著抬升欠估词，同时温和封顶防单域百科专名（如 布法罗）反压日常口语
                        blended = (max(est_u32, 1.0) ** 0.62) * (float(max(orig_f, 150)) ** 0.38)
                        mapped_f = int(round(min(max(blended, float(orig_f)), float(orig_f) * 2.8)))
                    elif wlen == 4 and seg_c > 0:
                        mapped_f = int(round(max(est_u32, float(orig_f) * 0.85)))
                    elif wlen == 4 and seg_c == 0:
                        mapped_f = int(round(min(est_u32, float(orig_f) * 0.65)))
                    elif ali_c >= 50 and (b_rate >= 0.50 or ali_c >= 100):
                        # 3 字高频稳固组合（如 大明星 ali=274 / 耐心地 ali=400 / 关于我 ali=367 / 不发了 ali=59 / 打算买 ali=122）
                        mapped_f = int(round((max(est_u32, 1.0) ** 0.45) * (float(max(orig_f, 100)) ** 0.55)))
                        if w[-1] in "了吧吗呢啊的地得" and b_rate >= 0.85:
                            mapped_f = max(mapped_f, int(round(float(orig_f) * 0.90)))
                        else:
                            mapped_f = max(mapped_f, int(round(min(est_u32, float(orig_f) * 1.25))))
                    elif seg_c > 0:
                        mapped_f = int(round(max(est_u32, float(orig_f) * 0.75)))
                    elif ali_c >= 12 and w[-1] in "了吧吗呢啊的地得" and b_rate >= 0.85:
                        # 书面语料天然低估的 3 字口语语气/助词短语（如 太臭了 ali=15, br=0.94）：温和保留输入法口语先验
                        mapped_f = int(round(max(est_u32, float(orig_f) * 0.78)))
                    elif ali_c >= 10 and b_rate >= 0.45:
                        # 3 字现代语料中低频组合（如 过一会 / 当明星 / 代码行）：
                        blended = (max(est_u32, 1.0) ** 0.35) * (float(max(orig_f, 100)) ** 0.65)
                        mapped_f = int(round(min(max(blended, 155.0), 260.0, float(orig_f))))
                    else:
                        mapped_f = int(round(min(est_u32, 120.0)))

                mapped_f = max(25, min(mapped_f, 4_500_000))
            else:
                # 3~4 字现代语料与 jieba 均无覆盖
                if mod_f > 0:
                    mapped_f = mod_f
                    flags.append("MODERN_ONLY")
                elif orig_f >= 2500:
                    mapped_f = int(round(max(400.0, orig_f * 0.60)))
                    flags.append("ORIG_HIGH_KEEP")
                elif wlen == 4:
                    mapped_f = max(40, int(round(orig_f * 0.45)))
                    flags.append("LONGTAIL_4CHAR")
                else:
                    # 彻底打散 3 字 60~2500 灌水长尾（东门溪/东明相/地魔星/督脉穴/都没醒/丁铭晓/但慢性）
                    mapped_f = max(20, min(int(round(orig_f * 0.08)), 120))
                    demoted += 1
                    flags.append("LONGTAIL_DEMOTED")

            if mod_f > mapped_f:
                applied_mod = mod_f
                if wlen == 2 and w not in BRAND_KEEP_2CHAR:
                    # 现代人工权重不能无条件盖过强语料常用词（避雷 vs 壁垒、搭子 vs 打字、
                    # 吃谷 vs 持股、享界 vs 详解、班味 vs 班委、智谱 vs 质朴）：
                    # 现代词保底权重按独立语料/对齐证据阻尼；但人工词表保底不应被压到 300/400
                    # 的“隐形长尾”里（否则班味/偷感/搭子 这类 2 字新词几乎掉出候选），设 800 下限。
                    evidence_cap = max(300, seg_c * 25 + ali_c * 10)
                    applied_mod = max(min(mod_f, evidence_cap), min(mod_f, 800))
                if applied_mod > mapped_f:
                    mapped_f = applied_mod
                    flags.append("MODERN_FLOOR")
                    if applied_mod < mod_f:
                        flags.append("MODERN_FLOOR_DAMPED")

            # 自适应融合已让 0.6~2x 常态词保持旧库量级，仅对倒挂词替换数值；
            # 不再做全局 ×1.3 缩放，避免 [500/2000/2500/10000/18000] 等绝对频度阈值被整体推过线。
            if wlen == 2:
                mapped_f = min(4_500_000, mapped_f)

            eff_for_log = max(c_eff, mapped_f / max(to_u32_scale, 1e-6), 0.5)
            log_f = math.log(eff_for_log / total_seg_mass)
            f.write(
                f"{w}\t{log_f:.6f}\t{mapped_f}\t{seg_c}\t{sub_c}\t{ali_c}\t{b_rate:.4f}\t{orig_f}\t{','.join(flags)}\n"
            )

    # 5. 现代词表中的“漏网新词”补录：raw cache 是旧词典快照，只含原来已有的词；
    #    人工维护的 modern_cn 中新增词（如 智能体框架/窝囊费）需要追加 TSV 行，
    #    由 --calibrate-dict 注入词典（否则改了 yaml 但增量校准流程根本看不到新词）。
    modern_added = 0
    with open(word_out, "a", encoding="utf-8", newline="\n") as f:
        for w, mod_f in sorted(modern_map.items()):
            if w in seen_words:
                continue
            if any(not ("\u4e00" <= ch <= "\u9fff") and not ch.isascii() for ch in w):
                continue
            mapped_f = max(25, min(int(mod_f), 4_500_000))
            eff_for_log = max(mapped_f / max(to_u32_scale, 1e-6), 0.5)
            log_f = math.log(eff_for_log / total_seg_mass)
            f.write(
                f"{w}\t{log_f:.6f}\t{mapped_f}\t0\t0\t0\t0.0000\t{mapped_f}\tMODERN_PATCH\n"
            )
            modern_added += 1

    print(
        f"[recompute] done in {time.time()-t0:.1f}s | frags={dict(frag_cnt)} total_frags={sum(frag_cnt.values()):,} "
        f"demoted={demoted:,} garbage_nonbasic={garbage_nonbasic} modern_added={modern_added}"
    )

    probes = {
        "大模型", "大明星", "大冒险", "多面性", "动漫展", "动脉血", "大猫熊", "当明星", "但梦想",
        "东门溪", "东明相", "东茗乡", "地魔星", "督脉穴", "都没醒", "店面小", "但某些", "代码行", "但慢性", "多明显",
        "你好小", "你好", "都没", "登录", "我的天", "马太效应", "明天早上", "每天早上", "耐心", "耐心地", "我要", "长按",
    }
    print("\n[recompute] === Key Probe Audit ===")
    with open(word_out, "r", encoding="utf-8") as f:
        next(f)
        for line in f:
            c = line.rstrip("\n").split("\t")
            if c[0] in probes:
                print(
                    f"  {c[0]:6s} orig={int(c[7]):7d} -> cal={int(c[2]):7d} "
                    f"(seg={int(c[3]):6d} ali={int(c[5]):6d} br={float(c[6]):.2f}) [{c[8]}]"
                )


if __name__ == "__main__":
    main()
