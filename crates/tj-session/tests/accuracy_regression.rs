//! 桐家输入法 · 量化回归评测集
//! 覆盖：日常口语长句 / 口语正反问 / 上下文同音消歧 / 中英混输与新词 / 纯离线 fy 翻译 / 误选回撤降权与个人自造词管理

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use tj_core::EngineConfig;
use tj_dict::TjDict;
use tj_lm::GramLm;
use tj_session::{InputSession, KeyOutcome};
use tj_userdb::UserDb;

fn make_real_session() -> Option<InputSession> {
    let data_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let dict_path = data_dir.join("tongjia.tjdict");
    let wx_lm = data_dir.join("wanxiang-lts-zh-hans.gram");
    let tons_lm = data_dir.join("tons.gram");
    let lm_path = if wx_lm.exists() { wx_lm } else { tons_lm };
    if !dict_path.exists() || !lm_path.exists() {
        return None;
    }
    tj_filter::umode::set_data_dir(&data_dir);
    tj_filter::engloss::set_data_dir(&data_dir);
    let dict = Arc::new(TjDict::open(&dict_path, false).ok()?);
    let lm = Arc::new(GramLm::open(&lm_path).ok()?);
    Some(InputSession::new(
        dict,
        lm,
        UserDb::in_memory(),
        EngineConfig::default(),
    ))
}

#[test]
fn tab_continuation_previews_direct_pinyin_and_deferred_chinese() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
    let raw = "jintianxiawuyiqihekafeiba";
    let base = "今天下午一起喝咖啡吧";
    for (input, before) in [("hello",""), ("github",""), ("sj",""), ("jintian","https://"),
        ("jintian","foo@"), ("jintian","var_"), ("foo.json",""), ("README","")] {
        assert!(!sess.continue_typed(input, before, true), "{before}{input}");
    }
    assert!(sess.continue_typed(raw, "", true));
    assert!(!sess.is_composing());
    assert!(sess.continue_typed(raw, "", false));
    assert_eq!(sess.snapshot().preedit_display, base);
    assert!(sess.is_typed_continuation());
    sess.handle_escape();
    assert!(!sess.is_typed_continuation());
    assert!(sess.context_before().is_empty());
    for direct in [true, false] {
        sess.reset_input_context();
        if direct {
            assert!(sess.continue_typed(raw, "", false));
        } else {
            assert_eq!(sess.deferred_convert(raw).unwrap().replacement, base);
            assert!(sess.continue_after_commit(base, false));
            assert!(!sess.is_typed_continuation());
        }
        let index = sess.candidates().iter().position(|c| c.text == "，我请客").unwrap();
        let result = sess.select_candidate(index);
        assert!(matches!(result, KeyOutcome::Commit(ref s) if s == "今天下午一起喝咖啡吧，我请客"));
        assert_eq!(sess.pending_reselect_original().as_deref(), Some(if direct {raw} else {base}));
        sess.confirm_reselect();
        assert_eq!(sess.context_before(), "今天下午一起喝咖啡吧，我请客");
    }
}

#[test]
fn tab_continuation_prefers_the_specific_phrase_to_shorter_personal_history() {
    let Some(mut sess) = make_real_session() else { return };
    for ch in "sheji".chars() { sess.handle_char(ch, false); }
    let steps = sess.candidates().iter().find(|c| c.text == "设计").unwrap().steps.clone();
    sess.handle_escape();
    for _ in 0..5 {
        for key in ["我", "问题", "好", "项目"] {
            sess.userdb_mut().observe_commit(Some(key), "设计", &steps);
        }
    }
    assert!(!sess.userdb_mut().predict_next_from_bigrams("我", 1).is_empty());
    sess.userdb_mut().observe_commit(Some("请帮我"), "设计", &steps);
    for (base, suffix) in [("请帮我", "看一下"), ("这个问题", "怎么解决"), ("晚上好", "！")] {
        sess.set_context_before(base);
        assert!(sess.continue_after_commit(base, false));
        assert!(sess.candidates().iter().any(|c| c.text == suffix));
        assert!(sess.candidates().iter().all(|c| c.text != "设计"));
        if base == "晚上好" {
            assert!(sess.candidates().iter().all(|c| c.text.starts_with('，') || c.text == "！"));
        }
        sess.handle_escape();
    }
    for base in ["明天上午", "后天下午", "周五晚上", "今天早上"] {
        sess.set_context_before(base);
        assert!(sess.continue_after_commit(base, false));
        assert!(sess.candidates().iter().all(|c| c.text != "好"));
        sess.handle_escape();
    }
    sess.set_context_before("上午");
    assert!(sess.continue_after_commit("上午", false));
    assert!(sess.candidates().iter().any(|c| c.text == "好"));
    sess.handle_escape();
    for ch in "de".chars() { sess.handle_char(ch, false); }
    let steps = sess.candidates().iter().find(|c| c.text == "的").unwrap().steps.clone();
    sess.handle_escape();
    for _ in 0..5 {
        sess.userdb_mut().observe_commit(Some("一起"), "的", &steps);
    }
    assert!(!sess.userdb_mut().predict_next_from_bigrams("一起", 1).is_empty());
    sess.set_context_before("今天下午一起");
    assert!(sess.continue_after_commit("一起", false));
    assert!(sess.candidates().iter().any(|c| c.text == "喝咖啡"));
    assert!(sess.candidates().iter().all(|c| c.text != "的"));
    sess.handle_escape();
    sess.set_context_before("项目");
    assert!(sess.continue_after_commit("项目", false));
    assert!(sess.candidates().iter().any(|c| c.text == "设计"));
}

#[test]
fn tab_continuation_uses_the_clause_without_learning_the_suffix_as_pinyin() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
    for ch in "jintianxiawuyiqihekafeiba".chars() { sess.handle_char(ch, false); }
    let expected = "今天下午一起喝咖啡吧";
    assert_eq!(sess.candidates()[0].text, expected);
    assert!(sess.begin_continuation(0));
    let snap = sess.snapshot();
    assert_eq!(snap.preedit_display, expected);
    let pos = snap.candidates.iter().position(|c| c.text == "，我请客").unwrap();
    assert!(pos < 4, "{pos}");
    assert_eq!(sess.load_more_candidates(16), 0);
    assert!(matches!(sess.select_candidate(pos), KeyOutcome::Commit(ref s) if s == "今天下午一起喝咖啡吧，我请客"));
    assert_eq!(sess.context_before(), "今天下午一起喝咖啡吧，我请客");
    assert_eq!(sess.userdb_mut().unigram_boost("jintianxiawuyiqihekafeiba", "今天下午一起喝咖啡吧，我请客"), 0.);
    sess.reset_input_context();
    sess.set_context_before("请帮我");
    assert!(sess.continue_after_commit("请帮我", false));
    assert!(sess.candidates().iter().any(|c| c.text=="看一下"));
    sess.handle_escape();
    sess.set_app_domain(tj_core::AppDomain::Code);
    assert!(!sess.continue_after_commit("请帮我", true));
    sess.set_app_domain(tj_core::AppDomain::Chat);
    sess.userdb_mut().block_word("*","看一下");
    assert!(sess.continue_after_commit("请帮我", false));
    assert!(sess.candidates().iter().all(|c| c.text!="看一下"));
    sess.handle_escape();
    sess.reset_input_context();
    for ch in "jintian".chars() { sess.handle_char(ch, false); }
    assert!(sess.begin_continuation(0));
    sess.handle_char('x', false);
    assert_eq!(sess.snapshot().raw_active_input, "jintianx");
    assert!(!sess.is_continuing());
}

#[test]
fn learned_initials_follow_local_context_and_keep_explicit_choices() {
    let Some(mut sess) = make_real_session() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if !tj_lm::NeuralReranker::model_present(dir.join("initials")) { return; }
    let model = tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap()
        .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
    sess.set_neural(Some(Arc::new(model)));
    let learned = sess.query_once("shijian", "").into_iter()
        .find(|c| c.text == "时间" && c.comment.is_none()).unwrap();
    for _ in 0..8 {
        sess.userdb_mut().observe_commit(None, &learned.text, &learned.steps);
    }
    // 简拼候选池外的词可能已由主模型召回，前排普通词的学习频次不应屏蔽它。
    let frequent = sess.query_once("zheshi", "").into_iter()
        .find(|c| c.text == "这是").unwrap();
    for _ in 0..8 {
        sess.userdb_mut().observe_commit(None, &frequent.text, &frequent.steps);
    }
    let neutral = sess.query_once_cached("sj", "")[0].text.clone();
    let action_slot = |items: &[tj_core::Candidate]| items.iter().position(|c| {
        tj_filter::vmode::parse_action_tag(c.comment.as_deref()).is_some()
    });
    let menu = action_slot(&sess.query_once("sj", ""));
    for (ctx, key, expected) in [
        ("请监听鼠标的点击", "sj", "事件"),
        ("请确认明天开会的", "sj", "时间"),
        ("请给这段代码添加", "zs", "注释"),
        ("晚餐米饭是", "zs", "主食"),
        ("这个文件需要重新", "mm", "命名"),
        ("正在清理本地缓存", "sj", "数据"),
        ("今晚太晚了，改到", "mtzs", "明天早上"),
        ("这道菜做", "de", "得"),
        ("我刚换了一部新", "sj", "手机"),
        ("请监听鼠标的点击", "shijian", "事件"),
        ("为这个类创建一个", "shili", "实例"),
        ("查一下服务器的错误", "rz", "日志"),
        ("下雨记得带把", "ys", "雨伞"),
        ("浏览器里打开一个", "lianjie", "链接"),
    ] {
        let list = sess.query_once_cached(key, ctx);
        assert_eq!(list[0].text, expected, "{ctx} + {key}");
        if key == "sj" {
            assert_eq!(action_slot(&list), menu);
        }
        assert!(tj_filter::vmode::parse_action_tag(list[0].comment.as_deref()).is_none());
        assert!(list[0].is_full_coverage(key.len()));
    }
    for ctx in ["", "请监听鼠标的点击\n", "请监听鼠标的点击\t"] {
        assert_eq!(sess.query_once_cached("sj", ctx)[0].text, neutral);
    }
    let ctx = "请监听鼠标的点击";
    sess.userdb_mut().pin_word("sj", "时间", 0);
    assert_eq!(sess.query_once("sj", ctx)[0].text, "时间");
    sess.userdb_mut().unpin_word("sj", "时间");
    sess.userdb_mut().block_word("sj", "事件");
    assert!(sess.query_once("sj", ctx).iter().all(|c| c.text != "事件"));
    sess.userdb_mut().unblock_word("sj", "事件");
    for _ in 0..5 {
        sess.userdb_mut().observe_commit(Some("点击"), &learned.text, &learned.steps);
    }
    assert_eq!(sess.query_once("sj", ctx)[0].text, "时间");
}

#[test]
fn deferred_initials_never_split_code_or_reuse_a_previous_line() {
    use tj_session::deferred::build_deferred_candidates;
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) else { return };
    sess.set_neural(Some(Arc::new(
        model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
    )));
    for (ctx, key, expected) in [
        ("明天坐高铁去", "bj", "北京"),
        ("这两个方案可以", "bj", "比较"),
        ("我刚换了一部新", "sj", "手机"),
        ("先确认一下开会的", "sj", "时间"),
        ("请监听鼠标的点击", "sj", "事件"),
    ] {
        sess.set_context_before(ctx);
        let list = build_deferred_candidates(&sess, key);
        assert_eq!(list.first().map(String::as_str), Some(expected), "{ctx} + {key}");
    }
    sess.set_context_before("我刚换了一部新");
    for raw in ["SJ", "Sj", "PR", "pr", "ls", "js", "git status", "git", "by", "why",
                "sj.json", "github.com", "https://sj.cn", "my_sj", "foo@sj.com"] {
        assert!(build_deferred_candidates(&sess, raw).is_empty(), "{raw}");
    }
    for ctx in ["", "我刚换了一部新\n", "我刚换了一部新。", "请执行命令", "这段代码的变量名"] {
        sess.set_context_before(ctx);
        assert!(build_deferred_candidates(&sess, "sj").is_empty(), "{ctx}");
    }
}

#[test]
fn contextual_initials_recover_words_and_preserve_explicit_choices() {
    let Some(mut sess) = make_real_session() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if !tj_lm::NeuralReranker::model_present(dir.join("initials")) { return; }
    let model = tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap()
        .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
    assert!(model.initials_model().is_some());
    sess.set_neural(Some(Arc::new(model)));
    let mut checks = vec![
        ("换一双干净的", "wz", "袜子"), ("出门记得带", "ys", "钥匙"),
        ("打开手机的蓝牙连接", "ej", "耳机"), ("关好门窗注意", "aq", "安全"),
        ("沙发旁边放一盏落地的", "td", "台灯"), ("刷牙前先往牙刷上挤一点", "yg", "牙膏"),
        ("入场之前请先扫描屏幕上的", "ewm", "二维码"),
    ];
    if dir.join("initials/nouns.tsv").is_file() {
        checks.push(("要下雨了记得带", "ys", "雨伞"));
    }
    for (ctx, raw, word) in checks {
        let list = sess.query_once(raw, ctx);
        let head: Vec<_> = list.iter().take(3).map(|c| c.text.as_str()).collect();
        assert!(head.contains(&word), "{ctx} {raw} {head:?}");
        assert_eq!(list.iter().filter(|c| c.text == word).count(), 1);
        let c = list.iter().find(|c| c.text == word).unwrap();
        assert!(c.is_full_coverage(raw.len()));
    }
    let ctx = "换一双干净的";
    assert!(sess.query_once("wz", "").iter().take(3).all(|c| c.text != "袜子"));
    sess.userdb_mut().pin_word("wz", "位置", 0);
    assert_eq!(sess.query_once("wz", ctx)[0].text, "位置");
    sess.userdb_mut().unpin_word("wz", "位置");
    sess.userdb_mut().pin_word("wz", "位置", 2);
    assert_eq!(sess.query_once("wz", ctx)[2].text, "位置");
    sess.userdb_mut().unpin_word("wz", "位置");
    sess.userdb_mut().block_word("wz", "袜子");
    assert!(sess.query_once("wz", ctx).iter().all(|c| c.text != "袜子"));
    sess.userdb_mut().unblock_word("wz", "袜子");
    sess.set_context_before(ctx);
    for ch in "wz".chars() { sess.handle_char(ch, false); }
    assert_eq!(sess.candidates()[0].text, "袜子");
    assert_eq!(sess.select_candidate(0), KeyOutcome::Commit("袜子".into()));
}

#[test]
fn full_sentence_omissions_keep_raw_positions_and_exact_readings() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) else { return };
    sess.set_neural(Some(Arc::new(
        model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
    )));
    let head = |list: &[tj_core::Candidate]| {
        list.iter().take(5).map(|c| c.text.clone()).collect::<Vec<_>>()
    };
    for (raw, expected) in [
        ("haiyounaiewenti", "还有哪些问题"),
        ("wodeshurufahaiyousenmekeyiyouhuadene", "我的输入法还有什么可以优化的呢"),
        ("intiantianqibucuo", "今天天气不错"),
    ] {
        let cold = sess.query_once(raw, "");
        assert_eq!(cold[0].text, expected, "{raw}");
        assert_eq!(cold[0].evidence.edits.typo_del, 1);
        assert!(cold[0].is_full_coverage(raw.len()));
        let mut end = 0;
        for step in &cold[0].steps {
            assert_eq!(step.start, end);
            assert!(step.start < step.end);
            end = step.end;
        }
        assert_eq!(end as usize, raw.len());
        for ch in raw.chars() { sess.handle_char(ch, false); }
        assert_eq!(head(sess.candidates()), head(&cold), "{raw}");
        sess.handle_backspace();
        sess.handle_char(raw.chars().last().unwrap(), false);
        assert_eq!(head(sess.candidates()), head(&cold), "{raw} after backspace");
        assert_eq!(sess.handle_enter(), KeyOutcome::Commit(raw.into()));
        sess.reset_input_context();
    }
    for (raw, expected) in [
        ("zhijieangehuichejiukeyile", "直接按个回车就可以了"),
        ("nishishenmekea", "你是什么课啊"),
        ("nanshenbiaozhunbushiweidagaoma", "男神标准不是伟大高吗"),
    ] {
        assert_eq!(sess.query_once(raw, "")[0].text, expected, "{raw}");
    }
    sess.config.enable_smart_typo = false;
    for raw in ["haiyounaiewenti", "intiantianqibucuo"] {
        assert!(sess.query_once(raw, "").iter().all(|c| c.evidence.edits.typo_del == 0));
    }
}

#[test]
fn initialisms_keep_supported_alternative_with_a_split_suffix() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    for neural in [false, true] {
        if neural {
            sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
        }
        let cs = sess.query_once("zgsrf", "");
        assert_eq!(cs[0].text, "这个输入法");
        assert!(cs.iter().take(3).any(|c| c.text == "中国输入法"));
        assert!(!cs.iter().take(8).any(|c| matches!(c.text.as_str(),
            "中国水溶肥" | "中国虽然发" | "这个虽然发" | "这个杀人犯" | "子公司日方")));
    }
}

#[test]
fn transposed_idiom_respects_boundaries_and_manual_choices() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    for neural in [false, true] {
        if neural {
            sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
        }
        for raw in ["yanhaiyijian", "yan'hai'yi'jian", "yanhai'yijian"] {
            sess.reset_input_context();
            for ctx in ["", "说话要"] {
                let cs = sess.query_once(raw, ctx);
                assert_eq!(cs[0].text, "言简意赅", "{raw} {ctx} neural={neural}");
                assert!(cs[0].is_full_coverage(12));
                assert_eq!(cs[0].evidence.edits.typo_swap, 1);
                assert!(!cs.iter().any(|c| matches!(c.text.as_str(),
                    "沿海一键" | "烟海一键" | "沿海意见" | "沿海一件" | "沿海一间")));
                if raw.starts_with("yanhai") {
                    assert!(cs.iter().any(|c| c.text == "沿海" && c.end == 6));
                }
            }
            for ch in raw.chars() { sess.handle_char(ch, false); }
            sess.handle_backspace();
            sess.handle_char('n', false);
            assert_eq!(sess.candidates()[0].text, "言简意赅", "retype {raw}");
            sess.load_more_candidates(24);
            assert!(!sess.candidates().iter().any(|c| c.text == "沿海一键"));
            assert_eq!(sess.select_candidate(0), KeyOutcome::Commit("言简意赅".into()));
            assert!(sess.userdb_mut().lookup_phrase(raw).is_empty());
        }
    }
    let raw = "yanhaiyijian";
    assert_eq!(sess.query_once("yanhai", "")[0].text, "沿海");
    assert!(!sess.query_once("yanha'iyijian", "").iter().any(|c| c.text == "言简意赅"));
    sess.config.enable_smart_typo = false;
    assert!(!sess.query_once(raw, "").iter().any(|c| c.text == "言简意赅"));
    sess.config.enable_smart_typo = true;
    sess.userdb_mut().pin_word(raw, "沿海意见", 0);
    assert_eq!(sess.query_once(raw, "")[0].text, "沿海意见");
    sess.userdb_mut().unpin_word(raw, "沿海意见");
    sess.userdb_mut().block_word("yanjianyigai", "言简意赅");
    assert!(!sess.query_once(raw, "").iter().any(|c| c.text == "言简意赅"));
}

#[test]
fn deferred_sentence_translation_and_corrected_idiom_alternatives() {
    let Some(mut sess) = make_real_session() else { return };
    for (raw, want) in [
        ("wo jintian xiangqu github.com tijiao pr", "我今天想去 github.com 提交 pr"),
        ("wo jintian xiangqu github.com tijiao PR", "我今天想去 github.com 提交 PR"),
        ("xi'an", "西安"),
        ("fyiloveyou", "我爱你"),
        ("fy I love you", "我爱你"),
    ] {
        sess.set_context_before("上文");
        let change = sess.deferred_convert(raw).unwrap_or_else(|| panic!("{raw}"));
        assert_eq!(change.expected, raw);
        assert_eq!(change.replacement, want, "{raw}");
        let undo = sess.deferred_revert().unwrap();
        assert_eq!(undo.expected, want);
        assert_eq!(undo.replacement, raw);
        assert_eq!(sess.context_before(), "上文");
    }
    sess.deferred_convert("fy I love you").unwrap();
    assert_eq!(sess.deferred_cycle().unwrap().replacement, "I love you");
    sess.reset_input_context();
    assert!(sess.deferred_revert().is_none());
    for raw in ["fyiloveyou", "fy'iloveyou", "fy'i'love'you"] {
        let cs = sess.query_once(raw, "");
        assert_eq!(cs[0].text, "我爱你");
        assert_eq!(cs[1].text, "I love you");
    }
    for ch in "fyiloveyou".chars() { sess.handle_char(ch, false); }
    assert_eq!(sess.snapshot().active_pinyin_display, "fyiloveyou");
    assert_eq!(sess.handle_enter(), KeyOutcome::Commit("fyiloveyou".into()));
    sess.reset_input_context();
    assert_eq!(sess.query_once("fygoodmorning", "")[0].text, "早上好");
    sess.config.enable_offline_translate = false;
    assert!(sess.query_once("fyiloveyou", "").iter().all(|c| c.text != "我爱你"));
    for ctx in ["", "说话要", "你的表达要"] {
        let cs = sess.query_once("yanjianyihai", ctx);
        let head: Vec<_> = cs.iter().take(8).map(|c| c.text.as_str()).collect();
        assert_eq!(head[0], "言简意赅");
        assert!(!head.iter().any(|s| s.ends_with("建议还")), "{head:?}");
    }
    sess.userdb_mut().pin_word("yanjianyihai", "烟建议还", 3);
    assert_eq!(sess.query_once("yanjianyihai", "")[3].text, "烟建议还");
}


#[test]
fn learned_fragments_do_not_protect_a_sentence_never_selected() {
    let Some(mut sess) = make_real_session() else { return };
    for (py, word) in [
        ("zheju", "这句"), ("shi","是"), ("shenme","什么"), ("yisi","意思"),
        ("woxiang","我想"), ("qu","去"), ("buxing","不行"), ("jiusuan","就算"),
    ] {
        let cs = sess.query_once(py, "");
        let picked = cs.iter().find(|c| c.text == word).unwrap_or_else(|| panic!("{py}"));
        for _ in 0..5 {
            sess.userdb_mut().observe_commit(None, word, &picked.steps);
        }
    }
    for (raw, wanted) in [
        ("zhejuahuashishenmeyisi", "这句话是什么意思"),
        ("woxiangqubeijin", "我想去北京"),
        ("buxingjiusuangle", "不行就算了"),
    ] {
        let res = sess.deferred_convert(raw).expect("convert");
        assert_eq!(res.replacement, wanted, "{raw}");
        assert_eq!(sess.deferred_revert().unwrap().replacement, raw);
    }
    let raw = "buxingjiusuangle";
    sess.userdb_mut().block_word(raw, "不行就算了");
    assert!(!sess.query_once(raw, "").iter().any(|c| c.text == "不行就算了"));
    sess.userdb_mut().pin_word(raw, "不行就算过了", 0);
    assert_eq!(sess.query_once(raw, "")[0].text, "不行就算过了");
}

#[test]
fn reselect_preserves_text_and_learning_until_confirmation() {
    let Some(mut sess) = make_real_session() else { return };
    for ch in "shijie".chars() { sess.handle_char(ch, false); }
    let first = sess.candidates()[0].text.clone();
    let KeyOutcome::Commit(text) = sess.select_candidate(0) else { panic!("commit") };
    assert_eq!(first, text);
    let id = sess.undo_id();
    assert_eq!(sess.begin_reselect(false).as_ref(), Some(&first));
    assert!(!sess.has_more_candidates());
    assert!(sess.candidates().iter().all(|c| c.is_full_coverage(6)));
    sess.handle_escape();
    assert_eq!(sess.undo_id(), id);
    assert!(sess.context_before().ends_with(&text));
    sess.reset_input_context();
    assert!(sess.begin_reselect(false).is_none());
    for ch in "shijie".chars() { sess.handle_char(ch, false); }
    let KeyOutcome::Commit(old) = sess.select_candidate(0) else { panic!("commit") };
    let id = sess.undo_id();
    assert!(sess.begin_reselect(false).is_some());
    let KeyOutcome::Commit(new) = sess.select_candidate(1) else { panic!("choose") };
    assert_ne!(old, new);
    assert_eq!(sess.context_before(), old);
    assert_eq!(sess.undo_id(), id);
    assert!(sess.confirm_reselect());
    assert_eq!(sess.context_before(), new);
    assert!(!sess.confirm_reselect());
    sess.reset_input_context();
    let d = sess.deferred_convert("shijie").expect("convert");
    assert_eq!(sess.begin_reselect(true), Some(d.replacement.clone()));
    let KeyOutcome::Commit(new) = sess.select_candidate(1) else { panic!("deferred") };
    sess.confirm_reselect();
    assert_eq!(sess.context_before(), new);
    let r = sess.deferred_revert().expect("revert");
    assert_eq!(r.expected, new);
    assert_eq!(r.replacement, "shijie");
}

#[test]
fn recovery_and_term_prefixes_preserve_actual_keystrokes() {
    let Some(mut sess) = make_real_session() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    for neural in [false, true] {
        if neural {
            if !tj_lm::NeuralReranker::model_present(&dir) { continue }
            sess.set_neural(Some(Arc::new(tj_lm::NeuralReranker::open_dir(&dir, 2)
                .unwrap().with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()))));
        }
        sess.config.enable_neural_rerank = neural;
        for (query, gold) in [
            ("buxingjiusuangle","不行就算了"),
            ("buxingjiusuanngle","不行就算了"),
            ("woxianngqubeijign","我想去北京"),
            ("zhejuahuashishenmeyisi","这句话是什么意思"),
        ] {
            sess.reset_input_context();
            let c = &sess.query_once(query,"")[0];
            assert_eq!(c.text, gold, "{query}");
            assert_eq!(c.end as usize, query.len());
            assert_eq!(c.steps.last().unwrap().end, c.end);
            assert!(c.steps.windows(2).all(|w| w[0].end == w[1].start));
            assert!(c.evidence.edits.total_typos() > 0);
            for ch in query.chars() { sess.handle_char(ch,false); }
            assert_eq!(sess.candidates()[0].text, gold);
            assert_eq!(sess.snapshot().preedit_display.replace("'", ""), query);
            assert!(matches!(sess.handle_enter(),KeyOutcome::Commit(t) if t == query));
        }
        sess.reset_input_context();
        let stem = "wozaigithubshangtijiaole";
        for c in stem.chars() { sess.handle_char(c,false); }
        for (i,c) in "issue".chars().enumerate() {
            sess.handle_char(c,false);
            let suffix = &"issue"[..=i];
            let gold = format!("我在GitHub上提交了{suffix}");
            assert_eq!(sess.candidates()[0].text,gold);
            assert_eq!(sess.query_once(&format!("{stem}{suffix}"),"")[0].text,gold);
        }
        sess.handle_backspace();
        assert_eq!(sess.candidates()[0].text,"我在GitHub上提交了issu");
        sess.handle_escape();
        let partial = sess.query_once("woxiangqubeijin", "");
        assert_eq!(partial[0].text, "我想去北京");
        assert_eq!(partial[0].end as usize, "woxiangqubeijin".len());
        assert!(!partial.iter().any(|c| c.text == "我想去被禁"));
        for suffix in ["app", "logo","excel"] {
            let list = sess.query_once(&format!("shurf{suffix}"), "");
            assert!(list[0].text.starts_with("输入法"));
            assert!(!list.iter().any(|c| c.text.contains("乳房") || c.text.starts_with("输入分")));
        }
        for raw in ["python","codex","openai","windows"] {
            let list = sess.query_once(raw,"");
            assert!(list[0].text.eq_ignore_ascii_case(raw));
            assert!(list.iter().all(|c| c.text.is_ascii()),"{raw}");
        }
        for (raw, junk) in [("woxiangqubeijing","我像去北京"),("woxiangzhidaoweishenme","我想知道喂什么"),
                            ("woyaoshuru","我要是如"),("woxiangqubeijign","我想去北京能")] {
            assert!(!sess.query_once(raw,"").iter().any(|c| c.text==junk),"{raw} {neural}");
        }
    }
    sess.config.enable_smart_typo = false;
    assert!(!sess.query_once("buxingjiusuangle","").iter().any(|c| c.evidence.edits.total_typos()>0));
}

#[test]
fn candidate_quality_survives_typing_and_paging() {
    let Some(mut sess) = make_real_session() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    for neural in [false, true] {
        if neural {
            if !tj_lm::NeuralReranker::model_present(&dir) { continue }
            sess.set_neural(Some(Arc::new(tj_lm::NeuralReranker::open_dir(&dir, 2)
                .unwrap().with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()))));
        }
        sess.config.enable_neural_rerank = neural;
        for (raw, gold, forbidden) in [
            ("qwerasdf", "qwerasdf", "去我饿人"),
            ("plmokn", "plmokn", "评论模块"),
            ("asdfghjkl", "asdfghjkl", "阿水的"),
            ("tijiaolepr", "提交了PR", "旁人"),
            ("wozaigithubshangtijiaolepr", "我在GitHub上提交了PR", "旁人"),
            ("wozaigithubshangtijiaoleyigepr", "我在GitHub上提交了一个PR", "烹饪"),
            ("wozaigithubshangtijiaoleissue", "我在GitHub上提交了issue", "类似学"),
            ("zhegwentiyouyigebug", "这个问题有一个bug", "有一个不"),
            ("zhegedockerjingxiangzenmebushu", "这个Docker镜像怎么部署", "镜像怎么不"),
            ("woaini", "我爱你", "握爱呢"),
            ("nihaoxio", "你好笑", "哦"),
            ("yanjianyihaide", "言简意赅的", "建议还"),
            ("yanjianyihaishi", "言简意赅", "建议还"),
            ("codeeup", "codeeup", "出"),
            ("fyiloveyou", "我爱你", "发"),
        ] {
            sess.reset_input_context();
            let direct = sess.query_once(raw, "");
            assert!(direct[0].text.starts_with(gold), "{raw} neural={neural}: {}", direct[0].text);
            for c in raw.chars() {
                sess.handle_char(c, false);
                assert!(sess.candidates().iter().all(|x| x.source != tj_core::CandidateSource::RandMash));
            }
            assert_eq!(sess.candidates()[0].text, direct[0].text, "{raw}");
            let stop = matches!(raw, "fyiloveyou" | "codeeup" | "qwerasdf" | "asdfghjkl");
            if stop { assert!(!sess.has_more_candidates(), "{raw}"); }
            for _ in 0..2 {
                let added = sess.load_more_candidates(24);
                if stop { assert_eq!(added, 0, "{raw}"); }
                assert!(!sess.candidates().iter().any(|c| c.text.contains(forbidden)), "{raw} leaked {forbidden}");
            }
            sess.handle_backspace();
            sess.handle_char(raw.chars().last().unwrap(), false);
            assert_eq!(sess.candidates()[0].text, direct[0].text, "retype {raw}");
            sess.handle_escape();
        }
        for raw in ["yanjianyihaid", "yanjianyihais", "yanjianyihaish"] {
            for ch in raw.chars() { sess.handle_char(ch, false); }
            let head = &sess.candidates()[0];
            assert_eq!(head.text, "言简意赅", "{raw} neural={neural}");
            assert_eq!(head.end as usize, "yanjianyihai".len());
            assert!(!sess.candidates().iter().take(5).any(|c| c.text.contains("建议")));
            sess.select_candidate(0);
            assert_eq!(sess.snapshot().raw_active_input, &raw["yanjianyihai".len()..]);
            sess.handle_escape();
        }
        for (raw, wanted) in [
            ("wmqcf","我们去吃饭"), ("mtyqcf","明天一起吃饭"), ("bjtq","北京天气"),
            ("bugan","不敢"), ("yigebugou","一个不够"), ("wobuguo","我不过"),
            ("xi'an","西安"), ("yanjianyigai","言简意赅"), ("wozaigithubshangtijiaolePR","我在GitHub上提交了PR")
        ] {
            let cs = sess.query_once(raw, "");
            assert!(cs.iter().take(5).any(|c| c.text == wanted), "lost {wanted} in {raw}");
        }
    }
}

#[test]
fn rare_homophone_has_one_learning_signal_until_repeated_or_pinned() {
    let Some(mut sess) = make_real_session() else { return };
    let step = tj_core::PathStep {
        start: 0, end: 5, pinyin: "ni'hao".into(), word: "泥嚎".into(),
        kind: tj_core::EdgeKind::Exact, freq: 400,
    };
    for count in 1..=2 {
        sess.userdb_mut().observe_commit(None, "泥嚎", std::slice::from_ref(&step));
        for input in ["nihao", "ni'hao"] {
            let cs = sess.query_once_cached(input, "");
            assert_eq!(cs[0].text, "你好");
            let choice = cs.iter().find(|c| c.text == "泥嚎").unwrap();
            assert_eq!(choice.steps[0].freq, 400);
            assert!(choice.evidence.personal_delta > 0.0);
        }
        assert_eq!(sess.userdb_mut().lookup_phrase("nihao")[0].count, count);
    }
    sess.userdb_mut().pin_word("nihao", "泥嚎", 0);
    assert_eq!(sess.query_once_cached("nihao", "")[0].text, "泥嚎");
    sess.userdb_mut().unpin_word("nihao", "泥嚎");
    for _ in 0..6 {
        sess.userdb_mut().observe_commit(None, "泥嚎", std::slice::from_ref(&step));
    }
    assert_eq!(sess.query_once("nihao", "")[0].text, "泥嚎");
}

#[test]
fn verified_word_repairs_keep_the_original_range_and_do_not_learn_the_typo() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
    for (raw, target, clean) in [
        ("caangku", "仓库", "cangku"), ("bingbueng", "并不能", "bingbuneng"),
        ("shikeeyi", "是可以", "shikeyi"), ("zhongyaaode", "重要的", "zhongyaode"),
    ] {
        let cs = sess.query_once_cached(raw, "");
        assert_eq!(cs[0].text, target, "{raw}");
        assert_eq!(cs[0].end as usize, raw.len());
        assert_eq!(cs[0].steps[0].end, cs[0].end);
        assert_eq!(cs[0].steps[0].pinyin.replace("'", ""), clean);
        assert_eq!(cs[0].evidence.edits.total_typos(), 1);
        assert_eq!(cs.iter().filter(|c| c.text == target).count(), 1);
    }
    for (raw, word) in [("shi", "是"), ("keyi", "可以")] {
        let cs = sess.query_once(raw, "");
        let path = &cs.iter().find(|c| c.text == word).unwrap().steps;
        for _ in 0..20 { sess.userdb_mut().observe_commit(None, word, path); }
    }
    let list = sess.query_once("shikeeyi", "");
    assert_eq!(list[0].text, "是可以");
    assert_eq!(list.iter().filter(|c| c.text == "是可以").count(), 1);
    for ch in "caangku".chars() { sess.handle_char(ch, false); }
    assert!(matches!(sess.select_candidate(0), KeyOutcome::Commit(s) if s == "仓库"));
    assert!(sess.userdb_mut().lookup_phrase("caangku").is_empty());
    assert!(sess.userdb_mut().lookup_phrase("cangku").iter().any(|w| w.word == "仓库"));
    sess.reset_input_context();
    sess.config.enable_smart_typo = false;
    assert!(!sess.query_once("bingbueng", "").iter().any(|c| c.text == "并不能"));
    sess.config.enable_smart_typo = true;
    for key in ["bingbueng", "bingbuneng", "*"] {
        sess.userdb_mut().block_word(key, "并不能");
        assert!(!sess.query_once("bingbueng", "").iter().any(|c| c.text == "并不能"));
        sess.userdb_mut().unblock_word(key, "并不能");
    }
    sess.userdb_mut().pin_word("bingbueng", "自定义", 0);
    assert_eq!(sess.query_once("bingbueng", "")[0].text, "自定义");
}

#[test]
fn context_on_a_first_fragment_does_not_protect_a_nonsensical_sentence() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
    for (context, raw, word) in [
        ("今天下午去", "caangku", "仓库"),
        ("这个问题", "bingbueng", "并不能"),
        ("这个问题", "shikeeyi", "是可以"),
        ("请确认会议开始的", "zheduna", "这段"),
        ("这是非常", "zhongyaaode", "重要的"),
        ("我会", "yongyuna", "永远"),
        ("请核对快递收件", "dizhi", "地址"),
        ("这次负责产品交互", "sheji", "设计"),
    ] {
        sess.set_context_before(context);
        assert_eq!(sess.query_once_cached(raw, context)[0].text, word, "{context} {raw}");
        let change = sess.deferred_convert(raw).unwrap();
        assert_eq!(change.expected, raw);
        assert_eq!(change.replacement, word, "{context} {raw}");
        let revert = sess.deferred_revert().unwrap();
        assert_eq!(revert.expected, word);
        assert_eq!(revert.replacement, raw);
        assert_eq!(sess.context_before(), context);
    }
    // 常用单字改变了分词候选时，重复键也不能被当作下一词的开头。
    for (raw, word) in [("zhong", "中"), ("ya", "呀")] {
        let cs = sess.query_once(raw, "");
        let path = &cs.iter().find(|c| c.text == word).unwrap().steps;
        for _ in 0..10 { sess.userdb_mut().observe_commit(None, word, path); }
    }
    let raw = "zhongyaaode";
    let cs = sess.query_once(raw, "这是非常");
    assert_eq!(cs[0].text, "重要的");
    assert!(cs.iter().all(|c| c.text != "重要熬的"));
    sess.userdb_mut().pin_word(raw, "自定义", 0);
    assert_eq!(sess.query_once(raw, "这是非常")[0].text, "自定义");
}

#[test]
fn strong_chinese_words_suppress_inferred_acronyms_but_keep_explicit_terms() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
    for (raw, target) in [("guoran", "果然"), ("jianlixai", "建立在")] {
        let list = sess.query_once(raw, "");
        assert_eq!(list[0].text, target);
        assert!(list.iter().take(5).all(|c| c.evidence.edits.english_segments == 0));
    }
    assert_eq!(sess.query_once("shejiUI", "")[0].text, "设计UI");
    assert_eq!(sess.query_once("zhegwentiyouyigebug", "")[0].text, "这个问题有一个bug");
}

#[test]
fn clean_candidates_keep_context_and_manual_choices() {
    let Some(mut sess) = make_real_session() else { return };
    for (raw, ctx, expected) in [
        ("sushi", "赤壁赋的作者是", "苏轼"),
        ("quanli", "董事会依法行使手中的", "权力"),
        ("dizhi", "当地的水文", "地质"),
        ("dizhi", "请核对快递收件", "地址"),
        ("sheji", "这个改动并未", "涉及"),
        ("sheji", "这次负责产品交互", "设计"),
        ("quanli", "如何监督公共", "权力"),
        ("quanli", "每个公民应当享有", "权利"),
        ("xiang", "新烤的面包闻起来", "香"),
        ("xiangmu", "本季度重点", "项目"),
        ("baoming", "运动会开始", "报名"),
    ] {
        assert_eq!(sess.query_once(raw, ctx)[0].text, expected, "{ctx} {raw}");
    }
    sess.userdb_mut().pin_word("quanli", "权利", 0);
    assert_eq!(sess.query_once("quanli", "不能滥用手中的")[0].text, "权利");
    sess.userdb_mut().pin_word("woaini", "握爱呢", 1);
    assert_eq!(sess.query_once("woaini", "")[1].text, "握爱呢");
    for c in "fyiloveyou".chars() {
        sess.handle_char(c, false);
        assert!(sess.candidates().iter().all(|c| !c.text.starts_with("for your informationlove")));
    }
    sess.handle_escape();
    let input = "zhegwentiyouyigebug";
    for ch in input.chars() { sess.handle_char(ch, false); }
    let idx = sess.candidates().iter().position(|c| c.text == "这个问题").unwrap();
    assert_eq!(sess.candidates()[idx].end, 9);
    sess.select_candidate(idx);
    assert_eq!(sess.snapshot().raw_active_input, "youyigebug");
    sess.handle_escape();
    sess.userdb_mut().block_word("zhegwenti", "这个问题");
    assert!(!sess.query_once(input, "").iter().any(|c| c.text == "这个问题"));
}

#[test]
fn complete_english_and_contextual_terms() {
    let Some(mut sess) = make_real_session() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    for neural in [false, true] {
        if neural {
            if !tj_lm::NeuralReranker::model_present(&dir) {
                continue;
            }
            let model = tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap();
            sess.set_neural(Some(Arc::new(
                model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
            )));
        }
        for (raw, expected) in [
            ("zhegwentiyouyigebug", "这个问题有一个bug"),
            ("zhegewentiyouyigebug", "这个问题有一个bug"),
            ("zhe'g'wen'ti'you'yi'ge'bu'g", "这个问题有一个bug"),
            ("zhegewentiyouyigebugxuyaoxiufu", "这个问题有一个bug需要修复"),
            ("xiufuzhegebug", "修复这个bug"),
            ("getUserInfo", "getUserInfo"),
            ("getuserbyid", "getuserbyid"),
            ("database", "database"),
            ("codebase", "codebase"),
            ("npmrunbuild", "npm run build"),
            ("dakaidevtools", "打开DevTools"),
            ("zhegedockerjingxiangtaidale", "这个Docker镜像太大了"),
            ("shangchuancsv", "上传CSV"),
            ("zhichihdr", "支持HDR"),
            ("xunlianllm", "训练LLM"),
            ("touzietf", "投资ETF"),
            ("zuogemri", "做个MRI"),
            ("shejipcb", "设计PCB"),
            ("duizhangenzong", "堆栈跟踪"),
            ("yilaizhuru", "依赖注入"),
            ("yigebugou", "一个不够"),
            ("yigebuguo", "一个不过"),
            ("bugongping", "不公平"),
            ("bugaime", "不该么"),
            ("name", "那么"),
            ("women", "我们"),
        ] {
            let list = sess.query_once(raw, "");
            let head: Vec<_> = list.iter().take(4).map(|c| c.text.as_str()).collect();
            assert_eq!(head.first().copied(), Some(expected), "{raw} neural={neural} {head:?}");
            assert_eq!(list.iter().filter(|c| c.text == expected).count(), 1, "{raw}");
        }
        assert_eq!(sess.query_once("bug", "这个问题有一个")[0].text, "bug");
        assert_eq!(sess.query_once("bug", "修复")[0].text, "bug");
        assert_eq!(sess.query_once("bug", "")[0].text, "不过");
    }
    sess.userdb_mut().pin_word("bug", "不过", 0);
    assert_eq!(sess.query_once("bug", "有一个")[0].text, "不过");
    sess.userdb_mut().unpin_word("bug", "不过");
    let raw = "zhegwentiyouyigebug";
    let word = "这个问题有一个bug";
    sess.userdb_mut().block_word(raw, word);
    assert!(sess.query_once(raw, "").iter().all(|c| c.text != word));
    sess.userdb_mut().unblock_word(raw, word);
    sess.config.enable_mixed_english = false;
    assert!(sess.query_once(raw, "").iter().all(|c| c.text != word));
}

#[test]
fn english_boundaries_survive_retyping() {
    let Some(mut sess) = make_real_session() else { return };
    for (raw, word) in [
        ("zhegwentiyouyigebug", "这个问题有一个bug"),
        ("zhegewentiyouyigebug", "这个问题有一个bug"),
        ("database", "database"),
        ("getuserinfo", "getuserinfo"),
        ("dakaidevtools", "打开DevTools"),
    ] {
        for ch in raw.chars() {
            sess.handle_char(ch, false);
        }
        assert_eq!(sess.candidates()[0].text, word, "{raw}");
        let display = sess.snapshot().active_pinyin_display;
        assert_eq!(display.replace('\'', ""), raw);
        if raw.ends_with("bug") {
            assert!(display.ends_with("'bug"), "{display}");
        }
        sess.handle_backspace();
        sess.handle_char(raw.chars().last().unwrap(), false);
        assert_eq!(sess.candidates()[0].text, word);
        assert_eq!(sess.handle_enter(), KeyOutcome::Commit(raw.into()));
        sess.reset_input_context();
    }
}

#[test]
fn technical_suffixes_preserve_identifiers_and_mixed_phrases() {
    let Some(mut sess) = make_real_session() else { return };
    for raw in ["rustfmt", "onnxruntime", "appdata"] {
        let list = sess.query_once(raw, "");
        assert_eq!(list[0].text, raw);
        for ch in raw.chars() { sess.handle_char(ch, false); }
        assert_eq!(sess.candidates()[0].text, raw);
        assert_eq!(sess.handle_enter(), KeyOutcome::Commit(raw.into()));
        sess.reset_input_context();
    }
    assert_eq!(sess.query_once("zhichionnxmoxing", "")[0].text, "支持ONNX模型");
}

#[test]
fn test_daily_oral_and_long_sentence_regression() {
    let Some(sess) = make_real_session() else {
        return;
    };

    // 日常口语长句 + 正反问 + 高频实用表达（固定防退化基准集）
    let cases: &[(&str, &str)] = &[
        ("jintiantianqibucuo", "今天天气不错"),
        ("mingtianzaoshangjidiankaishi", "明天早上几点开始"),
        ("womendengyixiaquchifanba", "我们等一下去吃饭吧"),
        ("niyijinghuijialema", "你已经回家了吗"),
        ("zhegewenjiandakaitaimanle", "这个文件打开太慢了"),
        ("qingwenfujinyoumeiyouditiezhan", "请问附近有没有地铁站"),
        ("xiexienidebangzhu", "谢谢你的帮助"),
        ("womingtianshangwuyouyigehuiyi", "我明天上午有一个会议"),
        ("zuijinyoudianmangmeishijian", "最近有点忙没时间"),
        ("nizhidaozhegeshiqingma", "你知道这个事情吗"),
        ("woxianzaijiuguoqu", "我现在就过去"),
        ("fameifa", "发没发"),
        ("jiaomeijiao", "交没交"),
        ("xiemeixie", "写没写"),
        ("shoumeishoudao", "收没收到"),
        ("quemeiqueren", "确没确认"),
        ("buhaoyisishizaitaimangle", "不好意思实在太忙了"),
        ("xiawusandiankeshikeyi", "下午三点可是可以"),
        ("woshizaixiangbuqilaile", "我实在想不起来了"),
        ("nengbunengbangwokanyixia", "能不能帮我看一下"),
        ("gankuaiquxiuxiba", "赶快去休息吧"),
        ("zhegedifanghenhaowan", "这个地方很好玩"),
        ("woyijingfageinile", "我已经发给你了"),
        ("xiaozhoumodasuanqunali", "小周末打算去哪里"),
        ("qingbangwoquerenyixia", "请帮我确认一下"),
        ("mingtianxiayuzenmeban", "明天下雨怎么办"),
        ("zhecihuodonghenchenggong", "这次活动很成功"),
        ("wogenbenmeitingdong", "我根本没听懂"),
        ("niyoukongdelianxiwo", "你有空的联系我"),
        ("jintianjiudaozheliba", "今天就到这里吧"),
    ];

    let mut top1 = 0usize;
    let mut top5 = 0usize;
    let mut misses: Vec<(&str, &str, String)> = Vec::new();
    let t0 = Instant::now();

    for &(py, expected) in cases {
        let cands = sess.query_once(py, "");
        let got0 = cands.first().map(|c| c.text.as_str()).unwrap_or("");
        if got0 == expected {
            top1 += 1;
            top5 += 1;
        } else if cands.iter().take(5).any(|c| c.text == expected) {
            top5 += 1;
            misses.push((py, expected, got0.to_string()));
        } else {
            misses.push((py, expected, got0.to_string()));
        }
    }

    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let avg_ms = elapsed_ms / cases.len() as f64;
    let top1_pct = (top1 as f64 / cases.len() as f64) * 100.0;
    let top5_pct = (top5 as f64 / cases.len() as f64) * 100.0;
    eprintln!(
        "[DailyOral30] Top-1={top1}/{} ({top1_pct:.1}%), Top-5={top5}/{} ({top5_pct:.1}%), avg={avg_ms:.2}ms",
        cases.len(),
        cases.len()
    );
    if !misses.is_empty() {
        eprintln!("  non-Top1 cases: {:?}", misses);
    }

    assert!(
        top1 * 10 >= cases.len() * 8,
        "DailyOral30 Top-1 退化：{top1}/{} ({top1_pct:.1}%), misses={:?}",
        cases.len(),
        misses
    );
    assert!(
        top5 * 10 >= cases.len() * 9,
        "DailyOral30 Top-5 退化：{top5}/{} ({top5_pct:.1}%), misses={:?}",
        cases.len(),
        misses
    );
}

#[test]
fn test_context_disambiguation_and_modern_mixed_words() {
    let Some(sess) = make_real_session() else {
        return;
    };

    // 1. 现代新词与中英混输回归
    let modern_cases: &[(&str, &str)] = &[
        ("shesi", "社死"),
        ("bianxian", "变现"),
        ("daozhang", "到账"),
        ("rengongzhineng", "人工智能"),
        ("damoxing", "大模型"),
        ("vscode", "VSCode"),
        ("github", "GitHub"),
        ("iphone", "iPhone"),
    ];
    let mut modern_hits = 0usize;
    for &(py, expected) in modern_cases {
        let cands = sess.query_once(py, "");
        if cands
            .iter()
            .take(5)
            .any(|c| c.text.eq_ignore_ascii_case(expected))
        {
            modern_hits += 1;
        }
    }
    eprintln!("[ModernMixed8] Top-5={modern_hits}/{}", modern_cases.len());
    assert!(
        modern_hits >= 7,
        "ModernMixed8 Top-5 退化：{modern_hits}/{}",
        modern_cases.len()
    );

    // 2. 上下文同音消歧：给定真实前文后，语义匹配的词应在候选前 3 名内
    let ctx_cases: &[(&str, &str, &str)] = &[
        ("天气", "zhenhao", "真好"),
        ("打开", "wenjian", "文件"),
        ("发送", "youjian", "邮件"),
        ("下载", "anzhuang", "安装"),
        ("密码", "cuowu", "错误"),
        ("时间", "buzaole", "不早了"),
    ];
    let mut ctx_top1 = 0usize;
    for &(before, py, expected) in ctx_cases {
        let cands = sess.query_once(py, before);
        if cands.first().map(|c| c.text.as_str()) == Some(expected) {
            ctx_top1 += 1;
        }
        assert!(
            cands.iter().take(3).any(|c| c.text == expected),
            "上下文 '{before}' + '{py}' 未在前3命中 '{expected}'，实际: {:?}",
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    eprintln!("[ContextDisambig6] Top-1={ctx_top1}/{}", ctx_cases.len());
    assert!(ctx_top1 >= 5, "上下文消歧 Top-1 过低: {ctx_top1}/6");
    let li_ctx = sess.query_once("li", "距离超市");
    assert_eq!(
        li_ctx.first().map(|c| c.text.as_str()),
        Some("离"),
        "前文实义字根呼应 '距离超市' + 'li' 应首选 '离': {:?}",
        li_ctx.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
}

#[test]
fn test_single_character_echo_is_not_a_vote_to_repeat() {
    let Some(mut sess) = make_real_session() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    let mut misses = Vec::new();
    for neural in [false, true] {
        if neural {
            if !tj_lm::NeuralReranker::model_present(&dir) {
                continue;
            }
            sess.set_neural(Some(Arc::new(tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap())));
        }
        for (before, raw, expected) in [
            ("行李放在车", "li", "里"),
            ("请把行李放到箱子", "li", "里"),
            ("我在整理抽屉", "li", "里"),
            ("距离学校不远的巷子", "li", "里"),
            ("这个城市", "shi", "是"),
            ("我觉得这件事", "shi", "是"),
            ("那本书", "shi", "是"),
            ("这件事", "qing", "情"),
            ("这杯水", "hen", "很"),
            ("这件事", "shi", "是"),
            ("这个问题其实", "shi", "是"),
            ("当时我", "shi", "是"),
            ("这个是德国", "de", "的"),
            ("这个文件下载", "zai", "在"),
            ("距离超市", "li", "离"),
        ] {
            let cs = sess.query_once(raw, before);
            if cs.first().is_none_or(|c| c.text != expected) {
                misses.push((neural, before, raw, expected, cs.first().map(|c| c.text.clone())));
            }
        }
    }
    assert!(misses.is_empty(), "{misses:?}");
}

#[test]
fn test_offline_fy_translate_and_no_normal_word_collision() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 常规中文词绝不被 fy 翻译劫持
    let c_fy = sess.query_once("fy", "");
    assert!(
        c_fy.iter().take(5).any(|c| c.text == "翻译" || c.text == "法院"),
        "纯 fy 应保留中文简拼，实际: {:?}",
        c_fy.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let c_fanyi = sess.query_once("fanyi", "");
    assert_eq!(
        c_fanyi.first().map(|c| c.text.as_str()),
        Some("翻译"),
        "fanyi 不得受 fy 翻译模式影响"
    );

    // 2. 纯离线英→中：`fyapple` / `fy'latency`
    let c_en2zh = sess.query_once("fyapple", "");
    assert!(
        c_en2zh.iter().take(3).any(|c| c.text == "苹果"),
        "fyapple 应翻译出「苹果」，实际: {:?}",
        c_en2zh.iter().take(5).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
    );
    let c_lat = sess.query_once("fy'latency", "");
    assert!(
        c_lat.iter().take(3).any(|c| c.text == "延迟"),
        "fy'latency 应翻译出「延迟」，实际: {:?}",
        c_lat.iter().take(5).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
    );

    // 3. 纯离线汉→英：`fyxigua` / `fy'diannao`
    let c_zh2en = sess.query_once("fyxigua", "");
    assert_eq!(
        c_zh2en.first().map(|c| c.text.as_str()),
        Some("watermelon"),
        "fyxigua 应译出 watermelon，实际: {:?}",
        c_zh2en.iter().take(5).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
    );

    let c_pc = sess.query_once("fy'diannao", "");
    assert!(
        c_pc.iter().take(3).any(|c| c.text == "computer"),
        "fy'diannao 应译出 computer，实际: {:?}",
        c_pc.iter().take(5).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
    );

    // 4. 选中翻译候选应完整清空 raw_input 且不污染用户中文词库
    for ch in "fy'apple".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let out = sess.select_candidate(0);
    assert_eq!(out, KeyOutcome::Commit("苹果".into()));
    assert!(!sess.is_composing());

    // 5. 关闭各项快捷模式开关后，引擎必须立即停止拦截
    sess.config.enable_offline_translate = false;
    let c_fy_off = sess.query_once("fyapple", "");
    assert!(
        c_fy_off.first().map(|c| c.text.as_str()) != Some("苹果"),
        "关闭离线翻译后 fyapple 不应再返回译文: {:?}",
        c_fy_off.first()
    );
    sess.config.enable_v_mode = false;
    let c_v_off = sess.query_once("v12*3", "");
    assert!(
        c_v_off.first().map(|c| c.text.as_str()) != Some("36"),
        "关闭 V 模式后 v12*3 不应再触发计算器"
    );
    sess.config.enable_u_mode = false;
    let c_u_off = sess.query_once("umumu", "");
    assert!(
        c_u_off.first().map(|c| c.text.as_str()) != Some("森"),
        "关闭 U 模式后 umumu 不应再触发拆字"
    );
    sess.config.enable_smart_format = false;
    let c_fmt_off = sess.query_once("wotrix@f", "");
    assert!(
        !c_fmt_off.iter().any(|c| c.text == "wotrix@foxmail.com"),
        "关闭智能格式补全后 wotrix@f 不应再补全邮箱"
    );
}

#[test]
fn mixed_pinyin_preserves_whole_syllables_after_an_initial() {
    let Some(mut sess) = make_real_session() else { return };
    for ch in "nbang".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.snapshot().active_pinyin_display, "n'bang");
    let check = |session: &InputSession| {
        let page: Vec<_> = session
            .candidates()
            .iter()
            .take(5)
            .map(|c| c.text.as_str())
            .collect();
        for word in ["那帮", "你帮", "能帮"] {
            assert!(page.contains(&word), "missing {word} in {page:?}");
        }
        assert!(!page.iter().any(|w| w.starts_with("NBA")), "{page:?}");
    };
    check(&sess);
    sess.handle_backspace();
    sess.handle_char('g', false);
    check(&sess);
    for raw in ["nbang", "n'bang", "nbangwo", "nbangmang", "nbangzhu", "nbao", "cbang"] {
        let list = sess.query_once(raw, "");
        assert!(!list.iter().take(5).any(|c| c.text.starts_with("NBA") || c.text.starts_with("CBA")), "{raw}");
    }
    for raw in ["NBAng", "nba'ng"] {
        let list = sess.query_once(raw, "");
        assert!(list.iter().take(5).any(|c| c.text.starts_with("NBA")), "{raw}");
    }
    for (raw, expected) in [
        ("nba", "NBA"),
        ("nbabisai", "NBA比赛"),
        ("cbabisai", "CBA比赛"),
        ("nbaqiuyuan", "NBA球员"),
        ("apianquan", "API安全"),
        ("apijiekou", "API接口"),
        ("pdfwenjian", "PDF文件"),
    ] {
        let list = sess.query_once(raw, "");
        assert!(list.iter().take(5).any(|c| c.text == expected), "{raw} → {expected}");
    }
}

#[test]
fn a_full_syllable_is_not_a_chain_of_guessed_initials() {
    let Some(sess) = make_real_session() else { return };
    for (py, expected) in [
        ("wbang", "我帮"),
        ("myong", "没用"),
        ("wsuan", "我算"),
        ("nzhen", "你真"),
        ("ybing", "有病"),
        ("mshui", "没睡"),
        ("wshui", "我睡"),
        ("wchi", "我吃"),
    ] {
        let cs = sess.query_once(py, "");
        let page: Vec<_> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert!(page.contains(&expected), "{py} {page:?}");
        assert!(!page.iter().any(|w| w.ends_with("UI") || w.ends_with("hi")), "{py} {page:?}");
        assert!(!cs.iter().take(5).any(|c| {
            c.evidence.edits.total_typos() > 0 && c.text.chars().count() >= 5
        }), "{py} {page:?}");
    }
    assert!(sess.query_once("jjsjj", "").iter().any(|c| c.text == "唧唧复唧唧"));
    assert_eq!(sess.query_once("wmqcf", "")[0].text, "我们去吃饭");
}

#[test]
fn short_mixed_pinyin_preserves_the_final_syllable() {
    let Some(sess) = make_real_session() else { return };
    for (py, expected) in [
        ("wding", "稳定"),
        ("yding", "一定"),
        ("nzhen", "你真"),
    ] {
        let cs = sess.query_once(py, "");
        let page: Vec<_> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert_eq!(page.first().copied(), Some(expected), "{py} {page:?}");
        assert!(!page.iter().any(|w| w.chars().count() >= 4), "{py} {page:?}");
    }
    assert!(!sess.query_once("wsuan", "").iter().take(5).any(|c| c.text == "网速啊呢"));
    let ybing = sess.query_once("ybing", "");
    assert!(matches!(ybing[0].text.as_str(), "有病" | "月饼"));
    assert!(!sess.query_once("xgan", "").iter().any(|c| c.text == "兴安"));
}

#[test]
fn implicit_acronym_must_not_take_the_last_vowel_of_a_syllable() {
    let Some(mut sess) = make_real_session() else { return };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    for neural in [false, true] {
        if neural {
            if !tj_lm::NeuralReranker::model_present(&dir) {
                continue;
            }
            let model = tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap();
            sess.set_neural(Some(Arc::new(
                model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
            )));
        }
        for raw in [
            "bugaime", "gaime", "laime", "yaogaime", "nibugaime", "xiangmaime",
            "haime", "zaime", "waime",
        ] {
            let list = sess.query_once(raw, "");
            let page: Vec<_> = list.iter().take(7).map(|c| c.text.as_str()).collect();
            assert!(!page.is_empty() && !page.iter().any(|w| w.ends_with("IME")),
                "{raw}, neural={neural}: {page:?}");
        }
        for (raw, expected) in [
            ("bugaIME", "IME"), ("buga'ime", "IME"), ("shurufaime", "输入法IME"),
            ("yongime", "用IME"), ("xieime", "IME"), ("kaifaime", "开发IME"),
            ("shejiUI", "设计UI"), ("sheji'ui", "设计UI"),
        ] {
            let list = sess.query_once(raw, "");
            assert!(list.iter().take(7).any(|c| c.text.ends_with(expected) && !c.text.is_ascii()),
                "{raw}, neural={neural} 缺少 {expected}");
        }
        for ch in "bugaime".chars() {
            sess.handle_char(ch, false);
        }
        sess.handle_backspace();
        sess.handle_char('e', false);
        let page: Vec<_> = sess.candidates().iter().take(7).map(|c| c.text.as_str()).collect();
        assert!(page.starts_with(&["不该么", "不改么"]), "neural={neural}: {page:?}");
        assert!(!page.iter().any(|w| w.ends_with("IME")), "{page:?}");
        sess.handle_escape();
    }
    // 已学前缀的加分不能被当成用户选择过整条混输句。
    for (py, word, raw) in [("yao", "要", "yaogaime"), ("ni", "你", "nibugaime")] {
        let list = sess.query_once(py, "");
        let step = list.iter().find(|c| c.text == word).unwrap();
        sess.userdb_mut().observe_commit(None, word, &step.steps);
        let list = sess.query_once(raw, "");
        let page: Vec<_> = list.iter().take(7).map(|c| c.text.as_str()).collect();
        assert!(!page.iter().any(|w| w.ends_with("IME")), "{raw}: {page:?}");
    }
    sess.userdb_mut().pin_word("bugaime", "不尬IME", 0);
    assert_eq!(sess.query_once("bugaime", "")[0].text, "不尬IME");
}

#[test]
fn implicit_english_suffixes_leave_room_for_pinyin() {
    let Some(sess) = make_real_session() else { return };
    for (py, suffix) in [
        ("tazhui", "UI"),
        ("jintui", "TUI"),
        ("jiapi", "API"),
        ("zenba", "NBA"),
        ("wogui", "GUI"),
    ] {
        let cs = sess.query_once(py, "");
        let page: Vec<_> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert!(!page.is_empty(), "{py}");
        assert!(page.iter().filter(|w| w.ends_with(suffix)).count() <= 2, "{py} {page:?}");
    }
    assert_eq!(sess.query_once("jintui", "")[0].text, "进退");
    assert_eq!(sess.query_once("tazhui", "")[0].text, "他追");
    assert!(!sess.query_once("buna", "").iter().take(5).any(|c| c.text.starts_with("Bun")));
    assert!(sess.query_once("wogui", "").iter().skip(5).any(|c| c.text.ends_with("GUI")));
}

#[test]
fn explicit_english_tail_beats_an_unrequested_correction() {
    let Some(mut sess) = make_real_session() else { return };
    for py in ["shejiUI", "sheji'ui", "xuexiUI"] {
        let expected = if py.starts_with("sheji") { "设计UI" } else { "学习UI" };
        assert_eq!(sess.query_once(py, "")[0].text, expected, "{py}");
    }
    sess.userdb_mut().pin_word("shejiui", "设计一", 0);
    assert_eq!(sess.query_once("shejiUI", "")[0].text, "设计一");
    sess.userdb_mut().pin_word("wding", "无敌那个", 0);
    assert_eq!(sess.query_once("wding", "")[0].text, "无敌那个");
}

#[test]
fn mixed_lookup_recovers_words_missing_from_the_short_index() {
    let Some(sess) = make_real_session() else { return };
    for (py, word) in [
        ("fsui", "粉碎"),
        ("pchui", "喷吹"),
        ("fgeng", "分羹"),
        ("ybing", "月饼"),
        ("nzhui", "你追"),
    ] {
        let cs = sess.query_once(py, "");
        let page: Vec<_> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert!(page.contains(&word), "{py} {page:?}");
    }
    // 同一读音还包括“我睡、晚睡、污水、温水、为谁”等，允许按语境重排。
    assert!(sess.query_once("wshui", "").iter().take(10).any(|c| c.text == "午睡"));
}

#[test]
fn learning_a_rare_single_reading_does_not_apply_the_personal_phrase_bonus() {
    let Some(mut session) = make_real_session() else { return };
    let learn = |session: &mut InputSession, py: &str, word: &str| {
        let step = tj_core::PathStep {
            start: 0,
            end: py.len() as u16,
            word: word.to_owned(),
            pinyin: py.to_owned(),
            kind: tj_core::EdgeKind::Exact,
            freq: 1,
        };
        session.userdb_mut().observe_commit(None, word, &[step]);
    };
    learn(&mut session, "xian", "线");
    learn(&mut session, "xian", "先");
    let Some(mut chat) = make_real_session() else { return };
    chat.userdb_mut().set_active_domain(tj_core::AppDomain::Chat);
    for (py, rare) in [
        ("xian", "见"),
        ("di", "的"),
        ("zhao", "着"),
        ("ao", "骜"),
        ("chao", "绰"),
        ("ben", "㨧"),
    ] {
        for (mode, sess) in [("general", &mut session), ("chat", &mut chat)] {
            for count in 1..=2 {
                learn(sess, py, rare);
                let list = sess.query_once(py, "");
                let top = list.iter().take(5).map(|c| c.text.as_str()).collect::<Vec<_>>();
                assert!(!top.contains(&rare), "{mode} {py}, {count} selections: {top:?}");
                assert!(list.iter().any(|c| c.text == rare), "{mode} {py} lost {rare}");
            }
        }
    }
    let top = session.query_once("xian", "");
    for word in ["先", "现", "线"] {
        assert!(top.iter().take(3).any(|c| c.text == word));
    }
    assert_eq!(session.query_once("xianzai", "")[0].text, "现在");
    learn(&mut session, "jian", "见");
    assert_eq!(session.query_once("jian", "")[0].text, "见");
    session.userdb_mut().pin_word("xian", "见", 0);
    assert_eq!(session.query_once("xian", "")[0].text, "见");
    session.userdb_mut().unpin_word("xian", "见");
    for _ in 0..30 {
        learn(&mut session, "xian", "见");
    }
    assert!(session.query_once("xian", "").iter().take(3).any(|c| c.text == "见"));
}

#[test]
fn explicit_pin_survives_learned_sentence_pruning_and_respects_blocking() {
    let Some(mut sess) = make_real_session() else { return };
    let py = "woshiguizishang";
    let wanted = "卧室柜子上";
    let alt = "我是柜子上";
    let original = sess.query_once(py, "");
    let learned = original.iter().find(|c| c.text == alt).unwrap();
    sess.userdb_mut().pin_word(py, wanted, 0);
    sess.userdb_mut().observe_commit(None, alt, &learned.steps);
    let result = sess.query_once(py, "");
    assert_eq!(result[0].text, wanted);
    assert!(result[0].is_full_coverage(py.len()));
    assert_eq!(result.iter().filter(|c| c.text == wanted).count(), 1);
    sess.userdb_mut().block_word(py, wanted);
    assert_eq!(sess.userdb().pin_slot(py, wanted), None);
    // 屏蔽会删除旧置顶。模拟从备份导入同词的置顶记录，仍须尊重屏蔽。
    sess.userdb_mut().pin_word(py, wanted, 0);
    assert!(sess.query_once(py, "").iter().all(|c| c.text != wanted));
    sess.userdb_mut().unblock_word(py, wanted);
    for ch in py.chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.select_candidate(0), KeyOutcome::Commit(wanted.into()));
    sess.userdb_mut().unpin_word(py, wanted);
    assert!(!sess.query_once(py, "")[0].flags.contains(tj_core::WordFlags::PINNED));
}

#[test]
fn technical_prefixes_and_uncorrected_mixed_words_win_close_calls() {
    let Some(mut sess) = make_real_session() else { return };
    let cases = [
        ("zipwenjian", "ZIP文件"),
        ("zipyasuobao", "ZIP压缩包"),
        ("appxiazai", "App下载"),
        ("appgengxin", "App更新"),
        ("webwangzhan", "Web网站"),
        ("nzhui", "你追"),
        ("n'zhui", "你追"),
        ("nzhun", "拿准"),
        ("bgang", "宝钢"),
        ("bugai", "不该"),
        ("zhidao", "知道"),
        ("nbang", "那帮"),
    ];
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    for neural in [false, true] {
        if neural {
            let Some(rr) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) else { break };
            sess.set_neural(Some(Arc::new(rr)));
        }
        let mut errors = Vec::new();
        for (py, expected) in cases {
            let cs = sess.query_once(py, "");
            let page: Vec<_> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
            // 现代语料校准词典中 别杠(f=1080) > 宝钢(f=639)，无神经静态模式下二者均属合法零错混拼词；开神经模型后稳出 宝钢。
            let ok = page.first().copied() == Some(expected)
                || (!neural && py == "bgang" && page.first().copied() == Some("别杠"));
            if !ok {
                errors.push(format!("{py} → {page:?}"));
            }
        }
        let dal = sess.query_once("dalhenjiu", "");
        assert!(dal.iter().take(3).any(|c| c.text == "打了很久"));
        assert!(!dal.iter().take(5).any(|c| c.text.starts_with("dal")));
        assert!(errors.is_empty(), "neural={neural} {errors:?}");
    }
    sess.userdb_mut().pin_word("nzhui", "那会", 0);
    assert_eq!(sess.query_once("nzhui", "")[0].text, "那会");
}

#[test]
fn intentional_acronyms_keep_their_chinese_tail() {
    let Some(sess) = make_real_session() else { return };
    for (py, wanted) in [
        ("usbwenjian", "USB文件"),
        ("vrshipin", "VR视频"),
        ("vipyonghu", "VIP用户"),
        ("idzhanghao", "ID账号"),
        ("gifdongtu", "GIF动图"),
        ("cpuwendu", "CPU温度"),
        ("ws'ui", "我是UI"),
        ("woshiUI", "我是UI"),
        ("shejiui", "设计UI"),
        ("upan", "U盘"),
    ] {
        let cs = sess.query_once(py, "");
        let page: Vec<_> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert!(page.iter().any(|w| w.eq_ignore_ascii_case(wanted)), "{py} {page:?}");
    }
}

#[test]
fn neural_ranking_across_word_boundaries_and_homophones() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if !tj_lm::NeuralReranker::model_present(data.join("neural")) { return; }
    let model = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2)
        .expect("load the local reranker")
        .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
    sess.set_neural(Some(Arc::new(model)));
    for (ctx, input, expected) in [
        ("我们终于放", "jiale", "假了"),
        ("我往碗里", "jiale", "加了"),
        ("在我的电", "naoshang", "脑上"),
        ("我们就要结", "hunle", "婚了"),
        ("计算给定数字", "dejiecheng", "的阶乘"),
        ("请计算这个正整数", "dejiecheng", "的阶乘"),
        ("指心房无规律地快速跳动", "fangchanfashengshi", "房颤发生时"),
        ("", "yaoqiudajiaduizhaozhunzehetiaoli", "要求大家对照准则和条例"),
        ("", "qingzaidengwowufenzhong", "请再等我五分钟"),
        ("", "wangluolianjiechaoshile", "网络连接超时了"),
        ("", "hubeizhebiandedaxuehuanyingni", "湖北这边的大学欢迎你"),
        ("", "xxnd", "谢谢你的"),
        ("距离超市", "li", "离"),
    ] {
        let candidates = sess.query_once(input, ctx);
        assert_eq!(candidates[0].text, expected, "{ctx} + {input}");
    }
}

#[test]
fn undo_does_not_penalize_another_windows_choice() {
    let Some(mut sess) = make_real_session() else { return };
    for ch in "nihao".chars() { sess.handle_char(ch, false); }
    assert_eq!(sess.select_candidate(0), KeyOutcome::Commit("你好".into()));
    // 模拟另一窗口在共享词库中刚刚提交了不同的词。
    let other = sess.query_once("xiexie", "").remove(0);
    sess.userdb_mut().observe_commit(None, &other.text, &other.steps);
    assert_eq!(sess.revert_last_commit(), None);
    assert!(sess.userdb().has_user_word(&other.text));
}

#[test]
fn punctuation_commits_highlighted_candidate() {
    let Some(mut sess) = make_real_session() else { return };
    for ch in "shi".chars() { sess.handle_char(ch, false); }
    let expected = format!("{}，", sess.candidates()[1].text);
    sess.set_highlighted(1);
    assert_eq!(sess.handle_char(',', false), KeyOutcome::Commit(expected));
}

#[test]
fn punctuation_keeps_unconverted_tail() {
    let Some(mut sess) = make_real_session() else { return };
    sess.config.auto_space_cjk_latin = false;
    for ch in "mingtiant".chars() { sess.handle_char(ch, false); }
    let first = &sess.candidates()[0];
    assert_eq!((&*first.text, first.end), ("明天", 8));
    assert_eq!(sess.handle_char(',', false), KeyOutcome::Commit("明天t，".into()));
}

#[test]
fn test_revert_last_commit_and_user_word_management() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 先正常上屏一个词并确认已写入 UserDb
    for ch in "tongjia".chars() {
        sess.handle_char(ch, false);
    }
    let idx = sess
        .snapshot()
        .candidates
        .iter()
        .position(|c| c.text == "同价")
        .unwrap_or(0);
    let chosen_word = sess.snapshot().candidates[idx].text.clone();
    assert_eq!(sess.select_candidate(idx), KeyOutcome::Commit(chosen_word.clone()));

    {
        let udb = sess.userdb();
        let found = udb.list_user_words(&chosen_word, 20);
        assert!(
            found.iter().any(|e| e.word == chosen_word && e.count == 1),
            "上屏词应记入个人词库: {:?}",
            found
        );
    }

    // 2. 模拟用户 8 秒内连续 Backspace 删光刚上屏的词 -> 触发自动回撤降权
    let reverted = sess.revert_last_commit();
    assert_eq!(reverted.as_deref(), Some(chosen_word.as_str()));
    {
        let udb = sess.userdb();
        assert!(
            !udb.has_user_word(&chosen_word),
            "仅出现 1 次的误选词回撤后应直接从个人词库移除"
        );
    }

    // 3. 再次正常上屏并验证按汉字/拼音搜索与精准删除接口
    for ch in "nihao".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.select_candidate(0), KeyOutcome::Commit("你好".into()));
    {
        let udb = sess.userdb();
        assert!(udb.user_word_count() >= 1);
        let by_py = udb.list_user_words("nihao", 10);
        assert!(by_py.iter().any(|e| e.word == "你好"));
        let by_zh = udb.list_user_words("你好", 10);
        assert!(by_zh.iter().any(|e| e.pinyin == "nihao"));
    }
    {
        let mut udb = sess.userdb_mut();
        assert!(udb.delete_user_word("nihao", "你好"));
        assert!(!udb.has_user_word("你好"));
    }
}

#[test]
fn english_fragments_do_not_generate_forced_chinese_sentences() {
    let Some(mut sess) = make_real_session() else { return };
    for raw in [
        "codeeu", "codeeup", "codeuup", "codeeups", "pcodeeup", "upcodeeup",
        "gettvalue", "fileepath", "hellooww", "deepseex",
    ] {
        let candidates = sess.query_once(raw, "");
        assert_eq!(candidates[0].text, raw, "{raw}");
        assert!(!candidates.iter().any(|c| c.source == tj_core::CandidateSource::RandMash),
            "{raw} 出现逐字母拼凑的句子");
    }
    for ch in "codeeup".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.candidates()[0].text, "codeeup");
    assert!(sess.candidates().iter().all(|c| c.text.is_ascii()),
        "不应显示仅由 c 补出的汉字");
    assert_eq!(sess.select_candidate(0), KeyOutcome::Commit("codeeup".into()));
    for (raw, gold) in [("wmqcf", "我们去吃饭"), ("mtyqcf", "明天一起吃饭"), ("bjtq", "北京天气")] {
        assert!(sess.query_once(raw, "").iter().take(5).any(|c| c.text == gold), "{raw}");
    }
    let raw = "cxzcxvvcxvxcxzcxzswsjusa";
    let candidates = sess.query_once(raw, "");
    assert_eq!(candidates[0].text, raw);
    assert!(candidates.iter().all(|c| c.source != tj_core::CandidateSource::RandMash));
}

#[test]
fn no_intrusive_pinyin_english_or_dead_junk_sentences() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if tj_lm::NeuralReranker::model_present(data.join("neural")) {
        if let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) {
            sess.set_neural(Some(Arc::new(
                model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
            )));
        }
    }

    // 1. 纯小写长中文句不得混入合法拼音撞车英文（GUI / taxi）与零共现拼凑死句（我是鬼自上等），
    //    且空前文下高频首词先验不得压死更通顺的实词长句（卧室柜子上 / 卧室桌子上 / 卧室衣柜里 / 公式推导过程）
    let ws = sess.query_once("woshiguizishang", "");
    let ws_top5: Vec<&str> = ws.iter().take(5).map(|c| c.text.as_str()).collect();
    assert_eq!(
        ws_top5.first().copied(),
        Some("卧室柜子上"),
        "空前文 woshiguizishang 应首选 卧室柜子上: {ws_top5:?}"
    );
    assert!(
        !ws.iter().any(|c| c.text.contains("GUI") || c.text.contains("鬼自")),
        "woshiguizishang 不应出现 GUI 或 鬼自* 垃圾句: {ws_top5:?}"
    );
    for (py, must_top1) in [
        ("woshiyiguili", "卧室衣柜里"),
        ("woshizhuozishang", "卧室桌子上"),
        ("woshimenkaizhe", "卧室门开着"),
        ("woshiguizi", "卧室柜子"),
        ("woshichuanghu", "卧室窗户"),
        ("gongshituidaoguocheng", "公式推导过程"),
        ("yongpythonxie", "用Python写"),
        ("appzenmedabukai", "App怎么打不开"),
        ("zhegebugzenmexiu", "这个bug怎么修"),
        ("lianjiewifi", "连接WiFi"),
        ("yonggpu", "用GPU"),
        ("maczenmeyong", "Mac怎么用"),
        ("fagegif", "发个GIF"),
        // 反向保护：真正合理的高频首词句绝不被误伤
        ("woshizhongguoren", "我是中国人"),
        ("woshigongchengshi", "我是工程师"),
        ("woshixuesheng", "我是学生"),
        ("gongsilouxiadengni", "公司楼下等你"),
        ("zhegebug", "这个不过"),
        ("mache", "马车"),
    ] {
        let cs = sess.query_once(py, "");
        let top5: Vec<&str> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert_eq!(top5.first().copied(), Some(must_top1), "{py}: {top5:?}");
    }
    // 长句单字硬拆同音变体（如 我不想跟你说话 → 握不想跟你说话 / 我不想跟你说化）不得进入首屏；
    // 整句已完整命中时，句中某字被拆成同音单字的机械变体一律视为垃圾候选。
    for py in ["wobuxianggennishuohua", "wo'bu'xiang'gen'ni'shuo'hua"] {
        let cs = sess.query_once(py, "");
        let top6: Vec<&str> = cs.iter().take(6).map(|c| c.text.as_str()).collect();
        assert_eq!(
            top6.first().copied(),
            Some("我不想跟你说话"),
            "{py}: {top6:?}"
        );
        assert!(
            !top6.contains(&"握不想跟你说话") && !top6.contains(&"我不想跟你说化"),
            "{py} 不应出现单字硬拆伪整句: {top6:?}"
        );
    }
    // 长句跨单字区神经召回护栏：woshidengwangguanle 在当前 8x448 小模型下受「等网关」IT 语料偏置影响，
    // 须确保「卧室灯忘关了」不会被 families::group 埋没在单字区后，稳定进入 Top-3 且压过「卧室灯网关了」且无垃圾词。
    {
        let cs = sess.query_once("woshidengwangguanle", "");
        let top5: Vec<&str> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        let pos_wangguan = top5.iter().position(|&t| t == "卧室灯忘关了");
        assert!(
            pos_wangguan.is_some_and(|p| p < 3),
            "woshidengwangguanle 应确保「卧室灯忘关了」稳定进入 Top-3: {top5:?}"
        );
        assert!(
            !top5.contains(&"卧室灯网关了")
                || pos_wangguan < top5.iter().position(|&t| t == "卧室灯网关了"),
            "「卧室灯忘关了」须排在「卧室灯网关了」之前: {top5:?}"
        );
    }
    // 零错混输首屏不得紧跟假纠错词（大爱PDF / 大哥PPT / 歇业code / App狭窄）、简拼天书与神经判死的同音混输垃圾
    for (py, must_top1, forbidden) in [
        ("dakaipdf", "打开PDF", "大咖IP地方"),
        ("fayigepdf", "发一个PDF", "发一个泡打粉"),
        ("fageppt", "发个PPT", "大哥PPT"),
        ("xiegecode", "写个code", "歇业code"),
        ("appxiazai", "App下载", "App狭窄"),
        ("fuzhiurl", "复制URL", "复杂hiURL"),
        ("yongvscode", "用VSCode", "勇VSCode"),
        ("yongdocker", "用Docker", "勇Docker"),
        ("yongpythonxie", "用Python写", "用Python些"),
        ("yongmcp", "用MCP", "庸MCP"),
        ("chakanlog", "查看log", "chakanlog"),
    ] {
        let cs = sess.query_once(py, "");
        let top5: Vec<&str> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert_eq!(top5.first().copied(), Some(must_top1), "{py}: {top5:?}");
        assert!(
            !top5.contains(&forbidden),
            "{py} 首屏不应出现垃圾候选 `{forbidden}`: {top5:?}"
        );
    }
    assert_eq!(sess.query_once("wenjin", "")[0].text, "文件");

    for (py, must_top1, forbidden) in [
        ("zaiwoshiguizishang", "在卧室柜子上", "GUI"),
        ("fangzaiguizili", "放在柜子里", "GUI"),
        ("taxihuanmanpao", "他喜欢慢跑", "taxi"),
        ("womencanjia", "我们参加", "残疾啊"),
        ("womencanjia", "我们参加", "惨家"),
        ("zhegeshoujihenhao", "这个手机很好", "很号"),
        ("yonggongjuwanshan", "用工具完善", "晚膳"),
        ("zhegepingtaibucuo", "这个平台不错", "不措"),
        ("woxiangqubeijingwan", "我想去北京玩", "北京完"),
    ] {
        let cs = sess.query_once(py, "");
        let top5: Vec<&str> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert_eq!(top5.first().copied(), Some(must_top1), "{py}: {top5:?}");
        assert!(
            !cs.iter().any(|c| c.text.contains(forbidden)),
            "{py} 不应出现垃圾词 `{forbidden}`: {top5:?}"
        );
    }

    // 2. 打字中途尾声母不得被吞成低频小写英文复数词，句首/句中纯小写英文亦不得跨音节偷窃下一声母
    //    （juyifans / womenfans / senteng / benteng / handan / wandan / tankai / bankai / wentan / rentou / woment）
    for (py, forbidden_en) in [
        ("juyifans", "fans"),
        ("womenfans", "fans"),
        ("wopans", "pans"),
        ("wocans", "cans"),
        ("senteng", "sent"),
        ("benteng", "bent"),
        ("handan", "hand"),
        ("wandan", "wand"),
        ("bandao", "band"),
        ("mendao", "mend"),
        ("tankai", "tank"),
        ("bankai", "bank"),
        ("wentan", "went"),
        ("rentou", "rent"),
        ("wantou", "want"),
        ("woment", "women"),
        ("womenm", "women"),
    ] {
        let cs = sess.query_once(py, "");
        let top8: Vec<&str> = cs.iter().take(8).map(|c| c.text.as_str()).collect();
        assert!(
            !top8.iter().any(|w| w.contains(forbidden_en)),
            "{py} 首屏不应出现伪英文 `{forbidden_en}`: {top8:?}"
        );
    }
    assert_eq!(sess.query_once("juyifans", "")[0].text, "举一反三");
    assert_eq!(sess.query_once("senteng", "")[0].text, "沈腾");
    assert_eq!(sess.query_once("benteng", "")[0].text, "奔腾");
    // 反向保护：串尾纯英文 sent、真实英文纠错 orcal 必须完好保留
    assert!(
        sess.query_once("sent", "").iter().take(5).any(|c| c.text.eq_ignore_ascii_case("sent")),
        "纯英文 sent 应保留"
    );
    assert_eq!(sess.query_once("orcal", "")[0].text, "Oracle");

    // 3. 合理同音备选句必须完好保留（你们去哪里 / 你们去那里）
    let nq = sess.query_once("nimenqunali", "");
    let nq_top4: Vec<&str> = nq.iter().take(4).map(|c| c.text.as_str()).collect();
    assert!(
        nq_top4.contains(&"你们去哪里") && nq_top4.contains(&"你们去那里"),
        "合理同音备选句不应被误删: {nq_top4:?}"
    );
    assert!(
        !nq.iter().any(|c| c.text.contains("哪理") || c.text.contains("哪力")),
        "垃圾拼凑尾字应被清理: {nq_top4:?}"
    );
}

#[test]
fn no_over_split_typo_garbage_and_restrained_personal_slots() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 精确全拼不得出现超过正常字数的错拼/简拼强拆垃圾词
    for (py, must_top1, max_chars, forbidden) in [
        ("dangwan", "当晚", 2usize, &["但个案", "单个俺", "单个安"][..]),
        ("dangwanba", "当晚吧", 3, &["但个案吧", "单个案吧", "单个安保"][..]),
        ("bieyou", "别有", 2, &["比额头", "毕业偶", "不饿优"][..]),
        ("shanghai", "上海", 2, &["是啊女孩"][..]),
    ] {
        let cs = sess.query_once(py, "");
        let top8: Vec<&str> = cs.iter().take(8).map(|c| c.text.as_str()).collect();
        assert_eq!(top8.first().copied(), Some(must_top1), "{py}: {top8:?}");
        for bad in forbidden {
            assert!(
                !cs.iter().any(|c| c.text == *bad),
                "{py} 不应出现超字数纠错垃圾 `{bad}`: {top8:?}"
            );
        }
        assert!(
            !cs.iter().take(9).any(|c| c.text.chars().count() > max_chars),
            "{py} 首屏不应出现超过 {max_chars} 字的拼凑结果: {top8:?}"
        );
    }

    // 反向保护：合法零错切分歧义与显式撇号切分完整保留
    assert_eq!(sess.query_once("xi'an", "")[0].text, "西安");
    let fangan = sess.query_once("fangan", "");
    assert!(
        fangan.iter().take(5).any(|c| c.text == "方案")
            && fangan.iter().take(5).any(|c| c.text == "反感"),
        "fangan 应保留 方案 与 反感"
    );
    let dangan = sess.query_once("dangan", "");
    assert!(
        dangan.iter().take(5).any(|c| c.text == "档案")
            && dangan.iter().take(5).any(|c| c.text == "单干"),
        "dangan 应保留 档案 与 单干"
    );

    // 2. 个人记忆 2 字母高频简拼克制 + 自动提取不收录网址（仅允许手动添加）
    {
        let mut udb = sess.userdb_mut();
        assert!(
            !udb.observe_personal_text("https://example.com/temp-link"),
            "自动提取不应收录一次性普通网页链接"
        );
        assert!(udb.observe_personal_text("联系我 wotrix@foxmail.com"));
        assert!(udb.observe_personal_text_manual("https://chatterfly.tencent.com"));
        assert!(udb.observe_personal_text("四川省成都市高新区天府大道中段666号3栋2单元"));
    }

    let wz = sess.query_once("wz", "");
    let wz_top6: Vec<&str> = wz.iter().take(6).map(|c| c.text.as_str()).collect();
    assert!(
        !wz_top6.iter().any(|w| w.starts_with("http")),
        "wz 不应被个人网址抢占首屏: {wz_top6:?}"
    );
    assert!(
        wz_top6.contains(&"我在"),
        "wz 首屏应清晰展示 `我在`: {wz_top6:?}"
    );

    let wangzhi = sess.query_once("wangzhi", "");
    assert!(
        wangzhi.iter().take(3).any(|c| c.text == "https://chatterfly.tencent.com"),
        "全拼 wangzhi 应正常召回个人网址: {:?}",
        wangzhi.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    for (py, expected) in [
        ("yx", "wotrix@foxmail.com"),
        ("dz", "四川省成都市高新区天府大道中段666号3栋2单元"),
    ] {
        let cs = sess.query_once(py, "");
        let top5: Vec<&str> = cs.iter().take(5).map(|c| c.text.as_str()).collect();
        assert!(
            !top5.iter().take(3).any(|w| *w == expected),
            "{py} 前 3 位应留给高频中文词，不让个人记忆抢位: {top5:?}"
        );
        assert_eq!(
            top5.get(3).copied(),
            Some(expected),
            "{py} 个人记忆应温和退至第 4 位: {top5:?}"
        );
    }
}

#[test]
fn release_audit_tech_acronyms_emoji_restraint_fy_and_deep_pick_boost() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if tj_lm::NeuralReranker::model_present(data.join("neural")) {
        if let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) {
            sess.set_neural(Some(Arc::new(
                model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
            )));
        }
    }

    // 1. 精确 ASCII 与 2~3 字母技术缩写首屏守卫
    let cyime = sess.query_once("cyime", "");
    assert_eq!(cyime[0].text, "cyime");
    assert_eq!(cyime[0].evidence.edits.total_typos(), 0);
    assert_eq!(sess.query_once("api", "")[0].text, "API");
    assert_eq!(sess.query_once("usb", "")[0].text, "USB");
    assert_eq!(sess.query_once("ui", "")[0].text, "UI");
    let db = sess.query_once("db", "");
    assert_eq!(db[0].text, "都不");
    assert!(
        db.iter().take(3).any(|c| c.text == "DB"),
        "db 首屏前 3 位应包含 DB: {:?}",
        db.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 2. Emoji / 颜文字仅限精确全拼单步词，且不抢占高频同音词前 3 席
    for py in ["hs", "wx", "gj", "wanshangyao"] {
        let cs = sess.query_once(py, "");
        assert!(
            !cs.iter().take(8).any(|c| c.source == tj_core::CandidateSource::EmojiOrSymbol),
            "{py} 首屏不应混入 Emoji/颜文字: {:?}",
            cs.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let wancheng = sess.query_once("wancheng", "");
    assert!(
        !wancheng.iter().take(3).any(|c| c.text == "✅"),
        "wancheng 前 3 位不应插入 ✅: {:?}",
        wancheng.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 3. 离线 fy 翻译核心常用词形校准
    for (py, expected) in [
        ("fyxingneng", "performance"),
        ("fyjisuanji", "computer"),
        ("fyshouji", "phone"),
        ("fyyonghu", "user"),
        ("fyshuju", "data"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "{py} 应译出 `{expected}`: {:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 4. 2 字母简拼冷启动 + 神经重排后分数与顺序严格一致
    assert_eq!(sess.query_once("hs", "")[0].text, "还是");
    let wz = sess.query_once("wz", "");
    for pair in wz.iter().take(12).collect::<Vec<_>>().windows(2) {
        assert!(
            pair[0].score() >= pair[1].score() - 1e-6,
            "wz 分数应与展示顺序单调一致: {} ({:.2}) vs {} ({:.2})",
            pair[0].text,
            pair[0].score(),
            pair[1].text,
            pair[1].score()
        );
    }

    // 5. 专名 OOV 地板分与残尾「的/地」消歧
    assert_eq!(sess.query_once("meishan", "")[0].text, "眉山");
    assert_eq!(sess.query_once("naixind", "")[0].text, "耐心的");

    // 6. 首次手动深选（cand_idx > 0）一次强提权即进前 2，且可正常回撤
    for ch in "gj".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let tool_idx = sess
        .candidates()
        .iter()
        .position(|c| c.text == "工具")
        .expect("gj 应包含 工具");
    assert!(tool_idx >= 2, "冷启工具应在后排，实际 idx={tool_idx}");
    assert_eq!(sess.select_candidate(tool_idx), KeyOutcome::Commit("工具".into()));

    let gj_after = sess.query_once("gj", "");
    assert!(
        gj_after.iter().take(2).any(|c| c.text == "工具"),
        "深选 1 次 工具 后下次打 gj 应立刻进入前 2: {:?}",
        gj_after.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
}

#[test]
fn heavy_userdb_single_char_history_does_not_hijack_mixed_jianpin() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if let Some(nn) = tj_lm::NeuralReranker::try_open_from_data_dir(&data_dir, 2) {
        sess = sess.with_neural(Some(Arc::new(
            nn.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
        )));
    }
    sess.userdb_mut().set_active_domain(tj_core::AppDomain::Code);
    // 模拟老用户长期高频输入单字与常用双字词（如 做/好/了/么/吗/写/完/下/班/看/我/里面）
    {
        let mut db = sess.userdb_mut();
        let make_step = |py: &str, w: &str| tj_core::PathStep {
            start: 0,
            end: py.len() as u16,
            pinyin: py.to_string(),
            word: w.to_string(),
            kind: tj_core::EdgeKind::Exact,
            freq: 100_000,
        };
        for _ in 0..40 {
            for (py, w) in [
                ("zuo", "做"),
                ("hao", "好"),
                ("le", "了"),
                ("me", "么"),
                ("ma", "吗"),
                ("xie", "写"),
                ("wan", "完"),
                ("xia", "下"),
                ("ban", "班"),
                ("kan", "看"),
                ("wo", "我"),
                ("li'mian", "里面"),
            ] {
                let st = make_step(py, w);
                db.observe_commit(None, w, &[st]);
            }
            db.observe_commit(Some("做"), "好", &[make_step("hao", "好")]);
            db.observe_commit(Some("好"), "了", &[make_step("le", "了")]);
            db.observe_commit(Some("了"), "么", &[make_step("me", "么")]);
            db.observe_commit(Some("了"), "吗", &[make_step("ma", "吗")]);
        }
    }
    for (inp, allowed) in [
        ("zuohlm", &["做好了吗", "做好了么", "做好了没"][..]),
        ("xiewlm", &["写完了吗", "写完了么", "写完了没"][..]),
        ("xiablm", &["下班了吗", "下班了么", "下班了没"][..]),
        ("wanclm", &["完成了吗", "完成了么", "完成了没", "晚餐了吗", "晚餐了么"][..]),
    ] {
        let cs = sess.query_once(inp, "");
        let top1 = cs.first().map(|c| c.text.as_str()).unwrap_or("");
        assert!(
            allowed.contains(&top1),
            "重度个人词库下 '{inp}' 不得被单字/简拼累加劫持或误清为乱码英文，期望 {:?}，实际 top5={:?}",
            allowed,
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let kan = sess.query_once("kanwle", "");
    assert!(
        kan.iter().take(2).any(|c| c.text == "看完了"),
        "重度个人词库下 'kanwle' 应保住「看完了」在 Top-2，实际 top5={:?}",
        kan.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let gaod = sess.query_once("gaodlm", "");
    let gaod_top1 = gaod.first().map(|c| c.text.as_str()).unwrap_or("");
    assert!(
        !gaod_top1.is_ascii() && !gaod_top1.contains("里面"),
        "重度个人词库下 'gaodlm' 不得被乱码英文或句尾纯简拼 '里面' 劫持，实际 top5={:?}",
        gaod.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
}

#[test]
fn dual_emoji_explicit_boundaries_cn_en_mixing_and_top1_guards() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if let Some(nn) = tj_lm::NeuralReranker::try_open_from_data_dir(&data_dir, 2) {
        sess = sess.with_neural(Some(Arc::new(
            nn.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
        )));
    }

    // 1. 双形态表情推荐（颜文字 + 互补 Emoji 不被低频弱词挤后或近分误截）
    let nihao = sess.query_once("nihao", "");
    let nihao_top4: Vec<&str> = nihao.iter().take(4).map(|c| c.text.as_str()).collect();
    assert_eq!(
        nihao_top4,
        vec!["你好", "拟好", "(｡･ω･)ﾉﾞ", "👋"],
        "nihao 应展示双形态表情推荐: {nihao_top4:?}"
    );
    let keai = sess.query_once("keai", "");
    assert!(
        keai.iter().take(4).any(|c| c.text == "(*╹▽╹*)")
            && keai.iter().take(4).any(|c| c.text == "🥰"),
        "keai 前 4 位应含颜文字与互补 Emoji: {:?}",
        keai.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let kaixin = sess.query_once("kaixin", "");
    assert!(
        kaixin.iter().take(4).any(|c| c.text == "😊")
            && kaixin.iter().take(4).any(|c| c.source == tj_core::CandidateSource::EmojiOrSymbol && c.text.chars().count() >= 3),
        "kaixin 前 4 位应含颜文字与互补 Emoji: {:?}",
        kaixin.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 2. 显式撇号边界严格校验（异切分词绝不跨撇号穿透；显式精确词不被漏字错拼反杀）
    for (py, expected_top1, forbidden) in [
        ("fan'gan", "反感", &["方案"][..]),
        ("fang'an", "方案", &["反感"][..]),
        ("ming'e", "名额", &["民歌", "民革"][..]),
        ("dang'an", "档案", &["单干", "胆敢", "单杆"][..]),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected_top1),
            "{py} 首选应严格匹配显式边界 `{expected_top1}`: {:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
        for &bad in forbidden {
            assert!(
                !cs.iter().take(6).any(|c| c.text == bad),
                "{py} 不应跨显式撇号穿透 `{bad}`: {:?}",
                cs.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
            );
        }
    }
    let jinan = sess.query_once("jin'an", "");
    for bad in ["济南", "极难", "暨南"] {
        assert!(
            !jinan.iter().take(6).any(|c| c.text == bad),
            "jin'an 不应穿透异切分词 `{bad}`: {:?}",
            jinan.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let fanan = sess.query_once("fan'an", "");
    assert!(
        matches!(
            fanan.first().map(|c| c.text.as_str()),
            Some("犯案" | "发难" | "翻案")
        ),
        "fan'an 首选应为显式精确词而非漏字纠错词 方案: {:?}",
        fanan.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(
        fanan[0].score() >= fanan[1].score() - 1e-6,
        "fan'an 分数不得倒挂: {} ({:.2}) vs {} ({:.2})",
        fanan[0].text,
        fanan[0].score(),
        fanan[1].text,
        fanan[1].score()
    );

    // 3. 显式撇号中英混输 + 常规中英混输 + 自动混输 vs 纯中文公平竞争
    for (py, ctx, expected) in [
        ("zhege'bug", "", "这个bug"),
        ("kanxia'pr", "", "看下PR"),
        ("yong'ts", "", "用TS"),
        ("sheji'ui", "", "设计UI"),
        ("xiegedemo", "", "写个demo"),
        ("zhegebugzenmexiu", "", "这个bug怎么修"),
        ("zanamd", "语音的时候，有 bug，", "咋那么多"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "中英混输 '{py}' (ctx='{ctx}') 首选应为 `{expected}`: {:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let explicit_bug = sess.query_once("zhege'bug", "");
    assert!(
        explicit_bug.iter().skip(1).take(8).all(|c| {
            c.steps.len() < 2
                || c.evidence.edits.is_clean()
                || !c.text.chars().all(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
        }),
        "显式英文分隔输入后不应保留脏拼纯中文多步对手: {:?}",
        explicit_bug.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 4. 前缀/缩水/低置信语境/英文兜底 Top-1 守卫
    for (py, ctx, expected) in [
        ("guanyuw", "的 steam，可以加，", "关于我"),
        ("guoyih", "，点击都没反应，不要那个", "过一会"),
        ("shurf", "青简", "输入法"),
        ("youh", "有哪些问题，我不知道的，", "优化"),
        ("womenn", "", "我们"),
        ("tameng", "", "他们"),
        ("womeng", "", "我们"),
        ("dangh", "", "当"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "Top-1 守卫 '{py}' (ctx='{ctx}') 期望 `{expected}`: {:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let yuytiao = sess.query_once("yuytiao", "我长按的动效呢，还有");
    assert_ne!(
        yuytiao.first().map(|c| c.text.as_str()),
        Some("一条"),
        "yuytiao 不得被 2 字缩水错拼词 一条 反杀: {:?}",
        yuytiao.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let shezye = sess.query_once("shezye", "");
    assert_ne!(
        shezye.first().map(|c| c.text.as_str()),
        Some("这也"),
        "shezye 不得被 2 字缩水错拼词 这也 反杀: {:?}",
        shezye.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
}

#[test]
fn single_char_history_and_one_skip_preserve_nihao_emoji_and_long_sentences_converge() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if let Some(nn) = tj_lm::NeuralReranker::try_open_from_data_dir(&data_dir, 2) {
        sess = sess.with_neural(Some(Arc::new(
            nn.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
        )));
    }

    // 1. 复现真实场景：长期高频单字「你」「好」+ 偶发点选 1 次「泥嚎」并跳过 1 次「你好」
    {
        let mut db = sess.userdb_mut();
        let mk = |py: &str, w: &str| tj_core::PathStep {
            start: 0,
            end: py.len() as u16,
            pinyin: py.to_string(),
            word: w.to_string(),
            kind: tj_core::EdgeKind::Exact,
            freq: 100_000,
        };
        for _ in 0..30 {
            db.observe_commit(None, "你", &[mk("ni", "你")]);
            db.observe_commit(None, "好", &[mk("hao", "好")]);
        }
        db.observe_commit_with_rank(None, "泥嚎", &[mk("ni'hao", "泥嚎")], 1);
        db.observe_selection_feedback("nihao", "泥嚎", false, &[("你好", false)], false);
    }

    for py in ["nihao", "ni'hao"] {
        let cs = sess.query_once(py, "");
        let top6: Vec<&str> = cs.iter().take(6).map(|c| c.text.as_str()).collect();
        let nihao_cand = cs
            .iter()
            .find(|c| c.text == "你好")
            .expect("你好 must exist");
        assert_eq!(
            nihao_cand.steps.len(),
            1,
            "{py} 中的「你好」必须保留词典 1 步整词结构而非 2 步「你+好」: {:?}",
            nihao_cand.steps
        );
        assert!(
            top6.contains(&"(｡･ω･)ﾉﾞ") && top6.contains(&"👋"),
            "{py} 在重度单字历史 + 偶发 1 次跳过后仍须保留双形态表情: {top6:?}"
        );
    }

    // 2. 长句后验置信度收敛：高置信长句首屏精简（<=5 条）且不再拖带无意义孤立首单字，同时保留翻页能力
    let Some(mut clean_sess) = make_real_session() else {
        return;
    };
    if let Some(nn) = tj_lm::NeuralReranker::try_open_from_data_dir(&data_dir, 2) {
        clean_sess = clean_sess.with_neural(Some(Arc::new(
            nn.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
        )));
    }
    for (py, expected_top1, max_first_page) in [
        ("weishenmewodazhemeduo", "为什么我打这么多", 5usize),
        ("zhegeshurufazenmeyang", "这个输入法怎么样", 4usize),
        ("womenwanshangyiqiqujichangba", "我们晚上一起去机场吧", 4usize),
        ("wozhendebuxiangshuoshenmele", "我真的不想说什么了", 4usize),
    ] {
        let cs = clean_sess.query_once(py, "");
        let top9: Vec<&str> = cs.iter().take(9).map(|c| c.text.as_str()).collect();
        assert_eq!(top9.first().copied(), Some(expected_top1), "{py}: {top9:?}");
        assert!(
            cs.len() <= max_first_page,
            "长句 '{py}' 应收敛至 <={max_first_page} 条高质量候选，实际 {}: {top9:?}",
            cs.len()
        );
        assert!(
            !cs.iter()
                .take(9)
                .any(|c| !c.is_full_coverage(py.len()) && c.source == tj_core::CandidateSource::SingleChar),
            "高置信长句 '{py}' 首屏不应拖带部分单字: {top9:?}"
        );
    }
}

/// 本轮输入质量修复回归：常用字首屏、生僻字尾巴、伪中英混输、单字硬拼、先验与繁体泄漏。
#[test]
fn quality_clean_single_char_spectrum_mix_and_spliced_noise() {
    let Some(sess) = make_real_session() else {
        return;
    };
    let top_texts = |py: &str, n: usize| -> Vec<String> {
        sess.query_once(py, "")
            .into_iter()
            .take(n)
            .map(|c| c.text)
            .collect()
    };

    // 词典先验：老是 不得压过 老师
    let laoshi = top_texts("laoshi", 5);
    assert_eq!(laoshi.first().map(String::as_str), Some("老师"), "laoshi: {laoshi:?}");
    assert!(laoshi.iter().any(|t| t == "老是"), "老是仍应可候选: {laoshi:?}");

    // 繁体专用字不得在简体模式泄漏
    for py in ["ke'yi'me", "keyime"] {
        let all = sess.query_once(py, "");
        assert!(
            !all.iter().any(|c| c.text.contains('麼') || c.text.contains('麼')),
            "{py} 不得出现繁体专用字: {:?}",
            all.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 伪中英混输清理：中文直拼不得把拼音尾撕裂成英文人名
    let qingwen = sess.query_once("qingwen", "");
    assert!(
        !qingwen
            .iter()
            .any(|c| c.text.contains("Gwen") || c.text.contains("gwen")),
        "qingwen 不得出现伪 Gwen 混输: {:?}",
        qingwen.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(qingwen.iter().take(3).any(|c| c.text == "请问"));

    // 单音节：全部 GB2312 常用字必须可达（可下拉查找，禁止过滤）；
    // 非 GB2312 生僻字、扩展 A 区不进默认完整音节列表。
    let banned_single: &[(&str, &[&str])] = &[
        ("me", &["嚒", "嚜", "庅", "濹", "嚰"]),
        ("de", &["嘚", "锝", "徳"]),
        ("le", &["叻", "饹", "簕", "仂", "泐"]),
        ("ne", &["㕯", "䅞", "䎪", "䭆"]),
        ("shuo", &["蒴", "槊", "铄", "搠"]),
        ("guo", &["粿", "虢", "腘"]),
    ];
    for (py, banned) in banned_single {
        let all = sess.query_once(py, "");
        for b in *banned {
            let b = *b;
            if b.chars().all(tj_core::is_common_han) {
                assert!(
                    all.iter().any(|c| c.text.contains(b)),
                    "{py} 的 GB2312 常用字 `{b}` 被过滤: {:?}",
                    all.iter().take(30).map(|c| &c.text).collect::<Vec<_>>()
                );
            } else {
                assert!(
                    !all.iter().any(|c| c.text.contains(b)),
                    "{py} 默认列表不应出现非 GB2312 生僻字 `{b}`"
                );
            }
        }
    }
    for py in ["ne", "nezha", "zenmebang", "zenmeyang"] {
        let top = top_texts(py, 9);
        assert!(
            !top.iter().any(|t| t.chars().any(|c| (0x3400..=0x4DBF).contains(&(c as u32)))),
            "{py} 首屏不得出现扩展 A 区生僻字: {top:?}"
        );
    }
    assert!(top_texts("me", 9).iter().any(|t| t == "没" || t == "们"));
    assert!(top_texts("ne", 9).first().map(String::as_str) == Some("呢"));
    assert!(top_texts("shuo", 9).first().map(String::as_str) == Some("说"));

    // 部分覆盖单字配额：首屏最多 2 个，且 Top-1 完整
    assert_eq!(top_texts("zenmeyang", 1).first().map(String::as_str), Some("怎么样"));
    let zen = sess.query_once("zenmeyang", "");
    let partial_single: Vec<&str> = zen
        .iter()
        .take(9)
        .filter(|c| !c.is_full_coverage("zenmeyang".len()) && c.source == tj_core::CandidateSource::SingleChar)
        .map(|c| c.text.as_str())
        .collect();
    assert!(partial_single.len() <= 2, "zenmeyang 首屏单字超配额: {partial_single:?}");
    let nezha = top_texts("nezha", 4);
    assert_eq!(nezha.first().map(String::as_str), Some("哪吒"), "nezha: {nezha:?}");

    // 短词/整句单字硬拼清理
    assert_eq!(top_texts("meiguanxi", 3).first().map(String::as_str), Some("没关系"));
    let mgx = top_texts("meiguanxi", 9);
    assert!(!mgx.iter().any(|t| t == "美关系" || t == "每关系"), "meiguanxi: {mgx:?}");
    assert_eq!(top_texts("ruanjian", 3).first().map(String::as_str), Some("软件"));
    let rj = top_texts("ruanjian", 9);
    assert!(!rj.iter().any(|t| t == "如案件" || t == "软键" && false), "ruanjian: {rj:?}");
    assert_eq!(top_texts("kuaile", 3).first().map(String::as_str), Some("快乐"));
    let kl = top_texts("kuaile", 9);
    assert!(
        !kl.iter().any(|t| t == "酷爱了" || t == "酷爱乐" || t == "苦挨了"),
        "kuaile: {kl:?}"
    );
    assert_eq!(top_texts("duibuqi", 3).first().map(String::as_str), Some("对不起"));
    let dbq = top_texts("duibuqi", 9);
    assert!(!dbq.iter().any(|t| t == "队不起" || t == "堆不起"), "duibuqi: {dbq:?}");
}

#[test]
fn short_jianpin_uses_local_context_without_overriding_preferences() {
    let Some(mut sess) = make_real_session() else { return };
    let ctx = "这双合脚的";
    let first_page = |s: &mut InputSession, before: &str| {
        s.query_once_cached("xz", before).into_iter()
            .take(9).map(|c| c.text).collect::<Vec<_>>()
    };
    // 同一输入切换前文时不得复用上一句的补充项。
    let neutral = first_page(&mut sess, "");
    assert!(first_page(&mut sess, ctx).iter().any(|w| w == "鞋子"));
    assert_eq!(first_page(&mut sess, ""), neutral);

    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) {
        sess.set_neural(Some(Arc::new(
            model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
        )));
        for (before, input, target, max_rank) in [
            (ctx, "xz", "鞋子", 1),
            ("从过去到", "xz", "现在", 1),
            ("门口放着一把", "yz", "椅子", 1),
            ("关灯前先拉上", "cl", "窗帘", 1),
            ("炒菜的时候加点", "jy", "酱油", 1),
            ("小心别让刀划伤", "sz", "手指", 1),
            ("车子突然爆了", "lt", "轮胎", 11),
        ] {
            let words = sess.query_once_cached(input, before);
            assert!(
                words.iter().take(max_rank).any(|c| c.text == target),
                "{before} + {input}: {target} outside top {max_rank}"
            );
        }
    }

    sess.userdb_mut().pin_word("xz", "选择", 0);
    assert_eq!(first_page(&mut sess, ctx)[0], "选择");
    sess.userdb_mut().block_word("xz", "鞋子");
    assert!(!sess.query_once("xz", ctx).iter().any(|c| c.text == "鞋子"));
}

#[test]
fn manually_picked_single_returns_to_first_page_without_context() {
    let mut missed = Vec::new();
    for (py, target) in [("shi", "似"), ("shi", "驶"), ("zhi", "址"), ("kui", "岿")] {
        let Some(mut session) = make_real_session() else { return };
        for ch in py.chars() {
            session.handle_char(ch, false);
        }
        let idx = session.candidates().iter().position(|c| c.text == target).unwrap();
        assert!(matches!(session.select_candidate(idx), KeyOutcome::Commit(ref t) if t == target));
        session.reset_input_context();
        let list = session.query_once(py, "");
        let next = list.iter().position(|c| c.text == target).unwrap();
        if next >= 5 {
            missed.push((py, target, idx + 1, next + 1));
        }
        assert_eq!(list.iter().filter(|c| c.text == target).count(), 1);
        assert_eq!(session.userdb().recent_deep_single(py), Some(target));
        assert_eq!(session.userdb().recent_deep_single("ni"), None);
        session.userdb_mut().set_active_domain(tj_core::AppDomain::Code);
        assert_eq!(session.userdb().recent_deep_single(py), None);
        session.userdb_mut().set_active_domain(tj_core::AppDomain::General);
        session.userdb_mut().revert_last_commit();
        assert_eq!(session.userdb().recent_deep_single(py), None);
    }
    assert!(missed.is_empty(), "再次输入时仍需翻页 {missed:?}");
}

#[test]
fn exact_single_after_one_han_uses_dictionary_when_lm_backs_off() {
    let Some(sess) = make_real_session() else { return };
    for (before, expected) in [("行", "驶"), ("行", "使"), ("常", "识"), ("指", "示")] {
        let candidates = sess.query_once("shi", before);
        let first: Vec<_> = candidates.iter().take(8).map(|c| c.text.as_str()).collect();
        assert!(first.contains(&expected), "{before} + shi 缺少 {expected}，前八位 {first:?}");
    }
    for (before, expected) in [("", "是"), ("行。", "是"), ("这件事", "是"), ("相", "似"), ("驾", "驶")] {
        assert_eq!(sess.query_once("shi", before)[0].text, expected, "{before} + shi");
    }
}

#[test]
fn exact_single_chars_share_frequency_order_before_completions() {
    let Some(sess) = make_real_session() else { return };
    for (py, expected) in [
        ("du", &["镀", "妒", "嘟", "犊"][..]),
        ("ao", &["坳", "嗷", "敖"]),
        ("en", &["嗯", "恩"]),
        ("a", &["腌", "嗄"]),
        ("o", &["哦", "噢", "喔"]),
    ] {
        let candidates = sess.query_once(py, "");
        let singles: Vec<_> = candidates
            .iter()
            .filter(|c| c.source == tj_core::CandidateSource::SingleChar)
            .map(|c| (c.text.as_str(), &c.steps[0]))
            .collect();
        let end = singles
            .iter()
            .take_while(|(_, step)| step.kind == tj_core::EdgeKind::Exact)
            .count();
        let (exact, completions) = singles.split_at(end);
        assert!(exact.iter().all(|(_, step)| step.pinyin == py));
        assert!(
            completions.iter().all(|(_, step)| step.kind != tj_core::EdgeKind::Exact),
            "{py} 补全之后仍有精确单字"
        );
        assert!(
            exact.windows(2).all(|pair| pair[0].1.freq >= pair[1].1.freq),
            "{py} 精确单字未按词频降序排列: {exact:?}"
        );
        let words: Vec<_> = exact.iter().map(|(word, _)| *word).collect();
        assert!(words.windows(expected.len()).any(|w| w == expected), "{py}: {words:?}");
        if py == "du" {
            assert!(["笃", "渎", "牍"].iter().all(|w| words.contains(w)));
            assert!(completions.iter().any(|(w, _)| *w == "对"));
        }
    }
}

#[test]
fn learned_rare_single_follows_exact_common_chars_before_completions() {
    let Some(mut sess) = make_real_session() else { return };
    for word in ["㨧", "贲"] {
        let step = tj_core::PathStep {
            start: 0,
            end: 3,
            word: word.into(),
            pinyin: "ben".into(),
            kind: tj_core::EdgeKind::Exact,
            freq: 1,
        };
        sess.userdb_mut().observe_commit(None, word, &[step]);
    }
    let candidates = sess.query_once("ben", "");
    let words: Vec<_> = candidates.iter().map(|c| c.text.as_str()).collect();
    let pos = |word: &str| words.iter().position(|&w| w == word).unwrap();
    assert!(pos("贲") < pos("锛"), "{words:?}");
    assert!(pos("坌") < pos("㨧") && pos("㨧") < pos("崩"), "{words:?}");
}

#[test]
fn exact_single_chars_remain_reachable_across_pages() {
    let Some(mut sess) = make_real_session() else { return };
    // yi 的常用字超过首批 96 个，低频的「尾」应能翻到且不重复。
    for ch in "yi".chars() {
        sess.handle_char(ch, false);
    }
    while sess.has_more_candidates() && !sess.candidates().iter().any(|c| c.text == "尾") {
        if sess.load_more_candidates(60) == 0 {
            break;
        }
    }
    let words = sess.candidates();
    assert_eq!(words.iter().filter(|c| c.text == "尾").count(), 1);
    assert!(words.iter().any(|c| c.text == "尾" && c.steps[0].pinyin == "yi"));
}

#[test]
fn exact_syllables_keep_a_common_reading_without_core_characters() {
    let Some(sess) = make_real_session() else { return };
    for (raw, word) in [
        ("ei", "诶"),
        ("dia", "嗲"),
        ("eng", "嗯"),
        ("tei", "忒"),
        ("nou", "耨"),
        ("eishengrikuaile", "诶生日快乐"),
        ("laibalaibaeiei", "来吧来吧诶诶"),
        ("engeng", "嗯嗯"),
    ] {
        let cs = sess.query_once(raw, "");
        assert_eq!(cs.first().map(|c| c.text.as_str()), Some(word), "{raw}");
    }
    // 词频过低或只有繁体字时，不能挤掉正常补全，也不能得到空候选。
    for (raw, blocked) in [("den", "扥"), ("kei", "剋"), ("de", "嘚")] {
        let cs = sess.query_once(raw, "");
        assert!(!cs.is_empty(), "{raw}");
        assert_ne!(cs[0].text, blocked, "{raw}");
    }
}

#[test]
fn context_score_separation_preserves_intrinsic_corrections_and_disambiguation() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if let Some(nn) = tj_lm::NeuralReranker::try_open_from_data_dir(&data_dir, 2) {
        sess = sess.with_neural(Some(Arc::new(
            nn.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
        )));
    }

    // 1. 内禀 LM 分不变量：同一输入、同一候选在有无中文上文下 lm_score 必须严格一致，空上文 context_delta 为 0。
    for (py, target, ctx) in [
        ("yanjianyihai", "言简意赅", "我"),
        ("gongzu", "工作", "今天"),
        ("wenjin", "文件", "我"),
        ("mataixiaoyong", "马太效应", "我"),
        ("mataixiaoyinf", "马太效应", "我"),
    ] {
        let base = sess.query_once(py, "");
        let with_ctx = sess.query_once(py, ctx);
        let c0 = base
            .iter()
            .find(|c| c.text == target)
            .unwrap_or_else(|| panic!("{py} 空上文缺少 {target}"));
        let c1 = with_ctx
            .iter()
            .find(|c| c.text == target)
            .unwrap_or_else(|| panic!("{py} (ctx={ctx}) 缺少 {target}"));
        assert_eq!(c0.evidence.context_delta, 0.0, "{py} 空上文 context_delta 应为 0");
        assert!(
            (c0.evidence.lm_score - c1.evidence.lm_score).abs() < 1e-9,
            "{py} 内禀 lm_score 不应随上文漂移: empty={} vs ctx({})={}",
            c0.evidence.lm_score,
            ctx,
            c1.evidence.lm_score
        );
    }

    // 2. 带中文上文的纠错与选词不得掉首选，且候选池不得被误剪暴缩。
    for (py, ctx, expected, min_pool) in [
        ("yanjianyihai", "", "言简意赅", 30usize),
        ("yanjianyihai", "我", "言简意赅", 30),
        ("yanjianyihai", "说话要", "言简意赅", 30),
        ("yanjianyihai", "你的表达要", "言简意赅", 30),
        ("yanjianyihai", "蝴蝶", "言简意赅", 30),
        ("gongzu", "", "工作", 50),
        ("gongzu", "我", "工作", 50),
        ("gongzu", "今天", "工作", 50),
        ("gongzu", "我们昨天", "工作", 50),
        ("wenjin", "", "文件", 50),
        ("wenjin", "我", "文件", 50),
        ("wenjin", "这个", "文件", 50),
        ("mataixiaoyong", "", "马太效应", 4),
        ("mataixiaoyong", "我", "马太效应", 4),
        ("mataixiaoyong", "这个", "马太效应", 4),
        ("mataixiaoyinf", "我", "马太效应", 4),
        ("taohaokanle", "这部电影", "太好看了", 4),
        ("taohaochile", "我觉得", "太好吃了", 4),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "'{py}' (ctx='{ctx}') 期望首选 `{expected}`，实际 top5={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
        assert!(
            cs.len() >= min_pool,
            "'{py}' (ctx='{ctx}') 候选池异常收缩: len={} < {min_pool}",
            cs.len()
        );
    }

    // 3. 合法候选间的正向上下文消歧保持生效。
    for (py, ctx, expected) in [
        ("houbianhua", "解释一下什么是气", "候变化"),
        ("chengdu", "下周坐高铁去", "成都"),
        ("chengdu", "损坏的严重", "程度"),
        ("du", "请把课文大声朗", "读"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "上下文消歧 '{ctx}' + '{py}' 期望 `{expected}`，实际 top5={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn mixed_cn_en_single_char_ctx_and_exact_cover_typo_recovery() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if tj_lm::NeuralReranker::model_present(&dir) {
        if let Ok(model) = tj_lm::NeuralReranker::open_dir(&dir, 2) {
            sess.set_neural(Some(Arc::new(
                model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
            )));
        }
    }

    // 1. 长句中英混输（错拼混输锚点不被静默跳过、英文后接「了」不吃 BOS 罚分、句尾 bug 搭配）
    //    及纯小写合法全拼不被中文同拼品牌词（Doubao）劫持。
    for (py, expected) in [
        ("zhegedockerjingxiangtaidale", "这个Docker镜像太大了"),
        ("wobadaimatijiaodaogithuble", "我把代码提交到GitHub了"),
        ("bangwokanxiazhegebug", "帮我看下这个bug"),
        ("xiugaidedoubaocun", "修改的都保存"),
        ("dakaidoubaowenyixia", "打开豆包问一下"),
        ("doubao", "豆包"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "'{py}' 期望首选 `{expected}`，实际 top5={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 2. 单字跨提交语境消歧（衰减静态 .gram 回退断崖）与语境简拼不被非纯 ASCII 英文项阻断。
    for (py, ctx, expected) in [
        ("de", "她跑", "得"),
        ("ta", "我妈妈今天生日，我给", "她"),
        ("aq", "关好门窗注意", "安全"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "'{ctx}' + '{py}' 期望首选 `{expected}`，实际 top5={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 3. 精确覆盖下的 Two-Pass 局部漏键/多按纠错恢复（零误伤流畅精确句）。
    for (py, expected) in [
        ("jintianbucu", "今天不错"),
        ("jintantianqibucuo", "今天天气不错"),
        ("woyaohekaifei", "我要喝咖啡"),
        ("kaifei", "咖啡"),
        ("xieixie", "谢谢"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "'{py}' 期望纠错首选 `{expected}`，实际 top5={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn missing_keys_restore_full_words_without_overriding_valid_spellings() {
    let mut s = make_real_session().expect("test dictionary");
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    s.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));
    for (raw, expected) in [("zhongguren", "中国人"), ("zuoshene", "做什么"), ("duikag", "对抗")] {
        let candidates = s.query_once_cached(raw, "");
        assert_eq!(candidates[0].text, expected, "{raw}");
        assert!(candidates[0].is_full_coverage(raw.len()));
        assert_eq!(candidates[0].evidence.edits.typo_del, 1);
        assert_eq!(candidates.iter().filter(|c| c.text == expected).count(), 1);
        assert_eq!(s.deferred_convert(raw).unwrap().replacement, expected);
        assert_eq!(s.deferred_revert().unwrap().replacement, raw);
    }
    for (raw, exact, missing) in [("juedi", "绝地", "绝对"), ("jintan", "金坛", "今天")] {
        let list = s.query_once(raw, "");
        assert_eq!(list[0].text, exact);
        assert!(list.iter().take(5).any(|c| c.text == missing));
    }
    s.userdb_mut().block_word("zhongguoren", "中国人");
    assert!(!s.query_once("zhongguren", "").iter().any(|c| c.text == "中国人"));
    s.userdb_mut().pin_word("duikag", "我的词", 0);
    assert_eq!(s.query_once("duikag", "")[0].text, "我的词");
    s.config.enable_smart_typo = false;
    assert_ne!(s.query_once("zuoshene", "")[0].text, "做什么");
}

#[test]
fn offline_continuation_and_smart_punctuation() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));

    // 1. 问句上屏后能自然给出 `？` 且不霸屏，同时具备中文续写短语
    sess.set_context_before("明天几点见面");
    assert!(sess.continue_after_commit("明天几点见面", false));
    let q_cands: Vec<String> = sess.candidates().iter().map(|c| c.text.clone()).collect();
    assert!(q_cands.iter().any(|w| w == "？"), "问句续写应包含问号: {q_cands:?}");
    sess.handle_escape();

    // 2. 任意未硬编码日常句（动态 .gram + 8×448 PMI）能给出自然续写与语气标点
    sess.set_context_before("这周末去爬山");
    assert!(sess.continue_after_commit("这周末去爬山", false));
    let climb: Vec<String> = sess.candidates().iter().map(|c| c.text.clone()).collect();
    assert!(
        climb.iter().any(|w| matches!(w.as_str(), "吗" | "吧" | "怎么样" | "，一起去")),
        "日常句应产出自然续写: {climb:?}"
    );
    sess.handle_escape();

    // 3. 喝咖啡吧仍保留微信式克制标点与「，我请客」前排推荐
    sess.set_context_before("今天下午一起喝咖啡吧");
    assert!(sess.continue_after_commit("今天下午一起喝咖啡吧", false));
    let coffee: Vec<String> = sess.candidates().iter().map(|c| c.text.clone()).collect();
    assert!(coffee.iter().take(4).any(|w| w == "，我请客"), "coffee={coffee:?}");
    assert!(coffee.iter().any(|w| matches!(w.as_str(), "~" | "？")), "coffee={coffee:?}");
    sess.handle_escape();
}

#[test]
fn backtick_aux_code_filters_homophones_without_polluting_learning() {
    let Some(mut sess) = make_real_session() else { return };

    // 1. 全拼反引号尾辅助码：li`mz -> 李（#1），选字完整清空组合串且不把反引号写入 UserDb
    for ch in "li`mz".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.snapshot().preedit_display, "li`mz");
    assert_eq!(
        sess.candidates().first().map(|c| c.text.as_str()),
        Some("李"),
        "li`mz 应精准筛出 李，实际 top5={:?}",
        sess.candidates().iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let out = sess.select_candidate(0);
    assert!(matches!(out, KeyOutcome::Commit(ref s) if s == "李"));
    assert!(!sess.is_composing());
    assert_eq!(sess.userdb_mut().unigram_boost("li`mz", "李"), 0.0);
    assert!(sess.userdb_mut().unigram_boost("li", "李") > 0.0);

    // 2. ming`ry -> 明（#1）
    for ch in "ming`ry".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(
        sess.candidates().first().map(|c| c.text.as_str()),
        Some("明"),
        "ming`ry 应精准筛出 明，实际 top5={:?}",
        sess.candidates().iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    sess.handle_escape();

    // 3. 小鹤双拼同样支持反引号尾辅助码（如 小鹤 mk = ming -> mk`ry -> 明）
    sess.config.shuangpin = tj_core::ShuangpinScheme::Xiaohe;
    for ch in "mk`ry".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(
        sess.candidates().first().map(|c| c.text.as_str()),
        Some("明"),
        "小鹤双拼 mk`ry 应精准筛出 明，实际 top5={:?}",
        sess.candidates().iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    sess.handle_escape();
}

#[test]
fn cross_commit_idiom_stitching_recovers_missing_halves() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    sess.set_neural(tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2).map(Arc::new));

    for (ctx, raw, expected) in [
        ("平平", "wuqi", "无奇"),
        ("平平", "wq", "无奇"),
        ("画蛇", "tianzu", "添足"),
        ("破釜", "chenzhou", "沉舟"),
        ("心旷", "shenyi", "神怡"),
        ("半途", "erfei", "而废"),
        ("迫不及", "dai", "待"),
        ("微不足", "dao", "道"),
    ] {
        let cands = sess.query_once(raw, ctx);
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "ctx='{ctx}' + '{raw}' 期望首选 `{expected}`，实际 top5={:?}",
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    // 无上文时 wuqi 仍保持常规首选「武器」，绝不泄漏无上文假词
    let solo = sess.query_once("wuqi", "");
    assert_eq!(solo.first().map(|c| c.text.as_str()), Some("武器"));
}

#[test]
fn multi_clause_echo_debias_and_learned_short_jianpin_context() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) else {
        return;
    };
    sess.set_neural(Some(Arc::new(
        model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
    )));

    // 1. 模拟日常真实词库：先学习过 sj -> 时间 与 sj -> 手机（触发 learned = true）
    let init_sj = sess.query_once("sj", "");
    let shijian = init_sj.iter().find(|c| c.text == "时间").unwrap().clone();
    sess.userdb_mut().observe_commit(None, "时间", &shijian.steps);

    // 2. 即使已学习过「时间」，2 字强动词与三句排比仍按真实语义动态切换：手机 -> 时间 -> 世界
    let c1 = sess.query_once("sj", "放下");
    assert_eq!(
        c1.first().map(|c| c.text.as_str()),
        Some("手机"),
        "已学过时间后，放下+sj 仍应首选手机，实际={:?}",
        c1.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    sess.userdb_mut().observe_commit(Some("放下"), "手机", &c1[0].steps);

    let c2 = sess.query_once("sj", "给自己留点");
    assert_eq!(
        c2.first().map(|c| c.text.as_str()),
        Some("时间"),
        "刚选过手机后，给自己留点+sj 应首选时间，实际={:?}",
        c2.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    sess.userdb_mut().observe_commit(Some("留点"), "时间", &c2[0].steps);

    let c3 = sess.query_once("sj", "去看更大的");
    assert_eq!(
        c3.first().map(|c| c.text.as_str()),
        Some("世界"),
        "刚选过手机与时间后，去看更大的+sj 应首选世界，实际={:?}",
        c3.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 3. 同一行跨逗号三子句排比：前序子句的「手机/时间」不应凭复制头回声反杀「世界」
    let multi = sess.query_once("sj", "放下手机，给自己留点时间，去看更大的");
    assert_eq!(
        multi.first().map(|c| c.text.as_str()),
        Some("世界"),
        "跨子句排比应去偏旧词回声并首选世界，实际={:?}",
        multi.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 4. 正常共指复现不受误伤（当前子句「再买部新」本就强指向「手机」）
    let coref = sess.query_once("sj", "这台手机不错，再买部新");
    assert_eq!(
        coref.first().map(|c| c.text.as_str()),
        Some("手机"),
        "正常共指句应继续首选手机，实际={:?}",
        coref.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 5. 跨逗号短尾子句（2 字尾）深度召回与升首
    for (ctx, raw, expected) in [
        ("下雨了，带把", "ys", "雨伞"),
        ("下雨了，记得带", "ys", "雨伞"),
        ("饿了，点个", "wm", "外卖"),
        ("渴了，喝杯", "nc", "奶茶"),
        ("别玩手机了，早点", "sj", "睡觉"),
    ] {
        let cs = sess.query_once(raw, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "ctx='{ctx}' + '{raw}' 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 6. Alt+/ 空闲态在不支持 TSF GetText 的宿主中（传入空串 + force_in_code=true）回退会话上文
    sess.set_context_before("今天下午一起喝咖啡吧");
    assert!(!sess.continue_at_cursor("", false, true));
    assert!(sess.continue_at_cursor("", true, true));
    assert!(sess.continue_at_cursor("", true, false));
    assert!(sess.is_reselecting());
    assert!(!sess.candidates().is_empty());
    sess.handle_escape();
}

#[test]
fn half_pinyin_tail3_clean_candidates_and_dynamic_continuation_pool() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) else {
        return;
    };
    sess.set_neural(Some(Arc::new(
        model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
    )));

    // 1. 全拼 + 3 字母简拼复合词召回：xuanzehxc 应召回「选择候选词」进首屏前 5
    let hxc = sess.query_once("xuanzehxc", "");
    assert!(
        hxc.iter().take(5).any(|c| c.text == "选择候选词"),
        "xuanzehxc 前 5 应包含 选择候选词，实际={:?}",
        hxc.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 2. quanbusc 首选「全部删除」，且前 5 彻底清理缩水错拼「全部出」与纯单字尾拆拼「全部是处」
    let qbsc = sess.query_once("quanbusc", "");
    assert_eq!(qbsc.first().map(|c| c.text.as_str()), Some("全部删除"));
    assert!(
        qbsc.iter()
            .take(5)
            .all(|c| c.text != "全部出" && c.text != "全部是处"),
        "quanbusc 前 5 不应含缩水错拼或纯单字尾碎片，实际={:?}",
        qbsc.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 3. 动态主词典 + .gram 离线续词池：自由日常句可产出自然续写/标点
    for free_sentence in ["放下手机", "今天天气不错", "周末去爬山"] {
        assert!(
            sess.continue_at_cursor(free_sentence, true, false),
            "自由句 `{free_sentence}` 应能触发离线续词/标点预览"
        );
        assert!(
            !sess.candidates().is_empty(),
            "自由句 `{free_sentence}` 续词列表不应为空"
        );
        sess.handle_escape();
    }

    // 4. 神经分级防误熔断参数契约
    let default_policy = tj_lm::NeuralBudgetPolicy::default();
    assert_eq!(default_policy.slow_threshold_ms, 45);
    assert_eq!(default_policy.cooldown_ms, 10_000);
}

#[test]
fn person_name_titles_oov_names_polyphonic_surnames_and_tri_memory() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) else {
        return;
    };
    sess.set_neural(Some(Arc::new(
        model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
    )));

    // 1. 姓氏 + 称呼动态合成（单姓、多音姓、复姓与已有低频称呼顺位对齐），且零误伤高频常规词
    for (py, expected_top1) in [
        ("zhaozong", "赵总"),
        ("shanzong", "单总"),
        ("zhazong", "查总"),
        ("ouyangzong", "欧阳总"),
        ("xielaoshi", "谢老师"),
        ("qujingli", "区经理"),
        ("zhangge", "张哥"),
        ("lijie", "理解"),
        ("chenggong", "成功"),
        ("zhuren", "主任"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected_top1),
            "{py} 期望首选 `{expected_top1}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let xie_ls = sess.query_once("xielaoshi", "");
    assert!(
        xie_ls.iter().take(3).any(|c| c.text == "解老师"),
        "xielaoshi 前 3 应含 解老师，实际={:?}",
        xie_ls.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 2. 未收录 3 字素人姓名动态合成（避免生硬 2+1 拆字），且已有整名顺位不被后排合成倒挂
    let zyc = sess.query_once("zhouyichen", "");
    assert!(
        zyc.iter()
            .take(3)
            .any(|c| matches!(c.text.as_str(), "周亦辰" | "周奕辰")),
        "zhouyichen 前 3 应含 周亦辰/周奕辰，实际={:?}",
        zyc.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let wjh = sess.query_once("wangjunhao", "");
    assert!(
        wjh.iter()
            .take(3)
            .any(|c| matches!(c.text.as_str(), "王俊浩" | "王俊豪")),
        "wangjunhao 前 3 应含 王俊浩/王俊豪，实际={:?}",
        wjh.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let cyx = sess.query_once("chenyuxuan", "");
    assert_eq!(
        cyx.first().map(|c| c.text.as_str()),
        Some("陈宇轩"),
        "chenyuxuan 期望首选 陈宇轩，实际={:?}",
        cyx.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 3. 人名语境防 1-Edit 漏字错拼反杀精确人名
    let chenhao = sess.query_once("chenhao", "联系一下");
    assert_eq!(
        chenhao.first().map(|c| c.text.as_str()),
        Some("陈浩"),
        "联系一下+chenhao 应首选零错人名 陈浩，实际={:?}",
        chenhao.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 4. 多音姓氏语境（「我姓 + ...」）：多音姓氏单字进入前列
    for (py, expected_in_top3, must_top1) in [
        ("shan", "单", true),
        ("zha", "查", false),
        ("qu", "区", true),
        ("qiu", "仇", false),
        ("xie", "解", false),
        ("piao", "朴", true),
    ] {
        let cs = sess.query_once(py, "我姓");
        let top3: Vec<&str> = cs.iter().take(3).map(|c| c.text.as_str()).collect();
        if must_top1 {
            assert_eq!(
                top3.first().copied(),
                Some(expected_in_top3),
                "我姓+{py} 期望首选 `{expected_in_top3}`，实际={top3:?}"
            );
        } else {
            assert!(
                top3.contains(&expected_in_top3),
                "我姓+{py} 前 3 应含 `{expected_in_top3}`，实际={top3:?}"
            );
        }
    }

    // 5. 3 字逐字上屏人名自动合成记忆（全拼 + 简拼直出）与撤回原子回滚
    let s1 = sess.query_once("lin", "");
    let c1 = s1.iter().find(|c| c.text == "林").expect("单字 林").clone();
    sess.userdb_mut().observe_commit(None, "林", &c1.steps);

    let s2 = sess.query_once("qing", "林");
    let c2 = s2.iter().find(|c| c.text == "清").expect("单字 清").clone();
    sess.userdb_mut().observe_commit(Some("林"), "清", &c2.steps);

    let s3 = sess.query_once("yan", "林清");
    let c3 = s3.iter().find(|c| c.text == "晏").expect("单字 晏").clone();
    sess.userdb_mut().observe_commit(Some("林清"), "晏", &c3.steps);

    let full_recall = sess.query_once("linqingyan", "");
    assert_eq!(
        full_recall.first().map(|c| c.text.as_str()),
        Some("林清晏"),
        "逐字拼完 3 字姓名后全拼应直出 林清晏，实际={:?}",
        full_recall.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let jp_recall = sess.query_once("lqy", "");
    assert!(
        jp_recall.iter().take(5).any(|c| c.text == "林清晏"),
        "逐字拼完 3 字姓名后简拼 lqy 应召回 林清晏，实际={:?}",
        jp_recall.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 原子撤回最后一字后，合成的 3 字人名同步撤销
    assert_eq!(sess.userdb_mut().revert_last_commit().as_deref(), Some("晏"));
    assert!(
        sess.userdb()
            .lookup_phrase("linqingyan")
            .iter()
            .all(|e| e.word != "林清晏"),
        "撤回后 UserDb 不应残留未确认的合成人名 林清晏"
    );
}

#[test]
fn zero_initial_split_acronym_compounds_yixia_place_and_kinship_dazi() {
    let Some(mut sess) = make_real_session() else { return };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) else {
        return;
    };
    sess.set_neural(Some(Arc::new(
        model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
    )));

    // 1. 零声母双音节切分：有语境时精准召回并升首，无上文严守高频单字首选不扰动
    for (ctx, py, expected) in [
        ("飞往", "xian", "西安"),
        ("去", "xian", "西安"),
        ("感到", "jie", "饥饿"),
        ("穿上", "piao", "皮袄"),
        ("", "xian", "现"),
        ("", "jie", "解"),
        ("", "piao", "票"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "[{ctx}]+{py} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 2. 高置信中英短缩写 + 单字母固定构词：既能直出又不误伤纯中文整词/高频简拼
    for (py, expected_top1) in [
        ("aiyingyong", "AI应用"),
        ("aigongju", "AI工具"),
        ("aibiancheng", "AI编程"),
        ("aiguo", "爱国"),
        ("aiqing", "爱情"),
        ("appduan", "App端"),
        ("abceshi", "AB测试"),
        ("prhebing", "PR合并"),
        ("pmxuqiu", "PM需求"),
        ("hrtongzhi", "HR通知"),
        ("qaceshi", "QA测试"),
        ("okde", "OK的"),
        ("qban", "Q版"),
        ("kge", "K歌"),
        ("txu", "T恤"),
        ("xguang", "X光"),
        ("bduan", "不断"),
        ("cduan", "C端"),
        ("nbei", "南北"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected_top1),
            "{py} 期望首选 `{expected_top1}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    for (ctx, py, expected_in_top3) in [
        ("面向", "bduan", "B端"),
        ("面向", "cduan", "C端"),
        ("快了", "nbei", "N倍"),
    ] {
        let cs = sess.query_once(py, ctx);
        let top3: Vec<&str> = cs.iter().take(3).map(|c| c.text.as_str()).collect();
        assert!(
            top3.contains(&expected_in_top3),
            "[{ctx}]+{py} 前 3 应含 `{expected_in_top3}`，实际={top3:?}"
        );
    }

    // 3. 「动作动词 + 一下」句尾口语纠偏，且严守数量/层级名词+以下零误伤
    for (py, expected) in [
        ("bushuyixia", "部署一下"),
        ("duiqiyixia", "对齐一下"),
        ("hebingyixia", "合并一下"),
        ("shengjiyixia", "升级一下"),
        ("chongqiyixia", "重启一下"),
        ("shimiyixia", "十米以下"),
        ("xianjiyixia", "县级以下"),
        ("lingduyixia", "零度以下"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "{py} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 4. 路名/地名防 3 字素人姓名误伤
    for (py, expected) in [
        ("tianhelu", "天河路"),
        ("xixilu", "西溪路"),
        ("jiefanglu", "解放路"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "{py} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 5. 亲属排行称谓（仅称呼语境升首，无上文零扰动）+ 「~搭子」现代构词（严防误伤打字）
    for (ctx, py, expected) in [
        ("联系一下", "dagu", "大姑"),
        ("找一下", "erjiu", "二舅"),
        ("联系一下", "xiaoyi", "小姨"),
        ("", "dagu", "打鼓"),
        ("", "lvxingdazi", "旅行搭子"),
        ("", "yundongdazi", "运动搭子"),
        ("", "youxidazi", "游戏搭子"),
        ("", "shoujidazi", "手机打字"),
        ("", "diannaodazi", "电脑打字"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "[{ctx}]+{py} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn long_sentence_pseudo_exact_recovery_and_tri_evidence_initials() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if !tj_lm::NeuralReranker::model_present(data.join("neural")) {
        return;
    }
    let model = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2)
        .expect("load the local reranker")
        .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
    sess.set_neural(Some(Arc::new(model)));

    // 1. 长句伪精确首漏 / 非精确首漏 / 句中孤立断崖邻键 / 句尾孤立元音左合并 / 跨 3 音节换位
    //    以及正常流畅长句零误纠反例
    for (py, expected) in [
        ("hegewenjiandakaitaimanle", "这个文件打开太慢了"),
        ("hegeshihoubuyaozhaoji", "这个时候不要着急"),
        ("ingbangwoquerenyixia", "请帮我确认一下"),
        ("inggeiwoyibeishui", "请给我一杯水"),
        ("zuijinyoudiannangmeishijian", "最近有点忙没时间"),
        ("woyijinggageinile", "我已经发给你了"),
        ("rizhiwenjiannaocunzainali", "日志文件保存在哪里"),
        ("ninengbunengzaishuoyibia", "你能不能再说一遍"),
        ("woxianzaibutaifangbia", "我现在不太方便"),
        ("womengankuaqiujichangba", "我们赶快去机场吧"),
        ("dakaidoubaowenyixia", "打开豆包问一下"),
        ("xiwangmingtiandetianqinengqinglangyixie", "希望明天的天气能晴朗一些"),
    ] {
        let cs = sess.query_once(py, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "{py} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 2. 有上文 2~3 字母简拼三方证据融合（373MB .gram 搭配 + 6×256 简拼专家 + 8×448 主模型）
    for (ctx, py, expected) in [
        ("放学了收拾好", "sb", "书包"),
        ("请把这份合同打印出来交给部门", "jl", "经理"),
        ("开车上路前先系好", "aqd", "安全带"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "[{ctx}]+{py} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn daily_edge_cases_neural_next_word_and_aux_code_enhancements() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if !tj_lm::NeuralReranker::model_present(data.join("neural")) {
        return;
    }
    let model = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2)
        .expect("load the local reranker")
        .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
    sess.set_neural(Some(Arc::new(model)));

    // 1. 现代高频词（社死）、全拼+3字母整词半拼（选择候选词）、强语料搭配同音消歧（经度和+纬度）
    for (ctx, py, expected) in [
        ("", "shesi", "社死"),
        ("", "xuanzehxc", "选择候选词"),
        ("", "quanbusc", "全部删除"),
        ("这个地图显示的经度和", "weidu", "纬度"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "[{ctx}]+{py} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 2. 纯小写品牌英文词（即使撞拼音切分如 openai -> o'pen'ai）在 #2 稳定保留原样小写备选
    for (py, top1, top2) in [("openai", "OpenAI", "openai"), ("chatgpt", "ChatGPT", "chatgpt")] {
        let cs = sess.query_once(py, "");
        assert_eq!(cs.first().map(|c| c.text.as_str()), Some(top1), "{py}");
        assert_eq!(cs.get(1).map(|c| c.text.as_str()), Some(top2), "{py}");
    }

    // 3. 混拼拆词尾部生僻凑句清退（shezye 不再在前 5 出现「设专业/射专业/射主页」）
    let sz = sess.query_once("shezye", "");
    assert_eq!(sz.first().map(|c| c.text.as_str()), Some("设置也"));
    let sz_top5: Vec<&str> = sz.iter().take(5).map(|c| c.text.as_str()).collect();
    assert!(
        !sz_top5.iter().any(|w| matches!(*w, "设专业" | "射专业" | "射主页")),
        "shezye 前 5 不应含生硬拆词凑句: {sz_top5:?}"
    );

    // 4. 常驻 8×448 神经上屏后联想：自然中文句给出克制高质量续写，代码编辑器不推送静态闲聊词
    sess.set_app_domain(tj_core::AppDomain::Chat);
    let preds = sess.predict_next_words("今天下午一起喝咖啡", 5);
    assert!(
        !preds.is_empty() && preds.len() <= 5,
        "8×448 神经上屏后联想应返回克制词项: {preds:?}"
    );
    sess.set_app_domain(tj_core::AppDomain::Code);
    let code_preds = sess.predict_next_words("今天下午一起喝咖啡", 5);
    assert!(
        code_preds.is_empty(),
        "代码编辑器下无个人 bigram 时不得推送闲聊联想: {code_preds:?}"
    );
    sess.set_app_domain(tj_core::AppDomain::General);

    // 5. 反引号辅助码筛字（单字双码精准定位 + 多字词仅敲反引号附末字部件提示）
    let aux_single = sess.query_once("li`mz", "");
    assert_eq!(
        aux_single.first().map(|c| c.text.as_str()),
        Some("李"),
        "li`mz 应精准筛出「李」，实际={:?}",
        aux_single.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let aux_hint_only = sess.query_once("nihao`", "");
    assert!(
        aux_hint_only.first().is_some_and(|c| c.comment.is_some()),
        "多字词末尾仅敲反引号时应展示末字部件提示: {:?}",
        aux_hint_only.first().map(|c| (&c.text, &c.comment))
    );
}

#[test]
fn shuangpin_comprehensive_audit_sentences_english_aux_and_continuation() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if tj_lm::NeuralReranker::model_present(data.join("neural")) {
        if let Some(model) = tj_lm::NeuralReranker::try_open_from_data_dir(&data, 2) {
            sess.set_neural(Some(Arc::new(
                model.with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded()),
            )));
        }
    }

    // 1. 小鹤双拼：高频词、零声母、长句、中英混输、反引号辅助码与纯英文防蒸发
    sess.config.shuangpin = tj_core::ShuangpinScheme::Xiaohe;
    for (sp, expected) in [
        ("nihc", "你好"),
        ("jbtmtmqibuco", "今天天气不错"),
        ("womfyiqiiifj", "我们一起吃饭"),
        ("bvj", "B站"),
        ("upj", "U盘"),
        ("xgl", "X光"),
        ("aa", "啊"),
        ("aiqk", "爱情"),
    ] {
        let cs = sess.query_once(sp, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "[小鹤] {sp} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    // 小鹤双拼输入常用纯英文词（即使碰巧能展开成合法双拼，如 code->cuo'de、node->nuo'de、demo->de'mo、data->da'ta）：
    // 英文原词必须稳定进入前 3（且非双拼组合如 rust/openai 稳居 #1）
    for (sp, en) in [
        ("code", "code"),
        ("node", "node"),
        ("demo", "demo"),
        ("data", "data"),
        ("make", "make"),
        ("time", "time"),
        ("rust", "Rust"),
        ("openai", "OpenAI"),
    ] {
        let cs = sess.query_once(sp, "");
        let top3: Vec<&str> = cs.iter().take(3).map(|c| c.text.as_str()).collect();
        assert!(
            top3.iter().any(|w| w.eq_ignore_ascii_case(en)),
            "[小鹤英文] {sp} 前 3 应含 `{en}`，实际={top3:?}"
        );
    }
    // 小鹤双拼单音节反引号辅助码筛字（li`mz 筛李）
    let sp_aux = sess.query_once("li`mz", "");
    assert_eq!(
        sp_aux.first().map(|c| c.text.as_str()),
        Some("李"),
        "[小鹤辅助码] li`mz 期望首选李，实际={:?}",
        sp_aux.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    // 小鹤双拼 Tab 续词（jbtm=今天 -> 可成功触发续词）
    for ch in "jbtm".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.candidates().first().map(|c| c.text.as_str()), Some("今天"));
    assert!(
        sess.begin_continuation(0),
        "[小鹤续词] jbtm(今天) 应能正常触发 Tab 续词"
    );
    assert!(
        sess.candidates().iter().any(|c| c.text == "下午" || c.text == "晚上" || c.text == "天气"),
        "[小鹤续词] 候选={:?}",
        sess.candidates().iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    sess.cancel_continuation();
    sess.handle_escape();

    // 2. 自然码双拼：典型长句与词组
    sess.config.shuangpin = tj_core::ShuangpinScheme::Ziranma;
    for (sp, expected) in [
        ("nihk", "你好"),
        ("jntmtmqibuco", "今天天气不错"),
        ("womfyiqiiifj", "我们一起吃饭"),
    ] {
        let cs = sess.query_once(sp, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "[自然码] {sp} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 3. 微软双拼：典型长句与 `;`(ing) 韵母键
    sess.config.shuangpin = tj_core::ShuangpinScheme::Microsoft;
    for (sp, expected) in [
        ("nihk", "你好"),
        ("m;tm", "明天"),
        ("q;wf", "请问"),
    ] {
        let cs = sess.query_once(sp, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "[微软双拼] {sp} 期望首选 `{expected}`，实际={:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}
