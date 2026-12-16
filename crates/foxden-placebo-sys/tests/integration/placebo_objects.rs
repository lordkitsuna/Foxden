//! P16.2: the bound libplacebo makes and destroys its objects. The GPU
//! parts are skipped without a Vulkan device, unless `FOXDEN_REQUIRE_GPU` is
//! set (the GPU laptop sets it).

use foxden_placebo_sys::PlaceboGpu;
use foxden_placebo_sys::PlaceboLog;

#[test]
fn a_log_needs_no_gpu() {
    // The library version is checked when building (build.rs).
    let log = PlaceboLog::new().expect("a log");
    assert!(!log.as_raw().is_null(), "a handle");
}

#[test]
fn a_renderer_lives_on_a_vulkan_device() {
    let log = PlaceboLog::new().expect("log");
    let gpu = match PlaceboGpu::create(log) {
        Ok(gpu) => gpu,
        Err(error) => {
            assert!(
                std::env::var_os("FOXDEN_REQUIRE_GPU").is_none(),
                "FOXDEN_REQUIRE_GPU is set, but: {error}"
            );
            eprintln!("skipped: {error}");
            return;
        }
    };
    assert!(!gpu.gpu().is_null(), "a pl_gpu");
    assert!(!gpu.renderer().is_null(), "a pl_renderer");
    // `PL_VK_MIN_VERSION` is a macro bindgen cannot evaluate: Vulkan 1.2
    // (major in bits 22-28, minor in 12-21).
    let vulkan_1_2 = (1 << 22) | (2 << 12);
    assert!(
        gpu.api_version() >= vulkan_1_2,
        "at least libplacebo's minimum Vulkan version: {:#x}",
        gpu.api_version()
    );
}
