//! Files that are read as one.

use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::process::Command;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

/// Files shown one after the other, for FFmpeg's `concat` demuxer.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sequence(Vec<(String, f64)>);

impl Sequence {
    /// Add the file `name`, shown for `seconds`.
    pub(crate) fn add(&mut self, name: String, seconds: f64) {
        self.0.push((name, seconds));
    }

    /// The names of the files.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(name, _)| name.as_str())
    }

    /// The files from the one shown at `time` on, and when that one begins.
    ///
    /// Where FFmpeg has to open a second file to reach a time, it describes the
    /// picture with the start of one's parameter sets and the end of the other's.
    pub(crate) fn since(&self, time: f64) -> (Self, f64) {
        let mut begins = 0.0;
        let mut files = &self.0[..];
        while let [(_, seconds), rest @ ..] = files
            && !rest.is_empty()
            && begins + seconds <= time
        {
            begins += seconds;
            files = rest;
        }
        (Self(files.to_vec()), begins)
    }

    /// Write FFmpeg's list to `path`, in the folder of the files.
    pub(crate) fn write(&self, path: &Path) -> io::Result<()> {
        let mut text = "ffconcat version 1.0\n".to_owned();
        for (name, seconds) in &self.0 {
            let _ = writeln!(text, "file '{name}'\nduration {seconds:.6}");
        }
        std::fs::write(path, text)
    }
}

/// Give `command` as its next input the file of ours at `path`, or the files that
/// a list of ours there names.
///
/// FFmpeg finds the files of a list from its path as from a URL, where a folder
/// with `?` or `#` in its name would end early. So the command runs in the folder
/// of the list and has the name alone.
pub(crate) fn open_own(command: &mut Command, path: &Path) {
    let list = path.extension().filter(|kind| *kind == "ffconcat");
    if let (Some(_), Some(folder), Some(name)) = (list, path.parent(), path.file_name()) {
        command
            .current_dir(folder)
            .args(["-f", "concat"])
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(name);
    } else {
        command.args(LOCAL_INPUT_PROTOCOLS).arg("-i").arg(path);
    }
}
