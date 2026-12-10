//! The app started as run_code's runner, as Arko starts it for a run of the
//! agent's code: with the runner's argument, no environment, and pipes for
//! standard input and output. It answers as the runner before anything of
//! the app starts, so the code runs in a process with no window.
#![cfg(feature = "code-mode")]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

/// How long the runner may take to answer.
const WAIT: Duration = Duration::from_secs(60);

/// What the runner writes before its first frame starts with this.
const MAGIC: &[u8] = b"\0arko-code-runner ";

/// The app's program, which Cargo builds for this test. A compiler run
/// through a POSIX shell (a wrapper such as sccache's) may lose the variable
/// that names it, whose name has a hyphen, so the program is also found
/// beside the test's own folder, where Cargo puts it.
fn program() -> PathBuf {
    if let Some(path) = option_env!("CARGO_BIN_EXE_arko-studio") {
        return path.into();
    }
    let test = std::env::current_exe().unwrap();
    let profile = test.parent().and_then(Path::parent).unwrap();
    profile.join(format!("arko-studio{}", std::env::consts::EXE_SUFFIX))
}

/// `message` as a frame, its length in 4 bytes, little-endian, then its
/// JSON.
fn frame(message: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(message).unwrap();
    let mut frame = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
    frame.extend(body);
    frame
}

/// Reads the runner's magic line, then its first frame.
fn read_reply(mut out: ChildStdout) -> Result<(Vec<u8>, Value), String> {
    let mut magic = Vec::new();
    let mut byte = [0; 1];
    while byte[0] != b'\n' {
        out.read_exact(&mut byte)
            .map_err(|error| format!("no magic line ({error}), {magic:?} so far"))?;
        magic.push(byte[0]);
    }
    let mut length = [0; 4];
    out.read_exact(&mut length)
        .map_err(|error| format!("no frame ({error})"))?;
    let mut body = vec![0; u32::from_le_bytes(length) as usize];
    out.read_exact(&mut body)
        .map_err(|error| format!("a cut frame ({error})"))?;
    let message = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    Ok((magic, message))
}

/// The runner's error output, once it has ended.
fn stderr(child: &mut Child) -> String {
    let mut text = String::new();
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut text);
    }
    text
}

#[test]
fn started_as_the_runner_the_app_runs_the_code_and_exits() {
    use arko::code_mode::{
        COMPUTE_SECONDS, CPU_SECONDS, HEAP_BYTES, MAX_CALLS, OS_ADDRESS_SPACE_BYTES,
        OS_MEMORY_BYTES, RUNNER_ARGUMENT, STACK_BYTES,
    };
    let mut child = Command::new(program())
        .arg(RUNNER_ARGUMENT)
        .env_clear()
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = json!({
        "type": "start",
        "code": "const squares = [1, 2, 3].map((n) => n * n);\nreturn squares.join(' ');",
        "tools": [],
        "limits": {
            "compute_ms": COMPUTE_SECONDS * 1000,
            "heap_bytes": HEAP_BYTES,
            "stack_bytes": STACK_BYTES,
            "calls": MAX_CALLS,
            "os_memory_bytes": OS_MEMORY_BYTES,
            "os_address_space_bytes": OS_ADDRESS_SPACE_BYTES,
            "cpu_seconds": CPU_SECONDS,
        },
    });
    let mut input = child.stdin.take().unwrap();
    input.write_all(&frame(&start)).unwrap();
    input.flush().unwrap();
    // Read on a thread of its own, so an app that started instead of the
    // runner fails the test rather than hanging it.
    let out = child.stdout.take().unwrap();
    let (sender, reply) = mpsc::channel();
    std::thread::spawn(move || sender.send(read_reply(out)));
    let reply = reply.recv_timeout(WAIT);
    let (magic, done) = match reply {
        Ok(Ok(reply)) => reply,
        Ok(Err(why)) => {
            let _ = child.wait();
            panic!("{why}. The runner wrote:\n{}", stderr(&mut child));
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "no answer in {WAIT:?}. The program wrote:\n{}",
                stderr(&mut child)
            );
        }
    };
    assert!(magic.starts_with(MAGIC), "{magic:?}");
    assert_eq!(done["type"], "done", "{done}");
    assert_eq!(done["ended"]["kind"], "returned", "{done}");
    assert_eq!(done["ended"]["value"], "1 4 9", "{done}");
    // It ends with its Done.
    drop(input);
    let status = child.wait().unwrap();
    assert!(status.success(), "{status}: {}", stderr(&mut child));
}
