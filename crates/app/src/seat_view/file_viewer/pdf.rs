use std::sync::Arc;

use gpui::RenderImage;
use objc2_core_foundation::{CFData, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGPDFBox, CGPDFDocument, CGPDFPage,
};

/// Device pixels per PDF point, enough for a Retina display.
const RENDER_SCALE: f64 = 2.0;
/// Longest rendered side in pixels, so a poster-sized page stays a few megabytes.
const MAX_RENDER_SIDE: f64 = 4096.0;

pub(super) struct RenderedPage {
    pub(super) count: usize,
    pub(super) image: Arc<RenderImage>,
}

/// Renders the 1-based `page` of `bytes` with CoreGraphics, or `None` when the bytes are not a
/// readable PDF (damaged, locked or without that page).
pub(super) fn render_page(bytes: &[u8], page: usize) -> Option<RenderedPage> {
    let data = CFData::from_bytes(bytes);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let document = CGPDFDocument::with_provider(Some(&provider))?;
    if !CGPDFDocument::is_unlocked(Some(&document)) {
        return None;
    }
    let count = CGPDFDocument::number_of_pages(Some(&document));
    let pdf_page = CGPDFDocument::page(Some(&document), page)?;
    let bounds = CGPDFPage::box_rect(Some(&pdf_page), CGPDFBox::CropBox);
    let (width, height) = if CGPDFPage::rotation_angle(Some(&pdf_page)) % 180 == 0 {
        (bounds.size.width, bounds.size.height)
    } else {
        (bounds.size.height, bounds.size.width)
    };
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
        (width * scale).ceil() as usize,
        (height * scale).ceil() as usize,
    );
    let mut pixels = vec![0_u8; pixel_width * pixel_height * 4];
    let color_space = CGColorSpace::new_device_rgb()?;
    // Premultiplied BGRA, the byte order gpui's RenderImage expects.
    let info = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
    // SAFETY: `pixels` holds `pixel_height` rows of `pixel_width * 4` bytes and is not touched
    // again until the context is dropped after drawing.
    let bitmap = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            pixel_width,
            pixel_height,
            8,
            pixel_width * 4,
            Some(&color_space),
            info,
        )
    }?;
    let context = Some(&*bitmap);
    let page_rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height));
    CGContext::set_rgb_fill_color(context, 1.0, 1.0, 1.0, 1.0);
    CGContext::fill_rect(
        context,
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(pixel_width as f64, pixel_height as f64),
        ),
    );
    CGContext::scale_ctm(context, scale, scale);
    CGContext::concat_ctm(
        context,
        CGPDFPage::drawing_transform(Some(&pdf_page), CGPDFBox::CropBox, page_rect, 0, true),
    );
    CGContext::draw_pdf_page(context, Some(&pdf_page));
    drop(bitmap);
    let buffer = image::RgbaImage::from_raw(
        u32::try_from(pixel_width).ok()?,
        u32::try_from(pixel_height).ok()?,
        pixels,
    )?;
    Some(RenderedPage {
        count,
        image: Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
    })
}
