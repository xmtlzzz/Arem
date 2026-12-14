//! C-01: one named-pipe owner is the process-wide single-owner boundary.
//!
//! Binding is atomic (`FILE_FLAG_FIRST_PIPE_INSTANCE`), so a second runtime,
//! tray or popup executor must fail before it can serve a single request.

use std::time::{SystemTime, UNIX_EPOCH};

use arem_core::IpcResponse;
use arem_win::PipeServer;

fn unique_pipe(label: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        r"\\.\pipe\arem-runtime-{label}-{}-{nanos}",
        std::process::id()
    )
}

#[test]
fn named_pipe_has_exactly_one_listener_owner() {
    let name = unique_pipe("owner");
    let first = PipeServer::start(&name, |_| IpcResponse::Ack)
        .expect("the first owner must acquire and serve the pipe");
    assert!(
        PipeServer::try_bind(&name)
            .expect("contending bind must not fail at the OS level")
            .is_none(),
        "a second listener must be rejected while the first owns the name"
    );

    drop(first);
    let replacement = PipeServer::start(&name, |_| IpcResponse::Ack)
        .expect("the name is free once the previous owner is dropped");
    drop(replacement);
}
