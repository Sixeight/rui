use std::ffi::OsString;
use std::path::PathBuf;

/// Resolve an XDG application directory following the XDG Base Directory
/// Specification: use `xdg_var` when set to a non-empty absolute path,
/// otherwise fall back to `$HOME/<fallback_rel>/rui`.
fn xdg_app_dir_with_env(
    xdg_var: &str,
    fallback_rel: &str,
    env: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    if let Some(value) = env(xdg_var) {
        let base = PathBuf::from(value);
        if base.is_absolute() {
            return Some(base.join("rui"));
        }
    }
    let home = env("HOME").filter(|value| !value.is_empty())?;
    Some(PathBuf::from(home).join(fallback_rel).join("rui"))
}

/// Configuration directory: `$XDG_CONFIG_HOME/rui` or `$HOME/.config/rui`.
pub fn config_dir() -> Option<PathBuf> {
    xdg_app_dir_with_env("XDG_CONFIG_HOME", ".config", |name| std::env::var_os(name))
}

/// Cache directory: `$XDG_CACHE_HOME/rui` or `$HOME/.cache/rui`.
pub fn cache_dir() -> Option<PathBuf> {
    xdg_app_dir_with_env("XDG_CACHE_HOME", ".cache", |name| std::env::var_os(name))
}

/// State directory: `$XDG_STATE_HOME/rui` or `$HOME/.local/state/rui`.
pub fn state_dir() -> Option<PathBuf> {
    xdg_app_dir_with_env("XDG_STATE_HOME", ".local/state", |name| {
        std::env::var_os(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_from<'a>(pairs: &[(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        move |name| map.get(name).map(OsString::from)
    }

    #[test]
    fn xdg_dir_uses_absolute_xdg_env_even_without_home() {
        assert_eq!(
            xdg_app_dir_with_env(
                "XDG_CONFIG_HOME",
                ".config",
                env_from(&[("XDG_CONFIG_HOME", "/etc/xdg-custom")]),
            ),
            Some(PathBuf::from("/etc/xdg-custom/rui"))
        );
        assert_eq!(
            xdg_app_dir_with_env(
                "XDG_CACHE_HOME",
                ".cache",
                env_from(&[("XDG_CACHE_HOME", "/var/cache/custom")]),
            ),
            Some(PathBuf::from("/var/cache/custom/rui"))
        );
        assert_eq!(
            xdg_app_dir_with_env(
                "XDG_STATE_HOME",
                ".local/state",
                env_from(&[("XDG_STATE_HOME", "/var/lib/state")]),
            ),
            Some(PathBuf::from("/var/lib/state/rui"))
        );
    }

    #[test]
    fn xdg_dir_falls_back_to_home_when_xdg_env_is_unset_empty_or_relative() {
        for xdg_value in [None, Some(""), Some("relative/dir")] {
            let pairs: Vec<(&str, &str)> = match xdg_value {
                Some(value) => vec![("HOME", "/home/alice"), ("XDG_CONFIG_HOME", value)],
                None => vec![("HOME", "/home/alice")],
            };
            assert_eq!(
                xdg_app_dir_with_env("XDG_CONFIG_HOME", ".config", env_from(&pairs)),
                Some(PathBuf::from("/home/alice/.config/rui")),
                "xdg_value={xdg_value:?}"
            );
        }

        assert_eq!(
            xdg_app_dir_with_env(
                "XDG_STATE_HOME",
                ".local/state",
                env_from(&[("HOME", "/home/alice")]),
            ),
            Some(PathBuf::from("/home/alice/.local/state/rui"))
        );
    }

    #[test]
    fn xdg_dir_returns_none_when_both_xdg_and_home_are_missing_or_empty() {
        assert_eq!(
            xdg_app_dir_with_env("XDG_CACHE_HOME", ".cache", env_from(&[])),
            None
        );
        assert_eq!(
            xdg_app_dir_with_env(
                "XDG_CACHE_HOME",
                ".cache",
                env_from(&[("HOME", ""), ("XDG_CACHE_HOME", "relative")]),
            ),
            None
        );
    }
}
