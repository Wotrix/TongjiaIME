//! 英文识别、技术缩写、1-Edit 英文纠错与未知串字面兜底通道。
use smallvec::SmallVec;
use std::cmp::Ordering;
use tj_core::{
    Candidate, CandidateSource, EdgeKind, PathEvidence, PathStep, SyllableTable, WordFlags,
};
use tj_dict::TjDict;

/// 常见 2~4 字母技术大写缩写兜底表：
/// 解决词典缺少缩写（如 db -> DB）、被展开成长全称（usb -> Universal Serial Bus）
/// 或因撞车合法弱拼音切分（api -> a'pi）被踹出首屏的问题。
fn builtin_tech_acronym(clean: &str) -> Option<(&'static str, u32)> {
    match clean {
        "api" => Some(("API", 120_000)),
        "usb" => Some(("USB", 120_000)),
        "db" => Some(("DB", 80_000)),
        "sdk" => Some(("SDK", 100_000)),
        "ui" => Some(("UI", 120_000)),
        "ux" => Some(("UX", 70_000)),
        "cli" => Some(("CLI", 80_000)),
        "gui" => Some(("GUI", 80_000)),
        "ide" => Some(("IDE", 80_000)),
        "url" => Some(("URL", 110_000)),
        "uri" => Some(("URI", 60_000)),
        "sql" => Some(("SQL", 110_000)),
        "gpu" => Some(("GPU", 110_000)),
        "cpu" => Some(("CPU", 110_000)),
        "ram" => Some(("RAM", 70_000)),
        "ssd" => Some(("SSD", 90_000)),
        "vpn" => Some(("VPN", 100_000)),
        "ssh" => Some(("SSH", 90_000)),
        "dns" => Some(("DNS", 90_000)),
        "tcp" => Some(("TCP", 80_000)),
        "udp" => Some(("UDP", 80_000)),
        "tls" => Some(("TLS", 70_000)),
        "ssl" => Some(("SSL", 70_000)),
        "jwt" => Some(("JWT", 70_000)),
        "rpc" => Some(("RPC", 70_000)),
        "llm" => Some(("LLM", 90_000)),
        "rag" => Some(("RAG", 70_000)),
        "mcp" => Some(("MCP", 80_000)),
        "ocr" => Some(("OCR", 80_000)),
        "asr" => Some(("ASR", 70_000)),
        "tts" => Some(("TTS", 70_000)),
        "fps" => Some(("FPS", 90_000)),
        "dpi" => Some(("DPI", 80_000)),
        "pdf" => Some(("PDF", 120_000)),
        "gif" => Some(("GIF", 100_000)),
        "png" => Some(("PNG", 100_000)),
        "jpg" => Some(("JPG", 100_000)),
        "svg" => Some(("SVG", 90_000)),
        "csv" => Some(("CSV", 90_000)),
        "xml" => Some(("XML", 90_000)),
        "exe" => Some(("EXE", 90_000)),
        "dll" => Some(("DLL", 90_000)),
        "apk" => Some(("APK", 90_000)),
        "zip" => Some(("ZIP", 90_000)),
        "ios" => Some(("iOS", 110_000)),
        "http" => Some(("HTTP", 110_000)),
        "html" => Some(("HTML", 110_000)),
        "json" => Some(("JSON", 110_000)),
        "yaml" => Some(("YAML", 90_000)),
        "grpc" => Some(("gRPC", 80_000)),
        "wasm" => Some(("WASM", 80_000)),
        "onnx" => Some(("ONNX", 80_000)),
        _ => None,
    }
}

pub(super) fn append_english_candidates(
    clean: &str,
    raw_no_apos: &str,
    dict: &TjDict,
    top_score: f64,
    out: &mut Vec<Candidate>,
) {
    let n = clean.len();
    let starts_with_upper = raw_no_apos
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_uppercase());
    let has_any_upper = raw_no_apos.bytes().any(|b| b.is_ascii_uppercase());

    // 若用户以大写字母开头输入（如 OpenAI / AI / Wotrix / MyApp / Hello / Bzhan）：
    // 检查 Viterbi 是否已拼出「大写英文 + 合法中文词」的混输整句（如 AI写代码、OpenAI怎么用）；
    // 若没有，则优先以用户原大小写或词典精准混输词（如 B站/U盘）作为一等首选，绝不强凑垃圾中文！
    let has_upper_mixed_sentence = starts_with_upper
        && out.iter().any(|c| {
            c.is_full_coverage(n)
                && c.steps.len() >= 2
                && c.steps[0].kind == EdgeKind::English
                && c.steps[1..]
                    .iter()
                    .all(|s| s.kind == EdgeKind::Exact && s.word.chars().all(|ch| !ch.is_ascii()))
                && c.evidence.edits.total_typos() == 0
                && c.evidence.edits.abbrev == 0
        });

    if starts_with_upper {
        let mut upper_hits: Vec<(String, u32, bool)> = Vec::new();
        // 1) 若命中中英混输精确词（如 Bzhan -> B站、Upan -> U盘、Cyuyan -> C语言、Agu -> A股），放进前排
        if let Some(exact) = dict.lookup_english_exact(clean) {
            if exact.display.chars().any(|c| !c.is_ascii()) {
                upper_hits.push((exact.display.to_string(), exact.freq, true));
            }
        }
        // 2) 永远保留用户亲手敲出的原大小写字面串（Wotrix / ChatGPT / OpenAI / Hello / AI）
        if !upper_hits.iter().any(|h| h.0 == raw_no_apos) {
            upper_hits.push((raw_no_apos.to_string(), 300_000, !has_upper_mixed_sentence));
        }
        // 3) 若未构成「大写英文+中文」整句，补充最多 2 个高频英文前缀补全（如 Anthro -> Anthropic、DeepSe -> DeepSeek）
        if !has_upper_mixed_sentence && n >= 3 {
            for p in dict.lookup_english_prefix(clean, 4) {
                if p.display.is_ascii()
                    && !upper_hits.iter().any(|h| h.0.eq_ignore_ascii_case(p.display))
                    && (p.freq >= 5_000 || p.lower.len() <= n + 5)
                {
                    upper_hits.push((p.display.to_string(), p.freq, false));
                    if upper_hits.len() >= 3 {
                        break;
                    }
                }
            }
        }

        // 清理纯由大写英文强凑出的非混输中文碎片，保持候选栏清爽
        if !has_upper_mixed_sentence {
            out.retain(|c| {
                c.source == CandidateSource::English
                    || (c.is_full_coverage(n)
                        && c.steps.len() >= 2
                        && c.steps[0].kind == EdgeKind::English)
            });
        }

        for (idx, (display, freq, promote_top1)) in upper_hits.into_iter().enumerate() {
            // 若 Viterbi 已产生同名低分混拼项（如 B+站），移除旧项并以一等晋升分数重新注入！
            if promote_top1 {
                out.retain(|c| c.text != display);
            } else if out.iter().any(|c| c.text == display) {
                continue;
            }
            let mut ev = PathEvidence::default();
            ev.lex_score = if promote_top1 {
                top_score + 5.0 - idx as f64 * 0.5
            } else {
                top_score + (if has_upper_mixed_sentence { -0.8 } else { 3.5 }) - idx as f64 * 0.5
            };
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: n as u16,
                pinyin: display.clone(),
                word: display.clone(),
                kind: EdgeKind::English,
                freq,
            });
            out.push(Candidate {
                text: display,
                start: 0,
                end: n as u16,
                steps,
                source: CandidateSource::English,
                flags: WordFlags::ENGLISH,
                evidence: ev,
                comment: None,
            });
        }
        return;
    }

    // 句中含大写字母（如 woyongRust / kanOpenAI）：保留完整原串作备选，同时让 Viterbi 混输句（我用Rust）稳居 #1！
    if has_any_upper {
        if !out.iter().any(|c| c.text == raw_no_apos) {
            let mut ev = PathEvidence::default();
            ev.lex_score = top_score - 2.5;
            let mut steps = SmallVec::new();
            steps.push(PathStep {
                start: 0,
                end: n as u16,
                pinyin: raw_no_apos.to_string(),
                word: raw_no_apos.to_string(),
                kind: EdgeKind::English,
                freq: 1000,
            });
            out.push(Candidate {
                text: raw_no_apos.to_string(),
                start: 0,
                end: n as u16,
                steps,
                source: CandidateSource::English,
                flags: WordFlags::ENGLISH,
                evidence: ev,
                comment: None,
            });
        }
        return;
    }

    let top_cn = out.iter().find(|c| {
        c.is_full_coverage(n)
            && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
    });

    let is_valid_py = SyllableTable::global().segment_min_syllables(clean).is_some();
    // 输入是否以合法拼音音节/声母起头（shurf→shu、beijimg→bei 为中文意图；
    // gogle / pyhton / dockre 不是拼音起头，应允许英文纠错通道介入）。
    let starts_pinyin_like = (1..=6).any(|end| {
        end <= clean.len() && SyllableTable::global().is_normal_syllable(&clean[..end])
    }) || (clean.as_bytes().first().is_some_and(|b| {
        b.is_ascii_lowercase() && !matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'v')
    }) && clean.len() > 1
        && SyllableTable::global().segment_min_syllables(&clean[1..]).is_some());
    let jp_top_freq = dict
        .lookup_jianpin(clean, 1)
        .first()
        .map(|h| h.freq)
        .unwrap_or(0);
    let has_strong_jianpin = jp_top_freq >= 15_000;

    let exact_en = dict.lookup_english_exact(clean);
    let strong_ascii_exact_en = n >= 4
        && exact_en
            .is_some_and(|e| e.display.is_ascii() && e.freq >= 30_000);

    // 精确判断当前中文 Top-1 是否真的是「高置信中文意图」：
    // - 含 English 步骤的混拼（如 Git+湖、Java+三朝日）不视为纯中文意图；
    // - 单个干净纯中文词典词（如 华为 / 小米 / 百度 / 和 / 么 / 安 / 满）=> true
    // - 零错拼的单步纯中文词典混拼/简拼整词（如 meish->没事、bangw->帮我、chongq->重庆、sd->是的）=> true
    // - 有真实语料共现的干净纯中文词组/短句（如 women / nihao / dajia）=> true
    // - 孤立单字零共现硬拼（如 openai -> 哦+喷+爱、opena -> 哦+喷+啊）或多步零共现硬凑（如 emoji -> 恶魔+及 lm=-19.57）=> false!
    let has_top3_high_freq_mixed_cn = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
                && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
        })
        .take(3)
        .any(|c| {
            c.steps.len() == 1
                && c.evidence.edits.total_typos() == 0
                && c.steps[0].freq >= 5_000
        });

    let top_cn_is_genuine = match top_cn {
        None => false,
        Some(c) => {
            let has_english_step = c.steps.iter().any(|s| s.kind == EdgeKind::English);
            if has_english_step {
                false
            } else {
                let first_freq = c.steps.first().map(|s| s.freq).unwrap_or(0);
                if c.evidence.edits.is_clean() {
                    if c.steps.len() == 1 {
                        true
                    } else {
                        let total_chars = c.text.chars().count().max(1) as f64;
                        let avg_lm = c.evidence.lm_score / total_chars;
                        let all_single_chars = c.steps.iter().all(|s| s.word.chars().count() == 1);
                        let zero_colloc = avg_lm <= -6.2;
                        let forced_multi_vs_high_en = strong_ascii_exact_en && avg_lm <= -5.8;
                        !(all_single_chars && zero_colloc) && !forced_multi_vs_high_en
                    }
                } else {
                    (c.steps.len() == 1
                        && c.evidence.edits.total_typos() == 0
                        && first_freq >= 1_500)
                        || has_top3_high_freq_mixed_cn
                        || (has_strong_jianpin && c.evidence.edits.total_typos() == 0)
                        || (c.steps.len() == 2
                            && c.evidence.edits.total_typos() == 0
                            && c.evidence.edits.incomplete_tail == 0
                            && (c.evidence.lm_score / (c.text.chars().count().max(1) as f64)) > -4.2
                            && c.steps.iter().all(|s| s.freq >= 3_000))
                        || (c.steps.len() == 1
                            && c.evidence.edits.total_edits() <= 1
                            && first_freq >= 100_000)
                }
            }
        }
    };

    // (display, freq, is_exact, is_fuzzy_correction, is_prefix_top)
    let mut hits: Vec<(String, u32, bool, bool, bool)> = Vec::new();
    let tech_acronym = builtin_tech_acronym(clean);
    if let Some((acro, acro_freq)) = tech_acronym {
        hits.push((acro.to_string(), acro_freq, true, false, false));
    }
    if let Some(exact) = exact_en {
        let is_cn_en_mix = exact.display.chars().any(|c| !c.is_ascii());
        let has_upper = exact.display.chars().any(|c| c.is_ascii_uppercase());
        // 中文意图明确时（如 dans->但是、beij->北京、women->我们），严格过滤冷门/低频外语精确词，
        // 仅放行中英混输词（B站/U盘）或真正高频常见英文（如 bug/sql/api/ok/AI/App），避免正常打中文混进杂词！
        let allow_exact = if !top_cn_is_genuine {
            true
        } else if is_cn_en_mix {
            true
        } else if is_valid_py {
            // 合法全拼（如 ai/he/me/man/can）：仅放行极高频或显式品牌大写英文词
            exact.freq >= 30_000 || (has_upper && exact.freq >= 5_000)
        } else {
            // 非合法全拼但命中强中文半拼/简拼（如 dans->但是、bug->不过、sql->失去了）：
            // - 2~3 字母常见精确英文词（bug/sql/ok/app/api/pdf/git）放行 1 个；
            // - 4+ 字母半拼严控门槛，排除法语/冷门词（如 dans），只放行真正高频或品牌大写英文词！
            if n <= 3 {
                exact.freq >= 500 || (has_upper && exact.freq >= 3_000)
            } else {
                exact.freq >= 10_000 || (has_upper && exact.freq >= 2_000)
            }
        };
        if allow_exact && !hits.iter().any(|h| h.0.eq_ignore_ascii_case(exact.display)) {
            // 若命中了大写技术缩写兜底（如 usb -> USB），主词典全称（Universal Serial Bus）降为次要备选
            let keep_as_exact = tech_acronym.is_none() || exact.display.len() <= n + 4;
            hits.push((exact.display.to_string(), exact.freq, keep_as_exact, false, false));
            // 5+ 字母非中文意图的高置信纯 ASCII 品牌大写词（如 ChatGPT/OpenAI/GitHub/Docker/Codex），
            // 在 #2 稳定保留用户原样小写备选，避免想打小写时无路可选。
            // 即使字母串碰巧可切分为合法拼音（如 openai -> o'pen'ai），只要无真实中文意图且品牌词频 >= 100_000 同样保留。
            if !top_cn_is_genuine
                && !is_cn_en_mix
                && n >= 5
                && exact.display.is_ascii()
                && exact.display != clean
                && ((!is_valid_py && exact.freq >= 5_000)
                    || (is_valid_py && exact.freq >= 100_000))
                && !hits.iter().any(|h| h.0 == clean)
            {
                hits.push((clean.to_string(), exact.freq / 2, false, false, false));
            }
        }
    }
    let mut prefix_hits = Vec::new();
    // 中文意图明确时，严禁注入任何英文前缀联想（彻底消灭 dans/beij/shij/pengy 等中文输入刷出一堆英文前缀！）
    if clean.len() >= 3 && !top_cn_is_genuine {
        for p in dict.lookup_english_prefix(clean, 24) {
            if !hits.iter().any(|h| h.0.eq_ignore_ascii_case(p.display)) {
                prefix_hits.push((p.display.to_string(), p.freq, p.lower.len()));
            }
        }
        // 按「词频对数 - 额外长度惩罚」综合排序：既保证高词频品牌词置顶，也让 thanks(+1)/thankful(+3) 排在 thankfulness(+7) 前面！
        prefix_hits.sort_by(|a, b| {
            let ea = a.2.saturating_sub(n) as f64;
            let eb = b.2.saturating_sub(n) as f64;
            let sa = (a.1 as f64 + 10.0).ln() - ea * 1.45;
            let sb = (b.1 as f64 + 10.0).ln() - eb * 1.45;
            sb.partial_cmp(&sa)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.2.cmp(&b.2))
        });
    }

    // 检查中文是否已给出单步 1-Edit 合法中文词（如 beijimg->北京、quxiamg->取向），避免被英文前缀/纠错劫持
    let top_cn_is_single_word_typo = starts_pinyin_like
        && top_cn.is_some_and(|c| {
            c.steps.len() == 1
                && c.evidence.edits.total_edits() <= 1
                && c.steps[0].freq >= 2_000
        });

    // 高置信英文前缀一等通道：
    // 用户正在打英文词中途（如 deepsee->DeepSeek、anthrop->Anthropic、opena->OpenAI、pytho->Python、
    // githu->GitHub、docke->Docker、googl->Google、windo->Windows、typescri->TypeScript、playwri->Playwright），
    // 只要精确英文未命中、无真实中文意图、且前缀命中高质量纯英文词（n >= 4），直接将最优英文前缀晋升 #1！
    // 同时跳过 1-Edit 英文纠错（防 googl 错纠成 gogol、windo 错纠成 wino）！
    let has_strong_en_prefix = exact_en.is_none()
        && !top_cn_is_genuine
        && !top_cn_is_single_word_typo
        && n >= 4
        && prefix_hits.first().is_some_and(|(disp, freq, full_len)| {
            disp.is_ascii()
                && (!is_valid_py || *freq >= 200_000)
                && (*freq >= 10_000 || (*full_len <= n + 4 && *freq >= 500))
        });

    if has_strong_en_prefix {
        // 最多给 2 个最匹配的高置信前缀（保持清爽，不刷屏）
        for (i, (disp, freq, _)) in prefix_hits.into_iter().take(2).enumerate() {
            hits.push((disp, freq, false, false, i == 0));
        }
        // 附上当前未打完的原英文串作为备选（方便直接回车/选字上屏），绝不强凑伪中文！
        if !hits.iter().any(|h| h.0.eq_ignore_ascii_case(clean)) {
            hits.push((clean.to_string(), 100, false, false, false));
        }
    } else if !top_cn_is_genuine && !top_cn_is_single_word_typo {
        // 非中文意图但未走强前缀通道（例如已命中精确英文词如 thank/docker/python，或 3 字母前缀如 pyt/git）：
        // 若已命中精确纯英文词，按词频优先补最多 3 个常用派生/关联英文词（如 thank -> thanks / thankful / thankless）；
        // 否则（短前缀）克制补最多 1 个高频合理长度的英文前缀。
        if exact_en.is_some() && !is_valid_py {
            for (disp, freq, _full_len) in prefix_hits
                .into_iter()
                .filter(|(disp, freq, full_len)| {
                    disp.is_ascii() && *freq >= 200 && *full_len <= n + 8
                })
                .take(3)
            {
                hits.push((disp, freq, false, false, false));
            }
        } else {
            for (disp, freq, _full_len) in prefix_hits
                .into_iter()
                .filter(|(_, freq, full_len)| *freq >= 5_000 && *full_len <= n + 6)
                .take(1)
            {
                hits.push((disp, freq, false, false, false));
            }
        }
    }

    // 代码/CLI 双段英文复合标识识别（放在强英文前缀之后，防止 javascrip 被错拆成 java+scrip 压掉 JavaScript）：
    // 非合法拼音且无真实纯中文意图、无强英文前缀时，若整串恰好由两个非拼音词典英文词无缝拼接而成
    // （如 usestate=use+state、cargotest=cargo+test、gitpush=git+push），
    // 直接将原串作为精确英文推出，由过滤层规则 A 彻底清掉「uses他特 / Cargo特殊提 / Git朴实」等碎片混搭。
    if hits.is_empty()
        && exact_en.is_none()
        && tech_acronym.is_none()
        && !has_strong_en_prefix
        && !is_valid_py
        && !top_cn_is_genuine
        && !top_cn_is_single_word_typo
        && n >= 6
    {
        let syl_tbl = SyllableTable::global();
        let compound_display = (3..=n - 3).find_map(|split| {
            let left = &clean[..split];
            let right = &clean[split..];
            if syl_tbl.segment_min_syllables(left).is_some()
                || syl_tbl.segment_min_syllables(right).is_some()
            {
                return None;
            }
            let l = dict
                .lookup_english_exact(left)
                .filter(|e| e.display.is_ascii() && e.freq >= 500)?;
            let r = dict
                .lookup_english_exact(right)
                .filter(|e| e.display.is_ascii() && e.freq >= 500)?;
            Some(format!("{}{}", l.display, r.display))
        });
        if let Some(disp) = compound_display {
            hits.push((disp.clone(), 10_000, true, false, false));
            if disp != clean {
                hits.push((clean.to_string(), 100, false, false, false));
            }
        }
    }

    // 英文词头 + 技术后缀。后缀即使能读成拼音（如 data），
    // 也不能仅凭低频短语或拆字就把完整标识符挤出候选。
    if hits.is_empty() && exact_en.is_none() && !is_valid_py && n >= 6
        && top_cn.is_some_and(|c| {
            let Some(first) = c.steps.first() else { return false };
            let split = first.end as usize;
            first.kind == EdgeKind::English && split >= 3
                && first.word.eq_ignore_ascii_case(&clean[..split])
                && matches!(&clean[split..], "fmt" | "runtime" | "data" | "config" | "utils" | "tools" | "sdk" | "cli")
                && c.steps[1..].iter().all(|s| s.kind != EdgeKind::Exact || s.freq < 5000 || s.word.chars().count() == 1)
                && c.evidence.personal_delta <= 0.0
        })
    {
        hits.push((clean.to_owned(), 10_000, true, false, false));
    }

    // 英文 1-Edit Damerau-Levenshtein 纠错通道（< 0.1ms）：
    // 仅在精确英文未命中 且 无高置信英文前缀匹配 且 非真实中文意图时触发（如 orcal->Oracle、pyhton->Python、gihub->GitHub、dockre->Docker）
    // 同时避免高共现高频中文混拼/1-typo 词组（如 shurf -> 输入法 lm=-6.55 lex=-4.42）被英文 1-Edit 纠错（surf）劫持！
    let top_cn_is_high_colloc = starts_pinyin_like
        && top_cn.is_some_and(|c| {
            !c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && c.steps.len() <= 2
                && c.evidence.edits.total_typos() <= 1
                && c.evidence.edit_penalty >= -7.0
                && c.evidence.lm_score >= -12.5
                && c.evidence.lex_score > -5.5
        });
    // 打字中途保护：若前 n-1 字符是高频中文词（如 women -> 我们）且末尾是单字母汉语声母（如 woment / womenm），
    // 且中文已能零错覆盖全串（如 我们太 / 我们谈 / 我们吗），绝不让英文 1-Edit 删尾声母把中文输入劫持成英文词（women）！
    let is_cn_phrase_plus_tail_initial = n >= 4
        && clean
            .as_bytes()
            .last()
            .is_some_and(|&b| matches!(b, b'b'..=b'd' | b'f'..=b'h' | b'j'..=b'n' | b'p'..=b't' | b'w'..=b'z'))
        && top_cn.is_some_and(|c| {
            !c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && c.evidence.edits.total_typos() == 0
        })
        && dict
            .lookup_phrase(&clean[..n - 1], 1)
            .first()
            .is_some_and(|h| h.freq >= 10_000);
    // 若中文侧前排已有零错单步中文词（如 bgang -> 宝钢、带上下文 shurf -> 输入法），
    // 绝不进入英文 1-Edit 纠错劫持中文混拼！
    let top_cn_is_clean_single_cn = top_cn.is_some_and(|c| {
        c.steps.len() == 1
            && c.evidence.edits.total_typos() == 0
            && !c.steps[0].word.is_ascii()
    }) || out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
        })
        .take(3)
        .any(|c| {
            c.steps.len() == 1
                && c.evidence.edits.total_typos() == 0
                && !c.steps[0].word.is_ascii()
                && c.steps[0].freq >= 1_500
        });
    let mut fuzzy_promoted = false;
    if hits.is_empty()
        && exact_en.is_none()
        && tech_acronym.is_none()
        && !has_strong_en_prefix
        && !is_valid_py
        && !top_cn_is_genuine
        && !top_cn_is_clean_single_cn
        && !top_cn_is_single_word_typo
        && !top_cn_is_high_colloc
        && !is_cn_phrase_plus_tail_initial
        && (4..=16).contains(&n)
    {
        let fuzzy_hits = lookup_english_fuzzy(clean, dict);
        if !fuzzy_hits.is_empty() {
            fuzzy_promoted = true;
            // 仅当 1-edit 英文纠错命中高频常见英文词（freq >= 10_000）、
            // 首字母大写品牌专名词（如 Chrome freq=5097，freq >= 3_000）
            // 或明显的连敲重复字母删键（如 thann -> than）时才置于 #1；
            // 若仅命中低频冷门小写词（如 cyime -> chime），优先保留用户原样精确输入（cyime）在 #1，纠错词退居 #2！
            let is_dup_del = fuzzy_hits[0].0.len() + 1 == clean.len()
                && clean.as_bytes().windows(2).enumerate().any(|(i, w)| {
                    w[0] == w[1]
                        && clean[..i].eq_ignore_ascii_case(&fuzzy_hits[0].0[..i])
                        && clean[i + 1..].eq_ignore_ascii_case(&fuzzy_hits[0].0[i..])
                });
            let has_brand_upper = fuzzy_hits[0]
                .0
                .bytes()
                .any(|b| b.is_ascii_uppercase());
            let top_fuzzy_strong = fuzzy_hits[0].1 >= 10_000
                || (has_brand_upper && fuzzy_hits[0].1 >= 3_000)
                || is_dup_del;
            if !top_fuzzy_strong {
                hits.push((clean.to_string(), 100, true, false, false));
            }
            for (disp, freq) in fuzzy_hits {
                if !hits.iter().any(|h| h.0.eq_ignore_ascii_case(&disp)) {
                    hits.push((disp, freq, top_fuzzy_strong, true, false));
                }
            }
            if top_fuzzy_strong && !hits.iter().any(|h| h.0.eq_ignore_ascii_case(clean)) {
                hits.push((clean.to_string(), 100, false, false, false));
            }
        }
    }

    // 终极防乱码兜底：若输入非合法拼音、无高置信中文意图、无精确/前缀/纠错英文命中，
    // 且现有中文候选全是多步硬凑低共现垃圾句（如 deepseex / tjdict / myfuncx / foobarbaz），
    // 直接把原英文串作为 #1 字面英文推出，触发英文净场清掉所有胡拼中文垃圾！
    // 注意：绝不影响 steps.len() == 1 的词典长简拼（jjfjj/brysj/bzdwsm/jjsjj）与低编辑真词！
    let top_cn_is_multi_step_garbage = top_cn.is_some_and(|c| {
        let total_chars = c.text.chars().count().max(1) as f64;
        let avg_lm = c.evidence.lm_score / total_chars;
        let abbrevs = c.evidence.edits.abbrev + c.evidence.edits.zh_ch_sh_abbrev;
        (c.steps.len() >= 3 && c.evidence.edits.total_edits() >= 1 && avg_lm <= -5.8)
            || (c.steps.len() >= 3 && abbrevs >= 4 && avg_lm <= -2.0)
            || (c.steps.len() >= 2 && c.evidence.edits.total_edits() >= 3 && avg_lm <= -5.2)
            || (c.steps.len() >= 2 && c.evidence.edits.total_typos() >= 1 && abbrevs >= 2)
            || (c.steps.len() >= 2
                && !clean.starts_with('u')
                && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && abbrevs >= 1
                && c.evidence.edits.incomplete_tail >= 1
                && avg_lm <= -3.4)
            || (c.steps.len() >= 2 && abbrevs >= 4 && avg_lm <= -4.8)
    });
    let top_cn_is_mixed_cn_en = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
        })
        .take(3)
        .any(|c| {
            let abbrevs = c.evidence.edits.abbrev + c.evidence.edits.zh_ch_sh_abbrev;
            c.steps.len() >= 2
                && c.evidence.edits.total_typos() == 0
                && c.evidence.edit_penalty > -9.5
                && c.steps.iter().any(|s| s.kind == EdgeKind::English)
                && c.steps.iter().any(|s| {
                    s.kind != EdgeKind::English && s.word.chars().any(|ch| !ch.is_ascii())
                })
                && (c.steps.len() == 2 || abbrevs == 0)
        });
    // 若前排全覆盖纯中文候选中已存在零错拼高共现的 1~2 步合法中文短句
    // （如 zuohlm->做好了吗、xiewlm->写完了吗、kanwlm->看完了吗、xiablm->下班了吗），
    // 或存在显著个人词库学习且非低共现的零错路径，绝不允许将其误判为英文乱码并清空中文候选！
    let has_coherent_cn_phrase = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && c.evidence.edits.total_typos() == 0
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
                && !c.steps.iter().any(|s| s.kind == EdgeKind::English)
        })
        .take(12)
        .any(|c| {
            let total_chars = c.text.chars().count().max(1) as f64;
            let avg_lm = c.evidence.lm_score / total_chars;
            let is_exact_head_plus_pure_abbrev = c.steps.len() >= 2
                && c.steps.len() <= 3
                && c.evidence.edits.incomplete_tail == 0
                && c.steps[0].kind == EdgeKind::Exact
                && c.steps[0].word.chars().count() >= 2
                && c.steps[0].freq >= 10_000
                && c.steps[1..].iter().all(|s| s.kind.is_abbrev() && s.freq >= 300)
                && avg_lm > -4.8;
            (c.steps.len() <= 2
                && avg_lm > -3.1
                && c.steps.iter().all(|s| s.freq >= 2_000))
                || is_exact_head_plus_pure_abbrev
                || (c.evidence.personal_delta >= 2.0 && avg_lm > -4.0)
        });
    if hits.is_empty()
        && !is_valid_py
        && !top_cn_is_genuine
        && !top_cn_is_single_word_typo
        && !top_cn_is_mixed_cn_en
        && !has_coherent_cn_phrase
        && (top_cn.is_none() || top_cn_is_multi_step_garbage)
        && n >= 4
    {
        hits.push((clean.to_string(), 100, true, false, false));
    }

    if hits.is_empty() {
        return;
    }

    let top_cn_is_clean_exact_word = top_cn.is_some_and(|c| {
        c.evidence.edits.is_clean() && c.steps.len() == 1 && c.steps[0].freq >= 10_000
    });

    // 修正分数底线：覆盖全部全覆盖中文候选（包含半拼/简拼，不限于 is_clean()），
    // 防止 dans/xig/beij 等半拼输入因无 is_clean() 候选导致 min_cn_score 退化为 top_score、让未晋升英文插队前排！
    let mut full_cn_scores: Vec<f64> = out
        .iter()
        .filter(|c| {
            c.is_full_coverage(n)
                && !matches!(c.source, CandidateSource::English | CandidateSource::Special)
        })
        .map(|c| c.score())
        .collect();
    full_cn_scores.sort_by(|a, b| b.total_cmp(a));
    let min_cn_score = full_cn_scores
        .iter()
        .take(6)
        .copied()
        .fold(top_score, f64::min);

    for (idx, (display, freq, is_exact, is_fuzzy, is_prefix_top)) in hits.into_iter().enumerate() {
        let mut ev = PathEvidence::default();
        if is_fuzzy {
            ev.edits.typo_sub = 1;
        }
        // 是否为雾凇中英混输词（如 B站 / U盘 / T恤 / C语言 / X光 / A股 / K歌 / QQ群 / IP地址）
        let is_cn_en_mix = display.chars().any(|c| !c.is_ascii());
        // 英文 & 中英混输一等晋升策略：
        // 1) 内置中英混合词（如 B站/T恤/U盘/X光/C罗/大V/B超/C语言/A股/K歌）：
        //    只要用户完整打对混合词编码，无论是否开启简拼/模糊音，只要中文侧无「零编辑完整高频整词」，一律优先排 #1！
        // 2) 非真实中文意图时：
        //    - 高置信英文前缀补全（deepsee->DeepSeek、anthrop->Anthropic、pytho->Python）直接晋升 #1；
        //    - 4+ 字母精确英文词或 1-Edit 英文纠错词直接晋升 #1；
        //    - 2~3 字母非拼音且非高频简拼英文词（or/of/on/os/ok/no/hi/api/git/app）直接晋升 #1！
        // 3) 高频中文词/简拼冲突（sql->失去了、bug->不过）：中文稳居 #1，精确英文词自动晋升 #2！
        let is_tech_acro_hit = tech_acronym.is_some_and(|(a, _)| a == display);
        // 2 字母中英混输词（如 aq -> 阿Q）当中文侧已有高频简拼整词（如 安全 f=21万）时不再霸占 #1，退居 #2；
        // 3+ 字母完整编码混输词（bzhan->B站 / upan->U盘 / txu->T恤 / cluo->C罗）保持一等 #1。
        let allow_cn_en_top1 = is_cn_en_mix
            && !top_cn_is_clean_exact_word
            && !(n == 2 && has_strong_jianpin);
        let promote_top1 = is_prefix_top
            || (is_tech_acro_hit && !top_cn_is_genuine)
            || (is_exact && allow_cn_en_top1)
            || (is_exact
                && !top_cn_is_genuine
                && (is_cn_en_mix
                    || (n >= 4
                        && (!is_valid_py
                            || freq >= 500
                            || display.chars().any(|c| c.is_ascii_uppercase())))
                    || (!is_valid_py && n == 3 && !has_strong_jianpin && freq >= 100)
                    || (!is_valid_py && n == 2 && !has_strong_jianpin && freq >= 100)));
        // 2 字母纯英文缩写（非中英混输词）在高频中文简拼冲突下仅放行超高频/内置技术缩写插队 #2，
        // 避免冷门 2 字母缩写抢占中文 #2 黄金槽位。
        let allow_short_en_top2 = n >= 3 || is_cn_en_mix || is_tech_acro_hit || freq >= 50_000;
        let is_exact_lower_alt = !top_cn_is_genuine
            && !is_valid_py
            && n >= 5
            && idx == 1
            && display == clean
            && exact_en.is_some_and(|e| e.display.is_ascii() && e.display != clean && e.freq >= 5_000);
        let promote_top2 = (has_strong_en_prefix && idx > 0)
            || is_exact_lower_alt
            || (is_tech_acro_hit && top_cn_is_genuine)
            || (is_exact && (!is_valid_py || is_cn_en_mix) && top_cn_is_genuine && n >= 2 && allow_short_en_top2)
            || (fuzzy_promoted && idx == 1);

        ev.lex_score = if promote_top1 {
            top_score + 4.0 - idx as f64 * 0.5
        } else if promote_top2 {
            top_score + (if has_strong_en_prefix || is_exact_lower_alt { 3.5 } else { -0.15 }) - idx as f64 * 0.5
        } else {
            min_cn_score - 2.0 - idx as f64 * 0.5
        };
        let mut steps = SmallVec::new();
        steps.push(PathStep {
            start: 0,
            end: n as u16,
            pinyin: display.clone(),
            word: display.clone(),
            kind: EdgeKind::English,
            freq,
        });
        out.push(Candidate {
            text: display,
            start: 0,
            end: n as u16,
            steps,
            source: CandidateSource::English,
            flags: WordFlags::ENGLISH,
            evidence: ev,
            comment: None,
        });
    }
    // 5+ 字母非拼音精确纯英文词（如 chatgpt/openai/github/docker）已独占输入意图，
    // 清除末尾残余的首音节中文单字噪音（如 chatgpt -> 查/差），保留纯英文候选整洁。
    if !top_cn_is_genuine
        && !is_valid_py
        && n >= 5
        && exact_en.is_some_and(|e| e.display.is_ascii() && e.freq >= 5_000)
    {
        out.retain(|c| !(c.source == CandidateSource::SingleChar && !c.is_full_coverage(n)));
    }
}

/// 英文 1-Edit Damerau-Levenshtein 纠错（Swap / Swap+Prefix / Del / NeighborSub / Ins）
fn lookup_english_fuzzy(clean: &str, dict: &TjDict) -> Vec<(String, u32)> {
    let bytes = clean.as_bytes();
    let n = bytes.len();
    // (display, freq, priority_penalty)
    let mut cands: Vec<(String, u32, f64)> = Vec::new();
    let mut push_cand = |display: &str, freq: u32, pen: f64| {
        if let Some(existing) = cands.iter_mut().find(|c| c.0.eq_ignore_ascii_case(display)) {
            if pen < existing.2 || (pen == existing.2 && freq > existing.1) {
                existing.1 = freq;
                existing.2 = pen;
            }
        } else {
            cands.push((display.to_string(), freq, pen));
        }
    };

    let mut buf = bytes.to_vec();

    // 1. 相邻字符换位 Swap（如 pyhton->Python、dockre->Docker、windwos->Windows）
    //    以及 5+ 字母换位后 1~2 字节前缀补全（如 orcal -> swap al -> oracl -> Oracle！）
    for i in 0..n.saturating_sub(1) {
        if buf[i] == buf[i + 1] {
            continue;
        }
        buf.swap(i, i + 1);
        if let Ok(s) = std::str::from_utf8(&buf) {
            if let Some(hit) = dict.lookup_english_exact(s) {
                push_cand(hit.display, hit.freq, 0.5);
            } else if n >= 5 {
                for p in dict.lookup_english_prefix(s, 3) {
                    let extra = p.lower.len().saturating_sub(n);
                    if extra >= 1 && extra <= 2 {
                        push_cand(p.display, p.freq, 1.0 + extra as f64 * 0.4);
                    }
                }
            }
        }
        buf.swap(i, i + 1);
    }

    // 2. 删除 1 个多余/重复字母 Del（如 helllo->hello、pytthon->Python、openaii->OpenAI）
    //    严格限制删除首字母（i == 0 非重复时须极高频 >=10_000），避免 thann 误删首字母 t 纠出冷门姓氏 hann！
    let mut del_buf = Vec::with_capacity(n);
    for i in 0..n {
        del_buf.clear();
        del_buf.extend_from_slice(&bytes[..i]);
        del_buf.extend_from_slice(&bytes[i + 1..]);
        if let Ok(s) = std::str::from_utf8(&del_buf) {
            if let Some(hit) = dict.lookup_english_exact(s) {
                let is_dup = (i > 0 && bytes[i] == bytes[i - 1])
                    || (i + 1 < n && bytes[i] == bytes[i + 1]);
                if i == 0 && !is_dup && hit.freq < 10_000 {
                    continue;
                }
                if !is_dup && hit.freq < 300 {
                    continue;
                }
                let cost = if is_dup {
                    0.4
                } else if i == 0 {
                    1.8
                } else {
                    1.1
                };
                push_cand(hit.display, hit.freq, cost);
            }
        }
    }

    // 3. 键盘邻键单字符替换 Sub（如 pythom->Python、githib->GitHub、hellp->hello）
    for i in 0..n {
        let saved = buf[i];
        for cand_b in b'a'..=b'z' {
            if cand_b == saved {
                continue;
            }
            let dist = tj_core::keyboard::key_distance(saved, cand_b);
            if dist > 1.45 {
                continue;
            }
            buf[i] = cand_b;
            if let Ok(s) = std::str::from_utf8(&buf) {
                if let Some(hit) = dict.lookup_english_exact(s) {
                    if hit.freq >= 100 {
                        push_cand(hit.display, hit.freq, 1.0 + dist as f64 * 0.3);
                    }
                }
            }
        }
        buf[i] = saved;
    }

    // 4. 插入 1 个漏打字母 Ins（如 gihub->GitHub、gogle->Google、orcle->Oracle、pyton->Python）
    let mut ins_buf = Vec::with_capacity(n + 1);
    for pos in 0..=n {
        for cand_b in b'a'..=b'z' {
            ins_buf.clear();
            ins_buf.extend_from_slice(&bytes[..pos]);
            ins_buf.push(cand_b);
            ins_buf.extend_from_slice(&bytes[pos..]);
            if let Ok(s) = std::str::from_utf8(&ins_buf) {
                if let Some(hit) = dict.lookup_english_exact(s) {
                    if hit.freq >= 100 {
                        push_cand(hit.display, hit.freq, 1.3);
                    }
                }
            }
        }
    }

    cands.sort_by(|a, b| {
        let sa = (a.1 as f64 + 10.0).ln() - a.2 * 2.5;
        let sb = (b.1 as f64 + 10.0).ln() - b.2 * 2.5;
        sb.partial_cmp(&sa)
            .unwrap_or(Ordering::Equal)
            .then_with(|| b.1.cmp(&a.1))
    });
    cands.into_iter().take(2).map(|(d, f, _)| (d, f)).collect()
}

pub(super) fn make_literal_candidate(raw: &str, n: usize) -> Candidate {
    let mut steps = SmallVec::new();
    steps.push(PathStep {
        start: 0,
        end: n as u16,
        pinyin: raw.to_string(),
        word: raw.to_string(),
        kind: EdgeKind::Literal,
        freq: 1,
    });
    Candidate {
        text: raw.to_string(),
        start: 0,
        end: n as u16,
        steps,
        source: CandidateSource::Special,
        flags: WordFlags::COMMON,
        evidence: PathEvidence::default(),
        comment: None,
    }
}

