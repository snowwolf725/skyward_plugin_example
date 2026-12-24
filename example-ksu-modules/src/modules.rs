//! KernelSU module model: `module.prop` parsing and the marker-file state
//! machine. Kept apart from drawing and host calls so it is unit-testable.

/// Where KernelSU keeps its modules.
pub const MODULES_DIR: &str = "/data/adb/modules";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Module {
    /// Folder name under [`MODULES_DIR`]; also the path component used for
    /// marker files, so it is kept exactly as found on disk.
    pub dir: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// A `disable` marker file sits in the module folder.
    pub disabled: bool,
    /// A `remove` marker file sits in the module folder.
    pub remove: bool,
}

impl Module {
    pub fn marker_path(&self, marker: &str) -> String {
        format!("{MODULES_DIR}/{}/{marker}", self.dir)
    }
    pub fn prop_path(&self) -> String {
        self.marker_path("module.prop")
    }
    /// Status word for the row's right side.
    pub fn status(&self) -> &'static str {
        if self.remove {
            "待移除"
        } else if self.disabled {
            "已禁用"
        } else {
            "已啟用"
        }
    }
}

/// What a button press asks the host to do to a marker file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Create the empty `disable` file.
    Disable,
    /// Delete the `disable` file.
    Enable,
    /// Create the empty `remove` file.
    MarkRemove,
    /// Delete the `remove` file.
    CancelRemove,
}

impl Action {
    pub fn marker(self) -> &'static str {
        match self {
            Action::Disable | Action::Enable => "disable",
            Action::MarkRemove | Action::CancelRemove => "remove",
        }
    }
    /// True when the action creates the marker, false when it deletes it.
    pub fn creates(self) -> bool {
        matches!(self, Action::Disable | Action::MarkRemove)
    }
    /// The toggle action for the enable/disable button in this state.
    pub fn toggle_enabled(m: &Module) -> Action {
        if m.disabled { Action::Enable } else { Action::Disable }
    }
    /// The toggle action for the remove button in this state.
    pub fn toggle_remove(m: &Module) -> Action {
        if m.remove { Action::CancelRemove } else { Action::MarkRemove }
    }
    /// Apply the action to the in-memory state after the host confirms it.
    pub fn apply(self, m: &mut Module) {
        match self {
            Action::Disable => m.disabled = true,
            Action::Enable => m.disabled = false,
            Action::MarkRemove => m.remove = true,
            Action::CancelRemove => m.remove = false,
        }
    }
}

/// Parse a `module.prop` body (`key=value` lines) into `module`.
/// Unknown keys are ignored; a missing name falls back to the folder name.
pub fn parse_prop(module: &mut Module, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match key.trim() {
            "id" => module.id = value.to_string(),
            "name" => module.name = value.to_string(),
            "version" => module.version = value.to_string(),
            "author" => module.author = value.to_string(),
            "description" => module.description = value.to_string(),
            _ => {}
        }
    }
    if module.name.is_empty() {
        module.name = module.dir.clone();
    }
    if module.id.is_empty() {
        module.id = module.dir.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Module {
        let mut m = Module { dir: "zygisksu".into(), ..Default::default() };
        parse_prop(&mut m, b"id=zygisksu\nname=Zygisk Next\nversion=1.5.3 (880)\nauthor=LSPosed Developers\ndescription=Standalone implementation of Zygisk.\nversionCode=880\n");
        m
    }

    #[test]
    fn parses_prop_fields() {
        let m = sample();
        assert_eq!(m.name, "Zygisk Next");
        assert_eq!(m.version, "1.5.3 (880)");
        assert_eq!(m.author, "LSPosed Developers");
        assert_eq!(m.description, "Standalone implementation of Zygisk.");
    }

    #[test]
    fn prop_values_may_contain_equals_and_crlf() {
        let mut m = Module { dir: "x".into(), ..Default::default() };
        parse_prop(&mut m, "name=A=B\r\ndescription=key=value pairs\r\n".as_bytes());
        assert_eq!(m.name, "A=B");
        assert_eq!(m.description, "key=value pairs");
    }

    #[test]
    fn missing_name_falls_back_to_folder() {
        let mut m = Module { dir: "some_mod".into(), ..Default::default() };
        parse_prop(&mut m, b"version=1.0\n");
        assert_eq!(m.name, "some_mod");
        assert_eq!(m.id, "some_mod");
    }

    #[test]
    fn toggle_actions_follow_state() {
        let mut m = sample();
        assert_eq!(Action::toggle_enabled(&m), Action::Disable);
        Action::Disable.apply(&mut m);
        assert!(m.disabled);
        assert_eq!(m.status(), "已禁用");
        assert_eq!(Action::toggle_enabled(&m), Action::Enable);
        Action::Enable.apply(&mut m);
        assert!(!m.disabled);
        assert_eq!(m.status(), "已啟用");
    }

    #[test]
    fn remove_toggle_and_status_priority() {
        let mut m = sample();
        m.disabled = true;
        assert_eq!(Action::toggle_remove(&m), Action::MarkRemove);
        Action::MarkRemove.apply(&mut m);
        assert!(m.remove);
        assert_eq!(m.status(), "待移除");
        assert_eq!(Action::toggle_remove(&m), Action::CancelRemove);
        Action::CancelRemove.apply(&mut m);
        assert!(!m.remove);
        assert_eq!(m.status(), "已禁用");
    }

    #[test]
    fn marker_paths_and_kinds() {
        let m = sample();
        assert_eq!(m.marker_path("disable"), "/data/adb/modules/zygisksu/disable");
        assert_eq!(m.marker_path("remove"), "/data/adb/modules/zygisksu/remove");
        assert!(Action::Disable.creates() && Action::MarkRemove.creates());
        assert!(!Action::Enable.creates() && !Action::CancelRemove.creates());
        assert_eq!(Action::Enable.marker(), "disable");
        assert_eq!(Action::CancelRemove.marker(), "remove");
    }
}
