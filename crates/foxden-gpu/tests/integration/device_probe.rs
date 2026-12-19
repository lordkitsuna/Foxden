//! P16.1: the device and its video capabilities, on the GPU of the
//! machine running the tests. Skipped without a Vulkan Video device,
//! unless `FOXDEN_REQUIRE_GPU` is set (the GPU laptop sets it).

use foxden_gpu::CodecDirection;
use foxden_gpu::CodecProfile;
use foxden_gpu::Extent;
use foxden_gpu::GpuCapabilities;
use foxden_gpu::GpuError;
use foxden_gpu::VideoDevice;

/// The capabilities, or `None` (after saying why) when this machine has
/// no Vulkan Video device and none is required.
fn probed() -> Option<GpuCapabilities> {
    match foxden_gpu::probe() {
        Ok(capabilities) => Some(capabilities),
        Err(
            error @ (GpuError::NoLoader(_)
            | GpuError::NoVideoDevice
            | GpuError::VideoSwitchedOff { .. }),
        ) => {
            assert!(
                std::env::var_os("FOXDEN_REQUIRE_GPU").is_none(),
                "FOXDEN_REQUIRE_GPU is set, but: {error}"
            );
            eprintln!("skipped: {error}");
            None
        }
        Err(error) => panic!("probe failed: {error}"),
    }
}

#[test]
fn probe_lists_the_profiles_the_device_decodes() {
    let Some(capabilities) = probed() else {
        return;
    };
    eprintln!("{capabilities}");
    for codec in &capabilities.codecs {
        eprintln!("  {codec}");
    }
    assert!(
        capabilities.decode_queue_family.is_some(),
        "a decode queue: {capabilities:?}"
    );
    let decodes = capabilities
        .codecs
        .iter()
        .filter(|codec| codec.direction == CodecDirection::Decode)
        .count();
    assert!(decodes > 0, "something decodes: {capabilities:?}");
    for codec in &capabilities.codecs {
        assert!(
            codec.fits(codec.min_extent) && codec.fits(codec.max_extent),
            "a sane extent range: {codec:?}"
        );
        assert!(codec.max_reference_slots > 0, "reference slots: {codec:?}");
    }
    if capabilities.encode_queue_family.is_none() {
        assert!(
            capabilities
                .codecs
                .iter()
                .all(|codec| codec.direction == CodecDirection::Decode),
            "no encode queue, no encode profile: {capabilities:?}"
        );
    }
}

#[test]
fn h264_high_1080p_is_what_every_video_gpu_decodes() {
    let Some(capabilities) = probed() else {
        return;
    };
    // Every Mesa and NVIDIA driver with Vulkan Video decodes H.264 High.
    assert!(
        capabilities.supports(
            CodecDirection::Decode,
            CodecProfile::H264High,
            Extent::new(1920, 1080)
        ),
        "{capabilities:?}"
    );
    assert!(
        !capabilities.supports(
            CodecDirection::Encode,
            CodecProfile::Vp9Profile0,
            Extent::new(1920, 1080)
        ),
        "VP9 is never encoded: {capabilities:?}"
    );
}

#[test]
fn the_opened_device_has_the_probed_capabilities() {
    let Some(probed) = probed() else {
        return;
    };
    let device = VideoDevice::open().expect("opens");
    assert_eq!(device.capabilities(), &probed, "the same device");
    assert_eq!(
        device.can_encode(),
        probed.encode_queue_family.is_some(),
        "encode queue"
    );
}
