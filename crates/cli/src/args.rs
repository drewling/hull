//! CLI grammar, independent of Runtime execution.

use super::{AuthCommand, CliCommand, CliError, CliRequest, PipeOutputFormat};
use clap::{Parser, Subcommand, error::ErrorKind};
use hull_runtime::auth::AuthProvider;
#[cfg(windows)]
use std::path::PathBuf;

/// Why arguments did not become a request.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    /// Help or version text: print to stdout and exit 0.
    #[error("{0}")]
    Display(String),
    /// Malformed command line: exit 2.
    #[error("{0}")]
    Usage(String),
    /// Well-formed command line with an invalid value: exit 1.
    #[error(transparent)]
    Invalid(#[from] CliError),
}

// Values that used to fail at runtime with exit 1 stay strings here and are checked in
// `seat_request`/`work_request`/`pipe_request`; only grammar errors are clap errors with exit 2.
#[derive(Parser)]
#[command(
    name = "hull",
    version,
    about = "Headless Hull: one-shot prompts, the runtime loop, and the same operations as the app.",
    arg_required_else_help = true,
    subcommand_required = true,
    help_template = "{usage-heading} {usage}\n\n{about}\n\n{all-args}{after-help}",
    after_help = "One-shot prompt: hull -p [-v] [--output-format stream-json] [PROMPT]\nUsage errors exit 2; invalid data and runtime errors exit 1."
)]
struct Cli {
    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

// Parsed apart from `Cli` because a positional prompt cannot coexist with subcommands.
#[derive(Parser)]
#[command(
    name = "hull",
    bin_name = "hull -p",
    about = "Run one prompt through the CLI seat and print the response.",
    disable_version_flag = true
)]
struct PipeArgs {
    /// Include tool calls in the output.
    #[arg(short = 'v')]
    verbose: bool,
    /// Output format; only `stream-json` is supported.
    #[arg(long, value_parser = ["stream-json"])]
    output_format: Option<String>,
    /// Prompt; piped stdin is added as context.
    prompt: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Repair an older Windows profile's permissions after a private backup.
    #[cfg(windows)]
    ProfileAcl {
        #[command(subcommand)]
        command: ProfileAclCommand,
    },
    /// Run the headless runtime until Ctrl-C.
    Run {
        /// Stop after this many idle seconds.
        #[arg(long)]
        idle_after_seconds: Option<u64>,
    },
    /// Show project and seat counts.
    Status,
    /// List seats.
    Seats {
        /// Continue with the `next_cursor` returned by the previous page.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// List projects.
    Projects {
        /// Continue at the `next_offset` returned by the previous page.
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Read or message one seat.
    Seat {
        seat: String,
        #[command(subcommand)]
        command: SeatCommand,
    },
    /// Create and inspect work.
    Work {
        #[command(subcommand)]
        command: WorkCommand,
    },
    /// List decisions, or answer one.
    Inbox {
        #[command(subcommand)]
        command: Option<InboxCommand>,
    },
    /// Serve the Hull team to a local MCP client over stdio; needs Hull open.
    Mcp,
    /// Sign in to or out of a provider.
    Auth {
        #[command(subcommand)]
        command: AuthSubcommand,
    },
    /// Install optional local models.
    #[command(
        disable_help_flag = true,
        subcommand_required = true,
        arg_required_else_help = true
    )]
    Voice {
        #[command(subcommand)]
        command: VoiceCommand,
    },
}

#[cfg(windows)]
#[derive(Subcommand)]
enum ProfileAclCommand {
    /// Run the offline migration. Close every Hull process using this profile first.
    Migrate {
        /// Profile to repair. Defaults to %LOCALAPPDATA%\Hull.
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum SeatCommand {
    /// Read one page of the active or latest run, not the full seat history.
    Transcript {
        /// The `next_cursor` of the previous page, passed back unchanged.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Send a message to the seat.
    Send {
        #[arg(long)]
        route: Option<String>,
        #[arg(long)]
        effort: Option<String>,
        #[arg(long)]
        max_output_tokens: Option<String>,
        text: String,
    },
}

#[derive(Subcommand)]
enum WorkCommand {
    /// Accept the result of completed work.
    Accept {
        task: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Create work from a prompt.
    Create {
        #[arg(long)]
        seat: Option<String>,
        #[arg(long)]
        project: Option<String>,
        /// Return the work ID once the work starts instead of waiting for the result; needs Hull open.
        #[arg(long)]
        detach: bool,
        prompt: String,
    },
    /// List a bounded page of work.
    List {
        #[arg(long)]
        project: Option<String>,
        /// Continue after the task ID returned by a previous page.
        #[arg(long)]
        after: Option<String>,
    },
    /// Show one task.
    Status {
        task: String,
        #[arg(long)]
        project: Option<String>,
    },
}

#[derive(Subcommand)]
enum InboxCommand {
    /// Answer one decision.
    Answer {
        decision: String,
        option: String,
        response: Option<String>,
    },
}

#[derive(Subcommand)]
enum AuthSubcommand {
    /// Sign in to a configured provider route.
    Login {
        provider: String,
        #[arg(long)]
        route: Option<String>,
    },
    /// Sign out of a provider route.
    Logout {
        provider: String,
        #[arg(long)]
        route: Option<String>,
    },
    /// Show credential-reference metadata; `--check` reads the saved session.
    Status {
        #[arg(long)]
        check: bool,
    },
}

#[derive(Subcommand)]
enum VoiceCommand {
    /// Download and install the Parakeet v3 int8 dictation model.
    #[command(
        about = "Downloads and installs the Parakeet v3 int8 speech recognition model.\nThe model is licensed under CC BY 4.0.",
        help_template = "Usage: hull voice install\n{about}"
    )]
    Install {
        // The parent turns help off so `voice --help` stays a usage error; install keeps it.
        #[arg(short, long, action = clap::ArgAction::Help)]
        help: Option<bool>,
    },
}

/// Parses the command line (without the program name) into a request.
///
/// # Errors
/// Returns [`ParseError`] for help or version output, malformed commands and invalid values.
pub fn parse_args(args: &[String]) -> Result<CliRequest, ParseError> {
    let words = args.iter().map(String::as_str);
    if args.first().map(String::as_str) == Some("-p") {
        let pipe = PipeArgs::try_parse_from(words).map_err(|error| clap_failure(&error))?;
        return Ok(pipe_request(pipe));
    }
    let cli = Cli::try_parse_from(std::iter::once("hull").chain(words))
        .map_err(|error| clap_failure(&error))?;
    Ok(CliRequest {
        json: cli.json,
        command: command_request(cli.command)?,
    })
}

fn clap_failure(error: &clap::Error) -> ParseError {
    let text = error.render().to_string();
    if error.use_stderr() || error.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
        ParseError::Usage(text)
    } else {
        ParseError::Display(text)
    }
}

fn pipe_request(pipe: PipeArgs) -> CliRequest {
    CliRequest {
        json: false,
        command: CliCommand::Pipe {
            prompt: pipe.prompt,
            output_format: if pipe.output_format.is_some() {
                PipeOutputFormat::StreamJson
            } else {
                PipeOutputFormat::Text
            },
            verbose: pipe.verbose,
        },
    }
}

fn command_request(command: Command) -> Result<CliCommand, ParseError> {
    Ok(match command {
        #[cfg(windows)]
        Command::ProfileAcl {
            command: ProfileAclCommand::Migrate { data_dir },
        } => CliCommand::ProfileAclMigrate { data_dir },
        Command::Run { idle_after_seconds } => CliCommand::Run { idle_after_seconds },
        Command::Status => CliCommand::Status,
        Command::Seats { cursor } => CliCommand::Seats { cursor },
        Command::Projects { offset } => CliCommand::Projects { offset },
        Command::Seat { seat, command } => seat_request(seat, command)?,
        Command::Work { command } => work_request(command)?,
        Command::Inbox { command: None } => CliCommand::Inbox,
        Command::Inbox {
            command:
                Some(InboxCommand::Answer {
                    decision,
                    option,
                    response,
                }),
        } => CliCommand::InboxAnswer {
            decision,
            option,
            response,
        },
        Command::Mcp => CliCommand::Mcp,
        Command::Auth { command } => CliCommand::Auth(auth_request(command)?),
        Command::Voice {
            command: VoiceCommand::Install { .. },
        } => CliCommand::VoiceInstall,
    })
}

#[cfg(all(test, windows))]
mod profile_acl_tests {
    use super::*;

    #[test]
    fn migration_parses_default_and_explicit_profile() {
        let default = parse_args(&["profile-acl".into(), "migrate".into()]).unwrap();
        assert_eq!(
            default.command,
            CliCommand::ProfileAclMigrate { data_dir: None }
        );
        let explicit = parse_args(&[
            "profile-acl".into(),
            "migrate".into(),
            "--data-dir".into(),
            "C:\\scratch\\Hull Profile".into(),
        ])
        .unwrap();
        assert_eq!(
            explicit.command,
            CliCommand::ProfileAclMigrate {
                data_dir: Some(PathBuf::from("C:\\scratch\\Hull Profile")),
            }
        );
    }
}

fn seat_request(seat: String, command: SeatCommand) -> Result<CliCommand, ParseError> {
    Ok(match command {
        SeatCommand::Transcript { cursor } => CliCommand::SeatTranscript {
            seat,
            cursor: cursor
                .map(|cursor| serde_json::from_str(&cursor))
                .transpose()
                .map_err(|_| CliError("invalid transcript continuation JSON".into()))?,
        },
        SeatCommand::Send {
            route,
            effort,
            max_output_tokens,
            text,
        } => CliCommand::SeatSend {
            seat,
            text,
            route,
            effort,
            max_output_tokens: max_output_tokens
                .map(|tokens| tokens.parse::<u32>().ok().filter(|tokens| *tokens > 0))
                .map(|tokens| {
                    tokens.ok_or_else(|| {
                        CliError("max-output-tokens must be a positive integer".into())
                    })
                })
                .transpose()?,
        },
    })
}

fn work_request(command: WorkCommand) -> Result<CliCommand, ParseError> {
    Ok(match command {
        WorkCommand::Create {
            seat,
            project,
            detach,
            prompt,
        } => {
            if prompt.trim().is_empty() {
                return Err(CliError("work prompt must not be empty".into()).into());
            }
            CliCommand::WorkCreate {
                seat,
                project,
                detach,
                prompt,
            }
        }
        WorkCommand::Accept { task, project } => CliCommand::WorkAccept { task, project },
        WorkCommand::List { project, after } => CliCommand::WorkList { project, after },
        WorkCommand::Status { task, project } => CliCommand::WorkStatus { task, project },
    })
}

fn auth_request(command: AuthSubcommand) -> Result<AuthCommand, ParseError> {
    let provider = |name: &str| {
        AuthProvider::parse(name).map_err(|error| ParseError::Invalid(CliError(error.to_string())))
    };
    Ok(match command {
        AuthSubcommand::Status { check } => AuthCommand::Status { check },
        AuthSubcommand::Login {
            provider: name,
            route,
        } => AuthCommand::Login {
            provider: provider(&name)?,
            route,
        },
        AuthSubcommand::Logout {
            provider: name,
            route,
        } => AuthCommand::Logout {
            provider: provider(&name)?,
            route,
        },
    })
}
