//! Narrow LightGBM 4.6 C API. All handles own the library and are dropped on errors.
use crate::{FeatureVector, WIDTH};
use anyhow::{bail, ensure, Result};
use libloading::Library;
use std::{
    ffi::{c_char, c_void, CStr, CString},
    path::Path,
    ptr,
    sync::Arc,
};
type Handle = *mut c_void;
type Str = *const c_char;
const FLOAT32: i32 = 0;
const INT32: i32 = 2;

macro_rules! bindings {
    ($($field:ident : $name:ident ($($ty:ty),*)),* $(,)?) => {
        pub struct Runtime {
            _lib: Library,
            error: unsafe extern "C" fn()-> Str,
            $($field:unsafe extern "C" fn($($ty),*)-> i32,)*
        }
        impl Runtime {
            /// The host supplies an absolute path in its installation, never the log directory.
            pub fn open(path:&Path)->Result<Arc<Self>> {
                ensure!(path.is_absolute(),"expected absolute library path");
                unsafe {
                    #[cfg(windows)]
                    let lib:Library = libloading::os::windows::Library::load_with_flags(path,0x100 | 0x800)?.into();
                    #[cfg(not(windows))]
                    let lib = Library::new(path)?;
                    let runtime = Arc::new(Self {
                        error:*lib.get(b"LGBM_GetLastError\0")?,
                        $($field:*lib.get(concat!(stringify!($name),"\0").as_bytes())?,)*
                        _lib:lib,
                    });
                    // Also cap routines such as LoadModelFromString which take no parameters.
                    runtime.check((runtime.max_threads)(1))?;
                    Ok(runtime)
                }
            }
        }
    }
}

bindings! {
    max_threads:LGBM_SetMaxThreads(i32),
    dataset:LGBM_DatasetCreateFromMat(*const c_void,i32,i32,i32,i32,Str,Handle,*mut Handle),
    field:LGBM_DatasetSetField(Handle,Str,*const c_void,i32,i32),
    free_dataset:LGBM_DatasetFree(Handle),
    create:LGBM_BoosterCreate(Handle,Str,*mut Handle),
    update:LGBM_BoosterUpdateOneIter(Handle,*mut i32),
    predict:LGBM_BoosterPredictForMat(Handle,*const c_void,i32,i32,i32,i32,i32,i32,i32,Str,*mut i64,*mut f64),
    save:LGBM_BoosterSaveModelToString(Handle,i32,i32,i32,i64,*mut i64,*mut c_char),
    load:LGBM_BoosterLoadModelFromString(Str,*mut i32,*mut Handle),
    features:LGBM_BoosterGetNumFeature(Handle,*mut i32),
    classes:LGBM_BoosterGetNumClasses(Handle,*mut i32),
    free:LGBM_BoosterFree(Handle),
}
impl Runtime {
    fn check(&self, code: i32) -> Result<()> {
        if code != 0 {
            let detail = unsafe { CStr::from_ptr((self.error)()) }.to_string_lossy();
            bail!("LightGBM: {detail}");
        }
        Ok(())
    }
    pub(crate) fn fit(
        self: &Arc<Self>,
        rows: &[FeatureVector],
        labels: &[f32],
        groups: &[i32],
        cancel: &dyn Fn() -> bool,
    ) -> Result<String> {
        ensure!(
            !rows.is_empty()
                && rows.len() == labels.len()
                && groups.iter().all(|g| *g >= 2)
                && groups.iter().map(|v| *v as usize).sum::<usize>() == rows.len(),
            "invalid query groups"
        );
        let count = i32::try_from(rows.len())?;
        let mut h = ptr::null_mut();
        let params=c"objective=lambdarank metric=ndcg ndcg_eval_at=1,5 lambdarank_truncation_level=6 num_threads=1 max_bin=63 learning_rate=0.06 num_leaves=7 max_depth=3 min_data_in_leaf=12 lambda_l2=2.0 deterministic=true force_col_wise=true verbosity=-1 seed=42";
        ensure!(!cancel(), "interrupted");
        unsafe {
            self.check((self.dataset)(
                rows.as_ptr().cast(),
                FLOAT32,
                count,
                WIDTH as i32,
                1,
                params.as_ptr(),
                ptr::null_mut(),
                &mut h,
            ))?;
            let _data = Dataset(self, h);
            self.check((self.field)(
                h,
                c"label".as_ptr(),
                labels.as_ptr().cast(),
                count,
                FLOAT32,
            ))?;
            self.check((self.field)(
                h,
                c"group".as_ptr(),
                groups.as_ptr().cast(),
                groups.len() as i32,
                INT32,
            ))?;
            ensure!(!cancel(), "interrupted");
            let mut raw = ptr::null_mut();
            self.check((self.create)(h, params.as_ptr(), &mut raw))?;
            // The training booster must die before the dataset.
            let model = Booster(self.clone(), raw);
            for _ in 0..48 {
                ensure!(!cancel(), "interrupted");
                let mut done = 0;
                self.check((self.update)(model.1, &mut done))?;
                if done != 0 {
                    break;
                }
            }
            let mut len = 0;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                self.check((self.save)(
                    raw,
                    0,
                    -1,
                    0,
                    buf.len() as i64,
                    &mut len,
                    buf.as_mut_ptr().cast(),
                ))?;
                ensure!((1..=4_194_304).contains(&len), "invalid model size");
                if len as usize <= buf.len() {
                    break;
                }
                buf.resize(len as usize, 0);
            }
            Ok(CStr::from_bytes_until_nul(&buf)?.to_str()?.to_owned())
        }
    }
    pub(crate) fn restore(self: &Arc<Self>, text: &str) -> Result<Booster> {
        ensure!(
            text.starts_with("tree\n")
                && text.lines().any(|s| s == "objective=lambdarank")
                && text.contains("\nend of trees"),
            "invalid LightGBM ranking model"
        );
        let text = CString::new(text)?;
        unsafe {
            let (mut h, mut trees) = (ptr::null_mut(), 0);
            self.check((self.load)(text.as_ptr(), &mut trees, &mut h))?;
            let mut model = Booster(self.clone(), h);
            let (mut features, mut classes) = (0, 0);
            self.check((self.features)(h, &mut features))?;
            self.check((self.classes)(h, &mut classes))?;
            ensure!(
                trees > 0 && trees <= 512 && features == WIDTH as i32 && classes == 1,
                "incompatible booster"
            );
            model.predict(&[[0.; WIDTH]])?;
            Ok(model)
        }
    }
}

struct Dataset<'a>(&'a Runtime, Handle);
impl Drop for Dataset<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.0.free_dataset)(self.1);
        }
    }
}
pub(crate) struct Booster(Arc<Runtime>, Handle);
// Exclusive access only. Never share native predictor scratch buffers across threads.
unsafe impl Send for Booster {}
impl Drop for Booster {
    fn drop(&mut self) {
        unsafe {
            (self.0.free)(self.1);
        }
    }
}
impl Booster {
    pub(crate) fn predict(&mut self, rows: &[FeatureVector]) -> Result<Vec<f64>> {
        ensure!(!rows.is_empty(), "empty prediction");
        let mut out = vec![0.; rows.len()];
        let mut n = 0;
        unsafe {
            self.0.check((self.0.predict)(
                self.1,
                rows.as_ptr().cast(),
                FLOAT32,
                i32::try_from(rows.len())?,
                WIDTH as i32,
                1,
                1,
                0,
                -1,
                c"num_threads=1".as_ptr(),
                &mut n,
                out.as_mut_ptr(),
            ))?;
        }
        ensure!(
            n == rows.len() as i64 && out.iter().all(|s| s.is_finite()),
            "invalid predictions"
        );
        Ok(out)
    }
}
