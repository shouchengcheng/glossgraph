//! Pure GPU descriptor and adapter diagnostics helpers for PDF page RGBA uploads.

/// Pixel format used for rasterized PDF page textures uploaded to `wgpu`.
pub const PDF_PAGE_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Builds a `wgpu::TextureDescriptor` for uploading an RGBA8 PDF page bitmap.
#[must_use]
pub fn build_page_texture_descriptor(
    width: u32,
    height: u32,
    label: &str,
) -> wgpu::TextureDescriptor<'_> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: PDF_PAGE_TEXTURE_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    }
}

/// Returns a concise diagnostic summary of the active `egui_wgpu` adapter, if present.
#[must_use]
pub fn describe_wgpu_adapter(render_state: Option<&egui_wgpu::RenderState>) -> String {
    match render_state {
        Some(state) => {
            let summary = egui_wgpu::adapter_info_summary(&state.adapter.get_info());
            format!("{summary}, target_format: {:?}", state.target_format)
        }
        None => "wgpu adapter unavailable (headless)".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_texture_descriptor_uses_rgba8_srgb_and_expected_usages() {
        let desc = build_page_texture_descriptor(1024, 768, "pdf_page_0");
        assert_eq!(desc.label, Some("pdf_page_0"));
        assert_eq!(desc.size.width, 1024);
        assert_eq!(desc.size.height, 768);
        assert_eq!(desc.size.depth_or_array_layers, 1);
        assert_eq!(desc.mip_level_count, 1);
        assert_eq!(desc.sample_count, 1);
        assert_eq!(desc.dimension, wgpu::TextureDimension::D2);
        assert_eq!(desc.format, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert!(desc.usage.contains(wgpu::TextureUsages::TEXTURE_BINDING));
        assert!(desc.usage.contains(wgpu::TextureUsages::COPY_DST));
        assert!(desc.view_formats.is_empty());

        let zero_clamped = build_page_texture_descriptor(0, 0, "clamped");
        assert_eq!(zero_clamped.size.width, 1);
        assert_eq!(zero_clamped.size.height, 1);
    }

    #[test]
    fn describe_wgpu_adapter_handles_headless_none() {
        let desc = describe_wgpu_adapter(None);
        assert!(desc.contains("headless"));
    }
}
