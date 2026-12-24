use crate::pyjson;
use serde_json::json;

pub const EXIT_NOT_YET_PORTED: i32 = 70;

#[derive(Debug)]
pub struct CliError {
    pub code: &'static str,
    pub message: String,
    pub exit_code: i32,
}

impl CliError {
    /// Click `UsageError`: exit 2.
    pub fn usage(message: impl Into<String>) -> Self {
        Self { code: "INVALID_ARGUMENT", message: message.into(), exit_code: 2 }
    }

    /// Click `BadParameter` with an explicit string hint (the hint is not quoted).
    pub fn bad_parameter(hint: &str, message: impl std::fmt::Display) -> Self {
        Self::usage(format!("Invalid value for {hint}: {message}"))
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self { code: "COMMAND_FAILED", message: message.into(), exit_code: 1 }
    }

    pub fn io(error: std::io::Error) -> Self {
        Self { code: "IO_ERROR", message: error.to_string(), exit_code: 1 }
    }

    pub fn not_yet_ported(command: &str) -> Self {
        Self {
            code: "NOT_YET_PORTED",
            message: format!("`{command}` is not yet ported to the Rust modkit"),
            exit_code: EXIT_NOT_YET_PORTED,
        }
    }
}

pub fn is_json_format(fmt: &str) -> bool {
    matches!(fmt, "json" | "compact" | "pretty" | "jsonl")
}

pub fn emit_error(message: &str, fmt: &str, code: &str, exit_code: i32) {
    if is_json_format(fmt) {
        let body = json!({"error": {"code": code, "message": message, "exit_code": exit_code}});
        eprintln!("{}", pyjson::dumps(&body, &pyjson::COMPACT));
    } else {
        eprintln!("Error: {message}");
    }
}
