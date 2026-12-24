//! `big-audio-converter-gui`: a thin wrapper over the library crate.

fn main() -> gtk::glib::ExitCode {
    big_audio_converter::run()
}
