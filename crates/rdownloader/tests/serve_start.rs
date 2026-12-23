//! The start of a real `rdownloader serve` (RD-1560-07): the listener is bound before anything
//! runs, so a port another program holds ends the start with an error -- before the queue
//! starts a runner and before the local control file says the service runs.

use std::{
    path::Path,
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

#[path = "serve_start/roll_back.rs"]
mod roll_back;
#[path = "serve_start/vault.rs"]
mod vault;

const PROGRAM: &str = env!("CARGO_BIN_EXE_rdownloader");
/// How long a start that fails at its bind may take: it opens the store and reads the
/// settings, nothing more.
const WITHIN: Duration = Duration::from_secs(60);

#[test]
fn a_port_another_program_holds_ends_the_start_before_anything_runs() {
    let directory = tempfile::tempdir().expect("tempdir");
    let root = directory.path();
    let data = root.join("data");
    for folder in [data.join("scripts"), root.join("no-bundled-plugins")] {
        std::fs::create_dir_all(folder).expect("folder");
    }
    // Held for the whole case: the service has to find the port taken.
    let held = std::net::TcpListener::bind("127.0.0.1:0").expect("hold a port");
    let port = held.local_addr().expect("held address").port();
    let (status, output) = start_on_a_held_port(Path::new(PROGRAM), root, port);
    drop(held);

    assert!(
        !status.success(),
        "a start that cannot bind ends with an error\n{output}"
    );
    assert!(
        output.contains(&format!("listen on 127.0.0.1:{port}")),
        "the error names the address it could not bind\n{output}"
    );
    // The scheduler says this as part of its start, before its first dispatch.
    assert!(
        !output.contains("loaded installed resolver components"),
        "the queue started although the port was taken\n{output}"
    );
    assert!(
        !data.join(rd_api::local_control::FILE).exists(),
        "the local control file was written although the port was taken"
    );
}

/// `program serve` on `root/data`, told to listen on a port that is taken: how it ended and
/// what it wrote.
fn start_on_a_held_port(program: &Path, root: &Path, port: u16) -> (ExitStatus, String) {
    let data = root.join("data");
    let log_path = root.join("service.log");
    let log = std::fs::File::create(&log_path).expect("log file");
    let errors = log.try_clone().expect("log file");

    let mut child = Command::new(program)
        .arg("serve")
        .arg("--database")
        .arg(data.join("rdownloader.sqlite3"))
        .arg("--downloads")
        .arg(root.join("downloads"))
        .arg("--plugin-root")
        .arg(data.join("plugins"))
        .arg("--bundled-plugins")
        .arg(root.join("no-bundled-plugins"))
        .arg("--no-default-plugin-key")
        .arg("--listen")
        .arg(format!("127.0.0.1:{port}"))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(errors)
        .spawn()
        .expect("start rdownloader serve");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("service status") {
            break status;
        }
        if started.elapsed() > WITHIN {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the service kept running on a port it could not bind\n{}",
                read(&log_path)
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    (status, read(&log_path))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}
