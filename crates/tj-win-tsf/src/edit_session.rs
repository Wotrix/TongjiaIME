use crate::guard::{guard_com, guard_value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tj_ipc::CaretRect;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};
use windows::Win32::UI::TextServices::{
    ITfComposition, ITfCompositionSink, ITfContext, ITfContextComposition, ITfEditSession, ITfRange,
    ITfEditSession_Impl, ITfInputScope, ITfInsertAtSelection, InputScope, GUID_PROP_ATTRIBUTE,
    GUID_PROP_INPUTSCOPE, INSERT_TEXT_AT_SELECTION_FLAGS, IS_ALPHANUMERIC_HALFWIDTH, IS_DIGITS,
    IS_ALPHANUMERIC_PIN, IS_ALPHANUMERIC_PIN_SET, IS_NUMERIC_PASSWORD, IS_NUMERIC_PIN,
    IS_EMAIL_SMTPEMAILADDRESS, IS_EMAIL_USERNAME, IS_NUMBER, IS_PASSWORD, IS_PRIVATE,
    IS_TELEPHONE_FULLTELEPHONENUMBER, IS_TELEPHONE_LOCALNUMBER, IS_URL, TF_AE_NONE,
    TF_ANCHOR_END, TF_ANCHOR_START, TF_DEFAULT_SELECTION, TF_E_NOSELECTION, TF_SELECTION,
    TF_SELECTIONSTYLE,
};
use windows_core::{implement, BOOL, IUnknown, Interface, Result};

// TSF 按长度传递 UTF-16。部分游戏仍会读首字符或查找结尾的 NUL，
// 即使长度为零也必须提供有效地址，且不能把终止符计入文档。
fn tsf_text(units: &mut Vec<u16>) -> &[u16] {
    let len = units.len();
    units.push(0);
    &units[..len]
}

const EMPTY_TEXT: &[u16] = &[0];

/// 敲左符号自动补出的空对还可以接收一次闭符。面板或候选选出的整对只启用连删。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmptyPair {
    pub text: &'static str,
    pub accept_close: bool,
}

impl EmptyPair {
    pub fn typed(text: &'static str) -> Self {
        Self { text, accept_close: matches!(text, "（）" | "《》" | "【】") }
    }

    pub fn complete(text: &'static str) -> Self {
        Self { text, accept_close: false }
    }
}

pub type ArmedPair = Rc<Cell<Option<EmptyPair>>>;

// 保留宿主给出的范围。相邻两处有相同的文字时也不能移动到另一处重选。
#[derive(Clone)]
pub struct CommitMark {
    range: ITfRange,
    pub text: String,
    pub deferred: bool,
    pub typed_before: Option<String>,
    pub at: std::time::Instant,
}

pub type RecentRange = Rc<RefCell<Option<CommitMark>>>;

unsafe fn mark_commit(target: &RecentRange, range: &ITfRange, text: &str, deferred: bool) {
    *target.borrow_mut() = None;
    if text.encode_utf16().count() <= 64 && text.chars().any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)) {
        if let Ok(range) = range.Clone() {
            *target.borrow_mut() = Some(CommitMark {
                range, text: text.to_owned(), deferred, typed_before: None, at: std::time::Instant::now(),
            });
        }
    }
}

pub enum CommitCaret {
    Track(RecentRange),
    End,
    Inside(EmptyPair, ArmedPair),
    // 组合中按右符号，或按同键开合的引号。先检查预编辑右边是否已有闭符。
    Closing {
        closers: &'static str,
        quote: Option<(&'static str, ArmedPair)>,
    },
}

unsafe fn selection(ec: u32, context: &ITfContext) -> Result<ITfRange> {
    let mut sel = [TF_SELECTION::default()];
    let mut fetched = 0;
    context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut fetched)?;
    let [s] = sel;
    std::mem::ManuallyDrop::into_inner(s.range)
        .filter(|_| fetched == 1)
        .ok_or_else(|| TF_E_NOSELECTION.into())
}

unsafe fn set_caret(ec: u32, context: &ITfContext, caret: &ITfRange) -> bool {
    let sel = TF_SELECTION {
        range: std::mem::ManuallyDrop::new(Some(caret.clone())),
        style: TF_SELECTIONSTYLE { ase: TF_AE_NONE, fInterimChar: BOOL(0) },
    };
    let result = context.SetSelection(ec, std::slice::from_ref(&sel));
    drop(std::mem::ManuallyDrop::into_inner(sel.range));
    result.is_ok()
}

// 某些宿主在写入或结束组合时将光标推到末尾。回读同一个位置，最多重试一次，绝不重复写文本。
unsafe fn place_caret(ec: u32, context: &ITfContext, caret: &ITfRange) -> bool {
    for _ in 0..2 {
        if !set_caret(ec, context, caret) {
            continue;
        }
        // 宿主不能回读时遵循 SetSelection 的成功返回，避免重复处理一次按键。
        let Ok(actual) = selection(ec, context) else { return true };
        if actual.IsEmpty(ec).is_ok_and(|empty| empty.as_bool())
            && actual.IsEqualStart(ec, caret, TF_ANCHOR_START).is_ok_and(|same| same.as_bool())
        {
            return true;
        }
    }
    false
}

unsafe fn center_pair(
    ec: u32,
    context: &ITfContext,
    inserted: &ITfRange,
    pair: EmptyPair,
    armed: &ArmedPair,
) {
    armed.set(None);
    let Ok(mid) = inserted.Clone() else { return };
    let mut shifted = 0;
    if mid.Collapse(ec, TF_ANCHOR_END).is_ok()
        && mid.ShiftStart(ec, -1, &mut shifted, std::ptr::null()).is_ok()
        && shifted == -1
        && mid.Collapse(ec, TF_ANCHOR_START).is_ok()
        && place_caret(ec, context, &mid)
    {
        armed.set(Some(pair));
    }
}

/// 连删和确认闭符都要重新核对当前选区，防止移动光标后把旧状态用在其他文本上。
unsafe fn empty_pair_range(ec: u32, caret: &ITfRange, pair: &str) -> Option<ITfRange> {
    let range = caret.Clone().ok()?;
    let (mut left, mut right) = (0, 0);
    range.ShiftStart(ec, -1, &mut left, std::ptr::null()).ok()?;
    range.ShiftEnd(ec, 1, &mut right, std::ptr::null()).ok()?;
    if left != -1 || right != 1 {
        return None;
    }
    let mut buf = [0u16; 2];
    let mut got = 0;
    range.GetText(ec, 0, &mut buf, &mut got).ok()?;
    (got == 2 && pair.encode_utf16().eq(buf)).then_some(range)
}

/// 从指定范围末端探测一个闭符，成功时返回闭符之后的折叠范围。
unsafe fn after_closing(ec: u32, range: &ITfRange, closers: &str) -> Option<ITfRange> {
    let probe = range.Clone().ok()?;
    probe.Collapse(ec, TF_ANCHOR_END).ok()?;
    let mut shifted = 0;
    probe.ShiftEnd(ec, 1, &mut shifted, std::ptr::null()).ok()?;
    let mut buf = [0u16; 1];
    let mut got = 0;
    if shifted != 1 || probe.GetText(ec, 0, &mut buf, &mut got).is_err()
        || got != 1 || !closers.encode_utf16().any(|unit| unit == buf[0])
    {
        return None;
    }
    probe.Collapse(ec, TF_ANCHOR_END).ok()?;
    Some(probe)
}

/// 编辑会话动作类型（在 TSF 读写锁回调 DoEditSession 中安全执行）
pub enum EditAction {
    /// 启动或更新行内预编辑串，并返回精确屏幕光标位置
    UpdatePreedit {
        text: String,
        sink: ITfCompositionSink,
        display_attr_atom: u32,
        out_caret: Rc<RefCell<Option<CaretRect>>>,
    },
    /// 更新已存在 Composition 的预编辑文本（用于鼠标点击部分选词后的实时回调，无需重新 StartComposition）
    UpdateExistingPreedit {
        text: String,
        display_attr_atom: u32,
    },
    /// 提交最终文本并结束当前 Composition
    Commit {
        text: String,
        caret: CommitCaret,
    },
    /// 取消当前 Composition（清空预编辑文本）
    Cancel,
    /// 仅查询当前光标屏幕坐标
    QueryCaret {
        out_caret: Rc<RefCell<Option<CaretRect>>>,
    },
    /// 优先包裹选中文本。无选区且启用自动配对时，插入整对并居中。
    OpenPair {
        open: &'static str,
        close: &'static str,
        auto: Option<(&'static str, ArmedPair)>,
        inserted: Rc<RefCell<bool>>,
    },
    /// 光标恰好位于成对空符号正中间时（如 （|）、“|”、【|】、《|》），按 Backspace 一键连删整对
    DeleteEmptyPairIfAny {
        pair: &'static str,
        out_deleted: Rc<RefCell<bool>>,
    },
    /// 当光标右侧紧邻字符恰好等于闭合符号（如 ）/】/》/”/’）时，直接右移光标跳过，避免重复输入
    SkipClosingPairIfNextMatches {
        closers: &'static str,
        fresh: Option<(&'static str, ArmedPair)>,
        out_skipped: Rc<RefCell<bool>>,
    },
    /// 只读读取光标前最多 48 UTF-16 码元真实上下文，并检测当前输入框是否为密码/隐私框（IS_PASSWORD / IS_PRIVATE）。
    /// `out_supported` 区分“宿主成功回读（含光标确在句首返回空串）”与“宿主不支持文档回读”，防止回读失败误清已记忆上文。
    QueryContextAndPrivacy {
        out_context: Rc<RefCell<String>>,
        out_is_password: Rc<RefCell<Option<bool>>>,
        out_supported: Rc<RefCell<bool>>,
    },
    /// 免切换延迟转换安全原地替换：严格校验光标前文本与 `expected` 100% 匹配后，原子替换为 `replacement`
    CaptureTyped { expected: String, recent: RecentRange },
    CheckCommit {
        mark: CommitMark,
        replacement: Option<String>,
        next: Option<RecentRange>,
        matched: Rc<Cell<bool>>,
    },
    ReplaceBeforeCaret {
        recent: RecentRange,
        expected: String,
        replacement: String,
        out_replaced: Rc<RefCell<bool>>,
    },
}

#[implement(ITfEditSession)]
pub struct TongjiaEditSession {
    context: ITfContext,
    composition_slot: Rc<RefCell<Option<ITfComposition>>>,
    action: RefCell<Option<EditAction>>,
}

impl TongjiaEditSession {
    pub fn new(
        context: ITfContext,
        composition_slot: Rc<RefCell<Option<ITfComposition>>>,
        action: EditAction,
    ) -> ITfEditSession {
        crate::dll_add_ref();
        Self {
            context,
            composition_slot,
            action: RefCell::new(Some(action)),
        }
        .into()
    }
}

impl Drop for TongjiaEditSession {
    fn drop(&mut self) {
        guard_value("TongjiaEditSession::drop", (), || {
            crate::dll_release();
        });
    }
}

impl ITfEditSession_Impl for TongjiaEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        guard_com("ITfEditSession::DoEditSession", (), || {
            self.do_edit_session_inner(ec)
        })
    }
}

impl TongjiaEditSession_Impl {
    fn do_edit_session_inner(&self, ec: u32) -> Result<()> {
        let Some(action) = self.action.borrow_mut().take() else {
            return Ok(());
        };
        unsafe {
            match action {
                EditAction::UpdatePreedit {
                    text,
                    sink,
                    display_attr_atom,
                    out_caret,
                } => {
                    let comp = ensure_composition(ec, &self.context, &self.composition_slot, &sink)?;
                    let range = comp.GetRange()?;
                    let mut wide = text.encode_utf16().collect();
                    range.SetText(ec, 0, tsf_text(&mut wide))?;
                    apply_display_attr(ec, &self.context, &range, display_attr_atom);
                    // 将宿主插入符移动到预编辑末尾
                    let collapsed = range.Clone()?;
                    collapsed.Collapse(ec, TF_ANCHOR_END)?;
                    let sel = TF_SELECTION {
                        range: std::mem::ManuallyDrop::new(Some(collapsed)),
                        style: TF_SELECTIONSTYLE {
                            ase: TF_AE_NONE,
                            fInterimChar: BOOL(0),
                        },
                    };
                    let _ = self.context.SetSelection(ec, std::slice::from_ref(&sel));
                    let _ = std::mem::ManuallyDrop::into_inner(sel.range);
                    // 查询屏幕光标矩形，供浮窗精准定位
                    if let Some(caret) = query_range_caret(ec, &self.context, &range) {
                        *out_caret.borrow_mut() = Some(caret);
                    }
                }
                EditAction::UpdateExistingPreedit {
                    text,
                    display_attr_atom,
                } => {
                    let current = self.composition_slot.borrow().clone();
                    if let Some(comp) = current {
                        let range = comp.GetRange()?;
                        let mut wide = text.encode_utf16().collect();
                        range.SetText(ec, 0, tsf_text(&mut wide))?;
                        apply_display_attr(ec, &self.context, &range, display_attr_atom);
                        let collapsed = range.Clone()?;
                        collapsed.Collapse(ec, TF_ANCHOR_END)?;
                        let sel = TF_SELECTION {
                            range: std::mem::ManuallyDrop::new(Some(collapsed)),
                            style: TF_SELECTIONSTYLE {
                                ase: TF_AE_NONE,
                                fInterimChar: BOOL(0),
                            },
                        };
                        let _ = self.context.SetSelection(ec, std::slice::from_ref(&sel));
                        let _ = std::mem::ManuallyDrop::into_inner(sel.range);
                    }
                }
                EditAction::Commit { mut text, caret } => {
                    let current = self.composition_slot.borrow_mut().take();
                    let range = current.as_ref().map(|comp| comp.GetRange()).transpose()?;
                    let mut track = None;
                    let mut center = None;
                    let mut skip = None;
                    match caret {
                        CommitCaret::Inside(pair, armed) => center = Some((pair, armed)),
                        CommitCaret::Closing { closers, quote } => {
                            if range.as_ref().is_some_and(|r| after_closing(ec, r, closers).is_some()) {
                                // 只替换预编辑，保留已有的右符号。
                                text.pop();
                                skip = Some(closers);
                            } else if let Some((pair, armed)) = quote {
                                text.pop();
                                text.push_str(pair);
                                center = Some((EmptyPair::complete(pair), armed));
                            }
                        }
                        CommitCaret::End => {}
                        CommitCaret::Track(target) => track = Some(target),
                    }
                    let mut wide = text.encode_utf16().collect();
                    let wide = tsf_text(&mut wide);
                    let inserted = if let Some(range) = range {
                        clear_display_attr(ec, &self.context, &range);
                        range.SetText(ec, 0, wide)?;
                        range
                    } else if !wide.is_empty() {
                        let insert: ITfInsertAtSelection = self.context.cast()?;
                        insert.InsertTextAtSelection(ec, INSERT_TEXT_AT_SELECTION_FLAGS(0), wide)?
                    } else {
                        return Ok(());
                    };
                    if center.is_none() && skip.is_none() {
                        let end = inserted.Clone()?;
                        end.Collapse(ec, TF_ANCHOR_END)?;
                        set_caret(ec, &self.context, &end);
                    }
                    if let Some(comp) = current {
                        let _ = comp.EndComposition(ec);
                    }
                    if let Some(target) = track {
                        mark_commit(&target, &inserted, &text, false);
                    }
                    if let Some((pair, armed)) = center {
                        center_pair(ec, &self.context, &inserted, pair, &armed);
                    } else if let Some(closers) = skip {
                        if let Some(end) = after_closing(ec, &inserted, closers) {
                            place_caret(ec, &self.context, &end);
                        }
                    }
                }
                EditAction::Cancel => {
                    let current = self.composition_slot.borrow_mut().take();
                    if let Some(comp) = current {
                        if let Ok(range) = comp.GetRange() {
                            clear_display_attr(ec, &self.context, &range);
                            let _ = range.SetText(ec, 0, &EMPTY_TEXT[..0]);
                        }
                        let _ = comp.EndComposition(ec);
                    }
                }
                EditAction::QueryCaret { out_caret } => {
                    if let Some(comp) = self.composition_slot.borrow().as_ref() {
                        if let Ok(range) = comp.GetRange() {
                            *out_caret.borrow_mut() = query_range_caret(ec, &self.context, &range);
                        }
                    } else {
                        let mut sel = [TF_SELECTION::default()];
                        let mut fetched = 0u32;
                        if self
                            .context
                            .GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut fetched)
                            .is_ok()
                            && fetched > 0
                        {
                            if let Some(r) = sel[0].range.as_ref() {
                                *out_caret.borrow_mut() = query_range_caret(ec, &self.context, r);
                            }
                            let [s] = sel;
                            let _ = std::mem::ManuallyDrop::into_inner(s.range);
                        }
                    }
                }
                EditAction::OpenPair { open, close, auto, inserted } => {
                    if self.composition_slot.borrow().is_none() {
                        let range = selection(ec, &self.context)?;
                        if !range.IsEmpty(ec)?.as_bool() {
                            let mut buf = [0u16; 1025];
                            let mut got = 0;
                            range.GetText(ec, 0, &mut buf, &mut got)?;
                            if (1..=1024).contains(&got) {
                                let mut wrapped: Vec<u16> = open.encode_utf16().collect();
                                wrapped.extend_from_slice(&buf[..got as usize]);
                                wrapped.extend(close.encode_utf16());
                                range.SetText(ec, 0, tsf_text(&mut wrapped))?;
                                *inserted.borrow_mut() = true;
                                range.Collapse(ec, TF_ANCHOR_END)?;
                                place_caret(ec, &self.context, &range);
                            }
                        } else if let Some((pair, armed)) = auto {
                            let mut wide = pair.encode_utf16().collect();
                            range.SetText(ec, 0, tsf_text(&mut wide))?;
                            // 文本已写入。即使宿主拒绝定位，也不能再让同一按键上屏一次。
                            *inserted.borrow_mut() = true;
                            center_pair(ec, &self.context, &range, EmptyPair::typed(pair), &armed);
                        }
                    }
                }
                EditAction::SkipClosingPairIfNextMatches { closers, fresh, out_skipped } => {
                    if self.composition_slot.borrow().is_none() {
                        let range = selection(ec, &self.context)?;
                        if range.IsEmpty(ec)?.as_bool() {
                            if let Some((pair, armed)) = fresh {
                                if empty_pair_range(ec, &range, pair).is_some() {
                                    armed.set(Some(EmptyPair::complete(pair)));
                                    *out_skipped.borrow_mut() = true;
                                    return Ok(());
                                }
                            }
                            if let Some(end) = after_closing(ec, &range, closers) {
                                *out_skipped.borrow_mut() = place_caret(ec, &self.context, &end);
                            }
                        }
                    }
                }
                EditAction::DeleteEmptyPairIfAny { pair, out_deleted } => {
                    if self.composition_slot.borrow().is_none() {
                        let range = selection(ec, &self.context)?;
                        if range.IsEmpty(ec)?.as_bool() {
                            if let Some(range) = empty_pair_range(ec, &range, pair) {
                                range.SetText(ec, 0, &EMPTY_TEXT[..0])?;
                                *out_deleted.borrow_mut() = true;
                                range.Collapse(ec, TF_ANCHOR_START)?;
                                set_caret(ec, &self.context, &range);
                            }
                        }
                    }
                }
                EditAction::QueryContextAndPrivacy {
                    out_context,
                    out_is_password,
                    out_supported,
                } => {
                    let mut sel = [TF_SELECTION::default()];
                    let mut fetched = 0u32;
                    if self
                        .context
                        .GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut fetched)
                        .is_ok()
                        && fetched > 0
                    {
                        if let Some(range) = sel[0].range.as_ref() {
                            // 1. 检测 TSF InputScope 是否为密码/隐私输入框
                            let scope = check_password_input_scope(ec, &self.context, range);
                            *out_is_password.borrow_mut() = scope;
                            let is_pwd = scope.unwrap_or(false);

                            // 2. 非密码框才读取光标前最多 48 UTF-16 码元供语言模型做真实前文消歧
                            if !is_pwd {
                                if let Ok(before) = range.Clone() {
                                    if before.Collapse(ec, TF_ANCHOR_START).is_ok() {
                                        let mut shifted = 0i32;
                                        if before
                                            .ShiftStart(ec, -48, &mut shifted, std::ptr::null())
                                            .is_ok()
                                        {
                                            // 无论 shifted == 0（确在句首）还是 shifted < 0（成功读到前文），宿主均支持回读
                                            *out_supported.borrow_mut() = true;
                                            if shifted < 0 {
                                                let mut buf = [0u16; 64];
                                                let mut got = 0u32;
                                                if before
                                                    .GetText(ec, 0, &mut buf, &mut got)
                                                    .is_ok()
                                                    && got > 0
                                                {
                                                    let raw = String::from_utf16_lossy(
                                                        &buf[..(got as usize).min(buf.len())],
                                                    );
                                                    let clean = extract_tail_context(&raw);
                                                    if !clean.is_empty() {
                                                        *out_context.borrow_mut() = clean;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let [s] = sel;
                        let _ = std::mem::ManuallyDrop::into_inner(s.range);
                    }
                }
                EditAction::CaptureTyped { expected, recent } => {
                    if self.composition_slot.borrow().is_some() || expected.len() > 40 || expected.is_empty() {
                        return Ok(());
                    }
                    let range = selection(ec, &self.context)?;
                    if !range.IsEmpty(ec)?.as_bool()
                        || check_password_input_scope(ec, &self.context, &range) == Some(true)
                    { return Ok(()) }
                    let mut shifted = 0;
                    range.ShiftStart(ec, -(expected.len() as i32), &mut shifted, std::ptr::null())?;
                    let mut buf = [0u16; 48];
                    let mut got = 0;
                    range.GetText(ec, 0, &mut buf, &mut got)?;
                    if !expected.encode_utf16().eq(buf[..got as usize].iter().copied()) {
                        return Ok(());
                    }
                    let prefix = range.Clone()?;
                    prefix.Collapse(ec, TF_ANCHOR_START)?;
                    prefix.ShiftStart(ec, -24, &mut shifted, std::ptr::null())?;
                    prefix.GetText(ec, 0, &mut buf, &mut got)?;
                    *recent.borrow_mut() = Some(CommitMark {
                        range, text: expected, deferred: true,
                        typed_before: Some(String::from_utf16_lossy(&buf[..got as usize])),
                        at: std::time::Instant::now(),
                    });
                }
                EditAction::CheckCommit { mark, replacement, matched, next } => {
                    if self.composition_slot.borrow().is_some() || mark.at.elapsed().as_secs() >= 10 {
                        return Ok(());
                    }
                    let caret = selection(ec, &self.context)?;
                    if !caret.IsEmpty(ec)?.as_bool()
                        || check_password_input_scope(ec, &self.context, &caret) == Some(true)
                        || mark.range.CompareEnd(ec, &caret, TF_ANCHOR_END)? != 0
                    {
                        return Ok(());
                    }
                    let expected: Vec<_> = mark.text.encode_utf16().collect();
                    let mut buf = [0u16; 65];
                    let mut got = 0;
                    mark.range.GetText(ec, 0, &mut buf, &mut got)?;
                    if buf.get(..got as usize) != Some(expected.as_slice()) {
                        return Ok(());
                    }
                    if let Some(text) = replacement.filter(|s| !s.is_empty() && s != &mark.text) {
                        // 续词只写入光标处的新增部分，保留前文已有的格式和撤销范围。
                        let (range, insert) = if let Some(suffix) = text.strip_prefix(&mark.text).filter(|_| next.is_some()) {
                            (&caret, suffix)
                        } else {
                            (&mark.range, text.as_str())
                        };
                        let mut units = insert.encode_utf16().collect();
                        range.SetText(ec, 0, tsf_text(&mut units))?;
                        if let Some(next) = next {
                            mark_commit(&next, range, insert, false);
                        }
                        if range.Collapse(ec, TF_ANCHOR_END).is_ok() {
                            set_caret(ec, &self.context, range);
                        }
                    }
                    matched.set(true);
                }
                EditAction::ReplaceBeforeCaret {
                    recent,
                    expected,
                    replacement,
                    out_replaced,
                } => {
                    if self.composition_slot.borrow().is_none() && !expected.is_empty() {
                        let expected_u16: Vec<u16> = expected.encode_utf16().collect();
                        let exp_len = expected_u16.len();
                        if exp_len > 0 && exp_len <= 128 {
                            let mut sel = [TF_SELECTION::default()];
                            let mut fetched = 0u32;
                            if self
                                .context
                                .GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut fetched)
                                .is_ok()
                                && fetched > 0
                            {
                                if let Some(range) = sel[0].range.as_ref() {
                                    if let Ok(empty) = range.IsEmpty(ec) {
                                        if empty.as_bool() {
                                            if let Ok(probe) = range.Clone() {
                                                let _ = probe.Collapse(ec, TF_ANCHOR_START);
                                                let mut shifted = 0i32;
                                                let target_shift = -(exp_len as i32);
                                                if probe
                                                    .ShiftStart(
                                                        ec,
                                                        target_shift,
                                                        &mut shifted,
                                                        std::ptr::null(),
                                                    )
                                                    .is_ok()
                                                    && shifted == target_shift
                                                {
                                                    let mut buf = vec![0u16; exp_len + 2];
                                                    let mut got = 0u32;
                                                    if probe
                                                        .GetText(ec, 0, &mut buf, &mut got)
                                                        .is_ok()
                                                        && (got as usize) == exp_len
                                                        && buf[..exp_len] == expected_u16[..]
                                                    {
                                                        let mut rep_u16: Vec<u16> =
                                                            replacement.encode_utf16().collect();
                                                        if probe.SetText(ec, 0, tsf_text(&mut rep_u16)).is_ok() {
                                                            if let Ok(end_range) = probe.Clone() {
                                                                let _ = end_range
                                                                    .Collapse(ec, TF_ANCHOR_END);
                                                                let new_sel = TF_SELECTION {
                                                                    range: std::mem::ManuallyDrop::new(
                                                                        Some(end_range),
                                                                    ),
                                                                    style: TF_SELECTIONSTYLE {
                                                                        ase: TF_AE_NONE,
                                                                        fInterimChar: BOOL(0),
                                                                    },
                                                                };
                                                                let _ = self.context.SetSelection(
                                                                    ec,
                                                                        std::slice::from_ref(&new_sel),
                                                                );
                                                                let _ =
                                                                    std::mem::ManuallyDrop::into_inner(
                                                                        new_sel.range,
                                                                    );
                                                            }
                                                            mark_commit(&recent, &probe, &replacement, true);
                                                            *out_replaced.borrow_mut() = true;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                let [s] = sel;
                                let _ = std::mem::ManuallyDrop::into_inner(s.range);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

unsafe fn check_password_input_scope(
    ec: u32,
    context: &ITfContext,
    range: &windows::Win32::UI::TextServices::ITfRange,
) -> Option<bool> {
    // InputScope 是宿主提供的只读属性，普通的 GetProperty 读取的是 TSF 属性。
    let Ok(prop) = context.GetAppProperty(&GUID_PROP_INPUTSCOPE) else {
        return None;
    };
    let Ok(val) = prop.GetValue(ec, range) else {
        return None;
    };
    let Ok(unk) = IUnknown::try_from(&val) else {
        return None;
    };
    let Ok(scope) = unk.cast::<ITfInputScope>() else {
        return None;
    };
    let mut ptr: *mut InputScope = std::ptr::null_mut();
    let mut cnt: u32 = 0;
    if scope.GetInputScopes(&mut ptr, &mut cnt).is_err() || ptr.is_null() {
        return None;
    }
    let slice = std::slice::from_raw_parts(ptr, cnt as usize);
    let result = classify_input_scope(slice);
    CoTaskMemFree(Some(ptr as *const _));
    result
}

fn classify_input_scope(slice: &[InputScope]) -> Option<bool> {
    // 密码/隐私框、网址栏、邮箱框、电话与纯数字框：自动英文直通，不将密码/URL/邮箱/手机号误吞进拼音组合
    let is_non_cjk = slice.iter().any(|&s| {
        s == IS_PASSWORD
            || s == IS_NUMERIC_PASSWORD
            || s == IS_NUMERIC_PIN
            || s == IS_ALPHANUMERIC_PIN
            || s == IS_ALPHANUMERIC_PIN_SET
            || s == IS_PRIVATE
            || s == IS_URL
            || s == IS_EMAIL_SMTPEMAILADDRESS
            || s == IS_EMAIL_USERNAME
            || s == IS_TELEPHONE_FULLTELEPHONENUMBER
            || s == IS_TELEPHONE_LOCALNUMBER
            || s == IS_NUMBER
            || s == IS_DIGITS
            || s == IS_ALPHANUMERIC_HALFWIDTH
    });
    (!slice.is_empty()).then_some(is_non_cjk)
}

#[test]
fn learning_scope_requires_known_non_sensitive_input() {
    use windows::Win32::UI::TextServices::IS_DEFAULT;
    assert_eq!(classify_input_scope(&[]), None);
    assert_eq!(classify_input_scope(&[IS_DEFAULT]), Some(false));
    for private in [
        IS_PRIVATE, IS_PASSWORD, IS_NUMERIC_PASSWORD, IS_NUMERIC_PIN,
        IS_ALPHANUMERIC_PIN, IS_ALPHANUMERIC_PIN_SET,
    ] {
        assert_eq!(classify_input_scope(&[IS_DEFAULT, private]), Some(true));
    }
}

/// 从光标前原始文本中截取最近一段未被换行隔断的上下文（最多 32 字；保留句内与上句衔接信息）
fn extract_tail_context(raw: &str) -> String {
    let seg = raw
        .rsplit(|c: char| matches!(c, '\r' | '\n' | '\t'))
        .next()
        .unwrap_or("")
        .trim();
    let chars: Vec<char> = seg.chars().collect();
    let take = chars.len().min(32);
    chars[chars.len() - take..].iter().collect()
}

unsafe fn apply_display_attr(
    ec: u32,
    context: &ITfContext,
    range: &windows::Win32::UI::TextServices::ITfRange,
    atom: u32,
) {
    if atom == 0 {
        return;
    }
    if let Ok(prop) = context.GetProperty(&GUID_PROP_ATTRIBUTE) {
        let v = VARIANT::from(atom as i32);
        let _ = prop.SetValue(ec, range, &v);
    }
}

unsafe fn clear_display_attr(
    ec: u32,
    context: &ITfContext,
    range: &windows::Win32::UI::TextServices::ITfRange,
) {
    if let Ok(prop) = context.GetProperty(&GUID_PROP_ATTRIBUTE) {
        let _ = prop.Clear(ec, range);
    }
}

unsafe fn ensure_composition(
    ec: u32,
    context: &ITfContext,
    slot: &Rc<RefCell<Option<ITfComposition>>>,
    sink: &ITfCompositionSink,
) -> Result<ITfComposition> {
    if let Some(existing) = slot.borrow().as_ref() {
        return Ok(existing.clone());
    }
    // 直接以当前选区（含折叠光标）启动组词，避免将零长度试插入转交给游戏。
    let range = selection(ec, context)?;
    let ctx_comp: ITfContextComposition = context.cast()?;
    let comp = ctx_comp.StartComposition(ec, &range, sink)?;
    *slot.borrow_mut() = Some(comp.clone());
    Ok(comp)
}

unsafe fn query_range_caret(
    ec: u32,
    context: &ITfContext,
    range: &windows::Win32::UI::TextServices::ITfRange,
) -> Option<CaretRect> {
    let view = context.GetActiveView().ok()?;
    let mut clipped = BOOL(0);
    // 1. 优先查询预编辑首字符 1 字符盒（比折叠空 range 更准确，能避免 Qt/微信多行输入框返回整块控件高度），
    //    同时保持 rc.left 锁定在起打首字母左边缘，绝不随长串右移或跨行拉偏！
    if let Ok(first_char) = range.Clone() {
        if first_char.Collapse(ec, TF_ANCHOR_START).is_ok() {
            let mut shifted = 0i32;
            if first_char
                .ShiftEnd(ec, 1, &mut shifted, std::ptr::null())
                .is_ok()
                && shifted == 1
            {
                let mut rc = RECT::default();
                if view.GetTextExt(ec, &first_char, &mut rc, &mut clipped).is_ok()
                    && (rc.left != 0 || rc.top != 0 || rc.bottom != 0)
                {
                    return Some(CaretRect {
                        x: rc.left,
                        y: rc.top,
                        h: (rc.bottom - rc.top).max(0),
                        w: (rc.right - rc.left).max(0),
                    });
                }
            }
        }
    }
    // 2. 回退预编辑起点折叠 range
    if let Ok(start_range) = range.Clone() {
        if start_range.Collapse(ec, TF_ANCHOR_START).is_ok() {
            let mut rc = RECT::default();
            if view.GetTextExt(ec, &start_range, &mut rc, &mut clipped).is_ok()
                && (rc.left != 0 || rc.top != 0 || rc.bottom != 0)
            {
                return Some(CaretRect {
                    x: rc.left,
                    y: rc.top,
                    h: (rc.bottom - rc.top).max(0),
                    w: (rc.right - rc.left).max(0),
                });
            }
        }
    }
    // 3. 最后回退整段 range
    let mut rc = RECT::default();
    if view.GetTextExt(ec, range, &mut rc, &mut clipped).is_ok() {
        if rc.left != 0 || rc.top != 0 || rc.bottom != 0 {
            return Some(CaretRect {
                x: rc.left,
                y: rc.top,
                h: (rc.bottom - rc.top).max(0),
                w: (rc.right - rc.left).max(0),
            });
        }
    }
    // 4. GetTextExt 全部失败（如异步排版应用返回 TS_E_NOLAYOUT）时，使用 GetGUIThreadInfo(rcCaret) + ClientToScreen 兜底
    let mut gti = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if GetGUIThreadInfo(GetCurrentThreadId(), &mut gti).is_ok() && !gti.hwndCaret.0.is_null() {
        let mut pt = POINT {
            x: gti.rcCaret.left,
            y: gti.rcCaret.top,
        };
        if ClientToScreen(gti.hwndCaret, &mut pt).as_bool() {
            let h = (gti.rcCaret.bottom - gti.rcCaret.top).max(16);
            let w = (gti.rcCaret.right - gti.rcCaret.left).max(1);
            return Some(CaretRect {
                x: pt.x,
                y: pt.y,
                h,
                w,
            });
        }
    }
    None
}
