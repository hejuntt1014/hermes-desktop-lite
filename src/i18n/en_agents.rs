//! English copy for agents, Bot Chat and group chats. Falls through from
//! `en_pet::translate`.

pub(super) fn translate(source: &str) -> &str {
    match source {
        "屏幕" => "Screen",
        "查看屏幕" => "View screen",
        "自动打开屏幕" => "Auto-open Screen",
        "仅观看" => "View only",
        "接管屏幕" => "Take control",
        "你正在控制" => "You’re in control",
        "交还给智能体" => "Hand back to agent",
        "其他用户已接管屏幕" => "Another viewer took control",
        "其他用户已接管屏幕，正在重新连接…" => "Another viewer took control. Reconnecting…",
        "启动" => "Start",
        "正在启动…" => "Starting…",
        "已停止" => "Stopped",
        "用户正在控制，预览已暂停" => "User in control · Preview paused",
        "运行中 · 智能体控制" => "Running · Agent in control",
        "未安装桌面运行环境" => "Desktop runtime missing",
        "安装桌面运行环境" => "Install desktop runtime",
        "将在网关主机上运行以下命令，可能需要 sudo 密码。" => {
            "The gateway host will run this command and may ask for its sudo password."
        }
        "请在网关上手动安装桌面运行环境。" => "Install the desktop runtime manually on the gateway.",
        "安装日志" => "Installation log",
        "已取消安装" => "Installation cancelled",
        "安装失败，请查看安装日志。" => "Installation failed. Check the installation log.",
        "sudo 密码" => "sudo password",
        "请输入网关主机的 sudo 密码以继续安装。密码将发送到该网关。" => {
            "Enter the gateway host’s sudo password to continue. It will be sent to this gateway."
        }
        "继续安装" => "Continue installation",
        "等待队友回复" => "Waiting on teammates",
        "已接收" => "Picked up",
        "结果未知" => "Outcome unknown",
        "忽略通知" => "Dismiss notice",
        "无法刷新，显示的是上次的状态。" => "Couldn’t refresh. Showing the last known status.",
        "队友可能已经执行了请求。请先打开聊天查看，避免重复发送。" => {
            "The teammate may have already acted. Check their chat before asking again."
        }
        "模型服务商拒绝了访问请求" => "Model provider denied access",
        "模型服务额度已用完" => "Provider quota exhausted",
        "模型服务请求过于频繁" => "Provider rate limit reached",
        "无法连接模型服务" => "Model provider unreachable",
        "尚未配置模型" => "No model configured",
        "模型不可用" => "Model unavailable",
        "上下文已满" => "Context full",
        "无法读取队友的模型凭据" => "Couldn’t read the teammate’s model credentials",
        "队友已离线" => "Teammate offline",
        "队友未及时接收" => "Teammate didn’t pick it up in time",
        "投递超时" => "Delivery timed out",
        "智能体已被阻止" => "Agent blocked",
        "未知错误" => "Unknown error",
        "管理成员" => "Manage members",
        "保存成员" => "Save members",
        "请等群聊空闲后再修改成员" => "Wait until the group is idle to change members",
        "回复" => "Reply",
        "取消回复" => "Cancel reply",
        "你" => "You",
        "附件不能为空，每个最多 15 MB，合计最多 25 MB" => {
            "Use non-empty files up to 15 MB each and 25 MB in total"
        }
        "群聊一次最多发送 8 个附件" => "Send up to 8 attachments at a time in a group",
        "群聊概览" => "Group overview",
        "空闲" => "Idle",
        "共享图片" => "Shared images",
        "共享文件" => "Shared files",
        "共享链接" => "Shared links",
        "尚未设置用途" => "No purpose set",
        "待处理事项" => "Pending decisions",
        "等待批准" => "Awaiting approval",
        "调整群聊概览宽度，双击恢复默认" => {
            "Resize group overview, double-click to reset"
        }
        "已停滞" => "Stalled",
        "暂时不可用" => "Unavailable",
        "正在停止" => "Stopping",
        "任务统计" => "Task totals",
        "定时消息投递地址" => "Scheduled delivery address",
        "复制投递地址" => "Copy delivery address",
        "丢弃任务" => "Discard task",
        "确认丢弃" => "Confirm discard",
        "无法核实具体操作" => "Operation unavailable for review",
        "消息尚未确认，重试会使用同一条消息" => {
            "Delivery unconfirmed. Retry uses the same message ID."
        }
        "无法保存群聊草稿" => "Could not save the group draft",
        "粘贴文件" => "Paste files",
        "剪贴板中没有文件路径" => "No file paths on the clipboard",
        "智能体" => "Agents",
        "智能体和群聊" => "Agents and groups",
        "管理智能体和群聊" => "Manage agents and groups",
        "搜索智能体和群聊" => "Search agents and groups",
        "筛选智能体和群聊" => "Filter agents and groups",
        "没有匹配的结果" => "No matches",
        "类型" => "Type",
        "全部类型" => "All types",
        "活跃度" => "Activity",
        "不限时间" => "Any time",
        "当前活跃" => "Active now",
        "近 7 天活跃" => "Active in the last 7 days",
        "近 7 天未活跃" => "Inactive for 7 days",
        "清除筛选" => "Clear filters",
        "智能体操作" => "Agent actions",
        "移到分组" => "Move to section",
        "未分组" => "Unassigned",
        "新建分组" => "New section",
        "管理分组" => "Manage section",
        "重命名分组" => "Rename section",
        "分组名称" => "Section name",
        "上移" => "Move up",
        "下移" => "Move down",
        "删除分组" => "Delete section",
        "只删除分组，保留其中的智能体。" => "The agents will stay on the list without a section.",
        "智能体列表保存失败，请刷新后重试" => "Couldn’t save the roster. Refresh and try again.",
        "复制智能体" => "Duplicate agent",
        "无法读取原智能体的头像" => "Could not read the original agent’s avatar",
        "没有可用的副本名称" => "No available name for the copy",
        "配置档案操作" => "Profile actions",
        "无效的配置档案名称" => "Invalid profile name",
        "重命名配置档案" => "Rename profile",
        "删除配置档案" => "Delete profile",
        "导入配置档案" => "Import profile",
        "显示名称" => "Display name",
        "默认配置档案只能修改显示名称，标识仍为 default。" => {
            "Only the display name can change. The default profile keeps its ID, default."
        }
        "请输入显示名称" => "Enter a display name",
        "请输入要删除的配置档案名称" => "Enter the name of the profile to delete",
        "导出到网关" => "Export to gateway",
        "下载配置档案…" => "Download profile…",
        "已导出到网关" => "Exported to gateway",
        "网关未返回配置档案压缩包" => "The gateway did not return a profile archive",
        "请检查网关上的压缩包路径，并使用未被占用的档案名称。" => {
            "Check the archive path on the gateway and choose an unused profile name."
        }
        "配置档案已下载" => "Profile downloaded",
        "复制压缩包路径" => "Copy archive path",
        "请输入网关上的压缩包路径" => "Enter the archive path on the gateway",
        "网关上的 .tar.gz 文件路径" => "Path to a .tar.gz file on the gateway",
        "请选择可信的压缩包，路径必须在网关所在的机器上。" => {
            "Use a trusted archive on the machine running the gateway."
        }
        "档案名称（留空则使用压缩包中的名称）" => "Profile name (leave blank to use the archived name)",
        "网关未确认配置档案操作" => "The gateway did not confirm the profile operation",
        "当前网关不支持此操作" => "This gateway does not support this action",
        "配置档案正在使用中，请稍后重试" => "Profile in use. Try again later.",
        "请等 SOUL.md 加载完成并保存修改后再试。" => {
            "Wait for SOUL.md to load and save any changes first."
        }
        "正在处理…" => "Working…",
        "新建智能体" => "New agent",
        "编辑智能体" => "Edit agent",
        "正在读取智能体设置…" => "Loading agent settings…",
        "智能体资料" => "Agent details",
        "提供商" => "Provider",
        "默认模型" => "Default model",
        "请同时填写提供商和默认模型" => "Enter both a provider and a default model",
        "搜索技能" => "Search skills",
        "没有匹配的技能" => "No matching skills",
        "工具集" => "Toolsets",
        "全选或全不选会恢复网关的默认工具集。" => {
            "Selecting all or none restores the gateway’s default toolsets."
        }
        "MCP 服务器" => "MCP servers",
        "新建群聊" => "New group",
        "创建群聊" => "Create group",
        "群聊" => "Groups",
        "已隐藏" => "Hidden",
        "点名成员" => "Members",
        "所有成员" => "Everyone",
        "所有智能体都已隐藏" => "All agents are hidden",
        "智能体读取失败" => "Couldn't load agents",
        "正在读取智能体…" => "Loading agents…",
        "还没有智能体，点 + 新建一个" => "No agents yet. Press + to make one",
        "选择一个智能体或群聊" => "Pick an agent or a group",
        "正在读取群聊…" => "Loading the group…",
        "正在检查群聊…" => "Checking groups…",
        "这个网关不支持群聊" => "This gateway doesn't support groups",
        "还没有群聊" => "No groups yet",
        "还没有群聊，点 + 拉几个智能体进来" => {
            "No groups yet. Click + to bring some agents together"
        }
        "打开 Bot Chat" => "Open Bot Chat",
        "正在打开…" => "Opening…",
        "正在工作" => "Working",
        "换头像" => "Change picture",
        "设置头像" => "Set picture",
        "移除头像" => "Remove picture",
        "取消隐藏" => "Unhide",
        "已隐藏：不在列表里显示，但照常工作，也能被 @ 到，群聊不受影响。" => {
            "Hidden: it stays out of the lists, but keeps working, can still be @-tagged and stays in its groups."
        }
        "Bot Chat 最近一条" => "Latest in Bot Chat",
        "例行任务" => "Routines",
        "已暂停" => "Paused",
        "正在读取例行任务…" => "Loading routines…",
        "还没有例行任务。可以让它定时做事，比如每天早上汇总一次。" => {
            "No routines yet. An agent can do things on a schedule, like a summary every morning."
        }
        "管理例行任务" => "Manage routines",
        "档案名" => "Profile name",
        "显示名" => "Display name",
        "介绍" => "About",
        "颜色" => "Colour",
        "英文小写，例如 research" => "Lowercase letters, e.g. research",
        "显示名，例如 研究助理" => "Display name, e.g. Research Buddy",
        "它负责什么（可选）" => "What it does (optional)",
        "复制默认档案的模型、技能和设置" => {
            "Copy the default profile's model, skills and settings"
        }
        "每个智能体是网关上的一个独立档案，有自己的记忆和 Bot Chat。" => {
            "Each agent is its own profile on the gateway, with its own memory and Bot Chat."
        }
        "创建" => "Create",
        "名字只能用英文小写字母、数字、- 和 _，并以字母或数字开头" => {
            "Use lowercase letters, digits, - and _, starting with a letter or digit"
        }
        "已经有同名的档案了" => "A profile with that name already exists",
        "请选择 PNG、JPEG 或 WebP 图片" => "Pick a PNG, JPEG or WebP picture",
        "头像不能超过 2 MB" => "The picture can't be over 2 MB",
        "网关没有返回新会话" => "The gateway didn't return a new session",
        "未收到网关确认" => "No reply from the gateway",
        "Bot Chat 不会重开新会话，正在压缩上下文…" => {
            "Bot Chat doesn't start over, so I'm compacting it instead…"
        }
        "Bot Chat 不会重开新会话，连上后可以用 /compact 压缩上下文" => {
            "Bot Chat doesn't start over. Once connected, use /compact to compact it"
        }
        "名字" => "Name",
        "群聊名字" => "Group name",
        "成员" => "Members",
        "群聊需要 2 到 6 个成员" => "A group needs 2 to 6 members",
        "这个网关没有可以入群的档案" => {
            "This gateway has no profiles that can join a group"
        }
        "网关的群聊服务没有运行，暂时不能建群" => {
            "The gateway's group service isn't running, so groups can't be made yet"
        }
        "网关的群聊服务没有运行，成员暂时不会回复" => {
            "The gateway's group service isn't running, so members won't reply for now"
        }
        "发消息，用 @ 点名某个成员，@all 叫所有人" => {
            "Message the group; @ one member, or @all for everyone"
        }
        "还没有消息。发一句话，用 @ 点名某个成员，或者 @all 叫所有人。" => {
            "No messages yet. Say something, @ one member, or @all for everyone."
        }
        "发送" => "Send",
        "发送中" => "Sending",
        "停止回复" => "Stop replies",
        "改名" => "Rename",
        "解散群聊" => "Disband group",
        "解散" => "Disband",
        "解散后这个群聊就不能再发消息了，确定吗？" => {
            "Once disbanded, nobody can post in this group. Disband it?"
        }
        "群聊已创建" => "Group created",
        "成员已更新" => "Members updated",
        "已请求停止" => "Stop requested",
        "已继续" => "Continued",
        "群聊设置已更新" => "Group settings updated",
        "无法确定由谁回答，所以所有人都会回答" => {
            "Couldn't tell who should answer, so everyone will"
        }
        "已分配给所有人" => "Assigned to everyone",
        "、" => ", ",
        "需要你处理" => "Needs you",
        "有成员失败" => "A member failed",
        "工作中" => "Working",
        "有新消息" => "New messages",
        "用途最多 500 个字" => "The purpose can be 500 characters at most",
        "共享笔记最多 4 KB" => "Shared notes can be 4 KB at most",
        "用一句话说明这个群聊的用途" => "Say in one line what this group is for",
        "每位成员都应记住的事项" => "Things every member should remember",
        "这个聊天不会重置：Bot Chat 是一段连续的对话，已改为压缩上下文" => {
            "This chat never resets. Bot Chat is one continuous conversation, so it was compacted instead"
        }
        "智能体详情" => "Agent details",
        "群聊设置" => "Group settings",
        "继续中…" => "Continuing…",
        "所有人回答" => "Everyone answers",
        "和现在一样，每位成员都轮流回答。" => {
            "Same as now: every member answers in turn."
        }
        "自动选择回答者" => "Pick who answers automatically",
        "一次快速的模型调用会判断消息是发给谁的。@提及仍直接发给你点名的人。" => {
            "A quick model call decides who the message is for. @mentions still go straight to the people you name."
        }
        "负责人" => "Lead",
        "由负责人决定谁来处理；@提及和 @everyone 仍直接发给对应成员。" => {
            "The lead decides who handles it. @mentions and @everyone still go straight to those members."
        }
        "没有点名的消息由谁回答" => "Who answers a message that names nobody",
        "用途" => "Purpose",
        "共享笔记" => "Shared notes",
        "发送中…" => "Sending…",
        "这个智能体的 Bot Chat" => "This agent's Bot Chat",
        _ => source,
    }
}
