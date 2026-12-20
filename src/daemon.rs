//! Daemon de sesiones PTY persistentes, accesible remotamente mediante SSH.

use std::io;

#[cfg(unix)]
mod unix {
    use crossterm::event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyModifiers,
    };
    use crossterm::execute;
    use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
    use serde::{de::DeserializeOwned, Deserialize, Serialize};
    use std::collections::{HashMap, VecDeque};
    use std::fs::OpenOptions;
    use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::{Child as SshChild, ChildStdin, ChildStdout, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, SyncSender, TrySendError};
    use std::sync::{Arc, Mutex, Weak};
    use std::thread;
    use std::time::{Duration, Instant};

    const MAX_SESSIONS: usize = 128;
    const MAX_OUTPUT: usize = 192 * 1024;
    const MAX_FRAME: usize = 1024 * 1024;
    const MAX_ARGS: usize = 256;
    const MAX_ARG_BYTES: usize = 64 * 1024;
    const MAX_INPUT_BYTES: usize = 64 * 1024;
    const OUTPUT_QUEUE: usize = 32;

    #[derive(Debug, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Request {
        Ping,
        Shutdown,
        List,
        Create {
            title: String,
            cwd: String,
            argv: Vec<String>,
            rows: u16,
            cols: u16,
        },
        Recover {
            id: i64,
            rows: u16,
            cols: u16,
        },
        Attach {
            id: i64,
        },
        Input {
            id: i64,
            bytes: Vec<u8>,
        },
        Resize {
            id: i64,
            rows: u16,
            cols: u16,
        },
        Detach,
        Kill {
            id: i64,
        },
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Response {
        Ok,
        Error {
            message: String,
        },
        Sessions {
            sessions: Vec<SessionInfo>,
        },
        Created {
            session: SessionInfo,
        },
        Recovered {
            previous_id: i64,
            session: SessionInfo,
        },
        Attached {
            replay: Vec<u8>,
            exit_code: Option<i32>,
            #[serde(default)]
            interrupted: bool,
        },
        Output {
            bytes: Vec<u8>,
        },
        Exited {
            code: Option<i32>,
        },
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub(crate) struct SessionInfo {
        pub(crate) id: i64,
        pub(crate) title: String,
        pub(crate) cwd: String,
        pub(crate) command: String,
        pub(crate) exit_code: Option<i32>,
        #[serde(default)]
        pub(crate) interrupted: bool,
    }

    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct ArchivedSession {
        info: SessionInfo,
        history: Vec<u8>,
        #[serde(default)]
        argv: Vec<String>,
    }

    struct SessionArchive {
        dir: PathBuf,
        sessions: Mutex<HashMap<i64, ArchivedSession>>,
    }

    impl SessionArchive {
        fn open(dir: PathBuf) -> io::Result<Arc<Self>> {
            std::fs::create_dir_all(&dir)?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
            let mut sessions = HashMap::new();
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                if !entry.file_type()?.is_file()
                    || entry.path().extension().and_then(|ext| ext.to_str()) != Some("json")
                {
                    continue;
                }
                let archived: ArchivedSession =
                    serde_json::from_slice(&std::fs::read(entry.path())?).map_err(other)?;
                if archived.history.len() > MAX_OUTPUT {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "el historial PTY archivado supera el límite permitido",
                    ));
                }
                sessions.insert(archived.info.id, archived);
            }
            let archive = Arc::new(Self {
                dir,
                sessions: Mutex::new(sessions),
            });
            let stale: Vec<_> = archive
                .list()
                .into_iter()
                .filter(|session| session.info.exit_code.is_none() && !session.info.interrupted)
                .collect();
            for mut session in stale {
                session.info.interrupted = true;
                archive.save(session)?;
            }
            Ok(archive)
        }

        fn get(&self, id: i64) -> Option<ArchivedSession> {
            self.sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(&id)
                .cloned()
        }

        fn remove(&self, id: i64) -> io::Result<()> {
            match std::fs::remove_file(self.dir.join(format!("{id}.json"))) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            self.sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&id);
            Ok(())
        }

        fn list(&self) -> Vec<ArchivedSession> {
            let mut sessions: Vec<_> = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .values()
                .cloned()
                .collect();
            sessions.sort_by_key(|session| session.info.id);
            sessions
        }

        fn save(&self, session: ArchivedSession) -> io::Result<()> {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let id = session.info.id;
            let bytes = serde_json::to_vec(&session).map_err(other)?;
            let path = self.dir.join(format!("{id}.json"));
            let temporary = self.dir.join(format!(".{id}.tmp-{}", std::process::id()));
            std::fs::write(&temporary, bytes)?;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
            std::fs::rename(temporary, path)?;
            sessions.insert(id, session);
            Ok(())
        }
    }

    struct OutputState {
        info: SessionInfo,
        argv: Vec<String>,
        history: VecDeque<u8>,
        subscribers: Vec<SyncSender<Response>>,
        exit_code: Option<i32>,
        exit_pending: bool,
        exit_sent: bool,
        reader_done: bool,
        archive: Option<Arc<SessionArchive>>,
        last_persist: Instant,
    }

    struct ManagedSession {
        info: SessionInfo,
        master: Mutex<Box<dyn MasterPty + Send>>,
        writer: Mutex<Box<dyn Write + Send>>,
        child: Mutex<Box<dyn Child + Send + Sync>>,
        output: Arc<Mutex<OutputState>>,
    }

    impl Drop for ManagedSession {
        fn drop(&mut self) {
            if let Ok(child) = self.child.get_mut() {
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
    }

    struct Manager {
        sessions: Mutex<HashMap<i64, Arc<ManagedSession>>>,
        archive: Option<Arc<SessionArchive>>,
    }

    impl Default for Manager {
        fn default() -> Self {
            Self {
                sessions: Mutex::new(HashMap::new()),
                archive: None,
            }
        }
    }

    impl Manager {
        fn create(
            &self,
            title: String,
            cwd: &Path,
            argv: &[String],
            rows: u16,
            cols: u16,
        ) -> io::Result<SessionInfo> {
            validate_argv(argv)?;
            if !cwd.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "la carpeta remota no existe o no es un directorio",
                ));
            }
            let cwd = std::fs::canonicalize(cwd)?;
            let pair = native_pty_system()
                .openpty(PtySize {
                    rows: rows.clamp(2, 500),
                    cols: cols.clamp(10, 500),
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(other)?;
            let mut command = CommandBuilder::new(&argv[0]);
            command.args(argv.iter().skip(1));
            command.cwd(&cwd);
            command.env("TERM", "xterm-256color");
            command.env("COLORTERM", "truecolor");
            if let Some(path) = crate::agents::tool_path() {
                command.env("PATH", path);
            }
            let child = pair.slave.spawn_command(command).map_err(other)?;
            drop(pair.slave);
            let mut reader = pair.master.try_clone_reader().map_err(other)?;
            let writer = pair.master.take_writer().map_err(other)?;
            let id = crate::persist::new_session_id();
            let info = SessionInfo {
                id,
                title: if title.trim().is_empty() {
                    argv[0].clone()
                } else {
                    title
                },
                cwd: cwd.to_string_lossy().into_owned(),
                command: argv.join(" "),
                exit_code: None,
                interrupted: false,
            };
            let archive = self.archive.clone();
            if let Some(archive) = &archive {
                archive.save(ArchivedSession {
                    info: info.clone(),
                    history: Vec::new(),
                    argv: argv.to_vec(),
                })?;
            }
            let output = Arc::new(Mutex::new(OutputState {
                info: info.clone(),
                argv: argv.to_vec(),
                history: VecDeque::new(),
                subscribers: Vec::new(),
                exit_code: None,
                exit_pending: false,
                exit_sent: false,
                reader_done: false,
                archive,
                last_persist: Instant::now(),
            }));
            let session = Arc::new(ManagedSession {
                info: info.clone(),
                master: Mutex::new(pair.master),
                writer: Mutex::new(writer),
                child: Mutex::new(child),
                output: Arc::clone(&output),
            });
            {
                let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                if sessions.len() >= MAX_SESSIONS {
                    drop(sessions);
                    if let Some(archive) = &self.archive {
                        archive.remove(id)?;
                    }
                    return Err(io::Error::other(format!(
                        "máximo {MAX_SESSIONS} sesiones simultáneas"
                    )));
                }
                sessions.insert(id, Arc::clone(&session));
            }
            thread::spawn(move || {
                let mut buffer = [0u8; 16 * 1024];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                        Ok(n) => publish_output(&output, &buffer[..n]),
                    }
                }
                finish_reader(&output);
            });
            let weak = Arc::downgrade(&session);
            thread::spawn(move || monitor_child(weak));
            Ok(info)
        }

        fn recover(&self, id: i64, rows: u16, cols: u16) -> io::Result<SessionInfo> {
            if self.get(id).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "la sesión sigue activa; usa attach en lugar de recover",
                ));
            }
            let archived = self
                .archived(id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "sesión desconocida"))?;
            if !archived.info.interrupted || archived.info.exit_code.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "solo se pueden recuperar sesiones interrumpidas",
                ));
            }
            if archived.argv.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "esta sesión no guardó sus argumentos y no se puede reiniciar automáticamente",
                ));
            }
            let title = format!("{} (recuperada)", archived.info.title);
            self.create(
                title,
                Path::new(&archived.info.cwd),
                &archived.argv,
                rows,
                cols,
            )
        }

        fn get(&self, id: i64) -> Option<Arc<ManagedSession>> {
            self.sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .cloned()
        }

        fn list(&self) -> Vec<SessionInfo> {
            let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let mut result: Vec<_> = sessions
                .values()
                .map(|session| {
                    let mut info = session.info.clone();
                    info.exit_code = session
                        .output
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .exit_code;
                    info
                })
                .collect();
            if let Some(archive) = &self.archive {
                result.extend(
                    archive
                        .list()
                        .into_iter()
                        .filter(|archived| !sessions.contains_key(&archived.info.id))
                        .map(|archived| archived.info),
                );
            }
            result.sort_by_key(|session| session.id);
            result
        }

        fn archived(&self, id: i64) -> Option<ArchivedSession> {
            self.archive.as_ref().and_then(|archive| archive.get(id))
        }

        fn kill(&self, id: i64) -> io::Result<()> {
            let session = self
                .get(id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "sesión desconocida"))?;
            let mut child = session.child.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(child.try_wait(), Ok(None)) {
                child.kill().map_err(other)?;
                let status = child.wait().map_err(other)?;
                publish_exit(&session.output, Some(status.exit_code() as i32));
            }
            Ok(())
        }

        fn stop_all(&self) {
            let ids: Vec<_> = self
                .sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keys()
                .copied()
                .collect();
            for id in ids {
                let _ = self.kill(id);
            }
        }
    }

    fn validate_argv(argv: &[String]) -> io::Result<()> {
        if argv.is_empty() || argv.len() > MAX_ARGS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("el comando debe tener entre 1 y {MAX_ARGS} argumentos"),
            ));
        }
        if argv
            .iter()
            .any(|arg| arg.is_empty() || arg.len() > MAX_ARG_BYTES)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "argumento vacío o demasiado largo",
            ));
        }
        Ok(())
    }

    fn publish_output(output: &Mutex<OutputState>, bytes: &[u8]) {
        let mut state = output.lock().unwrap_or_else(|e| e.into_inner());
        state.history.extend(bytes.iter().copied());
        while state.history.len() > MAX_OUTPUT {
            state.history.pop_front();
        }
        let response = Response::Output {
            bytes: bytes.to_vec(),
        };
        let mut delivered = 0;
        let mut dropped = 0;
        state
            .subscribers
            .retain(|subscriber| match subscriber.try_send(response.clone()) {
                Ok(()) => {
                    delivered += 1;
                    true
                }
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                    dropped += 1;
                    false
                }
            });
        trace_event(format!(
            "pty-output bytes={} delivered={delivered} dropped={dropped}",
            bytes.len()
        ));
        persist_output(&mut state, false);
    }

    fn publish_exit(output: &Mutex<OutputState>, code: Option<i32>) {
        let mut state = output.lock().unwrap_or_else(|e| e.into_inner());
        state.exit_code = code;
        state.exit_pending = true;
        persist_output(&mut state, true);
        send_exit_if_drained(&mut state);
    }

    fn persist_output(state: &mut OutputState, force: bool) {
        let Some(archive) = &state.archive else {
            return;
        };
        if !force && state.last_persist.elapsed() < Duration::from_millis(250) {
            return;
        }
        state.last_persist = Instant::now();
        let mut info = state.info.clone();
        info.exit_code = state.exit_code;
        let history = state.history.iter().copied().collect();
        let _ = archive.save(ArchivedSession {
            info,
            history,
            argv: state.argv.clone(),
        });
    }

    fn finish_reader(output: &Mutex<OutputState>) {
        let mut state = output.lock().unwrap_or_else(|e| e.into_inner());
        state.reader_done = true;
        send_exit_if_drained(&mut state);
    }

    fn send_exit_if_drained(state: &mut OutputState) {
        if !state.reader_done || !state.exit_pending || state.exit_sent {
            return;
        }
        let response = Response::Exited {
            code: state.exit_code,
        };
        state
            .subscribers
            .retain(|subscriber| match subscriber.try_send(response.clone()) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
            });
        state.exit_sent = true;
    }

    fn monitor_child(session: Weak<ManagedSession>) {
        loop {
            thread::sleep(Duration::from_millis(100));
            let Some(session) = session.upgrade() else {
                return;
            };
            let status = session
                .child
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .try_wait();
            match status {
                Ok(Some(status)) => {
                    publish_exit(&session.output, Some(status.exit_code() as i32));
                    return;
                }
                Ok(None) => {}
                Err(_) => {
                    publish_exit(&session.output, None);
                    return;
                }
            }
        }
    }

    fn other(error: impl std::fmt::Display) -> io::Error {
        io::Error::other(error.to_string())
    }

    fn trace_event(event: impl std::fmt::Display) {
        if std::env::var_os("ZK_DAEMON_TRACE").is_none() {
            return;
        }
        let path = crate::persist::data_dir().join("daemon-test-trace.log");
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "pid={} {event}", std::process::id());
        }
    }

    fn socket_path() -> PathBuf {
        crate::persist::data_dir().join("daemon.sock")
    }

    fn keeper_socket_path() -> PathBuf {
        crate::persist::data_dir().join("daemon-keeper.sock")
    }

    fn read_message<R: BufRead, T: DeserializeOwned>(reader: &mut R) -> io::Result<Option<T>> {
        let mut bytes = Vec::new();
        let read = reader
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut bytes)?;
        if read == 0 {
            return Ok(None);
        }
        if bytes.len() > MAX_FRAME || !bytes.ends_with(b"\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mensaje remoto demasiado grande o incompleto",
            ));
        }
        serde_json::from_slice(&bytes).map(Some).map_err(other)
    }

    fn write_message<W: Write, T: Serialize>(writer: &mut W, value: &T) -> io::Result<()> {
        serde_json::to_writer(&mut *writer, value).map_err(other)?;
        writer.write_all(b"\n")?;
        writer.flush()
    }

    fn response_error(error: impl std::fmt::Display) -> Response {
        Response::Error {
            message: error.to_string(),
        }
    }

    fn serve_connection(
        stream: UnixStream,
        manager: Arc<Manager>,
        shutdown: Arc<AtomicBool>,
    ) -> io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut writer = BufWriter::new(stream);
        let Some(request) = read_message::<_, Request>(&mut reader)? else {
            return Ok(());
        };
        let kind = match &request {
            Request::Ping => "ping",
            Request::Shutdown => "shutdown",
            Request::List => "list",
            Request::Create { .. } => "create",
            Request::Recover { .. } => "recover",
            Request::Kill { .. } => "kill",
            Request::Attach { .. } => "attach",
            Request::Input { .. } => "input",
            Request::Resize { .. } => "resize",
            Request::Detach => "detach",
        };
        trace_event(format!("serve-request type={kind}"));
        match request {
            Request::Ping => write_message(&mut writer, &Response::Ok),
            Request::Shutdown => {
                write_message(&mut writer, &Response::Ok)?;
                shutdown.store(true, Ordering::Release);
                manager.stop_all();
                Ok(())
            }
            Request::List => write_message(
                &mut writer,
                &Response::Sessions {
                    sessions: manager.list(),
                },
            ),
            Request::Create {
                title,
                cwd,
                argv,
                rows,
                cols,
            } => {
                let response = match manager.create(title, Path::new(&cwd), &argv, rows, cols) {
                    Ok(session) => Response::Created { session },
                    Err(error) => response_error(error),
                };
                let result = write_message(&mut writer, &response);
                trace_event(format!("serve-create-response success={}", result.is_ok()));
                result
            }
            Request::Recover { id, rows, cols } => {
                let response = match manager.recover(id, rows, cols) {
                    Ok(session) => Response::Recovered {
                        previous_id: id,
                        session,
                    },
                    Err(error) => response_error(error),
                };
                write_message(&mut writer, &response)
            }
            Request::Kill { id } => {
                let response = match manager.kill(id) {
                    Ok(()) => Response::Ok,
                    Err(error) => response_error(error),
                };
                write_message(&mut writer, &response)
            }
            Request::Attach { id } => {
                if let Some(session) = manager.get(id) {
                    attach_connection(reader, writer, session)
                } else if let Some(session) = manager.archived(id) {
                    write_message(
                        &mut writer,
                        &Response::Attached {
                            replay: session.history,
                            exit_code: session.info.exit_code,
                            interrupted: session.info.interrupted,
                        },
                    )
                } else {
                    write_message(&mut writer, &response_error("sesión desconocida"))
                }
            }
            Request::Input { .. } | Request::Resize { .. } | Request::Detach => write_message(
                &mut writer,
                &response_error("operación fuera de una sesión adjunta"),
            ),
        }
    }

    fn attach_connection(
        mut reader: BufReader<UnixStream>,
        mut writer: BufWriter<UnixStream>,
        session: Arc<ManagedSession>,
    ) -> io::Result<()> {
        let (subscriber, receiver) = mpsc::sync_channel(OUTPUT_QUEUE);
        let (replay, exit_code, interrupted) = {
            let mut output = session.output.lock().unwrap_or_else(|e| e.into_inner());
            let replay: Vec<u8> = output.history.iter().copied().collect();
            let exit_code = if output.exit_sent {
                output.exit_code
            } else {
                None
            };
            let interrupted = output.info.interrupted;
            output.subscribers.push(subscriber);
            (replay, exit_code, interrupted)
        };
        trace_event(format!(
            "attach id={} replay_bytes={} exit_code={exit_code:?} interrupted={interrupted}",
            session.info.id,
            replay.len()
        ));
        write_message(
            &mut writer,
            &Response::Attached {
                replay,
                exit_code,
                interrupted,
            },
        )?;
        if exit_code.is_some() || interrupted {
            return Ok(());
        }
        let (control_tx, control_rx) = mpsc::channel();
        let session_id = session.info.id;
        thread::spawn(move || loop {
            match read_message::<_, Request>(&mut reader) {
                Ok(Some(request)) => {
                    let kind = match &request {
                        Request::Input { .. } => "input",
                        Request::Resize { .. } => "resize",
                        Request::Detach => "detach",
                        _ => "other",
                    };
                    trace_event(format!("control-request id={session_id} type={kind}"));
                    if control_tx.send(Some(request)).is_err() {
                        break;
                    }
                }
                Ok(None) | Err(_) => {
                    trace_event(format!("control-close id={session_id}"));
                    let _ = control_tx.send(None);
                    break;
                }
            }
        });

        let mut detached = false;
        while !detached {
            match control_rx.try_recv() {
                Ok(Some(Request::Input { id, bytes })) if id == session.info.id => {
                    if bytes.len() > MAX_INPUT_BYTES {
                        write_message(&mut writer, &response_error("entrada demasiado grande"))?;
                        continue;
                    }
                    let result = session
                        .writer
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .write_all(&bytes);
                    trace_event(format!(
                        "input-write id={id} bytes={} success={}",
                        bytes.len(),
                        result.is_ok()
                    ));
                    if let Err(error) = result {
                        write_message(&mut writer, &response_error(error))?;
                    }
                }
                Ok(Some(Request::Resize { id, rows, cols })) if id == session.info.id => {
                    let result = session
                        .master
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .resize(PtySize {
                            rows: rows.clamp(2, 500),
                            cols: cols.clamp(10, 500),
                            pixel_width: 0,
                            pixel_height: 0,
                        });
                    if let Err(error) = result {
                        write_message(&mut writer, &response_error(error))?;
                    }
                }
                Ok(Some(Request::Detach)) | Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    detached = true;
                }
                Ok(Some(_)) => {
                    write_message(
                        &mut writer,
                        &response_error("operación no válida en sesión"),
                    )?;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            match receiver.recv_timeout(Duration::from_millis(25)) {
                Ok(response) => {
                    let output_bytes = match &response {
                        Response::Output { bytes } => Some(bytes.len()),
                        _ => None,
                    };
                    let exited = matches!(response, Response::Exited { .. });
                    let result = write_message(&mut writer, &response);
                    if let Some(bytes) = output_bytes {
                        trace_event(format!(
                            "attach-output id={} bytes={bytes} success={}",
                            session.info.id,
                            result.is_ok()
                        ));
                    }
                    result?;
                    if exited {
                        detached = true;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => detached = true,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        Ok(())
    }

    fn serve_frontend() -> io::Result<()> {
        let dir = crate::persist::data_dir();
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let socket = socket_path();
        let listener = bind_private_socket(&socket)?;
        let shutdown = Arc::new(AtomicBool::new(false));
        while !shutdown.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let shutdown = Arc::clone(&shutdown);
                    thread::spawn(move || {
                        let _ = serve_frontend_connection(stream, shutdown);
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        }
        drop(listener);
        let _ = std::fs::remove_file(socket);
        Ok(())
    }

    fn serve_frontend_connection(stream: UnixStream, shutdown: Arc<AtomicBool>) -> io::Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut writer = BufWriter::new(stream);
        let Some(request) = read_message::<_, Request>(&mut reader)? else {
            return Ok(());
        };
        match request {
            Request::Ping => write_message(&mut writer, &Response::Ok),
            Request::Shutdown => {
                write_message(&mut writer, &Response::Ok)?;
                shutdown.store(true, Ordering::Release);
                Ok(())
            }
            request => {
                let mut keeper = UnixStream::connect(keeper_socket_path())?;
                write_message(&mut keeper, &request)?;
                let mut keeper_reader = BufReader::new(keeper.try_clone()?);
                let mut client_writer = writer.into_inner().map_err(other)?;
                thread::spawn(move || {
                    let _ = io::copy(&mut reader, &mut keeper);
                    let _ = keeper.shutdown(std::net::Shutdown::Write);
                });
                io::copy(&mut keeper_reader, &mut client_writer)?;
                client_writer.flush()
            }
        }
    }

    fn bind_private_socket(socket: &Path) -> io::Result<UnixListener> {
        if let Ok(metadata) = std::fs::symlink_metadata(socket) {
            if !metadata.file_type().is_socket() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} existe y no es un socket", socket.display()),
                ));
            }
            if UnixStream::connect(socket).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "el daemon ya está activo",
                ));
            }
            std::fs::remove_file(socket)?;
        }
        let listener = UnixListener::bind(socket)?;
        std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(listener)
    }

    fn serve_keeper() -> io::Result<()> {
        let dir = crate::persist::data_dir();
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let socket = keeper_socket_path();
        let listener = bind_private_socket(&socket)?;
        let archive = SessionArchive::open(dir.join("daemon-sessions"))?;
        let manager = Arc::new(Manager {
            sessions: Mutex::new(HashMap::new()),
            archive: Some(archive),
        });
        let shutdown = Arc::new(AtomicBool::new(false));
        while !shutdown.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let manager = Arc::clone(&manager);
                    let shutdown = Arc::clone(&shutdown);
                    thread::spawn(move || {
                        let _ = serve_connection(stream, manager, shutdown);
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        }
        manager.stop_all();
        drop(listener);
        let _ = std::fs::remove_file(socket);
        Ok(())
    }

    fn call_local(request: &Request) -> io::Result<Response> {
        call_socket(&socket_path(), request)
    }

    fn call_socket(socket: &Path, request: &Request) -> io::Result<Response> {
        let mut stream = UnixStream::connect(socket)?;
        write_message(&mut stream, request)?;
        let mut reader = BufReader::new(stream);
        read_message(&mut reader)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "el daemon cerró la conexión")
        })
    }

    fn start_service(command_name: &str, socket: &Path) -> io::Result<()> {
        if call_socket(socket, &Request::Ping).is_ok() {
            return Ok(());
        }
        let executable = std::env::current_exe()?;
        let mut command = Command::new(executable);
        command
            .args(["daemon", command_name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if call_socket(socket, &Request::Ping).is_ok() {
                return Ok(());
            }
            if let Some(status) = child.try_wait()? {
                return Err(io::Error::other(format!(
                    "el daemon terminó al iniciar ({status})"
                )));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "el daemon no respondió a tiempo",
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn start_daemon() -> io::Result<()> {
        start_service("keeper", &keeper_socket_path())?;
        if call_local(&Request::Ping).is_ok() {
            println!("daemon ya activo");
            return Ok(());
        }
        start_service("serve", &socket_path())?;
        println!("daemon iniciado");
        Ok(())
    }

    fn wait_until_stopped(socket: &Path) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while call_socket(socket, &Request::Ping).is_ok() {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("el servicio no se detuvo: {}", socket.display()),
                ));
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    fn stop_daemon(stop_sessions: bool) -> io::Result<()> {
        expect_ok(call_local(&Request::Shutdown)?)?;
        wait_until_stopped(&socket_path())?;
        if stop_sessions {
            expect_ok(call_socket(&keeper_socket_path(), &Request::Shutdown)?)?;
            wait_until_stopped(&keeper_socket_path())?;
            println!("daemon y sesiones detenidos");
        } else {
            println!("daemon detenido; las sesiones PTY siguen activas");
        }
        Ok(())
    }

    fn expect_ok(response: Response) -> io::Result<()> {
        match response {
            Response::Ok => Ok(()),
            Response::Error { message } => Err(io::Error::other(message)),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "respuesta inesperada del daemon",
            )),
        }
    }

    pub(super) fn run(args: &[String]) -> io::Result<()> {
        match args.first().map(String::as_str) {
            Some("-h" | "--help") | None => {
                usage();
                Ok(())
            }
            Some("start") => start_daemon(),
            Some("serve") => serve_frontend(),
            Some("keeper") => serve_keeper(),
            Some("stop") => match args.get(1).map(String::as_str) {
                None => stop_daemon(false),
                Some("--all") => stop_daemon(true),
                Some(option) => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("opción de daemon stop desconocida: {option}"),
                )),
            },
            Some("status") => match call_local(&Request::Ping) {
                Ok(Response::Ok) => {
                    println!("daemon activo");
                    Ok(())
                }
                Ok(response) => expect_ok(response),
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        || error.kind() == io::ErrorKind::ConnectionRefused =>
                {
                    Err(io::Error::new(
                        io::ErrorKind::NotConnected,
                        "daemon inactivo",
                    ))
                }
                Err(error) => Err(error),
            },
            Some("gateway") => gateway(),
            Some(command) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("operación daemon desconocida: {command}"),
            )),
        }
    }

    fn gateway() -> io::Result<()> {
        trace_event("gateway-connect");
        let socket = UnixStream::connect(keeper_socket_path())?;
        let mut to_socket = socket.try_clone()?;
        thread::spawn(move || {
            let mut input = io::stdin();
            let result = io::copy(&mut input, &mut to_socket);
            trace_event(format!(
                "gateway-input result={:?}",
                result.as_ref().map(|bytes| *bytes).map_err(io::Error::kind)
            ));
            let shutdown = to_socket.shutdown(std::net::Shutdown::Write);
            trace_event(format!(
                "gateway-input-shutdown success={}",
                shutdown.is_ok()
            ));
        });
        let mut socket = socket;
        let mut output = io::stdout();
        let result = io::copy(&mut socket, &mut output).and_then(|_| output.flush());
        trace_event(format!(
            "gateway-output result={:?}",
            result.as_ref().map(|_| ()).map_err(io::Error::kind)
        ));
        match result {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            result => result,
        }
    }

    fn validate_host(host: &str) -> io::Result<()> {
        if host.is_empty()
            || host.len() > 255
            || host.starts_with('-')
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | ':'))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "destino SSH inválido",
            ));
        }
        Ok(())
    }

    fn ssh_command(host: &str, remote_command: &str) -> Command {
        let mut command = Command::new("ssh");
        command
            .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
            .arg(host)
            .arg(remote_command);
        command
    }

    fn ensure_remote_daemon(host: &str) -> io::Result<()> {
        let output = ssh_command(host, "zk-terminal daemon start").output()?;
        if output.status.success() {
            Ok(())
        } else {
            let detail = String::from_utf8_lossy(&output.stderr);
            Err(io::Error::other(format!(
                "no se pudo iniciar el daemon en {host}; verifica que zk-terminal esté instalado y accesible por SSH{}",
                if detail.trim().is_empty() { String::new() } else { format!(": {}", detail.trim()) }
            )))
        }
    }

    struct RemoteLink {
        child: SshChild,
        input: ChildStdin,
        output: Option<BufReader<ChildStdout>>,
    }

    impl RemoteLink {
        fn connect(host: &str) -> io::Result<Self> {
            Self::connect_with_stderr(host, false)
        }

        fn connect_quiet(host: &str) -> io::Result<Self> {
            Self::connect_with_stderr(host, true)
        }

        fn connect_with_stderr(host: &str, quiet: bool) -> io::Result<Self> {
            let mut command = ssh_command(host, "zk-terminal daemon gateway");
            if quiet {
                command.stderr(Stdio::null());
            }
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let input = child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("SSH no abrió stdin"))?;
            let output = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("SSH no abrió stdout"))?;
            Ok(Self {
                child,
                input,
                output: Some(BufReader::new(output)),
            })
        }

        fn send(&mut self, request: &Request) -> io::Result<()> {
            let kind = match request {
                Request::Ping => "ping",
                Request::Shutdown => "shutdown",
                Request::List => "list",
                Request::Create { .. } => "create",
                Request::Recover { .. } => "recover",
                Request::Kill { .. } => "kill",
                Request::Attach { .. } => "attach",
                Request::Input { .. } => "input",
                Request::Resize { .. } => "resize",
                Request::Detach => "detach",
            };
            trace_event(format!("client-send type={kind}"));
            let result = write_message(&mut self.input, request);
            trace_event(format!("client-send success={}", result.is_ok()));
            result
        }

        fn receive(&mut self) -> io::Result<Response> {
            let output = self
                .output
                .as_mut()
                .ok_or_else(|| io::Error::other("el canal SSH ya está adjunto"))?;
            let response = read_message(output)?;
            trace_event(format!(
                "client-receive has_response={}",
                response.is_some()
            ));
            response.ok_or_else(|| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "se perdió la conexión SSH")
            })
        }

        fn request(&mut self, request: &Request) -> io::Result<Response> {
            self.send(request)?;
            self.receive()
        }
    }

    #[derive(Clone, Debug)]
    pub(crate) enum RemoteAction {
        List,
        Attach(i64),
        Recover(i64),
        Kill(i64),
        New {
            title: String,
            cwd: String,
            argv: Vec<String>,
        },
    }

    #[derive(Debug)]
    pub(crate) enum RemoteEvent {
        Sessions(Vec<SessionInfo>),
        Killed(i64),
        Created(SessionInfo),
        Attached {
            session: SessionInfo,
            replay: Vec<u8>,
            exit_code: Option<i32>,
            interrupted: bool,
        },
        Output(Vec<u8>),
        Exited(Option<i32>),
        Error(String),
    }

    pub(crate) enum RemoteControl {
        Input(Vec<u8>),
        Resize { rows: u16, cols: u16 },
        Detach,
    }

    pub(crate) struct RemoteConnection {
        pub(crate) events: mpsc::Receiver<RemoteEvent>,
        control: mpsc::Sender<RemoteControl>,
    }

    impl RemoteConnection {
        pub(crate) fn send(&self, control: RemoteControl) {
            let _ = self.control.send(control);
        }

        #[cfg(test)]
        pub(crate) fn test_connection() -> Self {
            let (control, _controls) = mpsc::channel();
            let (events, receiver) = mpsc::channel();
            drop(events);
            Self {
                events: receiver,
                control,
            }
        }
    }

    impl Drop for RemoteConnection {
        fn drop(&mut self) {
            let _ = self.control.send(RemoteControl::Detach);
        }
    }

    pub(crate) fn start_tui_remote(
        host: String,
        action: RemoteAction,
    ) -> io::Result<RemoteConnection> {
        validate_host(&host)?;
        if let RemoteAction::New { argv, .. } = &action {
            validate_argv(argv)?;
        }
        let (control, controls) = mpsc::channel();
        let (events, receiver) = mpsc::channel();
        thread::spawn(move || tui_remote_worker(host, action, controls, events));
        Ok(RemoteConnection {
            events: receiver,
            control,
        })
    }

    fn tui_remote_worker(
        host: String,
        action: RemoteAction,
        controls: mpsc::Receiver<RemoteControl>,
        events: mpsc::Sender<RemoteEvent>,
    ) {
        let result = (|| -> io::Result<()> {
            ensure_remote_daemon(&host)?;
            let mut link = RemoteLink::connect_quiet(&host)?;
            let session = match action {
                RemoteAction::List => {
                    let Response::Sessions { sessions } = link.request(&Request::List)? else {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "respuesta inesperada al listar sesiones",
                        ));
                    };
                    let _ = events.send(RemoteEvent::Sessions(sessions));
                    let _ = link.child.wait();
                    return Ok(());
                }
                RemoteAction::Kill(id) => {
                    let response = link.request(&Request::Kill { id })?;
                    expect_ok(response)?;
                    let _ = events.send(RemoteEvent::Killed(id));
                    let _ = link.child.wait();
                    return Ok(());
                }
                RemoteAction::Recover(id) => {
                    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
                    let response = link.request(&Request::Recover { id, rows, cols })?;
                    let Response::Recovered { session, .. } = response else {
                        return Err(response_to_error(response));
                    };
                    if events.send(RemoteEvent::Created(session.clone())).is_err() {
                        let _ = link.child.wait();
                        return Ok(());
                    }
                    session
                }
                RemoteAction::Attach(id) => {
                    let Response::Sessions { sessions } = link.request(&Request::List)? else {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "respuesta inesperada al buscar sesión",
                        ));
                    };
                    sessions
                        .into_iter()
                        .find(|session| session.id == id)
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::NotFound, "sesión remota desconocida")
                        })?
                }
                RemoteAction::New { title, cwd, argv } => {
                    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
                    let response = link.request(&Request::Create {
                        title,
                        cwd,
                        argv,
                        rows,
                        cols,
                    })?;
                    let Response::Created { session } = response else {
                        return Err(response_to_error(response));
                    };
                    if events.send(RemoteEvent::Created(session.clone())).is_err() {
                        let _ = link.child.wait();
                        return Ok(());
                    }
                    session
                }
            };

            let response = link.request(&Request::Attach { id: session.id })?;
            let Response::Attached {
                replay,
                exit_code,
                interrupted,
            } = response
            else {
                return Err(response_to_error(response));
            };
            if events
                .send(RemoteEvent::Attached {
                    session: session.clone(),
                    replay,
                    exit_code,
                    interrupted,
                })
                .is_err()
            {
                let _ = link.child.wait();
                return Ok(());
            }
            if exit_code.is_some() || interrupted {
                let _ = link.child.wait();
                return Ok(());
            }

            let (wire_tx, wire_rx) = mpsc::channel();
            let mut output = link
                .output
                .take()
                .ok_or_else(|| io::Error::other("el canal SSH ya está adjunto"))?;
            thread::spawn(move || loop {
                let result = match read_message::<_, Response>(&mut output) {
                    Ok(Some(response)) => Ok(response),
                    Ok(None) => Err("se cerró la conexión SSH".to_string()),
                    Err(error) => Err(error.to_string()),
                };
                if wire_tx.send(result.clone()).is_err() || result.is_err() {
                    break;
                }
            });

            let mut detached = false;
            while !detached {
                loop {
                    match controls.try_recv() {
                        Ok(RemoteControl::Input(bytes)) => {
                            link.send(&Request::Input {
                                id: session.id,
                                bytes,
                            })?;
                        }
                        Ok(RemoteControl::Resize { rows, cols }) => {
                            link.send(&Request::Resize {
                                id: session.id,
                                rows,
                                cols,
                            })?;
                        }
                        Ok(RemoteControl::Detach) | Err(mpsc::TryRecvError::Disconnected) => {
                            let _ = link.send(&Request::Detach);
                            detached = true;
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                    }
                }
                if detached {
                    break;
                }
                match wire_rx.recv_timeout(Duration::from_millis(25)) {
                    Ok(Ok(Response::Output { bytes })) => {
                        if events.send(RemoteEvent::Output(bytes)).is_err() {
                            let _ = link.send(&Request::Detach);
                            detached = true;
                        }
                    }
                    Ok(Ok(Response::Exited { code })) => {
                        let _ = events.send(RemoteEvent::Exited(code));
                        detached = true;
                    }
                    Ok(Ok(Response::Error { message })) => {
                        let _ = events.send(RemoteEvent::Error(message));
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(message)) => {
                        let _ = events.send(RemoteEvent::Error(message));
                        detached = true;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => detached = true,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
            let _ = link.child.wait();
            Ok(())
        })();
        if let Err(error) = result {
            let _ = events.send(RemoteEvent::Error(error.to_string()));
        }
    }

    fn response_to_error(response: Response) -> io::Error {
        match response {
            Response::Error { message } => io::Error::other(message),
            _ => io::Error::new(
                io::ErrorKind::InvalidData,
                "respuesta inesperada del daemon",
            ),
        }
    }

    fn print_response(response: Response) -> io::Result<()> {
        match response {
            Response::Ok => Ok(()),
            Response::Error { message } => Err(io::Error::other(message)),
            Response::Sessions { sessions } => {
                if sessions.is_empty() {
                    println!("(sin sesiones remotas)");
                } else {
                    for session in sessions {
                        let status = if session.interrupted {
                            "interrumpida".into()
                        } else {
                            session
                                .exit_code
                                .map(|code| format!("finalizada: {code}"))
                                .unwrap_or_else(|| "activa".into())
                        };
                        println!(
                            "{} | {} | {} | {}",
                            session.id, status, session.title, session.cwd
                        );
                    }
                }
                Ok(())
            }
            Response::Created { session } => {
                println!("sesión {} creada · {}", session.id, session.command);
                println!(
                    "para reconectar: zk-terminal remote HOST attach {}",
                    session.id
                );
                Ok(())
            }
            Response::Recovered {
                previous_id,
                session,
            } => {
                println!(
                    "sesión {} reiniciada desde {} · {}",
                    session.id, previous_id, session.command
                );
                println!(
                    "el proceso comienza desde cero; para conectarte: zk-terminal remote HOST attach {}",
                    session.id
                );
                Ok(())
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "respuesta inesperada del daemon",
            )),
        }
    }

    pub(super) fn remote(args: &[String]) -> io::Result<()> {
        let Some(host) = args.first() else {
            usage();
            return Ok(());
        };
        if matches!(host.as_str(), "-h" | "--help") {
            usage();
            return Ok(());
        }
        validate_host(host)?;
        let Some(action) = args.get(1).map(String::as_str) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "falta la operación remota",
            ));
        };
        if action == "status" {
            let mut link = RemoteLink::connect(host)?;
            return match link.request(&Request::Ping)? {
                Response::Ok => {
                    println!("daemon activo en {host}");
                    Ok(())
                }
                response => print_response(response),
            };
        }
        ensure_remote_daemon(host)?;
        let mut link = RemoteLink::connect(host)?;
        match action {
            "list" => print_response(link.request(&Request::List)?),
            "kill" => {
                let id = parse_id(args.get(2))?;
                print_response(link.request(&Request::Kill { id })?)
            }
            "new" => remote_create(host, args, &mut link),
            "attach" => {
                let id = parse_id(args.get(2))?;
                remote_attach(id, &mut link)
            }
            "recover" => {
                let id = parse_id(args.get(2))?;
                let (rows, cols) = crossterm::terminal::size().unwrap_or((24, 80));
                print_response(link.request(&Request::Recover { id, rows, cols })?)
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("operación remota desconocida: {action}"),
            )),
        }
    }

    fn parse_id(value: Option<&String>) -> io::Result<i64> {
        value
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "falta el ID de sesión"))?
            .parse()
            .map_err(other)
    }

    fn remote_create(host: &str, args: &[String], link: &mut RemoteLink) -> io::Result<()> {
        let mut title = String::new();
        let mut cwd = String::from(".");
        let mut index = 2;
        while index < args.len() && args[index] != "--" {
            match args[index].as_str() {
                "--cwd" => {
                    index += 1;
                    cwd = args.get(index).cloned().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "falta ruta después de --cwd")
                    })?;
                }
                "--title" => {
                    index += 1;
                    title = args.get(index).cloned().ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "falta valor después de --title",
                        )
                    })?;
                }
                option => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("opción desconocida: {option}"),
                    ));
                }
            }
            index += 1;
        }
        if args.get(index).map(String::as_str) != Some("--") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "uso: zk-terminal remote HOST new [--cwd DIR] [--title TÍTULO] -- COMANDO [ARG...]",
            ));
        }
        let argv = args[index + 1..].to_vec();
        validate_argv(&argv)?;
        let (rows, cols) = crossterm::terminal::size().unwrap_or((24, 80));
        let request = Request::Create {
            title,
            cwd,
            argv,
            rows,
            cols,
        };
        let response = link.request(&request)?;
        match &response {
            Response::Created { .. } => {
                print_response(response)?;
                println!("conexión: {host}");
                Ok(())
            }
            _ => print_response(response),
        }
    }

    struct RawTerminal;

    impl RawTerminal {
        fn enter() -> io::Result<Self> {
            crossterm::terminal::enable_raw_mode()?;
            if let Err(error) = execute!(io::stdout(), EnableBracketedPaste) {
                let _ = crossterm::terminal::disable_raw_mode();
                return Err(error);
            }
            Ok(Self)
        }
    }

    impl Drop for RawTerminal {
        fn drop(&mut self) {
            let _ = execute!(io::stdout(), DisableBracketedPaste);
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }

    fn remote_attach(id: i64, link: &mut RemoteLink) -> io::Result<()> {
        let response = link.request(&Request::Attach { id })?;
        let Response::Attached {
            replay,
            exit_code,
            interrupted,
        } = response
        else {
            return print_response(response);
        };
        if exit_code.is_some() || interrupted {
            let mut stdout = io::stdout();
            stdout.write_all(&replay)?;
            stdout.flush()?;
            let _ = link.child.wait();
            return Ok(());
        }
        let _raw = RawTerminal::enter()?;
        let mut stdout = io::stdout();
        stdout.write_all(&replay)?;
        stdout.flush()?;
        let (rows, cols) = crossterm::terminal::size().unwrap_or((24, 80));
        link.send(&Request::Resize { id, rows, cols })?;
        let (tx, rx) = mpsc::channel();
        let mut output = link
            .output
            .take()
            .ok_or_else(|| io::Error::other("el canal SSH ya está adjunto"))?;
        thread::spawn(move || loop {
            match read_message::<_, Response>(&mut output) {
                Ok(Some(response)) => {
                    if tx.send(Ok(response)).is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    let _ = tx.send(Err("se cerró la conexión SSH".into()));
                    break;
                }
                Err(error) => {
                    let _ = tx.send(Err(error.to_string()));
                    break;
                }
            }
        });
        let mut finished = false;
        while !finished {
            while let Ok(message) = rx.try_recv() {
                match message {
                    Ok(Response::Output { bytes }) => {
                        stdout.write_all(&bytes)?;
                        stdout.flush()?;
                    }
                    Ok(Response::Exited { code }) => {
                        finished = true;
                        let _ = code;
                    }
                    Ok(Response::Error { message }) => {
                        let _ = writeln!(io::stderr(), "\r\n{message}");
                    }
                    Ok(_) => {}
                    Err(error) => {
                        finished = true;
                        let _ = writeln!(io::stderr(), "\r\n{error}");
                    }
                }
            }
            if finished {
                break;
            }
            if event::poll(Duration::from_millis(25))? {
                match event::read()? {
                    Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release => {
                        if is_detach_key(key) {
                            link.send(&Request::Detach)?;
                            let _ = writeln!(stdout, "\r\n[sesión {id} sigue ejecutándose]");
                            finished = true;
                        } else if let Some(bytes) = crate::pty::encode_key(key, false) {
                            link.send(&Request::Input { id, bytes })?;
                        }
                    }
                    Event::Paste(text) => {
                        let mut bytes = b"\x1b[200~".to_vec();
                        bytes.extend_from_slice(text.as_bytes());
                        bytes.extend_from_slice(b"\x1b[201~");
                        link.send(&Request::Input { id, bytes })?;
                    }
                    Event::Resize(cols, rows) => {
                        link.send(&Request::Resize { id, rows, cols })?;
                    }
                    _ => {}
                }
            }
        }
        let _ = link.input.flush();
        if finished {
            let _ = link.child.wait();
        }
        Ok(())
    }

    fn is_detach_key(key: KeyEvent) -> bool {
        key.code == KeyCode::Char(']') && key.modifiers.contains(KeyModifiers::CONTROL)
    }

    fn usage() {
        println!(
            "Uso:\n  zk-terminal daemon start|status|stop [--all]\n  zk-terminal remote HOST status|list\n  zk-terminal remote HOST new [--cwd DIR] [--title TÍTULO] -- COMANDO [ARG...]\n  zk-terminal remote HOST attach ID\n  zk-terminal remote HOST recover ID\n  zk-terminal remote HOST kill ID\n\n`recover ID` reinicia desde cero el comando de una sesión interrumpida y crea un ID nuevo. En una sesión adjunta, Ctrl+] se separa sin terminar el proceso remoto. `daemon stop` conserva las sesiones PTY; `daemon stop --all` también las termina."
        );
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn archive_restart_marks_live_sessions_interrupted_and_keeps_replay() {
            let dir = std::env::temp_dir().join(format!(
                "zk-terminal-daemon-archive-{}-{}",
                std::process::id(),
                crate::persist::new_session_id()
            ));
            let id = crate::persist::new_session_id();
            let archive = SessionArchive::open(dir.clone()).unwrap();
            archive
                .save(ArchivedSession {
                    info: SessionInfo {
                        id,
                        title: "recovery test".into(),
                        cwd: "/tmp".into(),
                        command: "sh".into(),
                        exit_code: None,
                        interrupted: false,
                    },
                    history: b"saved output".to_vec(),
                    argv: vec!["sh".into(), "-c".into(), "sleep 5".into()],
                })
                .unwrap();
            drop(archive);

            let archive = SessionArchive::open(dir.clone()).unwrap();
            let recovered = archive.get(id).unwrap();
            assert!(recovered.info.interrupted);
            assert_eq!(recovered.history, b"saved output");
            drop(archive);
            std::fs::remove_dir_all(dir).unwrap();
        }

        #[test]
        fn recover_restarts_interrupted_command_with_original_arguments() {
            let dir = std::env::temp_dir().join(format!(
                "zk-terminal-daemon-recover-{}-{}",
                std::process::id(),
                crate::persist::new_session_id()
            ));
            let original_id = crate::persist::new_session_id();
            let archive = SessionArchive::open(dir.clone()).unwrap();
            let argument = "value with spaces; $HOME";
            let argv = vec![
                "/bin/sh".into(),
                "-c".into(),
                "printf 'recovered:<%s>' \"$1\"; exec sleep 5".into(),
                "sh".into(),
                argument.into(),
            ];
            archive
                .save(ArchivedSession {
                    info: SessionInfo {
                        id: original_id,
                        title: "interrupted command".into(),
                        cwd: std::env::current_dir()
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                        command: argv.join(" "),
                        exit_code: None,
                        interrupted: true,
                    },
                    history: b"previous output".to_vec(),
                    argv,
                })
                .unwrap();
            let manager = Manager {
                sessions: Mutex::new(HashMap::new()),
                archive: Some(archive.clone()),
            };

            let recovered = manager.recover(original_id, 24, 80).unwrap();
            assert_ne!(recovered.id, original_id);
            assert_eq!(recovered.title, "interrupted command (recuperada)");
            let managed = manager.get(recovered.id).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let output: Vec<_> = managed
                    .output
                    .lock()
                    .unwrap()
                    .history
                    .iter()
                    .copied()
                    .collect();
                if output
                    .windows(format!("recovered:<{argument}>").len())
                    .any(|window| window == format!("recovered:<{argument}>").as_bytes())
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "comando recuperado no produjo salida"
                );
                thread::sleep(Duration::from_millis(10));
            }
            assert!(archive.get(original_id).unwrap().info.interrupted);
            let output = Arc::clone(&managed.output);
            let session = Arc::downgrade(&managed);
            manager.kill(recovered.id).unwrap();
            drop(manager);
            drop(managed);
            let deadline = Instant::now() + Duration::from_secs(3);
            while !output.lock().unwrap().reader_done {
                assert!(Instant::now() < deadline, "lector del PTY no terminó");
                thread::sleep(Duration::from_millis(10));
            }
            while session.upgrade().is_some() {
                assert!(Instant::now() < deadline, "monitor de sesión no terminó");
                thread::sleep(Duration::from_millis(10));
            }
            drop(archive);
            std::fs::remove_dir_all(dir).unwrap();
        }

        #[test]
        fn recover_rejects_archives_without_exact_arguments() {
            let dir = std::env::temp_dir().join(format!(
                "zk-terminal-daemon-legacy-{}-{}",
                std::process::id(),
                crate::persist::new_session_id()
            ));
            let id = crate::persist::new_session_id();
            let archive = SessionArchive::open(dir.clone()).unwrap();
            archive
                .save(ArchivedSession {
                    info: SessionInfo {
                        id,
                        title: "legacy".into(),
                        cwd: ".".into(),
                        command: "sh -c unknown".into(),
                        exit_code: None,
                        interrupted: true,
                    },
                    history: Vec::new(),
                    argv: Vec::new(),
                })
                .unwrap();
            let manager = Manager {
                sessions: Mutex::new(HashMap::new()),
                archive: Some(archive),
            };

            assert!(manager.recover(id, 24, 80).is_err());
            drop(manager);
            std::fs::remove_dir_all(dir).unwrap();
        }

        #[test]
        fn exit_notification_waits_until_pty_output_is_drained() {
            let (subscriber, receiver) = mpsc::sync_channel(OUTPUT_QUEUE);
            let output = Mutex::new(OutputState {
                info: SessionInfo {
                    id: 1,
                    title: "test".into(),
                    cwd: ".".into(),
                    command: "test".into(),
                    exit_code: None,
                    interrupted: false,
                },
                argv: Vec::new(),
                history: VecDeque::new(),
                subscribers: vec![subscriber],
                exit_code: None,
                exit_pending: false,
                exit_sent: false,
                reader_done: false,
                archive: None,
                last_persist: Instant::now(),
            });
            publish_exit(&output, Some(0));
            assert!(receiver.try_recv().is_err());
            publish_output(&output, b"final");
            finish_reader(&output);
            assert!(matches!(
                receiver.try_recv(),
                Ok(Response::Output { bytes }) if bytes == b"final"
            ));
            assert!(matches!(
                receiver.try_recv(),
                Ok(Response::Exited { code: Some(0) })
            ));
        }

        #[test]
        fn detached_session_keeps_running_and_replays_output_on_reattach() {
            let manager = Manager::default();
            let script = "printf ready; read input; printf 'got:%s' \"$input\"; exec sleep 3";
            let session = manager
                .create(
                    "prueba-reconexion".into(),
                    Path::new("."),
                    &["sh".into(), "-c".into(), script.into()],
                    24,
                    80,
                )
                .unwrap();
            let managed = manager.get(session.id).unwrap();
            let (first, _) = mpsc::sync_channel(OUTPUT_QUEUE);
            managed.output.lock().unwrap().subscribers.push(first);
            let deadline = Instant::now() + Duration::from_secs(3);
            while !managed
                .output
                .lock()
                .unwrap()
                .history
                .iter()
                .copied()
                .collect::<Vec<_>>()
                .windows(5)
                .any(|window| window == b"ready")
            {
                assert!(Instant::now() < deadline, "el PTY no produjo ready");
                thread::sleep(Duration::from_millis(10));
            }
            managed
                .writer
                .lock()
                .unwrap()
                .write_all(b"respuesta\r")
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let history: Vec<_> = managed
                    .output
                    .lock()
                    .unwrap()
                    .history
                    .iter()
                    .copied()
                    .collect();
                if history.windows(13).any(|window| window == b"got:respuesta") {
                    break;
                }
                assert!(Instant::now() < deadline, "el proceso no recibió entrada");
                thread::sleep(Duration::from_millis(10));
            }
            let (second, _) = mpsc::sync_channel(OUTPUT_QUEUE);
            let replay: Vec<_> = {
                let mut output = managed.output.lock().unwrap();
                output.subscribers.push(second);
                output.history.iter().copied().collect()
            };
            assert!(replay.windows(5).any(|window| window == b"ready"));
            assert!(replay.windows(13).any(|window| window == b"got:respuesta"));
            manager.kill(session.id).unwrap();
        }

        #[test]
        fn attach_protocol_reconnects_after_client_disconnect() {
            let manager = Arc::new(Manager::default());
            let script = "printf ready; sleep 0.2; printf after; exec sleep 3";
            let session = manager
                .create(
                    "protocolo-reconexion".into(),
                    Path::new("."),
                    &["sh".into(), "-c".into(), script.into()],
                    24,
                    80,
                )
                .unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let (server, mut first_client) = UnixStream::pair().unwrap();
            let first_manager = Arc::clone(&manager);
            let first_shutdown = Arc::clone(&shutdown);
            let first_server = thread::spawn(move || {
                let _ = serve_connection(server, first_manager, first_shutdown);
            });
            write_message(&mut first_client, &Request::Attach { id: session.id }).unwrap();
            let mut first_reader = BufReader::new(first_client.try_clone().unwrap());
            assert!(matches!(
                read_message::<_, Response>(&mut first_reader).unwrap(),
                Some(Response::Attached { .. })
            ));
            drop(first_reader);
            drop(first_client);
            first_server.join().unwrap();

            let managed = manager.get(session.id).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while !managed
                .output
                .lock()
                .unwrap()
                .history
                .iter()
                .copied()
                .collect::<Vec<_>>()
                .windows(5)
                .any(|window| window == b"after")
            {
                assert!(
                    Instant::now() < deadline,
                    "el proceso terminó sin emitir after"
                );
                thread::sleep(Duration::from_millis(10));
            }

            let (server, mut second_client) = UnixStream::pair().unwrap();
            let second_manager = Arc::clone(&manager);
            let second_shutdown = Arc::clone(&shutdown);
            let second_server = thread::spawn(move || {
                let _ = serve_connection(server, second_manager, second_shutdown);
            });
            write_message(&mut second_client, &Request::Attach { id: session.id }).unwrap();
            let mut second_reader = BufReader::new(second_client.try_clone().unwrap());
            let Some(Response::Attached { replay, .. }) =
                read_message::<_, Response>(&mut second_reader).unwrap()
            else {
                panic!("el daemon no devolvió el replay de la sesión");
            };
            assert!(replay.windows(5).any(|window| window == b"ready"));
            assert!(replay.windows(5).any(|window| window == b"after"));
            write_message(&mut second_client, &Request::Detach).unwrap();
            drop(second_reader);
            drop(second_client);
            second_server.join().unwrap();
            manager.kill(session.id).unwrap();
        }

        #[test]
        fn rejects_invalid_ssh_destinations_and_empty_commands() {
            assert!(validate_host("-oProxyCommand=bad").is_err());
            assert!(validate_host("worker.example").is_ok());
            assert!(validate_argv(&[]).is_err());
        }
    }
}

pub fn run(args: &[String]) -> io::Result<()> {
    #[cfg(unix)]
    {
        unix::run(args)
    }
    #[cfg(not(unix))]
    {
        let _ = args;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "el daemon remoto requiere sockets Unix",
        ))
    }
}

pub fn remote(args: &[String]) -> io::Result<()> {
    #[cfg(unix)]
    {
        unix::remote(args)
    }
    #[cfg(not(unix))]
    {
        let _ = args;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "las sesiones remotas requieren sockets Unix",
        ))
    }
}

#[cfg(unix)]
pub(crate) use unix::{
    start_tui_remote, RemoteAction, RemoteConnection, RemoteControl, RemoteEvent, SessionInfo,
};
