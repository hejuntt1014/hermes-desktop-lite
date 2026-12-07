//! Answer a waiting question straight from the pet. Approvals and
//! single-choice clarify questions become one-click buttons on the pet's
//! card; anything richer (several questions, multi-select, free text) gets a
//! button that opens the full dialog in its tab. Answers go through the same
//! RPCs as the main window's prompt cards.

use crate::i18n::text as tr;

use std::collections::{BTreeMap, BTreeSet};

use gpui::{AppContext as _, Context, Entity, SharedString, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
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
    /// A clarify the card answers step by step (several questions,
    /// multi-select, many choices or free text).
    pub rich: Option<RichStep>,
}

/// One step of a clarify answered on the pet's card.
#[derive(Clone)]
pub(super) struct RichStep {
    pub index: usize,
    pub total: usize,
    pub multi: bool,
    /// (label, picked, recommended)
    pub choices: Vec<(SharedString, bool, bool)>,
    pub input: Entity<InputState>,
    pub last: bool,
    /// "Answer at least one" after an empty submit.
    pub empty: bool,
}

/// Answers so far for a clarify answered on the card.
pub(super) struct AskDraft {
    session: String,
    prompt: String,
    step: usize,
    picks: Vec<BTreeSet<usize>>,
    inputs: Vec<Entity<InputState>>,
    empty: bool,
    _subscriptions: Vec<Subscription>,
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
        // Anything richer than one single choice is answered step by step.
        let rich = self.pet.ask.as_ref().filter(|draft| draft.session == *key && draft.prompt == *id).and_then(|draft| {
            let question = prompt.questions.get(draft.step)?;
            Some(RichStep {
                index: draft.step,
                total: prompt.questions.len(),
                multi: question.multi,
                choices: question
                    .choices
                    .iter()
                    .enumerate()
                    .map(|(index, choice)| {
                        let label = clarify_label(choice);
                        (label.to_owned().into(), draft.picks[draft.step].contains(&index), label != choice)
                    })
                    .collect(),
                input: draft.inputs.get(draft.step)?.clone(),
                last: draft.step + 1 == prompt.questions.len(),
                empty: draft.empty,
            })
        });
        if let Some(step) = rich {
            let text = prompt.questions[step.index].text.clone();
            return Some(PetQuestion {
                session: key.clone(),
                prompt: id.clone(),
                title: title.into(),
                text: text.into(),
                choices: Vec::new(),
                question_id: None,
                rich: Some(step),
            });
        }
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
            rich: None,
        })
    }

    /// A clarify the card can't answer in one click gets a draft (one small
    /// input per question, created in the window the card is drawn in).
    pub(super) fn pet_ask_sync(&mut self, cx: &mut Context<Self>) {
        let wanted = self.pet.bubble.as_ref().filter(|bubble| bubble.kind == BubbleKind::Waiting).and_then(|bubble| {
            let key = bubble.session.as_ref()?;
            let session = self.sessions.get(key).filter(|session| session.attached && !session.loading)?;
            let (id, prompt) = session.prompts.iter().find(|(id, _)| !self.pet.snoozed.contains(*id))?;
            let simple = matches!(prompt.questions.as_slice(), [question] if !question.multi && (1..=MAX_CHOICES).contains(&question.choices.len()));
            (prompt.clarify && !simple && !prompt.questions.is_empty()).then(|| (key.clone(), id.clone(), prompt.questions.clone()))
        });
        let Some((session, prompt, questions)) = wanted else {
            self.pet.ask = None;
            return;
        };
        if self.pet.ask.as_ref().is_some_and(|draft| draft.session == session && draft.prompt == prompt) {
            return;
        }
        let weak = cx.entity().downgrade();
        let make = |window: &mut Window, cx: &mut gpui::App| -> Vec<(Entity<InputState>, Subscription)> {
            questions
                .iter()
                .map(|question| {
                    let placeholder = if question.choices.is_empty() { tr("输入你的答案…") } else { tr("其他（自己写）") };
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                    let weak = weak.clone();
                    let subscription = cx.subscribe(&input, move |_, event: &InputEvent, cx| {
                        if let InputEvent::PressEnter { shift: false, .. } = event {
                            let _ = weak.update(cx, |this, cx| this.pet_ask_next(cx));
                        }
                    });
                    (input, subscription)
                })
                .collect()
        };
        let made = if self.pet_overlay_active() {
            self.pet.view.overlay.as_ref().and_then(|overlay| overlay.handle.update(cx, |_, window, cx| make(window, cx)).ok())
        } else {
            self.window_handle.update(cx, |_, window, cx| make(window, cx)).ok()
        };
        let Some(made) = made else { return };
        let (inputs, subscriptions): (Vec<_>, Vec<_>) = made.into_iter().unzip();
        self.pet.ask = Some(AskDraft {
            session,
            prompt,
            step: 0,
            picks: vec![BTreeSet::new(); questions.len()],
            inputs,
            empty: false,
            _subscriptions: subscriptions,
        });
        self.pet.view.pops += 1;
        self.pet_layout_overlay(cx);
    }

    /// A choice on the step card: single choice picks it and moves on,
    /// multi-select toggles it.
    pub(super) fn pet_ask_pick(&mut self, choice: usize, cx: &mut Context<Self>) {
        let Some(question) = self.pet_question() else { return };
        let Some(step) = question.rich else { return };
        let Some(draft) = self.pet.ask.as_mut() else { return };
        let picks = &mut draft.picks[step.index];
        draft.empty = false;
        if step.multi {
            if !picks.remove(&choice) {
                picks.insert(choice);
            }
            return;
        }
        picks.clear();
        picks.insert(choice);
        // A pick replaces anything typed for this question.
        if let Some(input) = draft.inputs.get(step.index).cloned() {
            self.pet_ask_clear(&input, cx);
        }
        if !step.last {
            self.pet_ask_next(cx);
        }
    }

    fn pet_ask_clear(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        if input.read(cx).value().is_empty() {
            return;
        }
        let clear = |window: &mut Window, cx: &mut gpui::App| input.update(cx, |input, cx| input.set_value("", window, cx));
        if self.pet_overlay_active() {
            if let Some(overlay) = self.pet.view.overlay.as_ref() {
                let _ = overlay.handle.update(cx, |_, window, cx| clear(window, cx));
            }
        } else {
            let _ = self.window_handle.update(cx, |_, window, cx| clear(window, cx));
        }
    }

    /// Next question, or send them all after the last.
    pub(super) fn pet_ask_next(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self.pet_question() else { return };
        let Some(step) = question.rich else { return };
        if step.last {
            self.pet_ask_submit(cx);
        } else if let Some(draft) = self.pet.ask.as_mut() {
            draft.step += 1;
            self.pet.view.pops += 1;
        }
        self.pet_repaint(cx);
        cx.notify();
    }

    pub(super) fn pet_ask_back(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.pet.ask.as_mut()
            && draft.step > 0
        {
            draft.step -= 1;
            self.pet_repaint(cx);
        }
    }

    /// Send the answers the same way the full dialog does.
    fn pet_ask_submit(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.pet.ask.as_ref() else { return };
        let (key, prompt_id) = (draft.session.clone(), draft.prompt.clone());
        let Some(session) = self.sessions.get(&key) else { return };
        let Some(prompt) = session.prompts.get(&prompt_id) else { return };
        let answers: BTreeMap<String, Option<String>> = prompt
            .questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let text = draft.inputs.get(index).map(|input| input.read(cx).value().trim().to_owned()).unwrap_or_default();
                let mut selected: Vec<String> = draft.picks[index]
                    .iter()
                    .filter_map(|choice| question.choices.get(*choice))
                    .map(|choice| clarify_label(choice).to_owned())
                    .collect();
                if !text.is_empty() {
                    if !question.multi {
                        selected.clear();
                    }
                    selected.push(text);
                }
                let answer = if question.multi && !selected.is_empty() {
                    serde_json::to_string(&selected).ok()
                } else {
                    selected.into_iter().next()
                };
                (question.id.clone(), answer)
            })
            .collect();
        if answers.values().all(Option::is_none) {
            if let Some(draft) = self.pet.ask.as_mut() {
                draft.empty = true;
            }
            return;
        }
        match &prompt.route {
            PromptRoute::Canonical { id, generation, .. } => {
                let answer = if prompt.questions.len() <= 1 {
                    answers.into_values().next().flatten().unwrap_or_default()
                } else {
                    serde_json::to_string(&answers).unwrap_or_default()
                };
                let mut params = json!({"session_id": session.runtime, "prompt_id": id, "execution_generation": generation, "answer": answer});
                if !session.profile.is_empty() {
                    params["profile"] = json!(session.profile);
                }
                self.call("clarify.respond", params, Call::Answer(key.clone(), prompt_id.clone()));
            }
            PromptRoute::Request(id) => {
                let result = json!({"outcome": "submitted", "answers": answers});
                if self
                    .out
                    .as_ref()
                    .is_some_and(|out| out.send(json!({"jsonrpc":"2.0","id":id,"result":result}).into()).is_ok())
                    && let Some(session) = self.sessions.get_mut(&key)
                {
                    session.prompts.remove(&prompt_id);
                }
            }
            PromptRoute::LegacyApproval(_) => return,
        }
        self.pet.ask = None;
        self.pet.bubble = None;
        self.pet_say(tr("好的，已经帮你回复了～").to_owned(), None, BubbleKind::Info);
        cx.notify();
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
            self.pet.signals_current = false;
        }
        self.pet.ask = None;
        self.pet.bubble = None;
    }

    /// Open the question in its tab with the full dialog.
    pub(super) fn pet_open_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pet_activate(window, cx);
    }
}
