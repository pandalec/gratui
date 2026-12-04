use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::text::Line;

use crate::ansi::{AnsiParser, Parsed, Progress};

pub enum RunStatus {
    Running,
    Finished(i32),
    Terminated,
    Interrupted,
}

impl RunStatus {
    pub fn label(&self) -> &'static str {
        match self {
            RunStatus::Running => "RUNNING",
            RunStatus::Finished(0) => "OK",
            RunStatus::Finished(_) => "FAIL",
            RunStatus::Terminated => "KILLED",
            RunStatus::Interrupted => "INTERRUPT",
        }
    }
}

pub struct TaskRun {
    pub task: String,
    pub output: Vec<Line<'static>>,
    pub started_at: Instant,
    pub duration: Option<Duration>,
    pub status: RunStatus,
}

impl TaskRun {
    pub fn elapsed(&self) -> Duration {
        self.duration.unwrap_or_else(|| self.started_at.elapsed())
    }

    pub fn elapsed_str(&self) -> String {
        let secs = self.elapsed().as_secs();
        if secs < 60 {
            format!("{secs}s")
        } else {
            format!("{}m {:02}s", secs / 60, secs % 60)
        }
    }
}

pub enum RunEvent {
    Line(Line<'static>),
    Progress(Progress),
    Done(Option<i32>),
}

// Trailing output is still collected for this long after the child
// exits; EOF ends the drain earlier.
const DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

const READ_POLL: Duration = Duration::from_millis(100);

// The child leads its own session, so its pid is also the process
// group id: -pid reaches gradle and everything it spawned, like a
// terminal Ctrl-C would.
pub struct Interrupt {
    pub(crate) pid: i32,
}

impl Interrupt {
    pub fn raise(&self) {
        unsafe { libc::kill(-self.pid, libc::SIGINT) };
    }
}

pub fn spawn_run(
    gradle_cmd: &str,
    task_name: &str,
    working_dir: &Path,
    extra_flags: &[String],
) -> io::Result<(Receiver<RunEvent>, Interrupt)> {
    let mut command = Command::new(gradle_cmd);
    command
        .arg(task_name)
        .args(extra_flags)
        .current_dir(working_dir);
    let (mut child, mut master) = spawn_on_pty(&mut command)?;
    let interrupt = Interrupt {
        pid: child.id() as i32,
    };

    let (event_tx, event_rx) = mpsc::channel();
    thread::spawn(move || {
        let exit_code = read_task_output(&mut child, &mut master, &event_tx);
        let _ = event_tx.send(RunEvent::Done(exit_code));
    });
    Ok((event_rx, interrupt))
}

fn read_task_output(
    child: &mut Child,
    master: &mut File,
    event_tx: &Sender<RunEvent>,
) -> Option<i32> {
    let mut parser = AnsiParser::new();
    let mut buffer = [0u8; 4096];
    let mut exit_code = None;
    let mut child_exited_at: Option<Instant> = None;

    loop {
        if wait_readable(master.as_raw_fd(), READ_POLL) {
            match master.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    for parsed in parser.feed(&buffer[..read]) {
                        let event = match parsed {
                            Parsed::Line(line) => RunEvent::Line(line),
                            Parsed::Progress(progress) => RunEvent::Progress(progress),
                        };
                        let _ = event_tx.send(event);
                    }
                }
            }
        }

        if child_exited_at.is_none()
            && let Ok(Some(status)) = child.try_wait()
        {
            exit_code = status.code();
            child_exited_at = Some(Instant::now());
        }
        match child_exited_at {
            Some(exited_at) if exited_at.elapsed() > DRAIN_TIMEOUT => break,
            _ => {}
        }
    }

    for parsed in parser.finish() {
        let event = match parsed {
            Parsed::Line(line) => RunEvent::Line(line),
            Parsed::Progress(progress) => RunEvent::Progress(progress),
        };
        let _ = event_tx.send(event);
    }
    if exit_code.is_none() {
        exit_code = child.wait().ok().and_then(|status| status.code());
    }
    exit_code
}

fn wait_readable(fd: RawFd, timeout: Duration) -> bool {
    let mut pollfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe {
        libc::poll(
            &mut pollfd,
            1,
            timeout.as_millis().min(i32::MAX as u128) as libc::c_int,
        )
    };
    ready > 0 && (pollfd.revents & (libc::POLLIN | libc::POLLHUP)) != 0
}

// A pty makes the child see a tty, so gradle enables its rich console.
fn spawn_on_pty(command: &mut Command) -> io::Result<(Child, File)> {
    let (master_fd, slave_path) = create_pty()?;

    // SAFETY: the closure runs in the forked child between fork and
    // exec and only calls async-signal-safe functions.
    unsafe {
        command.pre_exec(move || {
            libc::setsid();
            let slave = libc::open(slave_path.as_ptr(), libc::O_RDWR);
            if slave < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::ioctl(slave, libc::TIOCSCTTY, 0);
            libc::dup2(slave, 0);
            libc::dup2(slave, 1);
            libc::dup2(slave, 2);
            if slave > 2 {
                libc::close(slave);
            }
            Ok(())
        });
    }

    match command.spawn() {
        Ok(child) => Ok((child, unsafe { File::from_raw_fd(master_fd) })),
        Err(error) => {
            unsafe { libc::close(master_fd) };
            Err(error)
        }
    }
}

fn create_pty() -> io::Result<(RawFd, CString)> {
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        if master < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::grantpt(master) != 0 || libc::unlockpt(master) != 0 {
            let error = io::Error::last_os_error();
            libc::close(master);
            return Err(error);
        }

        // c_char is i8 on x86_64 but u8 on aarch64; the alias keeps
        // the pty code compiling on both.
        let mut name_buffer = [0 as libc::c_char; 64];
        if libc::ptsname_r(master, name_buffer.as_mut_ptr(), name_buffer.len()) != 0 {
            let error = io::Error::last_os_error();
            libc::close(master);
            return Err(error);
        }
        let slave_path = std::ffi::CStr::from_ptr(name_buffer.as_ptr()).to_owned();
        Ok((master, slave_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    fn collect(receiver: Receiver<RunEvent>) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        for _ in 0..200 {
            loop {
                match receiver.try_recv() {
                    Ok(RunEvent::Line(line)) => lines.push(line),
                    Ok(RunEvent::Progress(_)) => {}
                    Ok(RunEvent::Done(_)) => return lines,
                    Err(_) => break,
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("task did not finish");
    }

    #[test]
    fn pty_task_sees_a_terminal_and_streams_output() {
        let (receiver, _interrupt) = spawn_run("echo", "hello", Path::new("/tmp"), &[]).unwrap();
        let lines = collect(receiver);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans[0].content, "hello");
    }

    #[test]
    fn interrupt_ends_the_child_process_group() {
        let start = Instant::now();
        let (receiver, interrupt) = spawn_run("sleep", "30", Path::new("/tmp"), &[]).unwrap();
        interrupt.raise();
        let lines = collect(receiver);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "a 30s sleep ended early: the group took the SIGINT"
        );
        assert!(lines.is_empty());
    }

    #[test]
    fn gradle_colors_pass_through() {
        let (receiver, _interrupt) =
            spawn_run("printf", r"\033[32mhello\033[0m", Path::new("/tmp"), &[]).unwrap();
        let lines = collect(receiver);
        assert_eq!(lines.len(), 1, "one line of output");
        assert_eq!(lines[0].spans[0].content, "hello");
        assert_eq!(
            lines[0].spans[0].style.fg,
            Some(Color::Green),
            "gradle's own color must arrive unmodified"
        );
    }

    #[test]
    fn interrupted_runs_carry_the_label() {
        assert_eq!(RunStatus::Interrupted.label(), "INTERRUPT");
    }
}
