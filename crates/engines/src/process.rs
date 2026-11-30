//! Child processes of Arka: every program it starts (`pg_dump`, `mongodump`, `docker`, `git`,
//! the hooks, the system tools…) goes through these constructors.
//!
//! On Windows the app runs in the GUI subsystem, so a console program started without
//! `CREATE_NO_WINDOW` would open its own console window. Elsewhere they are plain
//! `Command::new`.

use std::ffi::OsStr;

/// `CREATE_NO_WINDOW`: the child gets no console window (it still has its pipes).
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A `tokio::process::Command` that never opens a console window.
pub fn command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    #[allow(unused_mut)]
    let mut cmd = tokio::process::Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// A `std::process::Command` that never opens a console window.
pub fn std_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_commands_for_the_program() {
        assert_eq!(std_command("git").get_program(), "git");
        assert_eq!(command("git").as_std().get_program(), "git");
    }
}
