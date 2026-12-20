//! Workers SSH para distribuir tareas persistentes en máquinas autorizadas.

use serde::Deserialize;
use std::ffi::OsStr;
use std::io::{self, copy, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_WORKERS: usize = 16;
const MAX_SLOTS_PER_WORKER: usize = 8;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub workers: Vec<Worker>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Worker {
    pub name: String,
    /// Alias de `~/.ssh/config` o destino OpenSSH `usuario@host`.
    pub host: String,
    #[serde(default = "default_slots")]
    pub slots: usize,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub worker: Worker,
    pub local_root: PathBuf,
    pub remote_relative: String,
    pub cwd_relative: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Prepared {
    worker: Worker,
    local_root: PathBuf,
    remote_root: PathBuf,
    cwd_relative: PathBuf,
    baseline: String,
}

fn default_slots() -> usize {
    1
}

impl Config {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".zk/workers.json")
    }

    pub fn load(root: &Path) -> Result<Self, String> {
        let path = Self::path(root);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let config: Self =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.workers.len() > MAX_WORKERS {
            return Err(format!("máximo {MAX_WORKERS} workers SSH"));
        }
        let mut names = std::collections::HashSet::new();
        for worker in &self.workers {
            if worker.name.is_empty()
                || worker.name.len() > 48
                || !worker
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(format!("nombre de worker inválido: {}", worker.name));
            }
            if !names.insert(worker.name.to_ascii_lowercase()) {
                return Err(format!("nombre de worker duplicado: {}", worker.name));
            }
            if worker.host.is_empty()
                || worker.host.len() > 255
                || worker.host.starts_with('-')
                || !worker
                    .host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | ':'))
            {
                return Err(format!("destino SSH inválido para {}", worker.name));
            }
            if !(1..=MAX_SLOTS_PER_WORKER).contains(&worker.slots) {
                return Err(format!(
                    "slots de {} debe estar entre 1 y {MAX_SLOTS_PER_WORKER}",
                    worker.name
                ));
            }
        }
        Ok(())
    }

    pub fn capacity(&self) -> usize {
        self.workers.iter().map(|worker| worker.slots).sum()
    }
}

pub fn job(
    worker: Worker,
    project_root: &Path,
    local_root: &Path,
    cwd: &Path,
    run_id: i64,
    task_id: i64,
    attempt: i64,
) -> Result<Job, String> {
    let cwd_relative = cwd
        .strip_prefix(local_root)
        .map_err(|_| "la carpeta de trabajo no pertenece al worktree".to_string())?
        .to_path_buf();
    if cwd_relative
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("ruta de trabajo remota inválida".into());
    }
    let project_hash = crate::checkpoint::fnv(&project_root.to_string_lossy());
    Ok(Job {
        worker,
        local_root: local_root.to_path_buf(),
        remote_relative: format!(
            ".cache/zk-terminal/workers/{project_hash:016x}/{run_id}-{task_id}-{attempt}"
        ),
        cwd_relative,
    })
}

pub fn prepare(job: &Job) -> Result<Prepared, String> {
    let home = remote_home(&job.worker)?;
    let remote_root = home.join(&job.remote_relative);
    let path = shell_quote(&remote_root.to_string_lossy());
    let command = format!("mkdir -p -- {path} && tar -xf - -C {path}");
    let files = tracked_files(&job.local_root)?;
    let mut archive = Command::new("tar")
        .args(["--exclude=.git", "-C"])
        .arg(&job.local_root)
        .args(["--null", "-T", "-", "-cf", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!(
                "no se pudo crear el archivo para {}: {error}",
                job.worker.name
            )
        })?;
    let mut ssh = ssh_command(&job.worker, &command)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("no se pudo iniciar SSH a {}: {error}", job.worker.name))?;
    let mut archive_stdin = archive.stdin.take().expect("tar stdin configurado");
    let writer = std::thread::spawn(move || archive_stdin.write_all(&files));
    let transfer = copy(
        archive.stdout.as_mut().expect("tar stdout configurado"),
        ssh.stdin.as_mut().expect("SSH stdin configurado"),
    );
    drop(ssh.stdin.take());
    let list_result = writer
        .join()
        .map_err(|_| "falló la lista de archivos del worktree".to_string())?;
    let archive_output = archive
        .wait_with_output()
        .map_err(|error| format!("tar no terminó correctamente: {error}"))?;
    let ssh_output = ssh
        .wait_with_output()
        .map_err(|error| format!("SSH a {} no terminó: {error}", job.worker.name))?;
    if let Err(error) = transfer {
        let _ = cleanup_remote(&job.worker, &remote_root);
        return Err(format!(
            "falló la transferencia a {}: {error}",
            job.worker.name
        ));
    }
    if let Err(error) = list_result {
        let _ = cleanup_remote(&job.worker, &remote_root);
        return Err(format!("no se pudo enviar la lista de archivos: {error}"));
    }
    if !archive_output.status.success() {
        let _ = cleanup_remote(&job.worker, &remote_root);
        return Err(format!(
            "tar no pudo leer el worktree: {}",
            String::from_utf8_lossy(&archive_output.stderr).trim()
        ));
    }
    if !ssh_output.status.success() {
        let _ = cleanup_remote(&job.worker, &remote_root);
        return Err(ssh_error(&job.worker, &ssh_output.stderr));
    }
    let baseline_command = format!(
        "cd -- {path} && git init -q && git add -f -A && git -c core.hooksPath=/dev/null -c user.name='zk-terminal worker' -c user.email='zk-terminal@localhost' commit -qm 'worker baseline' && git rev-parse HEAD"
    );
    let baseline_output = match ssh_command(&job.worker, &baseline_command).output() {
        Ok(output) => output,
        Err(error) => {
            let _ = cleanup_remote(&job.worker, &remote_root);
            return Err(format!(
                "no se pudo iniciar Git en {}: {error}",
                job.worker.name
            ));
        }
    };
    if !baseline_output.status.success() {
        let _ = cleanup_remote(&job.worker, &remote_root);
        return Err(ssh_error(&job.worker, &baseline_output.stderr));
    }
    let baseline = String::from_utf8_lossy(&baseline_output.stdout)
        .trim()
        .to_owned();
    if baseline.is_empty() || !baseline.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let _ = cleanup_remote(&job.worker, &remote_root);
        return Err(format!(
            "Git devolvió una base inválida en {}",
            job.worker.name
        ));
    }
    Ok(Prepared {
        worker: job.worker.clone(),
        local_root: job.local_root.clone(),
        remote_root,
        cwd_relative: job.cwd_relative.clone(),
        baseline,
    })
}

pub fn agent_command(prepared: &Prepared, program: &str, args: &[String]) -> Command {
    let cwd = shell_quote(
        &prepared
            .remote_root
            .join(&prepared.cwd_relative)
            .to_string_lossy(),
    );
    let mut invocation = vec![shell_quote(program)];
    invocation.extend(args.iter().map(|arg| shell_quote(arg)));
    let invocation = invocation.join(" ");
    let script = format!("cd -- {cwd} && exec {invocation}");
    ssh_command(
        &prepared.worker,
        &format!("sh -lc {}", shell_quote(&script)),
    )
}

pub fn protocol_cwd(prepared: &Prepared) -> PathBuf {
    prepared.remote_root.join(&prepared.cwd_relative)
}

pub fn sync_back(prepared: &Prepared) -> Result<(), String> {
    let result = download_patch(prepared);
    let cleanup = cleanup(prepared);
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
    }
}

fn download_patch(prepared: &Prepared) -> Result<(), String> {
    let remote_root = shell_quote(&prepared.remote_root.to_string_lossy());
    let baseline = shell_quote(&prepared.baseline);
    let command = format!("cd -- {remote_root} && git add -A && git diff --binary {baseline} --");
    let mut ssh = ssh_command(&prepared.worker, &command)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!(
                "no se pudo recuperar el diff de {}: {error}",
                prepared.worker.name
            )
        })?;
    let mut apply = Command::new("git")
        .arg("-C")
        .arg(&prepared.local_root)
        .args(["apply", "--binary", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("no se pudo aplicar el diff remoto: {error}"))?;
    let transfer = copy(
        ssh.stdout.as_mut().expect("SSH stdout configurado"),
        apply.stdin.as_mut().expect("git apply stdin configurado"),
    );
    drop(apply.stdin.take());
    let ssh_output = ssh
        .wait_with_output()
        .map_err(|error| format!("SSH a {} no terminó: {error}", prepared.worker.name))?;
    let apply_output = apply
        .wait_with_output()
        .map_err(|error| format!("git apply no terminó: {error}"))?;
    if let Err(error) = transfer {
        return Err(format!(
            "falló la descarga desde {}: {error}",
            prepared.worker.name
        ));
    }
    if !ssh_output.status.success() {
        return Err(ssh_error(&prepared.worker, &ssh_output.stderr));
    }
    if !apply_output.status.success() {
        return Err(format!(
            "no se pudo aplicar el diff de {}: {}",
            prepared.worker.name,
            String::from_utf8_lossy(&apply_output.stderr).trim()
        ));
    }
    Ok(())
}

fn cleanup(prepared: &Prepared) -> Result<(), String> {
    cleanup_remote(&prepared.worker, &prepared.remote_root)
}

fn cleanup_remote(worker: &Worker, remote_root: &Path) -> Result<(), String> {
    let path = shell_quote(&remote_root.to_string_lossy());
    let output = ssh_command(worker, &format!("rm -rf -- {path}"))
        .output()
        .map_err(|error| format!("no se pudo limpiar {}: {error}", worker.name))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(ssh_error(worker, &output.stderr))
    }
}

fn tracked_files(root: &Path) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .output()
        .map_err(|error| format!("no se pudo listar los archivos del worktree: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-files falló: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let mut files = Vec::new();
    for relative in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        let relative = path_from_git_bytes(relative);
        if std::fs::symlink_metadata(root.join(&relative)).is_ok() {
            files.extend_from_slice(relative.as_os_str().as_encoded_bytes());
            files.push(0);
        }
    }
    Ok(files)
}

fn path_from_git_bytes(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

fn remote_home(worker: &Worker) -> Result<PathBuf, String> {
    let output = ssh_command(worker, "printf '%s\\n' \"$HOME\"")
        .output()
        .map_err(|error| format!("no se pudo conectar con {}: {error}", worker.name))?;
    if !output.status.success() {
        return Err(ssh_error(worker, &output.stderr));
    }
    let home = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let path = PathBuf::from(home);
    if !path.is_absolute() {
        return Err(format!(
            "SSH devolvió una ruta HOME inválida para {}",
            worker.name
        ));
    }
    Ok(path)
}

fn ssh_command(worker: &Worker, remote_command: &str) -> Command {
    let mut command = Command::new("ssh");
    command
        .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
        .arg(&worker.host)
        .arg(remote_command);
    command
}

fn ssh_error(worker: &Worker, stderr: &[u8]) -> String {
    let details = String::from_utf8_lossy(stderr).trim().to_owned();
    if details.is_empty() {
        format!("SSH a {} falló", worker.name)
    } else {
        format!("SSH a {} falló: {details}", worker.name)
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_worker_profiles_and_capacity() {
        let config = Config {
            workers: vec![Worker {
                name: "build-box".into(),
                host: "dev@build-box".into(),
                slots: 3,
            }],
        };
        config.validate().unwrap();
        assert_eq!(config.capacity(), 3);

        let invalid = Config {
            workers: vec![Worker {
                name: "bad name".into(),
                host: "host".into(),
                slots: 1,
            }],
        };
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn quotes_remote_values_without_interpreting_shell_metacharacters() {
        assert_eq!(
            shell_quote("a'b; $(touch nope)"),
            "'a'\\''b; $(touch nope)'"
        );
    }

    #[test]
    fn transfer_file_list_excludes_ignored_and_deleted_paths() {
        let root = std::env::temp_dir().join(format!(
            "zk-remote-files-{}-{}",
            std::process::id(),
            crate::persist::new_session_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .unwrap()
                .success());
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Worker test"]);
        git(&["config", "user.email", "worker@example.invalid"]);
        std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(root.join("tracked.rs"), "tracked\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "baseline"]);
        std::fs::write(root.join(".env"), "secret\n").unwrap();
        std::fs::write(root.join("new.rs"), "new\n").unwrap();
        std::fs::remove_file(root.join("tracked.rs")).unwrap();

        let files = tracked_files(&root).unwrap();
        let files: Vec<_> = files
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8(path.to_vec()).unwrap())
            .collect();

        assert!(files.iter().any(|path| path == ".gitignore"));
        assert!(files.iter().any(|path| path == "new.rs"));
        assert!(!files.iter().any(|path| path == ".env"));
        assert!(!files.iter().any(|path| path == "tracked.rs"));
        let _ = std::fs::remove_dir_all(root);
    }
}
