use git2::Repository;

use super::{error::Result, HookResult, HookRunResponse, HooksError};

use std::{
    ffi::{OsStr, OsString},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output},
    str::FromStr,
    sync::mpsc,
    thread,
};

/// A chunk emitted by a running hook process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookOutput {
    /// Standard output bytes.
    Stdout(Vec<u8>),
    /// Standard error bytes.
    Stderr(Vec<u8>),
}

pub struct HookPaths {
    pub git: PathBuf,
    pub hook: PathBuf,
    pub pwd: PathBuf,
}

const CONFIG_HOOKS_PATH: &str = "core.hooksPath";
const DEFAULT_HOOKS_PATH: &str = "hooks";
const ENOEXEC: i32 = 8;

impl HookPaths {
    /// A configured hooks path replaces the default path, even when the hook is absent there.
    pub(crate) fn new(repo: &Repository, hook: &str) -> Result<Self> {
        let pwd = repo.workdir().unwrap_or_else(|| repo.path()).to_path_buf();

        let git_dir = repo.path().to_path_buf();

        if let Some(config_path) = Self::config_hook_path(repo)? {
            let hooks_path = PathBuf::from(config_path);

            let hook = Self::expand_path(&hooks_path.join(hook), &pwd)?;

            return Ok(Self {
                git: git_dir,
                hook,
                pwd,
            });
        }

        Ok(Self {
            git: git_dir,
            hook: repo.commondir().join(DEFAULT_HOOKS_PATH).join(hook),
            pwd,
        })
    }

    /// Expand path according to the rule of githooks and config
    /// core.hooksPath
    fn expand_path(path: &Path, pwd: &Path) -> Result<PathBuf> {
        let hook_expanded =
            shellexpand::full(path.as_os_str().to_str().ok_or(HooksError::PathToString)?)?;
        let hook_expanded =
            PathBuf::from_str(hook_expanded.as_ref()).map_err(|_| HooksError::PathToString)?;

        // `man git-config`:
        //
        // > A relative path is taken as relative to the
        // > directory where the hooks are run (see the
        // > "DESCRIPTION" section of githooks[5]).
        //
        // `man githooks`:
        //
        // > Before Git invokes a hook, it changes its
        // > working directory to either $GIT_DIR in a bare
        // > repository or the root of the working tree in a
        // > non-bare repository.
        //
        // I.e. relative paths in core.hooksPath in non-bare
        // repositories are always relative to GIT_WORK_TREE.
        Ok({
            if hook_expanded.is_absolute() {
                hook_expanded
            } else {
                pwd.join(hook_expanded)
            }
        })
    }

    fn config_hook_path(repo: &Repository) -> Result<Option<String>> {
        Ok(repo.config()?.get_string(CONFIG_HOOKS_PATH).ok())
    }

    /// was a hook file found and is it executable
    pub fn found(&self) -> bool {
        self.hook.exists() && is_executable(&self.hook)
    }

    #[cfg(test)]
    pub fn run_hook(&self, args: &[&str]) -> Result<HookResult> {
        self.run_hook_os_str_with_stdin_streaming(args, None, &mut |_| {})
    }

    /// Run a hook while reporting stdout and stderr chunks as they arrive.
    pub fn run_hook_os_str_with_stdin_streaming<I, S>(
        &self,
        args: I,
        stdin: Option<&[u8]>,
        output: &mut dyn FnMut(HookOutput),
    ) -> Result<HookResult>
    where
        I: IntoIterator<Item = S> + Copy,
        S: AsRef<OsStr>,
    {
        let hook = self.hook.clone();
        log::trace!("run hook '{}' in '{}'", hook.display(), self.pwd.display());

        let mut run_command = |command: &mut Command| {
            let mut child = command
                .args(args)
                .current_dir(&self.pwd)
                .with_no_window()
                .stdin(if stdin.is_some() {
                    std::process::Stdio::piped()
                } else {
                    std::process::Stdio::null()
                })
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()?;

            if let (Some(mut stdin_handle), Some(input)) = (child.stdin.take(), stdin) {
                use std::io::{ErrorKind, Write};

                // Write stdin to hook process
                // Ignore broken pipe - hook may exit early without reading all input
                let _ = stdin_handle
                    .write_all(input)
                    .inspect_err(|e| match e.kind() {
                        ErrorKind::BrokenPipe => {
                            log::debug!("Hook closed stdin early");
                        }
                        _ => log::warn!("Failed to write stdin to hook: {e}"),
                    });
            }

            wait_streaming(child, output)
        };

        let output = if cfg!(windows) {
            // execute hook in shell
            let command = {
                // SEE: https://pubs.opengroup.org/onlinepubs/9699919799/utilities/V3_chap02.html#tag_18_02_02
                // Enclosing characters in single-quotes ( '' ) shall preserve the literal value of each character within the single-quotes.
                // A single-quote cannot occur within single-quotes.
                const REPLACEMENT: &str = concat!(
                    "'",   // closing single-quote
                    "\\'", // one escaped single-quote (outside of single-quotes)
                    "'",   // new single-quote
                );

                let mut os_str = OsString::new();
                os_str.push("'");
                if let Some(hook) = hook.to_str() {
                    os_str.push(hook.replace('\'', REPLACEMENT));
                } else {
                    #[cfg(windows)]
                    {
                        use std::os::windows::ffi::OsStrExt;
                        if hook
                            .as_os_str()
                            .encode_wide()
                            .any(|x| x == u16::from(b'\''))
                        {
                            // TODO: escape single quotes instead of failing
                            return Err(HooksError::PathToString);
                        }
                    }

                    os_str.push(hook.as_os_str());
                }
                os_str.push("'");
                os_str.push(" \"$@\"");

                os_str
            };
            run_command(sh_command().arg("-c").arg(command).arg(&hook))
        } else {
            // execute hook directly
            match run_command(&mut Command::new(&hook)) {
                Err(err) if err.raw_os_error() == Some(ENOEXEC) => {
                    run_command(sh_command().arg(&hook))
                }
                result => result,
            }
        }?;

        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();

        // Get exit code, or fail if process was killed by signal
        let code = output.status.code().ok_or(HooksError::NoExitCode)?;

        Ok(HookResult::Run(HookRunResponse {
            hook,
            stdout,
            stderr,
            code,
        }))
    }
}

enum StreamMessage {
    Output(HookOutput),
    Error(std::io::Error),
}

fn wait_streaming(
    mut child: std::process::Child,
    callback: &mut dyn FnMut(HookOutput),
) -> std::io::Result<Output> {
    let (sender, receiver) = mpsc::channel();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_thread = stdout.map(|stdout| {
        let sender = sender.clone();
        thread::spawn(move || pump_stream(stdout, true, &sender))
    });
    let stderr_thread = stderr.map(|stderr| {
        let sender = sender.clone();
        thread::spawn(move || pump_stream(stderr, false, &sender))
    });
    drop(sender);

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stream_error = None;
    for message in receiver {
        match message {
            StreamMessage::Output(chunk) => {
                match &chunk {
                    HookOutput::Stdout(bytes) => stdout.extend_from_slice(bytes),
                    HookOutput::Stderr(bytes) => stderr.extend_from_slice(bytes),
                }
                callback(chunk);
            }
            StreamMessage::Error(error) => stream_error = Some(error),
        }
    }
    if let Some(handle) = stdout_thread {
        let _ = handle.join();
    }
    if let Some(handle) = stderr_thread {
        let _ = handle.join();
    }
    let status = child.wait()?;
    if let Some(error) = stream_error {
        return Err(error);
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn pump_stream(mut reader: impl Read, stdout: bool, sender: &mpsc::Sender<StreamMessage>) {
    let mut buffer = [0; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => {
                let bytes = buffer[..length].to_vec();
                let chunk = if stdout {
                    HookOutput::Stdout(bytes)
                } else {
                    HookOutput::Stderr(bytes)
                };
                if sender.send(StreamMessage::Output(chunk)).is_err() {
                    break;
                }
            }
            Err(error) => {
                let _ = sender.send(StreamMessage::Error(error));
                break;
            }
        }
    }
}

fn sh_command() -> Command {
    let mut command = Command::new(gix_path::env::shell());

    if cfg!(windows) {
        // This call forces Command to handle the Path environment correctly on windows,
        // the specific env set here does not matter
        // see https://github.com/rust-lang/rust/issues/37519
        command.env(
            "DUMMY_ENV_TO_FIX_WINDOWS_CMD_RUNS",
            "FixPathHandlingOnWindows",
        );

        // Use -l to avoid "command not found"
        command.arg("-l");
    }

    command
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let metadata = match path.metadata() {
        Ok(metadata) => metadata,
        Err(e) => {
            log::error!("metadata error: {e}");
            return false;
        }
    };

    let permissions = metadata.permissions();

    permissions.mode() & 0o111 != 0
}

#[cfg(windows)]
/// windows does not consider shell scripts to be executable so we consider everything
/// to be executable (which is not far from the truth for windows platform.)
const fn is_executable(_: &Path) -> bool {
    true
}

trait CommandExt {
    /// The process is a console application that is being run without a
    /// console window. Therefore, the console handle for the application is
    /// not set.
    ///
    /// This flag is ignored if the application is not a console application,
    /// or if it used with either `CREATE_NEW_CONSOLE` or `DETACHED_PROCESS`.
    ///
    /// See: <https://learn.microsoft.com/en-us/windows/win32/procthread/process-creation-flags>
    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn with_no_window(&mut self) -> &mut Self;
}

impl CommandExt for Command {
    /// On Windows, CLI applications that aren't the window's subsystem will
    /// create and show a console window that pops up next to the main
    /// application window when run. We disable this behavior by setting the
    /// `CREATE_NO_WINDOW` flag.
    #[inline]
    fn with_no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            self.creation_flags(Self::CREATE_NO_WINDOW);
        }

        self
    }
}

#[cfg(test)]
mod test {
    use super::HookPaths;
    use crate::sync::tests::repo_init;
    use git2::Repository;
    use std::path::Path;

    #[test]
    fn linked_worktree_uses_common_hooks_but_its_own_git_dir_and_cwd() {
        let (root, main) = repo_init().unwrap();
        let worktree_path = root.path().join("linked");
        main.worktree("linked", &worktree_path, None).unwrap();
        let linked = Repository::open(&worktree_path).unwrap();
        let paths = HookPaths::new(&linked, "pre-commit").unwrap();

        assert_eq!(paths.hook, main.path().join("hooks/pre-commit"));
        assert_eq!(paths.git, linked.path());
        assert_ne!(paths.git, main.path());
        assert_eq!(Some(paths.pwd.as_path()), linked.workdir());
    }

    #[test]
    fn test_hookspath_relative() {
        assert_eq!(
            HookPaths::expand_path(Path::new("pre-commit"), Path::new("example_git_root"),)
                .unwrap(),
            Path::new("example_git_root").join("pre-commit")
        );
    }

    #[test]
    fn test_hookspath_absolute() {
        let absolute_hook = std::env::current_dir().unwrap().join("pre-commit");
        assert_eq!(
            HookPaths::expand_path(&absolute_hook, Path::new("example_git_root"),).unwrap(),
            absolute_hook
        );
    }
}
