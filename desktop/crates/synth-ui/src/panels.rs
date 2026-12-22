//! What the menus ask a native open or save panel for (plan R8, from R5.4 and R7.5). The menus
//! only describe the panel; the app shows it and gives the chosen path back to the menu that
//! asked. Where the app has no native panels, the menus show their typed-path dialogs instead.

use std::path::PathBuf;

/// What the chosen file is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelPurpose {
    OpenProject,
    SaveProject,
    ImportPreset,
    /// The id of the preset to write, as it was when the panel was asked for.
    ExportPreset(String),
}

/// A menu's side of the panels: whether to ask for them, and what it has asked for.
#[derive(Debug, Default)]
pub(crate) struct PanelSlot {
    native: bool,
    request: Option<PanelRequest>,
}

impl PanelSlot {
    pub(crate) fn use_native(&mut self) {
        self.native = true;
    }

    pub(crate) fn is_native(&self) -> bool {
        self.native
    }

    pub(crate) fn ask(&mut self, request: PanelRequest) {
        self.request = Some(request);
    }

    pub(crate) fn take(&mut self) -> Option<PanelRequest> {
        self.request.take()
    }
}

/// A panel a menu wants shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelRequest {
    pub purpose: PanelPurpose,
    /// Where the panel starts.
    pub directory: Option<PathBuf>,
    /// The file name a save panel suggests.
    pub file_name: Option<String>,
}
