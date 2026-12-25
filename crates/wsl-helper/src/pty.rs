use crossbeam_channel::{Receiver, Sender, bounded};
use protocol::{
    Frame, FrameKind, GuestPosixPath, HelperError, HelperEvent, HelperResponse, MAX_CHUNK,
    PTY_WINDOW, PtyRemote,
};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    fs::{Access, OFlags, access, fcntl_setfl},
    io::{Errno, ioctl_fionread, read, write},
    process::{self, Pid, PidfdFlags, Signal, kill_process_group},
    pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt},
    termios::{Winsize, tcgetpgrp, tcsetwinsize},
};
use std::{
    collections::VecDeque,
    env, fs, io,
    os::{
        fd::{BorrowedFd, OwnedFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    path::Path,
    process::{Child, Command, ExitStatus},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

struct Login {
    user: String,
    home: String,
    shell: String,
}

fn executable(path: &str) -> bool {
    Path::new(path).is_absolute()
        && Path::new(path).is_file()
        && access(path, Access::EXEC_OK).is_ok()
}

fn login() -> io::Result<Login> {
    let uid = process::getuid().as_raw().to_string();
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let mut user = env::var("USER")
        .or_else(|_| env::var("LOGNAME"))
        .unwrap_or_else(|_| uid.clone());
    let mut home = env::var("HOME").unwrap_or_default();
    let mut shell = "";
    for line in passwd.lines() {
        let fields: Vec<_> = line.split(':').collect();
        if let [name, _, id, _, _, dir, program] = fields[..]
            && id == uid
        {
            if !name.is_empty() {
                user = name.into();
            }
            if dir.starts_with('/') {
                home = dir.into();
            }
            shell = program;
            break;
        }
    }
    if !home.starts_with('/') {
        home = "/".into();
    }
    let fallback = env::var("SHELL").unwrap_or_default();
    let shell = [shell, &fallback, "/bin/bash", "/bin/sh"]
        .into_iter()
        .find(|path| executable(path))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no executable login shell found"))?;
    Ok(Login {
        user,
        home,
        shell: shell.into(),
    })
}

fn size(cols: u16, rows: u16, xpixel: u16, ypixel: u16) -> io::Result<Winsize> {
    if cols == 0 || rows == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "terminal columns and rows must be greater than zero",
        ));
    }
    Ok(Winsize {
        ws_col: cols,
        ws_row: rows,
        ws_xpixel: xpixel,
        ws_ypixel: ypixel,
    })
}

fn child_setup() -> io::Result<()> {
    process::setsid()?;
    // Command already dup'd the slave onto 0, 1, 2. Only async-signal-safe calls are allowed after fork.
    unsafe {
        process::ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?;
        // Ensure the login shell never inherits extra unmarked fds from the caller.
        libc::syscall(
            libc::SYS_close_range,
            3u32,
            u32::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        );
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut action.sa_mask);
        for sig in [
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGTSTP,
            libc::SIGTTIN,
            libc::SIGTTOU,
            libc::SIGPIPE,
            libc::SIGCHLD,
            libc::SIGHUP,
            libc::SIGWINCH,
        ] {
            if libc::sigaction(sig, &action, std::ptr::null_mut()) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        if libc::sigprocmask(libc::SIG_SETMASK, &action.sa_mask, std::ptr::null_mut()) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

struct Session {
    id: u32,
    child: Child,
    cwd: GuestPosixPath,
    track_local_cwd: bool,
    last_cwd_check: Option<Instant>,
    cwd_due: Option<Instant>,
    master: OwnedFd,
    pidfd: OwnedFd,
    draining: bool,
    credit: u32,
    input: VecDeque<u8>,
}

impl Session {
    fn spawn(
        id: u32,
        cwd: Option<GuestPosixPath>,
        cols: u16,
        rows: u16,
        xpixel: u16,
        ypixel: u16,
        remote: Option<PtyRemote>,
        local_bin: &Path,
    ) -> io::Result<(Self, HelperResponse)> {
        let size = size(cols, rows, xpixel, ypixel)?;
        let Login { user, home, shell } = login()?;
        let track_local_cwd = remote.is_none();
        let (mut cmd, cwd) = if let Some(remote) = remote {
            let (program, args) = remote.command(cwd.as_ref());
            let mut cmd = Command::new(program);
            cmd.current_dir(&home)
                .args(args)
                .env("PATH", search_path(local_bin, Path::new(&home))?);
            (cmd, cwd.unwrap_or_else(|| "/".try_into().unwrap()))
        } else {
            let dir = [cwd.as_ref().map(GuestPosixPath::as_str), Some(&home)]
                .into_iter()
                .flatten()
                .find(|dir| Path::new(dir).is_dir() && access(*dir, Access::EXEC_OK).is_ok())
                .unwrap_or("/");
            let mut cmd = Command::new(&shell);
            cmd.arg0(format!("-{}", shell.rsplit('/').next().unwrap()))
                .current_dir(dir);
            (
                cmd,
                GuestPosixPath::try_from(dir).map_err(io::Error::other)?,
            )
        };
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let master = openpt(flags)?;
        grantpt(&master)?;
        unlockpt(&master)?;
        let slave = ioctl_tiocgptpeer(&master, flags)?;
        tcsetwinsize(&slave, size)?;
        fcntl_setfl(&master, OFlags::NONBLOCK)?;

        cmd.env("HOME", &home)
            .env("USER", &user)
            .env("LOGNAME", user)
            .env("SHELL", &shell)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave);
        if ["LANG", "LC_ALL"]
            .iter()
            .all(|k| env::var_os(k).is_none_or(|v| v.is_empty()))
        {
            cmd.env("LANG", "C.UTF-8");
        }
        // Environment, arguments, and descriptors are prepared in the parent; the child only acquires the controlling TTY and resets signals.
        unsafe {
            cmd.pre_exec(child_setup);
        }
        let mut child = cmd.spawn()?;
        let pidfd = match process::pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
            Ok(fd) => fd,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err.into());
            }
        };
        Ok((
            Self {
                id,
                child,
                cwd: cwd.clone(),
                track_local_cwd,
                last_cwd_check: None,
                cwd_due: None,
                master,
                pidfd,
                draining: false,
                credit: PTY_WINDOW,
                input: VecDeque::new(),
            },
            HelperResponse::PtySpawned {
                pty_id: id,
                shell: cmd.get_program().to_string_lossy().into_owned(),
                cwd,
            },
        ))
    }

    fn cwd_deadline(&self) -> Option<Instant> {
        self.cwd_due.filter(|_| !self.draining)
    }

    fn check_cwd(&mut self, activity: bool) -> Option<HelperEvent> {
        if !self.track_local_cwd || self.draining {
            return None;
        }
        let now = Instant::now();
        if activity {
            // Defer a trailing-edge check 150 ms after every I/O burst so prior throttle windows never swallow a cd.
            self.cwd_due = Some(now + Duration::from_millis(150));
            if self
                .last_cwd_check
                .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_millis(150))
            {
                return None;
            }
        } else {
            self.cwd_due = None;
        }
        self.last_cwd_check = Some(now);
        let target = fs::read_link(format!("/proc/{}/cwd", self.child.id())).ok()?;
        let path = target.to_str()?;
        if path == self.cwd.as_str()
            || path.ends_with(" (deleted)")
            || !target.is_absolute()
            || !target.is_dir()
        {
            return None;
        }
        self.cwd = GuestPosixPath::try_from(path).ok()?;
        Some(HelperEvent::PtyCwdChanged {
            pty_id: self.id,
            cwd: self.cwd.clone(),
        })
    }

    fn interest(&self) -> PollFlags {
        let mut flags = PollFlags::empty();
        if self.credit != 0 {
            flags |= PollFlags::IN;
        }
        if !self.input.is_empty() {
            flags |= PollFlags::OUT;
        }
        flags
    }

    fn flush_input(&mut self) -> io::Result<()> {
        while !self.input.is_empty() {
            match write(&self.master, self.input.as_slices().0) {
                Ok(0) | Err(Errno::AGAIN) => break,
                Ok(n) => {
                    self.input.drain(..n);
                }
                Err(Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        if self.input.is_empty() && self.input.capacity() > MAX_CHUNK {
            self.input = VecDeque::new();
        }
        Ok(())
    }

    fn read_output(&mut self, buf: &mut [u8]) -> io::Result<Option<Frame>> {
        let limit = buf.len().min(self.credit as usize);
        if limit == 0 {
            return Ok(None);
        }
        match read(&self.master, &mut buf[..limit]) {
            Ok(0) | Err(Errno::AGAIN | Errno::INTR | Errno::IO) => Ok(None),
            Ok(n) => {
                self.credit -= n as u32;
                Ok(Some(Frame::new(
                    FrameKind::PtyData,
                    self.id,
                    buf[..n].to_vec(),
                )))
            }
            Err(e) => Err(e.into()),
        }
    }

    fn finish(self, deadline: Instant) -> io::Result<Frame> {
        let Self {
            mut child,
            master,
            id,
            ..
        } = self;
        let group = Pid::from_child(&child);
        if let Some(status) = child.try_wait()? {
            return exited(id, status);
        }
        // Job control may place the foreground process in its own process group. Hang it up first so the shell can reap it.
        if let Ok(fg) = tcgetpgrp(&master)
            && fg != group
            && fg != Pid::INIT
        {
            let _ = kill_process_group(fg, Signal::HUP);
            let end = deadline.min(Instant::now() + Duration::from_millis(10));
            while Instant::now() < end && process::test_kill_process_group(fg).is_ok() {
                thread::sleep(Duration::from_millis(1));
            }
            if tcgetpgrp(&master) == Ok(fg) {
                let _ = kill_process_group(fg, Signal::KILL);
            }
        }
        drop(master);
        let _ = kill_process_group(group, Signal::HUP);
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait()? {
                return exited(id, status);
            }
            thread::sleep(Duration::from_millis(1));
        }
        let _ = kill_process_group(group, Signal::KILL);
        exited(id, child.wait()?)
    }
}

fn exited(pty_id: u32, status: ExitStatus) -> io::Result<Frame> {
    Frame::json(
        FrameKind::PushEvent,
        0,
        &HelperEvent::PtyExited {
            pty_id,
            exit_code: status.code(),
            signal: status.signal(),
        },
    )
}

pub fn search_path(local_bin: &Path, home: &Path) -> io::Result<std::ffi::OsString> {
    let path = env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    env::join_paths(
        [local_bin.to_owned(), home.join(".local/bin")]
            .into_iter()
            .chain(env::split_paths(&path)),
    )
    .map_err(io::Error::other)
}

pub const LOCAL_BIN: &str = "/usr/local/bin";

pub enum Action {
    Spawn(u32, Option<GuestPosixPath>, u16, u16, u16, u16, Option<PtyRemote>),
    Resize(u32, u32, u16, u16, u16, u16),
    Close(u32, u32),
    Data(u32, Vec<u8>),
    Credit(u32, u32),
}

#[derive(Clone)]
pub struct Control {
    actions: Sender<Action>,
    stopped: Sender<io::Result<()>>,
    wake: Arc<OwnedFd>,
}

impl Control {
    pub fn send(&self, action: Action) -> io::Result<()> {
        self.actions
            .send(action)
            .map_err(|_| io::Error::other("terminal manager stopped"))?;
        self.wake()
    }

    fn wake(&self) -> io::Result<()> {
        write(&*self.wake, &1u64.to_ne_bytes())?;
        Ok(())
    }

    pub fn stop(&self, result: io::Result<()>) {
        let _ = self.stopped.try_send(result);
        let _ = self.wake();
    }
}

pub struct Pool {
    actions: Receiver<Action>,
    stopped: Receiver<io::Result<()>>,
    wake: Arc<OwnedFd>,
    out: Sender<Frame>,
    sessions: Vec<Session>,
    next: u32,
}

const GRACE: Duration = Duration::from_millis(25);

impl Pool {
    pub fn new(out: Sender<Frame>) -> io::Result<(Self, Control)> {
        let (tx, actions) = bounded(32);
        let (stop, stopped) = bounded(1);
        let wake = Arc::new(eventfd(0, EventfdFlags::CLOEXEC)?);
        let control = Control {
            actions: tx,
            stopped: stop,
            wake: wake.clone(),
        };
        Ok((
            Self {
                actions,
                stopped,
                wake,
                out,
                sessions: vec![],
                next: 1,
            },
            control,
        ))
    }

    fn emit(&self, mut frame: Frame) {
        // The host may stop reading stdout and close stdin simultaneously; never let a full output queue delay cleanup.
        while self.stopped.is_empty() {
            match self.out.send_timeout(frame, Duration::from_millis(5)) {
                Ok(()) => break,
                Err(crossbeam_channel::SendTimeoutError::Timeout(f)) => frame = f,
                Err(_) => break,
            }
        }
    }

    fn respond(&self, id: u32, result: io::Result<HelperResponse>) -> io::Result<()> {
        let reply = result.unwrap_or_else(|e| {
            HelperResponse::Error(HelperError::Io {
                message: e.to_string(),
            })
        });
        self.emit(Frame::json(FrameKind::RpcResponse, id, &reply)?);
        Ok(())
    }

    fn handle(&mut self, action: Action) -> io::Result<()> {
        let find = |id| self.sessions.iter().position(|s| s.id == id);
        match action {
            Action::Spawn(req, cwd, cols, rows, xpixel, ypixel, remote) => {
                let id = self.next;
                let result = Session::spawn(
                    id,
                    cwd,
                    cols,
                    rows,
                    xpixel,
                    ypixel,
                    remote,
                    Path::new(LOCAL_BIN),
                )
                .map(|(session, reply)| {
                    self.next = id.wrapping_add(1).max(1);
                    self.sessions.push(session);
                    reply
                });
                self.respond(req, result)?;
            }
            Action::Resize(req, id, cols, rows, xpixel, ypixel) => {
                let result = find(id)
                    .ok_or_else(|| io::Error::other("terminal has exited"))
                    .and_then(|i| {
                        tcsetwinsize(&self.sessions[i].master, size(cols, rows, xpixel, ypixel)?)?;
                        Ok(HelperResponse::Ack)
                    });
                self.respond(req, result)?;
            }
            Action::Close(req, id) => {
                let event = find(id)
                    .map(|i| self.sessions.swap_remove(i).finish(Instant::now() + GRACE))
                    .transpose()?;
                self.respond(req, Ok(HelperResponse::Ack))?;
                if let Some(event) = event {
                    self.emit(event);
                }
            }
            Action::Data(id, bytes) => {
                if let Some(i) = find(id)
                    && !self.sessions[i].draining
                {
                    let session = &mut self.sessions[i];
                    session.input.extend(bytes);
                    let _ = session.flush_input();
                    self.check_cwd(i, true)?;
                }
            }
            Action::Credit(id, delta) => {
                if let Some(i) = find(id) {
                    let s = &mut self.sessions[i];
                    s.credit = s.credit.saturating_add(delta).min(PTY_WINDOW);
                }
            }
        }
        Ok(())
    }

    fn check_cwd(&mut self, index: usize, activity: bool) -> io::Result<()> {
        if let Some(event) = self.sessions[index].check_cwd(activity) {
            self.emit(Frame::json(FrameKind::PushEvent, 0, &event)?);
        }
        Ok(())
    }

    pub fn run(mut self) -> io::Result<()> {
        let mut buf = vec![0; MAX_CHUNK];
        while self.stopped.is_empty() {
            let now = Instant::now();
            let mut deadline = None;
            for i in 0..self.sessions.len() {
                if let Some(due) = self.sessions[i].cwd_deadline() {
                    if due <= now {
                        self.check_cwd(i, false)?;
                    } else {
                        deadline = Some(due.min(deadline.unwrap_or(due)));
                    }
                }
            }
            let mut fds = vec![PollFd::new(&*self.wake, PollFlags::IN)];
            let mut indices = Vec::with_capacity(self.sessions.len());
            for (i, s) in self.sessions.iter().enumerate() {
                // An exited pidfd and hung-up master stay readable; wait only for the host to return credit.
                if s.draining && s.credit == 0 && ioctl_fionread(&s.master).unwrap_or(0) != 0 {
                    continue;
                }
                indices.push(i);
                fds.push(PollFd::new(&s.master, s.interest()));
                fds.push(PollFd::new(&s.pidfd, PollFlags::IN));
            }
            let timeout = deadline
                .map(|t| Timespec::try_from(t.saturating_duration_since(Instant::now())).unwrap());
            match poll(&mut fds, timeout.as_ref()) {
                Err(Errno::INTR) => continue,
                result => {
                    result?;
                }
            }
            let ready: Vec<_> = fds.iter().map(PollFd::revents).collect();
            if !ready[0].is_empty() {
                read(&*self.wake, &mut [0; 8])?;
            }
            // Emit at most one frame per terminal per poll turn. Reverse removal preserves unvisited indices.
            for (i, pair) in indices.into_iter().zip(ready[1..].chunks_exact(2)).rev() {
                let events = pair[0];
                let dead = !pair[1].is_empty();
                if events.is_empty() && !dead {
                    continue;
                }
                let s = &mut self.sessions[i];
                if events.contains(PollFlags::OUT) {
                    let _ = s.flush_input();
                }
                if let Some(data) = s.read_output(&mut buf)? {
                    self.emit(data);
                    self.check_cwd(i, true)?;
                } else if dead || events.intersects(PollFlags::HUP | PollFlags::ERR) {
                    if s.credit == 0 && ioctl_fionread(&s.master).unwrap_or(0) != 0 {
                        s.draining = s.child.try_wait()?.is_some();
                        continue;
                    }
                    let event = self
                        .sessions
                        .swap_remove(i)
                        .finish(Instant::now() + GRACE)?;
                    self.emit(event);
                }
            }
            for _ in 0..self.actions.len() {
                if !self.stopped.is_empty() {
                    break;
                }
                if let Ok(action) = self.actions.try_recv() {
                    self.handle(action)?;
                }
            }
        }
        self.stopped.recv().unwrap_or(Ok(()))
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let deadline = Instant::now() + GRACE;
        for session in self.sessions.drain(..) {
            let _ = session.finish(deadline);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{RemoteTransport, SshTarget};
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn local_bin_wins_and_remote_pty_never_reports_local_home() {
        let bin = tempfile::tempdir_in("/tmp").unwrap();
        let path = bin.path();
        let dir = path.join("a' $(echo BAD); test");
        fs::create_dir(&dir).unwrap();
        for (name, script) in [
            (
                "mosh",
                r#"test "$1" = -- && test "$2" = home && test "$3" = sh || exit 2
shift 2
exec "$@""#,
            ),
            (
                "ssh",
                r#"test "$1" = -t && test "$2" = -- && test "$3" = home || exit 3
exec /bin/sh -c "$4""#,
            ),
            (
                "tmux",
                r#"printf 'RUN:%s\n' "$*"
read -r end"#,
            ),
        ] {
            let p = path.join(name);
            fs::write(&p,format!("#!/bin/sh\ntest \"$PWD\" = \"$HOME\" || test \"$0\" = '{}/tmux' || exit 4\n{script}\n",path.display())).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for transport in [RemoteTransport::Mosh, RemoteTransport::Ssh] {
            let remote = PtyRemote {
                host: SshTarget::try_from("home".to_owned()).unwrap(),
                transport,
                tmux_session: Some("home-2".to_string().try_into().unwrap()),
            };
            let cwd: GuestPosixPath = dir.to_str().unwrap().try_into().unwrap();
            let (mut s, reply) =
                Session::spawn(1, Some(cwd.clone()), 90, 24, 900, 480, Some(remote), path).unwrap();
            assert!(matches!(reply,HelperResponse::PtySpawned{cwd:path,..} if path==cwd));
            let ws = rustix::termios::tcgetwinsize(&s.master).unwrap();
            assert_eq!((ws.ws_col, ws.ws_row, ws.ws_xpixel, ws.ws_ypixel), (90, 24, 900, 480));
            assert!(s.check_cwd(true).is_none() && s.cwd_deadline().is_none());
            let mut fds = [PollFd::new(&s.master, PollFlags::IN)];
            poll(&mut fds, Some(&Duration::from_secs(3).try_into().unwrap())).unwrap();
            let part = s.read_output(&mut [0; 4096]).unwrap().unwrap();
            assert_eq!(
                String::from_utf8(part.payload).unwrap().trim(),
                format!("RUN:new-session -A -s home-2 -c {}", dir.display())
            );
            s.finish(Instant::now() + GRACE).unwrap();
        }
    }
}
