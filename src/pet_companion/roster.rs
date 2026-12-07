//! Route local family members by their stable art ticket, including asynchronous window and drawing callbacks.
use super::super::pet_controller::PetRuntime;
use super::*;
use crate::pet_behavior::Interaction;
use crate::pet_family::CareCommand;
use std::collections::VecDeque;

#[derive(Default)]
pub(in super::super) struct Cast {
    pub owner: String,
    pub current: String,
    parked: HashMap<String, (Household, BuddySurface)>,
    pub job: Option<(String, Option<String>)>,
    last_job: String,
    pub inspected: String,
    pub last_partner: String,
    pub care: VecDeque<(Vec<String>, Interaction)>,
}

impl PetRuntime {
    fn select_member(&mut self, id: &str) {
        if self.cast.current == id {
            return;
        }
        let (home, surface) = self.cast.parked.remove(id).unwrap_or_default();
        let prior = std::mem::replace(&mut self.cast.current, id.to_owned());
        let old = (
            std::mem::replace(&mut self.household, home),
            std::mem::replace(&mut self.buddy_surface, surface),
        );
        if !prior.is_empty() {
            self.cast.parked.insert(prior, old);
        }
    }
    pub(in super::super) fn member_surface(&self, id: &str) -> Option<&BuddySurface> {
        if self.cast.current == id {
            Some(&self.buddy_surface)
        } else {
            self.cast.parked.get(id).map(|a| &a.1)
        }
    }
    pub(in super::super) fn member_home(&self, id: &str) -> Option<&Household> {
        if self.cast.current == id {
            Some(&self.household)
        } else {
            self.cast.parked.get(id).map(|v| &v.0)
        }
    }
}

impl Desktop {
    pub(in super::super) fn pet_window_handles(&self) -> Vec<isize> {
        self.pet
            .view
            .overlay
            .as_ref()
            .and_then(|o| o.hwnd)
            .into_iter()
            .chain(std::iter::once(self.pet.buddy_surface.hwnd()))
            .chain(self.pet.cast.parked.values().map(|v| v.1.hwnd()))
            .filter(|h| *h != 0)
            .collect()
    }

    pub(in super::super) fn pet_members(&self) -> &[Family] {
        self.settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .map_or(&[], |s| &s.companions)
    }
    pub(in super::super) fn pet_family(&self) -> Option<&Family> {
        self.pet_members().iter().find(|f| f.id == self.pet.cast.current)
    }
    pub(in super::super) fn pet_family_mut(&mut self) -> &mut Family {
        let id = self.pet.cast.current.clone();
        self.pet_soul()
            .companions
            .iter_mut()
            .find(|f| f.id == id)
            .expect("routed household member")
    }
    pub(in super::super) fn with_member<R>(&mut self, id: &str, work: impl FnOnce(&mut Self) -> R) -> Option<R> {
        if !self.pet_members().iter().any(|f| f.id == id) {
            return None;
        }
        let prior = self.pet.cast.current.clone();
        self.pet.select_member(id);
        let result = work(self);
        self.pet.select_member(&prior);
        Some(result)
    }
    pub(in super::super) fn visible_members(&self) -> Vec<String> {
        self.pet_members()
            .iter()
            .filter(|f| f.living() && !f.sheltered)
            .map(|f| f.id.clone())
            .collect()
    }
    pub(in super::super) fn pet_bind_partner(&mut self) {
        let visible = self.visible_members();
        let id = self
            .pet_routine_member()
            .filter(|id| visible.iter().any(|v| v == id))
            .or_else(|| visible.iter().find(|id| **id == self.pet.cast.current).cloned())
            .or_else(|| visible.into_iter().next())
            .or_else(|| self.pet_members().first().map(|f| f.id.clone()));
        if let Some(id) = id {
            self.pet.select_member(&id);
        }
    }
    pub(in super::super) fn pet_close_companions(&mut self, cx: &mut Context<Self>) {
        self.pet_close_buddy(cx);
        let current = self.pet.cast.current.clone();
        for id in self.pet.cast.parked.keys().cloned().collect::<Vec<_>>() {
            self.pet.select_member(&id);
            self.pet_close_buddy(cx);
        }
        self.pet.select_member(&current);
    }
    pub(in super::super) fn pet_step_companions(&mut self, now: Instant, scale: f32, cx: &mut Context<Self>) -> bool {
        let ids: Vec<_> = self
            .pet_members()
            .iter()
            .filter(|f| f.living())
            .map(|f| f.id.clone())
            .collect();
        let mut moving = false;
        for id in ids {
            self.with_member(&id, |this| {
                this.pet.household.display_scale = scale;
                this.pet_step_buddy(now, cx);
                moving |= this.pet.buddy_surface.moving;
            });
        }
        moving
    }
    pub(in super::super) fn pet_household_beat(&mut self, cx: &mut Context<Self>) {
        if !self.pet_visible() || !self.pet_share_ready() {
            return;
        }
        let owner = self.pet_slug();
        if self.pet.cast.owner != owner {
            self.pet_close_companions(cx);
            self.pet.cast = Cast {
                owner,
                ..Default::default()
            };
            self.pet.household = Household::default();
        }
        let soul = self.pet_soul();
        if soul.companions.is_empty() {
            soul.companions.push(Family::default());
        }
        let mut assigned = false;
        for f in &mut soul.companions {
            if f.id.is_empty() {
                f.id = uuid::Uuid::new_v4().simple().to_string();
                assigned = true;
            }
        }
        if assigned {
            self.schedule_save(cx);
        }
        self.pet_bind_partner();
        let ids: Vec<_> = self.pet_members().iter().map(|f| f.id.clone()).collect();
        self.pet_dispatch_family_care();
        for id in ids {
            self.with_member(&id, |this| this.pet_member_beat(cx));
        }
        self.pet_consider_adoption(cx);
        self.pet_dispatch_family_care();
        self.pet_bind_partner();
    }

    fn pet_consider_adoption(&mut self, cx: &mut Context<Self>) {
        if !self.settings.display.pet.brain.enabled || !self.settings.display.pet.brain.evolve {
            return;
        }
        let s = self.pet_soul();
        if s.pause_adoptions || !s.companions.iter().all(|f| f.living()) {
            return;
        }
        let elapsed = s.companions.first().map_or(0, |f| f.active_secs);
        if s.adoption_ticket.is_none() {
            s.adoption_ticket = Some(uuid::Uuid::new_v4().simple().to_string());
            self.schedule_save(cx);
        }
        let s = self.pet_soul();
        if elapsed < s.next_adoption || !s.companions.iter().any(|f| f.stage == Stage::Adult) {
            return;
        }
        s.next_adoption = elapsed + 6 * 3600;
        self.pet_brain_note(
            crate::i18n::format_text!(
                "想想你的小家庭吧。如果你自己想再养一只小动物，就用领养票（care=adopt）带上你的心愿；也可以就和现在的家人好好过。",
                "Consider your household. If you personally want to raise another animal, use the adoption ticket with care=adopt and your own wish. You can also just enjoy the family you already have."
            ),
            true,
        );
        self.schedule_save(cx);
    }

    pub(in super::super) fn pet_household_request(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pet.cast.job.is_some() {
            return false;
        }
        let mut ids: Vec<_> = self
            .pet_members()
            .iter()
            .filter(|f| f.stage == Stage::Wishing || f.missing().is_some())
            .map(|f| f.id.clone())
            .collect();
        if let Some(i) = ids.iter().position(|id| id == &self.pet.cast.last_job) {
            let n = ids.len();
            ids.rotate_left((i + 1) % n);
        }
        for id in ids {
            if self.with_member(&id, |this| this.pet_member_request(cx)) == Some(true) {
                self.pet.cast.last_job = id;
                return true;
            }
        }
        false
    }

    pub(in super::super) fn pet_family_brief(&self) -> Option<String> {
        let soul = self.settings.display.pet.souls.get(&self.pet_slug())?;
        if soul.companions.is_empty() {
            return None;
        }
        let members: Vec<_>=soul.companions.iter().map(|f|serde_json::json!({"id":f.id,"name":f.wish.as_ref().map(|w|&w.name),"species":f.wish.as_ref().map(|w|&w.species),"stage":f.stage,"outside":f.living()&&!f.sheltered})).collect();
        let members = serde_json::Value::Array(members);
        let ticket = soul
            .adoption_ticket
            .as_deref()
            .filter(|_| !soul.pause_adoptions && soul.companions.iter().all(|f| f.living()));
        Some(if crate::i18n::is_english() {
            format!(
                "\nLocal household: {members}. Adoption ticket: {}. For another animal use companion:{{ticket:<adoption ticket>,care:adopt,wish:{{name,species,reason,looks:[two distinct looks],preferred:0,temperament:curious}}}}. For care or an emote with a specific partner, companion.ticket is the specific member ID. To choose exactly who is outside use care:show and members:[IDs] (empty means everyone rests). For a group game use care:play and members:[the participating visible IDs]. Never copy these local IDs into shared behaviors or rules.",
                ticket.unwrap_or("unavailable")
            )
        } else {
            format!(
                "\n这台设备上的家庭成员：{members}。领养票：{}。想再养一只时用 companion:{{ticket:<领养票>,care:adopt,wish:{{name,species,reason,looks:[两种明显不同的样子],preferred:0,temperament:curious}}}}。照顾某个成员或和它一起做动作时，companion.ticket 填它的成员 ID。要指定谁出来，用 care:show 和 members:[ID 列表]（空列表表示大家都休息）。一起玩游戏用 care:play 和 members:[参加的、在外面的成员 ID]。这些本地 ID 不要写进共享的玩法或习惯里。",
                ticket.unwrap_or("暂无")
            )
        })
    }

    pub(in super::super) fn pet_household_answer(&mut self, answer: Option<&Answer>, cx: &mut Context<Self>) {
        let Some(a) = answer else { return };
        if a.care == Some(CareCommand::Adopt) {
            let Some(wish) = a.wish.as_ref().filter(|w| w.valid()) else {
                return;
            };
            let brain = &self.settings.display.pet.brain;
            if !brain.enabled || !brain.evolve {
                return;
            }
            let s = self.pet_soul();
            if s.pause_adoptions
                || s.adoption_ticket.as_deref() != Some(a.ticket.as_str())
                || !s.companions.iter().all(|f| f.living())
            {
                return;
            }
            s.adoption_ticket = None;
            s.next_adoption = s.companions.first().map_or(0, |f| f.active_secs) + 6 * 3600;
            let id = uuid::Uuid::new_v4().simple().to_string();
            s.companions.push(Family {
                id: id.clone(),
                ..Default::default()
            });
            self.with_member(&id, |this| this.pet_accept_wish(wish.clone(), cx));
            self.pet_brain_note(
                {
                    let name = &wish.name;
                    crate::i18n::format_text!("你的新伙伴{name}的本地成员 ID 是 {id}。", "Your new companion {name} now has local member ID {id}.")
                },
                false,
            );
            self.pet.cast.inspected = id;
            self.persist(cx);
            return;
        }
        if !self.pet_members().iter().any(|f| f.id == a.ticket) {
            return;
        }
        if a.care == Some(CareCommand::Show) {
            if let Some(ids) = &a.members {
                self.pet_set_outside(ids, cx);
            }
        } else if a.care == Some(CareCommand::Play) && a.members.is_some() {
            self.queue_member_care(a.members.clone().unwrap_or_default(), Interaction::Play);
        } else {
            self.with_member(&a.ticket, |this| this.pet_member_answer(Some(a), cx));
        }
    }

    pub(in super::super) fn pet_set_outside(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if !ids
            .iter()
            .all(|id| self.pet_members().iter().any(|f| &f.id == id && f.living()))
        {
            return;
        }
        for f in self.pet_soul().companions.iter_mut().filter(|f| f.living()) {
            f.sheltered = !ids.contains(&f.id);
        }
        self.pet_bind_partner();
        self.persist(cx);
        self.pet_repaint(cx);
        cx.notify();
    }
    pub(in super::super) fn queue_member_care(&mut self, mut ids: Vec<String>, action: Interaction) {
        let visible = self.visible_members();
        if ids.is_empty() || !ids.iter().all(|id| visible.contains(id)) {
            return;
        }
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        if !self.pet.cast.care.contains(&(ids.clone(), action)) {
            self.pet.cast.care.push_back((ids, action));
        }
        self.pet_dispatch_family_care();
    }
    fn pet_dispatch_family_care(&mut self) {
        while let Some((ids, activity)) = self.pet.cast.care.front().cloned() {
            if !ids.iter().all(|id| self.visible_members().contains(id)) {
                self.pet.cast.care.pop_front();
                continue;
            }
            if self.with_member(&ids[0], |this| this.pet_begin_group(activity, &ids)) != Some(true) {
                return;
            }
            self.pet.cast.care.pop_front();
            break;
        }
    }
}
