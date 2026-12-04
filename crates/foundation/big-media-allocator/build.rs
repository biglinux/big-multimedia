// SPDX-License-Identifier: MIT
//! Publishes the C allocation functions `src/lib.rs` defines, so an
//! executable's build script reads them as `DEP_BIG_MEDIA_ALLOCATOR_ALLOCATOR_SYMBOLS`
//! and exports each one.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!(
        "cargo::metadata=allocator_symbols=malloc,calloc,realloc,free,posix_memalign,\
         aligned_alloc,memalign,valloc,pvalloc,malloc_usable_size"
    );
}
