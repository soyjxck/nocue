// SPDX-License-Identifier: GPL-3.0-or-later
pub(super) enum Action {
    Shutdown,
}
impl Action {
    pub(super) fn choose(_: Option<crate::desktop::WindowId>) -> Result<Option<Self>, String> {
        Err("Unavailable on Linux".into())
    }
    pub(super) fn label(&self) -> String {
        "Unavailable on Linux".into()
    }
    pub(super) fn explanation(&self) -> String {
        self.label()
    }
    pub(super) fn run(self, _: std::time::Duration) -> Result<String, String> {
        Err(self.label())
    }
}
