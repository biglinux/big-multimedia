//! The clips of the video being edited, in order, and every step back from
//! what is done with them. The marks of the clip that is open are where they
//! are changed, outside. No GTK.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use big_media_convert::{AudioTrack, Cut, Fill, Music, VideoSource};
use big_video_converter::{Edited, Edits, Joined, JoinedClip, Shape, changed_size};

use crate::video::ui::video_shell::cutting::marks::{Marks, Outcome};

/// How long a photo is shown before a person says so, in seconds.
pub(super) const USUAL_SECONDS: f64 = 5.0;
/// Two shapes this near are the same: no border shows between them.
const SLIVER: f64 = 0.02;

/// One file of the video. The same file may be in it more than once.
#[derive(Debug)]
pub(super) struct Clip {
    pub(super) id: u64,
    pub(super) path: PathBuf,
    /// `None` until it was read.
    pub(super) source: Option<Arc<VideoSource>>,
    /// As it came, until it is open for the first time.
    edits: Edits,
    marks: Option<Marks>,
}

impl Clip {
    pub(super) fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        name.to_string_lossy().into_owned()
    }

    /// None until its file was read.
    pub(super) fn sounds(&self) -> Vec<AudioTrack> {
        let source = self.source.as_ref();
        source.map_or_default(|source| source.sounds())
    }
}

/// Where a clip is in the video, and how it is shown there.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    clip: usize,
    /// How long it is shown, for a photo.
    seconds: f64,
    fill: Fill,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Arrangement {
    places: Vec<Place>,
    /// `None` keeps that of the only clip.
    shape: Option<Shape>,
    /// A person chose it.
    is_own_shape: bool,
    /// Heard through all of it.
    music: Option<Music>,
}

/// What one step back undoes.
#[derive(Debug)]
enum Step {
    /// The last step of the marks of these clips.
    Marks(Vec<usize>),
    /// What was arranged before, or after, this.
    Arrangement(Arrangement),
}

/// The video made. The one of nothing has no clip to ask about.
#[derive(Debug, Default)]
pub(super) struct Film {
    /// With those taken out, which a step back brings again.
    clips: Vec<Clip>,
    now: Arrangement,
    before: Vec<Step>,
    undone: Vec<Step>,
    open: usize,
    /// The marks of the open clip are outside.
    is_out: bool,
    /// The steps of those marks that are in `before`.
    known_steps: usize,
    /// The last step moved the volume of the music, which goes on in it.
    is_music_moving: bool,
}

impl Film {
    /// The film that `video` is, its clips named by `ids`.
    pub(super) fn of(video: &Edited, ids: impl Iterator<Item = u64>) -> Self {
        let mut sources = video.sources.iter().cloned();
        let joined = video.joined.as_ref();
        let first = (
            &video.path,
            &video.edits,
            joined.map_or(Fill::Whole, |joined| joined.fill),
        );
        let then = joined.into_iter().flat_map(|joined| &joined.then);
        let then = then.map(|then| (&then.path, &then.edits, then.fill));
        let mut film = Self {
            clips: Vec::new(),
            now: Arrangement {
                places: Vec::new(),
                shape: joined.map(|joined| joined.shape),
                is_own_shape: joined.is_some_and(|joined| joined.then.is_empty()),
                music: video.music.clone(),
            },
            before: Vec::new(),
            undone: Vec::new(),
            open: 0,
            is_out: false,
            known_steps: 0,
            is_music_moving: false,
        };
        for ((path, edits, fill), id) in std::iter::once(first).chain(then).zip(ids) {
            film.now.places.push(Place {
                clip: film.clips.len(),
                seconds: USUAL_SECONDS,
                fill,
            });
            film.clips.push(Clip {
                id,
                path: path.clone(),
                source: None,
                edits: edits.clone(),
                marks: None,
            });
            if let Some(source) = sources.next() {
                film.read(id, source);
            }
        }
        film
    }

    /// How many clips there are.
    pub(super) fn len(&self) -> usize {
        self.now.places.len()
    }

    /// Where the open clip is.
    pub(super) fn place(&self) -> usize {
        self.place_of(self.open).unwrap_or(0)
    }

    fn place_of(&self, clip: usize) -> Option<usize> {
        let mut places = self.now.places.iter();
        places.position(|place| place.clip == clip)
    }

    /// The clip at `place`.
    pub(super) fn clip(&self, place: usize) -> &Clip {
        &self.clips[self.now.places[place].clip]
    }

    /// Where the clip `id` is.
    pub(super) fn find(&self, id: u64) -> Option<usize> {
        self.clips().position(|clip| clip.id == id)
    }

    /// The file `id`, in the film or expected to be.
    pub(super) fn expected(&self, id: u64) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    /// The name of the file at `place`.
    pub(super) fn name(&self, place: usize) -> String {
        self.clip(place).name()
    }

    /// That without what tells the kind of file.
    pub(super) fn short_name(&self, place: usize) -> String {
        let path = &self.clip(place).path;
        let stem = path.file_stem().unwrap_or(path.as_os_str());
        stem.to_string_lossy().into_owned()
    }

    /// The clip that is open.
    pub(super) fn open(&self) -> &Clip {
        &self.clips[self.open]
    }

    pub(super) fn clips(&self) -> impl Iterator<Item = &Clip> {
        self.now.places.iter().map(|place| &self.clips[place.clip])
    }

    pub(super) fn is_photo(&self, place: usize) -> bool {
        let place = self.now.places.get(place);
        let source = place.and_then(|place| self.clips[place.clip].source.as_ref());
        source.is_some_and(|source| source.is_photo())
    }

    pub(super) fn fill(&self, place: usize) -> Fill {
        self.now.places[place].fill
    }

    /// Take what was read of the clip `id`. Returns whether it is one of these.
    pub(super) fn read(&mut self, id: u64, source: Arc<VideoSource>) -> bool {
        let Some(index) = self.clips.iter().position(|clip| clip.id == id) else {
            return false;
        };
        let clip = &mut self.clips[index];
        if source.is_photo() && !clip.edits.cuts.is_empty() {
            let seconds = clip.edits.cuts.iter().map(|cut| cut.stop - cut.start);
            let seconds = seconds.sum();
            clip.edits.cuts.clear();
            for place in &mut self.now.places {
                if place.clip == index {
                    place.seconds = seconds;
                }
            }
        }
        clip.source = Some(source);
        true
    }

    /// Open the clip at `place`; `marks` are those of the clip open until now.
    pub(super) fn turn_to(&mut self, place: usize, marks: &mut Marks) {
        if self.is_out {
            self.notice(marks);
            marks.end_step();
            self.clips[self.open].marks = Some(std::mem::take(marks));
            self.is_out = false;
        }
        self.open = self.now.places[place].clip;
    }

    /// The marks of the open clip, which lasts `duration` seconds. They are
    /// changed outside from here on.
    pub(super) fn take_marks(&mut self, duration: f64) -> Marks {
        let clip = &mut self.clips[self.open];
        let mut marks = clip
            .marks
            .take()
            .unwrap_or_else(|| Marks::of(clip.edits.clone(), duration));
        marks.set_duration(duration);
        self.is_out = true;
        self.known_steps = marks.steps();
        marks
    }

    /// The marks of `clip`, where it was open before; `out` are those outside.
    fn marks<'a>(&'a self, clip: usize, out: &'a Marks) -> Option<&'a Marks> {
        if self.is_out && clip == self.open {
            return Some(out);
        }
        self.clips[clip].marks.as_ref()
    }

    /// What is changed in the clip at `place`.
    pub(super) fn edits(&self, place: usize, out: &Marks) -> Edits {
        let clip = self.now.places[place].clip;
        self.marks(clip, out)
            .map_or_else(|| self.clips[clip].edits.clone(), Marks::edits)
    }

    /// How long the clip at `place` is shown; nothing where its marks leave
    /// nothing or its length is not known.
    pub(super) fn seconds(&self, place: usize, out: &Marks) -> f64 {
        let Place { clip, seconds, .. } = self.now.places[place];
        if self.is_photo(place) {
            return seconds;
        }
        self.left(clip, out).map_or(0.0, |left| left.seconds())
    }

    /// What is left of the video at `place`; `None` for a photo, and where
    /// nothing is left or its length is not known.
    pub(super) fn left_of(&self, place: usize, out: &Marks) -> Option<Outcome> {
        let clip = self.now.places[place].clip;
        let left = (!self.is_photo(place)).then(|| self.left(clip, out));
        left.flatten()
    }

    fn left(&self, clip: usize, out: &Marks) -> Option<Outcome> {
        if let Some(marks) = self.marks(clip, out) {
            return marks.left();
        }
        let clip = &self.clips[clip];
        let cuts = &clip.edits.cuts;
        if cuts.is_empty() {
            let source = clip.source.as_ref();
            let seconds = source.and_then(|source| source.seconds())?;
            return Outcome::of(vec![(0.0, seconds)]);
        }
        Outcome::of(cuts.iter().map(|cut| (cut.start, cut.stop)).collect())
    }

    /// The seconds before the clip at `place`; those of all before the one
    /// after the last.
    pub(super) fn seconds_before(&self, place: usize, out: &Marks) -> f64 {
        (0..place).map(|place| self.seconds(place, out)).sum()
    }

    /// The clip shown at `time` of the film, and at which of its seconds.
    pub(super) fn at(&self, time: f64, out: &Marks) -> (usize, f64) {
        let mut left = time.max(0.0);
        let last = self.len() - 1;
        for place in 0..last {
            let seconds = self.seconds(place, out);
            if left < seconds {
                return (place, left);
            }
            left -= seconds;
        }
        (last, left.min(self.seconds(last, out)))
    }

    /// Whether the marks of a clip leave nothing of it.
    pub(super) fn leaves_nothing(&self, place: usize, out: &Marks) -> bool {
        let marks = self.marks(self.now.places[place].clip, out);
        marks.is_some_and(Marks::leave_nothing)
    }

    /// The shape of the picture, unless it is that of the only clip.
    pub(super) fn shape(&self, out: &Marks) -> Option<Shape> {
        let is_joined = self.len() > 1 || self.is_photo(0);
        let of_first = || Some(Shape::of(self.size(0, out)?));
        self.now.shape.or_else(|| of_first().filter(|_| is_joined))
    }

    /// Width and height of the clip at `place` with its changes.
    fn size(&self, place: usize, out: &Marks) -> Option<(u32, u32)> {
        let source = self.clip(place).source.as_ref()?;
        let edits = self.edits(place, out);
        Some(changed_size(source.size(), edits.crop, edits.turn))
    }

    /// Whether the clip at `place` leaves something of the picture empty.
    pub(super) fn has_sides(&self, place: usize, out: &Marks) -> bool {
        let sizes = self.shape(out).zip(self.size(place, out));
        sizes.is_some_and(|(shape, (width, height))| {
            let (across, down) = shape.size(1080);
            let share = f64::from(width * down) / f64::from(height * across);
            share.max(share.recip()) > 1.0 + SLIVER
        })
    }

    /// All of it, once every clip that has to be known was read, without those
    /// whose marks leave nothing; `None` where no other is there.
    pub(super) fn edited(&self, out: &Marks) -> Option<Edited> {
        let mut places = (0..self.len()).filter(|place| !self.leaves_nothing(*place, out));
        let first = places.next()?;
        let places: Vec<_> = places.collect();
        let edits = |place: usize| {
            let mut edits = self.edits(place, out);
            if self.is_photo(place) {
                edits.cuts = vec![Cut {
                    start: 0.0,
                    stop: self.now.places[place].seconds,
                }];
            }
            edits
        };
        let sources: Option<Vec<_>> = std::iter::once(first)
            .chain(places.iter().copied())
            .map(|place| self.clip(place).source.clone())
            .collect();
        let joined = match (&sources, self.shape(out)) {
            (Some(_), Some(shape)) => Some(Joined {
                shape,
                fill: self.fill(first),
                then: places
                    .into_iter()
                    .map(|place| JoinedClip {
                        path: self.clip(place).path.clone(),
                        edits: edits(place),
                        fill: self.fill(place),
                    })
                    .collect(),
            }),
            (None, _) if self.len() > 1 => return None,
            _ => None,
        };
        Some(Edited {
            path: self.clip(first).path.clone(),
            edits: edits(first),
            joined,
            music: self.now.music.clone(),
            sources: sources.unwrap_or_default(),
        })
    }

    /// Know of a file that may be put into the film once it was read.
    pub(super) fn expect(&mut self, id: u64, path: &Path) {
        self.clips.push(Clip {
            id,
            path: path.to_owned(),
            source: None,
            edits: Edits::NONE,
            marks: None,
        });
    }

    /// Put the clips named by `ids`, which were read, after the others. The
    /// first ones are no step to go back.
    pub(super) fn add(&mut self, ids: &[u64], out: &mut Marks) {
        let clips = ids.iter().filter_map(|id| {
            let clip = self.clips.iter().position(|clip| clip.id == *id)?;
            Some(Place {
                clip,
                seconds: USUAL_SECONDS,
                fill: Fill::Whole,
            })
        });
        let places: Vec<_> = clips.collect();
        if self.len() == 0 {
            self.now.places = places;
            return;
        }
        // The others come to the shape the video has already.
        let shape = self.size(0, out).map_or(Shape::Wide, Shape::of);
        self.arrange(out, |now| {
            now.shape = now.shape.or(Some(shape));
            now.places.extend(places);
        });
    }

    /// Take the clip at `place`, never the only one, out. The one open then is
    /// that in its place, which the caller turns to.
    pub(super) fn remove(&mut self, place: usize, out: &mut Marks) {
        self.arrange(out, |now| {
            now.places.remove(place);
            if now.places.len() == 1 && !now.is_own_shape {
                now.shape = None;
            }
        });
    }

    /// Put the clip at `place` where that at `to` is.
    pub(super) fn move_to(&mut self, place: usize, to: usize, out: &mut Marks) {
        self.arrange(out, |now| {
            let moved = now.places.remove(place);
            now.places.insert(to, moved);
        });
    }

    /// Show the photo at `place`, or every one, for `seconds`.
    pub(super) fn show_for(&mut self, seconds: f64, place: Option<usize>, out: &mut Marks) {
        let photos: Vec<_> = (0..self.len())
            .filter(|at| place.is_none_or(|place| place == *at) && self.is_photo(*at))
            .collect();
        self.arrange(out, |now| {
            for place in photos {
                now.places[place].seconds = seconds;
            }
        });
    }

    pub(super) fn set_fill(&mut self, place: usize, fill: Fill, out: &mut Marks) {
        self.arrange(out, |now| now.places[place].fill = fill);
    }

    /// Give the picture this shape; that of the only clip without one.
    pub(super) fn set_shape(&mut self, shape: Option<Shape>, out: &mut Marks) {
        self.arrange(out, |now| {
            now.shape = shape;
            now.is_own_shape = shape.is_some();
        });
    }

    /// Take away what is done to the whole video where it has one clip.
    pub(super) fn leave_alone(&mut self, out: &mut Marks) {
        self.arrange(out, |now| {
            now.shape = None;
            now.is_own_shape = false;
            now.music = None;
        });
    }

    pub(super) fn music(&self) -> Option<&Music> {
        self.now.music.as_ref()
    }

    pub(super) fn set_music(&mut self, music: Option<Music>, out: &mut Marks) {
        self.arrange(out, |now| now.music = music);
    }

    /// Every volume of one move of the slider is one step.
    pub(super) fn set_music_volume(&mut self, volume: f64, out: &mut Marks) {
        self.notice(out);
        if self.is_music_moving {
            if let Some(music) = &mut self.now.music {
                music.volume = volume;
            }
            return;
        }
        self.arrange(out, |now| {
            if let Some(music) = &mut now.music {
                music.volume = volume;
            }
        });
        self.is_music_moving = true;
    }

    /// Make `change`, which is told whether it is given a photo, in every clip
    /// but the open one, as one step.
    pub(super) fn change_all(
        &mut self,
        out: &mut Marks,
        change: impl Fn(&mut Edits, Option<&VideoSource>),
    ) {
        self.notice(out);
        out.end_step();
        self.is_music_moving = false;
        let mut changed = Vec::new();
        for place in 0..self.len() {
            let index = self.now.places[place].clip;
            if index == self.open {
                continue;
            }
            let clip = &mut self.clips[index];
            let marks = clip.marks.get_or_insert_with(|| {
                let source = clip.source.as_ref();
                let duration = source.and_then(|source| source.seconds());
                Marks::of(clip.edits.clone(), duration.unwrap_or(0.0))
            });
            let steps = marks.steps();
            marks.edit(None, |edits| change(edits, clip.source.as_deref()));
            if marks.steps() > steps {
                changed.push(index);
            }
        }
        if !changed.is_empty() {
            self.before.push(Step::Marks(changed));
            self.undone.clear();
        }
    }

    /// Whether `change` leaves every clip but the open one as it is.
    pub(super) fn is_in_all(
        &self,
        out: &Marks,
        change: &dyn Fn(&mut Edits, Option<&VideoSource>),
    ) -> bool {
        (0..self.len()).all(|place| {
            let edits = self.edits(place, out);
            let mut changed = edits.clone();
            let clip = self.now.places[place].clip;
            change(&mut changed, self.clips[clip].source.as_deref());
            clip == self.open || changed == edits
        })
    }

    fn arrange(&mut self, out: &mut Marks, change: impl FnOnce(&mut Arrangement)) {
        self.notice(out);
        out.end_step();
        self.is_music_moving = false;
        let earlier = self.now.clone();
        change(&mut self.now);
        if self.now != earlier {
            self.before.push(Step::Arrangement(earlier));
            self.undone.clear();
        }
    }

    /// Know of the steps that the marks outside took since.
    pub(super) fn notice(&mut self, out: &Marks) {
        let steps = if self.is_out { out.steps() } else { 0 };
        if steps > self.known_steps {
            let new = (self.known_steps..steps).map(|_| Step::Marks(vec![self.open]));
            self.before.extend(new);
            self.undone.clear();
            self.is_music_moving = false;
        }
        self.known_steps = steps;
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// Go a step back. Returns where that shows, if in another clip than the
    /// open one: the caller turns there.
    pub(super) fn undo(&mut self, out: &mut Marks) -> Option<usize> {
        self.notice(out);
        let step = self.before.pop()?;
        let (step, shown) = self.take(step, out, Marks::undo);
        self.undone.push(step);
        shown
    }

    /// Do the last step undone again, as [`Self::undo`] does.
    pub(super) fn redo(&mut self, out: &mut Marks) -> Option<usize> {
        self.notice(out);
        let step = self.undone.pop()?;
        let (step, shown) = self.take(step, out, Marks::redo);
        self.before.push(step);
        shown
    }

    /// Take `step`. Returns the one that leads back, and where it shows.
    fn take(
        &mut self,
        step: Step,
        out: &mut Marks,
        of_marks: fn(&mut Marks),
    ) -> (Step, Option<usize>) {
        self.is_music_moving = false;
        let changed = match step {
            Step::Marks(clips) => {
                for &clip in &clips {
                    if self.is_out && clip == self.open {
                        of_marks(out);
                        self.known_steps = out.steps();
                    } else if let Some(marks) = &mut self.clips[clip].marks {
                        of_marks(marks);
                    }
                }
                let shown = clips.first().filter(|_| !clips.contains(&self.open));
                let shown = shown.and_then(|clip| self.place_of(*clip));
                return (Step::Marks(clips), shown);
            }
            Step::Arrangement(other) => std::mem::replace(&mut self.now, other),
        };
        // One that came back shows, or that in the place of one that left.
        let is_new = |place: &Place| {
            let mut before = changed.places.iter();
            !before.any(|before| before.clip == place.clip)
        };
        let shown = self.now.places.iter().position(is_new).or_else(|| {
            let mut before = changed.places.iter();
            let place = before.position(|before| before.clip == self.open)?;
            let is_gone = self.place_of(self.open).is_none();
            is_gone.then(|| place.min(self.len() - 1))
        });
        (Step::Arrangement(changed), shown)
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use big_media_convert::{Cancel, Turn};

    use super::*;

    /// A film of the files `names`, of which those in JPEG are photos and the
    /// others last two seconds.
    fn film(folder: &Path, names: &[&str]) -> Film {
        let sources: Vec<_> = names
            .iter()
            .map(|name| {
                let path = folder.join(name);
                let (size, seconds) = if name.ends_with("jpg") {
                    ("300x400", "0.04")
                } else {
                    ("320x180", "2")
                };
                let picture = format!("testsrc2=size={size}:rate=25:duration={seconds}");
                let made = Command::new("ffmpeg")
                    .args(["-v", "error", "-y", "-f", "lavfi", "-i", &picture])
                    .args(["-pix_fmt", "yuvj420p"])
                    .arg(&path)
                    .status();
                assert!(made.expect("ffmpeg").success());
                Arc::new(VideoSource::open(&path, &Cancel::default()).expect("a source"))
            })
            .collect();
        let first = Edited {
            path: folder.join(names[0]),
            edits: Edits::NONE,
            joined: None,
            music: None,
            sources: sources[..1].to_vec(),
        };
        let mut film = Film::of(&first, 0..);
        let mut out = film.take_marks(2.0);
        let ids: Vec<_> = (1..names.len() as u64).collect();
        for (&id, source) in ids.iter().zip(&sources[1..]) {
            film.expect(id, &folder.join(names[id as usize]));
            assert!(film.read(id, Arc::clone(source)));
        }
        if !ids.is_empty() {
            film.add(&ids, &mut out);
        }
        film.turn_to(0, &mut out);
        film
    }

    fn names(film: &Film) -> Vec<String> {
        let name = |clip: &Clip| {
            clip.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        film.clips().map(name).collect()
    }

    #[test]
    fn a_film_comes_back_as_it_was_told() {
        let folder = tempfile::tempdir().unwrap();
        let mut film = film(folder.path(), &["a.mp4", "b.jpg", "a.mp4"]);
        let mut out = film.take_marks(2.0);
        out.take_out(
            &[Cut {
                start: 0.5,
                stop: 1.5,
            }],
            &[],
        );
        out.edit(None, |edits| edits.is_mirrored = true);
        film.show_for(3.0, None, &mut out);
        film.set_fill(1, Fill::Covering, &mut out);
        let told = film.edited(&out).unwrap();
        let joined = told.joined.clone().unwrap();
        assert_eq!(joined.shape, Shape::Wide);
        assert_eq!(joined.then[0].fill, Fill::Covering);
        assert_eq!(
            joined.then[0].edits.cuts,
            [Cut {
                start: 0.0,
                stop: 3.0
            }]
        );
        assert_eq!((told.edits.cuts.len(), told.sources.len()), (2, 3));

        let mut again = Film::of(&told, 10..);
        let nothing = Marks::default();
        let once_more = again.edited(&nothing).unwrap();
        assert_eq!(
            (&once_more.edits, &once_more.joined),
            (&told.edits, &told.joined)
        );
        assert_eq!(again.seconds(1, &nothing), 3.0);
        assert!((again.seconds_before(3, &nothing) - 6.0).abs() < 0.01);
        let (place, second) = again.at(4.5, &nothing);
        assert!(place == 2 && (second - 0.5).abs() < 0.01, "{second}");
        let marks = again.take_marks(2.0);
        assert!((again.seconds(0, &marks) - 1.0).abs() < 0.01);
    }

    #[test]
    fn steps_go_back_through_every_clip() {
        let folder = tempfile::tempdir().unwrap();
        let mut film = film(folder.path(), &["a.mp4", "b.mp4", "c.jpg"]);
        let mut out = film.take_marks(2.0);
        out.edit(Some("delay"), |edits| edits.sound_delay = 1.0);
        out.edit(Some("delay"), |edits| edits.sound_delay = 2.0);
        film.turn_to(1, &mut out);
        out = film.take_marks(2.0);
        out.edit(None, |edits| edits.turn = Turn::Right);
        film.move_to(1, 0, &mut out);
        assert_eq!(names(&film), ["b.mp4", "a.mp4", "c.jpg"]);
        assert_eq!(film.place(), 0);
        film.remove(0, &mut out);
        film.turn_to(0, &mut out);
        out = film.take_marks(2.0);
        assert_eq!(names(&film), ["a.mp4", "c.jpg"]);

        // The one that comes back shows.
        assert_eq!(film.undo(&mut out), Some(0));
        film.turn_to(0, &mut out);
        out = film.take_marks(2.0);
        assert_eq!(out.edits().turn, Turn::Right);
        assert_eq!(film.undo(&mut out), None);
        assert_eq!(names(&film), ["a.mp4", "b.mp4", "c.jpg"]);
        assert_eq!(film.undo(&mut out), None);
        assert_eq!(out.edits(), Edits::NONE);
        assert_eq!(film.undo(&mut out), Some(0));
        assert_eq!(film.edits(0, &out), Edits::NONE);
        // That the others were put there is a step too.
        assert!(film.can_undo());
        assert_eq!(film.undo(&mut out), Some(0));
        assert_eq!(
            (names(&film), film.shape(&out)),
            (vec!["a.mp4".into()], None)
        );
        assert!(!film.can_undo());

        let shown = std::iter::from_fn(|| film.can_redo().then(|| film.redo(&mut out)));
        assert_eq!(shown.count(), 5);
        assert_eq!(names(&film), ["a.mp4", "c.jpg"]);
        assert_eq!(film.edits(0, &out).sound_delay, 2.0);
        // A new step ends what could be done again.
        film.undo(&mut out);
        film.set_shape(Some(Shape::Tall), &mut out);
        assert!(!film.can_redo());
    }

    #[test]
    fn a_change_for_all_is_one_step() {
        let folder = tempfile::tempdir().unwrap();
        let mut film = film(folder.path(), &["a.mp4", "b.mp4", "c.jpg"]);
        let mut out = film.take_marks(2.0);
        out.edit(None, |edits| edits.volume = 0.5);
        let from = out.edits();
        let quieter = |edits: &mut Edits, source: Option<&VideoSource>| {
            if !source.is_some_and(VideoSource::is_photo) {
                edits.volume = from.volume;
            }
        };
        assert!(!film.is_in_all(&out, &quieter));
        film.change_all(&mut out, quieter);
        assert!(film.is_in_all(&out, &quieter));
        let volumes = |film: &Film, out: &Marks| [0, 1, 2].map(|at| film.edits(at, out).volume);
        assert_eq!(volumes(&film, &out), [0.5, 0.5, 1.0]);

        // Nothing is left to change, so there is no step more.
        film.change_all(&mut out, quieter);
        film.undo(&mut out);
        assert_eq!(volumes(&film, &out), [0.5, 1.0, 1.0]);
        film.undo(&mut out);
        assert_eq!(volumes(&film, &out), [1.0; 3]);
        film.redo(&mut out);
        film.redo(&mut out);
        assert_eq!(volumes(&film, &out), [0.5, 0.5, 1.0]);
    }

    #[test]
    fn a_shape_is_there_where_it_has_to_be() {
        let folder = tempfile::tempdir().unwrap();
        let photo = film(folder.path(), &["b.jpg"]);
        let nothing = Marks::default();
        assert_eq!(photo.shape(&nothing), Some(Shape::Tall));
        let cuts = photo.edited(&nothing).unwrap().edits.cuts;
        assert_eq!(
            cuts,
            [Cut {
                start: 0.0,
                stop: USUAL_SECONDS
            }]
        );

        let mut film = film(folder.path(), &["a.mp4", "b.jpg"]);
        assert!(!film.has_sides(0, &nothing) && film.has_sides(1, &nothing));
        let mut out = film.take_marks(2.0);
        film.remove(1, &mut out);
        assert_eq!(film.shape(&out), None);
        film.set_shape(Some(Shape::Square), &mut out);
        assert!(film.has_sides(0, &out));
        assert_eq!(
            film.edited(&out).unwrap().joined.unwrap().shape,
            Shape::Square
        );
    }

    #[test]
    fn a_clip_without_anything_left_is_left_out() {
        let folder = tempfile::tempdir().unwrap();
        let mut film = film(folder.path(), &["a.mp4", "b.mp4"]);
        let mut out = film.take_marks(2.0);
        out.take_out(
            &[Cut {
                start: 0.0,
                stop: 2.0,
            }],
            &[],
        );
        film.turn_to(1, &mut out);
        assert!(film.leaves_nothing(0, &out) && !film.leaves_nothing(1, &out));
        let edited = film.edited(&out).unwrap();
        assert_eq!(edited.path, folder.path().join("b.mp4"));
        let joined = edited.joined.expect("the shape of the film");
        assert!(joined.then.is_empty() && edited.sources.len() == 1);

        film.remove(1, &mut out);
        assert!(film.edited(&out).is_none(), "nothing else is there");
    }
}
