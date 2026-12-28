//! Looks at the processes of the computer, for the tests.

/// Whether a process was started with this variable, such as `NAME=value`.
pub fn has_variable(id: &str, variable: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        // It writes the variables after the command, with a space before each.
        let output =
            std::process::Command::new("ps").args(["-Eww", "-o", "command=", "-p", id]).output().unwrap();
        format!("{} ", String::from_utf8_lossy(&output.stdout).trim_end()).contains(&format!(" {variable} "))
    }
    #[cfg(not(target_os = "macos"))]
    std::fs::read(format!("/proc/{id}/environ"))
        .is_ok_and(|all| all.split(|byte| *byte == 0).any(|one| one == variable.as_bytes()))
}
