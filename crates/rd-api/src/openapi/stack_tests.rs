//! `GET /api/v1/openapi.json` needs no sign-in, so the caller's stack may not carry the build.

/// A quarter of what a runtime worker and a test thread get. A debug build put 1.9 MiB of
/// frames on the caller, the 1.1 MiB of `SettingsResponse`'s schema among them.
const CALLER_STACK: usize = 512 * 1024;

#[test]
fn the_document_is_built_without_the_callers_stack() {
    let paths = std::thread::Builder::new()
        .stack_size(CALLER_STACK)
        .spawn(|| {
            let document = crate::openapi_document().expect("document");
            serde_json::to_vec(&document).expect("serialise");
            document.paths.paths.len()
        })
        .expect("a thread")
        .join()
        .expect("the document is built");
    assert!(paths > 100, "{paths} paths");
}
