//! Builds of steamclient64.dll that we have run ourselves.

use hushwisp_ipc::Trust;

/// (TimeDateStamp, SizeOfImage) from the headers of the mapped image.
const TESTED: &[(u32, u32)] = &[
    (0x6B29_A23C, 0x01CA_6000), // 11.36.18.21
    #[cfg(test)]
    (crate::pe::fake::TESTED_STAMP, crate::pe::fake::SIZE as u32),
];

/// For a build that has passed every check. Anything that changes state (install, cloud, ...)
/// must require `Tested`: a method that keeps its name but takes other parameters is not noticed.
pub(crate) fn trust(build: (u32, u32)) -> Trust {
    if TESTED.contains(&build) {
        Trust::Tested
    } else {
        Trust::Compatible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_numbers_must_match() {
        assert_eq!(trust((0x6B29_A23C, 0x01CA_6000)), Trust::Tested);
        assert_eq!(trust((0x6B29_A23C, 0x01CA_7000)), Trust::Compatible);
        assert_eq!(trust((0x6B29_A23D, 0x01CA_6000)), Trust::Compatible);
    }
}
