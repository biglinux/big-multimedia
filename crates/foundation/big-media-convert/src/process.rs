//! FFmpeg and its helpers as child processes: one, or several with each one's
//! output the next one's input.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::process::CommandExt as _;
use std::panic::resume_unwind;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use big_media_data::i18n::i18n;
use big_os_kit::subprocess::{desktop_only_variables, find_program};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, getpid, getppid, kill_process,
    set_parent_process_death_signal, waitid,
};

use crate::error::{Error, Result};
use crate::news::Step;

/// Bytes of what the children print that an error keeps.
const DIAGNOSTICS_LIMIT: usize = 64 * 1024;
const READ_CHUNK: usize = 64 * 1024;
/// A child that gets no further for this long is stuck, on a network folder
/// that went away for one. Nothing limits a conversion that advances.
const STALL_LIMIT: Limit = Limit::Silence(Duration::from_mins(10));
/// How often the files of silent children are looked at before they are stuck.
const LOOKS: u32 = 10;
/// The priority of what nobody waits for in front of the window: below the
/// programs the person is using.
const BACKGROUND_NICE: i32 = 10;

/// How long a [`run`] can last.
#[derive(Debug, Clone, Copy)]
enum Limit {
    Whole(Duration),
    /// Without getting further.
    Silence(Duration),
}

/// What the commands of a [`run`] printed as diagnostics.
#[derive(Debug, Default)]
pub(crate) struct Printed {
    /// The end of it.
    pub(crate) text: Vec<u8>,
    /// FFmpeg, asked to name the level of each line, told of an error it could
    /// pass over, such as a damaged packet.
    pub(crate) has_errors: bool,
    /// The sound FFmpeg decoded changed its rate, channels or samples.
    pub(crate) changes_format: bool,
}

impl Printed {
    /// Add `line`, with its end.
    fn add(&mut self, line: &[u8]) {
        match level(line) {
            Some((b"error" | b"fatal" | b"panic", _)) => self.has_errors = true,
            Some((b"info", message)) if message.starts_with(b"Reconfiguring filter graph") => {
                self.changes_format = true;
            }
            _ => {}
        }
        self.text.extend_from_slice(line);
        if self.text.len() > 2 * DIAGNOSTICS_LIMIT {
            self.shorten();
        }
    }

    fn shorten(&mut self) {
        let excess = self.text.len().saturating_sub(DIAGNOSTICS_LIMIT);
        self.text.drain(..excess);
    }
}

/// What one child prints, apart from the others': FFmpeg writes a line in
/// pieces, which would mix in one pipe.
struct Diagnostics {
    pipe: ChildStderr,
    is_open: bool,
    /// The start of a line that has not ended.
    line: Vec<u8>,
}

impl Diagnostics {
    fn new(pipe: ChildStderr) -> Self {
        Self {
            pipe,
            is_open: true,
            line: Vec::new(),
        }
    }

    /// Give the lines that end in `data` to `printed`. What FFmpeg writes over
    /// ends in a carriage return.
    fn add(&mut self, data: &[u8], printed: &mut Printed, tell: Tell<'_>) {
        for part in data.split_inclusive(|byte| matches!(byte, b'\n' | b'\r')) {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") || part.ends_with(b"\r") || self.line.len() > DIAGNOSTICS_LIMIT
            {
                self.end_line(printed, tell);
            }
        }
    }

    fn end_line(&mut self, printed: &mut Printed, tell: Tell<'_>) {
        printed.add(&self.line);
        let line = String::from_utf8_lossy(&self.line);
        // Most lines are of this level, which says nothing.
        let line = line.strip_prefix("[info] ").unwrap_or(&line).trim_end();
        if !line.is_empty() {
            tell(Step::Said(line));
        }
        self.line.clear();
    }
}

/// The level FFmpeg names in `line`, and the message. Only what comes before
/// the message counts, since a tag can hold any text.
pub(crate) fn level(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut rest = line;
    loop {
        rest = rest.strip_prefix(b"[")?;
        let end = rest.windows(2).position(|pair| pair == b"] ")?;
        let (name, message) = (&rest[..end], &rest[end + 2..]);
        if !name.windows(3).any(|part| part == b" @ ") {
            return Some((name, message));
        }
        rest = message;
    }
}

/// Told what the work on an entry says and how far it gets.
pub(crate) type Tell<'a> = &'a (dyn Fn(Step<'_>) + Sync);

/// Stops a [`crate::run`] from another thread.
#[derive(Debug, Default)]
pub struct Cancel(Mutex<Running>);

#[derive(Debug, Default)]
struct Running {
    cancelled: bool,
    /// The place in the queue of what is being converted, once one is told.
    entry: Option<usize>,
    /// Entries to leave out.
    skipped: BTreeSet<usize>,
    /// Children not reaped yet, so each PID is still theirs.
    children: Vec<Pid>,
    /// What keeps a program that runs a job of ours at it: it stops when this
    /// closes, after ending its own children.
    leash: Option<ChildStdin>,
    /// Cancelled with this one.
    followers: Vec<Weak<Cancel>>,
}

impl Running {
    /// Whether what is being converted has to end.
    fn is_over(&self) -> bool {
        self.cancelled
            || self
                .entry
                .is_some_and(|entry| self.skipped.contains(&entry))
    }

    /// End the work that runs, here and in the followers.
    fn end_work(&self) {
        for &child in &self.children {
            end(child);
        }
        for follower in self.followers.iter().filter_map(Weak::upgrade) {
            follower.cancel();
        }
    }

    /// Have the program that runs the job leave out `entry` too.
    fn pass_on(&mut self, entry: usize) {
        if let Some(leash) = &mut self.leash
            && let Err(error) = writeln!(leash, "{entry}")
        {
            log::debug!("the converter no longer listens: {error}");
        }
    }
}

impl Cancel {
    /// Stop the run and end its children. It cannot be used again.
    pub fn cancel(&self) {
        let mut running = self.lock();
        running.cancelled = true;
        running.end_work();
        running.leash = None;
    }

    /// Leave out the entry at `entry` of a [`crate::VideoJob`], also when it is
    /// being converted. The others go on.
    pub fn skip(&self, entry: usize) {
        let mut running = self.lock();
        running.skipped.insert(entry);
        if running.entry == Some(entry) {
            running.end_work();
        }
        running.pass_on(entry);
    }

    /// The entry at `entry` is converted from now on.
    pub(crate) fn begin(&self, entry: usize) {
        self.lock().entry = Some(entry);
    }

    /// One that ends with what is being converted, and before it when told.
    pub(crate) fn follower(&self) -> Arc<Self> {
        let follower = Arc::new(Self::default());
        let mut running = self.lock();
        if running.is_over() {
            follower.cancel();
        }
        running.followers.retain(|one| one.strong_count() > 0);
        running.followers.push(Arc::downgrade(&follower));
        follower
    }

    /// Keep `leash` open until [`Self::cancel`], or close it now if that came
    /// first.
    pub(crate) fn hold(&self, leash: ChildStdin) {
        let mut running = self.lock();
        if !running.cancelled {
            running.leash = Some(leash);
            for entry in running.skipped.clone() {
                running.pass_on(entry);
            }
        }
    }

    /// Close what [`Self::hold`] keeps open.
    pub(crate) fn let_go(&self) {
        self.lock().leash = None;
    }

    /// Whether [`Self::cancel`] was called, or [`Self::skip`] for the entry that
    /// is being converted.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.lock().is_over()
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn end(child: Pid) {
    if let Err(error) = kill_process(child, Signal::KILL) {
        log::warn!("cannot stop process {child:?}: {error}");
    }
}

/// Have the kernel end the child of `command` when this program is killed, which
/// leaves it no time to. The kernel goes by the thread that starts the child, so
/// that one has to wait for it.
fn die_with_this_thread(command: &mut Command) {
    let parent = getpid();
    let prepare = move || {
        set_parent_process_death_signal(Some(Signal::KILL))?;
        // Killed before that call, it sends no signal.
        if getppid() != Some(parent) {
            return Err(Errno::SRCH.into());
        }
        Ok(())
    };
    // SAFETY: between `fork` and `exec` it only makes two system calls and
    // takes no lock or memory.
    unsafe { command.pre_exec(prepare) };
}

/// The children of one [`run`], ended and reaped when it returns early.
struct Children<'a> {
    cancel: &'a Cancel,
    nice: Option<i32>,
    started: Vec<Child>,
}

impl Children<'_> {
    fn start(&mut self, mut command: Command) -> Result<()> {
        die_with_this_thread(&mut command);
        // Under the lock, so a cancel either comes first or finds the child.
        let mut running = self.cancel.lock();
        if running.is_over() {
            return Err(Error::Cancelled);
        }
        let child = command.spawn().map_err(|error| {
            let program = command.get_program().to_string_lossy();
            Error::with_details(
                i18n("A program this conversion needs could not be started."),
                format!("{program}: {error}"),
            )
        })?;
        let pid = Pid::from_child(&child);
        running.children.push(pid);
        drop(running);
        if let Some(nice) = self.nice
            && let Err(error) = rustix::process::setpriority_process(Some(pid), nice)
        {
            log::debug!("priority of {pid:?}: {error}");
        }
        self.started.push(child);
        Ok(())
    }

    /// The bytes the children read and wrote until now, in files and pipes.
    fn moved(&self) -> u64 {
        let mut moved = 0;
        for child in &self.started {
            match std::fs::read_to_string(format!("/proc/{}/io", child.id())) {
                Ok(counts) => {
                    let counts = counts.lines().filter_map(|line| line.split_once(": "));
                    moved += counts
                        .filter(|(name, _)| matches!(*name, "rchar" | "wchar"))
                        .filter_map(|(_, bytes)| bytes.parse::<u64>().ok())
                        .sum::<u64>();
                }
                Err(error) => log::debug!("bytes of a child: {error}"),
            }
        }
        moved
    }

    /// Wait for every child; whether all of them succeeded.
    fn reap(&mut self) -> Result<bool> {
        let ended: Vec<_> = self
            .started
            .drain(..)
            .map(|child| reap(child, self.cancel))
            .collect();
        let succeeded = ended.into_iter().collect::<io::Result<Vec<_>>>()?;
        Ok(succeeded.into_iter().all(|succeeded| succeeded))
    }
}

/// Wait for `child`, which `cancel` can end until then; whether it succeeded.
fn reap(mut child: Child, cancel: &Cancel) -> io::Result<bool> {
    let pid = Pid::from_child(&child);
    // Leaves the zombie, and with it the PID, until cancel forgets it.
    let ended = waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    );
    cancel.lock().children.retain(|&other| other != pid);
    ended?;
    Ok(child.wait()?.success())
}

impl Drop for Children<'_> {
    fn drop(&mut self) {
        for child in &self.started {
            end(Pid::from_child(child));
        }
        if let Err(error) = self.reap() {
            log::warn!("cannot reap a child: {error}");
        }
    }
}

/// A command for [`run`], found on `PATH`.
pub(crate) fn program(name: &str) -> Result<Command> {
    let path = find_program(name).ok_or_else(|| {
        Error::with_details(
            i18n("FFmpeg is not installed. Install the FFmpeg package and try again."),
            name.to_owned(),
        )
    })?;
    let mut command = Command::new(path);
    for variable in desktop_only_variables() {
        command.env_remove(variable);
    }
    Ok(command)
}

/// Run `commands`, each reading what the one before it writes, and give the
/// last one's output to `on_output`, which tells whether the work advanced.
pub(crate) fn run(
    cancel: &Cancel,
    commands: Vec<Command>,
    on_output: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<Printed> {
    run_at(None, STALL_LIMIT, cancel, commands, &|_| {}, on_output)
}

/// [`run`] one command that ends within `limit`.
pub(crate) fn run_within(limit: Duration, cancel: &Cancel, command: Command) -> Result<Printed> {
    let limit = Limit::Whole(limit);
    run_at(None, limit, cancel, vec![command], &|_| {}, |_| Ok(false))
}

/// Do `one` on a thread of its own while `other` is done here.
pub(crate) fn beside<One: Send, Other>(
    one: impl FnOnce() -> One + Send,
    other: impl FnOnce() -> Other,
) -> (One, Other) {
    std::thread::scope(|scope| {
        let one = scope.spawn(one);
        let other = other();
        let one = one.join().unwrap_or_else(|panic| resume_unwind(panic));
        (one, other)
    })
}

/// Do `one` and `other` at once. The first to fail, or `cancel`, ends both.
pub(crate) fn together<One: Send, Other>(
    cancel: &Cancel,
    one: impl FnOnce(&Cancel) -> Result<One> + Send,
    other: impl FnOnce(&Cancel) -> Result<Other>,
) -> Result<(One, Other)> {
    let both = cancel.follower();
    let (one, other) = beside(
        || one(&both).inspect_err(|_| both.cancel()),
        || other(&both).inspect_err(|_| both.cancel()),
    );
    match (one, other) {
        (Ok(one), Ok(other)) => Ok((one, other)),
        // The one that was only ended does not tell why.
        (Err(Error::Cancelled) | Ok(_), Err(error)) | (Err(error), _) => Err(error),
    }
}

/// What each of `results` holds, of work that the first to fail ended.
pub(crate) fn all_of<T>(results: Vec<Result<T>>) -> Result<Vec<T>> {
    let mut all = Vec::with_capacity(results.len());
    let mut ended = Ok(());
    for result in results {
        match result {
            Ok(one) => all.push(one),
            // One that was only ended does not tell why.
            Err(error) if matches!(ended, Ok(()) | Err(Error::Cancelled)) => ended = Err(error),
            Err(_) => {}
        }
    }
    ended.map(|()| all)
}

/// [`run`] below the programs the person is using, and `tell` the commands and
/// what they print.
pub(crate) fn run_in_background(
    cancel: &Cancel,
    commands: Vec<Command>,
    tell: Tell<'_>,
    on_output: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<Printed> {
    run_at(
        Some(BACKGROUND_NICE),
        STALL_LIMIT,
        cancel,
        commands,
        tell,
        on_output,
    )
}

fn run_at(
    nice: Option<i32>,
    limit: Limit,
    cancel: &Cancel,
    commands: Vec<Command>,
    tell: Tell<'_>,
    mut on_output: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<Printed> {
    let mut children = Children {
        cancel,
        nice,
        started: Vec::with_capacity(commands.len()),
    };
    let mut output = None;
    let mut diagnostics = Vec::with_capacity(commands.len());
    for mut command in commands {
        command
            .stdin(output.take().map_or_else(Stdio::null, Stdio::from))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        tell(Step::Said(&format!("$ {}", shown(&command))));
        children.start(command)?;
        if let Some(child) = children.started.last_mut() {
            output = child.stdout.take();
            diagnostics.extend(child.stderr.take().map(Diagnostics::new));
        }
    }

    let mut printed = Printed::default();
    let mut chunk = vec![0; READ_CHUNK];
    let mut advanced = Instant::now();
    let mut looked = advanced;
    let (mut moved, mut heard) = (0, 0);
    while output.is_some() || !diagnostics.is_empty() {
        let (lasts, wait) = match limit {
            Limit::Whole(limit) => (limit, limit),
            Limit::Silence(limit) => (limit, limit / LOOKS),
        };
        if matches!(limit, Limit::Silence(_)) && advanced.max(looked).elapsed() >= wait {
            looked = Instant::now();
            // FFmpeg says nothing while it puts the index of a file first, which
            // copies all of it. What it says without advancing does not count.
            let now = children.moved().saturating_sub(heard);
            if now > moved {
                moved = now;
                advanced = looked;
            }
        }
        let left = lasts.saturating_sub(advanced.elapsed()).min(wait);
        if left.is_zero() {
            return Err(Error::with_details(
                i18n("The conversion stopped advancing. Check that the files can still be read."),
                String::from_utf8_lossy(&printed.text).into_owned(),
            ));
        }
        let pipes = diagnostics.iter().map(|one| one.pipe.as_fd());
        let ready = readable(pipes.chain(output.as_ref().map(AsFd::as_fd)), left)?;
        if ready.get(diagnostics.len()) == Some(&true)
            && let Some(pipe) = &mut output
        {
            match read(pipe, &mut chunk)? {
                Some([]) => output = None,
                Some(data) => {
                    heard += data.len() as u64;
                    let has_advanced = on_output(data)?;
                    if has_advanced {
                        advanced = Instant::now();
                    }
                }
                None => {}
            }
        }
        for (one, _) in diagnostics
            .iter_mut()
            .zip(ready)
            .filter(|(_, ready)| *ready)
        {
            match read(&mut one.pipe, &mut chunk)? {
                Some([]) => one.is_open = false,
                Some(data) => {
                    heard += data.len() as u64;
                    one.add(data, &mut printed, tell);
                }
                None => {}
            }
        }
        for mut ended in diagnostics.extract_if(.., |one| !one.is_open) {
            ended.end_line(&mut printed, tell);
        }
    }
    let succeeded = children.reap()?;
    cancel.check()?;
    printed.shorten();
    if succeeded {
        Ok(printed)
    } else {
        Err(Error::from_diagnostics(&printed.text))
    }
}

/// `command` as a terminal takes it. An option FFmpeg reads from a file of ours,
/// which will be gone, is shown with what the file holds.
fn shown(command: &Command) -> String {
    let mut shown = Path::new(command.get_program())
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut arguments = command.get_args();
    while let Some(argument) = arguments.next() {
        let mut add = |argument: &OsStr| {
            shown.push(' ');
            shown.push_str(&quoted(&argument.to_string_lossy()));
        };
        let from_file = argument.to_str().and_then(|one| one.strip_prefix("-/"));
        let Some(name) = from_file else {
            add(argument);
            continue;
        };
        let Some(path) = arguments.next() else {
            continue;
        };
        if let Ok(value) = std::fs::read_to_string(path) {
            add(OsStr::new(&format!("-{name}")));
            add(OsStr::new(&value));
        } else {
            add(argument);
            add(path);
        }
    }
    shown
}

fn quoted(argument: &str) -> Cow<'_, str> {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_+./:=,%@".contains(&byte);
    if !argument.is_empty() && argument.bytes().all(is_plain) {
        Cow::Borrowed(argument)
    } else {
        Cow::Owned(format!("'{}'", argument.replace('\'', r"'\''")))
    }
}

/// Which of `pipes` have bytes or ended, after at most `at_most`.
fn readable<'a>(
    pipes: impl Iterator<Item = BorrowedFd<'a>>,
    at_most: Duration,
) -> Result<Vec<bool>> {
    let mut pipes: Vec<_> = pipes
        .map(|pipe| PollFd::from_borrowed_fd(pipe, PollFlags::IN))
        .collect();
    let at_most = Timespec::try_from(at_most).map_err(io::Error::other)?;
    match poll(&mut pipes, Some(&at_most)) {
        Ok(_) | Err(rustix::io::Errno::INTR) => {}
        Err(error) => return Err(io::Error::from(error).into()),
    }
    Ok(pipes
        .iter()
        .map(|pipe| !pipe.revents().is_empty())
        .collect())
}

/// The bytes read, none at the end of the pipe, `None` when a signal
/// interrupted the reading.
fn read<'a>(pipe: &mut impl Read, chunk: &'a mut [u8]) -> io::Result<Option<&'a [u8]>> {
    match pipe.read(chunk) {
        Ok(length) => Ok(Some(&chunk[..length])),
        Err(error) if error.kind() == ErrorKind::Interrupted => Ok(None),
        Err(error) => Err(error),
    }
}

/// [`run`] one command and keep its output, refused past `limit` bytes.
pub(crate) fn captured(cancel: &Cancel, command: Command, limit: usize) -> Result<Vec<u8>> {
    let mut captured = Vec::new();
    run(cancel, vec![command], |data| {
        if captured.len() + data.len() > limit {
            return Err(Error::new(i18n(
                "The media information is too large to process safely.",
            )));
        }
        captured.extend_from_slice(data);
        Ok(true)
    })?;
    Ok(captured)
}

/// Whether the program `name` is installed.
pub(crate) fn installed(name: &str) -> bool {
    find_program(name).is_some()
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;

    fn python(script: &str) -> Command {
        let mut command = program("python3").unwrap();
        command.args(["-I", "-c", script]);
        command
    }

    #[test]
    fn both_pipes_are_read_to_their_end() {
        let script = "import os; os.write(2, b'x' * 262144); os.write(1, b'done')";
        let mut output = Vec::new();
        let printed = run(&Cancel::default(), vec![python(script)], |data| {
            output.extend_from_slice(data);
            Ok(true)
        });
        assert_eq!(output, b"done");
        assert_eq!(printed.unwrap().text, vec![b'x'; DIAGNOSTICS_LIMIT]);
    }

    #[test]
    fn only_the_level_of_a_line_tells_an_error() {
        let told = |line: &str| {
            let mut printed = Printed::default();
            printed.add(line.as_bytes());
            (printed.has_errors, printed.changes_format)
        };
        assert_eq!(told("[error] Invalid data\n"), (true, false));
        let nested = "[aist#0:0/flac @ 0x5] [dec:flac @ 0x6] [error] Error submitting packet\n";
        assert_eq!(told(nested), (true, false));
        assert_eq!(told("[info]     title : [error] x\n"), (false, false));
        assert_eq!(told("[error"), (false, false));
        let change = "[fc#0 @ 0x5] [info] Reconfiguring filter graph because audio parameters\n";
        assert_eq!(told(change), (false, true));
    }

    #[test]
    fn lines_of_two_commands_do_not_mix() {
        let commands = vec![
            python(
                "import os, time; os.write(2, b'[err'); time.sleep(0.3); os.write(2, b'or] x\\n')",
            ),
            python(
                "import os, time; time.sleep(0.1); os.write(2, b'[info] size=1 \\r[info] y\\n')",
            ),
        ];
        assert!(
            run(&Cancel::default(), commands, |_| Ok(true))
                .unwrap()
                .has_errors
        );
        let over = python("import os; os.write(2, b'[info] size=1 \\r[error] x\\n')");
        assert!(
            run(&Cancel::default(), vec![over], |_| Ok(true))
                .unwrap()
                .has_errors
        );
    }

    #[test]
    fn each_command_reads_the_one_before() {
        let double = "import sys; sys.stdout.write(sys.stdin.read() * 2)";
        let commands = vec![
            python("print('ab', end='')"),
            python(double),
            python(double),
        ];
        let mut output = Vec::new();
        run(&Cancel::default(), commands, |data| {
            output.extend_from_slice(data);
            Ok(true)
        })
        .unwrap();
        assert_eq!(output, b"abababab");
    }

    #[test]
    fn any_failed_command_fails_the_run() {
        let commands = vec![
            python("import sys; sys.exit('No space left on device')"),
            python("import sys; sys.stdin.read()"),
        ];
        let error = run(&Cancel::default(), commands, |_| Ok(true)).unwrap_err();
        let lacks_room = |error| match error {
            Error::Failed { lacks_room, .. } => lacks_room,
            Error::Cancelled => false,
        };
        assert!(lacks_room(error));
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        assert!(lacks_room(full.into()));
    }

    #[test]
    fn silent_work_on_files_is_no_stall() {
        let folder = tempfile::tempdir().unwrap();
        let limit = Duration::from_millis(1000);
        let run = |limit, script: &str| {
            let mut command = python(script);
            command.current_dir(folder.path());
            run_at(
                None,
                limit,
                &Cancel::default(),
                vec![command],
                &|_| {},
                |_| Ok(false),
            )
        };
        let copies = "import time\nwith open('copy', 'wb', buffering=0) as copy:\n  \
                      for _ in range(25): copy.write(b'x' * 1000); time.sleep(0.1)";
        run(Limit::Silence(limit), copies).unwrap();
        run(Limit::Whole(limit), copies).unwrap_err();
        // As FFmpeg goes on telling how far it is when a drive went away.
        let repeats = "import time\nfor _ in range(200): \
                       print('out_time_us=5', flush=True); time.sleep(0.05)";
        let begun = Instant::now();
        run(Limit::Silence(limit), repeats).unwrap_err();
        assert!(begun.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn output_past_the_limit_is_refused() {
        let command = python("import os; os.write(1, b'x' * 100000)");
        let cancel = Cancel::default();
        assert!(captured(&cancel, command, 100).is_err());
        assert!(cancel.lock().children.is_empty());
    }

    #[test]
    fn work_done_at_once_ends_together() {
        let waits = || python("import time; print('ready', flush=True); time.sleep(30)");
        let fails = || python("import sys; sys.exit('broken')");
        let one = |command, cancel: &Cancel| run(cancel, vec![command], |_| Ok(true)).map(drop);
        let begun = Instant::now();
        let cancel = Cancel::default();
        for (first, second) in [(waits(), fails()), (fails(), waits())] {
            let ended = together(&cancel, |end| one(first, end), |end| one(second, end));
            let Err(Error::Failed { details, .. }) = ended else {
                panic!("{ended:?}");
            };
            assert!(details.contains("broken"), "{details}");
        }
        assert!(!cancel.is_cancelled());
        let ended = together(
            &cancel,
            |end| one(waits(), end),
            |end| {
                run(end, vec![waits()], |_| {
                    cancel.cancel();
                    Ok(true)
                })
            },
        );
        assert_eq!(ended.err(), Some(Error::Cancelled));
        assert!(begun.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn cancel_ends_a_child_that_closed_its_pipes() {
        let script = "import os, signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); \
                      os.write(1, b'ready'); os.close(1); os.close(2); time.sleep(30)";
        let cancel = Cancel::default();
        let (ready, started) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let run = scope.spawn(|| {
                run(&cancel, vec![python(script)], |_| {
                    let _ = ready.send(());
                    Ok(true)
                })
            });
            started.recv().unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let asked = Instant::now();
            cancel.cancel();
            assert_eq!(run.join().unwrap().err(), Some(Error::Cancelled));
            assert!(asked.elapsed() < Duration::from_secs(2));
        });
        assert!(cancel.lock().children.is_empty());
        let next = run(&cancel, vec![python("")], |_| Ok(true));
        assert_eq!(next.err(), Some(Error::Cancelled));
    }
}
