use std::sync::{Arc, Mutex};

use gpui::RenderImage;
use windows::{
    Data::Pdf::{PdfDocument as WindowsPdfDocument, PdfPageRenderOptions},
    Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

/// Windows reports page size in 96-DPI DIPs. 1.5 pixels per DIP matches
/// the Mac viewer's two device pixels per 72-DPI PDF point.
const RENDER_SCALE: f32 = 1.5;
const MAX_RENDER_SIDE: f32 = 4096.0;

/// The Windows PDF renderer keeps its source stream alive for lazy page access.
pub(super) struct PdfDocument {
    document: Mutex<WindowsPdfDocument>,
    _source: InMemoryRandomAccessStream,
    count: usize,
}

struct WinRtApartment;

impl WinRtApartment {
    fn enter() -> Option<Self> {
        // SAFETY: Drop balances the initialization on this same worker thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).ok()? };
        Some(Self)
    }
}

impl Drop for WinRtApartment {
    fn drop(&mut self) {
        // SAFETY: this balances the successful RoInitialize on the same thread.
        unsafe { RoUninitialize() };
    }
}

impl PdfDocument {
    pub(super) fn open(bytes: &[u8]) -> Option<Self> {
        // The WinRT writer accepts a u32 byte count.
        u32::try_from(bytes.len()).ok()?;
        let _apartment = WinRtApartment::enter()?;
        let source = InMemoryRandomAccessStream::new().ok()?;
        let writer = DataWriter::CreateDataWriter(&source).ok()?;
        writer.WriteBytes(bytes).ok()?;
        let stored = writer.StoreAsync().ok()?.join().ok()?;
        if usize::try_from(stored).ok()? != bytes.len() {
            return None;
        }
        writer.FlushAsync().ok()?.join().ok()?;
        writer.DetachStream().ok()?;
        source.Seek(0).ok()?;
        let document = WindowsPdfDocument::LoadFromStreamAsync(&source)
            .ok()?
            .join()
            .ok()?;
        let count = usize::try_from(document.PageCount().ok()?).ok()?;
        (count > 0).then(|| Self {
            document: Mutex::new(document),
            _source: source,
            count,
        })
    }

    pub(super) fn page_count(&self) -> usize {
        self.count
    }

    /// Renders a 1-based page into the same GPUI image format used on Mac.
    pub(super) fn render(&self, page: usize) -> Option<Arc<RenderImage>> {
        let _apartment = WinRtApartment::enter()?;
        let index = u32::try_from(page.checked_sub(1)?).ok()?;
        let document = self.document.lock().ok()?;
        let pdf_page = document.GetPage(index).ok()?;
        let size = pdf_page.Size().ok()?;
        let (width, height) = (size.Width, size.Height);
        if !(width >= 1.0 && height >= 1.0) {
            return None;
        }
        let scale = RENDER_SCALE.min(MAX_RENDER_SIDE / width.max(height));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "Both sides are positive and capped at MAX_RENDER_SIDE."
        )]
        let (pixel_width, pixel_height) = (
            (width * scale).round().max(1.0) as u32,
            (height * scale).round().max(1.0) as u32,
        );
        let options = PdfPageRenderOptions::new().ok()?;
        options.SetDestinationWidth(pixel_width).ok()?;
        options.SetDestinationHeight(pixel_height).ok()?;
        let output = InMemoryRandomAccessStream::new().ok()?;
        pdf_page
            .RenderWithOptionsToStreamAsync(&output, &options)
            .ok()?
            .join()
            .ok()?;
        let length = u32::try_from(output.Size().ok()?).ok()?;
        output.Seek(0).ok()?;
        let reader = DataReader::CreateDataReader(&output).ok()?;
        if reader.LoadAsync(length).ok()?.join().ok()? != length {
            return None;
        }
        let mut encoded = vec![0; usize::try_from(length).ok()?];
        reader.ReadBytes(&mut encoded).ok()?;
        let mut pixels = image::load_from_memory(&encoded).ok()?.into_rgba8();
        if pixels.dimensions() != (pixel_width, pixel_height) {
            // WinRT may apply the monitor's DPI scale after accepting destination dimensions.
            pixels = image::imageops::resize(
                &pixels,
                pixel_width,
                pixel_height,
                image::imageops::FilterType::Triangle,
            );
        }
        // GPUI's Windows polychrome atlas consumes BGRA bytes, like the Mac PDF path.
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        pdf_page.Close().ok()?;
        Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_pdf(count: usize) -> Vec<u8> {
        let kids = (0..count)
            .map(|index| format!("{} 0 R", index + 3))
            .collect::<Vec<_>>()
            .join(" ");
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
        ];
        objects.extend((1..=count).map(|page| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} 300] >>",
                100 * (page + 1)
            )
        }));
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    #[test]
    fn windows_pdf_renders_first_page() {
        assert!(PdfDocument::open(b"not a PDF").is_none());
        let bytes = blank_pdf(3);
        let rendered = PdfDocument::open(&bytes).expect("adapter opened");
        assert_eq!(rendered.page_count(), 3);
        let image = rendered.render(1).expect("page rendered");
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (400, 600));
    }
}
