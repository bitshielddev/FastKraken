#[cfg(target_os = "macos")]
use std::{ffi::{CString, c_char}, sync::OnceLock};

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn fastkraken_check_alerts_available() -> bool;
    fn fastkraken_request_check_alerts();
    fn fastkraken_clear_check_alerts();
    fn fastkraken_post_check_alert(title: *const c_char, body: *const c_char);
}

pub(crate) fn available() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[cfg(feature = "remote")]
        if crate::serve::active() {
            return false;
        }
        static PACKAGED: OnceLock<bool> = OnceLock::new();
        !cfg!(test) && !crate::acceptance::replaying()
            && *PACKAGED.get_or_init(|| unsafe { fastkraken_check_alerts_available() })
    }
    #[cfg(not(target_os = "macos"))]
    false
}

pub(crate) fn request() {
    #[cfg(target_os = "macos")]
    if available() {
        unsafe { fastkraken_request_check_alerts() }
    }
}

pub(crate) fn clear() {
    #[cfg(target_os = "macos")]
    if available() {
        unsafe { fastkraken_clear_check_alerts() }
    }
}

pub(super) fn post(failed: &[(String, String)]) {
    #[cfg(target_os = "macos")]
    if !failed.is_empty() && available() {
        let (title, body) = message(failed);
        if let (Ok(title), Ok(body)) = (CString::new(title), CString::new(body)) {
            unsafe { fastkraken_post_check_alert(title.as_ptr(), body.as_ptr()) }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = failed;
}

#[cfg(any(target_os = "macos", test))]
fn message(failed: &[(String, String)]) -> (String, String) {
    if let [(name, detail)] = failed {
        return (format!("Checks failed in {name}"), detail.clone());
    }
    let title = format!("Checks failed in {} repositories", failed.len());
    let mut names = failed.iter().take(3).map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ");
    if failed.len() > 3 {
        names.push_str(&format!(" and {} more", failed.len() - 3));
    }
    (title, names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_checks_from_one_poll_make_one_alert() {
        assert!(!available());
        let failed = ["Cedar", "Willow", "Oak", "Birch"].map(|name| (name.into(), "1 of 3 checks failed".into()));
        assert_eq!(message(&failed[..1]), ("Checks failed in Cedar".into(), "1 of 3 checks failed".into()));
        assert_eq!(message(&failed), ("Checks failed in 4 repositories".into(), "Cedar, Willow, Oak and 1 more".into()));
    }
}
