use std::env::{self, VarError};

fn main() -> Result<(), VarError> {
    // big-media-allocator replaces the C allocator for the whole process;
    // export it so libraries opened later with dlopen (GPU drivers, GIO modules)
    // bind to it instead of glibc's.
    for symbol in env::var("DEP_BIG_MEDIA_ALLOCATOR_ALLOCATOR_SYMBOLS")?.split(',') {
        println!("cargo::rustc-link-arg-bins=-Wl,--export-dynamic-symbol={symbol}");
    }
    Ok(())
}
