use super::super::pet_view::sprite_cell;
use super::*;

const CARE: [(&str, &str); 4] = [
    ("family.feed", "喂它"),
    ("family.play", "玩球"),
    ("family.share", "分零食"),
    ("family.nuzzle", "蹭蹭"),
];

pub(super) fn care_label(id: &str) -> Option<&'static str> {
    let label = match id {
        "family.play_all" => "大家一起玩球",
        "family.call" => "叫到身边",
        "family.welcome" => "重温初见",
        _ => CARE.iter().find(|(key, _)| *key == id)?.1,
    };
    Some(tr(label))
}

fn for_member<E: 'static, F>(
    cx: &Context<Desktop>,
    id: &str,
    action: F,
) -> impl Fn(&E, &mut gpui::Window, &mut gpui::App) + 'static + use<E, F>
where
    F: Fn(&mut Desktop, &E, &mut gpui::Window, &mut Context<Desktop>) + 'static,
{
    let id = id.to_owned();
    let weak = cx.weak_entity();
    move |event, window, cx| {
        let _ = weak.update(cx, |this, cx| {
            this.with_member(&id, |this| action(this, event, window, cx))
        });
    }
}

pub(super) enum ManualTarget {
    Solo,
    Member(String),
    Everyone,
}

impl ManualTarget {
    pub(super) fn member(&self) -> Option<&str> {
        match self {
            Self::Member(id) => Some(id),
            _ => None,
        }
    }

    pub(super) fn listener<E: 'static, F>(
        self,
        cx: &Context<Desktop>,
        action: F,
    ) -> impl Fn(&E, &mut gpui::Window, &mut gpui::App) + 'static + use<E, F>
    where
        F: Fn(&mut Desktop, &E, &mut gpui::Window, &mut Context<Desktop>) + 'static,
    {
        let weak = cx.weak_entity();
        move |event, window, cx| {
            let _ = weak.update(cx, |this, cx| match &self {
                Self::Member(id) => {
                    this.with_member(id, |this| {
                        if this.pet_family().is_some_and(|f| f.living() && !f.sheltered) {
                            action(this, event, window, cx);
                        }
                    });
                }
                Self::Everyone if this.visible_members().len() < 2 => {}
                _ => action(this, event, window, cx),
            });
        }
    }
}

impl Desktop {
    pub(super) fn inspected_companion(&self) -> Option<&crate::pet_family::Family> {
        let members = self.pet_members();
        members
            .iter()
            .find(|f| f.id == self.pet.cast.inspected)
            .or_else(|| members.first())
    }

    pub(super) fn manual_target(&self, name: &str) -> Option<ManualTarget> {
        if !self.pet_action_available(name) {
            return None;
        }
        if name == "family.play_all" {
            return Some(ManualTarget::Everyone);
        }
        if !self.pet_action_needs_companion(name) {
            return Some(ManualTarget::Solo);
        }
        let member = self.inspected_companion().filter(|f| f.living() && !f.sheltered)?;
        Some(ManualTarget::Member(member.id.clone()))
    }

    pub(super) fn pet_household_card(
        &self,
        partner_routines: Vec<AnyElement>,
        partner_poses: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::pet_family::Stage;
        let members = self.pet_members();
        let f = self.inspected_companion()?;
        let home = self.pet.member_home(&f.id);
        let en = is_english();
        let t = move |zh: &'static str, en_text: &'static str| if en { en_text } else { zh };
        if f.stage == Stage::Waiting && !self.settings.display.pet.brain.evolve {
            return None;
        }
        let mut group = card(t("她的小伙伴", "Her companion"), None);
        if members.len() > 1 {
            let mut tabs = div().flex().flex_wrap().gap_2();
            for (i, m) in members.iter().enumerate() {
                let id = m.id.clone();
                let name = m
                    .wish
                    .as_ref()
                    .map_or_else(|| t("新伙伴", "New companion").to_owned(), |w| w.name.clone());
                let name = if m.living() {
                    format!(
                        "{} · {}",
                        name,
                        if m.sheltered {
                            t("在窝里", "at home")
                        } else {
                            t("在身边", "out")
                        }
                    )
                } else {
                    name
                };
                tabs = tabs.child(chip(("household-member", i), name, id == f.id).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.pet.cast.inspected = id.clone();
                        cx.notify();
                    },
                )));
            }
            group = group.child(tabs);
            let all: Vec<_> = members.iter().filter(|m| m.living()).map(|m| m.id.clone()).collect();
            if all.len() > 1 {
                let visible = self.visible_members();
                let mut controls = div().flex().gap_2().child(
                    control("family-all-out", t("都叫出来", "Call everyone"))
                        .on_click(cx.listener(move |this, _, _, cx| this.pet_set_outside(&all, cx))),
                );
                if f.living() {
                    let one = f.id.clone();
                    controls = controls.child(control("family-only-out", t("只叫它出来", "Only this one")).on_click(
                        cx.listener(move |this, _, _, cx| this.pet_set_outside(std::slice::from_ref(&one), cx)),
                    ));
                }
                if visible.len() > 1 {
                    controls = controls.child(control("family-all-play", tr("大家一起玩球")).on_click(cx.listener(
                        |this, _, window, cx| this.pet_show_performance("family.play_all", tr("大家一起玩球"), window, cx),
                    )));
                }
                group = group.child(controls);
            }
        }
        if members.iter().any(|m| m.living()) {
            let enabled = !self.settings.display.pet.souls[&self.pet_slug()].pause_adoptions;
            group = group.child(
                div()
                    .py_2()
                    .flex()
                    .justify_between()
                    .child(t("允许她再养小伙伴", "Let her adopt again"))
                    .child(
                        Switch::new("allow-more-companions")
                            .small()
                            .checked(enabled)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.pet_soul().pause_adoptions = !*on;
                                if !*on {
                                    this.pet_soul().adoption_ticket = None;
                                }
                                this.persist(cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        let Some(wish) = f.wish.as_ref() else {
            return Some(
                group
                    .child(
                        div()
                            .py_2()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(t("允许她自己养小伙伴", "Let her raise a companion"))
                            .child(
                                Switch::new("buddy-adoption")
                                    .small()
                                    .checked(f.stage != Stage::Deferred)
                                    .on_click(for_member(cx, &f.id, |this, on: &bool, _, cx| {
                                        if *on {
                                            this.family_revisit(cx);
                                        } else {
                                            this.pet_family_mut().enter(Stage::Deferred);
                                            this.household_retry();
                                            this.persist(cx);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        };
        let status = match f.stage {
            Stage::Deferred => t("先搁一搁", "On hold"),
            Stage::Sketching => t("在画心中的模样", "Drawing the two looks"),
            Stage::Choosing => t("你更喜欢哪只？", "Which do you like?"),
            Stage::Preparing => t("准备见面", "Getting ready to meet"),
            Stage::Young => t("幼年", "Young"),
            Stage::Growing => t("正在长大", "Growing up"),
            Stage::Adult => t("已长成", "Grown"),
            _ => return None,
        };
        group = group.child(
            div()
                .py_2()
                .child(format!("{} · {} · {}", wish.name, wish.species, status)),
        );
        let note = if f.living() {
            let owner = if f.trust_owner >= wish.temperament.warm_after() {
                t("会主动找她", "seeks her out")
            } else {
                t("正在熟悉她", "getting to know her")
            };
            let person = if f.trust_person >= wish.temperament.warm_after() {
                t("喜欢你摸它", "likes your pats")
            } else {
                t("对你还有些好奇", "curious about you")
            };
            format!("{owner} · {person}")
        } else {
            wish.reason.clone()
        };
        group = group.child(div().text_size(px(12.)).text_color(ink(MUTED)).child(note));
        let mut choices = div().py_2().flex().flex_wrap().gap_2();
        if let Some(error) = home.and_then(|h| h.error.as_ref()) {
            group = group.child(div().text_size(px(12.)).text_color(ink(MUTED)).child(error.clone()));
            choices = choices.child(control("buddy-retry", t("重试", "Retry")).on_click(for_member(
                cx,
                &f.id,
                |this, _, _, cx| {
                    this.household_retry();
                    cx.notify();
                },
            )));
        } else if let Some(asset) = f.missing() {
            let waiting = f.requires_slot()
                && self.settings.display.pet.brain.evolutions_left(
                    self.settings.display.pet.souls[&self.pet_slug()]
                        .evolution_slots_used(chrono::Utc::now().timestamp())
                        .saturating_sub(usize::from(f.reserved)),
                ) == Some(0);
            let line = if waiting {
                t("等待下一个进化名额", "Waiting for an evolution slot").to_owned()
            } else if f.lesson.is_some() {
                t("正在学新本领", "Learning a new trick").to_owned()
            } else {
                format_text!(
                    "本轮已完成 {} 张",
                    "{} drawings ready in this batch",
                    f.drawings
                        .iter()
                        .filter(|a| a.split('-').next() == asset.split('-').next())
                        .count()
                )
            };
            group = group.child(div().text_size(px(12.)).text_color(ink(MUTED)).child(line));
        }
        if f.stage == Stage::Choosing {
            for i in 0..2 {
                let mut candidate = div()
                    .id(("buddy-look", i))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .items_center();
                if let Some(art) = home.and_then(|h| h.art.get(&format!("look-{i}"))) {
                    candidate = candidate.child(sprite_cell(&art.sprite, 0, 0, 72., 72.));
                }
                choices = choices.child(
                    candidate
                        .child(if i == wish.preferred {
                            t("她偏爱的模样", "Her favorite")
                        } else {
                            t("另一个模样", "Other look")
                        })
                        .on_click(for_member(cx, &f.id, move |this, _, _, cx| {
                            this.pet_family_mut().choose(i);
                            this.persist(cx);
                            cx.notify();
                        })),
                );
            }
            choices = choices.child(
                control("buddy-let-choose", t("你来挑", "You decide")).on_click(for_member(
                    cx,
                    &f.id,
                    |this, _, _, cx| {
                        let f = this.pet_family_mut();
                        f.choose(f.wish.as_ref().map_or(0, |w| w.preferred));
                        this.persist(cx);
                        cx.notify();
                    },
                )),
            );
        }
        if f.living() {
            let sheltered = f.sheltered;
            choices = choices.child(
                control(
                    "buddy-home",
                    if sheltered {
                        t("叫出来", "Call over")
                    } else {
                        t("回窝休息", "Rest at home")
                    },
                )
                .on_click(for_member(cx, &f.id, |this, _, _, cx| {
                    let f = this.pet_family_mut();
                    f.sheltered = !f.sheltered;
                    this.persist(cx);
                    this.pet_repaint(cx);
                    cx.notify();
                })),
            );
            if !f.sheltered {
                choices = choices
                    .child(control("buddy-recall", t("叫到身边", "Call over")).on_click(for_member(
                        cx,
                        &f.id,
                        move |this, _, window, cx| {
                            this.pet_show_performance("family.call", t("叫到身边", "Call over"), window, cx)
                        },
                    )))
                    .child(
                        control("buddy-welcome", t("重温初见", "Meet again")).on_click(for_member(
                            cx,
                            &f.id,
                            move |this, _, window, cx| {
                                this.pet_show_performance("family.welcome", t("重温初见", "Meet again"), window, cx);
                            },
                        )),
                    );
            }
            group = group.child(choices);
            choices = div().py_2().flex().flex_wrap().gap_2();
            for (index, (activity, label)) in CARE.into_iter().enumerate() {
                let label = tr(label);
                if f.sheltered {
                    choices = choices.child(companion_required_chip(("buddy-care", index), label));
                    continue;
                }
                choices = choices.child(chip(("buddy-care", index), label, false).on_click(for_member(
                    cx,
                    &f.id,
                    move |this, _, window, cx| {
                        this.pet_show_performance(activity, label, window, cx);
                    },
                )));
            }
            let title = if en {
                format!("With {}", wish.name)
            } else {
                format!("和{}互动", wish.name)
            };
            group = group.child(div().pt_2().text_size(px(12.)).text_color(ink(MUTED)).child(title));
            group = group.child(choices.children(partner_routines));
            if !partner_poses.is_empty() {
                group = group
                    .child(
                        div()
                            .pt_2()
                            .text_size(px(12.))
                            .text_color(ink(MUTED))
                            .child(tr("互动姿势")),
                    )
                    .child(div().py_2().flex().flex_wrap().gap_2().children(partner_poses));
            }
            return Some(group.into_any_element());
        } else if matches!(f.stage, Stage::Choosing | Stage::Sketching | Stage::Deferred) {
            choices = choices.child(
                control(
                    "buddy-later",
                    if f.stage == Stage::Deferred {
                        t("再聊聊", "Revisit")
                    } else {
                        t("先别养", "Not now")
                    },
                )
                .on_click(for_member(cx, &f.id, |this, _, _, cx| {
                    if this.pet_family().is_some_and(|f| f.stage == Stage::Deferred) {
                        this.family_revisit(cx);
                    } else {
                        this.pet_family_mut().enter(Stage::Deferred);
                        this.household_retry();
                        this.persist(cx);
                        cx.notify();
                    }
                })),
            );
        }
        Some(group.child(choices).into_any_element())
    }
}
