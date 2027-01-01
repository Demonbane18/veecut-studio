//! Starts an agent CLI in a group that [`Stop`] can end as a whole, reads its output lines and
//! finds programs on the agent search path.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
        },
    },
};

use anyhow::{Context, Result, anyhow};

use super::Outcome;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stream {
    Stdout,
    Stderr,
}

/// Ends a [`run`] or [`run_with_fallback`] call from any thread. Clones share one call: create
/// one per call, hand a clone to the thread that wants to stop it and pass the other in.
///
/// Calling [`Stop::stop`] before an agent starts means it never starts, and neither does any
/// later agent of that call. Calling it after the call ended does nothing.
///
/// [`run`]: super::run
/// [`run_with_fallback`]: super::run_with_fallback
#[derive(Clone, Default)]
pub struct Stop(Arc<Mutex<Tree>>);

#[derive(Default)]
struct Tree {
    /// The caller called [`Stop::stop`]; it stays set.
    stopped: bool,
    /// Everything the running agent starts, while it runs.
    group: Option<Group>,
    /// Only duplex protocols keep stdin open. The writer owns the pipe so Stop never blocks
    /// behind an agent that stopped reading a large prompt.
    input: Option<mpsc::SyncSender<Input>>,
    /// The protocol's cancellation, and how long the agent may take to act on it.
    cancel: Option<(String, Duration)>,
}

impl Stop {
    fn lock(&self) -> MutexGuard<'_, Tree> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends a registered protocol cancellation, then kills the running agent and everything
    /// it started (MCP servers, hooks, shells): at once, or when the cancellation's grace is over
    /// and the agent has not ended by itself. Never waits for that. Keeps later agents of this
    /// call from starting.
    /// [`run`] returns [`Outcome::Stopped`] once the agent is reaped and its output drained.
    ///
    /// [`run`]: super::run
    pub fn stop(&self) {
        let mut tree = self.lock();
        tree.stopped = true;
        if let (Some(input), Some((line, grace))) = (tree.input.take(), tree.cancel.take()) {
            let (sent, received) = mpsc::channel();
            if input
                .try_send(Input {
                    line,
                    sent: Some(sent),
                })
                .is_ok()
            {
                // Give the small cancel notification time to reach stdin, then keep Stop
                // bounded even when the agent no longer reads its pipe.
                let _ = received.recv_timeout(Duration::from_millis(100));
                if !grace.is_zero() {
                    // Its input stays open: a closed one tells the agent to leave, not to cancel.
                    let stop = self.clone();
                    thread::spawn(move || {
                        thread::sleep(grace);
                        drop(input);
                        stop.end_attempt();
                    });
                    return;
                }
            }
        }
        if let Some(group) = tree.group.take() {
            group.kill_all();
        }
    }

    /// Ends only the running attempt, on a protocol result or failure, leaving fallback free
    /// to start. Kills under the lock, as [`Stop::stop`] does, so the agent is not reaped before
    /// its group is gone.
    pub(super) fn end_attempt(&self) {
        let mut tree = self.lock();
        tree.input = None;
        tree.cancel = None;
        if let Some(group) = tree.group.take() {
            group.kill_all();
        }
    }

    /// Queues one line for a duplex protocol without blocking its output reader.
    pub(super) fn write(&self, line: String) -> Result<()> {
        let tree = self.lock();
        if tree.stopped {
            return Ok(());
        }
        tree.input
            .as_ref()
            .ok_or_else(|| anyhow!("the agent's input is closed"))?
            .try_send(Input { line, sent: None })
            .map_err(|error| anyhow!("writing to the agent: {error}"))
    }

    pub(super) fn on_stop(&self, cancel: String, grace: Duration) {
        self.lock().cancel = Some((cancel, grace));
    }

    /// True once the caller called [`Stop::stop`].
    pub(super) fn is_stopped(&self) -> bool {
        self.lock().stopped
    }
}

struct Input {
    line: String,
    sent: Option<mpsc::Sender<()>>,
}

/// What the threads around one agent tell [`launch`].
enum Msg {
    Line(Stream, String),
    /// The agent was reaped; true when [`Stop::stop`] was called while it ran.
    Exit(io::Result<ExitStatus>, bool),
    InputError(io::Error),
}

/// How long output that is still in the pipes may take to arrive after the agent is gone.
const DRAIN: Duration = Duration::from_secs(2);

/// The process one run starts: `program args` in `root`, plus `env` on top of the inherited
/// environment.
pub(super) struct Spawn<'a> {
    pub(super) program: &'a Path,
    pub(super) args: &'a [String],
    pub(super) root: &'a Path,
    pub(super) env: &'a [(&'static str, String)],
}

/// `program args`, started the way every agent CLI starts, by [`launch`] and [`sign_in`]
/// alike: an npm `.cmd` shim (Codex, Gemini, OpenCode from npm) runs what it wraps, because
/// cmd.exe would refuse a multi-line prompt, and the PATH is the agent search path.
///
/// [`sign_in`]: super::sign_in
pub(super) fn agent_command(program: &Path, args: &[String]) -> Command {
    let unwrapped = if cfg!(windows) {
        npm_shim(program)
    } else {
        None
    };
    let mut command = match unwrapped {
        Some((exe, lead)) => {
            let mut command = Command::new(exe);
            command.args(lead);
            command
        }
        None => Command::new(program),
    };
    command.args(args).env("PATH", search_path());
    if cfg!(windows) {
        // Windows looks for a program in the current folder first, so a `veecut.exe` in a
        // workspace from somebody else would run in place of VeeCut.
        command.env("NoDefaultCurrentDirectoryInExePath", "1");
    }
    command
}

pub(super) fn launch(
    spawn: &Spawn,
    stop: &Stop,
    opening: Option<String>,
    on_line: &mut dyn FnMut(Stream, String),
) -> Result<Outcome> {
    let Spawn {
        program,
        args,
        root,
        env,
    } = *spawn;
    let mut command = agent_command(program, args);
    for name in super::opencode::left_out(env) {
        command.env_remove(name);
    }
    command
        .current_dir(root)
        // OpenCode takes its project folder from PWD, which the child would otherwise inherit
        // from wherever the editor or CLI was started.
        .env("PWD", root)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(if opening.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // ponytail: eight queued replies bound a stalled agent's memory use; a full queue fails
    // the attempt. Add flow control if an agent needs more concurrent client requests.
    let (input, receiver) = opening
        .as_ref()
        .map(|_| mpsc::sync_channel::<Input>(8))
        .unzip();
    let mut child = {
        // Spawning under the lock means a concurrent stop() either wins and nothing starts,
        // or finds the group registered and kills it.
        let mut tree = stop.lock();
        if tree.stopped {
            return Ok(Outcome::Stopped);
        }
        let (child, group) = spawn_group(&mut command, false)
            .with_context(|| format!("starting {}", program.display()))?;
        tree.group = Some(group);
        tree.input = input;
        tree.cancel = None;
        child
    };
    // Bounded, so a flood of output waits in the pipe instead of in front of the Exit message.
    let (tx, rx) = mpsc::sync_channel(256);
    forward(
        child.stdout.take().expect("stdout is piped"),
        Stream::Stdout,
        tx.clone(),
    );
    forward(
        child.stderr.take().expect("stderr is piped"),
        Stream::Stderr,
        tx.clone(),
    );
    if let (Some(mut stdin), Some(receiver)) = (child.stdin.take(), receiver) {
        let tx = tx.clone();
        thread::spawn(move || {
            for Input { line, sent } in receiver {
                if let Err(error) = writeln!(stdin, "{line}").and_then(|_| stdin.flush()) {
                    let _ = tx.send(Msg::InputError(error));
                    break;
                }
                if let Some(sent) = sent {
                    let _ = sent.send(());
                }
            }
        });
    }
    let watcher = stop.clone();
    thread::spawn(move || {
        wait_for_exit(&mut child);
        let stopped = {
            let mut tree = watcher.lock();
            // An agent that exits on its own can leave helpers behind that hold its pipes open.
            if let Some(group) = tree.group.take() {
                group.kill();
            }
            tree.input = None;
            tree.cancel = None;
            tree.stopped
        };
        let _ = tx.send(Msg::Exit(child.wait(), stopped));
    });
    let mut input_error = opening.and_then(|line| stop.write(line).err());
    if input_error.is_some() {
        stop.end_attempt();
    }
    // The readers and the watcher own their threads: a helper that escaped the kill and still
    // holds a pipe cannot block this function, it only keeps one idle reader alive.
    let mut exit = None;
    let mut deadline: Option<Instant> = None;
    loop {
        let msg = match deadline {
            None => rx.recv().ok(),
            Some(deadline) => {
                // Queued lines would satisfy even a zero timeout, so check the clock first.
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    None
                } else {
                    rx.recv_timeout(left).ok()
                }
            }
        };
        match msg {
            Some(Msg::Line(stream, line)) => on_line(stream, line),
            Some(Msg::InputError(error)) => {
                input_error = Some(anyhow!(error).context("writing to the agent"));
                stop.end_attempt();
            }
            Some(Msg::Exit(status, stopped)) => {
                exit = Some((status, stopped));
                deadline = Some(Instant::now() + DRAIN);
            }
            None => break,
        }
    }
    if let Some(error) = input_error
        && !stop.is_stopped()
    {
        return Err(error);
    }
    let (status, stopped) = exit.ok_or_else(|| anyhow!("lost track of {}", program.display()))?;
    let status = status.with_context(|| format!("waiting for {}", program.display()))?;
    Ok(if stopped {
        Outcome::Stopped
    } else {
        Outcome::Finished(status)
    })
}

/// Sends every line of `stream` to `tx` until the stream closes or nobody listens.
fn forward(stream: impl Read + Send + 'static, source: Stream, tx: mpsc::SyncSender<Msg>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        while matches!(reader.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
            let line = String::from_utf8_lossy(&buf)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            buf.clear();
            if tx.send(Msg::Line(source, line)).is_err() {
                break;
            }
        }
    });
}

/// Starts `command` in a group that [`Group::kill`] ends as a whole: a process group of its own on
/// Unix, a job object on Windows (the program starts suspended and joins it before it runs).
/// `hidden` keeps Windows from opening a console window for it.
// On Unix a helper that makes its own group or session is not in it: see `Group::kill_all`, and
// `Leash` for `veecut` commands whose parent has gone already.
pub(crate) fn spawn_group(command: &mut Command, hidden: bool) -> io::Result<(Child, Group)> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let _ = hidden;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let window = if hidden { CREATE_NO_WINDOW } else { 0 };
        command.creation_flags(CREATE_SUSPENDED | window);
    }
    let mut child = command.spawn()?;
    match Group::adopt(&child) {
        Ok(group) => Ok((child, group)),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

/// Everything one program starts, so that Stop and a normal exit can end it all.
#[cfg(unix)]
pub(crate) struct Group(libc::pid_t);

#[cfg(unix)]
impl Group {
    /// The program leads a process group of its own (see `spawn_group`), which its pid names.
    fn adopt(child: &Child) -> io::Result<Self> {
        Ok(Group(child.id() as libc::pid_t))
    }

    /// Ends the whole group. Once nothing in it is left and the program was waited for, its number
    /// can belong to another process.
    pub(crate) fn kill(&self) {
        // SAFETY: kill(2) takes plain integers. The negative pid names the process group; it
        // outlives a leader that exited first, and `wait_for_exit` keeps the leader unreaped
        // until this ran, so the number cannot belong to another process by now.
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }

    /// [`Group::kill`] and what the program started in groups of their own, such as the shells
    /// Claude Code leaves waiting for a command. Asked for before the kill, because a program
    /// whose parent has ended belongs to nobody.
    pub(crate) fn kill_all(&self) {
        let started = descendants(self.0);
        self.kill();
        for pid in started {
            // SAFETY: kill(2) takes plain integers.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

/// Every program that `root` started, and those they started. None without `ps`.
#[cfg(unix)]
fn descendants(root: libc::pid_t) -> Vec<libc::pid_t> {
    let list = Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output();
    let list = list.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    let list = list.unwrap_or_default();
    let pair = |line: &str| {
        let mut numbers = line.split_whitespace().map(str::parse::<libc::pid_t>);
        Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
    };
    let pairs: Vec<_> = list.lines().filter_map(pair).collect();
    let mut found = vec![root];
    let mut at = 0;
    while let Some(&parent) = found.get(at) {
        let children = pairs.iter().filter(|(_, of)| *of == parent);
        found.extend(children.map(|(pid, _)| *pid));
        at += 1;
    }
    found.split_off(1)
}

/// Ends the `veecut` commands of a run that the person stopped. An agent can start a command in a
/// process group of its own, which [`Group::kill`] does not reach; a first cut would go on for
/// minutes and still change the workspace.
///
/// The run holds a lock on a small file for as long as it goes on, and the commands find the path
/// of it in [`AGENT_RUN_ENV`](super::AGENT_RUN_ENV); see [`end_with_the_run`]. The lock goes with
/// VeeCut, however that ends. Windows needs none: a job object has everything the agent starts.
pub(super) struct Leash(tempfile::NamedTempFile);

/// What the file says once the agent ended by itself: what it left running may finish.
const FINISHED: &str = "finished";

impl Leash {
    /// None when there is no place for the file, which costs no run.
    pub(super) fn new() -> Option<Self> {
        let made = tempfile::Builder::new().prefix("veecut-run-").tempfile();
        let file = made.ok().filter(|_| cfg!(unix))?;
        file.as_file().lock().ok()?;
        Some(Self(file))
    }

    /// What the agent's commands find in [`AGENT_RUN_ENV`](super::AGENT_RUN_ENV).
    pub(super) fn mark(&self) -> String {
        self.0.path().to_string_lossy().into_owned()
    }

    pub(super) fn finish(mut self) {
        let _ = self.0.write_all(FINISHED.as_bytes());
    }
}

/// Makes this program end when the person stops the agent run it belongs to, with everything in its
/// process group. Without such a run it does nothing. `server` is the MCP server, which the agent
/// starts without the path of the run's file: it is of no use to anybody once the agent is gone.
#[cfg(unix)]
pub fn end_with_the_run(server: bool) {
    // SAFETY: kill(2) and getppid(2) take and give plain integers. The group belongs to the run:
    // the agent leads it, or made it for this command.
    let end = || unsafe {
        libc::kill(0, libc::SIGKILL);
    };
    if !super::started_by_veecut() {
        return;
    }
    if server {
        let agent = unsafe { libc::getppid() };
        thread::spawn(move || {
            while unsafe { libc::getppid() } == agent {
                thread::sleep(Duration::from_millis(500));
            }
            end();
        });
        return;
    }
    let run = std::env::var_os(super::AGENT_RUN_ENV).map(PathBuf::from);
    let Some(Ok(mut file)) = run.filter(|run| run.is_absolute()).map(std::fs::File::open) else {
        return;
    };
    thread::spawn(move || {
        // It gets the lock when the run is over.
        let mut left = String::new();
        if file.lock_shared().is_ok() && file.read_to_string(&mut left).is_ok() && left != FINISHED
        {
            end();
        }
    });
}

#[cfg(windows)]
pub fn end_with_the_run(_server: bool) {}

/// Waits for the agent to exit without reaping it, so that its pid stays reserved while the
/// group is killed.
#[cfg(unix)]
fn wait_for_exit(child: &mut Child) {
    // SAFETY: waitid only writes the zeroed siginfo_t it is given.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        while libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT,
        ) == -1
            && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
        {}
    }
}

/// A job object that kills every process in it when it is terminated or its last handle closes.
#[cfg(windows)]
pub(crate) struct Group(HANDLE);

// SAFETY: a job handle can be used from any thread.
#[cfg(windows)]
unsafe impl Send for Group {}

#[cfg(windows)]
impl Group {
    /// Puts `child`, which `spawn_group` started suspended, in a new job and lets it run, so it
    /// cannot start a helper before it belongs to the job.
    fn adopt(child: &Child) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: plain Win32 calls on handles owned here; `Group`'s Drop closes the job on
        // every early return.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let group = Group(job);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
                || AssignProcessToJobObject(job, child.as_raw_handle()) == 0
            {
                return Err(io::Error::last_os_error());
            }
            resume(child.id())?;
            Ok(group)
        }
    }

    pub(crate) fn kill(&self) {
        // SAFETY: the handle is a job object owned by `self`.
        unsafe {
            TerminateJobObject(self.0, 1);
        }
    }

    /// The job has everything the program started.
    pub(crate) fn kill_all(&self) {
        self.kill();
    }
}

#[cfg(windows)]
impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by `self` and closed once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Resumes the thread of the suspended process `pid`; std does not hand out its thread handle.
#[cfg(windows)]
fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: plain Win32 calls; every handle opened here is closed here.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut resumed = false;
        let mut more = Thread32First(snapshot, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    resumed |= ResumeThread(thread) != u32::MAX;
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        if resumed {
            Ok(())
        } else {
            Err(io::Error::other("the agent's thread could not be resumed"))
        }
    }
}

/// Waits for the agent to exit. std remembers the status, so reaping later is instant.
#[cfg(windows)]
fn wait_for_exit(child: &mut Child) {
    let _ = child.wait();
}

/// PATH plus the folder of the running veecut and the usual install folders, so agents and the
/// tools they need are found even when a desktop app starts with a minimal PATH.
fn search_dirs() -> Vec<PathBuf> {
    search_dirs_for(std::env::current_exe().ok().as_deref())
}

/// The folder next to `exe` when `exe` is a VeeCut product executable (the CLI or Studio),
/// which ships its helpers beside it. Any other executable that links the engine, such as the
/// evaluation harness or a test binary, has no bundled helpers; its folder (`target/debug`)
/// can hold a stale `veecut` that must not shadow the installed one.
fn bundled_dir(exe: &Path) -> Option<&Path> {
    let product = matches!(
        exe.file_stem().and_then(|name| name.to_str()),
        Some("veecut" | "veecut-studio")
    );
    product.then(|| exe.parent()).flatten()
}

fn search_dirs_for(exe: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = exe.and_then(bundled_dir) {
        out.push(dir.to_path_buf());
    }
    if let Some(path) = std::env::var_os("PATH") {
        out.extend(std::env::split_paths(&path));
    }
    if let Some(home) = dirs::home_dir() {
        for dir in [
            ".opencode/bin",
            ".local/bin",
            ".bun/bin",
            ".npm-global/bin",
            ".volta/bin",
            ".cargo/bin",
        ] {
            out.push(home.join(dir));
        }
    }
    out.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    let mut seen = std::collections::HashSet::new();
    out.retain(|d| seen.insert(d.clone()));
    out
}

fn search_path() -> OsString {
    std::env::join_paths(search_dirs())
        .unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    let direct = Path::new(name);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    search_dirs()
        .into_iter()
        .flat_map(|dir| exts.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .find(|p| p.is_file())
}

/// The program and leading arguments an npm `.cmd` shim at `shim` runs, if it is one.
fn npm_shim(shim: &Path) -> Option<(PathBuf, Vec<String>)> {
    if !shim
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
    {
        return None;
    }
    parse_npm_shim(shim.parent()?, &std::fs::read_to_string(shim).ok()?)
}

/// Reads npm cmd-shim's last line: `... "%_prog%" ARGS "%dp0%\TARGET" %*` runs TARGET with the
/// shebang program (`%dp0%\node.exe` when present, else `node` from the PATH), and a shim
/// without `%_prog%` runs `"%dp0%\TARGET" %*` directly.
fn parse_npm_shim(dir: &Path, text: &str) -> Option<(PathBuf, Vec<String>)> {
    let line = text.lines().rev().find(|l| l.trim_end().ends_with("%*"))?;
    let (before, rest) = line.split_once("\"%dp0%\\")?;
    let target = dir.join(rest.split_once('"')?.0);
    let Some((_, args)) = before.split_once("\"%_prog%\"") else {
        return Some((target, Vec::new()));
    };
    let prog = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("SET \"_prog="))
        .next_back()?
        .trim_end_matches('"');
    let bundled = dir.join(format!("{prog}.exe"));
    let program = if bundled.is_file() {
        bundled
    } else {
        find_program(prog)?
    };
    let mut lead: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
    lead.push(target.to_string_lossy().into_owned());
    Some((program, lead))
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn only_a_product_executable_puts_its_folder_ahead_of_the_installed_tools() {
        let build = Path::new("/nowhere/target/debug");
        for product in ["veecut", "veecut-studio", "veecut.exe", "veecut-studio.exe"] {
            let dirs = search_dirs_for(Some(&build.join(product)));
            assert_eq!(dirs.first().map(PathBuf::as_path), Some(build), "{product}");
        }
        // The harness and test binaries sit beside whatever `cargo build` left there, which can
        // be an older `veecut` than the installed one, so their folder is not searched.
        for helper in ["veecut-eval", "veecut-eval.exe", "veecut_engine-3f9a1c2b7d"] {
            let dirs = search_dirs_for(Some(&build.join(helper)));
            assert!(!dirs.iter().any(|dir| dir == build), "{helper}: {dirs:?}");
        }
        assert!(!search_dirs_for(None).iter().any(|dir| dir == build));
    }

    /// The shims `npm install -g` writes (npm/cmd-shim), for a node script and a native binary.
    #[test]
    fn npm_shims_resolve_to_the_program_they_run() {
        const HEAD: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n";
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join("node.exe");
        std::fs::write(&node, b"").unwrap();
        let script = format!(
            "{HEAD}\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & set PATHEXT=%PATHEXT:;.JS;=;% & \"%_prog%\" --no-warnings \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n"
        );
        let (program, lead) = parse_npm_shim(dir.path(), &script).unwrap();
        assert_eq!(program, node);
        let target = dir.path().join(r"node_modules\@openai\codex\bin\codex.js");
        assert_eq!(
            lead,
            ["--no-warnings".to_string(), target.display().to_string()]
        );

        let native = format!("{HEAD}\"%dp0%\\node_modules\\tool\\bin\\tool.exe\"   %*\r\n");
        let (program, lead) = parse_npm_shim(dir.path(), &native).unwrap();
        assert_eq!(program, dir.path().join(r"node_modules\tool\bin\tool.exe"));
        assert!(lead.is_empty());

        assert!(parse_npm_shim(dir.path(), "@echo off\r\nnode tool.js %*\r\n").is_none());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::protocol::Decoder;
    use crate::agent::{AgentKind, FailureKind, Protocol, Setup, Unavailable, drive_decoder};
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn stop_sends_the_protocol_cancel_before_closing_input() {
        let stop = Stop::default();
        let (input, receive) = mpsc::sync_channel(1);
        stop.lock().input = Some(input);
        let cancel = r#"{"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s"}}"#;
        stop.on_stop(cancel.into(), Duration::ZERO);
        let writer = thread::spawn(move || {
            let input = receive.recv_timeout(Duration::from_secs(1)).unwrap();
            input.sent.unwrap().send(()).unwrap();
            input.line
        });
        stop.stop();
        assert_eq!(writer.join().unwrap(), cancel);
        assert!(stop.is_stopped());
        assert!(stop.lock().input.is_none());
    }

    /// Hermes edits from a background service, so Stop lets its process pass the cancel on.
    #[test]
    fn stop_gives_an_agent_with_grace_time_to_act_on_the_cancel() {
        let tmp = tempfile::tempdir().unwrap();
        let (cancelled, killed) = (tmp.path().join("cancelled"), tmp.path().join("late"));
        // Answers the first line, then notes the cancel and works on; the kill comes before "late".
        let script = format!(
            "read -r a; echo ready; read -r b; echo \"$b\" > '{}'; sleep 3; touch '{}'",
            cancelled.display(),
            killed.display()
        );
        let args = ["-c".to_string(), script];
        let spawn = Spawn {
            program: Path::new("/bin/sh"),
            args: &args,
            root: tmp.path(),
            env: &[],
        };
        let stop = Stop::default();
        let stopper = stop.clone();
        let started = Instant::now();
        let outcome = launch(&spawn, &stop, Some("go".into()), &mut |_, line| {
            assert_eq!(line, "ready");
            stopper.on_stop("cancel it".into(), Duration::from_millis(400));
            let called = Instant::now();
            stopper.stop();
            assert!(called.elapsed() < Duration::from_millis(300), "Stop waited");
        })
        .unwrap();
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(std::fs::read_to_string(cancelled).unwrap(), "cancel it\n");
        assert!(!killed.exists());
    }

    #[test]
    fn existing_protocols_keep_stdin_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let outcome = run_sh(
            tmp.path(),
            "if IFS= read -r line; then exit 1; else exit 0; fi",
            &Stop::default(),
            |_| {},
        );
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
    }

    /// Runs `launch` on a fake agent (`sh -c script`); fails instead of hanging when it does.
    fn run_sh(
        root: &Path,
        script: &str,
        stop: &Stop,
        mut on_line: impl FnMut(&str) + Send + 'static,
    ) -> Outcome {
        let (root, script, stop) = (root.to_owned(), script.to_owned(), stop.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let args = ["-c".to_string(), script];
            let spawn = Spawn {
                program: Path::new("/bin/sh"),
                args: &args,
                root: &root,
                env: &[],
            };
            let result = launch(&spawn, &stop, None, &mut |_, line| on_line(&line));
            let _ = tx.send(result);
        });
        rx.recv_timeout(Duration::from_secs(20))
            .expect("run did not return")
            .unwrap()
    }

    /// The fake agents print `helper <pid>` for the `sleep 300` they leave in the background.
    fn note_helper(pid: &AtomicU32, line: &str) {
        if let Some(n) = line.strip_prefix("helper ") {
            pid.store(n.trim().parse().unwrap(), Ordering::SeqCst);
        }
    }

    /// A zombie that init has not reaped yet counts as gone.
    fn alive(pid: u32) -> bool {
        let out = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    }

    fn assert_gone(pid: u32) {
        assert_ne!(pid, 0, "the agent printed no helper pid");
        for _ in 0..100 {
            if !alive(pid) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = Command::new("kill").arg(pid.to_string()).status();
        panic!("helper {pid} is still running");
    }

    #[test]
    fn stop_ends_the_agent_and_its_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let pid = Arc::new(AtomicU32::new(0));
        let (stopper, seen) = (stop.clone(), pid.clone());
        let outcome = run_sh(
            tmp.path(),
            "sleep 300 & echo helper $!; wait",
            &stop,
            move |line| {
                note_helper(&seen, line);
                if seen.load(Ordering::SeqCst) != 0 {
                    stopper.stop();
                }
            },
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    #[test]
    fn stop_from_another_thread_ends_a_silent_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let stopper = stop.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            stopper.stop();
        });
        let outcome = run_sh(tmp.path(), "sleep 300", &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
    }

    #[test]
    fn stop_before_the_agent_starts_means_it_never_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let stop = Stop::default();
        stop.stop();
        let outcome = run_sh(
            tmp.path(),
            &format!("touch '{}'", marker.display()),
            &stop,
            |_| {},
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!marker.exists());
    }

    #[test]
    fn a_drive_failure_ends_only_its_attempt_and_a_caller_stop_ends_the_call() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let error = {
            let args = [
                "-c".to_string(),
                "echo 'Error: FreeUsageLimitError' >&2; sleep 300".to_string(),
            ];
            let spawn = Spawn {
                program: Path::new("/bin/sh"),
                args: &args,
                root: tmp.path(),
                env: &[],
            };
            let mut opencode = Decoder::new(Protocol::Acp);
            opencode.common.agent = Some(AgentKind::OpenCode);
            opencode.start_acp(tmp.path(), Path::new("veecut"), Setup::default(), "go");
            drive_decoder(&spawn, &stop, opencode, &mut |_| {}).unwrap_err()
        };
        assert_eq!(
            error
                .downcast_ref::<Unavailable>()
                .map(|failure| failure.kind),
            Some(FailureKind::Limit)
        );
        // The failure ended that attempt, not the call: the next agent on this Stop runs.
        let ran = tmp.path().join("ran");
        let outcome = run_sh(
            tmp.path(),
            &format!("touch '{}'", ran.display()),
            &stop,
            |_| {},
        );
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert!(ran.exists());
        // The caller's stop between attempts means the next one never starts.
        stop.stop();
        let later = tmp.path().join("later");
        let outcome = run_sh(
            tmp.path(),
            &format!("touch '{}'", later.display()),
            &stop,
            |_| {},
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!later.exists());
    }

    #[test]
    fn an_agent_that_exits_cannot_leave_helpers_holding_its_output() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = Arc::new(AtomicU32::new(0));
        let seen = pid.clone();
        let outcome = run_sh(
            tmp.path(),
            "sleep 300 & echo helper $!",
            &Stop::default(),
            move |line| note_helper(&seen, line),
        );
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    /// Kills a helper that escaped the group on purpose, even when the test fails.
    struct KillOnDrop(Arc<AtomicU32>);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let pid = self.0.load(Ordering::SeqCst);
            if pid != 0 {
                let _ = Command::new("kill").arg(pid.to_string()).status();
            }
        }
    }

    /// The `veecut` of the next test. It says that it has begun and works for a minute.
    #[test]
    fn a_command_of_the_run() {
        if std::env::var_os("VEECUT_TEST_COMMAND").is_some() {
            end_with_the_run(false);
            println!("begun");
            thread::sleep(Duration::from_secs(60));
        }
    }

    #[test]
    fn stop_reaches_a_command_in_a_group_of_its_own_and_a_finished_run_leaves_it() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let start = |run: &Leash| {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args(["--exact", "agent::process::tests::a_command_of_the_run"])
                .arg("--nocapture")
                .env("VEECUT_TEST_COMMAND", "1")
                .env(crate::agent::AGENT_RUN_ENV, run.mark())
                .process_group(0)
                .stdout(Stdio::piped());
            let mut child = command.spawn().unwrap();
            let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
            assert!(said.any(|line| line.unwrap().contains("begun")));
            child
        };
        let (stopped, finished) = (Leash::new().unwrap(), Leash::new().unwrap());
        let (mut ends, mut stays) = (start(&stopped), start(&finished));
        drop(stopped);
        finished.finish();
        let until = Instant::now() + Duration::from_secs(20);
        let ended = loop {
            match ends.try_wait().unwrap() {
                None if Instant::now() < until => thread::sleep(Duration::from_millis(20)),
                ended => break ended,
            }
        };
        let left = stays.try_wait().unwrap();
        let _ = (ends.kill(), stays.kill(), stays.wait());
        assert_eq!(
            ended.and_then(|status| status.signal()),
            Some(libc::SIGKILL)
        );
        assert_eq!(left, None, "the agent ended by itself");
    }

    #[test]
    fn stop_ends_what_the_agent_started_outside_its_group() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = Arc::new(AtomicU32::new(0));
        let _cleanup = KillOnDrop(pid.clone());
        let (seen, stop) = (pid.clone(), Stop::default());
        let from_line = stop.clone();
        // The shell in the middle has a group of its own, and so has what it waits for.
        let outcome = run_sh(
            tmp.path(),
            "set -m; sh -c 'set -m; sleep 300 & echo helper $!; wait' & wait",
            &stop,
            move |line| {
                note_helper(&seen, line);
                from_line.stop();
            },
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    #[test]
    fn a_helper_outside_the_group_cannot_hold_run_open() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = Arc::new(AtomicU32::new(0));
        let _cleanup = KillOnDrop(pid.clone());
        let seen = pid.clone();
        // `set -m` gives the background job a process group of its own, out of reach of Stop.
        let outcome = run_sh(
            tmp.path(),
            "set -m; sleep 300 & echo helper $!",
            &Stop::default(),
            move |line| note_helper(&seen, line),
        );
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
    }
}

/// The Unix tests above, on Windows: PowerShell is the fake agent, `ping` the helper it leaves.
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::agent::protocol::Decoder;
    use crate::agent::{
        AgentKind, FailureKind, Output, Protocol, Setup, Unavailable, drive, drive_decoder,
    };
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    /// Starts a helper that outlives the script unless its job is killed, and prints its pid.
    /// Single quotes only: PowerShell 5.1 mangles escaped double quotes in `-Command`.
    const HELPER: &str = "$p = Start-Process ping.exe -ArgumentList '-n','300','127.0.0.1' -NoNewWindow -PassThru; 'helper ' + $p.Id";

    fn run_ps(
        root: &Path,
        script: &str,
        stop: &Stop,
        mut on_line: impl FnMut(&str) + Send + 'static,
    ) -> Outcome {
        let (root, script, stop) = (root.to_owned(), script.to_owned(), stop.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let args = ["-NoProfile", "-NonInteractive", "-Command", &script].map(String::from);
            let spawn = Spawn {
                program: Path::new("powershell.exe"),
                args: &args,
                root: &root,
                env: &[],
            };
            let result = launch(&spawn, &stop, None, &mut |_, line| on_line(&line));
            let _ = tx.send(result);
        });
        rx.recv_timeout(Duration::from_secs(60))
            .expect("run did not return")
            .unwrap()
    }

    fn note_helper(pid: &AtomicU32, line: &str) {
        if let Some(n) = line.strip_prefix("helper ") {
            pid.store(n.trim().parse().unwrap(), Ordering::SeqCst);
        }
    }

    fn assert_gone(pid: u32) {
        assert_ne!(pid, 0, "the agent printed no helper pid");
        // SAFETY: plain Win32 calls; the handle is closed here.
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if process.is_null() {
                return; // already gone
            }
            let waited = WaitForSingleObject(process, 5_000);
            CloseHandle(process);
            assert_ne!(waited, WAIT_TIMEOUT, "helper {pid} is still running");
        }
    }

    #[test]
    fn stop_ends_the_agent_and_its_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let pid = Arc::new(AtomicU32::new(0));
        let (stopper, seen) = (stop.clone(), pid.clone());
        let outcome = run_ps(
            tmp.path(),
            &format!("{HELPER}; Wait-Process -Id $p.Id"),
            &stop,
            move |line| {
                note_helper(&seen, line);
                if seen.load(Ordering::SeqCst) != 0 {
                    stopper.stop();
                }
            },
        );
        assert!(matches!(outcome, Outcome::Stopped));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    #[test]
    fn stop_from_another_thread_ends_a_silent_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let stopper = stop.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            stopper.stop();
        });
        let outcome = run_ps(tmp.path(), "Start-Sleep 300", &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
    }

    #[test]
    fn stop_before_the_agent_starts_means_it_never_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let stop = Stop::default();
        stop.stop();
        let script = format!("New-Item -ItemType File '{}'", marker.display());
        let outcome = run_ps(tmp.path(), &script, &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!marker.exists());
    }

    #[test]
    fn a_drive_failure_ends_only_its_attempt_and_a_caller_stop_ends_the_call() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Stop::default();
        let error = {
            // Single quotes only, as in HELPER.
            let script =
                "[Console]::Error.WriteLine('Error: FreeUsageLimitError'); Start-Sleep 300";
            let args = ["-NoProfile", "-NonInteractive", "-Command", script].map(String::from);
            let spawn = Spawn {
                program: Path::new("powershell.exe"),
                args: &args,
                root: tmp.path(),
                env: &[],
            };
            let mut opencode = Decoder::new(Protocol::Acp);
            opencode.common.agent = Some(AgentKind::OpenCode);
            opencode.start_acp(tmp.path(), Path::new("veecut"), Setup::default(), "go");
            drive_decoder(&spawn, &stop, opencode, &mut |_| {}).unwrap_err()
        };
        assert_eq!(
            error
                .downcast_ref::<Unavailable>()
                .map(|failure| failure.kind),
            Some(FailureKind::Limit)
        );
        // The failure ended that attempt, not the call: the next agent on this Stop runs.
        let ran = tmp.path().join("ran");
        let script = format!("New-Item -ItemType File '{}'", ran.display());
        let outcome = run_ps(tmp.path(), &script, &stop, |_| {});
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert!(ran.exists());
        // The caller's stop between attempts means the next one never starts.
        stop.stop();
        let later = tmp.path().join("later");
        let script = format!("New-Item -ItemType File '{}'", later.display());
        let outcome = run_ps(tmp.path(), &script, &stop, |_| {});
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(!later.exists());
    }

    #[test]
    fn an_agent_that_exits_cannot_leave_helpers_holding_its_output() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = Arc::new(AtomicU32::new(0));
        let seen = pid.clone();
        let outcome = run_ps(tmp.path(), HELPER, &Stop::default(), move |line| {
            note_helper(&seen, line)
        });
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert_gone(pid.load(Ordering::SeqCst));
    }

    #[test]
    fn the_run_environment_reaches_the_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let args = ["-NoProfile", "-Command", "$env:LEAN_PROBE"].map(String::from);
        let env = [("LEAN_PROBE", "on".to_string())];
        let spawn = Spawn {
            program: Path::new("powershell.exe"),
            args: &args,
            root: tmp.path(),
            env: &env,
        };
        let mut seen = Vec::new();
        drive(
            &spawn,
            &Stop::default(),
            Protocol::Plain,
            None,
            None,
            &mut |output| seen.push(output),
        )
        .unwrap();
        assert_eq!(seen, [Output::Answer("on".into())]);
    }

    /// A multi-line prompt reaches an agent installed by npm, whose `.cmd` shim cmd.exe would
    /// refuse to pass it to.
    #[test]
    fn a_multi_line_prompt_reaches_an_npm_installed_agent() {
        // The shim's other branch, node from the PATH; the bundled node.exe is unit-tested.
        if find_program("node").is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("npm");
        std::fs::create_dir_all(bin.join("node_modules/fake/bin")).unwrap();
        std::fs::write(
            bin.join("node_modules/fake/bin/fake.js"),
            "console.log(process.argv[2])\n",
        )
        .unwrap();
        let shim = bin.join("fake.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & set PATHEXT=%PATHEXT:;.JS;=;% & \"%_prog%\"  \"%dp0%\\node_modules\\fake\\bin\\fake.js\" %*\r\n",
        )
        .unwrap();
        let args = ["first line\nsecond \"line\" 100%".to_string()];
        let spawn = Spawn {
            program: &shim,
            args: &args,
            root: tmp.path(),
            env: &[],
        };
        let mut lines = Vec::new();
        let outcome = launch(&spawn, &Stop::default(), None, &mut |_, line| {
            lines.push(line)
        })
        .unwrap();
        assert!(matches!(outcome, Outcome::Finished(status) if status.success()));
        assert_eq!(lines, ["first line", "second \"line\" 100%"]);
    }
}
