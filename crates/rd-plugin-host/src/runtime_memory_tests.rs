//! A plugin's linear memory is held to its limit (RD-1610-03): `StoreLimits::memory_size` with
//! `trap_on_grow_failure`. Written with the move to wasmtime 52, which changed nothing here
//! by its notes; this holds it for the next engine too, beside the table cap in
//! `runtime_tests.rs`.

use super::{PluginLimits, SandboxEngine};

/// A WebAssembly page.
const PAGE: u64 = 64 * 1024;

/// A core module with one memory of one page and no maximum of its own, and `grow(n)`, which
/// runs `memory.grow 0 n` and returns the old size in pages (-1 on a refused grow).
const MEMORY_GROWER: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x06, 0x01, 0x60, 0x01, 0x7f, 0x01, 0x7f, // type: (i32) -> i32
    0x03, 0x02, 0x01, 0x00, // function 0 has type 0
    0x05, 0x03, 0x01, 0x00, 0x01, // memory 0: min 1 page, no max
    0x07, 0x08, 0x01, 0x04, b'g', b'r', b'o', b'w', 0x00, 0x00, // export "grow"
    0x0a, 0x08, 0x01, 0x06, 0x00, // code: one body, no locals
    0x20, 0x00, 0x40, 0x00, 0x0b, // local.get 0, memory.grow 0, end
];

/// The grower on a fresh store with `limits`.
async fn grower(
    limits: PluginLimits,
) -> (
    wasmtime::Store<super::PluginStoreState>,
    wasmtime::TypedFunc<i32, i32>,
) {
    let sandbox = SandboxEngine::new(limits).expect("sandbox");
    let module = wasmtime::Module::new(sandbox.engine(), MEMORY_GROWER).expect("module");
    let mut store = sandbox.create_store(Vec::new()).expect("store");
    let instance = wasmtime::Instance::new_async(&mut store, &module, &[])
        .await
        .expect("instance");
    let grow = instance
        .get_typed_func::<i32, i32>(&mut store, "grow")
        .expect("grow export");
    (store, grow)
}

/// Up to the limit a grow succeeds; one page past it traps instead of taking host memory.
#[tokio::test]
async fn memory_cannot_grow_past_the_plugins_limit() {
    let limits = PluginLimits::default();
    let pages = i32::try_from(limits.memory_bytes / PAGE).expect("pages fit i32");
    let (mut store, grow) = grower(limits).await;

    assert_eq!(
        grow.call_async(&mut store, pages - 1)
            .await
            .expect("grow to the limit"),
        1,
        "the old size, one page"
    );
    assert!(
        grow.call_async(&mut store, 1).await.is_err(),
        "growing past the limit must trap"
    );
}

/// A smaller limit from the manifest is the one that holds, not the default.
#[tokio::test]
async fn a_smaller_limit_is_the_one_that_holds() {
    let limits = PluginLimits {
        memory_bytes: 4 * PAGE,
        ..PluginLimits::default()
    };
    let (mut store, grow) = grower(limits).await;

    assert_eq!(
        grow.call_async(&mut store, 3).await.expect("to four pages"),
        1
    );
    assert!(
        grow.call_async(&mut store, 1).await.is_err(),
        "a fifth page must trap"
    );
}
