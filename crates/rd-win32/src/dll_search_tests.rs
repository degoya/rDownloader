//! The DLL search is narrowed (RD-1590-11): the call may be made twice, and a DLL planted in the
//! current folder is not loaded by its bare name, while the same file by its full path is.

use windows::Win32::Foundation::{ERROR_MOD_NOT_FOUND, FreeLibrary};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::core::HSTRING;

use crate::dll_search::search_system32_only;

#[test]
fn it_is_taken_and_may_be_asked_again() {
    search_system32_only().expect("taken");
    search_system32_only().expect("again");
}

/// `version.dll` is no Known DLL and depends on nothing but the system's own; its copy under a
/// name of this test's lies in the current folder, which the default search order includes.
#[test]
fn a_dll_in_the_current_folder_is_not_loaded_by_its_bare_name() {
    search_system32_only().expect("taken");
    let folder = std::env::temp_dir().join(format!("rd-win32-dll-search-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir(&folder).expect("create the folder");
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let system = std::path::Path::new(&root)
        .join("System32")
        .join("version.dll");
    let name = format!("rd-planted-{}.dll", std::process::id());
    let planted = folder.join(&name);
    std::fs::copy(&system, &planted).expect("plant the copy");
    std::env::set_current_dir(&folder).expect("enter the folder");

    // SAFETY: a NUL-terminated name that outlives the call; a module it returned is freed below.
    let by_name = unsafe { LoadLibraryW(&HSTRING::from(name.as_str())) };
    let error = by_name.expect_err("the planted DLL must not be found by its bare name");
    assert_eq!(error.code(), ERROR_MOD_NOT_FOUND.to_hresult(), "{error}");

    // SAFETY: as above; the full path is searched in no folder.
    let module = unsafe { LoadLibraryW(&HSTRING::from(planted.as_path())) }
        .expect("the same file by its full path loads");
    // SAFETY: `module` was loaded above and is not used after this.
    unsafe { FreeLibrary(module) }.expect("free the module");
    std::env::set_current_dir(std::env::temp_dir()).expect("leave the folder");
    let _ = std::fs::remove_dir_all(&folder);
}
