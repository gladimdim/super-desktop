//! Owner CLI adapters for the unchanged bridge pairing operations.
use crate::control::{is_hex, Command, Reply, Request};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::Instant;

pub fn execute(root: &Path, request: &Request, deadline: Instant) -> Reply {
    execute_with_lifecycle(
        root,
        request,
        deadline,
        crate::bridge::owner_pairing_request,
        crate::bridge::bridge_running,
        crate::bridge::start_bridge,
        crate::bridge::stop_bridge,
    )
}

fn bridge_error(request: &Request, error: &str, mutation: bool) -> Reply {
    // No raw response, invitation, token or arbitrary server text in receipts.
    if mutation && matches!(error, "bridge_not_responding" | "invalid_bridge_response") {
        return Reply::unknown(&request.request_id);
    }
    let (code, message) = match error {
        "cli_deadline" => ("timeout", "The local deadline expired before the next bridge operation."),
        "bridge_offline" => ("unavailable", "The bridge is stopped; start it with connection bridge start or in Settings → Connections."),
        "request_expired_or_already_decided" => ("not_found", "The pairing request expired or was already decided."),
        "revoke_old_devices_first" => ("limit_reached", "The bridge device limit was reached."),
        "invalid_code" => ("invalid_arguments", "A TV pairing code has 12 letters and digits, like K7QM-4XPA-9C0Z."),
        "no_matching_device" => ("not_found", "No TV is waiting with that pairing code."),
        "not_rejected" => ("not_found", "No rejected device has this exact ID."),
        "could_not_save_rejected_list" => ("operation_failed", "Could not persist the updated rejected-device list."),
        _ => ("unavailable", "The bridge could not complete this operation; inspect connection pending/list before another mutation."),
    };
    Reply::failure(&request.request_id, code, message)
}
fn private_output(path: &str) -> Result<(File, File), ()> {
    let path = Path::new(path);
    let parent = path.parent().ok_or(())?;
    if !path.is_absolute()
        || path.file_name().is_none()
        || parent.canonicalize().map_err(|_| ())? != parent
    {
        return Err(());
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent)
        .map_err(|_| ())?;
    let meta = dir.metadata().map_err(|_| ())?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(());
    }
    // Pin the checked directory even if its pathname is replaced concurrently.
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.file_name().unwrap().as_bytes()).map_err(|_| ())?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(());
    }
    Ok((unsafe { File::from_raw_fd(fd) }, dir))
}
#[cfg(test)]
fn execute_with(
    root: &Path,
    request: &Request,
    deadline: Instant,
    bridge: impl FnMut(&str, &str, Value) -> Result<Value, String>,
) -> Reply {
    execute_with_lifecycle(
        root,
        request,
        deadline,
        bridge,
        || false,
        || Err("unavailable".into()),
        || Err("unavailable".into()),
    )
}

fn execute_with_lifecycle(
    root: &Path,
    request: &Request,
    deadline: Instant,
    mut bridge: impl FnMut(&str, &str, Value) -> Result<Value, String>,
    mut is_running: impl FnMut() -> bool,
    mut start: impl FnMut() -> Result<(), String>,
    mut stop: impl FnMut() -> Result<(), String>,
) -> Reply {
    let mut run = || {
        let fail = |code, message| Reply::failure(&request.request_id, code, message);
        let mut call = |method, path, body| {
            if Instant::now() >= deadline {
                return Err("cli_deadline".into());
            }
            bridge(method, path, body)
        };
        if Instant::now() >= deadline {
            return fail("timeout", "Connection operation expired before dispatch.");
        }
        match &request.command {
            Command::ConnectionRead { pending } => {
                let (route, key) = if *pending {
                    ("/api/v1/pair/state", "requests")
                } else {
                    ("/api/v1/pair/devices", "devices")
                };
                match call("GET", route, json!({})) {
                    Ok(v) if v[key].is_array() => Reply::success(
                        &request.request_id,
                        json!({key:v[key],"source":"live-bridge","credentialsIncluded":false}),
                    ),
                    Ok(_) => fail(
                        "invalid_response",
                        "The bridge omitted its device/request inventory.",
                    ),
                    Err(e) => bridge_error(request, &e, false),
                }
            }
            Command::ConnectionInvite { output } => {
                // Reserve the file before consuming/replacing an invitation. An
                // empty file may remain on failure and is never overwritten.
                let (mut file, dir) = match private_output(output) {
                    Ok(v) => v,
                    Err(_) => return fail("invalid_arguments", "Use a new absolute output filename inside an existing owner-only directory, without symlink components."),
                };
                let invite = match call("POST", "/api/v1/pair/invitation", json!({})) {
                    Ok(v) => v,
                    Err(e) => return bridge_error(request, &e, true),
                };
                if invite["v"] != 3
                    || !invite["secret"].as_str().is_some_and(|s| is_hex(s, 48))
                    || invite["expiresIn"] != 300
                {
                    return Reply::unknown(&request.request_id);
                }
                let bytes = format!("{}\n", invite);
                if file
                    .write_all(bytes.as_bytes())
                    .and_then(|_| file.sync_all())
                    .and_then(|_| dir.sync_all())
                    .is_err()
                {
                    return Reply::unknown(&request.request_id);
                }
                Reply::success(
                    &request.request_id,
                    json!({"outcome":"created","output":output,"expiresIn":300,"singleUse":true,"secretIncluded":false}),
                )
            }
            Command::ConnectionDecide {
                id,
                code,
                approve,
                allow_access,
            } => {
                if !is_hex(id, 48) || code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
                    return fail("invalid_arguments", "Copy the exact request ID and six-digit comparison code from connection pending.");
                }
                if *approve && !allow_access {
                    return fail("denied", "Approval requires --allow-access after comparing the code on the requesting device.");
                }
                let pending = match call("GET", "/api/v1/pair/state", json!({})) {
                    Ok(v) => v,
                    Err(e) => return bridge_error(request, &e, false),
                };
                let Some(rows) = pending["requests"].as_array() else {
                    return fail("invalid_response", "The bridge omitted pending requests.");
                };
                let Some(selected) = rows.iter().find(|v| v["requestId"] == *id) else {
                    return fail("not_found", "No pending request has this exact ID.");
                };
                if selected["code"] != *code {
                    return fail(
                        "conflict",
                        "The comparison code does not match; no decision was sent.",
                    );
                }
                let route = if *approve {
                    "/api/v1/pair/approve"
                } else {
                    "/api/v1/pair/deny"
                };
                match call("POST", route, json!({"requestId":id})) {
                    Ok(v) if v["status"] == if *approve { "approved" } else { "denied" } => {
                        Reply::success(
                            &request.request_id,
                            json!({"pairingRequestId":id,"outcome":if *approve {"approved"} else {"rejected"},"remembered":v["remembered"]!=false}),
                        )
                    }
                    Ok(_) => Reply::unknown(&request.request_id),
                    Err(e) => bridge_error(request, &e, true),
                }
            }
            Command::ConnectionRevoke { id } => {
                if !is_hex(id, 32) {
                    return fail(
                        "invalid_arguments",
                        "Copy an exact device ID from connection list.",
                    );
                }
                let listed = match call("GET", "/api/v1/pair/devices", json!({})) {
                    Ok(v) => v,
                    Err(e) => return bridge_error(request, &e, false),
                };
                let Some(rows) = listed["devices"].as_array() else {
                    return fail(
                        "invalid_response",
                        "The bridge omitted its device inventory.",
                    );
                };
                if !rows.iter().any(|v| v["id"] == *id) {
                    return fail("not_found", "No registered device has this exact ID.");
                }
                match call("POST", "/api/v1/pair/revoke", json!({"deviceId":id})) {
                    Ok(v) if v["status"] == "revoked" => Reply::success(
                        &request.request_id,
                        json!({"deviceId":id,"outcome":"revoked"}),
                    ),
                    Ok(_) => Reply::unknown(&request.request_id),
                    Err(e) => bridge_error(request, &e, true),
                }
            }
            Command::ConnectionRejected {} => {
                match call("GET", "/api/v1/pair/rejected", json!({})) {
                    Ok(v) if v["rejected"].is_array() => Reply::success(
                        &request.request_id,
                        json!({"rejected":v["rejected"],"source":"live-bridge","credentialsIncluded":false}),
                    ),
                    Ok(_) => fail(
                        "invalid_response",
                        "The bridge omitted its rejected-device inventory.",
                    ),
                    Err(e) => bridge_error(request, &e, false),
                }
            }
            Command::ConnectionRejectedRemove { id } => {
                if id.is_empty()
                    || id.len() > 128
                    || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                {
                    return fail(
                        "invalid_arguments",
                        "Copy an exact rejected device ID from connection rejected.",
                    );
                }
                let listed = match call("GET", "/api/v1/pair/rejected", json!({})) {
                    Ok(v) => v,
                    Err(e) => return bridge_error(request, &e, false),
                };
                let Some(rows) = listed["rejected"].as_array() else {
                    return fail(
                        "invalid_response",
                        "The bridge omitted its rejected-device inventory.",
                    );
                };
                if !rows.iter().any(|v| v["id"] == *id) {
                    return fail("not_found", "No rejected device has this exact ID.");
                }
                match call("POST", "/api/v1/pair/rejected/remove", json!({"id":id})) {
                    Ok(v) if v["status"] == "removed" => Reply::success(
                        &request.request_id,
                        json!({"deviceId":id,"outcome":"removed"}),
                    ),
                    Ok(_) => Reply::unknown(&request.request_id),
                    Err(e) => bridge_error(request, &e, true),
                }
            }
            Command::ConnectionTvCode { action, code } => match action.as_str() {
                "open" if code.is_none() => match call("POST", "/api/v1/pair/code/open", json!({})) {
                    Ok(v) if v["expiresIn"].is_number() => Reply::success(
                        &request.request_id,
                        json!({"outcome":"opened","expiresIn":v["expiresIn"]}),
                    ),
                    Ok(_) => Reply::unknown(&request.request_id),
                    Err(e) => bridge_error(request, &e, true),
                },
                "confirm" => {
                    let Some(code) = code.as_deref().filter(|c| {
                        !c.is_empty()
                            && c.len() <= 32
                            && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
                    }) else {
                        return fail(
                            "invalid_arguments",
                            "Provide the 12-character TV pairing code shown on the TV.",
                        );
                    };
                    match call("POST", "/api/v1/pair/code/confirm", json!({"code":code})) {
                        Ok(v) if v["deviceName"].is_string() => Reply::success(
                            &request.request_id,
                            json!({"outcome":"confirmed","deviceName":v["deviceName"]}),
                        ),
                        Ok(_) => Reply::unknown(&request.request_id),
                        Err(e) => bridge_error(request, &e, true),
                    }
                }
                "close" if code.is_none() => match call("POST", "/api/v1/pair/code/close", json!({})) {
                    Ok(_) => Reply::success(&request.request_id, json!({"outcome":"closed"})),
                    Err(e) => bridge_error(request, &e, true),
                },
                _ => fail(
                    "invalid_arguments",
                    "Use tv-code action open, confirm (with --code), or close.",
                ),
            },
            Command::ConnectionBridgeStatus {} => {
                Reply::success(&request.request_id, json!({"running":is_running()}))
            }
            Command::ConnectionBridge { action } => match action.as_str() {
                "start" => match start() {
                    Ok(()) => Reply::success(
                        &request.request_id,
                        json!({"outcome":"started","running":is_running()}),
                    ),
                    Err(message) => fail("operation_failed", &message),
                },
                "stop" => match stop() {
                    Ok(()) => Reply::success(
                        &request.request_id,
                        json!({"outcome":"stopped","running":is_running()}),
                    ),
                    Err(message) => fail("operation_failed", &message),
                },
                _ => fail(
                    "invalid_arguments",
                    "Use bridge action start or stop.",
                ),
            },
            _ => fail("invalid_arguments", "Expected a connection operation."),
        }
    };
    if request.command.is_mutation() {
        crate::control_journal::execute(root, request, |_| run())
    } else {
        run()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    #[test]
    fn connection_invites_refuse_unsafe_files_and_preserve_unknown_outcomes() {
        let root = Path::new("/tmp").join(format!("sd-conn-{}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let root = root.canonicalize().unwrap();
        let public = root.join("public");
        std::fs::create_dir(&public).unwrap();
        std::fs::set_permissions(&public, std::fs::Permissions::from_mode(0o755)).unwrap();
        let existing = root.join("existing");
        std::fs::write(&existing, b"KEEP").unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&existing, &link).unwrap();
        for (n, path) in [
            public.join("invite"),
            existing.clone(),
            link,
            Path::new("relative.json").to_owned(),
        ]
        .into_iter()
        .enumerate()
        {
            let request = Request {
                control_version: 1,
                request_id: format!("unsafe-{n}"),
                command: Command::ConnectionInvite {
                    output: path.to_string_lossy().into(),
                },
            };
            let reply = execute_with(
                &root.join("journal"),
                &request,
                Instant::now() + std::time::Duration::from_secs(2),
                |_, _, _| panic!("invalid output cannot consume invitation"),
            );
            assert_eq!(reply.exit_code(), 2);
        }
        assert_eq!(std::fs::read(&existing).unwrap(), b"KEEP");
        let file = root.join("uncertain");
        let request = Request {
            control_version: 1,
            request_id: "uncertain".into(),
            command: Command::ConnectionInvite {
                output: file.to_string_lossy().into(),
            },
        };
        let reply = execute_with(
            &root.join("journal"),
            &request,
            Instant::now() + std::time::Duration::from_secs(2),
            |method, path, _| {
                assert_eq!((method, path), ("POST", "/api/v1/pair/invitation"));
                Err("bridge_not_responding".into())
            },
        );
        assert_eq!(reply.error.as_ref().unwrap().outcome, "unknown");
        let replay = execute_with(
            &root.join("journal"),
            &request,
            Instant::now() + std::time::Duration::from_secs(2),
            |_, _, _| panic!("unknown invitation must not replay"),
        );
        assert_eq!(replay.error.unwrap().outcome, "unknown");
        assert!(std::fs::read(&file).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejected_tv_code_and_bridge_controls_enforce_validation_and_receipts() {
        let root = Path::new("/tmp").join(format!("sd-conn-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let j = root.join("journal");
        use std::sync::atomic::{AtomicBool, Ordering};
        let run_req = |request: Request,
                       bridge: &mut dyn FnMut(&str, &str, Value) -> Result<Value, String>,
                       running: &AtomicBool| {
            execute_with_lifecycle(
                &j,
                &request,
                Instant::now() + std::time::Duration::from_secs(2),
                bridge,
                || running.load(Ordering::SeqCst),
                || {
                    running.store(true, Ordering::SeqCst);
                    Ok(())
                },
                || {
                    running.store(false, Ordering::SeqCst);
                    Ok(())
                },
            )
        };
        let running = AtomicBool::new(false);
        let mut bridge = |method: &str, path: &str, body: Value| -> Result<Value, String> {
            match (method, path) {
                ("GET", "/api/v1/pair/rejected") => {
                    Ok(json!({"rejected":[{"id":"0123456789abcdef","name":"Old Phone"}]}))
                }
                ("POST", "/api/v1/pair/rejected/remove") => {
                    assert_eq!(body["id"], "0123456789abcdef");
                    Ok(json!({"status":"removed"}))
                }
                ("POST", "/api/v1/pair/code/open") => Ok(json!({"expiresIn":120})),
                ("POST", "/api/v1/pair/code/confirm") => {
                    if body["code"] == "K7QM-4XPA-9C0Z" {
                        Ok(json!({"deviceName":"Living Room TV"}))
                    } else {
                        Err("no_matching_device".into())
                    }
                }
                ("POST", "/api/v1/pair/code/close") => Ok(json!({"status":"closed"})),
                other => panic!("unexpected {other:?}"),
            }
        };

        let listed = run_req(
            Request {
                control_version: 1,
                request_id: "rej-list".into(),
                command: Command::ConnectionRejected {},
            },
            &mut bridge,
            &running,
        );
        assert!(listed.ok);
        assert_eq!(listed.data.unwrap()["rejected"][0]["id"], "0123456789abcdef");

        let removed = run_req(
            Request {
                control_version: 1,
                request_id: "rej-rm".into(),
                command: Command::ConnectionRejectedRemove {
                    id: "0123456789abcdef".into(),
                },
            },
            &mut bridge,
            &running,
        );
        assert!(removed.ok);
        assert_eq!(removed.data.unwrap()["outcome"], "removed");

        let opened = run_req(
            Request {
                control_version: 1,
                request_id: "tv-open".into(),
                command: Command::ConnectionTvCode {
                    action: "open".into(),
                    code: None,
                },
            },
            &mut bridge,
            &running,
        );
        assert_eq!(opened.data.unwrap()["expiresIn"], 120);

        let confirmed = run_req(
            Request {
                control_version: 1,
                request_id: "tv-confirm".into(),
                command: Command::ConnectionTvCode {
                    action: "confirm".into(),
                    code: Some("K7QM-4XPA-9C0Z".into()),
                },
            },
            &mut bridge,
            &running,
        );
        assert_eq!(confirmed.data.unwrap()["deviceName"], "Living Room TV");

        let miss = run_req(
            Request {
                control_version: 1,
                request_id: "tv-miss".into(),
                command: Command::ConnectionTvCode {
                    action: "confirm".into(),
                    code: Some("AAAA-BBBB-CCCC".into()),
                },
            },
            &mut bridge,
            &running,
        );
        assert!(!miss.ok);
        assert_eq!(miss.error.unwrap().code, "not_found");

        let closed = run_req(
            Request {
                control_version: 1,
                request_id: "tv-close".into(),
                command: Command::ConnectionTvCode {
                    action: "close".into(),
                    code: None,
                },
            },
            &mut bridge,
            &running,
        );
        assert_eq!(closed.data.unwrap()["outcome"], "closed");

        let started = run_req(
            Request {
                control_version: 1,
                request_id: "br-start".into(),
                command: Command::ConnectionBridge {
                    action: "start".into(),
                },
            },
            &mut bridge,
            &running,
        );
        assert_eq!(started.data.unwrap()["running"], true);

        let status = run_req(
            Request {
                control_version: 1,
                request_id: "br-status".into(),
                command: Command::ConnectionBridgeStatus {},
            },
            &mut bridge,
            &running,
        );
        assert_eq!(status.data.unwrap()["running"], true);

        let stopped = run_req(
            Request {
                control_version: 1,
                request_id: "br-stop".into(),
                command: Command::ConnectionBridge {
                    action: "stop".into(),
                },
            },
            &mut bridge,
            &running,
        );
        assert_eq!(stopped.data.unwrap()["running"], false);

        let _ = std::fs::remove_dir_all(root);
    }
}
