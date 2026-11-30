//! A response larger than one frame must still reach the client.
//!
//! The snapshot table grows quadratically because every snapshot lists the
//! layers of the image it was taken from, so a store with a few hundred
//! snapshots answers `snapshots` with more than `obd_protocol::MAX_FRAME`
//! bytes. A single-frame protocol refused that answer and closed the session,
//! which the caller reported as "failed to fill whole buffer".
use obd_protocol::{call, Operation, MAX_FRAME};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn start(root: &Path) -> Daemon {
    let mut command = Command::new(env!("CARGO_BIN_EXE_overlaybd-macosd"));
    command
        .arg(root)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let daemon = Daemon(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::os::unix::net::UnixStream::connect(root.join("control.sock")).is_err() {
        assert!(Instant::now() < deadline, "daemon did not listen in time");
        std::thread::sleep(Duration::from_millis(20));
    }
    daemon
}
fn call_blocking(runtime: &tokio::runtime::Runtime, root: &Path, value: Value) -> Value {
    runtime.block_on(async {
        let mut stream = tokio::net::UnixStream::connect(root.join("control.sock"))
            .await
            .unwrap();
        let operation: Operation = serde_json::from_value(value).unwrap();
        call(&mut stream, operation).await.unwrap()
    })
}

#[test]
fn serves_a_snapshot_table_larger_than_one_frame() {
    let temp = tempfile::tempdir().unwrap();
    let root: PathBuf = temp.path().join("store");
    let _daemon = start(&root);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    call_blocking(
        &runtime,
        &root,
        json!({"op":"create","id":"image","geometry":{"virtual_size":65536,"logical_block_size":512}}),
    );
    let mut count = 0;
    while serde_json::to_vec(&call_blocking(&runtime, &root, json!({"op":"snapshots"})))
        .unwrap()
        .len()
        <= MAX_FRAME
    {
        assert!(count < 2000, "snapshot table never exceeded one frame");
        call_blocking(
            &runtime,
            &root,
            json!({"op":"snapshot","id":"image","name":format!("snapshot-{count:05}")}),
        );
        count += 1;
    }
    let response = call_blocking(&runtime, &root, json!({"op":"snapshots"}));
    let encoded = serde_json::to_vec(&response).unwrap();
    println!("snapshots={count} frames={}", encoded.len());
    assert!(encoded.len() > MAX_FRAME);
    assert_eq!(response.as_array().unwrap().len(), count);
}
