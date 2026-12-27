// Added by rDownloader (RD-1700-01), see `PATCHES.md`.

/// The system's number for "address family not supported by protocol".
#[cfg(any(target_os = "linux", target_os = "android"))]
const FAMILY_MISSING: i32 = 97;
#[cfg(windows)]
const FAMILY_MISSING: i32 = 10047;
#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
const FAMILY_MISSING: i32 = 47;

/// Whether creating a socket failed because the system does not have that address family at all,
/// as with a Linux kernel started with `ipv6.disable=1`. A port in use, a missing permission and
/// everything else are other errors and stay what they are.
#[must_use]
pub fn address_family_missing(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(FAMILY_MISSING)
}
