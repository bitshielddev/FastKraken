use super::Cache;
use std::time::Duration;

fn unseen(cache: &Cache, confirm: Duration) -> usize {
    if !cache.running {
        return 0;
    }
    cache.records.values().filter(|record| {
        record.listed && !record.library && record.attention.counted(confirm) && record.attention.unseen()
    }).count()
}

#[cfg(all(target_os = "macos", not(test)))]
pub(super) fn watch(cx: &mut gpui::App, model: &gpui::Entity<super::Overview>) {
    if crate::acceptance::replaying() {
        return;
    }
    #[cfg(feature = "remote")]
    if crate::serve::active() {
        return;
    }
    let mut shown = 0;
    cx.observe(model, move |model, cx| {
        let model = model.read(cx);
        let count = unseen(&model.cache, model.pace.confirm);
        if shown != count {
            native::set(count);
            shown = count;
        }
    }).detach();
}

#[cfg(all(target_os = "macos", not(test)))]
mod native {
    use std::{ffi::{CString, c_char, c_void}, ptr::null_mut};

    type Object = *mut c_void;

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSApp: Object;
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Object;
        fn sel_registerName(name: *const c_char) -> Object;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> Object;
        fn objc_autoreleasePoolPop(pool: Object);
    }

    pub(super) fn set(count: usize) {
        // The model observer runs on the AppKit thread after GPUI starts the app.
        unsafe {
            let app = NSApp;
            if app.is_null() {
                return;
            }
            let pool = objc_autoreleasePoolPush();
            let send: unsafe extern "C" fn(Object, Object) -> Object = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let tile = send(app, sel_registerName(c"dockTile".as_ptr()));
            let label = if count == 0 {
                null_mut()
            } else {
                let digits = CString::new(count.to_string()).expect("decimal count has no NUL");
                let make_string: unsafe extern "C" fn(Object, Object, *const c_char) -> Object =
                    std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                make_string(objc_getClass(c"NSString".as_ptr()), sel_registerName(c"stringWithUTF8String:".as_ptr()), digits.as_ptr())
            };
            let set_label: unsafe extern "C" fn(Object, Object, Object) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            set_label(tile, sel_registerName(c"setBadgeLabel:".as_ptr()), label);
            objc_autoreleasePoolPop(pool);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::{Condition, Pace, Verdict};
    use std::{path::PathBuf, time::Instant};

    #[test]
    fn the_dock_counts_each_unseen_confirmed_collection_need_once() {
        let now = Instant::now();
        let pace = Pace::default();
        let paths = ["conflict", "sign-in", "seen", "muted", "pending", "changed", "library"].map(PathBuf::from);
        let [conflict, sign_in, seen, muted, pending, changed, library] = &paths;
        let mut listed = paths.to_vec();
        listed.insert(0, conflict.clone());
        let mut cache = Cache::default();
        cache.show(now, &pace);
        cache.list(listed, paths.len(), now, &pace);

        let conflict_verdict = Verdict::new(Condition::Conflicted, "Conflict");
        for path in [conflict, seen, muted, pending, library] {
            let attention = &mut cache.records.get_mut(path).unwrap().attention;
            attention.observe(Some(&conflict_verdict), now);
            if path != pending {
                attention.observe(Some(&conflict_verdict), now + pace.confirm);
            }
        }
        cache.records.get_mut(seen).unwrap().attention.look();
        cache.records.get_mut(muted).unwrap().attention.mute(true);
        cache.records.get_mut(changed).unwrap().attention.observe(Some(&Verdict::new(Condition::Changed, "Changes")), now);
        cache.records.get_mut(sign_in).unwrap().attention.observe(Some(&Verdict::new(Condition::SignIn, "Sign in")), now);
        assert_eq!(unseen(&cache, pace.confirm), 2);
        cache.set_foreground(Some(conflict));
        assert!(!cache.see_foreground(false));
        assert!(cache.see_foreground(true));
        assert_eq!(unseen(&cache, pace.confirm), 1);

        cache.list(vec![sign_in.clone()], 1, now, &pace);
        assert_eq!(unseen(&cache, pace.confirm), 1);
        cache.stop(now);
        assert_eq!(unseen(&cache, pace.confirm), 0);
    }
}
