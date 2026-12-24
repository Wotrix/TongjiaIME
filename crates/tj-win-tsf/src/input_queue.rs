//! Keep one slow reply on its original pipe. Never call TSF from a worker
//! thread, re-send an accepted key or apply a late result to a different edit.
use super::*;
use std::collections::VecDeque;
use std::time::Duration;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED};

pub(super) const TIMER: usize = 0x544a;
const MAX_QUEUED: usize = 128;
const LIMIT: Duration = Duration::from_secs(4);

pub(super) struct Pending {
    tip: ITfTextInputProcessorEx,
    context: ITfContext,
    since: Instant,
    current: Option<char>,
    waiting: VecDeque<(IpcRequest, Option<char>)>,
    notices: VecDeque<u32>,
}

pub(super) fn defer_notice(state: &Rc<RefCell<InnerState>>, msg: u32) -> bool {
    let Ok(mut st) = state.try_borrow_mut() else {
        return false;
    };
    let Some(p) = st.pending_keys.as_mut() else {
        return false;
    };
    if p.notices.len() < MAX_QUEUED {
        p.notices.push_back(msg);
    }
    true
}

fn stop_timer(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            let _ = KillTimer(Some(HWND(hwnd as *mut _)), TIMER);
        }
    }
}

impl InnerState {
    pub(super) fn abandon_keys(&mut self) {
        if self.pending_keys.take().is_some() {
            stop_timer(self.notify_hwnd);
            // This pipe still owns an unread reply. Never use it for a new field.
            self.pipe = None;
            self.pipe_retry_after = None;
            self.is_composing = false;
        }
    }
}

impl TongjiaTextService_Impl {
    pub(super) fn send_key(
        &self,
        ctx: &ITfContext,
        req: IpcRequest,
        key: Option<char>,
    ) -> Option<IpcResponse> {
        let mut st = self.state.borrow_mut();
        if let Some(pending) = st.pending_keys.as_mut() {
            if pending.context == *ctx && pending.waiting.len() < MAX_QUEUED {
                pending.waiting.push_back((req, key));
                return None;
            }
            st.abandon_keys();
            return None;
        }
        // Ordinary Chinese typing only. Keep direct English, games, password
        // fields, shortcuts, and the original launch/reconnect path unchanged.
        let eligible = st.chinese_mode
            && !st.in_password_field
            && !st.reselecting
            && !st.caps_on
            && st.notify_hwnd != 0
            && !is_fullscreen_game_active()
            && (st.is_composing
                || matches!(
                    &req,
                    IpcRequest::HandleCharFast {
                        ch: 'a'..='z',
                        shift_held: false,
                        ..
                    }
                ));
        if !eligible {
            drop(st);
            return self.send_ipc(&req);
        }
        ensure_pipe(&mut st, false);
        let pipe = st.pipe.as_mut()?;
        if let Err(error) = pipe.start_key(&req, 20) {
            st.pipe = None;
            if matches!(
                error,
                IpcError::Win32(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
            ) {
                // Broken before a complete request was written. No reply to replay.
                ensure_pipe(&mut st, false);
                if st.pipe.as_mut()?.start_key(&req, 20).is_err() {
                    st.pipe = None;
                    return None;
                }
            } else {
                return None;
            }
        }
        let result = st.pipe.as_mut()?.poll_key(20);
        match result {
            Ok(Some(reply)) => Some(reply),
            Ok(None) => {
                let hwnd = HWND(st.notify_hwnd as *mut _);
                if unsafe { SetTimer(Some(hwnd), TIMER, 10, None) } == 0 {
                    // Timer allocation failure: finish the original request.
                    let reply = st.pipe.as_mut()?.poll_key(120).ok().flatten();
                    if reply.is_none() {
                        st.pipe = None;
                    }
                    return reply;
                }
                st.pending_keys = Some(Pending {
                    tip: self.to_interface(),
                    context: ctx.clone(),
                    since: Instant::now(),
                    current: key,
                    waiting: VecDeque::new(),
                    notices: VecDeque::new(),
                });
                st.is_composing = true;
                None
            }
            Err(_) => {
                st.pipe = None;
                None
            }
        }
    }

    fn drain_keys(&self) {
        let (ctx, tm) = {
            let Ok(st) = self.state.try_borrow() else {
                return;
            };
            let Some(p) = st.pending_keys.as_ref() else {
                return;
            };
            (p.context.clone(), st.thread_mgr.clone())
        };
        let focused = || unsafe { tm.as_ref()?.GetFocus().ok()?.GetTop().ok() };
        let start = Instant::now();
        loop {
            let same = focused().as_ref() == Some(&ctx);
            let mut st = self.state.borrow_mut();
            let Some(p) = st.pending_keys.as_ref() else {
                return;
            };
            if p.context != ctx {
                return;
            }
            if !same || st.in_password_field || p.since.elapsed() > LIMIT {
                st.abandon_keys();
                return;
            }
            let response = match st.pipe.as_mut().map(|c| c.poll_key(1)) {
                Some(Ok(Some(reply))) => reply,
                Some(Ok(None)) => return,
                _ => {
                    st.abandon_keys();
                    return;
                }
            };
            let mut p = st.pending_keys.take().unwrap();
            let key = p.current;
            let next = p.waiting.pop_front();
            // Skip rendering obsolete intermediate spellings, never a commit.
            let skip = response.kind == OutcomeKind::Consumed
                && response.is_composing
                && matches!(
                    &next,
                    Some((IpcRequest::HandleCharFast { ch: 'a'..='z', .. }, _))
                );
            if next.is_none() {
                stop_timer(st.notify_hwnd);
            }
            drop(st);
            if !skip {
                self.apply_key_response(&ctx, &response, key);
            }
            let Some((req, ch)) = next else {
                if focused().as_ref() == Some(&ctx) {
                    let target = self.state.borrow().notify_hwnd;
                    if target != 0 {
                        for msg in p.notices {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(target as *mut _)),
                                    msg,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                }
                return;
            };
            let same = focused().as_ref() == Some(&ctx);
            let mut st = self.state.borrow_mut();
            if st.pending_keys.is_some() {
                return;
            }
            if !same
                || st.in_password_field
                || st.notify_hwnd == 0
                || !matches!(st.pipe.as_mut().map(|c| c.start_key(&req, 5)), Some(Ok(())))
            {
                stop_timer(st.notify_hwnd);
                st.pipe = None;
                return;
            }
            p.current = ch;
            p.since = Instant::now();
            st.pending_keys = Some(p);
            st.is_composing = true;
            if start.elapsed() >= Duration::from_millis(4) {
                return;
            }
        }
    }
}

pub(super) fn tick(state: &Rc<RefCell<InnerState>>) {
    let tip = state
        .try_borrow()
        .ok()
        .and_then(|s| s.pending_keys.as_ref().map(|p| p.tip.clone()));
    if let Some(tip) = tip {
        if let Ok(service) = tip.cast_object_ref::<TongjiaTextService>() {
            service.drain_keys();
        }
    }
}
