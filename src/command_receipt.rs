use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session::{compact_preview, string};

#[derive(Clone, Deserialize, Serialize)]
pub struct CommandReceipt {
    pub after: Option<u64>,
    pub command: String,
    pub output: String,
    /// Only the completion carries this ID. A replay must not append it twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

impl CommandReceipt {
    pub fn recorded(after: Option<u64>, command: String, output: &str) -> Self {
        let output = clean_output(output);
        let end = output.floor_char_boundary(output.len().min(32_000));
        Self {
            after,
            command,
            output: output[..end].to_owned(),
            task_id: None,
        }
    }

    pub fn side_result(kind: &str, payload: &Value) -> Option<Self> {
        let command = match kind {
            "btw.complete" => "btw",
            "background.complete" => "background",
            _ => return None,
        };
        let task_id = string(payload, "task_id").trim();
        let text = string(payload, "text").trim();
        if text.is_empty() {
            return None;
        }
        let question = string(payload, "question").trim();
        let mut output = String::new();
        if command == "btw" && !question.is_empty() {
            output.push_str(&compact_preview(question, 160));
            output.push('\n');
        }
        if let Some(error) = text.strip_prefix("error: ") {
            output.push_str(&crate::i18n::format_text!(
                "任务失败 · {error}",
                "Task failed · {error}"
            ));
        } else {
            output.push_str(text);
        }
        let mut receipt = Self::recorded(None, command.into(), &output);
        receipt.task_id = (!task_id.is_empty()).then(|| task_id.to_owned());
        Some(receipt)
    }

    pub fn from_system(text: &str) -> Option<Self> {
        let (command, output) = text.strip_prefix("slash:/")?.split_once('\n')?;
        let command = command.trim();
        if command.is_empty() || command.chars().any(char::is_control) {
            return None;
        }
        Some(Self::recorded(None, command.to_owned(), output))
    }
}

fn clean_output(output: &str) -> String {
    static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))")
            .expect("terminal escape pattern")
    });
    ESCAPES.replace_all(output, "").trim().to_owned()
}
