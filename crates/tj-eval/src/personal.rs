//! 同一全拼在不同前文之间切换时，个人词频不能让所有语境都只剩同一个首选。
use anyhow::{ensure, Result};
use tj_session::InputSession;

// 每组双向评测，每个方向使用新的内存词库，避免历史学习串到下一项。
const PAIRS: &[(&str, &str, &str, &str, &str)] = &[
    ("gongshi", "数学", "公式", "发起", "攻势"),
    ("jiaoshi", "走进", "教室", "人民", "教师"),
    ("shijian", "北京", "时间", "突发", "事件"),
    ("chengdu", "四川", "成都", "严重", "程度"),
    ("jiekou", "程序", "接口", "找个", "借口"),
    ("dizhi", "家庭", "地址", "坚决", "抵制"),
    ("zhuyi", "引起", "注意", "社会", "主义"),
    ("shuxue", "高等", "数学", "静脉", "输血"),
    ("sushi", "诗人", "苏轼", "吃", "素食"),
    ("libai", "诗人", "李白", "下个", "礼拜"),
    ("jishi", "维修", "技师", "倒", "计时"),
    ("gushi", "讲", "故事", "中国", "股市"),
    ("yuyan", "编程", "语言", "大胆", "预言"),
    ("yizhi", "保持", "一致", "免疫", "抑制"),
    ("xingshi", "当前", "形势", "表现", "形式"),
    ("youjian", "电子", "邮件", "鼠标", "右键"),
    ("guoqi", "红色", "国旗", "已经", "过期"),
    ("xianjin", "技术", "先进", "支付", "现金"),
    ("jizai", "历史", "记载", "飞机", "机载"),
    ("gongyi", "传统", "工艺", "社会", "公益"),
    ("qian", "之", "前", "花", "钱"),
    ("xian", "首", "先", "电", "线"),
    ("yuan", "住", "院", "公", "园"),
    ("jian", "再", "见", "电源", "键"),
    ("li", "这", "里", "动", "力"),
    ("lei", "很", "累", "眼", "泪"),
    ("wen", "作", "文", "请", "问"),
    ("ji", "飞", "机", "日", "记"),
    ("wan", "夜", "晚", "好", "玩"),
    ("yin", "原", "因", "声", "音"),
];

pub fn gate(new_session: impl Fn() -> InputSession) -> Result<()> {
    let mut failures = 0;
    let mut checks = 0;
    for &(py, left, first, right, second) in PAIRS {
        for (ctx, choice, other, expected) in
            [(left, first, right, second), (right, second, left, first)]
        {
            let mut session = new_session();
            let mut verify = |session: &mut InputSession, stage, context: &str, want: &str| {
                let list = session.query_once_cached(py, context);
                let got = list.first().map_or("", |c| c.text.as_str());
                checks += 1;
                if got != want {
                    failures += 1;
                    println!("[gate-personal] {stage} {py} learned={choice} ctx={context} expected={want} got={got}");
                }
            };
            verify(&mut session, "before", other, expected);
            for round in 1..=3 {
                commit(&mut session, py, ctx, choice)?;
                if round != 2 {
                    verify(&mut session, "same", ctx, choice);
                    let stage = if round == 1 { "switch-1" } else { "switch-3" };
                    verify(&mut session, stage, other, expected);
                }
            }
            commit(&mut session, py, other, expected)?;
            verify(&mut session, "both-first", ctx, choice);
            verify(&mut session, "both-second", other, expected);
        }
    }
    // 补充门禁 A：误选后立即退格回撤降权（revert_last_commit 必须清空刚写入的学习记录）
    {
        let mut session = new_session();
        commit(&mut session, "jiekou", "", "借口")?;
        let reverted = session.userdb_mut().revert_last_commit();
        checks += 1;
        if reverted.as_deref() != Some("借口")
            || session.userdb().unigram_boost("jiekou", "借口") > 0.0
        {
            failures += 1;
            println!(
                "[gate-personal] revert_last_commit failed: reverted={reverted:?} boost={}",
                session.userdb().unigram_boost("jiekou", "借口")
            );
        }
    }
    // 补充门禁 B：AppDomain 分场景隔离（Code 偏「接口」、Chat 偏「借口」）
    {
        let mut session = new_session();
        session.userdb_mut().set_active_domain(tj_core::AppDomain::Code);
        for _ in 0..3 {
            commit(&mut session, "jiekou", "", "接口")?;
        }
        session.userdb_mut().set_active_domain(tj_core::AppDomain::Chat);
        for _ in 0..3 {
            commit(&mut session, "jiekou", "", "借口")?;
        }
        session.userdb_mut().set_active_domain(tj_core::AppDomain::Code);
        let code_top = session
            .query_once("jiekou", "")
            .first()
            .map(|c| c.text.clone())
            .unwrap_or_default();
        checks += 1;
        if code_top != "接口" {
            failures += 1;
            println!("[gate-personal] domain Code expected=接口 got={code_top}");
        }
        session.userdb_mut().set_active_domain(tj_core::AppDomain::Chat);
        let chat_top = session
            .query_once("jiekou", "")
            .first()
            .map(|c| c.text.clone())
            .unwrap_or_default();
        checks += 1;
        if chat_top != "借口" {
            failures += 1;
            println!("[gate-personal] domain Chat expected=借口 got={chat_top}");
        }
    }
    println!(
        "[gate-personal] pairs={} checks={checks} failures={failures}",
        PAIRS.len()
    );
    ensure!(failures == 0, "personal ranking regression");
    Ok(())
}

fn commit(session: &mut InputSession, py: &str, ctx: &str, word: &str) -> Result<()> {
    session.set_context_before(ctx);
    for key in py.chars() {
        session.handle_char(key, false);
    }
    let index = session
        .snapshot()
        .candidates
        .iter()
        .position(|c| c.text == word && c.is_full_coverage(py.len()))
        .ok_or_else(|| anyhow::anyhow!("missing candidate {py} {ctx} + {word}"))?;
    ensure!(
        session.select_candidate(index) == tj_session::KeyOutcome::Commit(word.to_owned()),
        "could not commit {py} {ctx} + {word}"
    );
    Ok(())
}
