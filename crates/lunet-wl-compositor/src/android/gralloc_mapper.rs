//! Turn the allocator's layout and the Android image description into the
//! single plane exported to the guest. Vendor queries run in the helper.

use lunet_pc_runtime::host_ahb_export::{HostPoolError, prepare_scanout_layout};
use lunet_pc_runtime::host_export_image::{
    HostExportImage, HostExportImageSpec, HostExportPlane, vk_format_from_fourcc,
};

use super::ahb::AHardwareBufferDesc;
use crate::ahb_blit::RetainedAhb;

pub(super) fn query_host_export_image(
    ahb: &RetainedAhb,
    desc: &AHardwareBufferDesc,
) -> Result<HostExportImage, HostPoolError> {
    let layout = super::gralloc_helper::query_ahb(ahb).map_err(|detail| {
        super::log::warn(&format!(
            "lunet-present: Gralloc4 layout unavailable: {detail}"
        ));
        HostPoolError::ModifierUnknown
    })?;
    let [plane] = layout.planes.as_slice() else {
        return Err(HostPoolError::ExportFailed);
    };
    let vk_format = vk_format_from_fourcc(layout.fourcc).ok_or(HostPoolError::ExportFailed)?;
    let mut image = HostExportImage::try_new(HostExportImageSpec {
        width: desc.width,
        height: desc.height,
        layers: desc.layers,
        drm_fourcc: layout.fourcc,
        modifier: Some(layout.modifier),
        vk_format,
        ahb_format: desc.format,
        usage: desc.usage,
        alloc_size: layout.alloc_size,
        planes: vec![HostExportPlane {
            fd_index: 0,
            offset: plane.offset,
            stride: plane.stride,
            size: plane.size,
        }],
        num_fds: 1,
        has_acquire_sync: false,
    })
    .map_err(|_| HostPoolError::ExportFailed)?;
    prepare_scanout_layout(&mut image)?;
    Ok(image)
}
