//! Answer a waiting question straight from the pet. Approvals and
//! single-choice clarify questions become one-click buttons on the pet's
//! card; anything richer (several questions, multi-select, free text) gets a
//! button that opens the full dialog in its tab. Answers go through the same
//! RPCs as the main window's prompt cards.

use crate::i18n::text as tr;

use gpui::{Context, SharedString, Window};
use serde_json::json;

use crate::session::PromptRoute;

use super::{Call, Desktop, pet_controller::BubbleKind};

/// Choices shown as buttons; more than this sends the user to the dialog.
const MAX_CHOICES: usize = 4;

#[derive(Clone)]
pub(super) struct PetQuestion {
    pub session: String,
    pub prompt: String,
    pub title: SharedString,
    pub text: SharedString,
    /// (label, wire value) for one-click answers; empty = needs the dialog.
    pub choices: Vec<(SharedString, String)>,
    question_id: Option<String>,
}

fn approval_label(value: &str) -> SharedString {
    match value {
        "once" => tr("允许一次").into(),
        "session" => tr("本会话允许").into(),
        "always" => tr("始终允许").into(),
        "deny" => tr("拒绝").into(),
        other => other.to_owned().into(),
    }
}

fn clarify_label(value: &str) -> &str {
    value
        .strip_suffix("(Recommended)")
        .map(str::trim_end)
        .unwrap_or(value)
}

impl Desktop {
    /// The question the pet is currently pointing at, if any.
    pub(super) fn pet_question(&self) -> Option<PetQuestion> {
        let bubble = self.pet.bubble.as_ref().filter(|bubble| bubble.kind == BubbleKind::Waiting)?;
        let key = bubble.session.as_ref()?;
        let session = self.sessions.get(key).filter(|session| session.attached && !session.loading)?;
        let (id, prompt) = session
            .prompts
            .iter()
            .find(|(id, _)| !self.pet.snoozed.contains(*id))?;
        let title = self
            .workspace()
            .and_then(|workspace| workspace.tabs.iter().find(|tab| tab.session.as_deref() == Some(key)))
            .map(|tab| tab.display_title().to_owned())
            .unwrap_or_else(|| tr("会话").to_owned());
        let (text, choices, question_id) = if prompt.clarify {
            match prompt.questions.as_slice() {
                [question] if !question.multi && (1..=MAX_CHOICES).contains(&question.choices.len()) => (
                    question.text.clone(),
                    question
                        .choices
                        .iter()
                        .map(|choice| (clarify_label(choice).to_owned().into(), clarify_label(choice).to_owned()))
                        .collect(),
                    Some(question.id.clone()),
                ),
                [question, ..] => (question.text.clone(), Vec::new(), None),
                [] => (prompt.label.to_string(), Vec::new(), None),
            }
        } else {
            let text = if prompt.detail.is_empty() { prompt.label.to_string() } else { prompt.detail.to_string() };
            let choices = if prompt.choices.len() <= MAX_CHOICES {
                prompt.choices.iter().map(|choice| (approval_label(choice), choice.clone())).collect()
            } else {
                Vec::new()
            };
            (text, choices, None)
        };
        Some(PetQuestion {
            session: key.clone(),
            prompt: id.clone(),
            title: title.into(),
            text: text.into(),
            choices,
            question_id,
        })
    }

    /// One-click answer from the pet's card.
    pub(super) fn pet_answer(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(question) = self.pet_question() else { return };
        let Some((_, value)) = question.choices.get(index).cloned() else { return };
        let Some(session) = self.sessions.get(&question.session) else { return };
        let Some(prompt) = session.prompts.get(&question.prompt) else { return };
        if !prompt.clarify {
            self.answer_session(question.session.clone(), question.prompt.clone(), value, cx);
        } else {
            let mut params = json!({"session_id": session.runtime});
            if !session.profile.is_empty() {
                params["profile"] = json!(session.profile);
            }
            match &prompt.route {
                PromptRoute::Canonical { id, generation, .. } => {
                    params["prompt_id"] = json!(id);
                    params["execution_generation"] = json!(generation);
                    params["answer"] = json!(value);
                    self.call("clarify.respond", params, Call::Answer(question.session.clone(), question.prompt.clone()));
                }
                PromptRoute::Request(id) => {
                    let answers = json!({ question.question_id.clone().unwrap_or_default(): value });
                    let result = json!({"outcome": "submitted", "answers": answers});
                    if self
                        .out
                        .as_ref()
                        .is_some_and(|out| out.send(json!({"jsonrpc":"2.0","id":id,"result":result}).into()).is_ok())
                        && let Some(session) = self.sessions.get_mut(&question.session)
                    {
                        session.prompts.remove(&question.prompt);
                    }
                }
                PromptRoute::LegacyApproval(_) => return,
            }
        }
        self.pet.bubble = None;
        self.pet_say(tr("好的，已经帮你回复了～").to_owned(), None, BubbleKind::Info);
        cx.notify();
    }

    /// "Later": stop nagging about this question; it stays in its tab.
    pub(super) fn pet_snooze(&mut self) {
        if let Some(question) = self.pet_question() {
            self.pet.snoozed.insert(question.prompt);
        }
        self.pet.bubble = None;
    }

    /// Open the question in its tab with the full dialog.
    pub(super) fn pet_open_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pet_activate(window, cx);
    }
}
