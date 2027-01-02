use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};

use crate::protocol::InstallResponse;

pub const BLOCK_FLAVOR: &str = "com.sixeight.rui.review";
pub const PLUGIN_NAME: &str = "rui";
pub const INIT_LUA_TEMPLATE: &str = include_str!("../lua/init.lua");
const WIRE_LINE: &str = "require(\"rui\").setup()";

pub fn default_rex_config_dir() -> Result<PathBuf> {
    if let Ok(path) = std::env::var("REX_CONFIG")
        && !path.trim().is_empty()
        && let Some(parent) = Path::new(&path).parent()
        && !parent.as_os_str().is_empty()
    {
        return Ok(parent.to_path_buf());
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Ok(PathBuf::from(xdg).join("rex"));
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map_err(|_| anyhow!("Could not determine home directory (set --config-dir)"))?;
    Ok(PathBuf::from(home).join(".config").join("rex"))
}

pub fn render_init_lua(binary_path: Option<&Path>) -> String {
    let default_binary = match binary_path {
        Some(path) => {
            serde_json::to_string(&path.display().to_string()).unwrap_or_else(|_| "nil".to_string())
        }
        None => "nil".to_string(),
    };
    INIT_LUA_TEMPLATE.replace("__RUI_DEFAULT_BINARY__", &default_binary)
}

pub fn install_plugin(
    config_dir: &Path,
    binary_path: Option<&Path>,
    wire_root_init: bool,
) -> Result<InstallResponse> {
    let plugin_dir = config_dir.join(PLUGIN_NAME);
    fs::create_dir_all(&plugin_dir)
        .with_context(|| format!("Failed to create {}", plugin_dir.display()))?;

    let init_lua_path = plugin_dir.join("init.lua");
    let legacy_block_lua_path = plugin_dir.join("block.lua");
    fs::write(&init_lua_path, render_init_lua(binary_path))
        .with_context(|| format!("Failed to write {}", init_lua_path.display()))?;
    if legacy_block_lua_path.exists() {
        let _ = fs::remove_file(&legacy_block_lua_path);
    }

    let root_init_lua_path = config_dir.join("init.lua");
    let mut wired_config_init = false;
    if wire_root_init {
        wired_config_init = wire_init_lua(&root_init_lua_path)?;
    }

    let mut next_steps = Vec::new();
    if !wire_root_init {
        next_steps.push(format!(
            "Add `{WIRE_LINE}` to {}",
            root_init_lua_path.display()
        ));
    }
    next_steps.push("Run `rex config reload`".to_string());
    next_steps.push(format!("Open a block with `rex block new {BLOCK_FLAVOR}`"));

    Ok(InstallResponse {
        config_dir: config_dir.display().to_string(),
        init_lua_path: init_lua_path.display().to_string(),
        block_lua_path: String::new(),
        wired_config_init,
        root_init_lua_path: root_init_lua_path.display().to_string(),
        next_steps,
    })
}

fn wire_init_lua(root_init_lua: &Path) -> Result<bool> {
    let existing = if root_init_lua.exists() {
        fs::read_to_string(root_init_lua)
            .with_context(|| format!("Failed to read {}", root_init_lua.display()))?
    } else {
        String::new()
    };

    if existing.contains("require(\"rui\")") || existing.contains("require('rui')") {
        return Ok(false);
    }

    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    if !updated.is_empty() {
        updated.push('\n');
    }
    updated.push_str("-- Rui code review block plugin\n");
    updated.push_str(WIRE_LINE);
    updated.push('\n');

    fs::write(root_init_lua, updated)
        .with_context(|| format!("Failed to write {}", root_init_lua.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_plugin_writes_lua_files_and_wires_init_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let bin = Path::new("/usr/local/bin/rui");

        let first = install_plugin(dir.path(), Some(bin), true).unwrap();
        assert!(first.wired_config_init);
        assert!(Path::new(&first.init_lua_path).is_file());
        assert!(first.block_lua_path.is_empty());

        let init_content = fs::read_to_string(&first.init_lua_path).unwrap();
        assert!(init_content.contains("\"/usr/local/bin/rui\""));
        assert!(!init_content.contains("__RUI_DEFAULT_BINARY__"));

        let root_init = fs::read_to_string(&first.root_init_lua_path).unwrap();
        assert!(root_init.contains(WIRE_LINE));

        let second = install_plugin(dir.path(), Some(bin), true).unwrap();
        assert!(!second.wired_config_init);
        let root_init_after = fs::read_to_string(&second.root_init_lua_path).unwrap();
        assert_eq!(root_init, root_init_after);
    }
}
