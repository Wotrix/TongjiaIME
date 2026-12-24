//! 模拟接管候选绘制的游戏聊天框。真实 Windows TSF 转发编辑、候选回调，
//! 不激活已安装的输入法，不写用户词库或修改系统输入法配置。
use crate::edit_session::{EditAction, TongjiaEditSession};
use crate::text_service::TongjiaTextService;
use crate::ui_element::UiLessController;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tj_ipc::{IpcRequest, IpcResponse, OutcomeKind, PipeClient};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, HWND, POINT, RECT, S_OK};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::*;
use windows::Win32::UI::TextServices::*;
use windows_core::{
    implement, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR, PWSTR,
};

#[derive(Default)]
struct Chat {
    text: RefCell<Vec<u16>>,
    selection: Cell<TS_SELECTION_ACP>,
    ignore_selection_once: Cell<bool>,
    refuse_sync_write: Cell<bool>,
    empty_insert: Cell<Option<usize>>,
    empty_write: Cell<Option<usize>>,
    pages: RefCell<Vec<Vec<String>>>,
    ended: Cell<bool>,
    external_ui: Cell<bool>,
}

#[implement(ITextStoreACP, ITfUIElementSink)]
struct Game {
    chat: Rc<Chat>,
    sink: RefCell<Option<ITextStoreACPSink>>,
    ui: ITfUIElementMgr,
}

impl ITfUIElementSink_Impl for Game_Impl {
    fn BeginUIElement(&self, id: u32, show: *mut BOOL) -> Result<()> {
        unsafe {
            *show = BOOL::from(self.chat.external_ui.get());
        }
        self.UpdateUIElement(id)
    }
    fn UpdateUIElement(&self, id: u32) -> Result<()> {
        unsafe {
            let list: ITfCandidateListUIElement = self.ui.GetUIElement(id)?.cast()?;
            let mut page = Vec::new();
            for i in 0..list.GetCount()? {
                page.push(list.GetString(i)?.to_string());
            }
            self.chat.pages.borrow_mut().push(page);
        }
        Ok(())
    }
    fn EndUIElement(&self, _: u32) -> Result<()> {
        self.chat.ended.set(true);
        Ok(())
    }
}

impl ITextStoreACP_Impl for Game_Impl {
    fn AdviseSink(&self, _: *const GUID, sink: Ref<IUnknown>, _: u32) -> Result<()> {
        self.sink.replace(Some(sink.ok()?.cast()?));
        Ok(())
    }
    fn UnadviseSink(&self, _: Ref<IUnknown>) -> Result<()> {
        self.sink.take();
        Ok(())
    }
    fn RequestLock(&self, flags: u32) -> Result<HRESULT> {
        if self.chat.refuse_sync_write.get()
            && flags & TS_LF_SYNC != 0
            && flags & TS_LF_READWRITE.0 == TS_LF_READWRITE.0
        {
            return Ok(TS_E_SYNCHRONOUS);
        }
        let sink = self.sink.borrow().clone().ok_or(E_FAIL)?;
        unsafe {
            sink.OnLockGranted(TEXT_STORE_LOCK_FLAGS(flags))?;
        }
        Ok(S_OK)
    }
    fn GetStatus(&self) -> Result<TS_STATUS> {
        Ok(TS_STATUS::default())
    }
    fn QueryInsert(&self, start: i32, end: i32, _: u32, a: *mut i32, b: *mut i32) -> Result<()> {
        unsafe {
            *a = start;
            *b = end;
        }
        Ok(())
    }
    fn GetSelection(
        &self,
        _: u32,
        count: u32,
        sel: *mut TS_SELECTION_ACP,
        got: *mut u32,
    ) -> Result<()> {
        if count == 0 {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            *sel = self.chat.selection.get();
            *got = 1;
        }
        Ok(())
    }
    fn SetSelection(&self, count: u32, sel: *const TS_SELECTION_ACP) -> Result<()> {
        if count != 1 {
            return Err(E_INVALIDARG.into());
        }
        if !self.chat.ignore_selection_once.replace(false) {
            self.chat.selection.set(unsafe { *sel });
        }
        Ok(())
    }
    fn GetText(
        &self,
        start: i32,
        end: i32,
        text: PWSTR,
        len: u32,
        read: *mut u32,
        runs: *mut TS_RUNINFO,
        capacity: u32,
        used: *mut u32,
        next: *mut i32,
    ) -> Result<()> {
        let buf = self.chat.text.borrow();
        let end = if end == -1 { buf.len() } else { end as usize };
        let data = buf.get(start as usize..end).ok_or(E_INVALIDARG)?;
        let n = data.len().min(len as usize);
        unsafe {
            if n > 0 {
                std::ptr::copy_nonoverlapping(data.as_ptr(), text.0, n);
            }
            if !read.is_null() {
                *read = n as u32;
            }
            if capacity > 0 && n > 0 {
                *runs = TS_RUNINFO {
                    uCount: n as u32,
                    r#type: TS_RT_PLAIN,
                };
            }
            if !used.is_null() {
                *used = u32::from(capacity > 0 && n > 0);
            }
            if !next.is_null() {
                *next = start + n as i32;
            }
        }
        Ok(())
    }
    fn SetText(
        &self,
        _: u32,
        start: i32,
        end: i32,
        text: &PCWSTR,
        len: u32,
    ) -> Result<TS_TEXTCHANGE> {
        let mut buf = self.chat.text.borrow_mut();
        if start < 0 || end < start || end as usize > buf.len() {
            return Err(E_INVALIDARG.into());
        }
        let units = if len == 0 {
            self.chat.empty_write.set(Some(text.0 as usize));
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(text.0, len as usize) }
        };
        buf.splice(start as usize..end as usize, units.iter().copied());
        if self.chat.ignore_selection_once.get() {
            let pos = start + len as i32;
            self.chat.selection.set(TS_SELECTION_ACP {
                acpStart: pos,
                acpEnd: pos,
                ..Default::default()
            });
        }
        Ok(TS_TEXTCHANGE {
            acpStart: start,
            acpOldEnd: end,
            acpNewEnd: start + len as i32,
        })
    }
    fn InsertTextAtSelection(
        &self,
        _: u32,
        text: &PCWSTR,
        len: u32,
        _: *mut i32,
        _: *mut i32,
        _: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        // 记录危险调用，绝不解引用空切片的悬空地址。
        if len == 0 {
            self.chat.empty_insert.set(Some(text.0 as usize));
        }
        Err(E_NOTIMPL.into())
    }
    fn GetEndACP(&self) -> Result<i32> {
        Ok(self.chat.text.borrow().len() as i32)
    }
    fn GetActiveView(&self) -> Result<u32> {
        Ok(1)
    }
    fn GetFormattedText(&self, _acpstart: i32, _acpend: i32) -> Result<IDataObject> {
        Err(E_NOTIMPL.into())
    }
    fn GetEmbedded(
        &self,
        _acppos: i32,
        _rguidservice: *const GUID,
        _riid: *const GUID,
    ) -> Result<IUnknown> {
        Err(E_NOTIMPL.into())
    }
    fn QueryInsertEmbedded(
        &self,
        _pguidservice: *const GUID,
        _pformatetc: *const FORMATETC,
    ) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn InsertEmbedded(
        &self,
        _dwflags: u32,
        _acpstart: i32,
        _acpend: i32,
        _pdataobject: Ref<IDataObject>,
    ) -> Result<TS_TEXTCHANGE> {
        Err(E_NOTIMPL.into())
    }
    fn InsertEmbeddedAtSelection(
        &self,
        _dwflags: u32,
        _pdataobject: Ref<IDataObject>,
        _pacpstart: *mut i32,
        _pacpend: *mut i32,
        _pchange: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RequestSupportedAttrs(
        &self,
        _dwflags: u32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RequestAttrsAtPosition(
        &self,
        _acppos: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
        _dwflags: u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RequestAttrsTransitioningAtPosition(
        &self,
        _acppos: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
        _dwflags: u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn FindNextAttrTransition(
        &self,
        _acpstart: i32,
        _acphalt: i32,
        _cfilterattrs: u32,
        _pafilterattrs: *const GUID,
        _dwflags: u32,
        _pacpnext: *mut i32,
        _pffound: *mut BOOL,
        _plfoundoffset: *mut i32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RetrieveRequestedAttrs(
        &self,
        _ulcount: u32,
        _paattrvals: *mut TS_ATTRVAL,
        _pcfetched: *mut u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetACPFromPoint(&self, _vcview: u32, _ptscreen: *const POINT, _dwflags: u32) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetTextExt(
        &self,
        _vcview: u32,
        _acpstart: i32,
        _acpend: i32,
        _prc: *mut RECT,
        _pfclipped: *mut BOOL,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetScreenExt(&self, _vcview: u32) -> Result<RECT> {
        Err(E_NOTIMPL.into())
    }
    fn GetWnd(&self, _vcview: u32) -> Result<HWND> {
        Err(E_NOTIMPL.into())
    }
}

fn with_game(run: impl FnOnce(&Chat, &ITfThreadMgr, &ITfContext, u32) -> Result<()>) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let tm: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
            let mut tid = 0;
            tm.cast::<ITfThreadMgrEx>()?.ActivateEx(
                &mut tid,
                TF_TMAE_NOACTIVATETIP | TF_TMAE_UIELEMENTENABLEDONLY,
            )?;
            let chat = Rc::new(Chat::default());
            let game: ITextStoreACP = Game {
                chat: chat.clone(),
                sink: RefCell::default(),
                ui: tm.cast()?,
            }
            .into();
            let doc = tm.CreateDocumentMgr()?;
            let mut ctx = None;
            let mut ec = 0;
            doc.CreateContext(tid, 0, &game, &mut ctx, &mut ec)?;
            let ctx = ctx.ok_or(E_FAIL)?;
            doc.Push(&ctx)?;
            let source: ITfSource = tm.cast()?;
            let cookie =
                source.AdviseSink(&ITfUIElementSink::IID, &game.cast::<ITfUIElementSink>()?)?;
            let result = run(&chat, &tm, &ctx, tid);
            source.UnadviseSink(cookie)?;
            doc.Pop(TF_POPF_ALL)?;
            tm.Deactivate()?;
            result
        })();
        CoUninitialize();
        result
    }
}

fn preedit(
    service: &super::TongjiaTextService_Impl,
    ctx: &ITfContext,
    tid: u32,
    text: &str,
) -> Result<()> {
    use windows_core::IUnknownImpl;
    service.state.borrow_mut().client_id = tid;
    let edit = TongjiaEditSession::new(
        ctx.clone(),
        service.composition.clone(),
        EditAction::UpdatePreedit {
            text: text.into(),
            sink: service.to_interface(),
            display_attr_atom: 0,
            out_caret: Rc::default(),
        },
    );
    unsafe { ctx.RequestEditSession(tid, &edit, TF_ES_SYNC | TF_ES_READWRITE)?.ok() }
}

fn assert_position(chat: &Chat, text: &str, pos: i32) {
    assert_eq!(String::from_utf16_lossy(&chat.text.borrow()), text);
    let sel = chat.selection.get();
    assert_eq!((sel.acpStart, sel.acpEnd), (pos, pos), "{text}");
}

// 只设置测试线程的键盘状态，不向桌面窗口发送按键。
unsafe fn press_key(keys: &ITfKeyEventSink, ctx: &ITfContext, vk: usize, shift: bool) -> Result<()> {
    let mut kb = [0; 256];
    if shift {
        kb[0x10] = 0x80;
        kb[0xa0] = 0x80;
    }
    windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
    assert!(keys.OnTestKeyDown(ctx, WPARAM(vk), LPARAM(0))?.as_bool());
    assert!(keys.OnKeyDown(ctx, WPARAM(vk), LPARAM(0))?.as_bool());
    Ok(())
}

#[test]
fn deferred_mode_keeps_chinese_candidates_and_shift_switches_to_english() -> Result<()> {
    with_game(|_, _, ctx, tid| unsafe {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        let keys: ITfKeyEventSink = tip.cast()?;
        let (pipe, worker) = fake_service();
        {
            let mut st = service.state.borrow_mut();
            st.client_id = tid;
            st.pipe = Some(pipe);
            st.deferred_mode = true;
            st.chinese_mode = true;
            st.game_mode_guard = false;
        }
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&[0; 256])?;
        let test = |vk| keys.OnTestKeyDown(ctx, WPARAM(vk), LPARAM(0)).map(|b| b.as_bool());
        assert!(test(0x4e)?);
        assert!(service.state.borrow().deferred_buf.is_empty());
        assert!(!test(0x10)?);
        assert!(super::THREAD_SHIFT_HOOK.with(|h| h.borrow().shift_down));
        let mut kb = [0; 256];
        kb[0x10] = 0x80;
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
        assert!(!test(0x41)?);
        assert!(!super::THREAD_SHIFT_HOOK.with(|h| h.borrow().shift_down));
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&[0; 256])?;
        super::handle_async_shift_tap(&service.state, &service.composition);
        assert!(!service.state.borrow().chinese_mode);
        assert!(!test(0x4e)?);
        assert!(!test(9)?);
        service.state.borrow_mut().pipe.take();
        worker.join().unwrap();
        Ok(())
    })
}

#[test]
fn tab_continuation_only_writes_to_the_verified_range() -> Result<()> {
    with_game(|chat, _, ctx, tid| unsafe {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        let keys: ITfKeyEventSink = tip.cast()?;
        let (pipe, worker) = fake_service();
        service.state.borrow_mut().client_id = tid;
        service.state.borrow_mut().pipe = Some(pipe);
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&[0; 256])?;
        let tab = || keys.OnTestKeyDown(ctx, WPARAM(9), LPARAM(0)).map(|v| v.as_bool());
        assert!(!tab()?);
        let commit = || service.apply_response(ctx, &IpcResponse {
            kind: OutcomeKind::Commit, commit_text: Some("今天".into()), chinese_mode: true,
            ..Default::default()
        });
        commit();
        press_key(&keys, ctx, 9, false)?;
        assert!(keys.OnTestKeyDown(ctx, WPARAM(9), LPARAM(1<<30))?.as_bool());
        assert!(keys.OnKeyDown(ctx, WPARAM(9), LPARAM(1<<30))?.as_bool());
        assert!(keys.OnTestKeyUp(ctx, WPARAM(9), LPARAM(0))?.as_bool());
        assert!(keys.OnKeyUp(ctx, WPARAM(9), LPARAM(0))?.as_bool());
        assert!(!service.state.borrow().tab_owned);
        assert_position(chat, "今天", 2);
        press_key(&keys, ctx, 0x1b, false)?;
        assert_position(chat, "今天", 2);
        press_key(&keys, ctx, 9, false)?;
        press_key(&keys, ctx, 0x08, false)?;
        assert_position(chat, "今天", 2);
        press_key(&keys, ctx, 9, false)?;
        press_key(&keys, ctx, 0x31, false)?;
        assert_position(chat, "今天下午", 4);
        press_key(&keys, ctx, 9, false)?;
        press_key(&keys, ctx, 0x31, false)?;
        assert_position(chat, "今天下午一起", 6);
        service.state.borrow_mut().pipe.take();
        worker.join().unwrap();
        Ok(())
    })
}

#[test]
fn tab_continuation_direct_pinyin_requires_unchanged_text() -> Result<()> {
    for stale in [false, true] {
        with_game(|chat, _, ctx, tid| unsafe {
            let tip = TongjiaTextService::create();
            let service = tip.cast_object_ref::<TongjiaTextService>()?;
            let keys: ITfKeyEventSink = tip.cast()?;
            let (pipe, worker) = fake_service();
            {
                let mut st = service.state.borrow_mut();
                st.client_id = tid;
                st.pipe = Some(pipe);
                st.chinese_mode = false;
            st.deferred_mode = true;
                st.deferred_buf = "jintian".into();
                st.deferred_last_key_at = Some(std::time::Instant::now());
            }
            chat.text.replace("jintian".encode_utf16().collect());
            chat.selection.set(TS_SELECTION_ACP { acpStart: 7, acpEnd: 7, ..Default::default() });
            press_key(&keys, ctx, 9, false)?;
            assert_position(chat, "jintian", 7);
            if stale {
                chat.text.replace("jintiao".encode_utf16().collect());
            }
            press_key(&keys, ctx, 0x31, false)?;
            assert!(!service.state.borrow().reselecting);
            if stale {
                assert_position(chat, "jintiao", 7);
                assert!(service.state.borrow().recent_range.borrow().is_none());
            } else {
                assert_position(chat, "今天下午", 4);
                assert!(service.state.borrow().deferred_buf.is_empty());
            }
            service.state.borrow_mut().pipe.take();
            worker.join().unwrap();
            Ok(())
        })?;
    }
    Ok(())
}
#[test]
fn reselect_keeps_the_document_intact_until_a_verified_choice() -> Result<()> {
    with_game(|chat, _, ctx, tid| unsafe {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        let keys: ITfKeyEventSink = tip.cast()?;
        service.state.borrow_mut().client_id = tid;
        let (pipe, worker) = fake_service();
        service.state.borrow_mut().pipe = Some(pipe);
        let open = || -> Result<bool> {
            let mut kb = [0; 256];
            kb[0x10] = 0x80;
            kb[0x11] = 0x80;
            windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
            let pressed = keys.OnTestKeyDown(ctx, WPARAM(0x20), LPARAM(0))?.as_bool()
                && keys.OnKeyDown(ctx, WPARAM(0x20), LPARAM(0))?.as_bool();
            windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&[0; 256])?;
            Ok(pressed)
        };
        let commit = || service.apply_response(ctx, &IpcResponse {
            kind: OutcomeKind::Commit, commit_text: Some("你".into()), chinese_mode: true,
            ..Default::default()
        });
        assert!(!open()?);
        commit();
        assert_position(chat, "你", 1);
        assert!(open()?);
        assert_position(chat, "你", 1);
        press_key(&keys, ctx, 0x1b, false)?;
        assert_position(chat, "你", 1);
        commit();
        assert_position(chat, "你你", 2);
        let select = |a, b| chat.selection.set(TS_SELECTION_ACP { acpStart: a, acpEnd: b, ..Default::default() });
        select(1, 1);
        assert!(!open()?);
        select(1, 2);
        assert!(!open()?);
        select(2, 2);
        service.state.borrow_mut().in_password_field = true;
        assert!(!open()?);
        service.state.borrow_mut().in_password_field = false;
        assert!(!open()?);
        commit();
        assert!(open()?);
        chat.text.replace("你你好".encode_utf16().collect());
        press_key(&keys, ctx, 0x32, false)?;
        assert_position(chat, "你你好", 3);
        commit();
        assert!(open()?);
        press_key(&keys, ctx, 0x32, false)?;
        assert_position(chat, "你你好拟", 4);
        service.state.borrow_mut().pipe.take();
        worker.join().unwrap();
        Ok(())
    })
}

#[test]
fn deferred_shift_space_keeps_caps_native_and_retries_guarded_writes() -> Result<()> {
    with_game(|chat, _, ctx, tid| unsafe {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        let keys: ITfKeyEventSink = tip.cast()?;
        let test = |vk: usize| keys.OnTestKeyDown(ctx, WPARAM(vk), LPARAM(0)).map(|v| v.as_bool());
        {
            let mut st = service.state.borrow_mut();
            st.client_id = tid;
            st.chinese_mode = false;
            st.deferred_mode = true;
        }
        let (pipe, worker) = fake_service();
        service.state.borrow_mut().pipe = Some(pipe);
        let mut kb = [0; 256];
        kb[0x10] = 0x80;
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
        assert!(!test(0x20)?);
        let py = "wo jintian xiangqu github.com tijiao pr";
        kb[0x10] = 0;
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
        for b in py.bytes() {
            let vk = if b == b'.' { 0xbe } else { b.to_ascii_uppercase() };
            assert!(!test(vk as usize)?);
        }
        assert_eq!(service.state.borrow().deferred_buf, py);
        kb[0x10] = 0x80;
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
        assert!(test(0x20)?);
        assert!(keys.OnKeyDown(ctx, WPARAM(0x20), LPARAM(1 << 30))?.as_bool());
        for lock in [1, 0] {
            kb[0x10] = 0;
            kb[0x14] = lock;
            windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
            assert!(!test(0x14)?);
            assert_eq!(service.state.borrow().deferred_buf, py);
        }
        service.state.borrow_mut().in_password_field = true;
        kb[0x10] = 0x80;
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&kb)?;
        assert!(!test(0x20)?);
        service.state.borrow_mut().in_password_field = false;
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&[0; 256])?;
        chat.text.replace(py.encode_utf16().collect());
        chat.selection.set(TS_SELECTION_ACP {
            acpStart: py.len() as i32,
            acpEnd: py.len() as i32,
            ..Default::default()
        });
        assert_position(chat, py, py.len() as i32);
        let zh = "我今天想去 github.com 提交 pr";
        assert!(!service.try_replace_before_caret(ctx, "not the text", zh));
        assert_position(chat, py, py.len() as i32);
        chat.refuse_sync_write.set(true);
        press_key(&keys, ctx, 0x20, true)?;
        assert_position(chat, zh, zh.encode_utf16().count() as i32);
        press_key(&keys, ctx, 0x20, true)?;
        assert_position(chat, zh, zh.encode_utf16().count() as i32);
        press_key(&keys, ctx, 0x1b, false)?;
        assert_position(chat, py, py.len() as i32);
        service.state.borrow_mut().pipe.take();
        worker.join().unwrap();
        Ok(())
    })
}

#[test]
fn pair_typing_both_keys_keeps_the_caret_inside_once() -> Result<()> {
    for (left, right, shift, pair) in [
        (0x39, 0x30, true, "（）"),
        (0xbc, 0xbe, true, "《》"),
        (0xdb, 0xdd, false, "【】"),
    ] {
        with_game(|chat, _, ctx, tid| unsafe {
            let tip = TongjiaTextService::create();
            let service = tip.cast_object_ref::<TongjiaTextService>()?;
            service.state.borrow_mut().client_id = tid;
            let keys: ITfKeyEventSink = tip.cast()?;
            let press = |vk| press_key(&keys, ctx, vk, shift);
            press(left)?;
            assert_position(chat, pair, 1);
            press(right)?;
            assert_position(chat, pair, 1);
            press_key(&keys, ctx, 0x08, false)?;
            assert_position(chat, "", 0);

            press(left)?;
            press(right)?;
            press(right)?;
            assert_position(chat, pair, 2);

            press(left)?;
            press(right)?;
            preedit(&service, ctx, tid, "ni")?;
            service.apply_response(ctx, &IpcResponse {
                kind: OutcomeKind::Commit,
                commit_text: Some("你".into()),
                ..Default::default()
            });
            let mut expected = pair.repeat(2);
            expected.insert(pair.len() + pair.chars().next().unwrap().len_utf8(), '你');
            assert_position(chat, &expected, 4);
            press(right)?;
            assert_position(chat, &expected, 5);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn pair_confirmation_checks_the_actual_text_and_respects_navigation() -> Result<()> {
    with_game(|chat, _, ctx, tid| unsafe {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        service.state.borrow_mut().client_id = tid;
        let keys: ITfKeyEventSink = tip.cast()?;
        press_key(&keys, ctx, 0xdb, false)?;
        // 通过 TSF 改动文档，这样文本缓存也会收到变更。
        assert!(service.try_replace_before_caret(ctx, "【", "书"));
        press_key(&keys, ctx, 0xdd, false)?;
        assert_position(chat, "书】", 2);
        press_key(&keys, ctx, 0xdb, false)?;
        assert!(!keys.OnTestKeyDown(ctx, WPARAM(0x25), LPARAM(0))?.as_bool());
        press_key(&keys, ctx, 0xdd, false)?;
        assert_position(chat, "书】【】", 4);
        assert!(!service.try_open_pair(ctx, "（", "）", false));
        assert_position(chat, "书】【】", 4);
        service.state.borrow_mut().chinese_mode = false;
        assert!(!keys.OnTestKeyDown(ctx, WPARAM(0xdb), LPARAM(0))?.as_bool());
        Ok(())
    })
}

#[test]
fn pair_candidate_replaces_preedit_with_caret_inside() -> Result<()> {
    with_game(|chat, _, ctx, tid| {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        for &pair in tj_ipc::SYMBOL_PAIRS {
            preedit(&service, ctx, tid, "kuohao")?;
            service.apply_response(ctx, &IpcResponse {
                kind: OutcomeKind::Commit,
                commit_text: Some(pair.into()),
                ..Default::default()
            });
            assert!(service.composition.borrow().is_none());
            assert_position(chat, pair, 1);
            let armed = service.state.borrow().auto_pair_armed.take().unwrap();
            assert_eq!(armed, super::EmptyPair::complete(pair));
            assert!(service.try_delete_empty_pair(ctx, armed.text));
            assert_position(chat, "", 0);
        }
        Ok(())
    })
}

#[test]
fn pair_candidate_leaves_plain_text_and_disabled_mode_at_end() -> Result<()> {
    for (text, enabled, literal) in [
        ("……", true, false), ("——", true, false), ("（文字）", true, false),
        ("《》", false, false), ("【】", true, true), ("（", true, false),
    ] {
        with_game(|chat, _, ctx, tid| {
            let tip = TongjiaTextService::create();
            let service = tip.cast_object_ref::<TongjiaTextService>()?;
            preedit(&service, ctx, tid, "biaodian")?;
            service.apply_response(ctx, &IpcResponse {
                kind: OutcomeKind::Commit,
                commit_text: Some(text.into()),
                auto_pair_punctuation: enabled,
                literal_commit: literal,
                ..Default::default()
            });
            assert_position(chat, text, text.encode_utf16().count() as i32);
            assert_eq!(service.state.borrow().auto_pair_armed.get(), None);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn pair_keys_while_composing_insert_once_and_skip_existing_close() -> Result<()> {
    for (key, open, closing_key, close) in [
        ('(', "（", ')', "）"), ('<', "《", '>', "》"),
        ('"', "“", '"', "”"), ('"', "「", '"', "」"),
    ] {
        with_game(|chat, _, ctx, tid| {
            let tip = TongjiaTextService::create();
            let service = tip.cast_object_ref::<TongjiaTextService>()?;
            let commit = |key, text| {
                service.apply_key_response(ctx, &IpcResponse {
                    kind: OutcomeKind::Commit,
                    commit_text: Some(text),
                    corner_quotes: open == "「",
                    ..Default::default()
                }, Some(key));
            };
            preedit(&service, ctx, tid, "nihao")?;
            commit(key, format!("你好{open}"));
            assert_position(chat, &format!("你好{open}{close}"), 3);
            preedit(&service, ctx, tid, "shi")?;
            commit(closing_key, format!("是{close}"));
            assert_position(chat, &format!("你好{open}是{close}"), 5);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn pair_closing_key_respects_the_pair_selected_in_the_picker() -> Result<()> {
    // 面板里选的括号宽度、引号样式可能与键盘标点设置不同。
    for (pair, key, mapped) in [
        ("()", ')', "）"), ("〈〉", '>', "》"), ("「」", '"', "“"), ("｛｝", '}', "}"),
    ] {
        with_game(|chat, _, ctx, tid| {
            let tip = TongjiaTextService::create();
            let service = tip.cast_object_ref::<TongjiaTextService>()?;
            service.state.borrow_mut().client_id = tid;
            service.apply_response(ctx, &IpcResponse {
                kind: OutcomeKind::Commit,
                commit_text: Some(pair.into()),
                ..Default::default()
            });
            preedit(&service, ctx, tid, "shu")?;
            service.apply_key_response(ctx, &IpcResponse {
                kind: OutcomeKind::Commit,
                commit_text: Some(format!("书{mapped}")),
                ..Default::default()
            }, Some(key));
            let mut expected = pair.to_owned();
            expected.insert(pair.chars().next().unwrap().len_utf8(), '书');
            assert_position(chat, &expected, 3);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn pair_direct_wrap_skip_and_backspace_respect_the_document() -> Result<()> {
    with_game(|chat, _, ctx, tid| {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        service.state.borrow_mut().client_id = tid;
        chat.text.replace("🙂".encode_utf16().collect());
        chat.selection.set(TS_SELECTION_ACP { acpStart: 0, acpEnd: 2, ..Default::default() });
        assert!(service.try_open_pair(ctx, "“", "”", true));
        assert_position(chat, "“🙂”", 4);
        assert!(service.try_open_pair(ctx, "「", "」", true));
        assert_position(chat, "“🙂”「」", 5);
        assert!(!service.try_delete_empty_pair(ctx, "《》"));
        assert!(!service.try_skip_closing_pair(ctx, "》", None));
        assert!(service.try_skip_closing_pair(ctx, "」", None));
        assert_position(chat, "“🙂”「」", 6);
        Ok(())
    })
}

#[test]
fn pair_picker_without_preedit_can_type_at_midpoint() -> Result<()> {
    with_game(|chat, _, ctx, tid| {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        service.state.borrow_mut().client_id = tid;
        service.apply_response(ctx, &IpcResponse {
            kind: OutcomeKind::Commit,
            commit_text: Some("《》".into()),
            ..Default::default()
        });
        assert_position(chat, "《》", 1);
        preedit(&service, ctx, tid, "shu")?;
        assert_position(chat, "《shu》", 4);
        Ok(())
    })
}

#[test]
fn pair_mouse_commit_uses_the_same_edit_session() -> Result<()> {
    with_game(|chat, tm, ctx, tid| unsafe {
        let (pipe, worker) = fake_service();
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        {
            let mut st = service.state.borrow_mut();
            st.thread_mgr = Some(tm.clone());
            st.pipe = Some(pipe);
        }
        tm.SetFocus(&ctx.GetDocumentMgr()?)?;
        preedit(&service, ctx, tid, "zhongkuohao")?;
        super::handle_async_mouse_sync(&service.state, &service.composition);
        service.state.borrow_mut().pipe.take();
        worker.join().unwrap();
        assert_position(chat, "【】", 1);
        assert_eq!(service.state.borrow().auto_pair_armed.get(), Some(super::EmptyPair::complete("【】")));
        Ok(())
    })
}

#[test]
fn pair_caret_is_between_symbols() -> Result<()> {
    with_game(|chat, _, ctx, tid| {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        service.state.borrow_mut().client_id = tid;
        chat.text.replace("甲🙂乙".encode_utf16().collect());
        chat.selection.set(TS_SELECTION_ACP {
            acpStart: 3,
            acpEnd: 3,
            ..Default::default()
        });
        assert!(service.try_open_pair(ctx, "（", "）", true));
        assert_eq!(String::from_utf16_lossy(&chat.text.borrow()), "甲🙂（）乙");
        let sel = chat.selection.get();
        assert_eq!((sel.acpStart, sel.acpEnd), (4, 4));
        Ok(())
    })
}

#[test]
fn pair_retries_when_host_refuses_sync_write() -> Result<()> {
    with_game(|chat, _, ctx, tid| {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        service.state.borrow_mut().client_id = tid;
        chat.refuse_sync_write.set(true);
        assert!(service.try_open_pair(ctx, "（", "）", true));
        assert_position(chat, "（）", 1);
        let armed = service.state.borrow().auto_pair_armed.take();
        assert!(service.try_skip_closing_pair(ctx, "）)", armed));
        assert_position(chat, "（）", 1);
        assert!(service.try_delete_empty_pair(ctx, "（）"));
        assert_position(chat, "", 0);
        Ok(())
    })
}

#[test]
fn pair_caret_retries_when_host_ignores_first_selection() -> Result<()> {
    with_game(|chat, _, ctx, tid| {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        service.state.borrow_mut().client_id = tid;
        chat.ignore_selection_once.set(true);
        assert!(service.try_open_pair(ctx, "《", "》", true));
        assert_eq!(String::from_utf16_lossy(&chat.text.borrow()), "《》");
        let sel = chat.selection.get();
        assert_eq!((sel.acpStart, sel.acpEnd), (1, 1));
        Ok(())
    })
}

#[test]
fn game_first_key_commit_and_cancel() -> Result<()> {
    with_game(|chat, _, ctx, tid| {
        let slot = Rc::new(RefCell::new(None));
        let tip = TongjiaTextService::create();
        let edit = |action| unsafe {
            let edit = TongjiaEditSession::new(ctx.clone(), slot.clone(), action);
            ctx.RequestEditSession(tid, &edit, TF_ES_SYNC | TF_ES_READWRITE)?
                .ok()
        };
        let type_pinyin = |s: &str| {
            edit(EditAction::UpdatePreedit {
                text: s.into(),
                sink: tip.cast()?,
                display_attr_atom: 0,
                out_caret: Rc::default(),
            })
        };
        let text = || String::from_utf16_lossy(&chat.text.borrow());
        let first = type_pinyin("n");
        assert_eq!(
            chat.empty_insert.get(),
            None,
            "empty InsertTextAtSelection reached the game"
        );
        first?;
        assert_eq!(text(), "n");
        type_pinyin("ni")?;
        assert_eq!(text(), "ni");
        edit(EditAction::Commit { text: "你".into(), caret: super::CommitCaret::End })?;
        assert_eq!(text(), "你");
        type_pinyin("h")?;
        edit(EditAction::Cancel)?;
        assert_eq!(text(), "你");
        assert!(chat.empty_write.get().is_some_and(|ptr| ptr > 0xffff));
        Ok(())
    })
}

#[test]
fn game_reads_candidates_inside_begin() -> Result<()> {
    with_game(|chat, tm, ctx, _| {
        let mut ui = UiLessController::default();
        let doc = unsafe { ctx.GetDocumentMgr()? };
        let page = vec!["你".to_string(), "呢".to_string()];
        let response = tj_ipc::IpcResponse {
            candidates: page.clone(),
            ..Default::default()
        };
        assert_eq!(
            ui.ensure_started(tm, Some(doc.clone()), &response),
            Some(true)
        );
        let updated = IpcResponse {
            candidates: vec!["你好".into()],
            ..Default::default()
        };
        ui.update_candidates(tm, Some(doc), &updated);
        assert_eq!(ui.end(Some(tm)), Some(false));
        assert!(chat.ended.get());
        assert_eq!(chat.pages.borrow().first(), Some(&page));
        assert_eq!(chat.pages.borrow().last(), Some(&updated.candidates));
        Ok(())
    })
}

// 独立管道模拟输入法服务，和正式服务一样只在 SetUiLess(true) 后返回候选。
fn fake_service() -> (PipeClient, std::thread::JoinHandle<Vec<bool>>) {
    let name = format!(
        r"\\.\pipe\tongjia-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    );
    let pipe = tj_ipc::create_server_pipe(&name).unwrap() as usize;
    let worker = std::thread::spawn(move || {
        let pipe = pipe as *mut std::ffi::c_void;
        tj_ipc::accept_client(pipe).unwrap();
        let mut switches = Vec::new();
        let mut suffix_base = None;
        while let Ok(req) = tj_ipc::read_frame::<IpcRequest>(pipe) {
            let mut reply = IpcResponse {
                game_mode_guard: false,
                chinese_mode: true,
                ..Default::default()
            };
            match req {
                IpcRequest::ContinueAfterCommit { text, probe, .. } if matches!(text.as_str(), "今天" | "jintian" | "下午" | "今天下午") => {
                    reply.kind = OutcomeKind::Consumed;
                    if !probe {
                        suffix_base = Some(text.clone());
                        reply.is_composing = true;
                        reply.replace_expected = Some(text);
                        reply.candidate_count = 2;
                    }
                }
                IpcRequest::HandleCharFast { ch: '1', .. } if suffix_base.is_some() => {
                    reply.kind = OutcomeKind::Commit;
                    reply.replace_expected = suffix_base.take();
                    reply.deferred_mode = reply.replace_expected.as_deref() == Some("jintian");
                    reply.chinese_mode = !reply.deferred_mode;
                    reply.commit_text = Some(match reply.replace_expected.as_deref() {
                        Some("下午") => "下午一起",
                        Some("今天下午") => "今天下午一起",
                        _ => "今天下午",
                    }.into());
                }
                IpcRequest::DeferredConvert { text, .. } => {
                    reply.replace_expected = Some(text);
                    reply.replace_with = Some("我今天想去 github.com 提交 pr".into());
                }
                IpcRequest::DeferredRevert { .. } => {
                    reply.replace_expected = Some("我今天想去 github.com 提交 pr".into());
                    reply.replace_with = Some("wo jintian xiangqu github.com tijiao pr".into());
                }
                IpcRequest::HandleSpecial {
                    action: tj_ipc::SpecialAction::CapsLockChanged { .. }, ..
                } => { reply.deferred_mode = true; reply.chinese_mode = false; },
                IpcRequest::SetUiLess { ui_less, .. } => switches.push(ui_less),
                IpcRequest::PollPendingCommit { .. } => {
                    reply.kind = OutcomeKind::Commit;
                    reply.commit_text = Some("【】".into());
                }
                IpcRequest::HandleSpecial {
                    action: tj_ipc::SpecialAction::ShiftTap,
                    ..
                } => {
                    reply.kind = OutcomeKind::Commit;
                    reply.chinese_mode = false;
                    reply.commit_text = Some("n".into());
                }
                IpcRequest::HandleSpecial { action: tj_ipc::SpecialAction::Reselect { .. }, .. } => {
                    reply.kind = OutcomeKind::Consumed;
                    reply.is_composing = true;
                    reply.replace_expected = Some("你".into());
                    reply.candidate_count = 2;
                }
                IpcRequest::HandleSpecial { action: tj_ipc::SpecialAction::Escape, .. } => {
                    reply.kind = OutcomeKind::Consumed;
                }
                IpcRequest::HandleChar { ch: '2', .. }
                | IpcRequest::HandleCharFast { ch: '2', .. } => {
                    reply.kind = OutcomeKind::Commit;
                    reply.replace_expected = Some("你".into());
                    reply.commit_text = Some("拟".into());
                }
                IpcRequest::HandleChar { ch: ' ', .. }
                | IpcRequest::HandleCharFast { ch: ' ', .. } => {
                    reply.kind = OutcomeKind::Commit;
                    reply.commit_text = Some("你".into());
                }
                IpcRequest::HandleChar { ch, .. } => {
                    reply.kind = OutcomeKind::Consumed;
                    reply.is_composing = true;
                    reply.preedit = ch.to_string();
                    reply.candidate_count = 1;
                    if switches.last() == Some(&true) {
                        reply.candidates = vec!["你".into()];
                    }
                }
                IpcRequest::HandleCharFast {
                    ch, ui_less_hint, ..
                } => {
                    if let Some(ul) = ui_less_hint {
                        switches.push(ul);
                    }
                    reply.kind = OutcomeKind::Consumed;
                    reply.is_composing = true;
                    reply.preedit = ch.to_string();
                    reply.candidate_count = 1;
                    if switches.last() == Some(&true) {
                        reply.candidates = vec!["你".into()];
                    }
                }
                _ => {}
            }
            tj_ipc::write_frame(pipe, &reply).unwrap();
        }
        tj_ipc::close_server_pipe(pipe);
        switches
    });
    (PipeClient::connect(&name, 500).unwrap(), worker)
}

fn input_after_focus(external: bool, shift_tap: bool) -> Result<()> {
    with_game(|chat, tm, ctx, tid| unsafe {
        // 测试发送的是无修饰键的 N 和空格。只初始化当前测试线程的键盘状态，
        // 避免真实键盘的 Ctrl/Shift/CapsLock 将它们变成快捷键或英文直通。
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&[0; 256])?;
        chat.external_ui.set(external);
        let (pipe, worker) = fake_service();
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        {
            let mut st = service.state.borrow_mut();
            st.thread_mgr = Some(tm.clone());
            st.client_id = tid;
            st.pipe = Some(pipe);
            st.prefer_host_candidates = super::prefers_host_candidates(TF_TMF_UIELEMENTENABLEDONLY);
            st.chinese_mode = false; // 前一个焦点留下的英文状态
        }
        let keys: ITfKeyEventSink = tip.cast()?;
        keys.OnSetFocus(true)?;
        assert!(
            service.state.borrow().chinese_mode,
            "focus ignored the service's Chinese mode"
        );
        let press = |vk| -> Result<()> {
            assert!(keys.OnTestKeyDown(ctx, WPARAM(vk), LPARAM(0))?.as_bool());
            assert!(keys.OnKeyDown(ctx, WPARAM(vk), LPARAM(0))?.as_bool());
            Ok(())
        };
        press(0x4e)?; // N
        assert_eq!(chat.pages.borrow().first(), Some(&vec!["你".to_string()]));
        assert_eq!(
            service.state.borrow().ui_less.borrow().is_ui_less(),
            !external
        );
        if shift_tap {
            tm.SetFocus(&ctx.GetDocumentMgr()?)?;
            super::handle_async_shift_tap(&service.state, &service.composition);
        } else {
            press(0x20)?; // Space
        }
        assert!(chat.ended.get());
        assert_eq!(
            String::from_utf16_lossy(&chat.text.borrow()),
            if shift_tap { "n" } else { "你" }
        );
        service.state.borrow_mut().pipe.take();
        assert_eq!(worker.join().unwrap(), [true, false]);
        Ok(())
    })
}

#[test]
fn desktop_session_ids_are_process_scoped() -> Result<()> {
    let id = || -> Result<u64> {
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        let sid = service.state.borrow().session_id;
        Ok(sid)
    };
    let first = id()?;
    assert_eq!(first >> 32, u64::from(std::process::id()));
    assert_ne!(first, id()?);
    Ok(())
}

#[test]
fn document_focus_restores_mode_even_without_a_key_focus_event() -> Result<()> {
    with_game(|_, _, ctx, tid| unsafe {
        let (pipe, worker) = fake_service();
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        {
            let mut st = service.state.borrow_mut();
            st.client_id = tid;
            st.pipe = Some(pipe);
            st.chinese_mode = false;
        }
        let events: ITfThreadMgrEventSink = tip.cast()?;
        events.OnSetFocus(&ctx.GetDocumentMgr()?, None)?;
        service.state.borrow_mut().pipe.take();
        worker.join().unwrap();
        assert!(service.state.borrow().chinese_mode);
        Ok(())
    })
}

#[test]
fn game_chinese_after_focus() -> Result<()> {
    input_after_focus(false, false)
}

#[test]
fn game_declines_candidates_restores_external_window() -> Result<()> {
    input_after_focus(true, false)
}

#[test]
fn game_shift_ends_candidate_session() -> Result<()> {
    input_after_focus(false, true)
}

#[test]
fn backspace_repeat_pauses_after_clearing_composition() -> Result<()> {
    // 隔离当前测试线程键盘状态，避免宿主/外部 Ctrl/Alt/CapsLock 状态导致 OnTestKeyDown 误放行。
    unsafe {
        windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState(&[0; 256])?;
    }
    let tip = TongjiaTextService::create();
    let service = tip.cast_object_ref::<TongjiaTextService>()?;
    let keys: ITfKeyEventSink = tip.cast()?;
    let repeat_lparam = LPARAM(1isize << 30);
    let fresh_lparam = LPARAM(0);

    // 模拟长按退格刚刚把预编辑删空（非组词态 + suppress_back_repeat = true）
    {
        let mut st = service.state.borrow_mut();
        st.is_composing = false;
        st.deferred_mode = false;
        st.in_password_field = false;
        st.suppress_back_repeat = true;
    }
    unsafe {
        // 自动重复的 Backspace 应被拦截，防止惯性误删已上屏正文
        assert!(keys.OnTestKeyDown(None, WPARAM(0x08), repeat_lparam)?.as_bool());
        assert!(service.state.borrow().suppress_back_repeat);

        // 松开 Backspace 后立即解除抑制，下一次主动按退格直通宿主删正文
        assert!(!keys.OnTestKeyUp(None, WPARAM(0x08), LPARAM(0))?.as_bool());
        assert!(!service.state.borrow().suppress_back_repeat);
        assert!(!keys.OnTestKeyDown(None, WPARAM(0x08), fresh_lparam)?.as_bool());

        // 即使漏收 KeyUp，下一次非重复的全新按下也能自动解锁并直通
        service.state.borrow_mut().suppress_back_repeat = true;
        assert!(!keys.OnTestKeyDown(None, WPARAM(0x08), fresh_lparam)?.as_bool());
        assert!(!service.state.borrow().suppress_back_repeat);
    }
    Ok(())
}

fn stalled_typing(lose_focus: bool, stall_at: usize, burst: &[u8]) -> Result<()> {
    use std::time::{Duration, Instant};
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, WM_TIMER};
    with_game(|chat, tm, ctx, tid| unsafe {
        let name = format!(r"\\.\pipe\tj-delay-{}-{stall_at}-{lose_focus}", std::process::id());
        let h = tj_ipc::create_server_pipe(&name).unwrap() as usize;
        let worker = std::thread::spawn(move || {
            let pipe = h as *mut std::ffi::c_void;
            tj_ipc::accept_client(pipe).unwrap();
            let mut seen = String::new();
            while let Ok(req) = tj_ipc::read_frame::<IpcRequest>(pipe) {
                let mut reply = IpcResponse {
                    kind: OutcomeKind::Consumed, chinese_mode: true, ..Default::default()
                };
                if matches!(req, IpcRequest::HandleSpecial { action: tj_ipc::SpecialAction::Backspace, .. }) {
                    seen.pop();
                    reply.is_composing = !seen.is_empty();
                    reply.preedit = seen.clone();
                } else if let IpcRequest::HandleCharFast { ch, .. } = req {
                    seen.push(ch);
                    if seen.len() == stall_at { std::thread::sleep(Duration::from_millis(240)); }
                    if ch == ' ' {
                        reply.kind = OutcomeKind::Commit;
                        reply.commit_text = Some("一般般".to_owned());
                    } else {
                        reply.is_composing = true;
                        reply.preedit = seen.clone();
                        reply.candidate_count = 1;
                        reply.candidates = vec!["一般般".to_owned()];
                    }
                }
                if tj_ipc::write_frame(pipe, &reply).is_err() { break }
            }
            tj_ipc::close_server_pipe(pipe);
            seen
        });

        tm.SetFocus(&ctx.GetDocumentMgr()?)?;
        let tip = TongjiaTextService::create();
        let service = tip.cast_object_ref::<TongjiaTextService>()?;
        let hwnd = super::create_notify_window(service.state.clone(), service.composition.clone(), true);
        assert_ne!(hwnd, 0);
        {
            let mut st = service.state.borrow_mut();
            st.thread_mgr = Some(tm.clone());
            st.client_id = tid;
            st.notify_hwnd = hwnd;
            st.pipe = Some(PipeClient::connect(&name, 500).unwrap());
            st.chinese_mode = true;
        }
        let keys: ITfKeyEventSink = tip.cast()?;
        let start = Instant::now();
        for ch in burst {
            press_key(&keys, ctx, *ch as usize, false)?;
        }
        let elapsed = start.elapsed();
        assert!(elapsed < Duration::from_millis(150), "typing blocked for {elapsed:?}");
        assert!(service.state.borrow().pending_keys.is_some());
        if lose_focus { keys.OnSetFocus(false)?; }
        while service.state.borrow().pending_keys.is_some() && start.elapsed() < Duration::from_secs(2) {
            let mut msg = MSG::default();
            if PeekMessageW(&mut msg, Some(HWND(hwnd as *mut _)), WM_TIMER, WM_TIMER, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let drained = service.state.borrow().pending_keys.is_none();
        service.state.borrow_mut().abandon_keys();
        service.state.borrow_mut().pipe = None;
        service.state.borrow_mut().notify_hwnd = 0;
        super::destroy_notify_window(hwnd);
        let seen = worker.join().unwrap();
        assert!(drained);
        eprintln!("Delayed {stall_at}, burst {elapsed:?}, delivered {seen:?}");
        if lose_focus {
            assert_eq!(seen, "y");
            assert_position(chat, "", 0);
        } else {
            let count = burst.iter().filter(|&&ch| ch == b' ').count();
            assert_eq!(seen, "yibanban ".repeat(count));
            assert_position(chat, &"一般般".repeat(count), (3 * count) as i32);
        }
        Ok(())
    })
}

#[test]
fn slow_input_keeps_fast_letters_and_space_in_order() -> Result<()> {
    for pos in [1, 7, 9] {
        stalled_typing(false, pos, b"YIBANBAN ")?;
    }
    Ok(())
}

#[test]
fn slow_input_does_not_cross_focus() -> Result<()> {
    stalled_typing(true, 1, b"YIBANBAN ")
}

#[test]
fn slow_input_keeps_backspace_and_subsequent_composition() -> Result<()> {
    stalled_typing(false, 7, b"YIBANBX\x08AN YIBANBAN ")
}
