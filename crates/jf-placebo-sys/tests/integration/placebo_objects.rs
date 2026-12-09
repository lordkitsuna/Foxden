//! P16.2: the bound libplacebo makes and destroys its objects. The GPU
//! parts are skipped without a Vulkan device, unless `JF_REQUIRE_GPU` is
//! set (the GPU laptop sets it).

use jf_placebo_sys::PlaceboLog;
use jf_placebo_sys::PlaceboVulkan;
use jf_placebo_sys::Renderer;

#[test]
fn a_log_needs_no_gpu() {
    // The library version is checked when building (build.rs).
    let log = PlaceboLog::new().expect("a log");
    assert!(!log.as_raw().is_null(), "a handle");
}

#[test]
fn a_renderer_lives_on_a_vulkan_device() {
    let log = PlaceboLog::new().expect("log");
    let vulkan = match PlaceboVulkan::create(&log) {
        Ok(vulkan) => vulkan,
        Err(error) => {
            assert!(
                std::env::var_os("JF_REQUIRE_GPU").is_none(),
                "JF_REQUIRE_GPU is set, but: {error}"
            );
            eprintln!("skipped: {error}");
            return;
        }
    };
    assert!(!vulkan.gpu().is_null(), "a pl_gpu");
    // `PL_VK_MIN_VERSION` is a macro bindgen cannot evaluate: Vulkan 1.2
    // (major in bits 22-28, minor in 12-21).
    let vulkan_1_2 = (1 << 22) | (2 << 12);
    assert!(
        vulkan.api_version() >= vulkan_1_2,
        "at least libplacebo's minimum Vulkan version: {:#x}",
        vulkan.api_version()
    );
    let renderer = Renderer::new(&log, &vulkan).expect("renderer");
    assert!(!renderer.as_raw().is_null(), "a pl_renderer");
}
