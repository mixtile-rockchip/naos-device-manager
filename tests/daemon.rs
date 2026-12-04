use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn request(
    path: &Path,
    method: &str,
    route: &str,
    headers: &str,
    body: &str,
) -> std::io::Result<String> {
    let mut socket = UnixStream::connect(path)?;
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    let request = format!(
        "{method} {route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(request.as_bytes())?;
    let mut result = String::new();
    socket.read_to_string(&mut result)?;
    Ok(result)
}

fn await_daemon(socket: &Path, daemon: &mut Daemon) {
    let latest = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(response) = request(socket, "GET", "/healthz", "", "") {
            assert!(response.starts_with("HTTP/1.1 200 OK"));
            assert!(response.contains(r#"{"status":"ok"}"#));
            return;
        }
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "test service exited before listening"
        );
        assert!(Instant::now() < latest, "test service did not become ready");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn binary_serves_uses_unix_cli_and_shuts_down_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let ini = dir.path().join("device.ini");
    let socket = dir.path().join("core.sock");
    let state = dir.path().join("state");
    fs::write(
        &ini,
        format!(
            "[core]\nsocket={}\nstate_dir={}\n[http]\nenabled=false\n[watchdog]\nenabled=false\n",
            socket.display(),
            state.display()
        ),
    )
    .unwrap();

    let binary = env!("CARGO_BIN_EXE_naos-core");
    let mut daemon = Daemon(
        Command::new(binary)
            .arg("--config")
            .arg(&ini)
            .arg("serve")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    await_daemon(&socket, &mut daemon);
    assert_eq!(
        fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
        0o600
    );
    for (arguments, key, expected) in [
        (vec!["tasks"], "tasks", serde_json::json!([])),
        (
            vec!["hawkbit", "status"],
            "enabled",
            serde_json::json!(false),
        ),
    ] {
        let result = Command::new(binary)
            .arg("--config")
            .arg(&ini)
            .args(arguments)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let json: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(json[key], expected);
        assert!(result.stdout.ends_with(b"\n"));
    }

    for (method, route, headers, body, status) in [
        ("HEAD", "/healthz", "", "", 200),
        ("POST", "/healthz", "", "", 405),
        (
            "GET",
            "/v1/update-tasks/private-id?token=private-query",
            "",
            "",
            404,
        ),
        ("GET", "/private-unknown", "", "", 404),
        (
            "POST",
            "/v1/hawkbit/reload",
            "Origin: https://private-origin.invalid\r\nContent-Type: application/json\r\n",
            r#"{"token":"private-body"}"#,
            403,
        ),
    ] {
        let response = request(&socket, method, route, headers, body).unwrap();
        assert!(
            response.starts_with(&format!("HTTP/1.1 {status} ")),
            "{response}"
        );
    }
    // Signal the test process only. This uses the daemon's normal OpenRC stop path.
    assert_eq!(
        unsafe { libc::kill(daemon.0.id() as i32, libc::SIGTERM) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = daemon.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "test service did not stop");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!socket.exists());
    assert_eq!(
        fs::metadata(state).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let stdout = std::io::read_to_string(daemon.0.stdout.take().unwrap()).unwrap();
    assert!(!stdout.contains("private-"), "{stdout}");
    let mut requests = Vec::new();
    for line in stdout.lines().filter(|line| line.starts_with("api ")) {
        let (request, timing) = line.split_once(" duration_ms=").expect(line);
        let duration_ms = timing.split_ascii_whitespace().next().expect(line);
        assert!(duration_ms.parse::<u64>().is_ok(), "{line}");
        requests.push(request);
    }
    requests.sort_unstable();
    assert_eq!(
        requests,
        [
            "api GET /v1/hawkbit status=200",
            "api GET /v1/update-tasks status=200",
            "api GET /v1/update-tasks/{id} status=404",
            "api GET <unmatched> status=404",
            "api POST /healthz status=405",
            "api POST /v1/hawkbit/reload status=403",
        ]
    );
}
