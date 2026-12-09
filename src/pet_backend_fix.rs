//! Official Hermes (v0.22 through v1.0.0, at least) draws pets on worker
//! threads that drop the request's profile scope. On a host serving more than
//! one profile (the brain's `lite-pet` makes a second one) the image backend's
//! credential reads there fail closed, and the error is swallowed into "no
//! credentials", so "Generate a pet" and new outfits fail while the status
//! check (on the request thread, which the dashboard socket scopes) still says
//! the backend is fine (NousResearch/hermes-agent#130450; the fix, #130466,
//! is not merged yet). Lite can't patch the backend itself: it spots the
//! symptom, asks once per run, and on a yes hands Hermes a brief to check and
//! fix its own install.

use gpui::{Context, Window};
use gpui_component::WindowExt;

use super::Desktop;
use crate::{
    i18n::{is_english, text as tr},
    pet::PET_PROFILE,
    settings::ChatTab,
};

/// The first official release with the fix; set once upstream ships it, so
/// newer backends are never asked about.
const FIXED_IN: Option<&str> = None;

/// What the failure looks like from Lite. Upstream rewrites any error naming
/// "auth" or "API key" to the "check your API key" sentence, which is how the
/// swallowed "No Codex/ChatGPT OAuth credentials" reaches us; the rest are the
/// raw forms. A genuinely bad key matches too: the brief has Hermes check that.
fn looks_unscoped(error: &str) -> bool {
    let error = error.to_lowercase();
    [
        "check your api key",
        "no codex/chatgpt oauth credentials",
        "profile-scoping bug",
        "no profile secret scope",
        "unscopedsecret",
    ]
    .iter()
    .any(|needle| error.contains(needle))
}

const BRIEF_ZH: &str = "\
Hermes Desktop Lite 的桌宠「生成新宠物」「换装」失败了，可能是你所在的 Hermes 后端缺少一个上游修复。请检查你自己的 Hermes 安装，需要的话修好它。

背景（上游 NousResearch/hermes-agent issue #130450，修复 PR #130466，截至 v1.0.0 还没合并，v0.22 到 v1.0.0 都有这个问题）：
网关服务多个 profile 时，读取凭据必须在 profile 作用域里进行。官方版画图时把每张图交给线程池的工作线程，工作线程不继承请求的上下文，没有 profile 作用域，读绘图服务凭据（比如 Codex 的 HERMES_CODEX_BASE_URL、OPENAI_BASE_URL）会抛 UnscopedSecretError；这个错误又被吞掉，变成「No Codex/ChatGPT OAuth credentials available」，Lite 上显示成「check your API key」。服务状态检查跑在请求线程上，不受影响，所以状态显示正常、真画图却失败。只有一个 profile 时不会触发。

检查：
1. 运行 `hermes --version`，找到 Install directory（安装目录）。
2. 关键：看 `agent/pet/generate/orchestrate.py` 里的 `_run_parallel`。如果还是 `pool.submit(fn, item)`，没有 `contextvars.copy_context().run`，就是缺修复。
3. 顺带：在安装目录里运行 `grep -n '_pet_method(\"pet\\.generate\\|_pet_method(\"pet\\.hatch' tui_gateway/methods_session.py`，看这三个装饰器（pet.generate.status、pet.generate、pet.hatch）是否带 `scoped=False`。
4. 如果第 2 步已经修好，就什么都不用改；那失败多半是凭据本身的问题，请看看 image_gen 配置的后端和它要用的凭据在 default profile 里是否齐全、有没有过期，把结果告诉我。

修复（和 PR #130466 的运行时改动一致，只改这两处）：
- agent/pet/generate/orchestrate.py（关键）：加上 `import contextvars`，把 `futures = [pool.submit(fn, item) for item in items]` 改成 `futures = [pool.submit(contextvars.copy_context().run, fn, item) for item in items]`。
- tui_gateway/methods_session.py：去掉那三个装饰器里的 `scoped=False`，其他参数（比如 fail_open）原样保留。
- 改完用 `python -m py_compile` 检查这两个文件。
- 安装目录是 git 仓库的话，先确认没有别的未提交改动，改完单独提交一次，提交信息注明来自上游 PR #130466，以后升级时能认出来；官方合并这个修复以后，升级时以官方代码为准。

改动要重启 Hermes 网关（后端服务）才生效，重启会打断这个会话和 Lite 的连接。所以先用两三句话告诉我：原来有没有这个问题、改了什么，再问我要不要现在重启。";

const BRIEF_EN: &str = "\
\"Generate a pet\" and new outfits for the Hermes Desktop Lite desktop pet are failing, probably because the Hermes backend you run in lacks an upstream fix. Please check your own Hermes install and fix it if needed.

Background (upstream NousResearch/hermes-agent issue #130450, fix in PR #130466, not merged as of v1.0.0; v0.22 through v1.0.0 are affected):
When the gateway serves more than one profile, credential reads must happen inside a profile scope. Official Hermes draws each image on a thread-pool worker that doesn't inherit the request's context, so it has no profile scope and reading the image backend's credentials (for Codex, HERMES_CODEX_BASE_URL or OPENAI_BASE_URL) raises UnscopedSecretError. That error is swallowed into \"No Codex/ChatGPT OAuth credentials available\", which Lite shows as \"check your API key\". The status check runs on the request thread and is unaffected, so the backend looks fine while real drawing fails. A single-profile host never hits this.

Check:
1. Run `hermes --version` and note the Install directory.
2. The key one: in `agent/pet/generate/orchestrate.py`, if `_run_parallel` still does `pool.submit(fn, item)` without `contextvars.copy_context().run`, the fix is missing.
3. Also: in that directory run `grep -n '_pet_method(\"pet\\.generate\\|_pet_method(\"pet\\.hatch' tui_gateway/methods_session.py` and see whether those three decorators (pet.generate.status, pet.generate, pet.hatch) carry `scoped=False`.
4. If step 2 is already fixed, change nothing: the failure is most likely the credentials themselves, so check that the backend image_gen is configured for and the credentials it needs are present and unexpired in the default profile, and tell me what you find.

Fix (the runtime part of PR #130466, these two places only):
- agent/pet/generate/orchestrate.py (the key one): add `import contextvars` and change `futures = [pool.submit(fn, item) for item in items]` to `futures = [pool.submit(contextvars.copy_context().run, fn, item) for item in items]`.
- tui_gateway/methods_session.py: remove `scoped=False` from those three decorators, keeping their other arguments (such as fail_open).
- Check both files with `python -m py_compile`.
- If the install directory is a git repository, make sure nothing else is uncommitted first, then commit this change on its own, naming upstream PR #130466 in the message so a later upgrade can recognise it; once upstream merges the fix, take upstream's code when upgrading.

The change takes effect only after the Hermes gateway (backend service) restarts, which cuts off this conversation and Lite's connection. So first tell me in two or three sentences whether the problem was there and what you changed, then ask me whether to restart now.";

impl Desktop {
    fn pet_hosts_profiles(&self) -> bool {
        self.profiles.entries.len() > 1 || self.pet.brain_home.path.is_some()
    }

    /// Backends at or past `FIXED_IN` don't have the bug; an unknown version
    /// still gets asked.
    fn pet_backend_has_fix(&self) -> bool {
        let version = self.gateway_version.as_deref().unwrap_or_default();
        FIXED_IN.is_some_and(|fixed| super::pet_adopt::backend_below(version, fixed) == Some(false))
    }

    /// A generation or outfit call failed with `error`.
    pub(super) fn pet_offer_backend_fix(&mut self, error: &str, cx: &mut Context<Self>) {
        if self.pet.backend_fix_asked
            || !looks_unscoped(error)
            || !self.pet_hosts_profiles()
            || self.pet_backend_has_fix()
        {
            return;
        }
        self.pet.backend_fix_asked = true;
        let handle = self.window_handle;
        let view = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let _ = handle.update(cx, |_, window, cx| {
                window.open_alert_dialog(cx, move |dialog, _, _| {
                    let view = view.clone();
                    dialog
                        .confirm()
                        .title(tr("Hermes 后端可能缺少一个画图修复"))
                        .description(tr("这个网关有多个 Profile，官方 Hermes（到 v1.0.0 为止）在这种情况下读不到绘图服务的 key，所以生成新宠物和换装会失败。要让 Hermes 自己检查并打上这个补丁吗？会新开一个会话，把检查方法和修复步骤交给它。"))
                        .cancel_text(tr("先不用"))
                        .ok_text(tr("让 Hermes 修复"))
                        .on_ok(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.pet_send_backend_fix(window, cx));
                            true
                        })
                });
            });
        })
        .detach();
    }

    /// The fix touches the Hermes install, not any profile's data: brief it
    /// in the default profile, beside the pet's files.
    fn pet_send_backend_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gateway.is_none() {
            return;
        }
        self.pet.generate.open = false;
        self.close_settings(window, cx);
        let mut tab = ChatTab::draft();
        tab.profile = PET_PROFILE.to_owned();
        let id = tab.id.clone();
        self.workspace_mut().tabs.push(tab);
        self.select_tab(&id, window, cx);
        let brief = if is_english() { BRIEF_EN } else { BRIEF_ZH };
        self.send_text(brief.to_owned(), Vec::new(), None, None, window, cx);
    }
}
