//! Actual CLI clients against the production local transport in a child process.
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use super_desktop::control;

#[test]
fn control_daemon_fixture() {
    let Some(runtime) = std::env::var_os("SD_CONTROL_TEST_RUNTIME") else {
        return;
    };
    let server = control::Server::bind(Path::new(&runtime)).unwrap();
    server.run(move |request, _| {
        if Path::new(&runtime).join("older-daemon").exists() {
            match &request.command {
                control::Command::Capabilities {} => return control::Reply::success(&request.request_id, serde_json::json!({"methods":["app.status"]})),
                control::Command::Attach {..} | control::Command::Viewport {..} | control::Command::Viewports {..} | control::Command::CardAction {..} | control::Command::Files {..} | control::Command::FilesEdit {..} | control::Command::Preferences { .. } | control::Command::PreferencesEdit { .. } | control::Command::Workspace { .. } | control::Command::WorkspaceEdit { .. } | control::Command::Input { .. } | control::Command::Mode { .. } | control::Command::Close { .. } | control::Command::Geometry { .. } | control::Command::Move { .. } | control::Command::Resize { .. } | control::Command::Launch { .. } | control::Command::InspectRequest { .. } | control::Command::Lifecycle { .. } | control::Command::Runtime { .. } | control::Command::Capture { .. } => panic!("client sent an unsupported operation"),
                _ => {}
            }
        }
        let data = match &request.command {
            control::Command::TelegramRead {..} | control::Command::TelegramEdit {..} | control::Command::PromptHistory {..} | control::Command::SlashCommands {..} => serde_json::to_value(&request.command).unwrap(),
            control::Command::Composer {id}=>serde_json::json!({"id":id,"paneIdentity":"a".repeat(64),"ready":true,"reason":"empty"}),
            control::Command::ConnectionRead {..} | control::Command::ConnectionInvite {..} | control::Command::ConnectionDecide {..} | control::Command::ConnectionRevoke {..} | control::Command::ConnectionRejected {} | control::Command::ConnectionRejectedRemove {..} | control::Command::ConnectionTvCode {..} | control::Command::ConnectionBridgeStatus {} | control::Command::ConnectionBridge {..} | control::Command::PeerAdd {..} | control::Command::PeerPairing {..} | control::Command::PeerRead {..}|control::Command::PeerCommand {..}|control::Command::PeerForget {..}=>serde_json::to_value(&request.command).unwrap(),
            control::Command::UpdatesCheck {}|control::Command::UpdatesInstall {..}|control::Command::UpdatesStatus {..}=>serde_json::to_value(&request.command).unwrap(),
            control::Command::Forget {..}|control::Command::Relaunch {..}=>serde_json::to_value(&request.command).unwrap(),
            control::Command::Shortcut {..}=>serde_json::to_value(&request.command).unwrap(),
            control::Command::Audit {..}=>serde_json::json!({"entries":[{"id":"example","state":"recorded"}],"revision":"a".repeat(64),"nextCursor":null}),
            control::Command::Access {}=>serde_json::json!({"mode":"owner"}),
            control::Command::Attach {interactive,expect_pane_identity,..}=>{
                let nonce=control::new_request(control::Command::Status {}).unwrap().request_id;
                let name=format!("attach-{nonce}.sock");let path=Path::new(&runtime).join("super-desktop").join(&name);
                let listener=std::os::unix::net::UnixListener::bind(&path).unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
                let (token,identity,interactive)=(nonce.clone(),expect_pane_identity.clone(),*interactive);
                std::thread::spawn(move||{
                    use base64::Engine;
                    let (mut stream,_)=listener.accept().unwrap();let deadline=Instant::now()+Duration::from_secs(5);
                    let handshake=control::read_frame(&mut stream,256,deadline).unwrap();let value:serde_json::Value=serde_json::from_slice(&handshake).unwrap();assert_eq!(value["token"],token);
                    for event in [serde_json::json!({"type":"attached","ok":true,"sequence":0,"streamId":token,"paneIdentity":identity,"grid":{"columns":80,"rows":24}}),serde_json::json!({"type":"output","ok":true,"sequence":1,"streamId":token,"bytes":base64::engine::general_purpose::STANDARD.encode(b"fake\x1b[31moutput")})] {
                        control::write_frame(&mut stream,&serde_json::to_vec(&event).unwrap(),65536,deadline).unwrap();
                    }
                    if interactive {let _=control::read_frame(&mut stream,8192,deadline);}
                    let _=control::write_frame(&mut stream,&serde_json::to_vec(&serde_json::json!({"type":"end","ok":true,"sequence":2,"streamId":token,"reason":"detached"})).unwrap(),65536,deadline);
                    drop(stream);drop(listener);let _=std::fs::remove_file(path);
                });
                serde_json::json!({"socket":name,"token":nonce})
            },

            control::Command::Files {id,query:control::FilesQuery::Read {asset,offset}} => {
                use base64::Engine;use sha2::{Digest,Sha256};
                let bytes=vec![b'x';70000];let offset=*offset as usize;let end=(offset+65536).min(bytes.len());
                serde_json::json!({"id":id,"asset":{"id":asset},"offset":offset,"nextOffset":end,"eof":end==bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes)),"bytes":base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end])})
            },

            control::Command::Geometry {id} if id=="mcp-launched" => serde_json::json!({"epoch":"epoch-1","revision":"a".repeat(64)}),
            control::Command::Viewport {..} | control::Command::Viewports {..} | control::Command::CardAction {..} | control::Command::Files {..} | control::Command::FilesEdit {..} | control::Command::Preferences { .. } | control::Command::PreferencesEdit { .. } | control::Command::Workspace { .. } | control::Command::WorkspaceEdit { .. } | control::Command::Input { .. } | control::Command::Mode { .. } | control::Command::Close { .. } | control::Command::Geometry { .. } | control::Command::Move { .. } | control::Command::Resize { .. } => serde_json::to_value(&request.command).unwrap(),
            control::Command::Lifecycle { id } => serde_json::json!({"id":id,"paneIdentity":"a".repeat(64),"nativeMetadataObserved":id=="completed-card","lifecycle":if id=="completed-card" {"completed"} else {"unknown"},"completion":{"supported":id=="completed-card","state":if id=="completed-card" {"completed"} else {"unknown"},"completionId":if id=="completed-card" {Some("b".repeat(64))} else {None}}}),
            control::Command::Runtime { id } => serde_json::json!({"id":id,"columns":120,"rows":35}),
            control::Command::Capture { id,history,lines } => serde_json::json!({"id":id,"history":history,"lines":lines,"text":"private\u{001b}text\u{009b}","runtime":{"paneIdentity":"a".repeat(64),"columns":120,"rows":35},"truncated":false}),
            control::Command::Launch { harness,cwd,allow_unsafe_harness,allow_download,arguments } => serde_json::json!({"id":"mcp-launched","arguments":arguments,"harness":harness,"cwd":cwd,"allowUnsafeHarness":allow_unsafe_harness,"allowDownload":allow_download}),
            control::Command::InspectRequest { id } => serde_json::json!({"id":id}),
            control::Command::Capabilities {} => control::capabilities(),
            control::Command::Status {} => serde_json::json!({"visible":false,"ready":true}),
            control::Command::Terminals {} => serde_json::json!({"terminals":[]}),
            control::Command::Terminal { .. } => {
                return control::Reply::failure(&request.request_id, "not_found", "No terminal.")
            }
            control::Command::Harnesses { all } => serde_json::json!({"harnesses":[],"all":all}),
            control::Command::Harness { id } => {
                serde_json::json!({"id":id,"name":"untrusted\u{009b}31m\u{001b}]52;value"})
            }
        };
        control::Reply::success(&request.request_id, data)
    });
}

struct Fixture {
    child: Child,
    root: std::path::PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn cli_local_commands_use_framed_owner_socket_and_report_errors() {
    let root = Path::new("/tmp").join(format!("sd-cli-wire-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let root = root.canonicalize().unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "control_daemon_fixture", "--nocapture"])
        .env("SD_CONTROL_TEST_RUNTIME", &root)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let fixture = Fixture { child, root };
    let path = fixture.root.join("super-desktop/control-v1.sock");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "test control daemon did not bind"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    for executable in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        let revision = "a".repeat(64);
        let note_file=fixture.root.join("note-input.txt");
        std::fs::write(&note_file,"line one\nПривіт\t$(literal)").unwrap();
        let layout_file=fixture.root.join("layout.json");
        std::fs::write(&layout_file,r#"{"version":1,"items":[]}"#).unwrap();
        for args in [
            vec!["workspace","layout","export"],
            vec!["workspace","layout","validate","--file",layout_file.to_str().unwrap()],
            vec!["workspace","layout","apply","--file",layout_file.to_str().unwrap(),"--request-id","layout","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["workspace","arrange","--request-id","arrange","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["workspace","inspect"],vec!["workspace","folders"],vec!["note","list"],vec!["note","inspect","note-1"],
            vec!["note","create","--file",note_file.to_str().unwrap(),"--request-id","note-create","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["note","update","note-1","--file",note_file.to_str().unwrap(),"--request-id","note-update","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["note","move","note-1","--x","80","--y","140","--request-id","note-move","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["note","resize","note-1","--width","260","--height","200","--request-id","note-resize","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["note","tag","set","note-1","3","--request-id","note-tag","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["note","delete","note-1","--request-id","note-delete","--expect-epoch","epoch","--expect-revision",&revision],
            vec!["workspace","set","/tmp","--request-id","workspace-set","--expect-epoch","epoch","--expect-revision",&revision],
        ] {
            let output=Command::new(executable).args(&args).arg("--format=json").env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();
            assert!(output.status.success(),"{args:?}: {:?}",output);
            let value:serde_json::Value=serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(value["ok"],true);
            if args[1]=="create" || args[1]=="update" { assert_eq!(value["data"]["edit"]["text"],"line one\nПривіт\t$(literal)"); }
        }
        let args_file=fixture.root.join("args.json");std::fs::write(&args_file,r#"["--flag","literal value"]"#).unwrap();
        let custom_file=fixture.root.join("custom.json");std::fs::write(&custom_file,r#"{"id":"custom-cli","name":"test","icon":"🤖","executable":"/bin/true","arguments":[]}"#).unwrap();
        for (args,edit) in [
            (vec!["settings","list"],false),(vec!["settings","get","toolbarSize"],false),
            (vec!["settings","set","toolbarSize","--value",r#""small""#],true),(vec!["settings","reset","toolbarSize"],true),
            (vec!["harness","args","get","claude"],false),(vec!["harness","args","set","claude","--file",args_file.to_str().unwrap()],true),
            (vec!["harness","args","reset","claude"],true),(vec!["harness","custom","get","custom-cli"],false),
            (vec!["harness","custom","add","--file",custom_file.to_str().unwrap()],true),(vec!["harness","custom","update","--file",custom_file.to_str().unwrap()],true),
            (vec!["harness","custom","remove","custom-cli"],true),(vec!["harness","visibility","set","--file",args_file.to_str().unwrap()],true),
            (vec!["harness","visibility","reset"],true),(vec!["harness","rescan"],true),
            (vec!["theme","inspect"],false),(vec!["theme","reload"],true),(vec!["usage","inspect"],false),
        ] {
            let mut command=Command::new(executable);command.args(&args).arg("--format=json").env("XDG_RUNTIME_DIR",&fixture.root);
            if edit{command.args(["--expect-epoch","epoch","--expect-revision",&revision,"--request-id","settings-test"]);}
            let output=command.output().unwrap();assert!(output.status.success(),"{args:?}: {output:?}");
        }
        for (args,edit) in [
            (vec!["terminal","files","list","card-1"],false),
            (vec!["terminal","files","add","card-1","note.md"],true),
            (vec!["terminal","files","save","card-1",&revision,"--file",note_file.to_str().unwrap()],true),
            (vec!["terminal","files","remove","card-1",&revision],true),
            (vec!["terminal","files","read","card-1",&revision],false),
        ] {
            let mut command=Command::new(executable);command.args(&args).arg("--format=json").env("XDG_RUNTIME_DIR",&fixture.root);
            if edit{command.args(["--expect-epoch","epoch","--expect-revision",&revision,"--request-id","files-test"]);}
            let output=command.output().unwrap();assert!(output.status.success(),"{args:?}: {output:?}");
        }
        let export=fixture.root.join(format!("export-{}",Path::new(executable).file_name().unwrap().to_string_lossy()));
        let exported=Command::new(executable).args(["terminal","files","read","card-1",&revision,"--output",export.to_str().unwrap(),"--format=json"]).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();
        assert!(exported.status.success(),"{exported:?}");assert_eq!(std::fs::read(&export).unwrap(),vec![b'x';70000]);
        let duplicate=Command::new(executable).args(["terminal","files","read","card-1",&revision,"--output",export.to_str().unwrap(),"--format=json"]).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();
        assert_eq!(duplicate.status.code(),Some(8));assert_eq!(std::fs::read(&export).unwrap().len(),70000);
        for args in [vec!["terminal","focus","card-1"],vec!["terminal","raise","card-1"],vec!["terminal","tag","set","card-1","3"]] {
            let output=Command::new(executable).args(&args).args(["--expect-epoch","epoch","--expect-revision",&revision,"--request-id","card-action","--format=json"]).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(output.status.success(),"{args:?}: {output:?}");
        }
        for (args,sizing,edit) in [
            (vec!["terminal","viewport","list","card-1"],false,false),
            (vec!["terminal","viewport","acquire","card-1","--columns","120","--rows","35","--ttl","2m"],true,true),
            (vec!["terminal","viewport","set","card-1","viewport-test","--columns","140","--rows","40"],true,true),
            (vec!["terminal","viewport","release","card-1","viewport-test"],false,true),
        ] {
            let mut command = Command::new(executable);
            command
                .args(&args)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root);
            if sizing {
                command.args([
                    "--expect-epoch",
                    "epoch",
                    "--expect-revision",
                    &revision,
                    "--expect-pane-identity",
                    &revision,
                ]);
            }
            if edit {
                command.args(["--request-id", "viewport-test"]);
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
        }
        let attach_args = [
            "terminal",
            "attach",
            "card-1",
            "--expect-epoch",
            "epoch",
            "--expect-revision",
            &revision,
            "--expect-pane-identity",
            &revision,
            "--request-id",
            "attach-test",
            "--seconds",
            "1",
        ];
        let attached = Command::new(executable)
            .args(attach_args)
            .arg("--format=jsonl")
            .env("XDG_RUNTIME_DIR", &fixture.root)
            .output()
            .unwrap();
        assert!(attached.status.success(), "{attached:?}");
        assert!(!attached.stdout.contains(&0x1b));
        let records = String::from_utf8(attached.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["type"], "attached");
        assert_eq!(records[2]["type"], "end");
        let refused = Command::new(executable)
            .args(attach_args)
            .args(["--interactive", "--raw"])
            .env("XDG_RUNTIME_DIR", &fixture.root)
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(2));
        // A private PTY, never the desktop/session terminal, verifies raw mode
        // is restored after the detach key and after a handled termination signal.
        for signal in [false, true] {
            use std::io::Write;
            use std::os::fd::AsRawFd;
            let (mut master, slave) = super_desktop::platform::pty::open(80, 24).unwrap();
            let mut before: libc::termios = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe { libc::tcgetattr(master.as_raw_fd(), &mut before) },
                0
            );
            let mut command = Command::new(executable);
            command
                .args(attach_args)
                .args(["--interactive", "--raw"])
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .stdin(std::process::Stdio::from(slave.try_clone().unwrap()))
                .stdout(std::process::Stdio::from(slave))
                .stderr(std::process::Stdio::null());
            super_desktop::platform::pty::configure_child_session(&mut command);
            let mut child = command.spawn().unwrap();
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                let mut current = unsafe { std::mem::zeroed() };
                assert_eq!(
                    unsafe { libc::tcgetattr(master.as_raw_fd(), &mut current) },
                    0
                );
                if current.c_lflag & libc::ICANON == 0 {
                    break;
                }
                assert!(Instant::now() < until, "client did not enter raw mode");
                std::thread::sleep(Duration::from_millis(10));
            }
            if signal {
                assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
            } else {
                master.write_all(&[0x1d]).unwrap();
            }
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                assert!(Instant::now() < until, "client did not detach");
                std::thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(status.code(), Some(if signal { 143 } else { 0 }));
            let mut after = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe { libc::tcgetattr(master.as_raw_fd(), &mut after) },
                0
            );
            assert_eq!(after.c_lflag, before.c_lflag);
            assert_eq!(after.c_iflag, before.c_iflag);
            assert_eq!(after.c_oflag, before.c_oflag);
        }
        for action in ["minimize", "restore", "expand", "collapse"] {
            let args = [
                "terminal",
                action,
                "card-1",
                "--expect-epoch=epoch-1",
                "--expect-revision",
                &revision,
                "--request-id=mode-001",
            ];
            let output = Command::new(executable)
                .args(args)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(0),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(reply["data"]["method"], "terminal.mode");
            assert_eq!(reply["data"]["action"], action);
            assert_eq!(reply["data"]["id"], "card-1");
            assert_eq!(reply["data"]["expectRevision"], revision);
            assert_eq!(reply["requestId"], "mode-001");
            for extra in [
                "--clamp",
                "--width=640",
                "--expect-pane-identity=bad",
                "--all",
                "--allow-download",
                "--screen",
            ] {
                let output = Command::new(executable)
                    .args(args)
                    .arg(extra)
                    .arg("--format=json")
                    .env("XDG_RUNTIME_DIR", &fixture.root)
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(2), "{action} {extra}");
            }
            for missing in [
                vec!["terminal", action, "card-1"],
                args[..4].to_vec(),
                args[..6].to_vec(),
            ] {
                let output = Command::new(executable)
                    .args(missing)
                    .arg("--format=json")
                    .env("XDG_RUNTIME_DIR", &fixture.root)
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(2));
            }
        }
        for arguments in [vec!["audit","list"],vec!["access","list"],vec!["doctor"]] {
            let out=Command::new(executable).args(arguments).arg("--format=json").env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stdout));
        }
        let doctor=Command::new(executable).arg("doctor").env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();
        assert!(doctor.status.success());
        assert!(String::from_utf8(doctor.stdout).unwrap().contains("clientVersion"),"Bare doctor must execute, not print help");
        let export=fixture.root.join(format!("audit-{}.jsonl",Path::new(executable).file_name().unwrap().to_string_lossy()));
        let export_args=["audit","export","--output",export.to_str().unwrap(),"--format=json"];
        assert!(Command::new(executable).args(export_args).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap().status.success());
        assert!(std::fs::read_to_string(&export).unwrap().contains("example"));
        assert!(!Command::new(executable).args(export_args).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap().status.success());
        let events=Command::new(executable).args(["events","--resource","terminals","--seconds","1","--after",&revision,"--format=jsonl"]).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(events.status.success(),"{}",String::from_utf8_lossy(&events.stdout));
        let frames:Vec<serde_json::Value>=String::from_utf8(events.stdout).unwrap().lines().map(|s|serde_json::from_str(s).unwrap()).collect();assert_eq!(frames.len(),2);assert_eq!(frames[0]["type"],"snapshot");assert_eq!(frames[0]["resyncRequired"],true);assert_eq!(frames[0]["sequence"],0);assert_eq!(frames[1]["type"],"end");assert_eq!(frames[1]["sequence"],1);
        for extra in [vec!["preview","--combo","SUPER + F8"],vec!["apply","--combo","SUPER + F8","--preview",&revision,"--expect-epoch","epoch","--expect-revision",&revision,"--request-id","shortcut"]] {
            let out=Command::new(executable).args(["settings","shortcut"]).args(extra).arg("--format=json").env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stdout));
        }
        for action in ["forget","restart","resume"] {
            let mut args=vec!["terminal",action,"card-1","--expect-epoch","epoch","--expect-revision",&revision,"--request-id","lifecycle","--format=json"];
            if action=="forget"{args.push("--preserve-session");}else{args.extend(["--expect-pane-identity",&revision,"--allow-unsafe-harness"]);}
            if action=="resume"{args.extend(["--native-session","12345678-1234-1234-1234-123456789abc"]);}
            let out=Command::new(executable).args(args).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stdout));
        }
        let commit="a".repeat(40);
        for args in [vec!["updates","check","--request-id","check"],vec!["updates","status","check"],vec!["updates","install","--check","check","--expect-version","1.2.0","--expect-commit",&commit,"--allow-install","--request-id","install"]] {
            let out=Command::new(executable).args(args).arg("--format=json").env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stdout));
        }
        let peer_id="a".repeat(32);let peer_file=fixture.root.join("peer-command.json");std::fs::write(&peer_file,r#"{"requestId":"remote","machineId":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","expectedEpoch":"epoch","command":{"type":"closeTerminal","cardId":"card","expectedRevision":1}}"#).unwrap();
        for args in [vec!["peer","list"],vec!["peer","inspect",&peer_id],vec!["peer","workspace",&peer_id],vec!["peer","forget",&peer_id,"--request-id","peer-forget"],vec!["peer","command",&peer_id,"--file",peer_file.to_str().unwrap(),"--allow-peer-mutation","--request-id","remote"]] {
            let out=Command::new(executable).args(args).arg("--format=json").env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stdout));
        }
        let one_shot=fixture.root.join("one-shot.json");std::fs::write(&one_shot,r#"["literal ; $(touch NEVER)",""]"#).unwrap();
        let launch_args=["harness","launch","claude","--cwd","/tmp","--request-id","one-shot","--args-file",one_shot.to_str().unwrap(),"--format=json"];
        assert!(!Command::new(executable).args(launch_args).env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap().status.success());
        let launched=Command::new(executable).args(launch_args).arg("--allow-unsafe-harness").env("XDG_RUNTIME_DIR",&fixture.root).output().unwrap();assert!(launched.status.success());let launched:serde_json::Value=serde_json::from_slice(&launched.stdout).unwrap();assert_eq!(launched["data"]["arguments"],serde_json::json!(["literal ; $(touch NEVER)",""]));
        let input_file = fixture.root.join("input.txt");
        std::fs::write(&input_file, "literal ✓\nsecond line").unwrap();
        for action in ["send", "prompt", "keys", "interrupt"] {
            let mut args = vec![
                "terminal",
                action,
                "card-1",
                "--expect-epoch=epoch-1",
                "--expect-revision",
                &revision,
                "--expect-pane-identity",
                &revision,
                "--request-id=input-001",
            ];
            if matches!(action, "send" | "prompt") {
                args.extend(["--file", input_file.to_str().unwrap()]);
            }
            if action == "prompt" { args.extend(["--attachment", &revision]); }
            if action == "keys" {
                args.extend(["Enter", "Ctrl-C"]);
            }
            let output = Command::new(executable)
                .args(&args)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(0),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(reply["data"]["method"], "terminal.input");
            assert_eq!(reply["requestId"], "input-001");
            if matches!(action, "send" | "prompt") {
                assert_eq!(reply["data"]["input"]["text"], "literal ✓\nsecond line");
            }
            if action == "prompt" { assert_eq!(reply["data"]["input"]["attachments"], serde_json::json!([revision])); }
            for extra in ["--clamp", "--all", "--width=500", "--raw"] {
                let output = Command::new(executable)
                    .args(&args)
                    .arg(extra)
                    .arg("--format=json")
                    .env("XDG_RUNTIME_DIR", &fixture.root)
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(2), "{action} {extra}");
            }
        }
        let output = Command::new(executable)
            .args(["terminal", "status", "card-1", "--format=json"])
            .env("XDG_RUNTIME_DIR", &fixture.root)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        for (id, baseline, identity, expected) in [
            ("completed-card", "none", revision.as_str(), 0),
            ("card-1", "none", revision.as_str(), 6),
            (
                "completed-card",
                "none",
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                5,
            ),
            (
                "completed-card",
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                revision.as_str(),
                7,
            ),
        ] {
            let output = Command::new(executable)
                .args([
                    "terminal",
                    "wait",
                    id,
                    "--until=completed",
                    "--after",
                    baseline,
                    "--expect-pane-identity",
                    identity,
                    "--timeout=1s",
                    "--format=json",
                ])
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(expected),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
        let output = Command::new(executable)
            .args([
                "terminal",
                "follow",
                "card-1",
                "--seconds=1",
                "--format=jsonl",
            ])
            .env("XDG_RUNTIME_DIR", &fixture.root)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let events: Vec<serde_json::Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            events.len(),
            2,
            "unchanged screen must not duplicate snapshots"
        );
        assert_eq!(events[0]["type"], "snapshot");
        assert_eq!(events[0]["mayHaveGaps"], true);
        assert_eq!(events[1]["type"], "end");
        assert_eq!(events[1]["sequence"], 2);
        let geometry = [
            "terminal",
            "move",
            "card-1",
            "--x",
            "-20",
            "--y=100",
            "--clamp",
            "--expect-epoch",
            "epoch-1",
            "--expect-revision",
            &revision,
            "--request-id",
            "move-001",
        ];
        let output = Command::new(executable)
            .args(geometry)
            .arg("--format=json")
            .env("XDG_RUNTIME_DIR", &fixture.root)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["data"]["x"], -20);
        assert_eq!(reply["data"]["clamp"], true);
        assert_eq!(reply["data"]["expectRevision"], revision);
        assert_eq!(reply["requestId"], "move-001");
        for bad in [
            vec!["--x=80"],
            vec!["--width=640"],
            vec!["--all"],
            vec!["--screen"],
            vec!["--clamp"],
            vec!["--cwd=/tmp"],
        ] {
            let output = Command::new(executable)
                .args(geometry)
                .args(bad)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2));
        }
        for (index, value) in [
            (4, "-32769"),
            (4, "1.5"),
            (4, "+1"),
            (10, "bad-revision"),
            (8, "bad epoch"),
            (12, "bad id"),
        ] {
            let mut bad = geometry.to_vec();
            bad[index] = value;
            let output = Command::new(executable)
                .args(bad)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2));
        }
        let output = Command::new(executable)
            .args([
                "terminal",
                "resize",
                "card-1",
                "--width",
                "640",
                "--height",
                "480",
                "--expect-epoch",
                "epoch-1",
                "--expect-revision",
                &revision,
                "--request-id",
                "resize-001",
                "--format=json",
            ])
            .env("XDG_RUNTIME_DIR", &fixture.root)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["data"]["width"], 640);
        assert_eq!(reply["data"]["height"], 480);
        assert_eq!(reply["data"]["clamp"], false);
        let close = [
            "terminal",
            "close",
            "card-1",
            "--expect-epoch",
            "epoch-1",
            "--expect-revision",
            &revision,
            "--expect-pane-identity",
            &revision,
            "--request-id",
            "close-001",
        ];
        let output = Command::new(executable)
            .args(close)
            .arg("--format=json")
            .env("XDG_RUNTIME_DIR", &fixture.root)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["data"]["method"], "terminal.close");
        assert_eq!(reply["data"]["expectPaneIdentity"], revision);
        assert_eq!(reply["requestId"], "close-001");
        for extra in [
            vec!["--clamp"],
            vec!["--x=80"],
            vec!["--all"],
            vec!["--screen"],
            vec!["--allow-download"],
            vec!["--expect-pane-identity=bad"],
        ] {
            let output = Command::new(executable)
                .args(close)
                .args(extra)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2));
        }
        for (index, value) in [(4, "bad epoch"), (6, "short"), (8, "g123"), (10, "bad/id")] {
            let mut bad = close.to_vec();
            bad[index] = value;
            let output = Command::new(executable)
                .args(bad)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2));
        }
        for (args, expected) in [
            (vec!["terminal", "close", "card-1"], 2),
            (
                vec![
                    "terminal",
                    "runtime",
                    "card-1",
                    "--expect-pane-identity=bad",
                ],
                2,
            ),
            (vec!["terminal", "geometry", "card-1"], 0),
            (vec!["terminal", "geometry", "card-1", "--clamp"], 2),
            (vec!["terminal", "move", "card-1", "--x=80", "--y=100"], 2),
            (
                vec![
                    "terminal",
                    "resize",
                    "card-1",
                    "--width=640",
                    "--height=480",
                ],
                2,
            ),
            (vec!["terminal", "runtime", "card-1"], 0),
            (vec!["terminal", "capture", "card-1"], 0),
            (
                vec!["terminal", "capture", "card-1", "--history", "--lines=37"],
                0,
            ),
            (vec!["terminal", "capture", "card-1", "--screen"], 0),
            (
                vec!["terminal", "capture", "card-1", "--screen", "--history"],
                2,
            ),
            (vec!["terminal", "capture", "card-1", "--lines", "37"], 2),
            (
                vec!["terminal", "capture", "card-1", "--history", "--lines=0"],
                2,
            ),
            (
                vec!["terminal", "capture", "card-1", "--history", "--lines=2001"],
                2,
            ),
            (vec!["terminal", "capture", "card-1", "--raw"], 2),
            (vec!["terminal", "capture", "card-1", "--request-id=x"], 2),
            (vec!["terminal", "runtime", "card-1", "--history"], 2),
            (vec!["terminal", "list", "--screen"], 2),
            (
                vec![
                    "harness",
                    "launch",
                    "shell",
                    "--cwd",
                    "/tmp/project with spaces",
                    "--request-id",
                    "launch-001",
                    "--allow-unsafe-harness",
                    "--allow-download",
                ],
                0,
            ),
            (
                vec![
                    "terminal",
                    "create",
                    "--cwd=/tmp/project with spaces",
                    "--request-id=shell-001",
                ],
                0,
            ),
            (vec!["request", "inspect", "launch-001"], 0),
            (vec!["terminal", "create", "--cwd", "/tmp"], 2),
            (
                vec![
                    "terminal",
                    "create",
                    "--cwd",
                    "relative",
                    "--request-id",
                    "bad-cwd",
                ],
                2,
            ),
            (vec!["terminal", "list", "--allow-unsafe-harness"], 2),
            (
                vec![
                    "terminal",
                    "create",
                    "--cwd",
                    "/tmp",
                    "--request-id",
                    "same",
                    "--request-id",
                    "same",
                ],
                2,
            ),
            (vec!["capabilities"], 0),
            (vec!["app", "status"], 0),
            (vec!["terminal", "list"], 0),
            (vec!["terminal", "inspect", "sd_term_missing"], 3),
            (vec!["harness", "list", "--all"], 0),
            (vec!["harness", "inspect", "shell"], 0),
            (vec!["terminal", "list", "--target", "peer:abc"], 6),
            (vec!["harness", "list", "--all", "--all"], 2),
            (vec!["terminal", "inspect"], 2),
            (vec!["app", "status", "--all"], 2),
            // Options between command words keep their original handling.
            (vec!["harness", "--all", "list"], 0),
            (vec!["terminal", "--target", "local", "capture", "card-1", "--history", "--lines=37"], 0),
            (vec!["harness", "--target=local", "launch", "shell", "--cwd", "/tmp", "--request-id", "interleaved-001"], 0),
            (vec!["terminal", "--target=local", "create", "--cwd", "/tmp", "--request-id", "interleaved-002"], 0),
            (vec!["harness", "--target=local", "launch", "shell", "--cwd", "/tmp", "--request-id", "interleaved-003", "--show"], 2),
        ] {
            let output = Command::new(executable)
                .args(&args)
                .args(["--format", "json"])
                .env("HOME", &fixture.root)
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("LD_PRELOAD")
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(expected),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                output.stderr.is_empty(),
                "machine diagnostics must be structured"
            );
            let text = std::str::from_utf8(&output.stdout).unwrap();
            assert!(!text.contains('\u{009b}') && !text.contains('\u{001b}'));
            let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(data["ok"], expected == 0, "{data}");
            assert_eq!(data["target"], "local");
            if args == ["terminal", "capture", "card-1", "--history", "--lines=37"] {
                assert_eq!(data["data"]["history"], true);
                assert_eq!(data["data"]["lines"], 37);
            }
            if args.starts_with(&["harness", "launch"]) && expected == 0 {
                assert_eq!(data["requestId"], "launch-001");
                assert_eq!(data["data"]["cwd"], "/tmp/project with spaces");
                assert_eq!(data["data"]["allowUnsafeHarness"], true);
                assert_eq!(data["data"]["allowDownload"], true);
            }
            if args.starts_with(&["terminal", "create"]) && expected == 0 {
                assert_eq!(data["requestId"], "shell-001");
                assert_eq!(data["data"]["harness"], "shell");
            }
            if args == ["harness", "list", "--all"] || args == ["harness", "--all", "list"] {
                assert_eq!(data["data"]["all"], true);
            }
            if args.get(2) == Some(&"launch") && expected == 0 {
                assert_eq!(data["requestId"], "interleaved-001");
                assert_eq!(data["data"]["harness"], "shell");
                assert_eq!(data["data"]["arguments"], serde_json::Value::Null);
                assert_eq!(data["data"]["allowUnsafeHarness"], false);
            }
            if args.get(2) == Some(&"create") {
                assert_eq!(data["requestId"], "interleaved-002");
                assert_eq!(data["data"]["harness"], "shell");
            }
        }
    }
    std::fs::write(fixture.root.join("older-daemon"), "").unwrap();
    for executable in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        for args in [
            vec![
                "terminal",
                "create",
                "--cwd",
                "/tmp",
                "--request-id",
                "older-001",
            ],
            vec!["request", "inspect", "older-001"],
            vec!["terminal", "status", "card-1"],
            vec!["terminal", "interrupt", "card-1", "--expect-epoch=epoch-1", "--expect-revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--expect-pane-identity=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "--request-id=older-input"],
            vec!["terminal", "minimize", "card-1", "--expect-epoch=epoch-1", "--expect-revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--request-id=older-mode"],
            vec!["terminal", "restore", "card-1", "--expect-epoch=epoch-1", "--expect-revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--request-id=older-mode"],
            vec!["terminal", "expand", "card-1", "--expect-epoch=epoch-1", "--expect-revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--request-id=older-mode"],
            vec!["terminal", "collapse", "card-1", "--expect-epoch=epoch-1", "--expect-revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--request-id=older-mode"],

            vec!["terminal", "close", "card-1", "--expect-epoch=epoch-1", "--expect-revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--expect-pane-identity=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "--request-id=older-close"],
            vec!["terminal", "geometry", "card-1"],
            vec!["terminal", "move", "card-1", "--x=80", "--y=100", "--expect-epoch=epoch-1", "--expect-revision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "--request-id=older-move"],
            vec!["terminal", "runtime", "card-1"],
            vec!["terminal", "capture", "card-1"],
            vec!["harness", "--target", "local", "launch", "claude", "--cwd", "/tmp", "--request-id", "older-interleaved"],
        ] {
            let output = Command::new(executable)
                .args(args)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(6));
            let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(reply["error"]["code"], "unsupported_command");
        }
        // The first daemons' read methods are sent without a capability probe.
        for args in [
            vec!["capabilities"],
            vec!["app", "status"],
            vec!["terminal", "list"],
            vec!["harness", "list", "--all"],
            vec!["harness", "inspect", "shell"],
        ] {
            let output = Command::new(executable)
                .args(&args)
                .arg("--format=json")
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(0), "{args:?}");
        }
    }
    // Idle clients occupy only the bounded worker pool; excess connections are
    // closed immediately rather than spawning unbounded threads or blocking accept.
    let stalled: Vec<_> = (0..control::MAX_CONNECTIONS)
        .map(|_| std::os::unix::net::UnixStream::connect(&path).unwrap())
        .collect();
    let mut excess = std::os::unix::net::UnixStream::connect(&path).unwrap();
    excess
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut byte = [0];
    use std::io::Read;
    assert_eq!(excess.read(&mut byte).unwrap(), 0);
    drop(stalled);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_super-desktop-client"))
        .args(["app", "status", "--format=json"])
        .env("XDG_RUNTIME_DIR", &fixture.root)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert!(
        path.exists(),
        "client must not unlink an unsafe server socket"
    );
}

#[test]
fn mcp_stdio_uses_owner_socket_in_both_entry_points() {
    use std::io::Write;
    use std::process::Stdio;
    let root = std::env::temp_dir().join(format!("sd-mcp-wire-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "control_daemon_fixture", "--nocapture"])
        .env("SD_CONTROL_TEST_RUNTIME", &root)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let fixture = Fixture { child, root };
    super_desktop::mcp_settings::save_at(&fixture.root.join("config/super-desktop/mcp.json"), super_desktop::mcp_settings::Config {enabled:true,read_output:true,launch:true,prompts:true,controls:true,close:true,read_notes:true,edit_notes:true,..Default::default()}).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fixture.root.join("super-desktop/control-v1.sock").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    for executable in [env!("CARGO_BIN_EXE_super-desktop-client"), env!("CARGO_BIN_EXE_super-desktop")] {
        let exchange = |calls: Vec<serde_json::Value>| {
            let mut child = Command::new(executable).args(["mcp", "serve"])
                .env("XDG_RUNTIME_DIR", &fixture.root)
                .env("XDG_CONFIG_HOME", fixture.root.join("config"))
                .env("XDG_STATE_HOME", fixture.root.join("state"))
                .env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY")
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().unwrap();
            let mut input = child.stdin.take().unwrap();
            for msg in [
                serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}),
                serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            ].into_iter().chain(calls) { writeln!(input, "{msg}").unwrap(); }
            drop(input);
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{:?}", output);
            assert!(output.stderr.is_empty());
            std::str::from_utf8(&output.stdout).unwrap().lines()
                .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).collect::<Vec<_>>()
        };
        let call = |id, name, args| serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
        let launch = serde_json::json!({"harness":"shell","cwd":"/tmp","requestId":"mcp-launch","allowUnsafeHarness":true,"allowDownload":true});
        let prompt = serde_json::json!({"id":"card-1","text":"Investigate tests\nReport findings","requestId":"mcp-prompt","expectEpoch":"epoch-1","expectRevision":"a".repeat(64),"expectPaneIdentity":"b".repeat(64)});
        let guards = serde_json::json!({"id":"card-1","requestId":"control-1","expectEpoch":"epoch-1","expectRevision":"a".repeat(64),"expectPaneIdentity":"a".repeat(64)});
        for (name, extra) in [("send_terminal_text",serde_json::json!({"text":"hello","enter":false})),("send_terminal_keys",serde_json::json!({"keys":["Escape","Ctrl-U"]})),("interrupt_terminal",serde_json::json!({})),("close_terminal",serde_json::json!({"confirm":true}))] {
            let mut args=guards.clone(); args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let results=exchange(vec![call(2,name,args)]);
            assert_eq!(results[1]["result"]["isError"],false,"{results:?}");
        }
        let workflow=serde_json::json!({"harness":"claude","cwd":"/tmp","text":"hello","requestId":"mcp-workflow"});
        let results=exchange(vec![call(2,"launch_with_prompt",workflow.clone()),call(3,"launch_with_prompt",workflow)]);
        assert_eq!(results[1]["result"]["isError"],false,"{results:?}");
        assert_eq!(results[1]["result"]["structuredContent"],results[2]["result"]["structuredContent"]);
        assert_eq!(results[1]["result"]["structuredContent"]["data"]["completionBaseline"]["observed"],true);
        let wait=serde_json::json!({"id":"completed-card","expectPaneIdentity":"a".repeat(64),"after":"none","timeoutSeconds":1});
        let results=exchange(vec![call(2,"wait_for_completion",wait.clone())]);
        assert_eq!(results[1]["result"]["isError"],false,"{results:?}");
        for (key,value) in [("after",serde_json::json!("b".repeat(64))),("expectPaneIdentity",serde_json::json!("c".repeat(64))),("id",serde_json::json!("unknown-card"))] {
            let mut args=wait.clone();args[key]=value;
            let results=exchange(vec![call(2,"wait_for_completion",args)]);
            assert_eq!(results[1]["result"]["isError"],true,"{results:?}");
        }
        let note_guards=serde_json::json!({"expectEpoch":"epoch-1","expectRevision":"a".repeat(64)});
        let mut create_note=note_guards.as_object().unwrap().clone();create_note.extend(serde_json::json!({"requestId":"note-create","text":"hello"}).as_object().unwrap().clone());
        let mut update_note=note_guards.as_object().unwrap().clone();update_note.extend(serde_json::json!({"requestId":"note-update","id":"note-1","text":"updated"}).as_object().unwrap().clone());
        let mut delete_note=note_guards.as_object().unwrap().clone();delete_note.extend(serde_json::json!({"requestId":"note-delete","id":"note-1","confirm":true}).as_object().unwrap().clone());
        let replies = exchange(vec![
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            call(3,"app_status",serde_json::json!({})),
            call(4,"inspect_terminal",serde_json::json!({"id":"missing"})),
            call(5,"capture_terminal",serde_json::json!({"id":"card-1","history":true,"lines":37})),
            call(6,"terminal_runtime",serde_json::json!({"id":"card-1"})),
            call(7,"launch_harness",launch.clone()),
            call(8,"submit_prompt",prompt),
            call(9,"inspect_request",serde_json::json!({"id":"mcp-prompt"})),
            call(10,"list_notes",serde_json::json!({})),
            call(11,"inspect_note",serde_json::json!({"id":"note-1"})),
            call(12,"create_note",serde_json::Value::Object(create_note)),
            call(13,"update_note",serde_json::Value::Object(update_note)),
            call(14,"delete_note",serde_json::Value::Object(delete_note)),
        ]);
        assert_eq!(replies.len(), 14);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 33);
        assert_eq!(replies[2]["result"]["structuredContent"]["data"]["ready"], true);
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(replies[3]["result"]["structuredContent"]["error"]["code"], "not_found");
        assert_eq!(replies[4]["result"]["structuredContent"]["data"]["lines"], 37);
        assert!(replies[4]["result"]["structuredContent"]["data"]["text"].as_str().unwrap().contains("private"));
        assert_eq!(replies[5]["result"]["structuredContent"]["data"]["columns"], 120);
        let launch = &replies[6]["result"]["structuredContent"];
        assert_eq!(launch["requestId"], "mcp-launch");
        assert_eq!(launch["data"]["allowUnsafeHarness"], true);
        assert_eq!(launch["data"]["allowDownload"], true);
        assert_eq!(launch["data"]["arguments"], serde_json::Value::Null);
        let prompt = &replies[7]["result"]["structuredContent"];
        assert_eq!(prompt["requestId"], "mcp-prompt");
        assert_eq!(prompt["data"]["expectPaneIdentity"], "b".repeat(64));
        assert_eq!(prompt["data"]["input"]["kind"], "prompt");
        assert_eq!(prompt["data"]["input"]["text"], "Investigate tests\nReport findings");
        assert_eq!(replies[8]["result"]["structuredContent"]["data"]["id"], "mcp-prompt");
        assert_eq!(replies[9]["result"]["structuredContent"]["data"]["method"], "workspace.read");
        assert_eq!(replies[9]["result"]["structuredContent"]["data"]["query"]["kind"], "notes");
        assert_eq!(replies[10]["result"]["structuredContent"]["data"]["query"]["kind"], "note");
        assert_eq!(replies[11]["result"]["structuredContent"]["requestId"], "note-create");
        assert_eq!(replies[11]["result"]["structuredContent"]["data"]["edit"]["kind"], "noteCreate");
        assert_eq!(replies[12]["result"]["structuredContent"]["data"]["edit"]["kind"], "noteUpdate");
        assert_eq!(replies[13]["result"]["structuredContent"]["data"]["edit"]["kind"], "noteDelete");

        std::fs::write(fixture.root.join("older-daemon"), "").unwrap();
        let replies = exchange(vec![call(2,"launch_harness",serde_json::json!({"harness":"shell","cwd":"/tmp","requestId":"unsupported-launch"})),call(3,"terminal_runtime",serde_json::json!({"id":"card-1"}))]);
        for reply in &replies[1..] {
            assert_eq!(reply["result"]["isError"], true);
            assert_eq!(reply["result"]["structuredContent"]["error"]["code"], "unsupported_command");
        }
        std::fs::remove_file(fixture.root.join("older-daemon")).unwrap();
        // A connected client must lose access when the owner switches MCP off.
        let policy_path = fixture.root.join("config/super-desktop/mcp.json");
        let mut child = Command::new(executable).args(["mcp", "serve"])
            .env("XDG_RUNTIME_DIR", &fixture.root).env("XDG_CONFIG_HOME", fixture.root.join("config"))
                .env("XDG_STATE_HOME", fixture.root.join("state"))
            .env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = std::io::BufReader::new(child.stdout.take().unwrap());
        {
            use std::io::BufRead;
            let mut send = |msg:serde_json::Value, response:bool| {
                writeln!(input,"{msg}").unwrap();input.flush().unwrap();
                if !response {return serde_json::Value::Null;}
                let mut line=String::new();output.read_line(&mut line).unwrap();
                serde_json::from_str::<serde_json::Value>(&line).unwrap()
            };
            send(serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"live-policy-test","version":"1"}}}),true);
            send(serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),false);
            super_desktop::mcp_settings::save_at(&policy_path,super_desktop::mcp_settings::Config {enabled:true,read_output:true,launch:true,prompts:true,controls:true,close:true,read_notes:false,edit_notes:true,..Default::default()}).unwrap();
            let note_reply=send(call(20,"list_notes",serde_json::json!({})),true);
            assert_eq!(note_reply["result"]["structuredContent"]["error"]["code"],"mcp_disabled");
            let tools_reply=send(serde_json::json!({"jsonrpc":"2.0","id":21,"method":"tools/list"}),true);
            let names=tools_reply["result"]["tools"].as_array().unwrap().iter().filter_map(|tool|tool["name"].as_str()).collect::<Vec<_>>();
            assert!(!names.contains(&"list_notes") && !names.contains(&"inspect_note"));
            assert!(names.contains(&"create_note"));
            assert!(!names.contains(&"inspect_workspace"));
            assert_eq!(send(call(24,"inspect_workspace",serde_json::json!({})),true)["result"]["structuredContent"]["error"]["code"],"mcp_disabled");
            super_desktop::mcp_settings::save_at(&policy_path,super_desktop::mcp_settings::Config {
                layout:true, history:true, administration:true, plugins:true, ..Default::default()
            }).unwrap();
            let workspace=send(call(25,"inspect_workspace",serde_json::json!({})),true);
            assert_eq!(workspace["result"]["structuredContent"]["data"]["query"]["kind"],"inspect");
            let history=send(call(26,"prompt_history",serde_json::json!({"id":"some-card","offset":10})),true);
            assert_eq!(history["result"]["structuredContent"]["data"]["offset"],10);
            let doctor=send(call(27,"desktop_doctor",serde_json::json!({"command":"doctor"})),true);
            assert_eq!(doctor["result"]["structuredContent"]["data"]["daemon"]["ok"],true);
            let args=serde_json::json!({"command":"plugin path","requestId":"plugin-path"});
            assert_eq!(send(call(28,"plugin_command",args),true)["result"]["isError"],false);
            super_desktop::mcp_settings::save_at(&policy_path,super_desktop::mcp_settings::Config::disabled()).unwrap();
            let reply=send(call(2,"app_status",serde_json::json!({})),true);
            assert_eq!(reply["result"]["structuredContent"]["error"]["code"],"mcp_disabled");
            let reply=send(serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),true);
            assert!(reply["result"]["tools"].as_array().unwrap().is_empty());
            std::fs::write(&policy_path,b"invalid").unwrap();
            assert_eq!(send(call(4,"app_status",serde_json::json!({})),true)["result"]["isError"],true);
            super_desktop::mcp_settings::save_at(&policy_path,super_desktop::mcp_settings::Config {enabled:true,read_output:true,launch:true,prompts:true,controls:true,close:true,read_notes:true,edit_notes:true,..Default::default()}).unwrap();
            // Valid policy contents cannot grant authority if another user can write the file.
            std::fs::set_permissions(&policy_path, std::fs::Permissions::from_mode(0o620)).unwrap();
            let denied = send(call(22, "app_status", serde_json::json!({})), true);
            assert_eq!(denied["result"]["structuredContent"]["error"]["code"], "mcp_disabled");
            let list = send(serde_json::json!({"jsonrpc":"2.0","id":23,"method":"tools/list"}), true);
            assert_eq!(list["result"]["tools"], serde_json::json!([]));
            std::fs::set_permissions(&policy_path, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(send(call(5,"app_status",serde_json::json!({})),true)["result"]["structuredContent"]["data"]["ready"],true);
        }
        drop(input);
        assert!(child.wait().unwrap().success());

    }
}

#[test]
fn code_graph_cli_and_both_mcp_servers_work_isolated() {
    use std::io::Write;
    use std::process::Stdio;
    let nonce = super_desktop::control::new_request(super_desktop::control::Command::Status {})
        .unwrap()
        .request_id;
    let temp = std::env::temp_dir().join(format!("sd-cg-e2e-{nonce}"));
    let home = temp.join("home");
    let config = temp.join("config");
    let state = temp.join("state");
    let cache = temp.join("cache");
    let repo = temp.join("repo");
    for d in [home.clone(), config.clone(), state.clone(), cache.clone(), repo.join("src"), repo.join(".git")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(
        repo.join("src/main.rs"),
        "fn helper_calc(x: i32) -> i32 {\n    x + 1\n}\n\nfn main() {\n    let _ = helper_calc(41);\n}\n",
    )
    .unwrap();
    std::fs::write(repo.join("AGENTS.md"), "# Test Repo\n\nLocal rules.\n").unwrap();

    for (iter_idx, executable) in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ]
    .into_iter()
    .enumerate()
    {
        let sess_id = format!("sess-{iter_idx}");
        let run_cli = |args: &[&str]| -> (i32, String, String) {
            let out = Command::new(executable)
                .args(args)
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", &config)
                .env("XDG_STATE_HOME", &state)
                .env("XDG_CACHE_HOME", &cache)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .output()
                .unwrap();
            (
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        };
        let run_json = |args: &[&str]| -> serde_json::Value {
            let (code, stdout, stderr) = run_cli(args);
            assert_eq!(code, 0, "{executable} {args:?}: stdout={stdout} stderr={stderr}");
            serde_json::from_str(&stdout).unwrap_or_else(|e| {
                panic!("bad JSON from {executable} {args:?}: {e}\nstdout={stdout}")
            })
        };

        let (hcode, _, _) = run_cli(&["code-graph", "--help"]);
        assert_eq!(hcode, 0);
        let schema = run_json(&["schema", "code-graph", "explore", "--format", "json"]);
        assert_eq!(schema["ok"], true);
        assert_eq!(schema["data"]["commands"][0]["name"], "code-graph explore");

        let repo_s = repo.to_str().unwrap();
        let dis = run_json(&["code-graph", "disable", "--json"]);
        assert_eq!(dis["enabled"], false);
        let cfg = run_json(&["code-graph", "config", "--json"]);
        assert_eq!(cfg["enabled"], false);

        // Standalone `code-graph serve` blocks when disabled.
        let send_stdio = |sub: &[&str], msgs: &[serde_json::Value]| -> Vec<serde_json::Value> {
            let mut child = Command::new(executable)
                .args(sub)
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", &config)
                .env("XDG_STATE_HOME", &state)
                .env("XDG_CACHE_HOME", &cache)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = child.stdin.take().unwrap();
            for m in msgs {
                writeln!(input, "{m}").unwrap();
            }
            drop(input);
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{:?}", output);
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        };

        let cg_init = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}});
        let cg_initialized = serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        let blocked = send_stdio(
            &["code-graph", "serve", "--workspace", repo_s],
            &[
                cg_init.clone(),
                cg_initialized.clone(),
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
                serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"helper_calc"}}}),
            ],
        );
        assert_eq!(blocked[1]["result"]["tools"].as_array().unwrap().len(), 0);
        assert_eq!(blocked[2]["result"]["isError"], true);

        // Enable globally, verify an opted-out session still gets 0 tools and isError=true.
        assert_eq!(run_json(&["code-graph", "enable", "--json"])["enabled"], true);
        assert_eq!(run_json(&["code-graph", "project-auto", repo_s, "off", "--json"])["autoOn"], false);
        let opted_out = send_stdio(
            &["code-graph", "serve", "--session", "sd_term_opted_out", "--workspace", repo_s],
            &[
                cg_init.clone(),
                cg_initialized.clone(),
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
                serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"helper_calc"}}}),
            ],
        );
        assert_eq!(opted_out[1]["result"]["tools"].as_array().unwrap().len(), 0);
        assert_eq!(opted_out[2]["result"]["isError"], true);

        // Opt-in project & session, verify tools/list now exposes all 8 tools.
        assert_eq!(run_json(&["code-graph", "project-auto", repo_s, "on", "--json"])["autoOn"], true);
        let init_p = run_json(&["code-graph", "init-project", repo_s, "--json"]);
        assert_eq!(init_p["ok"], true);
        let opt = run_json(&["code-graph", "session-opt-in", &sess_id, "on", "--workspace", repo_s, "--harness", "claude", "--json"]);
        assert_eq!(opt["optedIn"], true);
        assert_eq!(opt["badgeColor"], "yellow");

        let opted_in = send_stdio(
            &["code-graph", "serve", "--session", &sess_id, "--workspace", repo_s],
            &[
                cg_init.clone(),
                cg_initialized.clone(),
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            ],
        );
        assert_eq!(opted_in[1]["result"]["tools"].as_array().unwrap().len(), 8);

        let status = run_json(&["code-graph", "status", "--workspace", repo_s, "--rebuild", "--json"]);
        assert_eq!(status["ok"], true);
        assert_eq!(status["enabled"], true);
        assert!(status["totals"]["files"].as_i64().unwrap() >= 1);

        let exp = run_json(&["code-graph", "explore", "helper_calc", "--workspace", repo_s, "--session", &sess_id, "--json"]);
        assert!(exp["text"].as_str().unwrap().contains("helper_calc"));
        let exp_out = run_json(&["code-graph", "explore", "helper_calc", "--mode", "outline", "--max-tokens", "800", "--workspace", repo_s, "--session", &sess_id, "--json"]);
        assert_eq!(exp_out["mode"], "outline");
        assert!(exp_out["text"].as_str().unwrap().contains("helper_calc"));
        let srch = run_json(&["code-graph", "search", "helper_calc", "--workspace", repo_s, "--session", &sess_id, "--json"]);
        assert!(srch["text"].as_str().unwrap().contains("helper_calc"));
        let outl = run_json(&["code-graph", "outline", "src/main.rs", "--workspace", repo_s, "--session", &sess_id, "--json"]);
        assert!(outl["text"].as_str().unwrap().contains("Outline ["));
        assert!(outl["text"].as_str().unwrap().contains("helper_calc"));
        let slc = run_json(&["code-graph", "slice", "src/main.rs:L1-L3", "--workspace", repo_s, "--session", &sess_id, "--json"]);
        assert!(slc["text"].as_str().unwrap().contains("helper_calc"));
        let imp = run_json(&["code-graph", "impact", "helper_calc", "--workspace", repo_s, "--session", &sess_id, "--json"]);
        assert!(imp["text"].as_str().unwrap().contains("helper_calc"));
        let trc = run_json(&["code-graph", "trace", "src/main.rs", "helper_calc", "--workspace", repo_s, "--session", &sess_id, "--json"]);
        assert!(trc["text"].as_str().unwrap().contains("helper_calc"));

        let sessions = run_json(&["code-graph", "sessions", "--json"]);
        let s1 = sessions["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["sessionId"] == sess_id)
            .unwrap();
        assert_eq!(s1["badgeColor"], "green");
        let stats = run_json(&["code-graph", "stats", "--json"]);
        assert!(stats["totals"]["queries"].as_u64().unwrap() >= 4);
        assert_eq!(stats["windowDays"], 30);
        assert_eq!(stats["daily"].as_array().unwrap().len(), 30);
        assert!(stats["totals"].get("estUsdSaved").is_some());
        assert!(stats["totals"].get("contextWindowsSaved").is_some());
        assert!(stats["totals"].get("compressionRatio").is_some());
        assert!(!stats["byHarness"].as_array().unwrap().is_empty());
        assert!(stats["byTool"].as_array().unwrap().len() >= 4);
        let stats7 = run_json(&["code-graph", "stats", "--days", "7", "--json"]);
        assert_eq!(stats7["windowDays"], 7);
        assert_eq!(stats7["daily"].as_array().unwrap().len(), 7);
        let stats_all = run_json(&["code-graph", "stats", "--days", "all", "--json"]);
        assert!(stats_all["windowDays"].is_null());

        // Standalone `code-graph serve` succeeds when enabled + opted in.
        let allowed = send_stdio(
            &["code-graph", "serve", "--session", &sess_id, "--workspace", repo_s],
            &[
                cg_init.clone(),
                cg_initialized.clone(),
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"helper_calc"}}}),
                serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_status","arguments":{}}}),
            ],
        );
        assert_eq!(allowed[1]["result"]["isError"], false);
        assert!(allowed[1]["result"]["content"][0]["text"].as_str().unwrap().contains("helper_calc"));
        assert_eq!(allowed[2]["result"]["isError"], false);
        assert!(allowed[2]["result"]["content"][0]["text"].as_str().unwrap().contains("Languages:"));

        // Main `mcp serve` gates direct tools on `code_graph` and `code_graph_command` on `administration`.
        let policy_path = config.join("super-desktop/mcp.json");
        super_desktop::mcp_settings::save_at(
            &policy_path,
            super_desktop::mcp_settings::Config { enabled: true, code_graph: false, ..Default::default() },
        )
        .unwrap();
        let mcp_off = send_stdio(
            &["mcp", "serve"],
            &[
                cg_init.clone(),
                cg_initialized.clone(),
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"helper_calc","workspace":repo_s}}}),
            ],
        );
        assert_eq!(mcp_off[1]["result"]["isError"], true);
        assert_eq!(mcp_off[1]["result"]["structuredContent"]["error"]["code"], "mcp_disabled");

        super_desktop::mcp_settings::save_at(
            &policy_path,
            super_desktop::mcp_settings::Config { enabled: true, code_graph: true, administration: true, ..Default::default() },
        )
        .unwrap();
        let mcp_on = send_stdio(
            &["mcp", "serve"],
            &[
                cg_init,
                cg_initialized,
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"helper_calc","workspace":repo_s}}}),
                serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_slice","arguments":{"targets":["src/main.rs:L1-L3"],"workspace":repo_s}}}),
                serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code_impact","arguments":{"symbol":"helper_calc","workspace":repo_s}}}),
                serde_json::json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"code_trace","arguments":{"source":"src/main.rs","target":"helper_calc","workspace":repo_s}}}),
                serde_json::json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"code_graph_status","arguments":{"workspace":repo_s}}}),
                serde_json::json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"code_graph_command","arguments":{"command":"code-graph status","arguments":["--workspace",repo_s],"requestId":"cg-cmd-1"}}}),
                serde_json::json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"code_graph_command","arguments":{"command":"code-graph config","requestId":"cg-cmd-2"}}}),
            ],
        );
        for (idx, item) in mcp_on.iter().enumerate().take(8).skip(1) {
            assert_eq!(item["result"]["isError"], false, "idx={idx}: {:?}", item);
        }
        assert!(mcp_on[1]["result"]["structuredContent"]["data"]["text"].as_str().unwrap().contains("helper_calc"));
        assert_eq!(mcp_on[5]["result"]["structuredContent"]["data"]["enabled"], true);
    }

    let _ = std::fs::remove_dir_all(temp);
}
