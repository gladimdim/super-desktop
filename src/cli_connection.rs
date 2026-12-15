use crate::cli::{render_reply, Output};
use crate::cli_extended::{respond, send, Options};
use crate::control::Command;

pub(crate) fn run(args: &[String]) -> Option<Output> {
    if args.first()?.as_str() != "connection" {
        return None;
    }
    let parse = || -> Result<Output, &'static str> {
        let action = args.get(1).map(String::as_str).unwrap_or("");
        let o = Options::parse(
            args,
            match action {
                "invite" => &["--output"][..],
                "approve" | "reject" | "tv-code" => &["--code"][..],
                _ => &[],
            },
            if action == "approve" {
                &["--allow-access"]
            } else {
                &[]
            },
        )?;
        let words: Vec<_> = o.words.iter().map(String::as_str).collect();
        let command = match words.as_slice() {
            ["connection", "list" | "pending"] => Command::ConnectionRead {
                pending: action == "pending",
            },
            ["connection", "invite"] => Command::ConnectionInvite {
                output: o.required("--output")?,
            },
            ["connection", "approve" | "reject", id] => Command::ConnectionDecide {
                id: (*id).into(),
                code: o.required("--code")?,
                approve: action == "approve",
                allow_access: o.flags.contains("--allow-access"),
            },
            ["connection", "revoke", id] => Command::ConnectionRevoke { id: (*id).into() },
            ["connection", "rejected"] => Command::ConnectionRejected {},
            ["connection", "rejected-remove", id] => {
                Command::ConnectionRejectedRemove { id: (*id).into() }
            }
            ["connection", "tv-code", "open"] => Command::ConnectionTvCode {
                action: "open".into(),
                code: None,
            },
            ["connection", "tv-code", "confirm"] => Command::ConnectionTvCode {
                action: "confirm".into(),
                code: Some(o.required("--code")?),
            },
            ["connection", "tv-code", "confirm", code] => Command::ConnectionTvCode {
                action: "confirm".into(),
                code: Some((*code).into()),
            },
            ["connection", "tv-code", "close"] => Command::ConnectionTvCode {
                action: "close".into(),
                code: None,
            },
            ["connection", "bridge", "status"] => Command::ConnectionBridgeStatus {},
            ["connection", "bridge", "start"] => Command::ConnectionBridge {
                action: "start".into(),
            },
            ["connection", "bridge", "stop"] => Command::ConnectionBridge {
                action: "stop".into(),
            },
            _ => return Err(
                "Use connection list/invite/pending/approve/reject/revoke/rejected/rejected-remove/tv-code/bridge; see help connection.",
            ),
        };
        Ok(render_reply(send(command, &o), o.json))
    };
    respond(args, parse)
}
