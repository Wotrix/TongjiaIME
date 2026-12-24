use std::path::Path;
use std::sync::Arc;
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
fn test_composition_partial_commit_and_backspace_undo() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    for ch in "jintiantianqibucuo".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let snap = sess.snapshot();
    assert_eq!(snap.candidates[0].text, "今天天气不错");
    assert_eq!(snap.active_pinyin_display, "jin'tian'tian'qi'bu'cuo");

    // 选中前缀词 "今天天气"（逐段定稿），剩余 "bucuo" 自动以 "今天天气" 为上下文继续解码！
    let prefix_idx = snap
        .candidates
        .iter()
        .position(|c| c.text == "今天天气")
        .expect("should have prefix candidate 今天天气");
    assert_eq!(sess.select_candidate(prefix_idx), KeyOutcome::Consumed);

    let snap2 = sess.snapshot();
    assert_eq!(snap2.confirmed_prefix, "今天天气");
    assert_eq!(snap2.raw_active_input, "bucuo");
    assert_eq!(snap2.candidates[0].text, "不错");

    // 按空格完成整句上屏
    assert_eq!(
        sess.handle_char(' ', false),
        KeyOutcome::Commit("今天天气不错".into())
    );
    assert!(!sess.is_composing());
}

#[test]
fn test_wetype_punctuation_and_vmode_and_user_learning() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 组合态逗号：提交首选 + 中文逗号
    for ch in "nihao".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(
        sess.handle_char(',', false),
        KeyOutcome::Commit("你好，".into())
    );

    // 2. 组合态句点：纯中文词句直接提交首选 + 中文句号；英文/域名（如 github. / www.）并入组合支持域名与文件名补全
    for ch in "nihao".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(
        sess.handle_char('.', false),
        KeyOutcome::Commit("你好。".into())
    );
    for ch in "github.".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(sess.snapshot().active_pinyin_display, "github.");
    assert_eq!(sess.handle_escape(), KeyOutcome::Consumed);

    // 3. 数字后句点与冒号自动半角（3.14 / 12:30）
    assert_eq!(sess.handle_char('3', false), KeyOutcome::PassThrough);
    assert_eq!(sess.handle_char('.', false), KeyOutcome::PassThrough);
    assert_eq!(sess.handle_char('2', false), KeyOutcome::PassThrough);
    assert_eq!(sess.handle_char(':', false), KeyOutcome::PassThrough);

    // 3.5 未映射到全角表的 ASCII 符号在中文非组合态下必须原样直出，绝不能被吞成空串！
    for sym in ['-', '=', '+', '/', '*', '@', '#', '%', '&', '|', '~', '`', '{', '}'] {
        assert_eq!(
            sess.handle_char(sym, false),
            KeyOutcome::Commit(sym.to_string()),
            "bare punctuation '{}' must commit itself instead of empty string",
            sym
        );
    }
    // 中文标点下 $ (Shift+4) 输出人民币符号 ￥
    assert_eq!(sess.handle_char('$', true), KeyOutcome::Commit("￥".into()));
    // 直角引号开关开启时，双引号/单引号输出 「」 / 『』
    sess.config.corner_quotes = true;
    assert_eq!(sess.handle_char('"', true), KeyOutcome::Commit("「".into()));
    assert_eq!(sess.handle_char('"', true), KeyOutcome::Commit("」".into()));
    assert_eq!(sess.handle_char('\'', false), KeyOutcome::Commit("『".into()));
    assert_eq!(sess.handle_char('\'', false), KeyOutcome::Commit("』".into()));
    sess.config.corner_quotes = false;
    // 组合态下按未映射标点（如 nihao + '+'）应提交中文词并保留原符号
    for ch in "nihao".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(
        sess.handle_char('+', false),
        KeyOutcome::Commit("你好+".into())
    );

    // 4. V 模式计算器 + 人民币大写
    for ch in "v12*3".chars() {
        sess.handle_char(ch, false);
    }
    let vsnap = sess.snapshot();
    assert_eq!(vsnap.candidates[0].text, "36");
    assert_eq!(vsnap.candidates[1].text, "12*3=36");
    assert_eq!(vsnap.candidates[2].text, "叁拾陆元整");
    sess.handle_escape();

    // 5. 软撇号 xi'an -> 西安（不截断造句）
    for ch in "xi'an".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.snapshot().candidates[0].text, "西安");
    sess.handle_escape();

    // 6. 右键置顶与屏蔽闭环
    sess.userdb_mut().pin_word("nihao", "拟好", 0);
    let pinned = sess.query_once("nihao", "");
    assert_eq!(pinned[0].text, "拟好");
    sess.userdb_mut().unpin_word("nihao", "拟好");
    sess.userdb_mut().block_word("nihao", "泥嚎");
    let after_block = sess.query_once("nihao", "");
    assert!(!after_block.iter().any(|c| c.text == "泥嚎"));
}

#[test]
fn test_preedit_never_rewrites_user_letters() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    for input in ["w", "n", "wm", "nh", "jint", "xiazia", "jintiantianqibucuo"] {
        for ch in input.chars() {
            sess.handle_char(ch, false);
        }
        let snap = sess.snapshot();
        // 核心不变量：预编辑串去掉撇号后必须 100% 等于用户原始按键，绝不允许自动补全/改写字母（如 w -> wo）
        let stripped = snap.preedit_display.replace('\'', "");
        assert_eq!(
            stripped, input,
            "preedit '{}' illegally rewrote user input '{}'",
            snap.preedit_display, input
        );
        if input == "w" {
            assert_eq!(snap.preedit_display, "w");
        }
        if input == "jintiantianqibucuo" {
            assert_eq!(snap.preedit_display, "jin'tian'tian'qi'bu'cuo");
        }
        sess.handle_escape();
    }

    // 单音节全拼绝不能被伪拆成「声母简拼 + 单韵母」（如 wo -> 我哦、ta -> 天啊、ge -> 高额、xiao -> 西奥/喜爱）
    for (py, expected) in [
        ("yi", "一"),
        ("wo", "我"),
        ("ta", "他"),
        ("de", "的"),
        ("ge", "个"),
        ("he", "和"),
        ("le", "了"),
        ("xiao", "小"),
        ("zhe", "这"),
        ("me", "么"),
    ] {
        let cands = sess.query_once(py, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "single syllable '{}' expected '{}', got {:?}",
            py,
            expected,
            cands.first().map(|c| &c.text)
        );
    }
    // ma/ba 等高频单音节同样必出单字（绝不出「美啊 / 别啊」）
    for py in ["ma", "ba", "la"] {
        let top = sess.query_once(py, "");
        assert_eq!(top[0].text.chars().count(), 1, "'{}' must output single char, got {}", py, top[0].text);
    }

    // 常见英文词在非纯全拼时直接晋升 #1，绝不被胡凑乱码中文压制（如 hello -> 和力量哦/合理咯）
    for (en, expected) in [
        ("hello", "hello"),
        ("world", "world"),
        ("apple", "Apple"),
        ("email", "email"),
        ("video", "video"),
        ("sorry", "sorry"),
        ("code", "code"),
        ("dans", "但是"),
    ] {
        let cands = sess.query_once(en, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "mixed en/cn '{}' expected '{}', got {:?}",
            en,
            expected,
            cands.first().map(|c| &c.text)
        );
    }

    // 确认强凑多段垃圾词已被彻底清除
    let hello_cands = sess.query_once("hello", "");
    assert!(!hello_cands.iter().any(|c| c.text == "合理咯" || c.text == "和力量哦"));
    let sorry_cands = sess.query_once("sorry", "");
    assert!(!sorry_cands.iter().any(|c| c.text == "是哦仍然有"));
    let world_cands = sess.query_once("world", "");
    assert!(!world_cands.iter().any(|c| c.text == "我扔了的"));

    // 融合 rime-ice + 4~8字长简拼直查 + 5~8字 1-Edit 容错简拼回归
    for (py, expected) in [
        ("nh", "你好"),
        ("bjtq", "北京天气"),
        ("jijifujiji", "唧唧复唧唧"),
        ("jjfjj", "唧唧复唧唧"),
        ("brysj", "白日依山尽"),
        ("hhrhl", "黄河入海流"),
        ("bzdwsm", "不知道为什么"),
    ] {
        let cands = sess.query_once(py, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "long jianpin / idiom '{}' expected '{}', got {:?}",
            py,
            expected,
            cands.first().map(|c| &c.text)
        );
    }
    let jjsjj_cands = sess.query_once("jjsjj", "");
    assert!(
        jjsjj_cands.iter().take(8).any(|c| c.text == "唧唧复唧唧"),
        "1-edit fuzzy long jianpin 'jjsjj' must recall '唧唧复唧唧' in top-8, got {:?}",
        jjsjj_cands.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 全面防回归：打字进行态(尾部仅剩未完成纯声母)绝不篡改已打对前缀、绝不劈拆韵尾(-n/-ng)或翘舌声母(zh/ch/sh)
    let mulandangh = sess.query_once("mulandangh", "");
    assert_eq!(mulandangh.first().map(|c| c.text.as_str()), Some("木兰当户织"));
    assert!(
        !mulandangh.iter().take(8).any(|c| c.text.starts_with("米兰") || c.text.contains("大能更好")),
        "mulandangh must not leak typo '米兰*' or coda-split '大能更好': {:?}",
        mulandangh.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );

    let bairiyishanj = sess.query_once("bairiyishanj", "");
    assert_eq!(bairiyishanj.first().map(|c| c.text.as_str()), Some("白日依山尽"));
    assert!(
        !bairiyishanj.iter().take(8).any(|c| c.text.contains("以上案")),
        "bairiyishanj must not split sh+an into '以上案': {:?}",
        bairiyishanj.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 严禁 zh/ch/sh 简拼假词污染精确前缀，严禁 -n/-ng 韵尾被劈成简拼，严禁合法词被 SmartTypo 反杀
    assert!(!sess.query_once("zhongguor", "").iter().take(6).any(|c| c.text == "之后" || c.text == "最后"));
    assert!(!sess.query_once("chengxuy", "").iter().take(6).any(|c| c.text == "才会" || c.text == "词汇"));
    assert!(!sess.query_once("beijingt", "").iter().take(6).any(|c| c.text.starts_with("毕竟")));
    assert!(!sess.query_once("shuruf", "").iter().take(6).any(|c| c.text == "诸如法"));
    assert!(!sess.query_once("tushug", "").iter().take(6).any(|c| c.text == "土著哥"));
    assert!(!sess.query_once("dangh", "").iter().take(6).any(|c| c.text.starts_with("但")));
    assert_eq!(
        sess.query_once("dangh", "").first().map(|c| c.text.as_str()),
        Some("当"),
        "dangh has no common mixed word so exact single char '当' should lead"
    );
    assert!(!sess.query_once("fangh", "").iter().take(6).any(|c| c.text == "反规划" || c.text == "饭刚好"));

    // 高频 -n 词 + 末声母 g 路径代价层级：精确全拼(0) < 进行态尾前缀(-1.95) < 编辑纠错(-4.60 及加倍)
    let womeng = sess.query_once("womeng", "");
    assert_eq!(womeng.first().map(|c| c.text.as_str()), Some("我们"));
    assert_eq!(womeng.get(1).map(|c| c.text.as_str()), Some("我盟"));
    for (inp, gold) in [
        ("tameng", "他们"),
        ("renmeng", "人们"),
        ("shijiang", "时间"),
        ("fangjiang", "房间"),
        ("xihuang", "喜欢"),
        ("wenjiang", "文件"),
        ("jintiang", "今天"),
        ("mingtiang", "明天"),
    ] {
        let cands = sess.query_once(inp, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(gold),
            "tail-g prefix '{}' expected #1 '{}', got {:?}",
            inp,
            gold,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    // 防误伤：正常高频 -ng 精确词、3字混拼整词、常用 2 字混拼与真错拼绝不退化
    for (inp, gold) in [
        ("changjiang", "长江"),
        ("zhejiang", "浙江"),
        ("beijing", "北京"),
        ("xiajiang", "下降"),
        ("renxing", "任性"),
        ("guanxing", "惯性"),
        ("danxing", "单行"),
        ("shangh", "上海"),
        ("beij", "北京"),
        ("xig", "习惯"),
        ("pengy", "朋友"),
        ("zhongg", "中国"),
        ("womend", "我们的"),
        ("tamend", "他们的"),
        ("weijn", "文件"),
        ("gongzu", "工作"),
        ("mihao", "你好"),
    ] {
        let cands = sess.query_once(inp, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(gold),
            "anti-regression '{}' expected #1 '{}', got {:?}",
            inp,
            gold,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 同前缀末单字去刷屏：mingtiant 首屏必能露出完整前缀词「明天」
    let mingtiant = sess.query_once("mingtiant", "");
    assert!(
        mingtiant.iter().take(6).any(|c| c.text == "明天"),
        "mingtiant must surface prefix '明天' in top-6: {:?}",
        mingtiant.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 确保真正的错拼（niho / zhido / wodetain / nihap / xiexir / shijiam）保持 SmartTypo 100% 纠错
    for (typo, gold) in [
        ("niho", "你好"),
        ("zhido", "知道"),
        ("wodetain", "我的天"),
        ("nihap", "你好"),
        ("xiexir", "谢谢"),
        ("shijiam", "时间"),
        ("quxiamg", "取向"),
        ("beijimg", "北京"),
        ("pemgyou", "朋友"),
        ("mimgtian", "明天"),
        ("qimgwen", "请问"),
    ] {
        let cands = sess.query_once(typo, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(gold),
            "genuine typo '{}' expected '{}', got {:?}",
            typo,
            gold,
            cands.first().map(|c| &c.text)
        );
    }

    // 1-Edit 整词纠错副产物净场：绝不允许「去厦门个/取下美国/区县各/北极某个/配额每个有/密码改天」等硬拆多字垃圾污染候选栏
    let quxiamg = sess.query_once("quxiamg", "");
    assert!(
        !quxiamg.iter().take(9).any(|c| c.text.chars().count() > 2),
        "quxiamg must not leak multi-char typo byproducts: {:?}",
        quxiamg.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
    );
    let beijimg = sess.query_once("beijimg", "");
    assert!(
        !beijimg.iter().take(9).any(|c| c.text.chars().count() > 2),
        "beijimg must not leak multi-char typo byproducts: {:?}",
        beijimg.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
    );
    let pemgyou = sess.query_once("pemgyou", "");
    assert!(
        !pemgyou.iter().take(9).any(|c| c.text.chars().count() > 2),
        "pemgyou must not leak multi-char typo byproducts: {:?}",
        pemgyou.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 中英混输与英文 1-Edit 纠错回归：OpenAI / or / Oracle / orcal / pyhton / gihub / dockre
    for (en_in, expected) in [
        ("openai", "OpenAI"),
        ("or", "or"),
        ("oracle", "Oracle"),
        ("orcal", "Oracle"),
        ("pyhton", "Python"),
        ("gihub", "GitHub"),
        ("dockre", "Docker"),
        ("meish", "没事"),
        ("bangw", "帮我"),
    ] {
        let cands = sess.query_once(en_in, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "en/mixed '{}' expected '{}', got {:?}",
            en_in,
            expected,
            cands.first().map(|c| &c.text)
        );
    }
    assert!(sess.query_once("sql", "").iter().take(3).any(|c| c.text == "SQL"));
    assert!(sess.query_once("bug", "").iter().take(3).any(|c| c.text == "bug"));
    assert!(!sess.query_once("orcal", "").iter().take(8).any(|c| c.text.contains("如此")));

    // 同词干末字同音刷屏治理：beiliya 首屏最多留 2 个「背离*」
    let beiliya = sess.query_once("beiliya", "");
    assert_eq!(beiliya.first().map(|c| c.text.as_str()), Some("贝利亚"));
    let beili_cnt = beiliya.iter().take(6).filter(|c| c.text.starts_with("背离")).count();
    assert!(
        beili_cnt <= 2,
        "beiliya top-6 must cap '背离*' siblings to <=2, got {:?}",
        beiliya.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 雾凇中英混输词表（cn_en.txt）+ 全量 Emoji（opencc/emoji.txt）回归
    for (mix_in, expected) in [
        ("bzhan", "B站"),
        ("upan", "U盘"),
        ("txu", "T恤"),
        ("xguang", "X光"),
        ("qqqun", "QQ群"),
    ] {
        let cands = sess.query_once(mix_in, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "cn_en '{}' expected '{}', got {:?}",
            mix_in,
            expected,
            cands.first().map(|c| &c.text)
        );
    }
    let xigua = sess.query_once("xigua", "");
    assert!(
        xigua.iter().take(3).any(|c| c.text == "🍉"),
        "opencc emoji 'xigua' must suggest 🍉 in top-3, got {:?}",
        xigua.iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 英文输入途中前缀一等通道 + 零共现伪句防线（彻底杜绝 deepsee->的恶评色恶 等垃圾词）
    for (prefix_in, expected) in [
        ("deepsee", "DeepSeek"),
        ("deepse", "DeepSeek"),
        ("anthrop", "Anthropic"),
        ("anthropi", "Anthropic"),
        ("opena", "OpenAI"),
        ("pytho", "Python"),
        ("githu", "GitHub"),
        ("docke", "Docker"),
        ("googl", "Google"),
        ("windo", "Windows"),
        ("vscod", "VSCode"),
        ("typescri", "TypeScript"),
        ("javascri", "JavaScript"),
        ("cloudfl", "Cloudflare"),
        ("playwri", "Playwright"),
        ("deepseex", "deepseex"),
        ("foobarbaz", "foobarbaz"),
        ("tjdict", "tjdict"),
        ("myfuncx", "myfuncx"),
    ] {
        let cands = sess.query_once(prefix_in, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "mid-typing English / identifier '{}' expected '{}', got {:?}",
            prefix_in,
            expected,
            cands.iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    assert!(
        !sess
            .query_once("deepsee", "")
            .iter()
            .take(8)
            .any(|c| c.text.contains("恶评") || c.text.contains("阿房")),
        "deepsee must never leak forced Chinese garbage"
    );

    // 拼音切分显示 + 短混拼零遗漏召回回归（xig -> xi'g + 西瓜 + 🍉，无 伯尔尼公约/山谷/半个/中概股/老濉河 污染）
    for (raw, expected_preedit) in [
        ("xig", "xi'g"),
        ("laosh", "lao'sh"),
        ("mulandangh", "mu'lan'dang'h"),
        ("zhongguor", "zhong'guo'r"),
        ("jjfjj", "j'j'f'j'j"),
        ("deepsee", "deepsee"),
        ("orcal", "orcal"),
    ] {
        for ch in raw.chars() {
            sess.handle_char(ch, false);
        }
        let snap = sess.snapshot();
        assert_eq!(
            snap.preedit_display, expected_preedit,
            "preedit segmentation for '{}' expected '{}', got '{}'",
            raw, expected_preedit, snap.preedit_display
        );
        sess.handle_escape();
    }
    let xig = sess.query_once("xig", "");
    assert!(
        xig.iter().take(5).any(|c| c.text == "西瓜"),
        "xig must recall '西瓜' in top-5, got {:?}",
        xig.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(
        !xig.iter().take(5).any(|c| c.text == "🍉"),
        "mixed/jianpin 'xig' should stay clean without injecting emoji, got {:?}",
        xig.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(!sess.query_once("pengy", "").iter().take(6).any(|c| c.text == "伯尔尼公约"));
    assert!(!sess.query_once("shangh", "").iter().take(6).any(|c| c.text == "山谷" || c.text.len() > 9));
    assert!(!sess.query_once("bangw", "").iter().take(6).any(|c| c.text == "半个"));
    assert!(!sess.query_once("zhongg", "").iter().take(6).any(|c| c.text == "中概股" || c.text == "中高端"));
    assert!(!sess.query_once("laosh", "").iter().take(6).any(|c| c.text == "老师还" || c.text == "老濉河"));

    // 英文候选克制回归：常见中文半拼/全拼（dans/beij/zhongg/pengy/shij/gongz/xig）首屏严禁泛滥多个英文候选
    let dans = sess.query_once("dans", "");
    assert_eq!(
        dans.first().map(|c| c.text.as_str()),
        Some("但是"),
        "dans must rank '但是' #1, got {:?}",
        dans.iter().take(7).map(|c| &c.text).collect::<Vec<_>>()
    );
    for cn_py in ["dans", "beij", "zhongg", "pengy", "shij", "gongz", "xig", "mingt", "kaif"] {
        let cands = sess.query_once(cn_py, "");
        let en_in_top7 = cands
            .iter()
            .take(7)
            .filter(|c| c.source == tj_core::CandidateSource::English)
            .count();
        assert!(
            en_in_top7 <= 1,
            "Chinese input '{}' leaked {} English candidates in top-7: {:?}",
            cn_py,
            en_in_top7,
            cands.iter().take(7).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    // 特别检查 dans：首屏应为 0 个英文候选
    assert_eq!(
        dans.iter()
            .take(7)
            .filter(|c| c.source == tj_core::CandidateSource::English)
            .count(),
        0,
        "dans should have 0 English candidates in top-7, got {:?}",
        dans.iter().take(7).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 通用繁体（OpenCC s2t）端到端回归：词组级一简多繁消歧 + 英文/Emoji 原样保留 + 切回简体恢复
    sess.set_traditional_mode(true);
    for (py, expected_trad) in [
        ("toufa", "頭髮"),
        ("fazhan", "發展"),
        ("ganhuo", "幹活"),
        ("ganjing", "乾淨"),
        ("huanghou", "皇后"),
        ("yihou", "以後"),
        ("jisuanji", "計算機"),
        ("openai", "OpenAI"),
    ] {
        let cands = sess.query_once(py, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected_trad),
            "traditional mode '{}' expected '{}', got {:?}",
            py,
            expected_trad,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let trad_xigua = sess.query_once("xigua", "");
    assert!(trad_xigua.iter().take(3).any(|c| c.text == "🍉"));
    sess.set_traditional_mode(false);
    assert_eq!(
        sess.query_once("fazhan", "").first().map(|c| c.text.as_str()),
        Some("发展")
    );
    // 简体模式不得混入繁体专用字：ke'yi'me 不能出现「可以麼」，单字 me 首屏不能出现「麼」
    for py in ["ke'yi'me", "me"] {
        let cands = sess.query_once(py, "");
        assert!(
            cands.iter().take(9).all(|c| !c.text.chars().any(tj_filter::s2t::is_traditional_only)),
            "simplified mode '{}' leaked traditional-only chars: {:?}",
            py,
            cands.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    assert_eq!(
        sess.query_once("ke'yi'me", "").first().map(|c| c.text.as_str()),
        Some("可以么")
    );
}

#[test]
fn test_shared_userdb_jianpin_promotion_ci_ding_zi_and_datetime() {
    use std::sync::RwLock;
    use tj_core::{EdgeKind, PathStep};

    let Some(base) = make_real_session() else {
        return;
    };
    let dict = std::sync::Arc::new(
        TjDict::open(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("data")
                .join("tongjia.tjdict"),
            false,
        )
        .unwrap(),
    );
    let lm = std::sync::Arc::new(
        GramLm::open(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("data")
                .join("wanxiang-lts-zh-hans.gram"),
        )
        .unwrap(),
    );
    let _ = base;

    // 1. 跨窗口共享 UserDb + wutong -> 吴桐，切到另一窗口打 wt 秒进前 3、打 wut 混拼也进前 3！
    let shared_db = std::sync::Arc::new(RwLock::new(UserDb::in_memory()));
    let mut win_a = InputSession::new_shared(
        std::sync::Arc::clone(&dict),
        std::sync::Arc::clone(&lm),
        std::sync::Arc::clone(&shared_db),
        EngineConfig::default(),
    );
    let win_b = InputSession::new_shared(
        std::sync::Arc::clone(&dict),
        std::sync::Arc::clone(&lm),
        std::sync::Arc::clone(&shared_db),
        EngineConfig::default(),
    );

    // 在窗口 A 模拟打 wutong 逐段选出「吴」+「桐」上屏
    win_a.userdb_mut().observe_commit(
        None,
        "吴桐",
        &[
            PathStep {
                start: 0,
                end: 2,
                pinyin: "wu".into(),
                word: "吴".into(),
                kind: EdgeKind::Exact,
                freq: 5000,
            },
            PathStep {
                start: 2,
                end: 6,
                pinyin: "tong".into(),
                word: "桐".into(),
                kind: EdgeKind::Exact,
                freq: 3000,
            },
        ],
    );
    let wt_in_b = win_b.query_once("wt", "");
    assert!(
        wt_in_b.iter().take(3).any(|c| c.text == "吴桐"),
        "shared UserDb must surface '吴桐' in top-3 for 'wt' across windows, got {:?}",
        wt_in_b.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    let wut_in_b = win_b.query_once("wut", "");
    assert!(
        wut_in_b.iter().take(3).any(|c| c.text == "吴桐"),
        "shared UserDb must surface '吴桐' in top-3 for mixed 'wut', got {:?}",
        wut_in_b.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 删除用户记忆词（不永久屏蔽）
    assert!(win_b.userdb().has_user_word("吴桐"));
    assert!(win_a.userdb_mut().forget_word("吴桐"));
    assert!(!win_b.userdb().has_user_word("吴桐"));
    assert!(!win_b.query_once("wt", "").iter().take(5).any(|c| c.text == "吴桐"));

    // 2. 分次连续上屏（2 次先后打 吴 + 桐）自动合成新词「吴桐」
    for _ in 0..2 {
        win_a.userdb_mut().observe_commit(
            None,
            "吴",
            &[PathStep {
                start: 0,
                end: 2,
                pinyin: "wu".into(),
                word: "吴".into(),
                kind: EdgeKind::Exact,
                freq: 5000,
            }],
        );
        win_a.userdb_mut().observe_commit(
            Some("吴"),
            "桐",
            &[PathStep {
                start: 0,
                end: 4,
                pinyin: "tong".into(),
                word: "桐".into(),
                kind: EdgeKind::Exact,
                freq: 3000,
            }],
        );
    }
    assert!(
        win_b.query_once("wt", "").iter().take(3).any(|c| c.text == "吴桐"),
        "sequential separate commits of 吴 + 桐 twice must auto-synthesize 吴桐 for wt"
    );

    // 2.5 合计 3~6 字分次连续上屏：沐 + 晓棠 选一次即合成并持久化，全拼/简拼都能直接排前
    win_a.userdb_mut().observe_commit(
        None,
        "沐",
        &[PathStep {
            start: 0,
            end: 2,
            pinyin: "mu".into(),
            word: "沐".into(),
            kind: EdgeKind::Exact,
            freq: 5000,
        }],
    );
    win_a.userdb_mut().observe_commit(
        None,
        "晓棠",
        &[
            PathStep {
                start: 0,
                end: 4,
                pinyin: "xiao".into(),
                word: "晓".into(),
                kind: EdgeKind::Exact,
                freq: 4000,
            },
            PathStep {
                start: 4,
                end: 8,
                pinyin: "tang".into(),
                word: "棠".into(),
                kind: EdgeKind::Exact,
                freq: 4000,
            },
        ],
    );
    assert!(win_a.userdb().has_user_word("沐晓棠"));
    for raw in ["muxiaotang", "mxt", "muxt", "muxiaot"] {
        let candidates = win_b.query_once(raw, "");
        assert_eq!(candidates[0].text, "沐晓棠", "{raw}");
    }

    // 3. 以词定字：[ 取首字、] 取末字
    for ch in "wutong".chars() {
        win_a.handle_char(ch, false);
    }
    let top_word = win_a.snapshot().candidates[0].text.clone();
    let expected_first = top_word.chars().next().unwrap().to_string();
    assert_eq!(win_a.handle_char('[', false), KeyOutcome::Commit(expected_first));

    for ch in "wutong".chars() {
        win_a.handle_char(ch, false);
    }
    let top_word2 = win_a.snapshot().candidates[0].text.clone();
    let expected_last = top_word2.chars().last().unwrap().to_string();
    assert_eq!(win_a.handle_char(']', false), KeyOutcome::Commit(expected_last));

    // 4. 日期 / 时间 / 星期 / 相对日期 / 面板图标入口（不抢中文 Top-1，第 2 位带动作标记供展开竖向二级菜单）
    let rq = win_b.query_once("rq", "");
    assert!(!rq[0].text.contains('-'), "rq must keep Chinese word at #1");
    assert_eq!(
        tj_filter::vmode::parse_action_tag(rq[1].comment.as_deref()),
        Some(tj_filter::vmode::QuickAction::Date(0))
    );
    let riqi = win_b.query_once("riqi", "");
    assert_eq!(riqi[0].text, "日期");
    assert_eq!(riqi[1].text, "日期");
    assert_eq!(
        tj_filter::vmode::parse_action_tag(riqi[1].comment.as_deref()),
        Some(tj_filter::vmode::QuickAction::Date(0))
    );

    let mt = win_b.query_once("mingtian", "");
    assert_eq!(mt[0].text, "明天");
    assert_eq!(
        tj_filter::vmode::parse_action_tag(mt[1].comment.as_deref()),
        Some(tj_filter::vmode::QuickAction::Date(1))
    );

    let sj = win_b.query_once("sj", "");
    assert_eq!(
        tj_filter::vmode::parse_action_tag(sj[1].comment.as_deref()),
        Some(tj_filter::vmode::QuickAction::Time)
    );

    let xq = win_b.query_once("xq", "");
    assert_eq!(
        tj_filter::vmode::parse_action_tag(xq[1].comment.as_deref()),
        Some(tj_filter::vmode::QuickAction::Weekday)
    );

    let fh = win_b.query_once("fuhao", "");
    assert_eq!(fh[0].text, "符号");
    assert_eq!(
        tj_filter::vmode::parse_action_tag(fh[1].comment.as_deref()),
        Some(tj_filter::vmode::QuickAction::PanelSymbols)
    );

    let jqb = win_b.query_once("jianqieban", "");
    assert_eq!(
        tj_filter::vmode::parse_action_tag(jqb[1].comment.as_deref()),
        Some(tj_filter::vmode::QuickAction::PanelClipboard)
    );

    // 验证二级菜单内容与 v 模式单位/进制换算
    let date_menu = tj_filter::vmode::build_date_menu_items(0);
    assert_eq!(date_menu.len(), 7);
    assert!(date_menu[6].contains('[') && date_menu[6].contains("]年"));
    let time_menu = tj_filter::vmode::build_time_menu_items();
    assert_eq!(time_menu.len(), 5);
    assert_eq!(win_b.query_once("v37.5c", "")[0].text, "99.5°F");
    assert_eq!(win_b.query_once("v16gb", "")[0].text, "16384MB");
    assert_eq!(win_b.query_once("v0xff", "")[0].text, "255");

    // 5. 中文模式大写英文无缝混输回归（单大写/首字母大写/句中大写/大写开头+中文整句/邮箱直出）
    assert_eq!(win_b.query_once("A", "").first().map(|c| c.text.as_str()), Some("A"));
    assert_eq!(win_b.query_once("AI", "").first().map(|c| c.text.as_str()), Some("AI"));
    assert_eq!(win_b.query_once("OpenAI", "").first().map(|c| c.text.as_str()), Some("OpenAI"));
    assert_eq!(win_b.query_once("Wotrix", "").first().map(|c| c.text.as_str()), Some("Wotrix"));
    assert_eq!(win_b.query_once("Hello", "").first().map(|c| c.text.as_str()), Some("Hello"));
    assert!(
        win_b.query_once("Bzhan", "").iter().take(2).any(|c| c.text == "B站"),
        "Bzhan must surface 'B站' in top-2, got {:?}",
        win_b.query_once("Bzhan", "").iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert_eq!(
        win_b.query_once("woyongRust", "").first().map(|c| c.text.as_str()),
        Some("我用Rust"),
        "woyongRust expected '我用Rust', got {:?}",
        win_b.query_once("woyongRust", "").iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert_eq!(
        win_b.query_once("AIxiedaima", "").first().map(|c| c.text.as_str()),
        Some("AI写代码"),
        "AIxiedaima expected 'AI写代码', got {:?}",
        win_b.query_once("AIxiedaima", "").iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert_eq!(
        win_b.query_once("yongOpenAI", "").first().map(|c| c.text.as_str()),
        Some("用OpenAI"),
        "yongOpenAI expected '用OpenAI', got {:?}",
        win_b.query_once("yongOpenAI", "").iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
    );
    // 含大写预编辑串绝不乱插撇号
    for ch in "woyongRust".chars() {
        win_a.handle_char(ch, ch.is_ascii_uppercase());
    }
    assert_eq!(win_a.snapshot().preedit_display, "woyongRust");
    win_a.handle_escape();

    // 6. 盘古之白（中英/数字自动空格）：默认关闭；开启后内部与跨次上屏自动补单空格，且不破坏小数/URL
    assert!(!win_a.is_auto_space());
    assert_eq!(tj_session::apply_pangu_spacing("我用Rust写代码", None), "我用 Rust 写代码");
    assert_eq!(tj_session::apply_pangu_spacing("AI写代码", None), "AI 写代码");
    assert_eq!(tj_session::apply_pangu_spacing("第1版", None), "第 1 版");
    assert_eq!(tj_session::apply_pangu_spacing("3.14", None), "3.14");
    assert_eq!(tj_session::apply_pangu_spacing("https://example.com", None), "https://example.com");
    assert_eq!(tj_session::apply_pangu_spacing("Rust", Some('用')), " Rust");
    assert_eq!(tj_session::apply_pangu_spacing("写代码", Some('t')), " 写代码");
    assert_eq!(tj_session::apply_pangu_spacing("，你好", Some('t')), "，你好");

    win_a.set_auto_space(true);
    for ch in "woyongRust".chars() {
        win_a.handle_char(ch, ch.is_ascii_uppercase());
    }
    assert_eq!(
        win_a.handle_char(' ', false),
        KeyOutcome::Commit("我用 Rust".into())
    );
    // 紧接着续打中文「xiedaima」，跨次上屏在 Rust 后自动补前置空格
    for ch in "xiedaima".chars() {
        win_a.handle_char(ch, false);
    }
    assert_eq!(
        win_a.handle_char(' ', false),
        KeyOutcome::Commit(" 写代码".into())
    );
    win_a.set_auto_space(false);

    // 7. 全量 23 个拼音首字母 + 翘舌声母 + 未完成音节前缀：多行翻页候选充足 + 零不可渲染扩展 B-G 空白生僻字回归
    for ch in 'a'..='z' {
        let s = ch.to_string();
        let cands = win_b.query_once(&s, "");
        if matches!(ch, 'i' | 'u' | 'v') {
            assert!(!cands.is_empty(), "single letter '{}' must at least return literal candidate", s);
            continue;
        }
        // `o` 只有 o/ou 两个音节，也应至少 >= 30 个常用字（5行起）；其余全部 >= 60 个
        let min_expected = if ch == 'o' { 30 } else { 60 };
        assert!(
            cands.len() >= min_expected,
            "single letter '{}' must provide >={} candidates for 5x6 scrolling, got {}",
            s,
            min_expected,
            cands.len()
        );
        assert!(
            !cands.iter().any(|c| c.text.chars().any(|c2| (0x20000..=0x3FFFF).contains(&(c2 as u32)))),
            "single letter '{}' must not leak unrenderable Ext B-G chars",
            s
        );
    }
    // 验证 a / o 常用字排在生僻字之前、s 首位为「是」
    let a_cands = win_b.query_once("a", "");
    assert_eq!(a_cands[0].text, "啊");
    assert!(a_cands.iter().take(10).any(|c| c.text == "爱" || c.text == "安"));
    let o_cands = win_b.query_once("o", "");
    assert_eq!(o_cands[0].text, "哦");
    assert!(o_cands.iter().take(8).any(|c| c.text == "欧"));
    let s_cands = win_b.query_once("s", "");
    assert_eq!(s_cands[0].text, "是");

    for prefix in ["sh", "zh", "ch", "do", "be", "we", "ho", "don", "cho"] {
        let cands = win_b.query_once(prefix, "");
        assert!(
            cands.len() >= 30,
            "prefix '{}' must provide >=30 candidates for 5x6 scrolling, got {}",
            prefix,
            cands.len()
        );
    }

    // 8. 多拼音无限下滑瀑布流回归（对齐微信输入法 h's）：
    //    全覆盖双字/多字词组之后无缝衔接首声母/首音节 100+ 单字，且选中首字可逐段定稿并续解剩余拼音！
    for multi in ["hs", "nh", "wt", "bjtq", "nihao", "wutong", "shurufa"] {
        let cands = win_b.query_once(multi, "");
        // 清理单字硬拆噪声后，首音节 shu 的干净单字池约 72 字（去掉扩展区空白字后）；
        // 仍远高于一页 9 个，足够多行滚动与逐段定稿。
        let min_candidates = if multi == "shurufa" { 70 } else { 90 };
        assert!(
            cands.len() >= min_candidates,
            "multi-pinyin '{}' must provide >={} candidates (words + first-char stream), got {}",
            multi,
            min_candidates,
            cands.len()
        );
    }
    // 实测 hs 逐段定稿：在 hs 候选中选中单字「好」(end=1)，定稿「好」且剩余「s」继续出「是」
    for ch in "hs".chars() {
        win_a.handle_char(ch, false);
    }
    let hs_snap = win_a.snapshot();
    let hao_idx = hs_snap
        .candidates
        .iter()
        .position(|c| c.text == "好" && c.end == 1)
        .expect("hs must include first-char single candidate '好' (end=1) for partial commit");
    assert_eq!(win_a.select_candidate(hao_idx), KeyOutcome::Consumed);
    let after_hao = win_a.snapshot();
    assert_eq!(after_hao.confirmed_prefix, "好");
    assert_eq!(after_hao.raw_active_input, "s");
    assert!(after_hao.candidates.len() >= 60);
    assert!(after_hao.candidates.iter().take(6).any(|c| c.text == "是" || c.text == "上" || c.text == "说"));
    win_a.handle_escape();

    // 9. K 路归并动态流式分页（绝不一次性加载全词典，随滚动触底按 60 项/批动态续拉至 800~2000+ 候选）
    win_a.handle_char('s', false);
    let s_init_len = win_a.candidates().len();
    assert!(
        (60..=96).contains(&s_init_len),
        "initial 's' must stay lightweight (60..=96), got {}",
        s_init_len
    );
    assert_eq!(win_a.candidates()[0].text, "是");
    assert!(win_a.has_more_candidates());
    let batch1 = win_a.load_more_candidates(60);
    assert_eq!(batch1, 60, "first dynamic batch must pull exactly 60 candidates");
    assert_eq!(win_a.candidates().len(), s_init_len + 60);
    // 模拟持续往下翻页，每次按 60 动态追加，累计可翻超 800+ 且零重复、零扩展 B-G 空白字
    let mut batches = 1usize;
    while win_a.has_more_candidates() && win_a.candidates().len() < 900 && batches < 30 {
        let n_add = win_a.load_more_candidates(60);
        if n_add == 0 {
            break;
        }
        batches += 1;
    }
    assert!(
        win_a.candidates().len() >= 800,
        "streaming 's' must dynamically reach >=800 BMP chars, got {}",
        win_a.candidates().len()
    );
    {
        let mut uniq = std::collections::HashSet::new();
        for c in win_a.candidates() {
            assert!(uniq.insert(c.text.as_str()), "duplicate candidate '{}' in dynamic paging", c.text);
            assert!(
                !c.text.chars().any(|ch| (0x20000..=0x3FFFF).contains(&(ch as u32))),
                "dynamic paging leaked unrenderable Ext B-G char '{}'",
                c.text
            );
        }
    }
    win_a.handle_escape();

    // 验证多拼音 sd 动态流式分页：初始轻快（<=96），按需翻页可一路续拉至 800+ 且首选不变
    win_a.handle_char('s', false);
    win_a.handle_char('d', false);
    let sd_top = win_a.candidates()[0].text.clone();
    let sd_init = win_a.candidates().len();
    assert!(sd_init <= 96, "initial 'sd' must stay lightweight (<=96), got {}", sd_init);
    let mut sd_batches = 0usize;
    while win_a.has_more_candidates() && win_a.candidates().len() < 900 && sd_batches < 30 {
        if win_a.load_more_candidates(60) == 0 {
            break;
        }
        sd_batches += 1;
    }
    assert_eq!(win_a.candidates()[0].text, sd_top);
    assert!(
        win_a.candidates().len() >= 800,
        "streaming 'sd' must dynamically reach >=800 candidates, got {}",
        win_a.candidates().len()
    );
    win_a.handle_escape();
}

#[test]
fn test_long_proper_nouns_and_modern_categories() {
    let Some(sess) = make_real_session() else {
        return;
    };
    // 1. 7~10 字长专名 / 外语长译名 / 影视动漫 / 热门长句全拼 Top-1 验证（解锁 3.1w+ 长词通道）
    for (py, expected) in [
        ("kewalaciheliya", "克瓦拉茨赫利亚"),
        ("kwlchly", "克瓦拉茨赫利亚"),
        ("tuosituoyefusiji", "陀思妥耶夫斯基"),
        ("nazhazhimotongnaohai", "哪吒之魔童闹海"),
        ("benghuaixingqiongtiedao", "崩坏星穹铁道"),
        ("ajiashakelisidi", "阿加莎克里斯蒂"),
        ("kelisituofunuolan", "克里斯托弗诺兰"),
        ("shijieshigecaotaibanzi", "世界是个草台班子"),
        ("zangsongdefulilian", "葬送的芙莉莲"),
        ("woxihuankewalaciheliya", "我喜欢克瓦拉茨赫利亚"),
        // 2. 现代分类补全词 Top-1 验证（体育/游戏/消费/美食/科技/热词/医学/财经）
        ("panzhanle", "潘展乐"),
        ("aerkalasi", "阿尔卡拉斯"),
        ("chuameini", "楚阿梅尼"),
        ("kudikafei", "库迪咖啡"),
        ("molinaibai", "茉莉奶白"),
        ("tianshuimalatang", "天水麻辣烫"),
        ("sanjiaozhouxingdong", "三角洲行动"),
        ("jinchanchanzhizhan", "金铲铲之战"),
        ("hunyuandamoxing", "混元大模型"),
        ("mitasousuo", "秘塔搜索"),
        ("tezhongbinglvyou", "特种兵旅游"),
        ("duobaanchuanda", "多巴胺穿搭"),
        ("zhongzhengwubai", "中证五百"),
        ("chaoshengpao", "超声炮"),
    ] {
        let cands = sess.query_once(py, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "input '{}' expected Top-1 '{}', got {:?}",
            py,
            expected,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    // 同音存在传统高频词的短新词稳居 Top-3（不喧宾夺主，如 明朝 #1 / 鸣潮 #2、易老师 #1 / 已老实 #2）
    for (py, expected) in [("mingchao", "鸣潮"), ("yilaoshi", "已老实")] {
        let cands = sess.query_once(py, "");
        assert!(
            cands.iter().take(3).any(|c| c.text == expected),
            "input '{}' expected '{}' in Top-3, got {:?}",
            py,
            expected,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 3. 中英混合专名 / MBTI 缩写 / 人名 / 生活 / 方言 / 古诗词 / 专业术语验证
    for (py, expected) in [
        ("cluo", "C罗"),
        ("bzhan", "B站"),
        ("txu", "T恤"),
        ("aazhi", "AA制"),
        ("mbti", "MBTI"),
        ("intj", "INTJ"),
        ("buyiwuxibuyijibei", "不以物喜不以己悲"),
        ("rongduanjiangji", "熔断降级"),
        ("liaozalie", "嫽扎咧"),
        ("fengchaokuaidigui", "丰巢快递柜"),
        ("buyaoxiangcai", "不要香菜"),
    ] {
        let cands = sess.query_once(py, "");
        assert!(
            cands.iter().take(2).any(|c| c.text == expected),
            "input '{}' expected '{}' in Top-2, got {:?}",
            py,
            expected,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 4. 长句候选自适应收敛验证（类似微信/豆包：越打长句候选越精，砍掉低分乱拼长句与末尾冗余单字）
    let Some(mut long_sess) = make_real_session() else {
        return;
    };
    for ch in "jintianwanshangquchifanhaobuhao".chars() {
        assert_eq!(long_sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let long_cands = long_sess.candidates();
    assert_eq!(long_cands[0].text, "今天晚上去吃饭好不好");
    let full_sent_cnt = long_cands
        .iter()
        .filter(|c| c.is_full_coverage("jintianwanshangquchifanhaobuhao".len()))
        .count();
    assert!(
        full_sent_cnt <= 8 && long_cands.len() <= 36,
        "long sentence must converge cleanly: full_sentences={}, total={}",
        full_sent_cnt,
        long_cands.len()
    );
    assert!(
        long_sess.has_more_candidates(),
        "long sentence (<=48 letters) should still allow paging to inspect more candidates"
    );
    // 长专名首屏部分覆盖单字不超过 2 席
    let kw_cands = long_sess.query_once("kewalaciheliya", "");
    assert_eq!(kw_cands[0].text, "克瓦拉茨赫利亚");
    let kw_first_page_singles = kw_cands
        .iter()
        .take(9)
        .filter(|c| !c.is_full_coverage("kewalaciheliya".len()) && c.text.chars().count() == 1)
        .count();
    assert!(
        kw_first_page_singles <= 2,
        "long proper noun first page must cap partial single chars to <=2, got {}",
        kw_first_page_singles
    );

    // 5. Emoji 14/15 + 特殊符号 + 颜文字打字温和联想（绝不抢 Top-1，稳居 Top-3）
    for (py, expected_sym) in [
        ("shesi", "🫠"),
        ("bixin", "🫶"),
        ("leimu", "🥹"),
        ("naicha", "🧋"),
        ("yanwenzi", "(*╹▽╹*)"),
        ("kaixin", r"~\(≥▽≤)/~"),
        ("haokaixin", r"~\(≥▽≤)/~"),
        ("huanhu", r"\(@^0^@)/"),
        ("mofa", "(⊃｡•́‿•̀｡)⊃━☆ﾟ.*･｡ﾟ"),
        ("tanshou", r"¯\_(ツ)_/¯"),
        ("tietie", "(｡･ω･｡)ﾉ♡"),
        ("genhao", "√"),
        ("banquan", "©"),
    ] {
        let cands = sess.query_once(py, "");
        assert!(
            cands.first().map(|c| c.text.as_str()) != Some(expected_sym),
            "symbol/kaomoji '{}' must not steal Top-1 for '{}'",
            expected_sym,
            py
        );
        assert!(
            cands.iter().take(6).any(|c| c.text == expected_sym),
            "input '{}' expected symbol/kaomoji '{}' in Top-6, got {:?}",
            py,
            expected_sym,
            cands.iter().take(7).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn test_u_mode_shuangpin_fuzzy_and_custom_macros() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. U 模式部件拆字（含拼音与部件注释）+ 英文 u 词零误伤
    assert_eq!(sess.query_once("uniuniuniu", "")[0].text, "犇");
    assert_eq!(sess.query_once("ushuishuishui", "")[0].text, "淼");
    assert_eq!(sess.query_once("ujiji", "")[0].text, "喆");
    assert_eq!(sess.query_once("uhuohuohuo", "")[0].text, "焱");
    assert_eq!(sess.query_once("ubuntu", "")[0].text.to_ascii_lowercase(), "ubuntu");

    // 2. 双拼方案（小鹤 / 自然码 / 微软）端到端解码与逐段定稿
    sess.config.shuangpin = tj_core::ShuangpinScheme::Xiaohe;
    assert_eq!(sess.query_once("nihc", "")[0].text, "你好");
    assert_eq!(sess.query_once("vsgorf", "")[0].text, "中国人");
    sess.config.shuangpin = tj_core::ShuangpinScheme::Microsoft;
    assert_eq!(sess.query_once("nihk", "")[0].text, "你好");
    sess.config.shuangpin = tj_core::ShuangpinScheme::Ziranma;
    assert_eq!(sess.query_once("nihk", "")[0].text, "你好");
    sess.config.shuangpin = tj_core::ShuangpinScheme::Full;

    // 3. 细粒度模糊音开关（z↔zh, l↔n）
    sess.config.fuzzy.z_zh = true;
    assert!(
        sess.query_once("zongguo", "").iter().take(3).any(|c| c.text == "中国"),
        "fuzzy z_zh should recall '中国' for 'zongguo'"
    );
    sess.config.fuzzy.l_n = true;
    assert!(
        sess.query_once("lihao", "").iter().take(3).any(|c| c.text == "你好"),
        "fuzzy l_n should recall '你好' for 'lihao'"
    );
    sess.config.fuzzy = tj_core::FuzzyConfig::default();

    // 4. 自定义短语码表直出（邮箱 + $date 动态变量）与个人词库 JSON 导出/恢复闭环
    let tmp_dir = std::env::temp_dir().join("tj_e2e_backup_test");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let custom_file = tmp_dir.join("custom_phrases.tsv");
    std::fs::write(&custom_file, "test@tongjia.dev\tyx\t1\n今天$date\trqtest\t1\n").unwrap();
    sess.userdb_mut().load_custom_phrases_file(&custom_file).unwrap();
    assert_eq!(sess.query_once("yx", "")[0].text, "test@tongjia.dev");
    let rq = &sess.query_once("rqtest", "")[0].text;
    assert!(rq.starts_with("今天") && rq.len() >= 14, "expected expanded date macro, got {}", rq);

    let backup_file = tmp_dir.join("userdb_backup.json");
    let _ = sess.userdb().export_backup(&backup_file).unwrap();
    let mut restored = UserDb::in_memory();
    let _ = restored.import_backup(&backup_file).unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_symbols_math_and_kaomoji_triggers() {
    let Some(sess) = make_real_session() else {
        return;
    };

    // 数学运算 / 单位 / 希腊 / 标记 / 序号 / 星座 + 用户点名颜文字与互补 Emoji
    let cases: &[(&str, &[&str])] = &[
        ("jiahao", &["加号", "+", "➕"]),
        ("jianhao", &["减号", "-", "➖"]),
        ("chenghao", &["乘号", "×", "✖"]),
        ("chuhao", &["除号", "÷", "➗"]),
        ("denghao", &["等号", "="]),
        ("budenghao", &["不等号", "≠"]),
        ("yuedengyu", &["约等于", "≈"]),
        ("dayudengyu", &["大于等于", "≥"]),
        ("xiaoyudengyu", &["小于等于", "≤"]),
        ("genhao", &["根号", "√"]),
        ("baifenhao", &["百分号", "%"]),
        ("sheshidu", &["摄氏度", "℃"]),
        ("meiyuan", &["美元", "$"]),
        ("aerfa", &["阿尔法", "α", "Α"]),
        ("duihao", &["对号", "✓", "✅"]),
        ("cuohao", &["错号", "✗", "❌"]),
        ("quanyi", &["圈一", "①"]),
        ("baiyangzuo", &["白羊座", "♈"]),
        ("shuangxiangjiantou", &["双向箭头", "↔", "⇄"]),
        ("keai", &["可爱", "(*╹▽╹*)", "🥰"]),
        ("maimeng", &["卖萌", "=￣ω￣=", "(◕ᴗ◕✿)"]),
        ("xixi", &["嘻嘻", "(*∩_∩*)~", "😁"]),
        ("haha", &["哈哈", "o(*≧▽≦)ツ", "😂"]),
        ("tanshou", &["摊手", r"¯\_(ツ)_/¯"]),
        ("anzhongguancha", &["暗中观察", "|ω・)"]),
        // 单字与聊天热词 Emoji + 颜文字直出
        ("ku", &["哭", "😭", "(╥﹏╥)"]),
        ("xiao", &["笑", "😂"]),
        ("zan", &["赞", "👍"]),
        // 中文合义字 / 方言趣味字联想
        ("meiyou", &["没有", "冇", "🈚"]),
        ("buyao", &["不要", "嫑"]),
        ("zhiyao", &["只要", "嘦"]),
        ("buyong", &["不用", "甭"]),
        ("buhao", &["不好", "孬"]),
        ("huo", &["火", "🔥"]),
        ("mao", &["猫", "🐱", "(=^･ω･^=)"]),
        ("gou", &["狗", "🐶"]),
        ("meng", &["萌", "(*╹▽╹*)"]),
        ("kule", &["哭了", "😭", "(╥﹏╥)"]),
        ("xiaoku", &["笑哭", "😂"]),
        ("jiuming", &["救命", "🆘"]),
        ("ganfan", &["干饭", "🍚"]),
        ("aoye", &["熬夜", "🦉"]),
    ];

    for (pinyin, must_have) in cases {
        let top7: Vec<String> = sess
            .query_once(pinyin, "")
            .into_iter()
            .take(7)
            .map(|c| c.text)
            .collect();
        for expected in *must_have {
            assert!(
                top7.iter().any(|t| t == expected),
                "pinyin '{}' expected '{}' in top-7, got {:?}",
                pinyin,
                expected,
                top7
            );
        }
    }
}

#[test]
fn test_phase1_cross_platform_shuangpin_assoc_and_dict_import() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 新增 3 套双拼端到端（首道 / 智能ABC / 拼音加加）
    sess.config.shuangpin = tj_core::ShuangpinScheme::Shoudao;
    assert_eq!(sess.query_once("vhgo", "")[0].text, "中国");
    sess.config.shuangpin = tj_core::ShuangpinScheme::ZhinengABC;
    assert_eq!(sess.query_once("asgo", "")[0].text, "中国");
    sess.config.shuangpin = tj_core::ShuangpinScheme::PinyinJiajia;
    assert_eq!(sess.query_once("nihd", "")[0].text, "你好");
    sess.config.shuangpin = tj_core::ShuangpinScheme::Full;

    // 2. 上屏智能联想（底表 + 个人二元搭配最高优先）
    let base_preds = sess.predict_next_words("谢谢", 6);
    assert!(
        base_preds.iter().any(|w| w == "大家" || w == "老板" || w == "支持"),
        "expected natural next-word predictions after '谢谢', got {:?}",
        base_preds
    );
    let custom_steps = vec![tj_core::PathStep {
        start: 0,
        end: 6,
        pinyin: "ka'fei".into(),
        word: "咖啡".into(),
        kind: tj_core::EdgeKind::Exact,
        freq: 100,
    }];
    sess.userdb_mut()
        .observe_commit(Some("谢谢"), "咖啡", &custom_steps);
    let personalized = sess.predict_next_words("谢谢", 6);
    assert_eq!(
        personalized.first().map(String::as_str),
        Some("咖啡"),
        "personal bigram must rank #1 in next-word prediction, got {:?}",
        personalized
    );

    // 3. Rime YAML 外部词库一键导入 + 屏蔽词列表查询与恢复
    let tmp_dir = std::env::temp_dir().join("tj_e2e_phase1_import");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let rime_file = tmp_dir.join("custom.dict.yaml");
    std::fs::write(
        &rime_file,
        "---\nname: test\n...\n星际迷航者\txing ji mi hang zhe\t9000\n",
    )
    .unwrap();
    let imported = sess.userdb_mut().import_external_dict(&rime_file).unwrap();
    assert_eq!(imported, 1);
    assert_eq!(sess.query_once("xingjimihangzhe", "")[0].text, "星际迷航者");

    sess.userdb_mut().block_word("xingjimihangzhe", "星际迷航者");
    assert!(!sess.userdb().list_blocked().is_empty());
    assert!(
        !sess
            .query_once("xingjimihangzhe", "")
            .iter()
            .any(|c| c.text == "星际迷航者")
    );
    let cleared = sess.userdb_mut().clear_blocked();
    assert!(cleared >= 1);
    assert!(sess.userdb().list_blocked().is_empty());
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_phase2_cell_dicts_umode_26k_and_en_gloss() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("data");
    tj_filter::umode::set_data_dir(&data_dir);
    tj_filter::engloss::set_data_dir(&data_dir);

    // 1. 万字级 U 模式拆字（精选 181 条置顶 + 37,480 条雾凇扩展库 + 英文 u 词零误伤）
    assert_eq!(sess.query_once("uniuniuniu", "")[0].text, "犇");
    assert!(
        sess.query_once("ubaishao", "")
            .iter()
            .take(5)
            .any(|c| c.text == "的"),
        "expected extended 26k U-mode 'ubaishao' -> '的'"
    );
    assert!(
        sess.query_once("urenye", "")
            .iter()
            .take(5)
            .any(|c| c.text == "他"),
        "expected extended 26k U-mode 'urenye' -> '他'"
    );
    assert_eq!(sess.query_once("ubuntu", "")[0].text.to_ascii_lowercase(), "ubuntu");
    assert_eq!(sess.query_once("update", "")[0].text.to_ascii_lowercase(), "update");

    // 2. 英文候选释义注释开关（默认关闭，开启后自动展示 MIT ECDICT 精简中文释义）
    sess.config.enable_en_gloss = false;
    assert!(sess.query_once("latency", "")[0].comment.is_none());
    sess.config.enable_en_gloss = true;
    let lat = sess.query_once("latency", "");
    assert!(
        lat[0].comment.as_deref().unwrap_or("").contains("延迟"),
        "expected latency gloss containing '延迟', got {:?}",
        lat[0].comment
    );
    // 英文首字母防误删（thann 绝不出冷门姓氏 hann）+ 英文常用派生补全（thank 召回 thanks/thankful 且带释义）
    let thann = sess.query_once("thann", "");
    assert_eq!(thann[0].text, "than");
    assert!(
        !thann.iter().take(5).any(|c| c.text.eq_ignore_ascii_case("hann")),
        "thann must not emit rare surname 'hann', got {:?}",
        thann.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let thank = sess.query_once("thank", "");
    assert_eq!(thank[0].text, "thank");
    assert!(
        thank.iter().take(5).any(|c| c.text.eq_ignore_ascii_case("thanks")),
        "thank should suggest 'thanks' in top-5, got {:?}",
        thank.iter().take(6).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
    );
    for c in thank.iter().take(4).filter(|c| c.text.is_ascii()) {
        assert!(
            c.comment.is_some(),
            "english candidate '{}' should have Chinese gloss",
            c.text
        );
    }
    sess.config.enable_en_gloss = false;

    // 3 音节口语尾音补全回归：yeshanl（有无上文“的”）均首选“也删了”，bufal 首选“不发了”
    let yeshanl = sess.query_once("yeshanl", "");
    assert_eq!(
        yeshanl.first().map(|c| c.text.as_str()),
        Some("也删了"),
        "yeshanl expected '也删了' #1, got {:?}",
        yeshanl.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    let yeshanl_ctx = sess.query_once("yeshanl", "之前部署的");
    assert_eq!(
        yeshanl_ctx.first().map(|c| c.text.as_str()),
        Some("也删了"),
        "yeshanl (ctx='之前部署的') expected '也删了' #1, got {:?}",
        yeshanl_ctx.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    let bufal = sess.query_once("bufal", "");
    assert_eq!(
        bufal.first().map(|c| c.text.as_str()),
        Some("不发了"),
        "bufal expected '不发了' #1, got {:?}",
        bufal.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // emoji 撞多音节拼音 e'mo'ji 时：高频英文 emoji 稳居 #1、附带中文释义，且预编辑不乱加撇号
    sess.config.enable_en_gloss = true;
    let emoji = sess.query_once("emoji", "");
    assert_eq!(
        emoji.first().map(|c| c.text.as_str()),
        Some("emoji"),
        "emoji expected 'emoji' #1, got {:?}",
        emoji.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(
        emoji[0].comment.as_deref().unwrap_or("").contains("表情"),
        "expected emoji gloss containing '表情', got {:?}",
        emoji[0].comment
    );
    for ch in "emoji".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.snapshot().preedit_display, "emoji");
    sess.handle_escape();
    sess.config.enable_en_gloss = false;

    // 3. 原 6 大垂直分类词库已去重直接内置主词典（无需手动勾选，开箱即用）
    let attn = sess.query_once("zhuyilijizhi", "");
    assert_eq!(
        attn.first().map(|c| c.text.as_str()),
        Some("注意力机制"),
        "merged domain dict 'zhuyilijizhi' expected '注意力机制', got {:?}",
        attn.iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
    );
}

#[test]
fn test_exact_lock_pause_del_and_cn_en_mixed_rules() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // --- 规则一：精确匹配最高优先级锁位（全模糊音 + 标准纠错下打对的永远排 #1） ---
    sess.config.fuzzy = tj_core::FuzzyConfig {
        z_zh: true,
        c_ch: true,
        s_sh: true,
        l_n: true,
        f_h: true,
        r_l: true,
        k_g: false,
        an_ang: true,
        en_eng: true,
        in_ing: true,
        ian_iang: true,
        uan_uang: true,
        ..Default::default()
    };
    for py in ["si", "sishi", "lan", "shishi", "youyong", "jin", "fang"] {
        let cands = sess.query_once(py, "");
        assert!(
            cands.first().is_some_and(|c| c.evidence.edits.is_clean()),
            "under full fuzzy mode, exact input '{}' must lock clean match at #1, got {:?}",
            py,
            cands
                .iter()
                .take(4)
                .map(|c| (&c.text, c.evidence.edits.fuzzy, c.evidence.edits.total_typos()))
                .collect::<Vec<_>>()
        );
    }
    sess.config.fuzzy = tj_core::FuzzyConfig::default();

    // 标准 26 键纠错：
    // - 真实高频精确词存在时，精确词锁首位且 1-Edit 纠错词稳留前三；
    // - 精确候选仅为零共现伪词（如 mihao->米好、zongguo->总国、jintia->近体啊、xiazia->瞎子啊）时，高频纠错词直接排 #1！
    for (py, expected_top1) in [
        ("mihao", "你好"),
        ("zongguo", "中国"),
        ("jintia", "今天"),
        ("xiazia", "下载"),
    ] {
        let cands = sess.query_once(py, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected_top1),
            "pseudo-word exact match for '{}' must NOT beat high-freq correction '{}', got {:?}",
            py,
            expected_top1,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    for (py, expected_typo_in_top3) in [
        ("gongzu", "工作"),
        ("xihun", "喜欢"),
        ("wenjin", "文件"),
    ] {
        let cands = sess.query_once(py, "");
        assert!(
            cands.iter().take(3).any(|c| c.text == expected_typo_in_top3),
            "1-edit correction '{}' for '{}' must remain in top-3, got {:?}",
            expected_typo_in_top3,
            py,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 停顿符后少打一字母（如 ni'ho / zhi'do / gong'zu / xi'hun / wen'jin）保底进入候选前三
    for (paused_in, expected) in [
        ("ni'ho", "你好"),
        ("zhi'do", "知道"),
        ("gong'zu", "工作"),
        ("xi'hun", "喜欢"),
        ("wen'jin", "文件"),
    ] {
        let cands = sess.query_once(paused_in, "");
        assert!(
            cands.iter().take(3).any(|c| c.text == expected),
            "paused 1-char deletion '{}' must keep '{}' in top-3, got {:?}",
            paused_in,
            expected,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // --- 规则二：中英混合词排序（全拼 + 双拼完整编码优先，仅打首字母中文优先） ---
    for (full_mix, expected) in [
        ("bzhan", "B站"),
        ("txu", "T恤"),
        ("upan", "U盘"),
        ("xguang", "X光"),
        ("cluo", "C罗"),
        ("dav", "大V"),
        ("bchao", "B超"),
    ] {
        let cands = sess.query_once(full_mix, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "full pinyin mixed '{}' expected '{}' #1, got {:?}",
            full_mix,
            expected,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    // 仅输入首字母：常用中文词优先于未打全混合词
    for (init_in, forbidden_mix) in [
        ("bz", "B站"),
        ("tx", "T恤"),
        ("up", "U盘"),
        ("xg", "X光"),
        ("cl", "C罗"),
        ("dv", "大V"),
        ("bc", "B超"),
    ] {
        let cands = sess.query_once(init_in, "");
        assert_ne!(
            cands.first().map(|c| c.text.as_str()),
            Some(forbidden_mix),
            "initials-only '{}' must prioritize common Chinese over unfinished mixed '{}', got {:?}",
            init_in,
            forbidden_mix,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 小鹤双拼：完整混合词编码稳居 #1（压过简拼/首字母中文），仅首字母仍中文优先
    sess.config.shuangpin = tj_core::ShuangpinScheme::Xiaohe;
    for (sp_mix, expected) in [
        ("bvj", "B站"),
        ("txu", "T恤"),
        ("upj", "U盘"),
        ("xgl", "X光"),
        ("clo", "C罗"),
        ("dav", "大V"),
        ("bic", "B超"),
        ("cyuyj", "C语言"),
    ] {
        let cands = sess.query_once(sp_mix, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "Xiaohe shuangpin mixed '{}' expected '{}' #1, got {:?}",
            sp_mix,
            expected,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    for (sp_init, forbidden_mix) in [("bz", "B站"), ("xg", "X光"), ("bc", "B超"), ("cl", "C罗")] {
        let cands = sess.query_once(sp_init, "");
        assert_ne!(
            cands.first().map(|c| c.text.as_str()),
            Some(forbidden_mix),
            "Xiaohe initials '{}' must not rank unfinished mixed '{}' at #1, got {:?}",
            sp_init,
            forbidden_mix,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 自然码 & 微软双拼抽检（自然码/微软均 d=uang、k=ao、j=an）
    sess.config.shuangpin = tj_core::ShuangpinScheme::Ziranma;
    assert_eq!(sess.query_once("bvj", "").first().map(|c| c.text.as_str()), Some("B站"));
    assert_eq!(sess.query_once("xgd", "").first().map(|c| c.text.as_str()), Some("X光"));
    assert_eq!(sess.query_once("bik", "").first().map(|c| c.text.as_str()), Some("B超"));
    assert_eq!(sess.query_once("dav", "").first().map(|c| c.text.as_str()), Some("大V"));

    sess.config.shuangpin = tj_core::ShuangpinScheme::Microsoft;
    assert_eq!(sess.query_once("bvj", "").first().map(|c| c.text.as_str()), Some("B站"));
    assert_eq!(sess.query_once("xgd", "").first().map(|c| c.text.as_str()), Some("X光"));
    assert_eq!(sess.query_once("bik", "").first().map(|c| c.text.as_str()), Some("B超"));

    sess.config.shuangpin = tj_core::ShuangpinScheme::Full;
}

#[test]
fn test_strong_jianpin_autocorrect_and_pinyin_hint() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 强简拼与全简混拼验证（4字词、带韵母半简拼、无错简拼整句压过1错长词）
    for (py, expected) in [
        ("chongq", "重庆"),
        ("mtxy", "马太效应"),
        ("wmqcf", "我们去吃饭"),
        ("smys", "什么意思"),
        ("zhifb", "支付宝"),
        ("jinttq", "今天天气"),
        ("bjtq", "北京天气"),
    ] {
        let cands = sess.query_once(py, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected),
            "jianpin '{}' expected '{}' at #1, got {:?}",
            py,
            expected,
            cands.iter().take(6).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
        );
    }

    // 2. 强智能纠错 + 正确拼音提示（单字宽容错替换、双/三字母漏打快拼、常见错拼）
    for (py, expected_word, expected_comment) in [
        ("dengln", "登录", "deng lu"),
        ("kryi", "可以", "ke yi"),
        ("niho", "你好", "ni hao"),
        ("wodetain", "我的天", "wo de tian"),
        ("wenjn", "文件", "wen jian"),
        ("weijn", "围巾", "wei jin"),
        ("shjn", "时间", "shi jian"),
        ("bjng", "北京", "bei jing"),
        ("pgyo", "朋友", "peng you"),
        ("chanpnm", "产品名", "chan pin ming"),
    ] {
        let cands = sess.query_once(py, "");
        let hit = cands.iter().take(2).find(|c| c.text == expected_word);
        assert!(
            hit.is_some(),
            "typo '{}' expected '{}' in top-2, got {:?}",
            py,
            expected_word,
            cands.iter().take(6).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
        );
        let hit = hit.unwrap();
        assert_eq!(
            hit.comment.as_deref(),
            Some(expected_comment),
            "corrected candidate '{}' for '{}' must show correct pinyin '{}', got {:?}",
            expected_word,
            py,
            expected_comment,
            hit.comment
        );
    }

    // 2.5 强力档位（TypoLevel::Strong）：允许跨远距键盘误按纠错（如 knyi -> 可以 ke yi）
    sess.config.typo_level = tj_core::TypoLevel::Strong;
    let knyi = sess.query_once("knyi", "");
    assert_eq!(knyi.first().map(|c| c.text.as_str()), Some("可以"));
    assert_eq!(knyi.first().and_then(|c| c.comment.as_deref()), Some("ke yi"));
    sess.config.typo_level = tj_core::TypoLevel::Standard;

    // 3. 正常打对的词与纯简拼绝不多余显示纠错拼音（同时验证产品名 tongjia -> 桐家 #1）
    assert_eq!(
        sess.query_once("tongjia", "").first().map(|c| c.text.as_str()),
        Some("桐家")
    );
    for clean_py in ["nihao", "zhongguo", "smys", "wmqcf"] {
        let cands = sess.query_once(clean_py, "");
        assert!(
            cands.first().is_some_and(|c| c.comment.is_none()),
            "clean input '{}' #1 must NOT show correction comment, got {:?}",
            clean_py,
            cands.first().map(|c| (&c.text, &c.comment))
        );
    }

    // 4. 关闭 show_correction_pinyin 后，纠错候选不再显示 comment
    sess.config.show_correction_pinyin = false;
    let niho_no_hint = sess.query_once("niho", "");
    assert_eq!(niho_no_hint.first().map(|c| c.text.as_str()), Some("你好"));
    assert_eq!(niho_no_hint.first().and_then(|c| c.comment.as_deref()), None);
    sess.config.show_correction_pinyin = true;

    // 5. 关闭智能纠错（TypoLevel::Off）后，niho 不再把「你好」纠正到首位
    sess.config.typo_level = tj_core::TypoLevel::Off;
    let niho_off = sess.query_once("niho", "");
    assert_ne!(
        niho_off.first().map(|c| c.text.as_str()),
        Some("你好"),
        "TypoLevel::Off must disable typo correction for 'niho', got {:?}",
        niho_off.iter().take(4).map(|c| &c.text).collect::<Vec<_>>()
    );
    sess.config.typo_level = tj_core::TypoLevel::Standard;

    // 6. 模糊音（z_zh=true）下：
    //    - zongguo 不再被零共现伪词「总国」锁首位，直接出「中国」#1 并显示正确拼音 `zhong guo`；
    //    - 真正拥有精确词典真词的 zongli 仍锁精确真词「总理」#1（无纠错注释）。
    sess.config.fuzzy.z_zh = true;
    let zg = sess.query_once("zongguo", "");
    assert_eq!(
        zg.first().map(|c| (c.text.as_str(), c.comment.as_deref())),
        Some(("中国", Some("zhong guo"))),
        "fuzzy zongguo must surface 中国 #1 with 'zhong guo' hint instead of pseudo-word lock, got {:?}",
        zg.iter().take(4).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
    );
    let zl = sess.query_once("zongli", "");
    assert!(
        zl.first().is_some_and(|c| c.text == "总理" && c.evidence.edits.is_clean() && c.comment.is_none()),
        "fuzzy zongli must still lock real exact dict word 总理 #1 without comment, got {:?}",
        zl.iter().take(4).map(|c| (&c.text, &c.comment)).collect::<Vec<_>>()
    );
    sess.config.fuzzy.z_zh = false;

    // 7. 体检核心门禁回归：nihao 无伪词占位、weijn 命中文件、常用词前两席固定留给中文（符号从 #3 开始）
    let nh = sess.query_once("nihao", "");
    for pseudo in ["你号", "尼好", "泥好", "你豪"] {
        assert!(
            !nh.iter().take(9).any(|c| c.text == pseudo),
            "nihao first page must not contain pseudo-word '{pseudo}', got {:?}",
            nh.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    let wj = sess.query_once("weijn", "");
    assert!(
        wj.iter().take(8).any(|c| c.text == "文件"),
        "weijn must recall 文件 in top-8, got {:?}",
        wj.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );
    for word_py in ["xiexie", "zaijian", "gongzuo", "lvxing", "banzhuan"] {
        let cs = sess.query_once(word_py, "");
        let is_cjk = |s: &str| !s.is_empty() && s.chars().all(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
        assert!(
            cs.len() >= 2 && is_cjk(&cs[0].text) && is_cjk(&cs[1].text),
            "{word_py} must reserve top-2 slots for Chinese words before symbols, got {:?}",
            cs.iter().take(4).map(|c| (&c.text, c.source)).collect::<Vec<_>>()
        );
    }
    sess.config.fuzzy = tj_core::FuzzyConfig::default();
}

#[test]
fn test_smart_format_email_domain_and_vmode_datetime() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 邮箱补全：逐键敲 `wotrix@f` 后按空格 -> 直接上屏 `wotrix@foxmail.com`
    for ch in "wotrix@f".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(sess.candidates()[0].text, "wotrix@foxmail.com");
    assert_eq!(
        sess.handle_char(' ', false),
        KeyOutcome::Commit("wotrix@foxmail.com".into())
    );
    assert!(!sess.is_composing());

    // 2. 域名补全：`github.` + 空格 -> `github.com`
    for ch in "github.".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(sess.candidates()[0].text, "github.com");
    assert_eq!(
        sess.handle_char(' ', false),
        KeyOutcome::Commit("github.com".into())
    );

    // 3. 协议补全：`https:` + 空格 -> `https://`
    for ch in "https:".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(sess.candidates()[0].text, "https://");
    assert_eq!(
        sess.handle_char(' ', false),
        KeyOutcome::Commit("https://".into())
    );

    // 4. V 模式日期与时间格式化：`v2026.12.6` / `v14:30`
    for ch in "v2026.12.6".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(sess.candidates()[0].text, "2026年12月6日");
    assert_eq!(
        sess.handle_char(' ', false),
        KeyOutcome::Commit("2026年12月6日".into())
    );

    for ch in "v14:30".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(sess.candidates()[0].text, "14时30分");
    assert_eq!(
        sess.handle_char(' ', false),
        KeyOutcome::Commit("14时30分".into())
    );

    // 5. 验证 tongjia 展开候选质量：不再被大量「×家/×加」生造两单字刷屏，前 30 项内必须浮现首音节常用单字「同」「通」
    let tj_cands = sess.query_once("tongjia", "");
    let top30: Vec<&str> = tj_cands.iter().take(30).map(|c| c.text.as_str()).collect();
    println!("tongjia top30 = {:?}", top30);
    assert!(
        top30.contains(&"同") && top30.contains(&"通"),
        "tongjia top30 must surface common prefix chars 同/通 instead of cartesian noise, got {:?}",
        top30
    );
    assert!(
        !top30.contains(&"酮家") && !top30.contains(&"桶家"),
        "tongjia top30 must prune cartesian two-single-char noise, got {:?}",
        top30
    );
}

#[test]
fn changing_weights_invalidates_cached_prefix_scores() {
    let Some(mut sess) = make_real_session() else { return };
    let raw = "jintianwanshangyiqiqusanbuba";
    let _ = sess.query_once_cached(raw, "");
    sess.config.lex_weight = 0.0;
    let cold = sess.query_once(raw, "");
    let warm = sess.query_once_cached(raw, "");
    assert!(!cold.is_empty());
    for (a, b) in warm.iter().zip(&cold).take(10) {
        assert_eq!((&a.text, a.score()), (&b.text, b.score()));
    }
    assert_eq!(warm.len(), cold.len());
}

#[test]
fn cached_edits_backspace_and_context_match_fresh_scores() {
    let Some(mut sess) = make_real_session() else { return };
    let raw = "jintianwanshangyiqiqusanbuba";
    let learned = sess.query_once(raw, "").remove(0);
    sess.userdb_mut().observe_commit(None, &learned.text, &learned.steps);
    for (input, ctx) in [
        (raw, ""),
        (&raw[..21], ""),
        (&raw[..14], ""),
        (&raw[..22], ""),
        ("jintianwanshangyiqiquchifan", ""),
        ("jintian'wan'shangyiqiquchifan", ""),
        (raw, "我觉得"),
        (raw, ""),
        ("xian", ""),
        (raw, ""),
    ] {
        let warm = sess.query_once_cached(input, ctx);
        let cold = sess.query_once(input, ctx);
        assert_eq!(warm.len(), cold.len(), "{input}");
        for (a, b) in warm.iter().zip(&cold).take(12) {
            assert_eq!(a.text, b.text, "{input}");
            assert_eq!(a.evidence.edits, b.evidence.edits, "{input}");
            assert!((a.score() - b.score()).abs() < 1e-5, "{input} {}", a.text);
        }
    }
}

#[test]
fn prefix_cache_survives_backspace_and_changed_boundaries() {
    let Some(mut sess) = make_real_session() else { return };
    // 覆盖长词与单字均命中、缩回短串、重输、换分音位置及改写中段。
    for raw in [
        "woxiangqushanghaichishengjianbao",
        "woxiangqushanghaichishengjianba",
        "woxiangqushanghaichishengjianbao",
        "woxiangqushanghaichisheng'jianbao",
        "woxiangqushanghaichixiaolongbao",
        "woxiang",
        "woxiangqushanghaichishengjianbao",
        "bugaime",
    ] {
        let cold = sess.query_once(raw, "");
        let warm = sess.query_once_cached(raw, "");
        assert_eq!(warm.len(), cold.len(), "{raw}");
        for (a, b) in warm.iter().zip(&cold) {
            assert_eq!(a.text, b.text, "{raw}");
            assert_eq!(a.evidence.edits, b.evidence.edits, "{raw} {}", a.text);
            assert!((a.score() - b.score()).abs() < 1e-8, "{raw} {}", a.text);
        }
    }
}

#[test]
fn test_incremental_cache_equivalence_and_app_domain_ranking() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 长句逐键增量解码与冷解码 100% 等价（含声母未完态与完整整句）
    let long_py = "jintianwanshangyiqiqusanbuba";
    for end in 1..=long_py.len() {
        let prefix = &long_py[..end];
        let cold = sess.query_once(prefix, "");
        let warm = sess.query_once_cached(prefix, "");
        let cold_top: Vec<&str> = cold.iter().take(10).map(|c| c.text.as_str()).collect();
        let warm_top: Vec<&str> = warm.iter().take(10).map(|c| c.text.as_str()).collect();
        assert_eq!(
            warm_top, cold_top,
            "incremental cache diverged from cold decode at prefix '{}'",
            prefix
        );
    }

    // 2. 分应用语境学习：在 Code 中学「接口」、在 Chat 中学「借口」，切换场景实时翻转排序
    sess.userdb_mut().set_active_domain(tj_core::AppDomain::Code);
    for _ in 0..3 {
        for ch in "jiekou".chars() {
            sess.handle_char(ch, false);
        }
        let idx = sess
            .candidates()
            .iter()
            .position(|c| c.text == "接口")
            .expect("jiekou should contain 接口");
        assert_eq!(sess.select_candidate(idx), KeyOutcome::Commit("接口".into()));
    }

    sess.userdb_mut().set_active_domain(tj_core::AppDomain::Chat);
    for _ in 0..3 {
        for ch in "jiekou".chars() {
            sess.handle_char(ch, false);
        }
        let idx = sess
            .candidates()
            .iter()
            .position(|c| c.text == "借口")
            .expect("jiekou should contain 借口");
        assert_eq!(sess.select_candidate(idx), KeyOutcome::Commit("借口".into()));
    }

    sess.userdb_mut().set_active_domain(tj_core::AppDomain::Code);
    let code_top = sess.query_once_cached("jiekou", "");
    assert_eq!(
        code_top.first().map(|c| c.text.as_str()),
        Some("接口"),
        "Code domain top-1 should be 接口, got {:?}",
        code_top.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    sess.userdb_mut().set_active_domain(tj_core::AppDomain::Chat);
    let chat_top = sess.query_once_cached("jiekou", "");
    assert_eq!(
        chat_top.first().map(|c| c.text.as_str()),
        Some("借口"),
        "Chat domain top-1 should be 借口, got {:?}",
        chat_top.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
}

#[test]
fn learned_homophones_follow_context_and_respect_manual_choices() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if !tj_lm::NeuralReranker::model_present(&dir) {
        return;
    }
    let model = tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap();
    sess.set_neural(Some(Arc::new(model)));
    let raw = "yuyan";
    let learned = sess.query_once(raw, "大胆").remove(0);
    assert_eq!(learned.text, "预言");
    sess.userdb_mut()
        .observe_commit(Some("大胆"), "预言", &learned.steps);
    for (ctx, word) in [
        ("", "预言"),
        ("大胆", "预言"),
        ("编程", "语言"),
        ("编程，", "预言"),
        ("ASCII", "预言"),
        ("编程", "语言"),
    ] {
        let cached = sess.query_once_cached(raw, ctx);
        assert_eq!(cached[0].text, word, "{ctx}");
        let fresh = sess.query_once(raw, ctx);
        assert_eq!(cached[0].text, fresh[0].text);
        assert!((cached[0].score() - fresh[0].score()).abs() < 1e-6);
    }
    sess.config.enable_neural_rerank = false;
    assert_eq!(sess.query_once(raw, "编程")[0].text, "预言");
    sess.config.enable_neural_rerank = true;
    sess.userdb_mut().pin_word(raw, "预言", 0);
    assert_eq!(sess.query_once_cached(raw, "编程")[0].text, "预言");
    sess.userdb_mut().unpin_word(raw, "预言");
    sess.userdb_mut().block_word(raw, "语言");
    assert!(!sess
        .query_once_cached(raw, "编程")
        .iter()
        .any(|c| c.text == "语言"));
    sess.userdb_mut().unblock_word(raw, "语言");

    // 明确在相同前文下选了另一个词，撤回后应立刻恢复模型判断。
    sess.set_context_before("编程");
    for ch in raw.chars() {
        sess.handle_char(ch, false);
    }
    let idx = sess
        .snapshot()
        .candidates
        .iter()
        .position(|c| c.text == "预言")
        .unwrap();
    assert_eq!(
        sess.select_candidate(idx),
        KeyOutcome::Commit("预言".into())
    );
    assert_eq!(sess.query_once_cached(raw, "编程")[0].text, "预言");
    assert_eq!(sess.revert_last_commit().as_deref(), Some("预言"));
    assert_eq!(sess.query_once_cached(raw, "编程")[0].text, "语言");

    // 同音自造词即使没有 USER 标记，也要保留。
    let mut custom = learned.steps.clone();
    custom[0].word = "羽焱".into();
    for _ in 0..6 {
        sess.userdb_mut().observe_commit(None, "羽焱", &custom);
    }
    assert_eq!(sess.query_once_cached(raw, "编程")[0].text, "羽焱");
}

#[test]
fn final_slots_preserve_pins_after_snippets_and_symbols() {
    let Some(mut sess) = make_real_session() else { return };
    let raw = "nihao";
    sess.userdb_mut().set_snippet_triggers(vec![(raw.into(), "你好，稍等一下".into())]);
    sess.userdb_mut().pin_word(raw, "拟好", 0);
    sess.userdb_mut().pin_word(raw, "你好", 2);
    for list in [sess.query_once(raw, ""), sess.query_once_cached(raw, "")] {
        for (slot, expected) in [(0, "拟好"), (2, "你好")] {
            assert_eq!(list[slot].text, expected);
            assert!(list[slot].flags.contains(tj_core::WordFlags::PINNED));
            assert_eq!(list.iter().filter(|c| c.text == expected).count(), 1);
        }
        assert_eq!(list[1].text, "你好，稍等一下");
    }
}

#[test]
fn blocked_words_cannot_return_through_late_suggestions() {
    let Some(mut sess) = make_real_session() else { return };
    let raw = "nihao";
    sess.userdb_mut().set_snippet_triggers(vec![(raw.into(), "你好".into())]);
    sess.userdb_mut().block_word(raw, "你好");
    assert!(!sess.query_once_cached(raw, "").iter().any(|c| c.text == "你好"));
    assert!(sess.userdb_mut().unblock_word(raw, "你好"));
    assert_eq!(sess.query_once_cached(raw, "")[0].text, "你好");
}

#[test]
fn personal_suggestions_do_not_displace_or_restore_explicit_choices() {
    let Some(mut sess) = make_real_session() else { return };
    let raw = "shoujihao";
    let phone = "13800138000";
    sess.userdb_mut().observe_personal_text(phone);
    sess.userdb_mut().pin_word(raw, "手机好", 1);
    let list = sess.query_once_cached(raw, "");
    assert_eq!(list[1].text, "手机好");
    assert_eq!(list[2].text, phone);
    sess.userdb_mut().block_word(raw, phone);
    assert!(!sess.query_once_cached(raw, "").iter().any(|c| c.text == phone));
}

#[test]
fn deletion_promotion_respects_the_shared_first_page_budget() {
    let Some(sess) = make_real_session() else { return };
    let input = "shijin";
    let clean = sess.query_once(input, "")[0].clone();
    assert!(clean.evidence.edits.is_clean());
    let mut pool: Vec<_> = (0..12).map(|i| {
        let mut item = clean.clone();
        item.text = format!("词{i}");
        item.evidence.lex_score -= i as f64;
        item
    }).collect();
    for (index, freq) in [(4, 30_000), (6, 60_000)] {
        pool[index].evidence.edits.typo_del = 1;
        pool[index].steps[0].freq = freq;
    }
    for cap in [0, 1, 2] {
        let mut list = pool.clone();
        tj_ranker::CandidateRanker::rank_with_typo_cap(
            &mut list, input, true, &sess.userdb(), &sess.config, cap,
        );
        assert_eq!(list.len(), pool.len());
        assert_eq!(list[0].text, "词0");
        assert_eq!(list.iter().take(9).filter(|c| c.evidence.edits.typo_del == 1).count(), cap);
        if cap > 0 {
            assert_eq!(list[2].text, "词6");
        }
    }
}

#[test]
fn whole_word_correction_uses_language_evidence_and_respects_boundaries() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    for (raw, word) in [
        ("taohaochile", "太好吃了"),
        ("taohaokanle", "太好看了"),
        ("shirufa", "输入法"),
        ("kuaididanhai", "快递单号"),
        ("wanzhanghao", "晚上好"),
    ] {
        let list = sess.query_once(raw, "");
        let found = list
            .iter()
            .take(3)
            .find(|c| c.text == word)
            .unwrap_or_else(|| {
                panic!(
                    "missing {word} for {raw}: {:?}",
                    list.iter().take(3).map(|c| &c.text).collect::<Vec<_>>()
                )
            });
        assert_eq!(found.evidence.edits.typo_sub, 1);
        assert_eq!(found.steps.len(), 1);
        assert!(found.is_full_coverage(raw.len()));
        assert!(found.comment.is_some());
        for end in 1..=raw.len() {
            let prefix = &raw[..end];
            let cold = sess.query_once(prefix, "");
            let cached = sess.query_once_cached(prefix, "");
            let head = |items: &[tj_core::Candidate]| {
                items
                    .iter()
                    .take(8)
                    .map(|c| (c.text.clone(), c.score()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(head(&cold), head(&cached), "{prefix}");
        }
    }
    for raw in ["tao'hao'chi'le", "taoHaoChiLe"] {
        assert!(!sess
            .query_once(raw, "")
            .iter()
            .any(|c| c.text == "太好吃了"));
    }
    let raw = "taohaochile";
    let list = sess.query_once(raw, "");
    assert_eq!(list[0].text, "讨好吃了");
    assert_eq!(list[1].text, "太好吃了");
    assert!(list[1].evidence.neighbor_alternative);
    assert_eq!(list[1].evidence.neural_delta, 0.0);
    assert_eq!(
        list.iter()
            .filter(|c| c.evidence.neighbor_alternative)
            .count(),
        1
    );
    sess.userdb_mut().pin_word(raw, "讨好吃了", 0);
    let pinned = sess.query_once_cached(raw, "");
    assert_eq!(pinned[0].text, "讨好吃了");
    assert!(pinned[0].flags.contains(tj_core::WordFlags::PINNED));
    assert!(!pinned.iter().any(|c| c.evidence.neighbor_alternative));
    sess.userdb_mut().unpin_word(raw, "讨好吃了");
    sess.userdb_mut().block_word(raw, "太好吃了");
    assert!(!sess
        .query_once_cached(raw, "")
        .iter()
        .any(|c| c.text == "太好吃了"));
    sess.userdb_mut().unblock_word(raw, "太好吃了");
    assert_eq!(sess.query_once_cached(raw, "")[1].text, "太好吃了");
    sess.config.enable_smart_typo = false;
    assert!(!sess
        .query_once_cached(raw, "")
        .iter()
        .any(|c| c.text == "太好吃了"));
}

#[test]
fn whole_word_correction_distinguishes_fragments_from_a_learned_phrase() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let raw = "taohaokanle";
    let clean = sess.query_once(raw, "")[0].clone();
    assert_eq!(clean.text, "讨好看了");
    let suffix = clean.steps.last().unwrap();
    assert_eq!(suffix.word, "看了");
    sess.userdb_mut()
        .observe_commit(None, "看了", std::slice::from_ref(suffix));
    let ranked = sess.query_once_cached(raw, "");
    assert!(ranked[0].evidence.personal_delta > 0.0);
    assert_eq!(ranked[1].text, "太好看了");
    assert!(ranked[1].evidence.neighbor_alternative);
    sess.userdb_mut()
        .observe_commit(None, &clean.text, &clean.steps);
    let learned = sess.query_once_cached(raw, "");
    assert_eq!(learned[0].text, clean.text);
    assert!(!learned.iter().any(|c| c.evidence.neighbor_alternative));
}

#[test]
fn whole_word_correction_requires_agreement_to_pass_clean_phrases() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    let Some(model) = tj_lm::NeuralReranker::try_open_dir(&dir, 2) else {
        return;
    };
    sess.set_neural(Some(Arc::new(model)));
    for (raw, word, rejected) in [
        ("taohaochile", "太好吃了", "讨好吃了"),
        ("taohaokanle", "太好看了", "讨好看了"),
    ] {
        let list = sess.query_once(raw, "");
        assert_eq!(list[0].text, word);
        assert!(list[0].evidence.neighbor_alternative);
        assert!(
            !list.iter().take(9).any(|c| c.text == rejected),
            "{raw}: 神经否决的多步凑词不应留在首屏: {rejected}"
        );
        assert_eq!(list[1].text, "讨好");
        assert!(list[1].evidence.edits.is_clean());
        assert!(list.iter().skip(1).take(9).all(|c| c.evidence.neural_delta <= 0.0));
    }
    for (raw, word) in [
        ("wanshangyao", "晚上要"),
        ("kuaididangao", "快递蛋糕"),
        ("jiaojusheji", "教具设计"),
        ("xiangniya", "想你呀"),
        ("zaijianla", "再见啦"),
        ("nihaoya", "你好呀"),
        ("taichoule", "太丑了"),
    ] {
        let list = sess.query_once(raw, "");
        assert_eq!(list[0].text, word, "{raw}");
        assert!(list[0].evidence.edits.is_clean());
        assert!(
            list.iter()
                .take(9)
                .filter(|c| c.evidence.neighbor_alternative)
                .count()
                <= 1
        );
    }
    for raw in ["tai'ke'si'le", "taiKeSiLe"] {
        assert!(!sess
            .query_once(raw, "")
            .iter()
            .any(|c| c.evidence.neighbor_alternative));
    }
    assert_eq!(sess.query_once("xiangjiya", "")[0].text, "想你呀");
    let ctx = "解释一下什么是气";
    assert_eq!(sess.query_once_cached("houbianhua", ctx)[0].text, "候变化");
}

#[test]
fn multi_edit_words_respect_input_boundaries_and_existing_corrections() {
    let Some(mut sess) = make_real_session() else { return };
    for (raw, word, count) in [
        ("xshurufa", "输入法", 1),
        ("djurufa", "输入法", 2),
        ("hsurufa", "输入法", 1),
        ("sgyrufa", "输入法", 2),
        ("shuruuffa", "输入法", 2),
        ("rengojfzhineng", "人工智能", 2),
        ("shenduuexi", "深度学习", 1),
        ("ronqihua", "容器化", 1),
        ("jijiezhiui", "季节之一", 1),
        ("shurufa", "输入法", 0),
    ] {
        let list = sess.query_once_cached(raw, "");
        assert_eq!(list[0].text, word, "{raw}");
        assert_eq!(list[0].evidence.edits.total_typos(), count, "{raw}");
        assert_eq!(list[0].text, sess.query_once(raw, "")[0].text);
    }
    let raw = "sgyrufa";
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if tj_lm::NeuralReranker::model_present(&dir) {
        sess.set_neural(Some(Arc::new(tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap())));
        for (input, ctx, expected) in [
            ("taohole", "", "讨好了"),
            ("jijiezhiui", "", "季节之一"),
            ("xingnenbgouhua", "", "性能优化"),
            ("dezhidhi", "我想了解关于环境仲裁", "的知识"),
        ] {
            assert_eq!(sess.query_once_cached(input, ctx)[0].text, expected);
        }
    }
    let corrected = sess.query_once(raw, "").remove(0);
    assert_eq!(corrected.steps[0].pinyin, "shu'ru'fa");
    sess.userdb_mut().block_word(raw, "输入法");
    assert!(!sess.query_once_cached(raw, "").iter().any(|c| c.text == "输入法"));
    sess.userdb_mut().unblock_word(raw, "输入法");
    sess.config.typo_level = tj_core::TypoLevel::Off;
    assert!(!sess.query_once_cached(raw, "").iter().any(|c| c.evidence.edits.total_typos() > 0));
    sess.config.typo_level = tj_core::TypoLevel::Standard;
    for explicit in ["sgy'ru'fa", "sgyruFA", "shuruf", "beijingt", "github"] {
        assert!(!sess.query_once(explicit, "").iter().any(|c| {
            c.steps.len() == 1 && c.evidence.edits.total_typos() == 2
        }), "{explicit}");
    }
}

#[test]
fn neighbor_substitution_survives_a_full_syllable_budget() {
    let Some(mut sess) = make_real_session() else { return };
    // tao 自身合法，按短音节优先尝试替换时，ta / tao 的其他邻键会先占完六个名额。
    for ch in "taochoule".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let first = &sess.candidates()[0];
    assert_eq!(first.text, "太丑了");
    assert_eq!(first.comment.as_deref(), Some("tai chou le"));
    assert_eq!(first.evidence.edits.typo_sub, 1);
    assert!(first.is_full_coverage("taochoule".len()));
    assert_eq!(sess.query_once("taochoule", "")[0].text, first.text);
    assert_eq!(sess.candidates()[1].text, "太臭了");
    assert_eq!(sess.candidates()[1].comment.as_deref(), Some("tai chou le"));
    for (py, expected) in [
        ("taochou", "太丑"),
        ("taomeile", "太美了"),
        ("taoguile", "太贵了"),
        ("taolengle", "太冷了"),
        ("taobaiwang", "淘宝网"),
        ("rengongzhuneng", "人工智能"),
        ("shenduxuexu", "深度学习"),
    ] {
        let list = sess.query_once(py, "");
        let top = list.iter().take(3).map(|c| c.text.as_str()).collect::<Vec<_>>();
        assert!(top.contains(&expected), "{py}: {top:?}");
    }
    for (py, expected) in [
        ("taichoule", "太丑了"),
        ("taochule", "掏出了"),
        ("taobao", "淘宝"),
        ("taobaowang", "淘宝网"),
        ("gaochou", "稿酬"),
    ] {
        let top = &sess.query_once(py, "")[0];
        assert_eq!(top.text, expected, "{py}");
        assert_eq!(top.evidence.edits.total_typos(), 0);
    }
    let explicit = sess.query_once("tao'chou'le", "");
    assert!(!explicit.iter().any(|c| c.text == "太丑了"));
    sess.config.typo_level = tj_core::TypoLevel::Off;
    let off = sess.query_once("taochoule", "");
    assert!(off.iter().all(|c| c.text != "太丑了" && c.evidence.edits.typo_sub == 0));
}

#[test]
fn corrected_homophones_respect_user_choices_and_work_without_hints() {
    let Some(mut sess) = make_real_session() else { return };
    sess.config.show_correction_pinyin = false;
    let py = "taochoule";
    let top = sess.query_once(py, "");
    assert_eq!((top[0].text.as_str(), top[1].text.as_str()), ("太丑了", "太臭了"));
    assert!(top[1].evidence.grouped_homophone);
    assert_eq!(top[1].evidence.ranker_delta, 0.0);
    assert!(top.iter().skip(2).take(3).any(|c| c.text == "稿酬了"));
    // 学过首选并不代表用户希望更换第二项。
    sess.userdb_mut().observe_commit(None, &top[0].text, &top[0].steps);
    assert_eq!(sess.query_once(py, "")[1].text, "太臭了");
    sess.userdb_mut().pin_word(py, "稿酬了", 1);
    assert_eq!(sess.query_once(py, "")[1].text, "稿酬了");
    sess.userdb_mut().unpin_word(py, "稿酬了");
    sess.userdb_mut().block_word(py, "太臭了");
    let filtered = sess.query_once(py, "");
    assert_eq!(filtered[0].text, "太丑了");
    assert!(!filtered.iter().any(|c| c.text == "太臭了"));
}

#[test]
fn learned_particle_does_not_reward_an_unrelated_spelling_correction() {
    let Some(mut sess) = make_real_session() else { return };
    let particle = sess.query_once("le", "").into_iter().find(|c| c.text == "了").unwrap();
    let exact = sess.query_once("gaochoule", "");
    let before = exact.iter().find(|c| c.text == "稿酬了").unwrap().score();
    for _ in 0..32 {
        sess.userdb_mut().observe_commit(None, "了", &particle.steps);
    }
    // 正确拼写仍能使用原来的偏好，之前的错键不能借用独立语气词的学习次数。
    let exact = sess.query_once("gaochoule", "");
    let learned = exact.iter().find(|c| c.text == "稿酬了").unwrap();
    assert!(learned.score() > before);
    assert!(learned.evidence.personal_delta > 0.0);
    assert_eq!(learned.evidence.neural_delta, 0.0);
    assert!((learned.score() - before - learned.evidence.personal_delta).abs() < 1e-8);
    for (py, word) in [("taochoule", "太丑了"), ("taoguile", "太贵了"), ("taolengle", "太冷了")] {
        let top = sess.query_once(py, "");
        assert_eq!(top[0].text, word, "{py}");
        if py == "taochoule" {
            assert_eq!(top[1].text, "太臭了");
        }
    }
}

#[test]
fn close_corrections_share_a_reading_without_overriding_a_clear_runner_up() {
    let Some(sess) = make_real_session() else { return };
    for (py, first, second) in [
        ("kianli", "建立", "简历"),
        ("suijian", "时间", "事件"),
        ("jjeshi", "解释", "皆是"),
        // 校准词频中 背景(58.9k) 远高于 背影(5.8k)，同音词本身自然稳居第二，背影留在前三。
        ("beiuing", "北京", "背景"),
    ] {
        let top = sess.query_once(py, "");
        assert_eq!((top[0].text.as_str(), top[1].text.as_str()), (first, second), "{py}");
    }
    assert!(
        sess.query_once("beiuing", "").iter().take(3).any(|c| c.text == "背影"),
        "beiuing 应在 top-3 保留背影"
    );
}

#[test]
fn test_clean_exact_first_page_suppresses_fake_typos_and_fixes_pinyin_hints() {
    let Some(sess) = make_real_session() else {
        return;
    };

    // 1. 高置信精确全拼首屏（前 5 席）严禁出现低价值假纠错（如 nihaoya->记好呀/你要呀、zaijianla->再将蜡、
    //    chifanle->吃放了、haohaoa->要好啊/搞好啊、xiangniya->相比呀、zhongguo->重活/终于哦）
    for (py, expected_top1, expected_prefix) in [
        ("nihaoya", "你好呀", Some("你好")),
        ("zaijianla", "再见啦", Some("再见")),
        ("chifanle", "吃饭了", Some("吃饭")),
        ("haohaoa", "好好啊", Some("好好")),
        ("xiangniya", "想你呀", Some("想你")),
        ("buhaoyisi", "不好意思", Some("不好")),
        ("zhongguo", "中国", None),
        ("nihao", "你好", None),
    ] {
        let cands = sess.query_once(py, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected_top1),
            "exact input '{}' top-1 expected '{}', got {:?}",
            py,
            expected_top1,
            cands.first().map(|c| &c.text)
        );
        let fake_typos_in_top5: Vec<&str> = cands
            .iter()
            .take(5)
            .filter(|c| c.evidence.edits.total_typos() > 0 && !c.correction_cost().is_single_del_high_freq)
            .map(|c| c.text.as_str())
            .collect();
        assert!(
            fake_typos_in_top5.is_empty(),
            "exact input '{}' leaked fake typo candidates into top-5: {:?} (all top-6: {:?})",
            py,
            fake_typos_in_top5,
            cands.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
        );
        if let Some(pref) = expected_prefix {
            assert!(
                cands.iter().take(5).any(|c| c.text == pref),
                "exact input '{}' should surface prefix '{}' in top-5, got {:?}",
                py,
                pref,
                cands.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
            );
        }
    }

    // 2. 真实错拼与高置信漏字纠错必须 100% 完好，且纠错拼音注释绝不把合法音节拆坏（如 mi gao 绝不成 mi ga o）
    let mihao = sess.query_once("mihao", "");
    assert_eq!(mihao[0].text, "你好");
    assert_eq!(mihao[0].comment.as_deref(), Some("ni hao"));
    for c in mihao.iter().take(10) {
        if let Some(cmt) = &c.comment {
            assert!(
                !cmt.contains("ga o") && !cmt.contains("hu o") && !cmt.contains("xu e"),
                "broken syllable split in correction comment: {} -> '{}'",
                c.text,
                cmt
            );
        }
    }
    let wenjin = sess.query_once("wenjin", "");
    assert!(
        wenjin.iter().take(3).any(|c| c.text == "文件"),
        "high-confidence deletion typo 'wenjin' must keep '文件' in top-3, got {:?}",
        wenjin.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    // gongzu：精确词「共组/公族」均为低频或 LM OOV，高置信漏字词「工作」凭原始分自然胜出，绝不被 OOV 冷词「公族」反压到 #3！
    let gongzu = sess.query_once("gongzu", "");
    assert_eq!(
        gongzu.first().map(|c| c.text.as_str()),
        Some("工作"),
        "gongzu should promote high-freq deletion correction '工作' over OOV cold words, got {:?}",
        gongzu.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    // shijin：精确词「使劲」是真实高频常用词，必须继续锁在 #1，「时间」稳居 #2
    let shijin = sess.query_once("shijin", "");
    assert_eq!(shijin[0].text, "使劲");
    assert_eq!(shijin[1].text, "时间");
}

#[test]
fn test_deferred_conversion_and_ascii_period_protection() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 空格分词整句延迟转换
    let r1 = sess
        .deferred_convert("wo jintian yao qu shanghai")
        .expect("should convert spaced pinyin sentence");
    assert_eq!(r1.expected, "wo jintian yao qu shanghai");
    assert_eq!(r1.replacement, "我今天要去上海");

    // 2. 中英混输：URL / 域名 / 大写缩写 / 命令 / 驼峰与下划线变量自动保留，仅拼音转中文
    let r2 = sess
        .deferred_convert("wo jintian yao gei github.com ti yige PR")
        .expect("should convert mixed sentence");
    assert_eq!(r2.replacement, "我今天要给 github.com 提一个 PR");

    let r3 = sess
        .deferred_convert("yong git commit tijiao user_id he useState")
        .expect("should protect git/code identifiers");
    assert!(
        r3.replacement.contains("git commit")
            && r3.replacement.contains("user_id")
            && r3.replacement.contains("useState")
            && r3.replacement.contains("提交"),
        "mixed code sentence unexpected: {}",
        r3.replacement
    );

    // 3. 纯命令 / URL / 邮箱 / 英文短语：返回 None，绝不误改代码或网址
    for keep in [
        "git status",
        "cargo build --release",
        "https://github.com/wotrix",
        "wotrix@foxmail.com",
        "hello world",
    ] {
        assert!(
            sess.deferred_convert(keep).is_none(),
            "pure english/code '{}' must not be converted",
            keep
        );
    }

    // 4. 单段错拼走本地纠错，并支持连按循环切词与 Esc 一键还原原文
    let r4 = sess
        .deferred_convert("shijian")
        .expect("should convert shijian");
    assert_eq!(r4.replacement, "时间");
    assert!(r4.total >= 2, "shijian should provide multiple candidates for cycling");
    let c2 = sess.deferred_cycle().expect("cycle #2");
    assert_eq!(c2.expected, "时间");
    assert_ne!(c2.replacement, "时间");
    let rev = sess.deferred_revert().expect("revert to original");
    assert_eq!(rev.expected, c2.replacement);
    assert_eq!(rev.replacement, "shijian");
    assert!(rev.reverted);

    let r_typo = sess.deferred_convert("mihao").expect("typo mihao");
    assert_eq!(r_typo.replacement, "你好");

    // 5. 非组词态按大写字母（Shift+A..Z 或 CapsLock）必须直接 PassThrough，绝不出候选窗；
    //    已在组词态中（如 woyong + Rust）仍允许混入大写字母。
    sess.handle_escape();
    assert_eq!(sess.handle_char('A', true), KeyOutcome::PassThrough);
    assert!(!sess.is_composing(), "uppercase in idle state must not start composition");
    assert_eq!(sess.handle_char('H', false), KeyOutcome::PassThrough);
    assert!(!sess.is_composing(), "CapsLock uppercase must not start composition");

    // 6. 英文字母后裸 `.` 自动输出半角英文句点（如 wotrix@foxmail.com），中文汉字后仍输出 `。`
    sess.set_context_before("wotrix@foxmail");
    assert_eq!(sess.handle_char('.', false), KeyOutcome::PassThrough);
    sess.set_context_before("你好");
    assert_eq!(
        sess.handle_char('.', false),
        KeyOutcome::Commit("。".to_string())
    );
}

#[test]
fn test_lowercase_mixed_cn_en_and_preedit_display() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 全小写「全拼/简拼/混拼 + 常见英文词」直接出 #1，且 Preedit 保持英文完整不乱插撇号
    for (input, expected_top1, expected_preedit) in [
        ("shurufalogo", "输入法logo", "shu'ru'fa'logo"),
        ("shurflogo", "输入法logo", "shu'r'f'logo"),
        ("shuruflogo", "输入法logo", "shu'ru'f'logo"),
        ("srflogo", "输入法logo", "s'r'f'logo"),
        ("shejilogo", "设计logo", "she'ji'logo"),
        ("yongexcel", "用Excel", "yong'excel"),
        ("daimademo", "代码demo", "dai'ma'demo"),
        ("kaiapp", "开app", "kai'app"),
        ("shurfexcel", "输入法Excel", "shu'r'f'excel"),
        ("shurfapp", "输入法app", "shu'r'f'app"),
        ("yongvr", "用VR", "yong'vr"),
    ] {
        let _ = sess.handle_escape();
        for ch in input.chars() {
            sess.handle_char(ch, false);
        }
        let snap = sess.snapshot();
        assert_eq!(
            snap.candidates.first().map(|c| c.text.as_str()),
            Some(expected_top1),
            "input '{}' expected #1 '{}', got {:?}",
            input,
            expected_top1,
            snap.candidates
                .iter()
                .take(5)
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            snap.active_pinyin_display, expected_preedit,
            "input '{}' expected preedit '{}', got '{}'",
            input, expected_preedit, snap.active_pinyin_display
        );
    }

    // 2. 负例防护：高频中文整词与核心纠错/前缀词绝不被英文边劫持
    for (input, expected_top1) in [
        ("woxihuanname", "我喜欢那么"),
        ("qubeijing", "去北京"),
        ("womeng", "我们"),
        ("tameng", "他们"),
        ("shijiang", "时间"),
        ("fangjiang", "房间"),
        ("weijn", "文件"),
        ("gongzu", "工作"),
        ("mihao", "你好"),
        ("bug", "不过"),
    ] {
        let cands = sess.query_once(input, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some(expected_top1),
            "guard input '{}' expected #1 '{}', got {:?}",
            input,
            expected_top1,
            cands.iter().take(4).map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
    }
}

#[test]
fn test_personal_memory_recall_and_long_phrase_jianpin_e2e() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 学会个人手机号、身份证、邮箱、收件地址后，中文语义直呼温和进入前排且不抢中文 Top-1
    {
        let mut udb = sess.userdb_mut();
        udb.observe_personal_text(
            "我的手机 13800138000 身份证 51010419900101123X 邮箱 wotrix@tongjia.dev",
        );
        udb.observe_personal_text("四川省成都市高新区天府大道中段666号3栋2单元");
    }

    for (py, expected) in [
        ("sjh", "13800138000"),
        ("shoujihao", "13800138000"),
        ("sfz", "51010419900101123X"),
        ("yx", "wotrix@tongjia.dev"),
        ("dz", "四川省成都市高新区天府大道中段666号3栋2单元"),
    ] {
        let cands = sess.query_once(py, "");
        assert!(
            cands.first().map(|c| c.text.as_str()) != Some(expected),
            "semantic trigger '{}' should keep Chinese Top-1 instead of hijacking with '{}'",
            py,
            expected
        );
        assert!(
            cands.iter().take(4).any(|c| c.text == expected),
            "semantic trigger '{}' expected '{}' in Top-4, got {:?}",
            py,
            expected,
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 敲邮箱前缀 wot 或 wotrix@，个人邮箱应出现在候选前排
    let email_prefix_cands = sess.query_once("wot", "");
    assert!(
        email_prefix_cands
            .iter()
            .take(4)
            .any(|c| c.text == "wotrix@tongjia.dev"),
        "prefix 'wot' expected learned email in Top-4, got {:?}",
        email_prefix_cands
            .iter()
            .take(5)
            .map(|c| &c.text)
            .collect::<Vec<_>>()
    );
    let email_at_cands = sess.query_once("wotrix@", "");
    assert_eq!(
        email_at_cands.first().map(|c| c.text.as_str()),
        Some("wotrix@tongjia.dev"),
        "smart format 'wotrix@' should prioritize learned personal email at #1, got {:?}",
        email_at_cands
            .iter()
            .take(5)
            .map(|c| &c.text)
            .collect::<Vec<_>>()
    );

    // 2. 打过一次 7 字常用短句并上屏后，下次直接敲 7 个简拼首字母即可直出上屏！
    for ch in "shoudaowomashangkanxia".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let commit = sess.select_candidate(0);
    assert_eq!(
        commit,
        KeyOutcome::Commit("收到我马上看下".to_string()),
        "expected full sentence commit"
    );

    let jp_cands = sess.query_once("sdwmskx", "");
    assert!(
        jp_cands.iter().take(3).any(|c| c.text == "收到我马上看下"),
        "learned 7-char phrase should appear in Top-3 for jianpin 'sdwmskx', got {:?}",
        jp_cands
            .iter()
            .take(5)
            .map(|c| &c.text)
            .collect::<Vec<_>>()
    );
}

#[test]
fn log_driven_context_guard_mixed_fairness_and_mid_sentence_typo() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let neural_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if let Some(rr) = tj_lm::NeuralReranker::try_open_dir(&neural_dir, 2) {
        sess.set_neural(Some(std::sync::Arc::new(rr)));
    }

    // 1. 标点结尾/BOM/带撇号残片上下文不得导致 .gram OOV 崩塌或英文/冷词反杀
    let dans = sess.query_once("dans", "可以做这个出来，");
    assert_eq!(dans.first().map(|c| c.text.as_str()), Some("但是"));

    let jix = sess.query_once("jix", "\u{FEFF}");
    assert_eq!(jix.first().map(|c| c.text.as_str()), Some("继续"));

    let zheli = sess.query_once("zheli", "'e'dian'ying");
    assert_eq!(zheli.first().map(|c| c.text.as_str()), Some("这里"));

    // 2. 带有效中文上文时：精确无错词不被纠错词反杀、单步精确整词不被多步拆词反杀、Emoji/合体字不得混入神经重排抢 #1
    let shuban = sess.query_once("shuban", "顺便优化一下");
    assert_eq!(
        shuban.first().map(|c| c.text.as_str()),
        Some("竖版"),
        "exact word 竖版 must not be overridden by typo 主板: {:?}",
        shuban.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    let dongxiao = sess.query_once("dongxiao", "做打字出来的那种很舒服的");
    assert_eq!(
        dongxiao.first().map(|c| c.text.as_str()),
        Some("动效"),
        "single-step exact word 动效 must not be overridden by multi-step 东西奥: {:?}",
        dongxiao.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    let buy = sess.query_once("buy", "然后");
    assert_ne!(
        buy.first().map(|c| c.text.as_str()),
        Some("嫑"),
        "EmojiOrSymbol 嫑 must never hijack Top-1: {:?}",
        buy.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 3. 2 字混拼公平性与英文 1-Edit 纠错防劫持
    let weix = sess.query_once("weix", "");
    assert_eq!(weix.first().map(|c| c.text.as_str()), Some("微信"));

    let shurf = sess.query_once("shurf", "");
    assert_eq!(shurf.first().map(|c| c.text.as_str()), Some("输入法"));

    let bhys = sess.query_once("bhys", "");
    assert_eq!(bhys.first().map(|c| c.text.as_str()), Some("不好意思"));

    // 4. 句中单声母漏韵母纠错（打了很多 / 打了很久 / 这个东西 / 没有问题）
    let dal_ctx = sess.query_once("dalhenduo", "比如我");
    assert_eq!(
        dal_ctx.first().map(|c| c.text.as_str()),
        Some("打了很多"),
        "mid-sentence l->le with ctx should rank 打了很多 #1: {:?}",
        dal_ctx.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let biruwodal = sess.query_once("biruwodalhenduo", "");
    assert_eq!(
        biruwodal.first().map(|c| c.text.as_str()),
        Some("比如我打了很多"),
        "full sentence mid-typo should rank 比如我打了很多 #1: {:?}",
        biruwodal.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
    let dalhenjiu = sess.query_once("dalhenjiu", "");
    assert!(
        dalhenjiu.iter().take(3).any(|c| c.text == "打了很久"),
        "dalhenjiu should recall 打了很久 in Top-3 instead of dal很久 spam: {:?}",
        dalhenjiu.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 5. 多音节黏连自造词（如 2 步 shezhi + ye -> "shezhi'ye" -> 设置页）应自动规范化并支持混拼 shezye 召回 Top-1
    {
        let steps = vec![
            tj_core::PathStep {
                start: 0,
                end: 6,
                pinyin: "shezhi".to_string(),
                word: "设置".to_string(),
                kind: tj_core::EdgeKind::Exact,
                freq: 50_000,
            },
            tj_core::PathStep {
                start: 6,
                end: 8,
                pinyin: "ye".to_string(),
                word: "页".to_string(),
                kind: tj_core::EdgeKind::Exact,
                freq: 20_000,
            },
        ];
        let mut udb = sess.userdb_mut();
        for _ in 0..4 {
            udb.observe_commit(None, "设置页", &steps);
        }
    }
    let shezye = sess.query_once("shezye", "");
    assert_eq!(
        shezye.first().map(|c| c.text.as_str()),
        Some("设置页"),
        "normalized user word with sticky segmented_pinyin should rank #1 for shezye: {:?}",
        shezye.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 6. 跨音节 1-Swap 换位、高频漏元音/翘舌缩略与防英文误抢回归
    for (py, ctx, expected) in [
        ("shojui", "", "手机"),
        ("meiguaxni", "", "没关系"),
        ("mingtianwanshg", "", "明天晚上"),
        ("womashgdao", "", "我马上到"),
        ("yohua", "", "优化"),
        ("woomen", "", "我们"),
        ("bun", "这候选栏打字的窗口，", "不能"),
        ("chic", "人记忆那里能不能统一", "尺寸"),
    ] {
        let cs = sess.query_once(py, ctx);
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(expected),
            "case py='{}' ctx='{}' expected '{}' at #1, got {:?}",
            py,
            ctx,
            expected,
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn test_m1_bugfixes_regression() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 邮箱数字域名不误选上屏：逐键输入 wotrix@163 应匹配 wotrix@163.com 而非敲 1 就选 wotrix@qq.com
    for ch in "wotrix@1".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert!(sess.is_composing());
    assert_eq!(
        sess.candidates().first().map(|c| c.text.as_str()),
        Some("wotrix@163.com")
    );
    sess.handle_escape();

    // 2. 组合态按 0 绝不穿透宿主编辑器
    assert_eq!(sess.handle_char('n', false), KeyOutcome::Consumed);
    assert_eq!(sess.handle_char('i', false), KeyOutcome::Consumed);
    assert_eq!(sess.handle_char('0', false), KeyOutcome::Consumed);
    assert!(sess.is_composing());
    sess.handle_escape();

    // 3. 标点顺手上屏必须触发 UserDb 学习与退格撤回闭环
    for ch in "nihao".chars() {
        sess.handle_char(ch, false);
    }
    let out = sess.handle_char(',', false);
    assert_eq!(out, KeyOutcome::Commit("你好，".to_string()));
    assert!(
        sess.userdb().unigram_boost("nihao", "你好") > 0.0,
        "punctuation commit should record word learning in UserDb"
    );
    assert_eq!(sess.revert_last_commit(), Some("你好".to_string()));

    // 4. 组合态按双引号跟随中文标点（弯引号/直角引号）
    sess.config.corner_quotes = true;
    for ch in "nihao".chars() {
        sess.handle_char(ch, false);
    }
    assert_eq!(sess.handle_char('"', true), KeyOutcome::Commit("你好「".to_string()));
    sess.config.corner_quotes = false;

    // 5. 以词定字对前缀词保留剩余未定稿拼音，不再丢弃后半句
    for ch in "zhongguorenmin".chars() {
        sess.handle_char(ch, false);
    }
    if let Some(prefix_idx) = sess
        .candidates()
        .iter()
        .position(|c| c.text == "中国" && (c.end as usize) < "zhongguorenmin".len())
    {
        sess.set_highlighted(prefix_idx);
        assert_eq!(sess.handle_char('[', false), KeyOutcome::Consumed);
        assert!(sess.is_composing());
        let snap = sess.snapshot();
        assert_eq!(snap.confirmed_prefix, "中");
        assert_eq!(snap.raw_active_input, "renmin");
    }
    sess.handle_escape();

    // 6. 微软双拼 `; -> ing` 与双拼零声母单键不空白
    sess.config.shuangpin = tj_core::ShuangpinScheme::Microsoft;
    for ch in "bzj;".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(
        sess.candidates().first().map(|c| c.text.as_str()),
        Some("北京")
    );
    sess.handle_escape();
    sess.config.shuangpin = tj_core::ShuangpinScheme::Xiaohe;
    assert_eq!(sess.handle_char('a', false), KeyOutcome::Consumed);
    assert!(!sess.candidates().is_empty(), "zero-initial single key must not be empty");
    sess.handle_escape();
    sess.config.shuangpin = tj_core::ShuangpinScheme::Full;

    // 7. 延迟转换不再把 `wo ai ni` 中的 `ai` 错保护为英文，且标点后吸收多余空格
    let r = sess.deferred_convert("wo ai ni").expect("wo ai ni should convert");
    assert_eq!(r.replacement, "我爱你");
    sess.clear_deferred();
    let r_punct = sess
        .deferred_convert("nihao, shijie")
        .expect("punct space absorb");
    assert!(
        !r_punct.replacement.contains("， "),
        "Chinese comma should absorb trailing ASCII space, got {}",
        r_punct.replacement
    );
    sess.clear_deferred();

    // 8. 含数字中英混输（如 gpt4zenmeyong）能解出中文后缀而不再死板原样输出
    let alnum = sess.query_once("gpt4zenmeyong", "");
    assert!(
        alnum.iter().any(|c| c.text.contains("怎么用") && c.text.to_ascii_lowercase().contains("gpt4")),
        "alnum mixed query gpt4zenmeyong should decode Chinese tail, got {:?}",
        alnum.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );
}

#[test]
fn test_m3_m4_m5_upgrades_regression() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. M5: 长句首屏保留前 2~3 字高频短前缀词，方便半途分段改选
    let long_cands = sess.query_once("jintiantianqizhenbucuo", "");
    assert_eq!(long_cands[0].text, "今天天气真不错");
    assert!(
        long_cands
            .iter()
            .take(5)
            .any(|c| c.start == 0 && (c.end as usize) < "jintiantianqizhenbucuo".len() && (2..=3).contains(&c.text.chars().count())),
        "long sentence first page should expose a 2-3 char prefix phrase, got {:?}",
        long_cands.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 2. M5: 纯合法拼音前缀（wang）下个人实体温和退让至 #4，不抢 #2 核心中文词
    sess.userdb_mut()
        .add_personal_entity(tj_userdb::PersonalEntityKind::Email, "wangming@tongjia.dev");
    let wang_cands = sess.query_once("wang", "");
    let email_pos = wang_cands
        .iter()
        .position(|c| c.text == "wangming@tongjia.dev")
        .expect("email entity should still be recalled for 'wang'");
    assert!(
        email_pos >= 3,
        "valid pinyin 'wang' should defer personal entity to slot >= #4, got #{} ({:?})",
        email_pos + 1,
        wang_cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 3. M5: 超长多步偶发句（>=9 字且 >=4 步）首次仅入观察池，第 2 次才晋升永久词库
    let long_steps = vec![
        tj_core::PathStep { start: 0, end: 6, pinyin: "jin'tian".into(), word: "今天".into(), kind: tj_core::EdgeKind::Exact, freq: 100 },
        tj_core::PathStep { start: 6, end: 11, pinyin: "xia'wu".into(), word: "下午".into(), kind: tj_core::EdgeKind::Exact, freq: 100 },
        tj_core::PathStep { start: 11, end: 18, pinyin: "san'dian".into(), word: "三点".into(), kind: tj_core::EdgeKind::Exact, freq: 100 },
        tj_core::PathStep { start: 18, end: 29, pinyin: "kai'hui'yi'ba".into(), word: "开会议吧".into(), kind: tj_core::EdgeKind::Exact, freq: 100 },
    ];
    let long_phrase = "今天下午三点开会议吧";
    let long_py = "jintianxiawusandiankaihuiyiba";
    sess.userdb_mut().observe_commit(None, long_phrase, &long_steps);
    assert!(
        sess.userdb().lookup_phrase(long_py).is_empty(),
        "first occurrence of >=9-char 4-step sentence should stay in staging buffer"
    );
    sess.userdb_mut().observe_commit(None, long_phrase, &long_steps);
    assert!(
        sess.userdb()
            .lookup_phrase(long_py)
            .iter()
            .any(|e| e.word == long_phrase),
        "second occurrence should promote to permanent userdb"
    );

    // 4. M5: 外部词库导入隔离在可卸载层，不污染个人自造词计数且支持一键卸载
    let tmp_dir = std::env::temp_dir().join("tj_e2e_m5_ext_isolation");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let ext_file = tmp_dir.join("ext.dict.yaml");
    std::fs::write(&ext_file, "---\nname: ext\n...\n赛博朋克风\tsai bo peng ke feng\t5000\n").unwrap();
    let user_cnt_before = sess.userdb().user_word_count();
    let imported = sess.userdb_mut().import_external_dict(&ext_file).unwrap();
    assert_eq!(imported, 1);
    assert_eq!(
        sess.userdb().user_word_count(),
        user_cnt_before,
        "external dict must not pollute personal user_word_count"
    );
    assert_eq!(sess.userdb().external_word_count(), 1);
    assert_eq!(sess.query_once("saibopengke", "").is_empty(), false);
    assert_eq!(sess.query_once("saibopengkefeng", "")[0].text, "赛博朋克风");
    assert_eq!(sess.userdb_mut().clear_external_dicts(), 1);
    assert_eq!(sess.userdb().external_word_count(), 0);
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 5. M5: 繁体模式下上文先做 t2s 归一化再查联想表（避免「開發」「謝謝」联想为空）
    sess.config.traditional_mode = true;
    let assoc_trad = sess.predict_next_words("謝謝", 6);
    assert!(
        !assoc_trad.is_empty(),
        "traditional mode assoc should normalize '謝謝' -> '谢谢' before lookup"
    );
    sess.config.traditional_mode = false;

    // 6. M3: 双拼模式支持深翻页（has_more_candidates / load_more_candidates）
    sess.config.shuangpin = tj_core::ShuangpinScheme::Xiaohe;
    for ch in "ui".chars() {
        sess.handle_char(ch, false);
    }
    let before_len = sess.candidates().len();
    if sess.has_more_candidates() {
        assert!(sess.load_more_candidates(12) > 0);
        assert!(sess.candidates().len() > before_len);
    }
    sess.handle_escape();
    sess.config.shuangpin = tj_core::ShuangpinScheme::Full;
}

#[test]
fn test_orphan_o_typo_dmx_cleanup_and_offline_auto_adapt() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 图 4 回归：nihaoxio 不应被孤立零声母 o 拼出的「你要洗哦/你好西哦」压过「你好笑」
    let nihaoxio = sess.query_once("nihaoxio", "");
    assert_eq!(
        nihaoxio.first().map(|c| c.text.as_str()),
        Some("你好笑"),
        "nihaoxio top-1 should be 你好笑, got {:?}",
        nihaoxio.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 2. 图 5 回归：dmx 3 字母简拼首屏清退低频生僻词（东门溪/东明相/地魔星/东门巷）
    let dmx = sess.query_once("dmx", "");
    let top8: Vec<&str> = dmx.iter().take(8).map(|c| c.text.as_str()).collect();
    for junk in ["东门溪", "东明相", "地魔星", "东门巷"] {
        assert!(
            !top8.contains(&junk),
            "obscure jianpin word '{junk}' should be pruned from dmx top-8: {top8:?}"
        );
    }
    assert!(
        top8.contains(&"大模型") && top8.contains(&"大明星") && top8.contains(&"大冒险"),
        "core dmx words should remain in top-8: {top8:?}"
    );

    // 3. 虚词残片（如「的模型」）不写入用户简拼索引，防止空前文 dmx 被「的模型」抢占
    let de_moxing_steps = vec![
        tj_core::PathStep { start: 0, end: 2, pinyin: "de".into(), word: "的".into(), kind: tj_core::EdgeKind::Exact, freq: 1000 },
        tj_core::PathStep { start: 2, end: 8, pinyin: "mo'xing".into(), word: "模型".into(), kind: tj_core::EdgeKind::Exact, freq: 1000 },
    ];
    sess.userdb_mut().observe_commit(None, "的模型", &de_moxing_steps);
    assert!(
        !sess
            .userdb()
            .lookup_jianpin("dmx")
            .iter()
            .any(|(w, _, _, _)| w == "的模型"),
        "particle-leading fragment '的模型' must not pollute jianpin bucket 'dmx'"
    );

    // 4. 离线个人自适应调节：用户敲 dmx 跳过 #1 选择「大模型」，自动沉淀负反馈 + OOV 补偿，下次稳居 #1，且支持退格回撤与一键重置
    for ch in "dmx".chars() {
        sess.handle_char(ch, false);
    }
    let dmx_idx = sess
        .candidates()
        .iter()
        .position(|c| c.text == "大模型")
        .expect("大模型 should be in dmx candidates");
    assert_eq!(
        sess.select_candidate(dmx_idx),
        KeyOutcome::Commit("大模型".to_string())
    );
    let (skips, fresh, _ema, commits) = sess.userdb().auto_adapt_summary();
    assert!(commits >= 1 && fresh >= 1, "auto adapt should record fresh vocab");
    if dmx_idx > 0 {
        assert!(skips >= 1, "skipping top-1 should record skip penalty");
    }
    let after_adapt = sess.query_once("dmx", "");
    assert_eq!(
        after_adapt.first().map(|c| c.text.as_str()),
        Some("大模型"),
        "after selecting 大模型 once, AutoAdapt + learning should put it at #1"
    );
    // 重置自适应调节后参数归零
    sess.userdb_mut().reset_auto_adapt();
    let (skips2, fresh2, ema2, commits2) = sess.userdb().auto_adapt_summary();
    assert_eq!((skips2, fresh2, commits2), (0, 0, 0));
    assert!((ema2 - 0.50).abs() < 1e-9);
}

#[test]
fn test_english_typing_period_stays_halfwidth_dot() {
    let Some(mut sess) = make_real_session() else {
        return;
    };

    // 1. 英文模式下即便 chinese_punctuation 为 true，按 `.` 仍直接透传半角句点
    sess.chinese_mode = false;
    sess.chinese_punctuation = true;
    for ch in "Hello world".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::PassThrough);
    }
    assert_eq!(sess.handle_char('.', false), KeyOutcome::PassThrough);

    // 2. 切回中文模式后，刚在英文模式或直通大写/表达式后按 `.` 仍出半角句点
    sess.chinese_mode = true;
    sess.set_context_before("foo()");
    assert_eq!(sess.handle_char('.', false), KeyOutcome::PassThrough);

    sess.set_context_before("Hello world ");
    assert_eq!(sess.handle_char('.', false), KeyOutcome::PassThrough);

    // 3. 中文模式下直通大写字母后按 `.` 自动半角
    assert_eq!(sess.handle_char('A', true), KeyOutcome::PassThrough);
    assert_eq!(sess.handle_char('.', false), KeyOutcome::PassThrough);

    // 4. 中文汉字（含尾随空格或中文括号）后按 `.` 依然输出中文句号 `。`
    sess.set_context_before("今天天气不错");
    assert_eq!(sess.handle_char('.', false), KeyOutcome::Commit("。".into()));

    sess.set_context_before("今天天气不错 ");
    assert_eq!(sess.handle_char('.', false), KeyOutcome::Commit("。".into()));
}

#[test]
fn upstream_source_prevents_garbage_generation() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    let neural_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if tj_lm::NeuralReranker::model_present(&neural_dir) {
        let rr = tj_lm::NeuralReranker::open_dir(&neural_dir, 2)
            .unwrap()
            .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
        sess.set_neural(Some(Arc::new(rr)));
    }

    // 1. 非拼音英文/变量标识符：源头杜绝异体生僻字拼凑、恶心中英混拼与多步乱凑中文
    let foo = sess.query_once("foobarbaz", "");
    assert_eq!(
        foo.first().map(|c| c.text.as_str()),
        Some("foobarbaz"),
        "foobarbaz got {:?}",
        foo.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(
        !foo.iter()
            .any(|c| c.text.contains('仏') || c.text.contains('仸') || c.text.contains('坲') || c.text.contains("爸爸")),
        "foobarbaz must not generate rare-char or forced garbage: {:?}",
        foo.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );

    let hw = sess.query_once("helloworld", "");
    assert!(
        hw.first().is_some_and(|c| c.text.eq_ignore_ascii_case("helloworld")),
        "helloworld expected ascii top1, got {:?}",
        hw.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(
        !hw.iter().any(|c| c.text.contains("喝了老") || c.text.contains("荷兰老") || c.text.contains("合理咯")),
        "helloworld must not generate mixed CN-EN garbage: {:?}",
        hw.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );

    let mv = sess.query_once("myvar", "");
    assert_eq!(
        mv.first().map(|c| c.text.as_str()),
        Some("myvar"),
        "myvar expected literal top1, got {:?}",
        mv.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
    );
    assert!(
        !mv.iter().any(|c| c.text.ends_with("var") && !c.text.is_ascii()),
        "myvar must not generate pure-jianpin + var garbage: {:?}",
        mv.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
    );

    for (raw, forbidden) in [
        ("asdfgh", "阿萨德"),
        ("abcdefg", "啊不错"),
    ] {
        let cs = sess.query_once(raw, "");
        assert_eq!(
            cs.first().map(|c| c.text.as_str()),
            Some(raw),
            "{raw} expected literal top1, got {:?}",
            cs.iter().take(6).map(|c| &c.text).collect::<Vec<_>>()
        );
        assert!(
            !cs.iter().any(|c| c.text.contains(forbidden)),
            "{raw} must not generate multi-step jianpin garbage: {:?}",
            cs.iter().take(8).map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    // 2. 高置信简拼整词下，多步低频鬼词在 Beam 源头即被阻断
    let zgsrf = sess.query_once("zgsrf", "");
    assert!(
        !zgsrf.iter().take(9).any(|c| {
            c.text == "中国水溶肥" || c.text == "子公司日方" || c.text == "这个杀人犯"
        }),
        "zgsrf first page must stay clean: {:?}",
        zgsrf.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
    );
    let mtzs = sess.query_once("mtzs", "");
    assert!(
        !mtzs.iter().take(9).any(|c| c.text.starts_with("茅台镇")),
        "mtzs first page must not contain 茅台镇* garbage: {:?}",
        mtzs.iter().take(9).map(|c| &c.text).collect::<Vec<_>>()
    );

    // 3. 精确全拼不被普通平翘舌错拼「设施」反杀（社死稳居前三）；同时合法中英混输零误伤
    if tj_lm::NeuralReranker::model_present(&neural_dir) {
        let shesi = sess.query_once("shesi", "");
        assert_eq!(
            shesi.first().map(|c| c.evidence.edits.total_typos()),
            Some(0),
            "shesi top1 must be exact full-pinyin without typo hijack, got {:?}",
            shesi.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
        assert_ne!(
            shesi.first().map(|c| c.text.as_str()),
            Some("设施"),
            "shesi must not let typo 设施 hijack #1"
        );
        assert!(
            shesi.iter().take(3).any(|c| c.text == "社死"),
            "shesi expected 社死 in top-3, got {:?}",
            shesi.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
    for (mixed_in, expected_sub) in [
        ("dakaipdf", "PDF"),
        ("lianjiewifi", "WiFi"),
        ("gitcommit", "Gitcommit"),
    ] {
        let cs = sess.query_once(mixed_in, "");
        assert!(
            cs.first().is_some_and(|c| c.text.contains(expected_sub)),
            "valid mixed '{mixed_in}' should stay intact, got {:?}",
            cs.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn sequential_single_hit_phrase_ranks_first_across_full_jianpin_and_mixed() {
    let Some(mut sess) = make_real_session() else { return; };
    // 真实按键流：逐词选「小米」+「手机」，一次即合成并在全拼/简拼/混拼排第一
    for ch in "xiaomi".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let snap = sess.snapshot();
    let idx_xm = snap.candidates.iter().position(|c| c.text == "小米").expect("小米 candidate");
    assert_eq!(sess.select_candidate(idx_xm), KeyOutcome::Commit("小米".into()));
    for ch in "shouji".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let snap2 = sess.snapshot();
    let idx_sj = snap2.candidates.iter().position(|c| c.text == "手机").expect("手机 candidate");
    assert_eq!(sess.select_candidate(idx_sj), KeyOutcome::Commit("手机".into()));
    {
        let udb = sess.userdb();
        assert!(udb.has_user_word("小米手机"));
    }
    for q in ["xiaomishouji", "xmsj", "xiaomisj"] {
        let cands = sess.query_once(q, "");
        assert_eq!(
            cands.first().map(|c| c.text.as_str()),
            Some("小米手机"),
            "{q} top1 should be synthesized 小米手机, got {:?}",
            cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

#[test]
fn manual_deep_pick_promotes_across_jianpin_full_and_mixed() {
    let Some(mut sess) = make_real_session() else { return; };
    let before = sess.query_once("mxt", "");
    let (idx, txt, steps) = before
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, c)| {
            c.steps.len() == 1
                && c.steps[0].word.chars().count() >= 2
                && c.steps[0].pinyin.split('\'').filter(|s| !s.is_empty()).count() >= 2
        })
        .map(|(i, c)| (i, c.text.clone(), c.steps.clone()))
        .expect("mxt should have a non-top multi-syllable candidate");
    sess.userdb_mut().observe_commit_with_rank(None, &txt, &steps, idx);
    let full: String = steps
        .iter()
        .flat_map(|s| s.pinyin.bytes())
        .filter(|b| b.is_ascii_lowercase())
        .map(|b| b as char)
        .collect();
    let syl: Vec<&str> = steps[0].pinyin.split('\'').filter(|s| !s.is_empty()).collect();
    let mixed = format!(
        "{}{}",
        syl[0],
        syl[1..].iter().filter_map(|s| s.chars().next()).collect::<String>()
    );
    for q in ["mxt", full.as_str(), mixed.as_str()] {
        let after = sess.query_once(q, "");
        assert_eq!(
            after.first().map(|c| c.text.as_str()),
            Some(txt.as_str()),
            "deep-picked '{txt}' (idx={idx}) should rank #1 for '{q}', got {:?}",
            after.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
    }
}

fn type_and_commit_choice(sess: &mut InputSession, py: &str, word: &str) -> usize {
    for ch in py.chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let idx = sess.candidates().iter().position(|c| c.text == word)
        .unwrap_or_else(|| panic!("{py}: missing {word}"));
    assert_eq!(sess.select_candidate(idx), KeyOutcome::Commit(word.into()));
    idx
}

#[test]
fn learning_v2_never_pairs_different_input_sessions() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    if !dir.join("tongjia.tjdict").exists() { return; }
    let dict = Arc::new(TjDict::open(&dir.join("tongjia.tjdict"), false).unwrap());
    let lm = Arc::new(GramLm::open(&dir.join("wanxiang-lts-zh-hans.gram")).unwrap());
    let db = Arc::new(std::sync::RwLock::new(UserDb::in_memory()));
    let make = || InputSession::new_shared(
        dict.clone(), lm.clone(), db.clone(), EngineConfig::default(),
    );
    let (mut a, mut b) = (make(), make());
    type_and_commit_choice(&mut a, "xiaomi", "小米");
    // 即使另一窗口的上文恰好相同，也不能接续未完成的词。
    b.set_context_before("小米");
    type_and_commit_choice(&mut b, "shouji", "手机");
    assert!(!a.userdb().has_user_word("小米手机"));
    type_and_commit_choice(&mut b, "xiaomi", "小米");
    type_and_commit_choice(&mut b, "shouji", "手机");
    assert!(a.userdb().has_user_word("小米手机"));
    assert_eq!(b.revert_last_commit().as_deref(), Some("手机"));
    assert!(!a.userdb().has_user_word("小米手机"));
}

#[test]
fn learning_v2_focus_and_punctuation_end_pairing() {
    for boundary in 0..7 {
        let Some(mut sess) = make_real_session() else { return };
        type_and_commit_choice(&mut sess, "xiaomi", "小米");
        match boundary {
            0 => { sess.handle_char(',', false); }
            1 => { sess.set_context_before(""); sess.set_context_before("小米"); }
            2 => { sess.handle_enter(); }
            3 => { sess.handle_char(' ', false); }
            4 => { sess.handle_left(); }
            5 => { sess.set_app_domain(tj_core::AppDomain::Chat); }
            _ => { sess.set_context_before("无关上文"); }
        }
        type_and_commit_choice(&mut sess, "shouji", "手机");
        assert!(!sess.userdb().has_user_word("小米手机"), "boundary {boundary}");
    }
}

#[test]
fn learning_v2_crowded_deep_pick_respects_pins_and_undo() {
    use tj_core::{EdgeKind, PathStep};
    for neural in [false, true] {
        let Some(mut sess) = make_real_session() else { return };
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
        if neural {
            if !tj_lm::NeuralReranker::model_present(&dir) { continue; }
            sess.set_neural(Some(Arc::new(tj_lm::NeuralReranker::open_dir(&dir, 2).unwrap())));
        }
        for (py, word) in [
            ("mu'xiao'tang", "沐晓棠"), ("mao'xian'tuan", "冒险团"),
            ("ming'xing'tuan", "明星团"), ("mo'xing'tu", "模型图"),
            ("mei'xiao'ti", "每小题"), ("mai'xiang'tang", "麦香糖"),
            ("mei'xi'tou", "没洗头"), ("mei'xiang'tong", "没想通"),
            ("mao'xi'tong", "毛细铜"), ("ming'xin'tang", "明心堂"),
            ("mei'xi'tang", "梅溪堂"),
        ] {
            for _ in 0..2 {
                sess.userdb_mut().observe_commit(None, word, &[PathStep {
                    start: 0, end: (py.len() - 2) as u16, word: word.into(),
                    pinyin: py.into(), kind: EdgeKind::Exact, freq: 5000,
                }]);
            }
        }
        assert!(type_and_commit_choice(&mut sess, "mxt", "马戏团") >= 9);
        for q in ["mxt", "maxituan", "maxt"] {
            let cs = sess.query_once(q, "");
            assert_eq!(cs[0].text, "马戏团", "{q}, neural={neural}");
        }
        assert_eq!(sess.revert_last_commit().as_deref(), Some("马戏团"));
        assert_ne!(sess.query_once("mxt", "")[0].text, "马戏团");
        type_and_commit_choice(&mut sess, "mxt", "马戏团");
        sess.userdb_mut().pin_word("mxt", "沐晓棠", 0);
        assert_eq!(sess.query_once("mxt", "")[0].text, "沐晓棠");
        sess.userdb_mut().block_word("mxt", "马戏团");
        assert!(sess.query_once("mxt", "").iter().all(|c| c.text != "马戏团"));
    }
}

#[test]
fn learning_v2_host_context_allows_more_history_and_rejects_fragments() {
    let Some(mut sess) = make_real_session() else { return };
    type_and_commit_choice(&mut sess, "xiaomi", "小米");
    sess.set_context_before("这是从编辑器读回的更长的一段上文小米");
    type_and_commit_choice(&mut sess, "shouji", "手机");
    assert!(sess.userdb().has_user_word("小米手机"));
    for (first, left, second, right) in [
        ("jintian", "今天", "kaihui", "开会"),
        ("keyi", "可以", "tuikuan", "退款"),
        ("mingtian", "明天", "chumen", "出门"),
    ] {
        let Some(mut sess) = make_real_session() else { return };
        type_and_commit_choice(&mut sess, first, left);
        type_and_commit_choice(&mut sess, second, right);
        assert!(!sess.userdb().has_user_word(&format!("{left}{right}")));
    }
}

#[test]
fn test_short_code_skip_feedback_uses_typed_key_not_full_pinyin() {
    let Some(mut sess) = make_real_session() else { return };
    let baseline = sess.query_once("shib", "");
    let base_pen = baseline
        .iter()
        .find(|c| c.text == "是不")
        .expect("是不 should be a candidate of shib")
        .evidence
        .personal_delta;
    assert!(base_pen.abs() < 1e-9, "empty userdb should not alter 是不: {base_pen}");

    // 用户敲短码 shib 时跳过前排「是不」改选「识别」→ 负反馈记在键入码 shib 名下。
    sess.userdb_mut().observe_selection_feedback(
        "shib",
        "识别",
        false,
        &[("是不", false)],
        false,
    );
    let after = sess.query_once("shib", "");
    let after_pen = after
        .iter()
        .find(|c| c.text == "是不")
        .expect("是不 should still be a candidate of shib")
        .evidence
        .personal_delta;
    assert!(
        after_pen < base_pen - 0.2,
        "short-code skip penalty must hit 是不 on typed key shib: before={base_pen} after={after_pen}"
    );

    // 完整全拼 shibu 的「是不」不应被 shib 的跳过记录误伤。
    let full = sess.query_once("shibu", "");
    let full_pen = full
        .iter()
        .find(|c| c.text == "是不")
        .expect("是不 should be a candidate of shibu")
        .evidence
        .personal_delta;
    assert!(
        full_pen.abs() < 1e-9,
        "typed key shib must not penalize full-pinyin shibu: {full_pen}"
    );
}

#[test]
fn test_short_code_single_pick_sticks() {
    for (py, want) in [("yuy", "语音"), ("beij", "背景")] {
        let Some(mut sess) = make_real_session() else { return };
        let before = sess.query_once(py, "");
        let before_top = before.first().map(|c| c.text.as_str()).unwrap_or_default();
        assert_ne!(before_top, want, "cold-start {py} top1 should not already be {want}");

        for ch in py.chars() {
            assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
        }
        let snap = sess.snapshot();
        let idx = snap
            .candidates
            .iter()
            .position(|c| c.text == want)
            .unwrap_or_else(|| panic!("{want} missing from cold-start {py} candidates"));
        assert_eq!(
            sess.select_candidate(idx),
            KeyOutcome::Commit(want.to_string()),
            "selecting {want} for {py} should commit"
        );

        let after = sess.query_once(py, "");
        let after_top = after.first().map(|c| c.text.as_str()).unwrap_or_default();
        assert_eq!(
            after_top, want,
            "after one selection, short code {py} should rank {want} first (got {after_top})"
        );
        assert!(
            after.first().is_some_and(|c| c.evidence.personal_delta > 0.0),
            "the learned pick must carry a personal boost immediately"
        );
    }
}

#[test]
fn short_repeated_word_is_not_lost_to_an_incomplete_split() {
    let Some(session) = make_real_session() else { return };
    for (py, expected) in [("yibanb", "一般般"), ("yibanban", "一般般"), ("yibanbu", "一般不")] {
        let items = session.query_once(py, "");
        assert_eq!(items[0].text, expected, "{py}");
    }
}

#[test]
fn mixed_initials_keep_lexical_terms_and_a_selectable_prefix() {
    let Some(mut session) = make_real_session() else { return };
    for (raw, term, prefix) in [
        ("doubaosrf", "豆包输入法", "豆包"),
        ("dou'bao's'r'f", "豆包输入法", "豆包"),
        ("doubaoshurf", "豆包输入法", "豆包"),
        ("weixinsrf", "微信输入法", "微信"),
        ("weixinpyq", "微信朋友圈", "微信"),
        ("zhinengsrf", "智能输入法", "智能"),
        ("tongjiasrf", "桐家输入法", "桐家"),
        ("baidusrf", "百度输入法", "百度"),
    ] {
        let n = raw.bytes().filter(|&b| b != b'\'').count();
        for list in [session.query_once(raw, ""), session.query_once_cached(raw, "")] {
            let head: Vec<_> = list.iter().take(8).map(|c| c.text.as_str()).collect();
            assert_eq!(head[0], term, "{raw}: {head:?}");
            assert_eq!(head[1], prefix, "{raw}: {head:?}");
            assert!(!list.iter().skip(1).any(|c| c.is_full_coverage(n)
                && c.source == tj_core::CandidateSource::Sentence && c.steps.len() >= 2),
                "{raw}: {head:?}");
        }
    }
    for ch in "doubaosrf".chars() {
        assert_eq!(session.handle_char(ch, false), KeyOutcome::Consumed);
    }
    assert_eq!(session.snapshot().candidates[1].text, "豆包");
    assert_eq!(session.select_candidate(1), KeyOutcome::Consumed);
    let snap = session.snapshot();
    assert_eq!(snap.confirmed_prefix, "豆包");
    assert_eq!(snap.raw_active_input, "srf");
    assert_eq!(snap.candidates[0].text, "输入法");
    assert_eq!(session.handle_char(' ', false), KeyOutcome::Commit("豆包输入法".into()));
}

#[test]
fn mixed_initials_respect_explicit_choices_and_pure_initials() {
    let Some(mut session) = make_real_session() else { return };
    // 两个声母存在多种解，不强制只有一种完整读法。
    let voice = session.query_once("yuyinsr", "");
    assert_eq!(voice[0].text, "语音输入");
    assert!(voice.iter().take(3).any(|c| c.text == "语音"));
    assert!(!voice.iter().any(|c| c.text == "语音虽然"));
    session.userdb_mut().block_word("weixin", "微信");
    let blocked = session.query_once("weixinsrf", "");
    assert!(!blocked.iter().any(|c| c.text == "微信"));
    session.userdb_mut().pin_word("weixinsrf", "微信虽然发", 1);
    let list = session.query_once("weixinsrf", "");
    assert_eq!(list[1].text, "微信虽然发");
    let initials = session.query_once("srf", "");
    for word in ["输入法", "杀人犯", "双人房"] {
        assert!(initials.iter().any(|c| c.text == word));
    }
    assert_eq!(session.query_once("doubaoshurufa", "")[0].text, "豆包输入法");
    assert_eq!(session.query_once("codeup", "")[0].text.to_lowercase(), "codeup");
}

#[test]
fn mixed_initials_recover_compounds_and_respect_boundaries() {
    let Some(mut session) = make_real_session() else { return };
    for (raw, word, prefix) in [
        ("beijingtq", "北京天气", "北京"),
        ("bei'jing't'q", "北京天气", "北京"),
        ("shurufahxc", "输入法候选词", "输入法"),
        ("shu'ru'fa'h'x'c", "输入法候选词", "输入法"),
        ("pinyinhxc", "拼音候选词", "拼音"),
        ("ruanjiangx", "软件更新", "软件"),
        ("beijingtqyb", "北京天气预报", "北京"),
    ] {
        for list in [session.query_once(raw, ""), session.query_once_cached(raw, "")] {
            let head: Vec<_> = list.iter().take(8).map(|c| c.text.as_str()).collect();
            assert_eq!(head[0], word, "{raw}: {head:?}");
            assert!(head.contains(&prefix), "{raw}: {head:?}");
            assert_eq!(list.iter().filter(|c| c.text == word).count(), 1);
            assert!(!head.iter().any(|w| matches!(*w, "输入法和现场" | "输入法会形成"
                | "输入法和行程" | "输入法和宣传" | "北京提前" | "背景提前")), "{head:?}");
        }
    }
    assert!(session.query_once("beijingtq", "").iter().take(5).any(|c| c.text == "北京天桥"));
    for (key, other) in [("shanghaidt", "上海滩"), ("mingtiantq", "明天踢球"), ("bushihn", "不是很")] {
        assert!(session.query_once(key, "").iter().take(5).any(|c| c.text == other), "{key}");
    }
    assert_eq!(session.query_once("beijingqiang", "")[0].text, "背景墙");
    assert_eq!(session.query_once("beijingtianqiao", "")[0].text, "北京天桥");
    assert!(!session.query_once("b'eijingtq", "").iter().any(|c| c.text == "北京天气"));
}

#[test]
fn mixed_initials_confirm_prefix_then_commit_tail() {
    for (raw, prefix, rest, tail) in [
        ("shurufahxc", "输入法", "hxc", "候选词"),
        ("shu'ru'fa'h'x'c", "输入法", "h'x'c", "候选词"),
        ("beijingtq", "北京", "tq", "天气"),
        ("pinyinhxc", "拼音", "hxc", "候选词"),
    ] {
        let Some(mut session) = make_real_session() else { return };
        for ch in raw.chars() {
            assert_eq!(session.handle_char(ch, false), KeyOutcome::Consumed);
        }
        let snap = session.snapshot();
        let i = snap.candidates.iter().position(|c| c.text == prefix).unwrap();
        assert_eq!(session.select_candidate(i), KeyOutcome::Consumed, "{raw}");
        let snap = session.snapshot();
        assert_eq!(snap.confirmed_prefix, prefix);
        assert_eq!(snap.raw_active_input, rest);
        assert_eq!(snap.candidates[0].text, tail, "{raw}");
        assert_eq!(session.handle_char(' ', false), KeyOutcome::Commit(format!("{prefix}{tail}")));
    }
}

#[test]
fn mixed_initials_domain_context_pins_and_blocks() {
    let Some(mut session) = make_real_session() else { return };
    assert_eq!(session.query_once("hxc", "输入法")[0].text, "候选词");
    assert_eq!(session.query_once("zhinengjc", "输入法")[0].text, "智能纠错");
    assert_eq!(session.query_once("gexinghuacp", "候选词的")[0].text, "个性化重排");
    session.userdb_mut().pin_word("beijingtq", "北京天桥", 0);
    assert_eq!(session.query_once("beijingtq", "")[0].text, "北京天桥");
    session.userdb_mut().block_word("houxuanci", "候选词");
    assert!(!session.query_once("shurufahxc", "").iter().any(|c| c.text == "输入法候选词"));
    assert!(!session.query_once("hxc", "输入法").iter().any(|c| c.text == "候选词"));
    session.userdb_mut().block_word("shurufalianxiangci", "输入法联想词");
    assert!(!session.query_once("shurufalxc", "").iter().any(|c| c.text == "输入法联想词"));
}

#[test]
fn mixed_initials_chat_and_technical_terms() {
    let Some(mut session) = make_real_session() else {
        return;
    };
    for (key, expected) in [
        ("wdyx", "我等一下"),
        ("wxyx", "我想一下"),
        ("w'd'y'x", "我等一下"),
        ("mtwmj", "明天我们见"),
        ("jtdkh", "今天得开会"),
        ("msd", "马上到"),
        ("ruanjianazb", "软件安装包"),
        ("zhuomiankjj", "桌面快捷键"),
        ("shurufs", "输入方式"),
        ("chuangkoudh", "窗口动画"),
        ("houxuancpx", "候选词排序"),
        ("sougoupysrf", "搜狗拼音输入法"),
    ] {
        let direct = session.query_once(key, "");
        let cached = session.query_once_cached(key, "");
        for words in [direct, cached] {
            assert!(
                words.iter().take(2).any(|c| c.text == expected),
                "{key} {:?}",
                words.iter().take(3).map(|c| &c.text).collect::<Vec<_>>()
            );
            assert_eq!(words.iter().filter(|c| c.text == expected).count(), 1);
        }
    }
    session.userdb_mut().block_word("wodengyixia", "我等一下");
    assert!(!session
        .query_once("wdyx", "")
        .iter()
        .any(|c| c.text == "我等一下"));
    session.userdb_mut().pin_word("wxyx", "微信营销", 0);
    assert_eq!(session.query_once("wxyx", "")[0].text, "微信营销");
    session
        .userdb_mut()
        .block_word("mingtianwomenjian", "明天我们见");
    assert!(!session
        .query_once("mtwmj", "")
        .iter()
        .any(|c| c.text == "明天我们见"));
}

#[test]
fn compact_does_not_drop_selectable_candidates() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    for ch in "doubaosrf".chars() {
        assert_eq!(sess.handle_char(ch, false), KeyOutcome::Consumed);
    }
    let snap = sess.snapshot();
    let visible = sess.compact_page_size(7);
    assert_eq!(snap.candidates[0].text, "豆包输入法");
    assert!(
        visible <= 3 && visible < snap.candidates.len(),
        "{visible} / {:?}",
        snap.candidates
    );
    // Tab 展开和翻页仍可按原始下标选择紧凑窗外的单字。
    let hidden = snap.candidates[visible].text.clone();
    assert_eq!(sess.select_candidate(visible), KeyOutcome::Consumed);
    assert_eq!(sess.snapshot().confirmed_prefix, hidden);
}

#[test]
fn mixed_terms_need_evidence_and_respect_the_switch() {
    let Some(mut sess) = make_real_session() else {
        return;
    };
    assert!(sess.config.enable_mixed_english);
    for (raw, expected) in [
        ("tazuijinzhuangta", "他最近状态"),
        ("wobuxiaoxinno", "我不小心弄"),
        ("ai", "爱"),
        ("aini", "爱你"),
        ("aishurufa", "AI输入法"),
        ("aiyuyinsrf", "AI语音输入法"),
        ("fagezipgeiwo", "发个zip给我"),
        ("zhegeprxuyaoxiugai", "这个PR需要修改"),
    ] {
        let candidates = sess.query_once(raw, "");
        assert_eq!(candidates[0].text, expected, "{raw}");
    }
    sess.config.enable_mixed_english = false;
    for raw in [
        "aishurufa",
        "aiyuyinsrf",
        "fagezipgeiwo",
        "zhegeprxuyaoxiugai",
    ] {
        let candidates = sess.query_once(raw, "");
        assert!(
            !candidates
                .iter()
                .take(5)
                .any(|c| c.text.bytes().any(|b| b.is_ascii_alphabetic())),
            "{raw}"
        );
    }
}

#[test]
fn speculative_tails_stay_off_the_page_even_without_fast_scores() {
    let Some(mut session) = make_real_session() else {
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    for fast in [false, true] {
        if fast {
            if !tj_lm::NeuralReranker::model_present(&dir) {
                continue;
            }
            let model = tj_lm::NeuralReranker::open_dir(&dir, 2)
                .unwrap()
                .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
            session.set_neural(Some(Arc::new(model)));
        }
        for (raw, good, bad) in [
            ("jinwanc", "今晚吃", "进晚餐"),
            ("yiqiquc", "一起去吃", "一起去次"),
            ("suoyous", "所有", "所有所"),
            ("renwul", "任务栏", "人无论"),
        ] {
            let list = session.query_once_cached(raw, "");
            for limit in [5, 7, 9] {
                let size = tj_filter::compact_page_size(&list, raw, &session.config, limit);
                let page: Vec<_> = list.iter().take(size).map(|c| c.text.as_str()).collect();
                assert!(page.contains(&good), "{raw}, fast={fast}: {page:?}");
                assert!(!page.contains(&bad), "{raw}, fast={fast}: {page:?}");
            }
        }
    }
}

#[test]
fn short_guesses_respect_selection_and_do_not_refill_on_expansion() {
    let Some(mut session) = make_real_session() else {
        return;
    };
    for (raw, good, bad) in [
        ("shoujisr", "手机输入", "手机虽然"),
        ("zhongwensr", "中文输入", "中文虽然"),
        ("yonghufk", "用户反馈", "用户疯狂"),
        ("pingmujt", "屏幕截图", "屏幕今天"),
        ("gongsidz", "公司地址", "公司的在"),
    ] {
        for ch in raw.chars() {
            session.handle_char(ch, false);
        }
        assert_eq!(session.candidates()[0].text, good, "{raw}");
        session.load_more_candidates(60);
        assert!(!session.candidates().iter().any(|c| c.text == bad), "{raw}");
        session.handle_escape();
    }
    for (raw, expected) in [("jingdongwl", "京东物流"), ("moxingxl", "模型训练")] {
        assert_eq!(session.query_once(raw, "")[0].text, expected);
    }
    session.userdb_mut().pin_word("zhongwensr", "中文虽然", 0);
    assert_eq!(session.query_once("zhongwensr", "")[0].text, "中文虽然");
    session.userdb_mut().block_word("gongsidz", "公司地址");
    assert!(!session
        .query_once("gongsidz", "")
        .iter()
        .any(|c| c.text == "公司地址"));
}

#[test]
fn context_cannot_justify_only_the_first_word_of_a_guess() {
    let Some(mut session) = make_real_session() else {
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if !tj_lm::NeuralReranker::model_present(&dir) {
        return;
    }
    let model = tj_lm::NeuralReranker::open_dir(&dir, 2)
        .unwrap()
        .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
    session.set_neural(Some(Arc::new(model)));
    for (ctx, raw, expected) in [
        ("今天", "qunliaos", "群聊时"),
        ("刚才说的", "tianqiyn", "天气呢"),
        ("我想", "wenbenk", "文本框"),
        ("今天", "moxingxl", "模型训练"),
        ("。", "ruanjiangx", "软件更新"),
    ] {
        let list = session.query_once(raw, ctx);
        assert_eq!(list[0].text, expected, "{ctx} + {raw}");
    }
    session.userdb_mut().pin_word("qunliaos", "群聊啥", 0);
    assert_eq!(session.query_once("qunliaos", "今天")[0].text, "群聊啥");
}

#[test]
fn learned_words_keep_compact_and_quality_filtering_active() {
    let Some(mut session) = make_real_session() else {
        return;
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/neural");
    if !tj_lm::NeuralReranker::model_present(&dir) {
        return;
    }
    let model = tj_lm::NeuralReranker::open_dir(&dir, 2)
        .unwrap()
        .with_budget_policy(tj_lm::NeuralBudgetPolicy::unbounded());
    session.set_neural(Some(Arc::new(model)));

    // 模拟真实用户长期日常打字后的个人词库：多次上屏过常用词与“设置 -> 页”搭配
    let step = |py: &str, word: &str| tj_core::PathStep {
        start: 0,
        end: py.len() as u16,
        pinyin: py.to_string(),
        word: word.to_string(),
        kind: tj_core::EdgeKind::Exact,
        freq: 10_000,
    };
    let s_hyg = [step("hai'ying'gai", "还应该")];
    let s_yg = [step("ying'gai", "应该")];
    let s_sz = [step("she'zhi", "设置")];
    let s_ye = [step("ye", "页")];
    let s_szy = [step("she'zhi'ye", "设置页")];
    for _ in 0..5 {
        session.userdb_mut().observe_commit(None, "还应该", &s_hyg);
        session.userdb_mut().observe_commit(None, "应该", &s_yg);
        session.userdb_mut().observe_commit(None, "设置", &s_sz);
        session.userdb_mut().observe_commit(Some("设置"), "页", &s_ye);
        session.userdb_mut().observe_commit(None, "设置页", &s_szy);
    }

    let hyg = session.query_once("haiyingg", "");
    let hyg_vis = tj_filter::compact_page_size(&hyg, "haiyingg", &session.config, 9);
    let hyg_page: Vec<_> = hyg.iter().take(hyg_vis).map(|c| c.text.as_str()).collect();
    eprintln!("haiyingg learned page (vis={hyg_vis}): {hyg_page:?}");
    assert_eq!(hyg_page.first().copied(), Some("还应该"), "haiyingg={hyg_page:?}");
    assert!(hyg_page.contains(&"还应"), "haiyingg={hyg_page:?}");
    for bad in ["还挺", "海应该", "孩应该", "还挺高"] {
        assert!(!hyg_page.contains(&bad), "haiyingg leaked {bad}: {hyg_page:?}");
    }

    let szy = session.query_once("shezye", "");
    let szy_vis = tj_filter::compact_page_size(&szy, "shezye", &session.config, 9);
    let szy_page: Vec<_> = szy.iter().take(szy_vis).map(|c| c.text.as_str()).collect();
    eprintln!("shezye learned page (vis={szy_vis}): {szy_page:?}");
    assert!(szy_page.contains(&"设置页") || szy_page.contains(&"设置也"), "shezye={szy_page:?}");
    for bad in ["设置爷", "这也", "设专业", "射专业", "射主页"] {
        assert!(!szy_page.contains(&bad), "shezye leaked {bad}: {szy_page:?}");
    }
}
