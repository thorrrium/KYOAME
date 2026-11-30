pub mod audio;

// Rustdoc can enable debug assertions while linking release dependencies.
#[cfg(all(debug_assertions, not(doctest)))]
#[global_allocator]
static ALLOCATOR: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
