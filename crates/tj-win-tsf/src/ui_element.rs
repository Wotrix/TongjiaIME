//! TSF UI-less 候选列表接口（ITfUIElement + ITfCandidateListUIElement）
//! 当独占全屏或 DirectX/Vulkan 游戏启用 TSF UI-less 模式时：
//! - 游戏通过 ITfUIElementMgr::BeginUIElement 返回 bShow = FALSE 接管候选框绘制；
//! - 本模块把实时候选词与当前高亮索引喂给游戏引擎，同时通知 tj-win-svc 隐藏外置浮窗，
//!   彻底避免全屏游戏闪黑、切回桌面或候选框被遮挡。

use crate::guard::{guard_com, guard_com_err, guard_value};
use crate::guids::GUID_TONGJIA_CANDIDATE_UI_ELEMENT;
use std::cell::RefCell;
use std::rc::Rc;
use tj_ipc::IpcResponse;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG};
use windows::Win32::UI::TextServices::{
    ITfCandidateListUIElement, ITfCandidateListUIElement_Impl, ITfDocumentMgr, ITfThreadMgr,
    ITfUIElement, ITfUIElementMgr, ITfUIElement_Impl, TF_CLUIE_COUNT, TF_CLUIE_CURRENTPAGE,
    TF_CLUIE_DOCUMENTMGR, TF_CLUIE_PAGEINDEX, TF_CLUIE_SELECTION, TF_CLUIE_STRING,
};
use windows_core::{implement, BOOL, BSTR, GUID, Interface, Result};

struct CandidateUiState {
    doc_mgr: Option<ITfDocumentMgr>,
    candidates: Vec<String>,
    selection: usize,
    shown: bool,
    updated_flags: u32,
}

#[implement(ITfCandidateListUIElement, ITfUIElement)]
struct TongjiaCandidateUiElement {
    inner: Rc<RefCell<CandidateUiState>>,
}

impl TongjiaCandidateUiElement {
    fn create(inner: Rc<RefCell<CandidateUiState>>) -> ITfCandidateListUIElement {
        crate::dll_add_ref();
        Self { inner }.into()
    }
}

impl Drop for TongjiaCandidateUiElement {
    fn drop(&mut self) {
        guard_value("TongjiaCandidateUiElement::drop", (), || {
            crate::dll_release();
        });
    }
}

impl ITfUIElement_Impl for TongjiaCandidateUiElement_Impl {
    fn GetDescription(&self) -> Result<BSTR> {
        guard_com_err("ITfUIElement::GetDescription", E_FAIL, || {
            Ok(BSTR::from("桐家输入法候选列表"))
        })
    }

    fn GetGUID(&self) -> Result<GUID> {
        guard_com("ITfUIElement::GetGUID", GUID_TONGJIA_CANDIDATE_UI_ELEMENT, || {
            Ok(GUID_TONGJIA_CANDIDATE_UI_ELEMENT)
        })
    }

    fn Show(&self, bshow: BOOL) -> Result<()> {
        guard_com("ITfUIElement::Show", (), || {
            self.inner.borrow_mut().shown = bshow.as_bool();
            Ok(())
        })
    }

    fn IsShown(&self) -> Result<BOOL> {
        guard_com("ITfUIElement::IsShown", BOOL(0), || {
            Ok(BOOL(if self.inner.borrow().shown { 1 } else { 0 }))
        })
    }
}

impl ITfCandidateListUIElement_Impl for TongjiaCandidateUiElement_Impl {
    fn GetUpdatedFlags(&self) -> Result<u32> {
        guard_com("ITfCandidateListUIElement::GetUpdatedFlags", 0, || {
            Ok(self.inner.borrow().updated_flags)
        })
    }

    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        guard_com_err("ITfCandidateListUIElement::GetDocumentMgr", E_FAIL, || {
            self.inner
                .borrow()
                .doc_mgr
                .clone()
                .ok_or_else(|| E_FAIL.into())
        })
    }

    fn GetCount(&self) -> Result<u32> {
        guard_com("ITfCandidateListUIElement::GetCount", 0, || {
            Ok(self.inner.borrow().candidates.len() as u32)
        })
    }

    fn GetSelection(&self) -> Result<u32> {
        guard_com("ITfCandidateListUIElement::GetSelection", 0, || {
            let st = self.inner.borrow();
            let max_idx = st.candidates.len().saturating_sub(1);
            Ok(st.selection.min(max_idx) as u32)
        })
    }

    fn GetString(&self, uindex: u32) -> Result<BSTR> {
        guard_com_err("ITfCandidateListUIElement::GetString", E_FAIL, || {
            let st = self.inner.borrow();
            let s = st
                .candidates
                .get(uindex as usize)
                .map(String::as_str)
                .ok_or(E_INVALIDARG)?;
            Ok(BSTR::from(s))
        })
    }

    fn GetPageIndex(&self, pindex: *mut u32, usize: u32, pupagecnt: *mut u32) -> Result<()> {
        guard_com_err("ITfCandidateListUIElement::GetPageIndex", E_FAIL, || {
            if pupagecnt.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe {
                *pupagecnt = 1;
                if !pindex.is_null() && usize >= 1 {
                    *pindex = 0;
                }
            }
            Ok(())
        })
    }

    fn SetPageIndex(&self, _pindex: *const u32, _upagecnt: u32) -> Result<()> {
        guard_com("ITfCandidateListUIElement::SetPageIndex", (), || Ok(()))
    }

    fn GetCurrentPage(&self) -> Result<u32> {
        guard_com("ITfCandidateListUIElement::GetCurrentPage", 0, || Ok(0))
    }
}

pub struct UiLessController {
    active_id: Option<u32>,
    host_renders_ui: bool,
    inner: Rc<RefCell<CandidateUiState>>,
    element: Option<ITfUIElement>,
}

impl Default for UiLessController {
    fn default() -> Self {
        Self {
            active_id: None,
            host_renders_ui: false,
            inner: Rc::new(RefCell::new(CandidateUiState {
                doc_mgr: None,
                candidates: Vec::new(),
                selection: 0,
                shown: false,
                updated_flags: 0,
            })),
            element: None,
        }
    }
}

impl UiLessController {
    #[inline]
    pub fn is_ui_less(&self) -> bool {
        self.host_renders_ui
    }

    /// 组词开始时向宿主 ITfUIElementMgr 注册候选元素；
    /// 若宿主返回 bShow == FALSE（即游戏接管绘制），返回 Some(true) 提示外层切换至 UI-less 模式。
    pub fn ensure_started(
        &mut self,
        tm: &ITfThreadMgr,
        doc_mgr: Option<ITfDocumentMgr>,
        page: &IpcResponse,
    ) -> Option<bool> {
        if self.active_id.is_some() {
            return None;
        }
        let Ok(ui_mgr) = tm.cast::<ITfUIElementMgr>() else {
            return None;
        };
        {
            let mut st = self.inner.borrow_mut();
            st.doc_mgr = doc_mgr;
            // BeginUIElement 会同步回调游戏。此时游戏可能立刻枚举当前页。
            st.candidates.clone_from(&page.candidates);
            st.selection = page.selected_index;
            st.shown = true;
            st.updated_flags = TF_CLUIE_DOCUMENTMGR
                | TF_CLUIE_COUNT
                | TF_CLUIE_SELECTION
                | TF_CLUIE_STRING
                | TF_CLUIE_PAGEINDEX
                | TF_CLUIE_CURRENTPAGE;
        }
        let cand_elem: ITfCandidateListUIElement =
            TongjiaCandidateUiElement::create(Rc::clone(&self.inner));
        let Ok(ui_elem) = cand_elem.cast::<ITfUIElement>() else {
            return None;
        };

        let mut bshow = BOOL(1);
        let mut elem_id: u32 = 0;
        let ok = unsafe { ui_mgr.BeginUIElement(&ui_elem, &mut bshow, &mut elem_id).is_ok() };
        if !ok {
            return None;
        }

        let ui_less = !bshow.as_bool();
        self.inner.borrow_mut().shown = bshow.as_bool();
        self.active_id = Some(elem_id);
        self.element = Some(ui_elem);
        if self.host_renders_ui != ui_less {
            self.host_renders_ui = ui_less;
            Some(ui_less)
        } else {
            None
        }
    }

    /// 在 UI-less 模式下把最新候选词列表与高亮项同步给游戏引擎
    pub fn update_candidates(
        &mut self,
        tm: &ITfThreadMgr,
        doc_mgr: Option<ITfDocumentMgr>,
        page: &IpcResponse,
    ) {
        let Some(elem_id) = self.active_id else {
            return;
        };
        if !self.host_renders_ui {
            return;
        }
        {
            let mut st = self.inner.borrow_mut();
            st.doc_mgr = doc_mgr;
            st.candidates.clone_from(&page.candidates);
            st.selection = page.selected_index;
            st.updated_flags = TF_CLUIE_COUNT
                | TF_CLUIE_SELECTION
                | TF_CLUIE_STRING
                | TF_CLUIE_PAGEINDEX
                | TF_CLUIE_CURRENTPAGE;
        }
        if let Ok(ui_mgr) = tm.cast::<ITfUIElementMgr>() {
            unsafe {
                let _ = ui_mgr.UpdateUIElement(elem_id);
            }
        }
    }

    /// 组词结束、失焦或停用时结束 UIElement
    pub fn end(&mut self, tm: Option<&ITfThreadMgr>) -> Option<bool> {
        let was_ui_less = self.host_renders_ui;
        if let Some(elem_id) = self.active_id.take() {
            if let Some(tm_ref) = tm {
                if let Ok(ui_mgr) = tm_ref.cast::<ITfUIElementMgr>() {
                    unsafe {
                        let _ = ui_mgr.EndUIElement(elem_id);
                    }
                }
            }
        }
        self.element = None;
        self.host_renders_ui = false;
        {
            let mut st = self.inner.borrow_mut();
            st.candidates.clear();
            st.selection = 0;
            st.shown = false;
            st.doc_mgr = None;
        }
        if was_ui_less {
            Some(false)
        } else {
            None
        }
    }
}
