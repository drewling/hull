use std::sync::Arc;

use gpui::RenderImage;

/// Windows uses the system PDF application from the unsupported-file panel.
pub(super) struct PdfDocument;

impl PdfDocument {
    pub(super) fn open(_bytes: &[u8]) -> Option<Self> {
        None
    }

    pub(super) fn page_count(&self) -> usize {
        0
    }

    pub(super) fn render(&self, _page: usize) -> Option<Arc<RenderImage>> {
        None
    }
}
