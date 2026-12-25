//! `rm [-frdv] path ...`

use std::io;
use std::process::ExitCode;

const PROGRAM: programs::Program = programs::Program {
    name: "rm",
    usage: "[-frdv] PATH ...",
    letters: "frRdv",
    names: &[("force", 'f'), ("recursive", 'r'), ("dir", 'd'), ("verbose", 'v')],
    failure: 1,
};

struct Remove {
    force: bool,
    recursive: bool,
    folders: bool,
    verbose: bool,
    failed: bool,
}

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let mut remove = Remove {
        force: args.has('f'),
        recursive: args.has('r') || args.has('R'),
        folders: args.has('d'),
        verbose: args.has('v'),
        failed: false,
    };
    if args.rest.is_empty() && !remove.force {
        return PROGRAM.wrong("which file?");
    }
    for path in &args.rest {
        let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
        if matches!(last, "" | "." | "..") {
            eprintln!("rm: refusing to remove '{path}'");
            remove.failed = true;
            continue;
        }
        remove.path(path);
    }
    if remove.failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

impl Remove {
    fn path(&mut self, path: &str) {
        let is_folder = match std::fs::metadata(path) {
            Ok(found) => found.is_dir(),
            Err(error) if self.force && error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => return self.fail(path, &programs::reason(&error).to_string()),
        };
        if !is_folder {
            let result = std::fs::remove_file(path);
            return self.done(path, "", result);
        }
        if !self.recursive && !self.folders {
            return self.fail(path, "Is a directory");
        }
        if self.recursive {
            match programs::list(path) {
                Ok(entries) => {
                    let failed = std::mem::take(&mut self.failed);
                    entries.iter().for_each(|(name, _)| self.path(&programs::join(path, name)));
                    if self.failed {
                        // What is left in it was already reported.
                        return;
                    }
                    self.failed = failed;
                }
                Err(error) => return self.fail(path, &programs::reason(&error).to_string()),
            }
        }
        let result = std::fs::remove_dir(path);
        self.done(path, "directory ", result);
    }

    fn done(&mut self, path: &str, kind: &str, result: io::Result<()>) {
        match result {
            Ok(()) if self.verbose => println!("removed {kind}'{path}'"),
            Ok(()) => {}
            Err(error) => self.fail(path, &programs::reason(&error).to_string()),
        }
    }

    fn fail(&mut self, path: &str, reason: &str) {
        eprintln!("rm: cannot remove '{path}': {reason}");
        self.failed = true;
    }
}
