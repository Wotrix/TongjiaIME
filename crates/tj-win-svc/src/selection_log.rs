//! Consent and process policy. The only persisted samples are numeric tj_reranker events.
const SENSITIVE_PROCESS_PARTS: &[&str] = &[
    "keepass",
    "1password",
    "bitwarden",
    "enpass",
    "lastpass",
    "dashlane",
    "keeper",
    "bank",
    "alipay",
    "wallet",
    "password",
    "credential",
    "secret",
];

pub(crate) fn is_sensitive_process(exe: &str) -> bool {
    let lower = exe.to_ascii_lowercase();
    SENSITIVE_PROCESS_PARTS
        .iter()
        .any(|part| lower.contains(part))
}

pub(crate) fn allowed(scope: bool, exe: Option<&str>) -> bool {
    scope && exe.is_some_and(|s| !s.trim().is_empty() && !is_sensitive_process(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_still_requires_known_safe_scope_and_process() {
        assert!(!allowed(false, Some("editor.exe")));
        assert!(!allowed(true, None));
        assert!(!allowed(true, Some("KeePassXC.exe")));
        assert!(allowed(true, Some("editor.exe")));
    }
}
