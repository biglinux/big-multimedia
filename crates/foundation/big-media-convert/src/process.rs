//! FFmpeg and its helpers as child processes: one, or several with each one's
//! output the next one's input.

use std::io::{self, ErrorKind, Read};
use std::os::fd::AsFd;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use big_media_data::i18n::i18n;
use big_os_kit::subprocess::{desktop_only_variables, find_program};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process, waitid};

use crate::error::{Error, Result};

/// Bytes of what the children print that an error keeps.
const DIAGNOSTICS_LIMIT: usize = 64 * 1024;
const READ_CHUNK: usize = 64 * 1024;
/// A child that gets no further for this long is stuck, on a network folder
/// that went away for one. Nothing limits a conversion that advances.
const STALL_LIMIT: Duration = Duration::from_mins(10);
/// Below the programs the person is using.
const CHILD_NICE: i32 = 10;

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

/// Stops a [`crate::run`] from another thread.
#[derive(Debug, Default)]
pub struct Cancel(Mutex<Running>);

#[derive(Debug, Default)]
struct Running {
    cancelled: bool,
    /// Children not reaped yet, so each PID is still theirs.
    children: Vec<Pid>,
}

impl Cancel {
    /// Stop the run and end its children. It cannot be used again.
    pub fn cancel(&self) {
        let mut running = self.lock();
        running.cancelled = true;
        for &child in &running.children {
            end(child);
        }
    }

    /// Whether [`Self::cancel`] was called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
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

/// The children of one [`run`], ended and reaped when it returns early.
struct Children<'a> {
    cancel: &'a Cancel,
    started: Vec<Child>,
}

impl Children<'_> {
    fn start(&mut self, mut command: Command) -> Result<()> {
        // Under the lock, so a cancel either comes first or finds the child.
        let mut running = self.cancel.lock();
        if running.cancelled {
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
        if let Err(error) = rustix::process::setpriority_process(Some(pid), CHILD_NICE) {
            log::debug!("priority of {pid:?}: {error}");
        }
        self.started.push(child);
        Ok(())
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
    mut on_output: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<Printed> {
    let (mut diagnostics, diagnostics_writer) = io::pipe()?;
    let mut children = Children {
        cancel,
        started: Vec::with_capacity(commands.len()),
    };
    let mut output = None;
    for mut command in commands {
        command
            .stdin(output.take().map_or_else(Stdio::null, Stdio::from))
            .stdout(Stdio::piped())
            .stderr(diagnostics_writer.try_clone()?);
        children.start(command)?;
        output = children
            .started
            .last_mut()
            .and_then(|child| child.stdout.take());
    }
    // The children hold the only write ends left: the reading ends with them.
    drop(diagnostics_writer);

    let mut printed = Printed::default();
    let mut line = Vec::new();
    let mut diagnostics_open = true;
    let mut chunk = vec![0; READ_CHUNK];
    let mut advanced = Instant::now();
    while output.is_some() || diagnostics_open {
        let left = STALL_LIMIT.saturating_sub(advanced.elapsed());
        if left.is_zero() {
            return Err(Error::with_details(
                i18n("The conversion stopped advancing. Check that the files can still be read."),
                String::from_utf8_lossy(&printed.text).into_owned(),
            ));
        }
        let (output_ready, diagnostics_ready) = readable(
            output.as_ref().map(AsFd::as_fd),
            diagnostics_open.then(|| diagnostics.as_fd()),
            left,
        )?;
        if output_ready && let Some(pipe) = &mut output {
            match read(pipe, &mut chunk)? {
                Some([]) => output = None,
                Some(data) => {
                    let has_advanced = on_output(data)?;
                    if has_advanced {
                        advanced = Instant::now();
                    }
                }
                None => {}
            }
        }
        if diagnostics_ready {
            match read(&mut diagnostics, &mut chunk)? {
                Some([]) => diagnostics_open = false,
                Some(data) => {
                    for part in data.split_inclusive(|&byte| byte == b'\n') {
                        line.extend_from_slice(part);
                        if part.ends_with(b"\n") || line.len() > DIAGNOSTICS_LIMIT {
                            printed.add(&line);
                            line.clear();
                        }
                    }
                }
                None => {}
            }
        }
    }
    let succeeded = children.reap()?;
    cancel.check()?;
    printed.add(&line);
    printed.shorten();
    if succeeded {
        Ok(printed)
    } else {
        Err(Error::from_diagnostics(&printed.text))
    }
}

/// Which of the two pipes has bytes or ended, after at most `at_most`.
fn readable(
    first: Option<std::os::fd::BorrowedFd<'_>>,
    second: Option<std::os::fd::BorrowedFd<'_>>,
    at_most: Duration,
) -> Result<(bool, bool)> {
    let mut pipes: Vec<_> = [first, second]
        .into_iter()
        .flatten()
        .map(|pipe| PollFd::from_borrowed_fd(pipe, PollFlags::IN))
        .collect();
    let at_most = Timespec::try_from(at_most).map_err(io::Error::other)?;
    match poll(&mut pipes, Some(&at_most)) {
        Ok(_) | Err(rustix::io::Errno::INTR) => {}
        Err(error) => return Err(io::Error::from(error).into()),
    }
    let mut ready = pipes.iter().map(|pipe| !pipe.revents().is_empty());
    let first = first.is_some() && ready.next().unwrap_or(false);
    let second = second.is_some() && ready.next().unwrap_or(false);
    Ok((first, second))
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
        assert!(error.to_string().contains("free disk space"), "{error}");
    }

    #[test]
    fn output_past_the_limit_is_refused() {
        let command = python("import os; os.write(1, b'x' * 100000)");
        let cancel = Cancel::default();
        assert!(captured(&cancel, command, 100).is_err());
        assert!(cancel.lock().children.is_empty());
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
