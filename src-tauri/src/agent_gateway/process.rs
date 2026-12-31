//! Per-adapter lifecycle owner. macOS uses kernel lineage and audit-token signals.
use std::ops::{Deref, DerefMut};
use tokio::process::{Child, Command};

pub(crate) struct OwnedChild {
    child: Child,
    #[cfg(unix)]
    lifetime: Option<std::os::unix::net::UnixStream>,
}
impl Deref for OwnedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}
impl DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}
impl OwnedChild {
    pub(crate) fn start_kill(&mut self) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            self.lifetime.take();
            Ok(())
        }
        #[cfg(not(unix))]
        {
            self.child.start_kill()
        }
    }
    pub(crate) async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.child.wait().await?;
        #[cfg(target_os = "macos")]
        if !status.success() {
            return Err(std::io::Error::other(
                "process owner could not verify complete cleanup; see stderr",
            ));
        }
        Ok(status)
    }
    /// Ask the owner/supervisor to forward SIGINT to the provider so it can
    /// run its own graceful cancellation path. Falls back to nothing on
    /// platforms without the owner signal; callers keep a bounded kill timer.
    pub(crate) fn request_graceful_cancel(&mut self) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            let Some(pid) = self.child.id() else {
                return Err(std::io::Error::other("process has already exited"));
            };
            let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGUSR1) };
            if rc == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        }
        #[cfg(not(unix))]
        {
            Err(std::io::Error::other(
                "graceful cancel signal is unavailable on this platform",
            ))
        }
    }
    pub(crate) async fn kill(&mut self) -> std::io::Result<()> {
        self.start_kill()?;
        self.wait().await.map(|_| ())
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            self.lifetime.take();
        }
    }
}

/// Rebuild a child process environment from a minimal base instead of inheriting
/// the full host environment (which may contain unrelated API keys/tokens).
/// Native adapters additionally receive only provider-related auth variables;
/// third-party ACP/CLI agents receive only manifest-declared variables.
pub(crate) fn sanitize_child_env(cmd: &mut Command, extra_allow: &[String], native_auth: bool) {
    const BASE: &[&str] = &[
        "HOME",
        "USERPROFILE",
        "PATH",
        "TMPDIR",
        "TEMP",
        "TMP",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "SYSTEMROOT",
        "COMSPEC",
        "PATHEXT",
        "USER",
        "LOGNAME",
        "SHELL",
    ];
    const NATIVE_EXACT: &[&str] = &[
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "PI_CODING_AGENT_DIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
    ];
    const NATIVE_PREFIXES: &[&str] = &[
        "ANTHROPIC_",
        "OPENAI_",
        "CODEX_",
        "CLAUDE_",
        "PI_",
        "DEEPSEEK_",
        "GEMINI_",
        "GOOGLE_",
        "KIMI_",
        "MOONSHOT_",
        "OPENROUTER_",
        "GLM_",
        "ZAI_",
        "GROK_",
        "XAI_",
    ];
    cmd.env_clear();
    for key in BASE {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    if native_auth {
        for (key, value) in std::env::vars_os() {
            let Some(name) = key.to_str() else { continue };
            if BASE.contains(&name) || NATIVE_EXACT.contains(&name) {
                continue;
            }
            if NATIVE_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                cmd.env(name, value);
            }
        }
    } else {
        for key in extra_allow {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
    }
}

pub(crate) fn spawn(command: &mut Command) -> std::io::Result<OwnedChild> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let (guard, receiver) = std::os::unix::net::UnixStream::pair()?;
        let fd = receiver.as_raw_fd();
        let original = command.as_std();
        #[cfg(target_os = "macos")]
        let mut supervisor = {
            let executable = std::env::var_os("AGENTGATE_PROCESS_OWNER_BIN")
                .map(std::path::PathBuf::from)
                .unwrap_or(std::env::current_exe()?);
            let mut owner = Command::new(executable);
            #[cfg(not(test))]
            owner
                .arg("--agentgate-process-owner")
                .arg(original.get_program())
                .args(original.get_args());
            #[cfg(test)]
            {
                let args: Vec<_> = std::iter::once(original.get_program())
                    .chain(original.get_args())
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect();
                owner
                    .args([
                        "--exact",
                        "agent_gateway::process::tests::native_owner_helper",
                        "--ignored",
                        "--nocapture",
                    ])
                    .env("AGENTGATE_NATIVE_OWNER_ARGS", serde_json::to_string(&args)?);
            }
            owner
        };
        #[cfg(not(target_os = "macos"))]
        let mut supervisor = Command::new("/bin/sh");
        // 独立进程组归 supervisor 所有，不按磁盘记录或猜测 PID 杀进程。
        // 子 CLI 退出和私有寿命管道 EOF 都触发清理；watchdog 不持有 CLI stdout。
        #[cfg(not(target_os = "macos"))]
        supervisor
            .arg("-c")
            .arg(
                r#"
# dash 会把后台任务的 stdin 强制接到 /dev/null，先把调用方 stdin 存到 fd 4，
# 子进程再从 fd 4 取，避免 Linux 上 CLI 一启动就收到 EOF。
exit_file="${MUXLAYER_EXIT_STATUS_FILE-}"
stderr_file="${MUXLAYER_PROVIDER_STDERR_FILE-}"
unset MUXLAYER_EXIT_STATUS_FILE MUXLAYER_PROVIDER_STDERR_FILE
exec 4<&0
interrupted=0
trap 'interrupted=1; if [ -n "${agent-}" ]; then kill -INT "$agent" 2>/dev/null; fi' USR1
if [ -n "$stderr_file" ]; then
    "$@" <&4 4<&- 3<&- 2>>"$stderr_file" &
else
    "$@" <&4 4<&- 3<&- &
fi
agent=$!
if [ "$interrupted" = 1 ]; then kill -INT "$agent" 2>/dev/null; fi
exec 4<&-
(
    trap '' TERM
    IFS= read -r signal <&3
    kill -TERM 0
    sleep 2
    kill -KILL 0
) </dev/null >/dev/null 2>&1 &
exec 0<&- 3<&- 1>&- 2>&-
wait "$agent"
rc=$?
while kill -0 "$agent" 2>/dev/null; do
    wait "$agent"
    rc=$?
done
if [ -n "$exit_file" ]; then echo "$rc" > "$exit_file"; fi
kill -KILL 0
"#,
            )
            .arg("agentgate-supervisor")
            .arg(original.get_program())
            .args(original.get_args());
        // Never inherit the host environment implicitly. The caller has already
        // built the sanitized env on `original`; copy exactly those entries.
        #[cfg(not(test))]
        supervisor.env_clear();
        for (key, value) in original.get_envs() {
            if let Some(value) = value {
                supervisor.env(key, value);
            } else {
                supervisor.env_remove(key);
            }
        }
        if let Some(cwd) = original.get_current_dir() {
            supervisor.current_dir(cwd);
        }
        supervisor
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(false)
            .process_group(0);
        #[cfg(target_os = "macos")]
        supervisor.stderr(std::process::Stdio::inherit());
        #[cfg(all(not(target_os = "macos"), test))]
        supervisor.stderr(std::process::Stdio::inherit());
        #[cfg(all(not(target_os = "macos"), not(test)))]
        supervisor.stderr(std::process::Stdio::null());
        unsafe {
            supervisor.pre_exec(move || {
                if libc::dup2(fd, 3) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::fcntl(3, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(all(test, target_os = "macos"))]
                {
                    if libc::dup2(1, 4) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
                    if null == -1 || libc::dup2(null, 1) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if null != 4 {
                        libc::close(null);
                    }
                    libc::fcntl(4, libc::F_SETFD, 0);
                }
                Ok(())
            });
        }
        let child = supervisor.spawn()?;
        #[cfg(target_os = "macos")]
        let mut child = child;
        drop(receiver);
        #[cfg(target_os = "macos")]
        {
            use std::io::Read;
            guard.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
            let mut ready = [0];
            if let Err(error) = (&guard).read_exact(&mut ready) {
                let _ = child.start_kill();
                return Err(std::io::Error::other(format!(
                    "process owner initialization failed: {error}"
                )));
            }
            if ready != *b"R" {
                return Err(std::io::Error::other("invalid process owner handshake"));
            }
            guard.set_read_timeout(None)?;
        }
        Ok(OwnedChild {
            child,
            lifetime: Some(guard),
        })
    }
    #[cfg(not(unix))]
    {
        Ok(OwnedChild {
            child: command.spawn()?,
        })
    }
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn failed_owner_for_test() -> OwnedChild {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exit 125"]);
    OwnedChild {
        child: command.spawn().unwrap(),
        #[cfg(unix)]
        lifetime: None,
    }
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn pending_owner_for_test() -> OwnedChild {
    let mut command = Command::new("/bin/sleep");
    command.arg("120").kill_on_drop(true);
    OwnedChild {
        child: command.spawn().unwrap(),
        lifetime: None,
    }
}

/// Dispatch before starting runtimes or parsing user commands. This process owns
/// exactly one adapter and exits when its provider or lifetime FD ends.
pub fn dispatch_process_owner() {
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--agentgate-process-owner"))
    {
        use std::os::unix::ffi::OsStrExt;
        let args = std::env::args_os()
            .skip(2)
            .map(|s| std::ffi::CString::new(s.as_bytes()).expect("argv contains NUL"))
            .collect::<Vec<_>>();
        run_native_owner(args);
    }
}
#[cfg(target_os = "macos")]
fn run_native_owner(args: Vec<std::ffi::CString>) -> ! {
    unsafe extern "C" {
        fn agentgate_process_owner(argc: libc::c_int, argv: *mut *mut libc::c_char) -> libc::c_int;
    }
    let mut pointers = args
        .iter()
        .map(|s| s.as_ptr().cast_mut())
        .collect::<Vec<_>>();
    pointers.push(std::ptr::null_mut());
    std::process::exit(unsafe { agentgate_process_owner(args.len() as _, pointers.as_mut_ptr()) });
}

/// 统一的有界 JSONL 行读取器：单行与单 Turn 累计输出都有硬上限，避免
/// 恶意/异常 Agent 用超大行或无限流耗尽内存；越界返回明确的溢出信号，
/// 由 Adapter 归一为 `output_invalid`，不静默截断、不误判成功。
pub(crate) const MAX_PROTOCOL_LINE_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_NATIVE_TURN_BYTES: usize = 16 * 1024 * 1024;

pub(crate) enum BoundedLine {
    Line(Vec<u8>),
    Eof,
    TooLarge,
}

pub(crate) async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> std::io::Result<BoundedLine> {
    use tokio::io::AsyncBufReadExt;
    let mut out = Vec::new();
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return Ok(if out.is_empty() {
                BoundedLine::Eof
            } else {
                BoundedLine::Line(out)
            });
        }
        let (chunk, hit_newline) = match buf.iter().position(|&b| b == b'\n') {
            Some(index) => (index + 1, true),
            None => (buf.len(), false),
        };
        if out.len().saturating_add(chunk) > max {
            reader.consume(chunk);
            return Ok(BoundedLine::TooLarge);
        }
        out.extend_from_slice(&buf[..chunk]);
        reader.consume(chunk);
        if hit_newline {
            if out.ends_with(b"\n") {
                out.pop();
            }
            if out.ends_with(b"\r") {
                out.pop();
            }
            return Ok(BoundedLine::Line(out));
        }
    }
}

#[cfg(test)]
mod bounded_line_tests {
    use super::*;

    #[tokio::test]
    async fn reads_lines_and_reports_oversized_line() {
        let data = b"{\"a\":1}\n{\"b\":2}".to_vec();
        let mut reader = tokio::io::BufReader::new(&data[..]);
        let BoundedLine::Line(first) = read_bounded_line(&mut reader, 64).await.unwrap() else {
            panic!("expected first line");
        };
        assert_eq!(first, b"{\"a\":1}");
        let BoundedLine::Line(second) = read_bounded_line(&mut reader, 64).await.unwrap() else {
            panic!("expected second line");
        };
        assert_eq!(second, b"{\"b\":2}");
        assert!(matches!(
            read_bounded_line(&mut reader, 64).await.unwrap(),
            BoundedLine::Eof
        ));

        let huge = [b'x'; 128];
        let mut reader = tokio::io::BufReader::new(&huge[..]);
        assert!(matches!(
            read_bounded_line(&mut reader, 64).await.unwrap(),
            BoundedLine::TooLarge
        ));
    }

    #[tokio::test]
    async fn rejects_line_over_limit_without_unbounded_allocation() {
        let mut data = vec![b'a'; 4096];
        data.push(b'\n');
        let mut reader = tokio::io::BufReader::with_capacity(32, &data[..]);
        assert!(matches!(
            read_bounded_line(&mut reader, 1024).await.unwrap(),
            BoundedLine::TooLarge
        ));
        let mut reader = tokio::io::BufReader::with_capacity(32, &data[..]);
        // The hard limit is enforced on the raw line bytes including the delimiter.
        let BoundedLine::Line(line) = read_bounded_line(&mut reader, 4097).await.unwrap() else {
            panic!("line at exact limit must be accepted");
        };
        assert_eq!(line.len(), 4096);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "native process owner subprocess entry"]
    fn native_owner_helper() {
        unsafe {
            assert_ne!(libc::dup2(4, 1), -1);
            libc::close(4);
        }
        let args: Vec<String> =
            serde_json::from_str(&std::env::var("AGENTGATE_NATIVE_OWNER_ARGS").unwrap()).unwrap();
        run_native_owner(
            args.into_iter()
                .map(|s| std::ffi::CString::new(s).unwrap())
                .collect(),
        );
    }
    fn alive(pid: &str) -> bool {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }
    #[tokio::test]
    #[ignore = "subprocess helper"]
    async fn owner_helper() {
        let path = std::env::var("AGENT_GATE_OWNER_TEST").unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("echo $$ > \"$1\"; sleep 120 & echo $! >> \"$1\"; wait")
            .arg("probe")
            .arg(path);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let _child = spawn(&mut command).unwrap();
        std::future::pending::<()>().await;
    }
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn parallel_owner_initialization_does_not_race_process_group() {
        for _ in 0..2 {
            let results = futures::future::join_all((0..32).map(|_| async {
                let mut command = Command::new("/bin/sleep");
                command.arg("120");
                let mut owned = spawn(&mut command)?;
                owned.kill().await
            }))
            .await;
            for result in results {
                result.expect("owner initialization must not race process-group setup");
            }
        }
    }
    /// exec 会换掉进程的身份版本。清理信号若恰好落在两次 exec 之间，旧版本的令牌
    /// 会被内核拒收，必须按新身份重发；否则清理失败并留下孤儿进程。
    /// 子进程不停 exec 自己，让每次关闭都有机会撞上这个窗口。
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn cleanup_signals_survive_a_provider_that_keeps_exec_ing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("exec-loop.sh");
        std::fs::write(&script, "#!/bin/sh\nexec \"$0\"\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..15 {
            let results = futures::future::join_all((0..16).map(|index| {
                let script = script.clone();
                async move {
                    let mut owned = spawn(&mut Command::new(&script))?;
                    tokio::time::sleep(Duration::from_millis(index)).await;
                    owned.kill().await
                }
            }))
            .await;
            for result in results {
                result.expect("a concurrent exec must not lose the cleanup signal");
            }
        }
        let survivors = std::process::Command::new("/usr/bin/pgrep")
            .arg("-f")
            .arg(&script)
            .output()
            .unwrap();
        assert!(survivors.stdout.is_empty(), "exec-looping provider leaked");
    }
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn owner_ready_confirms_root_group_isolation_before_immediate_close() {
        futures::future::join_all((0..16).map(|_| async {
            let mut command = Command::new("/bin/sleep");
            command.arg("120");
            let mut owned = spawn(&mut command).unwrap();
            // /bin/sleep is gated until readiness; find the unique direct child.
            let owner_pid = owned.id().unwrap();
            let output = std::process::Command::new("/bin/ps")
                .args(["-axo", "pid=,ppid=,pgid="])
                .output()
                .unwrap();
            let root = String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .find_map(|line| {
                    let fields: Vec<u32> = line
                        .split_whitespace()
                        .filter_map(|s| s.parse().ok())
                        .collect();
                    if fields.len() == 3 && fields[1] == owner_pid {
                        Some((fields[0], fields[2]))
                    } else {
                        None
                    }
                })
                .expect("ready owner must own its direct provider child");
            assert_eq!(
                root.0, root.1,
                "root must have an isolated group at readiness"
            );
            assert_ne!(root.1, owner_pid, "root cannot share owner group");
            tokio::time::timeout(Duration::from_secs(5), owned.kill())
                .await
                .unwrap()
                .unwrap();
        }))
        .await;
    }
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn provider_group_shutdown_cannot_kill_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("detached");
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-c", "import os,time,sys,signal; p=os.fork(); os.setsid() if p==0 else None; open(sys.argv[1]+('child' if p==0 else 'root'),'w').write(str(os.getpid())); time.sleep(120) if p==0 else sys.stdin.read(); os.killpg(os.getpgrp(),signal.SIGKILL)"]).arg(&path);
        let mut owned = spawn(&mut command).unwrap();
        let child_path = path.with_file_name("detachedchild");
        let root_path = path.with_file_name("detachedroot");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !root_path.exists() || !child_path.exists() {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let child = std::fs::read_to_string(child_path).unwrap();
        owned.stdin.take();
        let result = tokio::time::timeout(Duration::from_secs(5), owned.wait()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let survivor = alive(&child);
        if survivor {
            std::process::Command::new("kill")
                .args(["-KILL", &child])
                .status()
                .unwrap();
        }
        assert!(
            result.unwrap().is_ok(),
            "provider group shutdown killed lifecycle owner"
        );
        assert!(
            !survivor,
            "provider group shutdown left detached descendant"
        );
    }
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn root_sigkill_reaps_detached_session_without_harming_unrelated_process() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("detached");
        let mut unrelated = std::process::Command::new("/bin/sleep")
            .arg("120")
            .spawn()
            .unwrap();
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-c", "import os,time,sys; p=os.fork(); os.setsid() if p==0 else None; open(sys.argv[1]+('child' if p==0 else 'root'),'w').write(str(os.getpid())); time.sleep(120)"]).arg(&path);
        let mut owned = spawn(&mut command).unwrap();
        let parallel_path = dir.path().join("parallel");
        let mut parallel_command = Command::new("/usr/bin/python3");
        parallel_command.args(["-c", "import os,time,sys; open(sys.argv[1],'w').write(str(os.getpid())); time.sleep(120)"]).arg(&parallel_path);
        let mut parallel = spawn(&mut parallel_command).unwrap();
        let root_path = path.with_file_name("detachedroot");
        let child_path = path.with_file_name("detachedchild");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !root_path.exists() || !child_path.exists() || !parallel_path.exists() {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let root = std::fs::read_to_string(root_path).unwrap();
        let child = std::fs::read_to_string(child_path).unwrap();
        assert!(alive(&root) && alive(&child));
        std::process::Command::new("kill")
            .args(["-KILL", &root])
            .status()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), owned.wait())
            .await
            .unwrap()
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let survivor = alive(&child);
        let parallel_pid = std::fs::read_to_string(parallel_path).unwrap();
        let parallel_alive = alive(&parallel_pid);
        parallel.kill().await.unwrap();
        assert!(
            !alive(&parallel_pid),
            "normal owner cancellation must reap its root"
        );
        let unrelated_alive = unrelated.try_wait().unwrap().is_none();
        if survivor {
            std::process::Command::new("kill")
                .args(["-KILL", &child])
                .status()
                .unwrap();
        }
        unrelated.kill().unwrap();
        unrelated.wait().unwrap();
        assert!(unrelated_alive, "unrelated process must survive");
        assert!(parallel_alive, "concurrent independent owner must survive");
        assert!(!survivor, "setsid descendant survived root SIGKILL");
    }
    #[tokio::test]
    async fn service_sigkill_reaps_cli_and_its_child() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pids");
        let mut owner = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "agent_gateway::process::tests::owner_helper",
                "--ignored",
            ])
            .env("AGENT_GATE_OWNER_TEST", &path)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let pids = loop {
            let raw = std::fs::read_to_string(&path).unwrap_or_default();
            let pids: Vec<String> = raw.lines().map(str::to_owned).collect();
            if pids.len() == 2 {
                break pids;
            }
            assert!(std::time::Instant::now() < deadline, "probe not ready");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(
            pids.iter().all(|pid| alive(pid)),
            "probe processes must be alive before owner SIGKILL"
        );
        owner.kill().unwrap();
        owner.wait().unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        let survivors: Vec<_> = pids.iter().filter(|pid| alive(pid)).collect();
        for pid in &survivors {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", pid])
                .status();
        }
        assert!(
            survivors.is_empty(),
            "service SIGKILL left owned processes alive: {survivors:?}"
        );
    }
}
