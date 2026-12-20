//! Linux Secret Service adapter. Run these blocking calls on the storage worker.
//! Values pass through pipes, never argv, process environment, logs or SQLite.

use std::io::Write;
use std::process::{Command, Stdio};

const UNAVAILABLE: &str = "System keyring unavailable. Check Secret Service and secret-tool.";

pub fn get_secret(id: &str) -> Result<String, String> {
    find_secret(id)?.ok_or_else(|| "Secret missing or keyring unavailable.".into())
}

/// `Ok(None)` only when secret-tool reports no matching item without an error.
pub fn find_secret(id: &str) -> Result<Option<String>, String> {
    // secret-tool only adds a newline on a TTY. Preserve all bytes from the pipe.
    run(id, Operation::Lookup)?
        .map(|bytes| {
            String::from_utf8(bytes).map_err(|_| "Keyring value is not valid UTF-8.".to_owned())
        })
        .transpose()
}

pub fn set_secret(id: &str, value: &str) -> Result<(), String> {
    if value.contains('\0') {
        return Err("Keyring values cannot contain a NUL character.".into());
    }
    run(id, Operation::Store(value)).map(drop)
}

pub fn delete_secret(id: &str) -> Result<(), String> {
    run(id, Operation::Clear).map(drop)
}

enum Operation<'a> {
    Lookup,
    Store(&'a str),
    Clear,
}

fn command(id: &str, op: &Operation<'_>) -> Result<Command, String> {
    if id.trim().is_empty() || id.contains('\0') {
        return Err("Missing or invalid keyring reference.".into());
    }
    let mut cmd = Command::new("/usr/bin/timeout");
    // Bound desktop unlock prompts, including a helper that ignores SIGTERM.
    cmd.args(["-k", "2s", "15s", "/usr/bin/secret-tool"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match op {
        Operation::Lookup => cmd
            .arg("lookup")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
        Operation::Store(_) => cmd
            .args(["store", "--label=Aether API Client"])
            .stdin(Stdio::piped()),
        Operation::Clear => cmd.arg("clear").stderr(Stdio::piped()),
    };
    // Prefix even user-defined IDs so they cannot be parsed as CLI options.
    cmd.args(["application", "rune-api", "variable"])
        .arg(format!("id:{id}"));
    Ok(cmd)
}

/// `Ok(None)` when no matching item exists.
fn run(id: &str, op: Operation<'_>) -> Result<Option<Vec<u8>>, String> {
    let mut child = command(id, &op)?.spawn().map_err(|_| UNAVAILABLE)?;
    if let Operation::Store(value) = op {
        let mut pipe = child.stdin.take().expect("piped keyring input");
        if pipe.write_all(value.as_bytes()).is_err() {
            drop(pipe);
            let _ = child.wait();
            return Err(UNAVAILABLE.into());
        }
    }
    let result = child.wait_with_output().map_err(|_| UNAVAILABLE)?;
    // secret-tool lookup and clear exit 1 without a diagnostic when no matching
    // item exists. Real service failures report an error. Never forward it to logs.
    let missing = matches!(op, Operation::Lookup | Operation::Clear)
        && result.status.code() == Some(1)
        && result.stderr.is_empty();
    if missing {
        return Ok(None);
    }
    if !result.status.success() {
        return Err(match op {
            Operation::Lookup => "Secret missing or keyring unavailable.",
            Operation::Store(_) => "Could not save the secret to the system keyring.",
            Operation::Clear => "Could not remove the secret from the system keyring.",
        }
        .into());
    }
    Ok(Some(result.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_does_not_enter_command_line_or_environment() {
        let cmd = command("--help", &Operation::Store("TEST_MARKER")).unwrap();
        assert!(!format!("{cmd:?}").contains("TEST_MARKER"));
        assert_eq!(cmd.get_args().last().unwrap(), "id:--help");
    }

    #[test]
    fn require_an_explicit_id_for_every_operation() {
        for op in [Operation::Lookup, Operation::Clear, Operation::Store("x")] {
            assert!(command("   ", &op).is_err());
            assert!(command("invalid\0id", &op).is_err());
        }
    }
}
