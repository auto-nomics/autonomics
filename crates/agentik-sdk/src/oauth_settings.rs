//! Host-injected values for the provider sign-in settings.
//!
//! The SDK reads its OAuth client settings from environment variables
//! (`GEMINI_OAUTH_CLIENT_ID`, `OPENAI_CALLBACK_ADDR`, …). A host that keeps
//! them in a configuration store injects the resolved values here, ahead
//! of the environment, with [`set`]. Without an injection the environment
//! is read exactly as before.

use std::collections::BTreeMap;
use std::sync::RwLock;

static VALUES: RwLock<Option<BTreeMap<String, String>>> = RwLock::new(None);

/// Inject the value of each named setting (given by its environment
/// variable name). An empty map is the same as no injection. The first
/// injection wins, as with a process-wide setting.
pub fn set(values: BTreeMap<String, String>) {
    if values.is_empty() {
        return;
    }
    *VALUES.write().unwrap_or_else(|e| e.into_inner()) = Some(values);
}

/// Drop an injection (tests).
pub fn clear() {
    *VALUES.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The injected value of the setting named `var`, else its environment
/// variable. Empty values count as unset.
pub fn var(var: &str) -> Option<String> {
    let injected = VALUES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|values| values.get(var))
        .cloned()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    injected.or_else(|| {
        std::env::var(var)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_injected_value_decides_ahead_of_the_environment() {
        clear();
        unsafe { std::env::set_var("AUTONOMICS_TEST_OAUTH_SETTING", "from-env") };
        assert_eq!(
            var("AUTONOMICS_TEST_OAUTH_SETTING").as_deref(),
            Some("from-env")
        );
        set([(
            "AUTONOMICS_TEST_OAUTH_SETTING".to_string(),
            " from-config ".to_string(),
        )]
        .into_iter()
        .collect());
        assert_eq!(
            var("AUTONOMICS_TEST_OAUTH_SETTING").as_deref(),
            Some("from-config")
        );
        assert_eq!(var("AUTONOMICS_TEST_OAUTH_UNSET"), None);
        unsafe { std::env::remove_var("AUTONOMICS_TEST_OAUTH_SETTING") };
        clear();
        assert_eq!(var("AUTONOMICS_TEST_OAUTH_SETTING"), None);
    }

    #[test]
    fn an_empty_injection_leaves_the_environment_in_charge() {
        clear();
        unsafe { std::env::set_var("AUTONOMICS_TEST_OAUTH_SETTING_2", "x") };
        set(
            [("AUTONOMICS_TEST_OAUTH_SETTING_2".to_string(), String::new())]
                .into_iter()
                .collect(),
        );
        assert_eq!(var("AUTONOMICS_TEST_OAUTH_SETTING_2").as_deref(), Some("x"));
        unsafe { std::env::remove_var("AUTONOMICS_TEST_OAUTH_SETTING_2") };
        clear();
    }
}
