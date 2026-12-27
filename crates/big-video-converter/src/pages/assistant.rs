//! A preset that an AI assistant writes: what to ask of one, and what to do
//! with its answer.

use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::accessible::relate;
use big_gtk_kit::dialog::Dialog;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_media_convert::FfmpegOptions;
use big_media_convert::names::TARGETS;
use big_media_data::i18n::i18n;
use gtk::{gio, glib};

use crate::controls::line;
use crate::pages::presets::keep;
use crate::pages::{say, told, window_of};
use crate::presets::Listed;

const PROMPT: &str = include_str!("../../presets/assistant.txt");
/// Those a table of a preset may be for.
const ENCODERS: [&str; 5] = ["libx264", "libx265", "libsvtav1", "libvpx-vp9", "prores_ks"];

/// Show the steps over `parent`. `saved` gets the preset once it is kept.
pub fn open(parent: &impl IsA<gtk::Widget>, saved: impl Fn(Listed) + 'static) {
    let view = BigDialogPage::scrolled();
    view.append_description(&i18n(
        "Describe what you need in your own words. The program turns it into a prompt that any online AI assistant understands, with the exact format of a preset. Paste the assistant's answer back here.",
    ));
    let content = view.content();
    content.set_spacing(12);

    let asked = field(content, &i18n("1. What should the preset do?"), 72);
    let example = text(&i18n(
        "Example: “Vertical videos for TikTok, under 50 MB per minute, loud clear voice.”",
    ));
    example.add_css_class("caption");
    content.append(&example);
    let copy = button(&i18n("Copy Prompt"));
    let hint = text(&i18n(
        "Then paste it into ChatGPT, Gemini, Claude, Copilot or any other assistant.",
    ));
    hint.set_hexpand(true);
    content.append(&line(&[copy.upcast_ref(), hint.upcast_ref()]));
    let copied = told();
    content.append(&copied);

    let answer = field(content, &i18n("2. Paste the Assistant's Answer"), 120);
    answer.set_monospace(true);
    let told = told();
    content.append(&told);
    let paste = button(&i18n("Paste From Clipboard"));
    let save = button(&i18n("Save Preset"));
    save.add_css_class("suggested-action");
    save.set_sensitive(false);
    content.append(&line(&[paste.upcast_ref(), save.upcast_ref()]));

    copy.connect_clicked({
        let (asked, copied) = (asked.buffer(), copied.downgrade());
        move |copy| {
            copy.clipboard().set_text(&prompt(&written(&asked)));
            let done = i18n("Prompt copied. Paste it into your AI assistant.");
            say(&copied, &done);
        }
    });
    paste.connect_clicked({
        let (answer, told) = (answer.buffer(), told.downgrade());
        move |paste| {
            let (answer, told) = (answer.clone(), told.clone());
            let read = move |text: Result<Option<glib::GString>, glib::Error>| match text {
                Ok(text) => answer.set_text(&text.unwrap_or_default()),
                Err(error) => say(&told, error.message()),
            };
            paste
                .clipboard()
                .read_text_async(gio::Cancellable::NONE, read);
        }
    });
    answer.buffer().connect_changed({
        let save = save.downgrade();
        move |answer| {
            if let Some(save) = save.upgrade() {
                save.set_sensitive(!written(answer).trim().is_empty());
            }
        }
    });
    let dialog = Dialog::builder(Some(parent))
        .title(i18n("Create a Preset With AI"))
        .content_width(700)
        .content_height(640)
        .child(view.root())
        .build();
    let saved = Rc::new(saved);
    save.connect_clicked({
        let (answer, told) = (answer.buffer(), told.downgrade());
        let dialog = dialog.downgrade();
        move |save| {
            let text = written(&answer);
            if is_prompt(&text) {
                say(
                    &told,
                    &i18n("This is the prompt. Copy the assistant's answer and paste it here."),
                );
                return;
            }
            let (told, dialog, saved) = (told.clone(), dialog.clone(), Rc::clone(&saved));
            let kept = move |kept: Result<Listed, String>| match kept {
                Ok(preset) => {
                    if let Some(dialog) = dialog.upgrade() {
                        dialog.close();
                    }
                    saved(preset);
                }
                Err(problem) => {
                    let refused = i18n("The preset was not saved: {0}");
                    say(&told, &refused.replace("{0}", &problem));
                }
            };
            keep(window_of(save).as_ref(), text.into(), kept);
        }
    });
    dialog.present();
}

fn button(label: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.set_valign(gtk::Align::Center);
    button
}

fn text(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dimmed"])
        .build()
}

/// A field of several lines under `title`.
fn field(content: &gtk::Box, title: &str, height: i32) -> gtk::TextView {
    let field = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    let title = gtk::Label::builder()
        .label(title)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["heading"])
        .mnemonic_widget(&field)
        .build();
    relate(
        &field,
        gtk::AccessibleRelation::LabelledBy,
        &[title.upcast_ref()],
    );
    let scrolled = gtk::ScrolledWindow::builder()
        .min_content_height(height)
        .css_classes(["card"])
        .overflow(gtk::Overflow::Hidden)
        .child(&field)
        .build();
    content.append(&title);
    content.append(&scrolled);
    field
}

fn written(text: &gtk::TextBuffer) -> glib::GString {
    text.text(&text.start_iter(), &text.end_iter(), false)
}

/// Whether `text` was copied for the assistant, not from it: its example is a
/// preset too.
fn is_prompt(text: &str) -> bool {
    let first = PROMPT.lines().next().unwrap_or_default();
    text.trim_start().starts_with(first)
}

/// What asks an assistant for a preset that does what is `asked`, in the
/// person's language.
fn prompt(asked: &str) -> String {
    let languages = glib::language_names();
    let language = languages.iter().find(|name| !name.contains('.'));
    let language = language.map_or("en", |name| if *name == "C" { "en" } else { name });
    let asked = asked.trim();
    let asked = if asked.is_empty() {
        "(the user did not describe it; ask them what the preset is for)"
    } else {
        asked
    };
    PROMPT
        .replace("{language}", language)
        .replace(
            "{options}",
            &FfmpegOptions::names().collect::<Vec<_>>().join(" "),
        )
        .replace("{targets}", &TARGETS.map(|target| target.key).join(" | "))
        .replace("{encoders}", &ENCODERS.join(", "))
        // Last: it may have anything.
        .replace("{request}", asked)
}

#[cfg(test)]
mod tests {
    use big_media_convert::Preset;

    use super::*;

    #[test]
    fn the_prompt_shows_a_preset_that_works() {
        let prompt = prompt("  Small {options} for my phone ");
        assert!(prompt.ends_with("\nSmall {options} for my phone\n"));
        assert_eq!(prompt.matches('{').count(), 1);
        assert!(is_prompt(&prompt));
        let preset = Preset::parse(&prompt).unwrap();
        assert_eq!(preset.target(), Some("telegram"));
        assert_eq!(preset.video.speed.as_deref(), Some("slow"));
    }
}
