use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// 只在有模型时运行一个回收线程。预热、实时预览和最终转写共用同一次加载。
/// 调用方在锁内取得模型引用，在锁外执行耗时的推理。
pub(super) struct IdleCache<T> {
    state: Arc<Mutex<Option<(Option<Arc<T>>, Instant)>>>,
    timeout: Duration,
}

impl<T: Send + Sync + 'static> IdleCache<T> {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            state: Arc::default(),
            timeout,
        }
    }

    /// 预览只借用已经就绪的模型，冷启动或切换模型时直接跳过这一帧。
    pub(super) fn try_cached(&self) -> Option<Arc<T>> {
        let mut guard = self.state.try_lock().ok()?;
        let (value, used) = guard.as_mut()?;
        *used = Instant::now();
        value.clone()
    }

    pub(super) fn access<R>(&self, f: impl FnOnce(&mut Option<Arc<T>>) -> R) -> R {
        let mut guard = self.state.lock().unwrap();
        let first = guard.is_none();
        let (models, used) = guard.get_or_insert_with(|| (None, Instant::now()));
        let result = f(models);
        *used = Instant::now();
        if first {
            let weak = Arc::downgrade(&self.state);
            let timeout = self.timeout;
            let worker = thread::Builder::new()
                .name("tj-voice-idle".into())
                .spawn(move || {
                    let mut wait = timeout;
                    loop {
                        thread::sleep(wait);
                        let Some(state) = weak.upgrade() else { return };
                        let Ok(mut guard) = state.lock() else { return };
                        let Some((value, used)) = guard.as_mut() else { return };
                        // 慢推理仍在借用模型时不能移除缓存，否则下一段会加载第二份。
                        if value.as_ref().is_some_and(|m| Arc::strong_count(m) > 1) {
                            *used = Instant::now();
                        }
                        wait = timeout.saturating_sub(used.elapsed());
                        if wait.is_zero() {
                            let expired = guard.take();
                            drop(guard);
                            drop(expired);
                            return;
                        }
                    }
                });
            // 即使线程创建失败，本次调用仍持有可用的模型，后续可重新加载。
            if worker.is_err() {
                *guard = None;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_does_not_wait_for_a_cold_load() {
        let cache = IdleCache::<usize>::new(Duration::from_secs(1));
        assert!(cache.try_cached().is_none());
        cache.access(|slot| {
            assert!(cache.try_cached().is_none());
            *slot = Some(Arc::new(1));
        });
        assert_eq!(*cache.try_cached().unwrap(), 1);
    }

    #[test]
    fn concurrent_loads_share_one_model_and_idle_eviction_releases_it() {
        let cache = IdleCache::<usize>::new(Duration::from_millis(100));
        let get = || cache.access(|m| m.get_or_insert_with(|| Arc::new(42)).clone());
        let active = thread::scope(|scope| {
            let first = scope.spawn(get);
            let second = scope.spawn(get);
            let active = first.join().unwrap();
            assert!(Arc::ptr_eq(&active, &second.join().unwrap()));
            active
        });
        thread::sleep(Duration::from_millis(250));
        assert!(Arc::ptr_eq(&active, &get()));
        let weak = Arc::downgrade(&active);
        drop(active);
        let deadline = Instant::now() + Duration::from_secs(3);
        while weak.strong_count() > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(weak.upgrade().is_none());
        assert_eq!(*get(), 42);
    }
}
