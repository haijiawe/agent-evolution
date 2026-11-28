//! A remote command shell transported by OpenSSH.
//!
//! This is deliberately narrower than a remote sandbox: it executes one
//! command line on an SSH host, under a remote workspace, and returns the
//! remote exit status and output through the same `hearth-exec` pipe the local
//! shell uses. The `fs_*` tools still read and write the local workspace; the
//! caller must arrange for the remote workspace to be a live, writable copy of
//! that tree (a shared mount or an operator-managed bidirectional sync). A
//! one-time clone or a read-only remote mount is not enough. Calling this a
//! filesystem sandbox would be a lie.
//!
//! OpenSSH is the only transport. Authentication and host keys stay in the
//! operator's `~/.ssh/config` and known_hosts; the harness passes no password,
//! opens no PTY, and refuses to guess a host key. A missing key or unknown host
//! is an error, never an interactive prompt.

use std::time::Duration;

use hearth_exec::Command;

/// Stable text for an invalid SSH target or workspace.
pub const ERR_REMOTE_INVALID: &str = "remote: invalid ssh target or workspace";
/// Stable text for an attempt to use `escalate` on a remote shell.
pub const ERR_REMOTE_ESCALATION: &str = "remote_escalation_unsupported";

/// One SSH destination and the absolute directory commands run in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteShell {
    target: String,
    workspace: String,
    port: Option<u16>,
    identity: Option<String>,
}

impl RemoteShell {
    /// Validate and construct a remote shell.
    ///
    /// The target is not parsed as a URI: it is exactly what OpenSSH accepts
    /// (`user@host`, an alias from `~/.ssh/config`, or `[::1]`). It must not
    /// begin with `-` or contain whitespace, because OpenSSH would read either
    /// as an option or split it into two arguments.
    pub fn new(target: impl Into<String>, workspace: impl Into<String>) -> Result<Self, String> {
        let target = target.into();
        let workspace = workspace.into();
        if target.is_empty()
            || target.starts_with('-')
            || target.chars().any(char::is_whitespace)
            || !target.chars().all(|ch| {
                ch.is_ascii_alphanumeric()
                    || matches!(ch, '.' | '_' | '-' | '@' | ':' | '[' | ']' | '%')
            })
        {
            return Err(format!(
                "{ERR_REMOTE_INVALID}: target must be an OpenSSH destination such as user@host or an alias"
            ));
        }
        if workspace.is_empty()
            || !workspace.starts_with('/')
            || workspace.contains('\0')
            || workspace.contains('\n')
            || workspace.contains('\r')
        {
            return Err(format!(
                "{ERR_REMOTE_INVALID}: workspace must be an absolute POSIX path"
            ));
        }
        Ok(Self {
            target,
            workspace,
            port: None,
            identity: None,
        })
    }

    /// Use a non-default SSH port.
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Pass an identity file to OpenSSH. The file is still read by OpenSSH,
    /// never by this process.
    pub fn with_identity(mut self, identity: impl Into<String>) -> Result<Self, String> {
        let identity = identity.into();
        if identity.is_empty() || identity.contains('\0') || identity.contains('\n') {
            return Err(format!(
                "{ERR_REMOTE_INVALID}: identity path is empty or malformed"
            ));
        }
        self.identity = Some(identity);
        Ok(self)
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// The explicit non-default port, when one was configured.
    pub fn port(&self) -> Option<u16> {
        self.port
    }

    /// Build the `ssh` command for one already-validated shell command.
    ///
    /// `cd` and the command are single-quoted for the remote shell. The
    /// workspace itself is validated above; quoting is still applied so a
    /// legitimate apostrophe cannot end the quote and inject another command.
    pub fn command(&self, command: &str, timeout: Duration) -> Command {
        self.command_with_timeout(command, Some(timeout))
    }

    /// Build the same SSH command with no harness deadline.
    ///
    /// The browser terminal has no timeout: a person watching a build decides
    /// when to stop it, and the cancel frame is the only thing that should end
    /// it early. The remote shell still receives the same `cd` and quoting.
    pub fn command_unbounded(&self, command: &str) -> Command {
        self.command_with_timeout(command, None)
    }

    fn command_with_timeout(&self, command: &str, timeout: Option<Duration>) -> Command {
        let mut args = vec![
            "-T".to_string(),
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-o".to_string(),
            "StrictHostKeyChecking=yes".to_string(),
            "-o".to_string(),
            "ConnectTimeout=10".to_string(),
            "-o".to_string(),
            "LogLevel=ERROR".to_string(),
        ];
        if let Some(port) = self.port {
            args.push("-p".to_string());
            args.push(port.to_string());
        }
        if let Some(identity) = &self.identity {
            args.push("-i".to_string());
            args.push(identity.clone());
        }
        args.push(self.target.clone());
        args.push(format!(
            "cd {} && exec /bin/sh -lc {}",
            shell_quote(&self.workspace),
            shell_quote(command)
        ));

        // The SSH client needs the agent socket and its configuration files.
        // Pass the baseline environment explicitly, not the harness's full
        // environment: a remote shell must not inherit API keys.
        let mut env = Vec::new();
        for name in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "SystemRoot",
            "SystemDrive",
            "windir",
            "COMSPEC",
            "PATHEXT",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "TZ",
            // OpenSSH on Windows reads its host-key and configuration state
            // through ProgramData; without it ssh exits 255 before writing a
            // diagnostic. This is a directory name, not a secret.
            "ProgramData",
            "SSH_AUTH_SOCK",
        ] {
            if let Ok(value) = std::env::var(name) {
                env.push(format!("{name}={value}"));
            }
        }
        let command = Command::new("ssh").args(args).env(env);
        match timeout {
            Some(timeout) => command.timeout(timeout),
            None => command,
        }
    }
}

/// Quote one value for `/bin/sh`.
///
/// The single-quote form is the only one with no metacharacters: every
/// apostrophe becomes `'\''`. A newline inside a quoted string stays literal
/// to the remote shell, which is what a caller writing a multi-line script
/// asked for.
pub(crate) fn shell_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_and_workspace_are_validated_before_spawn() {
        assert!(RemoteShell::new("deploy@example.com", "/srv/repo").is_ok());
        assert!(RemoteShell::new("build-box", "/srv/repo").is_ok());
        assert!(RemoteShell::new("-oProxyCommand=bad", "/srv/repo").is_err());
        assert!(RemoteShell::new("user@host with space", "/srv/repo").is_err());
        assert!(RemoteShell::new("user@host", "relative/path").is_err());
        assert!(RemoteShell::new("user@host", "/srv/repo\nrm -rf /").is_err());
    }

    #[test]
    fn command_quotes_both_the_workspace_and_the_shell_line() {
        let remote = RemoteShell::new("user@host", "/srv/it's here").expect("remote");
        let command = remote.command("printf '%s\\n' \"$HOME\"", Duration::from_secs(9));
        assert_eq!(command.path, "ssh");
        let last = command.args.last().expect("remote command");
        assert!(last.starts_with("cd '/srv/it'\\''s here' && exec /bin/sh -lc '"));
        assert!(last.contains("printf"));
        assert_eq!(command.timeout, Some(Duration::from_secs(9)));
    }

    #[test]
    fn a_port_and_identity_are_separate_arguments() {
        let remote = RemoteShell::new("user@host", "/srv/repo")
            .expect("remote")
            .with_port(2222)
            .with_identity("/home/me/.ssh/id_ed25519")
            .expect("identity");
        let command = remote.command("true", Duration::from_secs(1));
        let joined = command.args.join(" ");
        assert!(joined.contains("-p 2222"));
        assert!(joined.contains("-i /home/me/.ssh/id_ed25519"));
        assert!(joined.contains("BatchMode=yes"));
        assert!(joined.contains("StrictHostKeyChecking=yes"));
    }

    #[test]
    fn the_environment_does_not_inherit_secrets() {
        let remote = RemoteShell::new("user@host", "/srv/repo").expect("remote");
        let command = remote.command("true", Duration::from_secs(1));
        let env = command.env.expect("explicit environment");
        assert!(env.iter().any(|entry| entry.starts_with("PATH=")));
        if std::env::var("SSH_AUTH_SOCK").is_ok() {
            assert!(env.iter().any(|entry| entry.starts_with("SSH_AUTH_SOCK=")));
        }
        assert!(!env.iter().any(|entry| entry.starts_with("HEARTH_")));
    }
}
