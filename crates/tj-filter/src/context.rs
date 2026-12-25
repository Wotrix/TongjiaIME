//! 近距离语义搭配。只有名词和动作同时出现时才参与消歧，不能创建词典外的候选。
use tj_core::{Candidate, CandidateSource, EdgeKind, WordFlags};
use tj_dict::TjDict;
use tj_userdb::UserDb;

pub(super) fn has_han_tail(ctx: &str, n: usize) -> bool {
    ctx.chars()
        .rev()
        .take_while(|&c| tj_core::is_common_han(c))
        .take(n)
        .count()
        == n
}

/// 跨逗号有效中文上文判定：光标紧邻至少 `min_tail` 个连续常见汉字，
/// 且整段上文累计包含至少 `min_total` 个常见汉字（不因逗号中断，但尾字非汉字时严格返回 false）。
pub(super) fn has_han_context(ctx: &str, min_tail: usize, min_total: usize) -> bool {
    if !has_han_tail(ctx, min_tail) {
        return false;
    }
    if min_total <= min_tail {
        return true;
    }
    ctx.chars()
        .filter(|&c| tj_core::is_common_han(c))
        .take(min_total)
        .count()
        == min_total
}

/// 将多子句上文拆分为 `(前序已完结子句, 当前子句)`，用于抑制 Transformer 的跨子句复制头回声污染
/// （例如「放下手机，给自己留点时间，去看更大的」+ sj 时，前序旧词「手机/时间」不应凭复制偏置压过「世界」）。
pub(super) fn split_prev_and_current_clause(ctx: &str) -> Option<(&str, &str)> {
    let sep_idx = ctx.rfind(['，', ',', '、', '；', ';', '。', '！', '？', '!', '?', '\n', '\r', '\t'])?;
    let sep_ch = ctx[sep_idx..].chars().next()?;
    let prev = &ctx[..sep_idx];
    let cur = ctx[sep_idx + sep_ch.len_utf8()..].trim_start();
    if prev.chars().any(tj_core::is_common_han) && has_han_tail(cur, 2) {
        Some((prev, cur))
    } else {
        None
    }
}

pub(super) fn is_initials_word(c: &Candidate, key: &str) -> bool {
    c.source == CandidateSource::JianpinDict
        && c.is_full_coverage(key.len())
        && c.steps.len() == 1
        && c.steps[0].kind == EdgeKind::Abbrev
        && c.text.chars().count() == key.len()
        && c.text.chars().all(tj_core::is_common_han)
        && !c.flags.contains(WordFlags::USER)
        && !c.flags.contains(WordFlags::PINNED)
        && !is_action(c)
}

pub(super) fn keep_choice(context: &str, db: &UserDb, top: &Candidate) -> bool {
    let mut tail = context.char_indices().rev();
    if !tail.next().is_some_and(|(_, c)| tj_core::is_common_han(c)) {
        return true;
    }
    let previous = &context[tail.next().map_or(0, |(idx, _)| idx)..];
    top.flags.contains(WordFlags::PINNED)
        || top.source == CandidateSource::Special
        || is_action(top)
        || db.bigram_boost(previous, &top.text) > 0.0
        || (previous != context && db.bigram_boost(context, &top.text) > 0.0)
}

// 零声母简拼和高频英文短词（如 or）重码。无上文且分数接近时优先
// 保留完整英文，中文仍可选择。精确拼音、个人偏好和置顶不参与。
pub(super) fn prefer_short_english(out: &mut [Candidate], key: &str, db: &UserDb) {
    if key.len() != 2
        || !key.starts_with(['a', 'e', 'o'])
        || out.len() < 2
        || !is_initials_word(&out[0], key)
        || crate::nnlm_fusion::is_protected_candidate(&out[0])
        || !db.pins_for(key).is_empty()
        || db.unigram_boost(&out[0].steps[0].pinyin.replace('\'', ""), &out[0].text) > 0.0
    {
        return;
    }
    let Some(i) = out.iter().take(3).position(|c| {
        c.source == CandidateSource::English
            && c.text == key
            && c.is_full_coverage(key.len())
            && c.steps.len() == 1
            && c.steps[0].freq >= 200_000
            && out[0].score() - c.score() <= 0.5
    }) else {
        return;
    };
    let delta = out[0].score() - out[i].score();
    out[i].evidence.add_rule(delta.max(0.0));
    move_word(out, i, 0);
}

/// 英文词典也收录了许多双字母缩写。只有整词简拼得到当前上文支持，
/// 才允许延迟转换打破英文直通。没有模型分数时仅接受明确搭配。
pub fn supports_deferred_initials(context: &str, raw: &str, candidates: &[Candidate]) -> bool {
    let Some(top) = candidates.first() else {
        return false;
    };
    if !is_initials_word(top, raw) || !has_han_tail(context, 4) {
        return false;
    }
    if collocation(context, &top.text) {
        return true;
    }
    let score = top.evidence.neural_raw;
    if !(-4.5..0.0).contains(&score) {
        return false;
    }
    let rival = candidates
        .iter()
        .skip(1)
        .take(8)
        .filter(|c| is_initials_word(c, raw) && c.evidence.neural_raw < 0.0)
        .map(|c| c.evidence.neural_raw)
        .max_by(f32::total_cmp);
    rival.is_some_and(|next| score - next >= 0.5 || (score >= -3.0 && score >= next))
}

pub(super) fn is_action(c: &Candidate) -> bool {
    crate::vmode::parse_action_tag(c.comment.as_deref()).is_some()
}

// 菜单和同名的文字候选是两项。只在可移动的文字槽位之间轮换。
pub(super) fn move_word(out: &mut [Candidate], from: usize, to: usize) {
    let mut hole = from;
    for i in (to..from).rev() {
        if (i == to || !crate::nnlm_fusion::is_protected_candidate(&out[i]))
            && !is_action(&out[i])
            && !out[i].flags.contains(WordFlags::PINNED)
            && out[i].source != CandidateSource::Special
        {
            out.swap(i, hole);
            hole = i;
        }
    }
}

pub(super) fn collocation(context: &str, word: &str) -> bool {
    let sentence = context
        .rsplit(['。', '！', '？', '\n', '；', '!', '?', ';'])
        .next()
        .unwrap_or("");
    let tail_clause = sentence.rsplit(['，', ',']).next().unwrap_or("");
    // 「今晚太晚了，改到…」或「下雨了，带把…」等跨逗号短尾子句（尾段 <= 3 字），
    // 主题线索在逗号前半句、动作/量词在逗号后半句，保留整句供精确搭配检验。
    let context = if word == "明天早上" || tail_clause.chars().count() <= 3 {
        sentence
    } else {
        tail_clause
    };
    let paired = |things: &[&str], actions: &[&str]| {
        actions.iter().any(|s| context.ends_with(s)) && things.iter().any(|s| context.contains(s))
    };
    match word {
        "李白" | "杜甫" | "苏轼" | "白居易" | "王维" | "陆游" | "辛弃疾" | "李清照" | "杜牧"
        | "韩愈" | "欧阳修" | "王安石" | "柳宗元" | "李商隐" | "屈原" | "陶渊明" => {
            [
                "诗人",
                "词人",
                "作者是",
                "作者为",
                "出自",
                "诗人是",
                "词人是",
            ]
            .iter()
            .any(|s| context.ends_with(s))
        }
        "手机" => paired(
            &["买", "换", "拿", "借", "丢", "捡"],
            &["一部", "一部新", "一部新的", "了部", "了部新", "了部新的"],
        ),
        "测试" => paired(
            &["功能", "接口", "软件", "开发", "版本", "上线"],
            &["开始", "进行", "开始做", "回归", "单元", "自动化", "集成"],
        ),
        "注释" => paired(
            &["代码", "函数", "脚本", "方法", "变量"],
            &[
                "添加", "补上", "增加", "加上", "写上", "补充", "一行", "几行",
            ],
        ),
        "公式" => paired(
            &["表格", "单元格", "数学", "函数", "求和"],
            &["计算", "求和的", "输入", "填入", "套用", "代入"],
        ),
        "比较" => paired(
            &["两个", "两种", "三个", "三种", "多个", "不同的"],
            &["直接", "进行", "相互", "互相", "拿来", "放在一起"],
        ),
        "公示" => paired(
            &["名单", "录取", "评选", "中标", "拟聘"],
            &["网上", "公开", "进行", "对外", "正在", "张榜"],
        ),
        "主食" => paired(
            &["米饭", "面条", "馒头", "面包", "大米", "谷物"],
            &["是", "作为", "当作", "作为日常", "当", "的主要"],
        ),
        "历史" => paired(
            &["浏览器", "搜索", "网页", "访问", "浏览"],
            &["清理", "清除", "查看", "浏览", "搜索", "浏览器的"],
        ),
        "眼睛" => paired(
            &["光线", "屏幕", "阳光", "灯光", "沙子", "灰尘"],
            &["刺得我", "刺痛", "刺得", "晃得我", "迷了", "进了", "伤害"],
        ),
        "经历" => paired(
            &["一段", "那段", "这段", "难忘的", "丰富的"],
            &["工作", "旅行", "留学", "创业", "求学", "实习", "成长"],
        ),
        "得" if ["道菜做", "道菜炒", "锅汤炖", "锅饭煮"]
            .iter()
            .any(|end| context.ends_with(end))
            && context.chars().count() >= 4 =>
        {
            true
        }
        "得" => paired(
            &["他", "她", "我", "你", "大家"],
            &[
                "唱歌唱",
                "跑步跑",
                "说话说",
                "跳舞跳",
                "写字写",
                "睡觉睡",
                "打球打",
            ],
        ),
        "坐" => paired(
            &["找", "腾", "挪", "留"],
            &["个地方", "个位置", "个座位", "个位子", "个座儿"],
        ),
        "事件" => paired(
            &["监听", "绑定", "触发", "捕获", "处理", "响应", "注册"],
            &[
                "点击",
                "双击",
                "滚轮",
                "按键",
                "触摸",
                "鼠标",
                "键盘",
                "输入框的",
                "按钮的",
            ],
        ),
        "时间" => paired(
            &["会议", "开会", "出发", "到达", "发车", "预约", "上课"],
            &[
                "会议的",
                "开会的",
                "出发的",
                "到达的",
                "发车的",
                "预约的",
                "上课的",
                "具体",
                "开始",
                "结束",
                "集合",
            ],
        ),
        "数据" => paired(
            &[
                "清空", "清理", "读取", "写入", "保存", "删除", "导入", "导出",
            ],
            &["缓存", "缓存的", "历史", "本地", "测试", "用户", "后台"],
        ),
        "实例" => paired(
            &[
                "个类",
                "该类",
                "此类",
                "类的",
                "基类",
                "子类",
                "对象",
                "构造函数",
                "虚拟机",
                "数据库",
            ],
            &[
                "创建",
                "创建一个",
                "创建新",
                "创建一个新",
                "新建一个",
                "的一个",
                "生成一个",
            ],
        ),
        "保险" => paired(
            &["车子", "车险", "车辆", "汽车", "新车", "保单"],
            &["续", "续了", "续一下", "买", "购买", "买了", "补办"],
        ),
        "驿站" => paired(
            &["快递", "包裹", "快件"],
            &["楼下的", "小区的", "小区门口的", "放在", "送到", "送到了"],
        ),
        "日志" => paired(
            &[
                "服务器",
                "系统",
                "程序",
                "应用",
                "服务端",
                "查看",
                "查一下",
                "打印",
            ],
            &["错误", "访问", "运行", "异常", "调试", "系统", "操作"],
        ) || paired(
            &["程序", "服务器", "服务端", "应用", "系统", "接口"],
            &["先看", "查看", "查一下", "看一下", "看下", "打印", "导出"],
        ),
        "路径" => paired(
            &["文件", "目录", "安装", "保存", "配置", "磁盘"],
            &["绝对", "相对", "完整", "所在", "存储", "保存"],
        ),
        "链接" => paired(
            &["网页", "浏览器", "网站", "网盘", "页面", "分享", "复制"],
            &["打开", "打开一个", "点击", "下载", "跳转", "分享", "访问"],
        ),
        "连接" => paired(
            &["设备", "蓝牙", "网络", "服务器", "耳机", "数据库"],
            &["已", "已经", "无法", "断开", "重新", "建立", "正在", "成功"],
        ),
        "账号" => paired(
            &["登录", "登陆", "注册", "找回"],
            &[
                "输入",
                "输入你的",
                "输入您的",
                "填写",
                "填写您的",
                "登录的",
                "注册的",
            ],
        ),
        "账户" => paired(
            &["银行", "收款", "付款", "资金", "转账"],
            &["关联的", "绑定的", "收款", "个人", "对公", "结算", "银行的"],
        ),
        "转换" => paired(
            &["格式", "单位", "类型", "编码"],
            &["统一", "批量", "自动", "进行", "相互", "互相"],
        ),
        "分支" => paired(
            &["仓库", "代码库", "版本库", "合并", "提交"],
            &[
                "创建",
                "创建新",
                "创建一个",
                "新建",
                "新建一个",
                "切换到",
                "合并到",
                "主",
                "开发",
            ],
        ),
        "故障" => paired(
            &["排查", "排除", "修复", "诊断", "定位"],
            &["网络", "硬件", "设备", "系统", "线路", "电路", "服务器"],
        ),
        "音量" => paired(
            &["音乐", "耳机", "音箱", "播放器", "手机", "扬声器", "系统"],
            &["调节", "调低", "调高", "调大", "调小", "降低", "提高"],
        ),
        "邀请" => paired(&["好友", "同事", "朋友", "成员"], &["发送", "发出", "发起"]),
        "粘贴" => paired(
            &["复制", "剪切", "剪贴板"],
            &["并", "再", "然后", "直接", "并且", "之后"],
        ),
        "命名" => paired(
            &["文件", "目录", "变量", "函数", "方法", "项目", "类名"],
            &["重新", "重", "统一", "规范", "如何"],
        ),
        "授权" => paired(
            &["拍照", "录音", "扫码", "访问", "获取"],
            &["相机", "摄像头", "麦克风", "用户", "定位"],
        ),
        "背景" => paired(
            &["调整", "更换", "修改", "去掉", "去除", "替换", "设置"],
            &["图片的", "照片的", "头像的", "桌面", "页面的", "窗口的"],
        ),
        "明天早上" => paired(
            &["今天", "今晚", "太晚", "来不及", "会议", "行程"],
            &["改到", "改在", "推迟到", "安排在", "调到"],
        ),
        "嘟" => paired(
            &["电话", "听筒", "喇叭", "耳机", "对讲机"],
            &["一声", "两声", "传来", "响起"],
        ),
        "眼镜" => paired(
            &["买", "配", "戴", "换", "近视", "远视"],
            &[
                "一副",
                "一副新",
                "一副新的",
                "这副",
                "两副",
                "了副",
                "副新",
                "老花",
                "近视",
            ],
        ),
        "轮胎" => paired(
            &["车", "单车", "卡丁"],
            &["爆了", "更换", "换了", "检查一下", "打气的"],
        ),
        "纽扣" => paired(
            &["衣", "衫", "外套", "袖口", "西装"],
            &["一颗", "两颗", "一粒", "缝上"],
        ),
        "衣架" => paired(
            &["衣", "衫", "外套", "裙子", "西装", "裤子"],
            &["挂在", "挂到", "晾在", "挂上"],
        ),
        "桌腿" => paired(&["桌", "餐台"], &["条", "根", "修理", "换了"]),
        "椅腿" => paired(&["椅", "凳子"], &["条", "根", "修理", "换了"]),
        "雨伞" => paired(
            &["雨", "天气预报"],
            &[
                "带上",
                "记得带",
                "拿把",
                "打着",
                "撑起",
                "带把",
                "带一把",
                "带上把",
                "带上这把",
            ],
        ),
        "护照" => paired(
            &["出境", "出国", "签证", "身份证", "入境"],
            &["和", "携带", "办理", "带上", "出示"],
        ),
        "牙膏" => paired(&["刷牙", "牙刷"], &["挤了点", "挤点", "挤一点", "挤上"]),
        "刹车" => paired(&["车", "路口", "红灯"], &["踩了", "踩下", "踩住", "急踩"]),
        "镜头" => paired(&["相机", "单反", "摄影"], &["换个", "换了", "对准", "擦拭"]),
        "鼠标" => paired(&["电脑", "键盘", "台式机"], &["和", "连接", "插入", "外接"]),
        "插座" => paired(&["插头", "电源线"], &["插到", "插入", "插进", "插在"]),
        "内存" => paired(
            &["电脑", "系统", "服务器"],
            &["扩展", "升级", "清理", "占用"],
        ),
        "权限" => paired(
            &["账户", "用户", "应用", "管理员"],
            &["授予", "分配", "申请", "开通"],
        ),
        "地质" => context.ends_with("水文") || paired(
            &["矿", "岩", "勘探", "研究", "调查"],
            &["工程", "环境", "矿区", "地震", "区域"],
        ),
        "地址" => paired(
            &["快递", "收件", "收货", "邮寄", "配送", "发票", "寄到", "寄往"],
            &["收货", "收件", "邮寄", "配送", "的", "详细", "新", "这个"],
        ),
        "设计" => paired(
            &["交互", "界面", "产品", "图标", "页面", "软件", "平面", "架构"],
            &["的", "交互", "界面", "图标", "平面", "架构", "重新", "视觉"],
        ),
        "涉及" => paired(
            &["范围", "改动", "变更", "案件", "修改", "调整"],
            &["不", "还", "可能", "并未", "没有", "主要"],
        ),
        "权力" => paired(
            &["滥用", "行使", "掌握", "监督", "制约", "限制", "不能把", "运用"],
            &["的", "手中", "职务", "公共", "国家", "行政", "司法", "立法"],
        ),
        "权利" => paired(
            &["公民", "消费者", "劳动者", "未成年人"],
            &["的合法", "享有", "维护", "的基本"],
        ),
        "橡木" => paired(
            &["酒桶", "木桶", "实木", "地板", "家具"],
            &["材质是", "选用", "使用", "用的", "采用"],
        ),
        "香" => paired(
            &["花", "咖啡", "面包", "饭菜", "香水"],
            &["闻起来", "真", "好", "特别", "很"],
        ),
        "保命" => paired(
            &["危急", "危险", "逃生", "紧急避险"],
            &["先", "要紧", "为了", "首先要"],
        ),
        _ => false,
    }
}

// 不扩充普通词的候选池，也不让错拼或同音提示越过个人选择。
pub(super) fn prefer_existing(
    out: &mut [Candidate],
    key: &str,
    context: &str,
    db: &UserDb,
    dict: &TjDict,
) {
    if context.is_empty()
        || !(2..=10).contains(&key.len())
        || out.len() < 2
        || !out[0].is_full_coverage(key.len())
        || out[0].text.is_ascii()
        || out[0].steps.len() != 1
        || !(out[0].steps[0].kind == EdgeKind::Exact || out[0].steps[0].kind.is_abbrev())
    {
        return;
    }
    let mut eligible = out.iter().take(12).enumerate().filter(|(_, c)| {
        c.is_full_coverage(key.len())
            && c.steps.len() == 1
            && c.steps[0].kind == out[0].steps[0].kind
            && !is_action(c)
            && collocation(context, &c.text)
    });
    let Some((i, _)) = eligible.next() else {
        return;
    };
    if i == 0
        || eligible.next().is_some()
        || !db.pins_for(key).is_empty()
        || keep_choice(context, db, &out[0])
        || (crate::nnlm_fusion::is_protected_candidate(&out[0])
            && !((2..=3).contains(&key.len()) && is_initials_word(&out[0], key))
            && !crate::neural::known_exact(dict, key, &out[0]))
        || db.is_blocked(key, &out[i].text)
        || db.is_blocked(&out[i].steps[0].pinyin.replace('\'', ""), &out[i].text)
    {
        return;
    }
    let delta = out[0].score() - out[i].score();
    out[i].evidence.add_rule(delta.max(0.0));
    move_word(out, i, 0);
}
