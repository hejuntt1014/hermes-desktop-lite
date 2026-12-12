use super::{Command, Event, Size, Status, shell};
use portable_pty::{Child, MasterPty, PtySize, native_pty_system};
use std::{
    io::{ErrorKind, Read, Write},
    sync::{Arc, Mutex},
    thread,
};
use tokio::{
    sync::{Notify, mpsc},
    task::spawn_blocking,
};

fn dimensions((cols, rows): Size) -> PtySize {
    PtySize {
        cols: cols as u16,
        rows: rows as u16,
        ..Default::default()
    }
}

// Kill the shell before dropping the writer. portable-pty's Unix writer
// otherwise sends a newline and EOF, which could submit unfinished input.
struct Session {
    input: Arc<Mutex<Input>>,
    #[cfg(unix)]
    child: Box<dyn Child + Send + Sync>,
    #[cfg(windows)]
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
}

impl Session {
    fn new(
        child: Box<dyn Child + Send + Sync>,
        input: Input,
        _finished: &Arc<Notify>,
    ) -> anyhow::Result<Self> {
        let input = Arc::new(Mutex::new(input));
        #[cfg(unix)]
        {
            // Closing the slave gives the reader EOF. Retain the actual child:
            // portable-pty's cloned Unix killer only sends SIGHUP.
            Ok(Self { child, input })
        }
        #[cfg(windows)]
        {
            // ConPTY may hold the output pipe open until we drop the master.
            // Wait independently so even a silent shell's exit closes it.
            let session = Self {
                killer: child.clone_killer(),
                input,
            };
            let finished = _finished.clone();
            thread::Builder::new().spawn(move || {
                let mut child = child;
                let _ = child.wait();
                finished.notify_one();
            })?;
            Ok(session)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        #[cfg(unix)]
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        #[cfg(windows)]
        let _ = self.killer.kill();
    }
}

struct Input {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
}

impl Session {
    async fn pump(&self, mut commands: mpsc::UnboundedReceiver<Command>) {
        while let Some(command) = commands.recv().await {
            // A large paste can block. Keep the shell independently cancellable
            // while the blocking worker borrows the input handles.
            let input = self.input.clone();
            let result = spawn_blocking(move || {
                let Ok(mut input) = input.lock() else {
                    return false;
                };
                match command {
                    Command::Input(text) => input.writer.write_all(text.as_bytes()).is_ok(),
                    Command::Resize(size) => input.master.resize(dimensions(size)).is_ok(),
                    Command::Retry(_) => true,
                }
            })
            .await;
            if !matches!(result, Ok(true)) {
                break;
            }
        }
    }
}

fn read_output(mut reader: impl Read, events: mpsc::Sender<Event>) {
    let mut buf = [0; 16384];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if events
                    .blocking_send(Event::Output(buf[..n].to_vec(), false))
                    .is_err()
                {
                    return;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    // The last output may arrive after wait() reports exit.
    let _ = events.blocking_send(Event::Stopped(Status::Exited));
}

fn open(
    cwd: &str,
    ssh: Option<crate::ssh::Target>,
    size: Size,
    events: mpsc::Sender<Event>,
    finished: Arc<Notify>,
) -> anyhow::Result<Session> {
    let (cmd, ready) = match ssh {
        Some(target) => shell::ssh_command(&target, cwd),
        None => shell::command(cwd),
    };
    let pair = native_pty_system().openpty(dimensions(size))?;
    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    if events.is_closed() {
        anyhow::bail!("terminal tab closed");
    }
    let child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);
    let input = Input {
        master: pair.master,
        writer,
    };
    let session = Session::new(child, input, &finished)?;
    thread::Builder::new().spawn(move || {
        if events.blocking_send(ready).is_ok() {
            read_output(reader, events);
        }
        finished.notify_one();
    })?;
    Ok(session)
}

pub(super) async fn run(
    cwd: String,
    ssh: Option<crate::ssh::Target>,
    mut input: mpsc::UnboundedReceiver<Command>,
    events: mpsc::Sender<Event>,
) {
    let Some(Command::Resize(size)) = input.recv().await else {
        return;
    };
    let output = events.clone();
    let finished = Arc::new(Notify::new());
    let signal = finished.clone();
    let Ok(Ok(session)) = spawn_blocking(move || open(&cwd, ssh, size, output, signal)).await else {
        let _ = events.send(Event::Stopped(Status::StartFailed)).await;
        return;
    };
    tokio::select! {
        _ = events.closed() => {}
        _ = finished.notified() => {}
        _ = session.pump(input) => {}
    }
    // On Unix kill() allows a brief grace period before forcing termination.
    let _ = spawn_blocking(move || drop(session)).await;
}

#[test]
fn reader_delivers_raw_bytes_before_exit_and_skips_empty_output() {
    for bytes in [b"".as_slice(), b"\x1b[31m\xff\r\n"] {
        let (events, mut recv) = mpsc::channel(4);
        read_output(bytes, events);
        if !bytes.is_empty() {
            assert!(matches!(recv.try_recv(), Ok(Event::Output(data, false)) if data == bytes));
        }
        assert!(matches!(
            recv.try_recv(),
            Ok(Event::Stopped(Status::Exited))
        ));
        assert!(recv.try_recv().is_err());
    }
}
