//! `systemctl start|stop|restart|enable|disable|status|... [service ...]`

use std::process::ExitCode;

const PROGRAM: programs::Program = programs::Program {
    name: "systemctl",
    usage: "start|stop|restart SERVICE ...  run a command of the cell all the time, or no more
       systemctl enable|disable [--now] SERVICE ...
                                       whether it starts with the computer
       systemctl status|is-active|is-enabled SERVICE ...
       systemctl list-units            all services
       systemctl daemon-reload         look whether the files of services are right

The file of a service is /etc/systemd/system/NAME.service",
    letters: "lna",
    names: &[("now", 'n'), ("no-pager", 'l'), ("full", 'l'), ("all", 'a')],
    failure: 2,
};

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let Some((verb, names)) = args.rest.split_first() else {
        return PROGRAM.wrong("it is not said what to do");
    };
    // Older ways to ask for the same.
    let verb = match (verb.as_str(), names) {
        ("list-unit-files", _) => "list-units",
        ("status", []) => "list-units",
        (verb, _) => verb,
    };
    let needs_names = match verb {
        "start" | "stop" | "restart" | "enable" | "disable" | "status" | "is-active" | "is-enabled" => true,
        "list-units" | "daemon-reload" => false,
        _ => return PROGRAM.wrong(&format!("there is no {verb} here")),
    };
    if needs_names == names.is_empty() {
        let reason = if needs_names { "a service has to be given" } else { "no service can be given" };
        return PROGRAM.wrong(&format!("{verb}: {reason}"));
    }
    let mut words = vec!["systemctl", verb];
    if args.has('n') {
        if !matches!(verb, "enable" | "disable") {
            return PROGRAM.wrong("--now is for enable and disable");
        }
        words.push("--now");
    }
    words.extend(names.iter().map(String::as_str));
    PROGRAM.ask_cellsh(&words)
}
