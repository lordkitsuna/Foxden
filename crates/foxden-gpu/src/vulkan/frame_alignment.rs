//! Picture size steps: the least common multiples of the block and
//! granule sizes a device codes and reads pictures in.

use vulkanalia::vk;

/// The least common multiple of `a` and `b` (`b` when `a` is 0).
pub(crate) fn least_common_multiple(a: u32, b: u32) -> u32 {
    if a == 0 {
        return b;
    }
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a / x * b
}

/// The steps of the picture sizes an AV1 encoder codes at their own
/// size: whole `coded_picture_alignment` blocks (AV1 cannot crop the
/// rest), read from input in whole `input_granularity` granules.
pub(crate) fn av1(
    coded_picture_alignment: vk::Extent2D,
    input_granularity: vk::Extent2D,
) -> vk::Extent2D {
    let step = |a: u32, b: u32| least_common_multiple(a.max(1), b.max(1));
    vk::Extent2D {
        width: step(coded_picture_alignment.width, input_granularity.width),
        height: step(coded_picture_alignment.height, input_granularity.height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_least_common_multiples() {
        assert_eq!(least_common_multiple(8, 12), 24);
        assert_eq!(least_common_multiple(0, 16), 16);
        let extent = |width, height| vk::Extent2D { width, height };
        assert_eq!(av1(extent(64, 16), extent(0, 0)), extent(64, 16));
        assert_eq!(av1(extent(64, 16), extent(48, 32)), extent(192, 32));
    }
}
