//! TSF 预编辑显示属性提供器（ITfDisplayAttributeInfo / IEnumTfDisplayAttributeInfo）
//! 为 Windows 11 记事本、Word、Edge 等严格遵循 TSF 规范的宿主提供标准虚线下划线（TF_LS_DOT）。

use crate::guard::{guard_com, guard_com_err, guard_value};
use crate::guids::GUID_TONGJIA_DISPLAY_ATTR_INPUT;
use std::cell::Cell;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_POINTER, S_FALSE};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, IEnumTfDisplayAttributeInfo, IEnumTfDisplayAttributeInfo_Impl,
    ITfCategoryMgr, ITfDisplayAttributeInfo, ITfDisplayAttributeInfo_Impl, TF_ATTR_INPUT,
    TF_CT_NONE, TF_DA_COLOR, TF_DISPLAYATTRIBUTE, TF_LS_DOT,
};
use windows_core::{implement, BOOL, BSTR, GUID, Result};

fn default_input_display_attr() -> TF_DISPLAYATTRIBUTE {
    let none_color = TF_DA_COLOR {
        r#type: TF_CT_NONE,
        ..Default::default()
    };
    TF_DISPLAYATTRIBUTE {
        crText: none_color,
        crBk: none_color,
        lsStyle: TF_LS_DOT,
        fBoldLine: BOOL(0),
        crLine: none_color,
        bAttr: TF_ATTR_INPUT,
    }
}

/// 向 TSF CategoryMgr 注册预编辑显示属性 GUID，返回用于写入 GUID_PROP_ATTRIBUTE 的 TfGuidAtom
pub fn register_input_display_attr_atom() -> u32 {
    unsafe {
        if let Ok(cat_mgr) =
            CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)
        {
            if let Ok(atom) = cat_mgr.RegisterGUID(&GUID_TONGJIA_DISPLAY_ATTR_INPUT) {
                return atom;
            }
        }
    }
    0
}

#[implement(ITfDisplayAttributeInfo)]
pub struct TongjiaInputDisplayAttr {
    attr: Cell<TF_DISPLAYATTRIBUTE>,
}

impl TongjiaInputDisplayAttr {
    pub fn create() -> ITfDisplayAttributeInfo {
        crate::dll_add_ref();
        Self {
            attr: Cell::new(default_input_display_attr()),
        }
        .into()
    }
}

impl Drop for TongjiaInputDisplayAttr {
    fn drop(&mut self) {
        guard_value("TongjiaInputDisplayAttr::drop", (), || {
            crate::dll_release();
        });
    }
}

impl ITfDisplayAttributeInfo_Impl for TongjiaInputDisplayAttr_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        guard_com("ITfDisplayAttributeInfo::GetGUID", GUID_TONGJIA_DISPLAY_ATTR_INPUT, || {
            Ok(GUID_TONGJIA_DISPLAY_ATTR_INPUT)
        })
    }

    fn GetDescription(&self) -> Result<BSTR> {
        guard_com_err("ITfDisplayAttributeInfo::GetDescription", E_FAIL, || {
            Ok(BSTR::from("桐家输入法预编辑下划线"))
        })
    }

    fn GetAttributeInfo(&self, pda: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        guard_com_err("ITfDisplayAttributeInfo::GetAttributeInfo", E_FAIL, || {
            if pda.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe {
                *pda = self.attr.get();
            }
            Ok(())
        })
    }

    fn SetAttributeInfo(&self, pda: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        guard_com_err("ITfDisplayAttributeInfo::SetAttributeInfo", E_FAIL, || {
            if pda.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe {
                self.attr.set(*pda);
            }
            Ok(())
        })
    }

    fn Reset(&self) -> Result<()> {
        guard_com("ITfDisplayAttributeInfo::Reset", (), || {
            self.attr.set(default_input_display_attr());
            Ok(())
        })
    }
}

#[implement(IEnumTfDisplayAttributeInfo)]
pub struct TongjiaEnumDisplayAttr {
    index: Cell<u32>,
}

impl TongjiaEnumDisplayAttr {
    pub fn create(index: u32) -> IEnumTfDisplayAttributeInfo {
        crate::dll_add_ref();
        Self {
            index: Cell::new(index),
        }
        .into()
    }
}

impl Drop for TongjiaEnumDisplayAttr {
    fn drop(&mut self) {
        guard_value("TongjiaEnumDisplayAttr::drop", (), || {
            crate::dll_release();
        });
    }
}

impl IEnumTfDisplayAttributeInfo_Impl for TongjiaEnumDisplayAttr_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        guard_com_err("IEnumTfDisplayAttributeInfo::Clone", E_FAIL, || {
            Ok(TongjiaEnumDisplayAttr::create(self.index.get()))
        })
    }

    fn Next(
        &self,
        ulcount: u32,
        rginfo: *mut Option<ITfDisplayAttributeInfo>,
        pcfetched: *mut u32,
    ) -> Result<()> {
        guard_com_err("IEnumTfDisplayAttributeInfo::Next", E_FAIL, || {
            if rginfo.is_null() {
                return Err(E_POINTER.into());
            }
            let mut fetched = 0u32;
            if ulcount > 0 && self.index.get() == 0 {
                unsafe {
                    *rginfo = Some(TongjiaInputDisplayAttr::create());
                }
                self.index.set(1);
                fetched = 1;
            }
            if !pcfetched.is_null() {
                unsafe {
                    *pcfetched = fetched;
                }
            }
            if fetched == ulcount {
                Ok(())
            } else {
                Err(S_FALSE.into())
            }
        })
    }

    fn Reset(&self) -> Result<()> {
        guard_com("IEnumTfDisplayAttributeInfo::Reset", (), || {
            self.index.set(0);
            Ok(())
        })
    }

    fn Skip(&self, ulcount: u32) -> Result<()> {
        guard_com_err("IEnumTfDisplayAttributeInfo::Skip", E_FAIL, || {
            let cur = self.index.get();
            let next = cur.saturating_add(ulcount).min(1);
            self.index.set(next);
            if cur.saturating_add(ulcount) <= 1 {
                Ok(())
            } else {
                Err(S_FALSE.into())
            }
        })
    }
}
