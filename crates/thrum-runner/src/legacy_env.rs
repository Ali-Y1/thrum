//! Command-line arguments that read a `THRUM_*` variable read its `CAIRN_*` twin when only
//! that one is set, so a runner or a `thrumctl` set up before the rename keeps working. [`thrum_protocol::env::var`] gives the warning.

use clap::{Arg, Command};
use thrum_protocol::env;

/// `cmd` and its subcommands, each `THRUM_*` argument reading its twin when only that is set.
pub fn adopt(cmd: Command) -> Command {
    cmd.mut_args(adopt_arg).mut_subcommands(adopt)
}

fn adopt_arg(arg: Arg) -> Arg {
    let Some(name) = arg.get_env().and_then(|n| n.to_str()).map(str::to_owned) else {
        return arg;
    };
    let Some(twin) = env::twin(&name).filter(|_| name.starts_with(env::PREFIX)) else {
        return arg;
    };
    // Read here for the warning that says which name was read.
    let found = env::var(&name).is_some();
    if found && !env::is_set(&name) {
        arg.env(std::ffi::OsString::from(twin))
    } else {
        arg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_thrum_arguments_are_looked_at() {
        // No variable of these names is set in a test run: nothing changes.
        let cmd = adopt(
            Command::new("t")
                .arg(
                    Arg::new("server")
                        .long("server")
                        .env("THRUM_TEST_UNSET_SERVER"),
                )
                .arg(
                    Arg::new("token")
                        .long("token")
                        .env("GITHUB_TOKEN_TEST_UNSET"),
                )
                .subcommand(
                    Command::new("login")
                        .arg(Arg::new("url").long("url").env("THRUM_TEST_UNSET_URL")),
                ),
        );
        let env_of = |c: &Command, id: &str| {
            c.get_arguments()
                .find(|a| a.get_id() == id)
                .and_then(|a| a.get_env())
                .map(|e| e.to_string_lossy().into_owned())
        };
        assert_eq!(
            env_of(&cmd, "server").as_deref(),
            Some("THRUM_TEST_UNSET_SERVER")
        );
        assert_eq!(
            env_of(&cmd, "token").as_deref(),
            Some("GITHUB_TOKEN_TEST_UNSET")
        );
        let login = cmd.find_subcommand("login").unwrap();
        assert_eq!(
            env_of(login, "url").as_deref(),
            Some("THRUM_TEST_UNSET_URL")
        );
    }
}
