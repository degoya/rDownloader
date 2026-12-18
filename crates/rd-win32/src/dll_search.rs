//! Where Windows looks for a DLL that is asked for by its bare name (RD-1590-11).
//!
//! Adapted from rMail's `rm-platform/src/dll_search/sys.rs` (RM-030-006), copied, not shared.

use std::io;

use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};

/// From now on this process loads a DLL asked for by its bare name from `System32` alone: never
/// from the folder the program lies in, the current folder or a `PATH` entry. The linker's
/// `/DEPENDENTLOADFLAG:0x800` (the binaries' `build.rs`) says the same of the DLLs a program is
/// linked against; this covers those it or a dependency loads while it runs, such as
/// `uxtheme.dll` or `shcore.dll`. It holds for this process only, not for a program it starts.
///
/// # Errors
///
/// When Windows refuses the call.
pub fn search_system32_only() -> io::Result<()> {
    // SAFETY: the function takes one number, a documented flag of its own, and no pointer; it
    // touches no memory of ours, only the search path of this process's later LoadLibrary calls.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(io::Error::from)
}
