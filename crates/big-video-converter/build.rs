use std::env;
use std::error::Error;
use std::path::PathBuf;

include!("../media-runtime/build_gresource.rs");

fn main() -> Result<(), Box<dyn Error>> {
    compile_gresource(
        &PathBuf::from(env::var("OUT_DIR")?),
        "video-converter.gresource",
        "resources",
        "resources/resources.gresource.xml",
    )
}
