import type { MessageTable } from "../define";

export const lines = {
  "lines.all_ok": [
    "在用的 {n} 条线路都能接请求",
    "All {n} lines in use can take requests",
  ],
  "lines.unused": ["还没有工具接入", "No tools connected yet"],
  "lines.some_down": [
    "{names} 现在接不了请求",
    "{names} cannot take requests right now",
  ],
  "lines.some_stale": [
    "{names} 连不上，要更新配置",
    "{names} cannot connect until its config is updated",
  ],
  "lines.gateway_off": [
    "网关没有运行，工具暂时连不上模型",
    "The gateway is off, so tools cannot reach any model",
  ],
  "lines.gateway_off_note": [
    "线路设置都还在，启动后立即可用。",
    "Your lines are unchanged and work again once it starts.",
  ],
  "lines.setup_title": ["还没有能用的供应商", "No usable provider yet"],
  "lines.setup_note": [
    "粘贴一个 API 密钥，选好要用的工具，就能接通。",
    "Paste an API key and pick your tools to get connected.",
  ],
  "lines.setup_start": ["开始设置", "Set up"],
  "lines.none": ["还没有线路", "No lines yet"],
  "lines.today": ["今天 {n} 次请求", "{n} requests today"],
  "lines.today_failed": ["{n} 次失败", "{n} failed"],
  "lines.today_cost": ["花费 {cost}", "{cost} spent"],
  "lines.add_provider": ["添加供应商", "Add provider"],
  "lines.stale": [
    "刚才的刷新失败，下面是上一次读到的状态：{error}",
    "The last refresh failed. Showing the previous state: {error}",
  ],
  "lines.budget_block": [
    "今天的花费已到上限，新请求会被拦下。",
    "Today's budget is used up. New requests are blocked.",
  ],
  "lines.budget_stopped": [
    "今天的预算用完了，请求暂停",
    "Today's budget is used up, so requests are paused",
  ],
  "lines.budget_cheapest": [
    "今天的花费已到上限，所有线路改用最便宜的供应商。",
    "Today's budget is used up. Every line now uses its cheapest provider.",
  ],
  "lines.budget_open": ["调整预算", "Adjust budget"],
  "lines.unassigned": [
    "另有 {n} 个请求正在选择线路",
    "{n} more requests are choosing a line",
  ],

  "lines.proto.openai_responses": ["Responses", "Responses"],
  "lines.proto.anthropic_messages": ["Messages", "Messages"],
  "lines.proto.openai_chat_completions": ["Chat", "Chat"],
  "lines.line_name": ["{name} 线路", "{name} line"],
  "lines.open_line": ["打开 {name} 线路设置", "Open {name} line settings"],
  "lines.no_client": [
    "没有工具接入这条线路",
    "No tool is connected to this line",
  ],
  "lines.no_plan": ["没有生效的方案", "No active plan"],
  "lines.no_member": [
    "还没有供应商，请求会失败",
    "No provider yet. Requests will fail",
  ],

  "lines.now.active": ["{provider} 正在应答", "{provider} is answering"],
  "lines.now.active_many": [
    "{provider} 正在应答 {n} 个请求",
    "{provider} is answering {n} requests",
  ],
  "lines.now.switching": [
    "{from} 失败，正在换到 {to}",
    "{from} failed. Switching to {to}",
  ],
  "lines.now.selecting": ["正在选择供应商", "Choosing a provider"],
  "lines.now.idle": ["空闲", "Idle"],
  "lines.now.never": ["还没有成功应答过", "No successful answer yet"],
  "lines.now.last": [
    "最近由 {provider} 应答，{time}",
    "Last answered by {provider}, {time}",
  ],
  "lines.now.next": [
    "下一个普通请求预计走 {provider}",
    "The next plain request should go to {provider}",
  ],
  "lines.switched": [
    "{time}从 {from} 切换到 {to}：{why}",
    "Switched from {from} to {to} {time}: {why}",
  ],
  "lines.view_request": ["看这个请求", "View this request"],

  "lines.why.preferred_disabled": [
    "首选 {preferred} 已停用",
    "The preferred provider {preferred} is disabled",
  ],
  "lines.why.preferred_cooling_down": [
    "首选 {preferred} 正在冷却",
    "The preferred provider {preferred} is cooling down",
  ],
  "lines.why.preferred_conditional": [
    "首选 {preferred} 只接符合条件的请求",
    "{preferred} only takes requests that match its conditions",
  ],
  "lines.why.preferred_not_in_line": [
    "首选 {preferred} 不在这条线路里",
    "The preferred provider {preferred} is not in this line",
  ],
  "lines.why.no_preference": [
    "没有设首选，用排在最前的",
    "No preferred provider is set, so the first one is used",
  ],
  "lines.why.budget_cheapest": [
    "已到预算上限，改用最便宜的",
    "The budget is used up, so the cheapest one is used",
  ],
  "lines.why.strategy": ["按策略选出", "Picked by strategy"],

  "lines.member.preferred": ["首选", "Preferred"],
  "lines.member.backup": ["备用 {n}", "Backup {n}"],
  "lines.member.candidate": ["候选", "Candidate"],
  "lines.member.off_fixed": ["不参与（固定）", "Not used (fixed)"],
  "lines.member.active": ["正在应答", "Answering"],
  "lines.member.expected": ["预计使用", "Expected next"],
  "lines.member.unknown": ["没试过", "Not tried"],
  "lines.member.cooling": [
    "冷却中，{time}后恢复",
    "Cooling down, back in {time}",
  ],
  "lines.member.failing": ["最近失败：{why}", "Last failed: {why}"],
  "lines.member.missing_credential": ["缺密钥", "No API key"],
  "lines.member.disabled_in_line": ["在这条线路停用", "Off in this line"],
  "lines.member.provider_disabled": ["供应商已停用", "Provider disabled"],
  "lines.member.invalid_conditions": ["分流条件损坏", "Broken conditions"],
  "lines.member.only": ["只接：{what}", "Only: {what}"],

  "cond.model": ["模型名含 {v}", "model name contains {v}"],
  "cond.images": ["带图片", "with images"],
  "cond.no_images": ["不带图片", "without images"],
  "cond.tools": ["用到工具", "using tools"],
  "cond.no_tools": ["不用工具", "not using tools"],
  "cond.min": ["至少 {n} 个字符", "at least {n} characters"],
  "cond.max": ["最多 {n} 个字符", "at most {n} characters"],
  "cond.system": ["系统提示含 {v}", "system prompt contains {v}"],
  "cond.join": ["，", ", "],

  "fail.budget": ["超出预算", "Over budget"],
  "fail.cancelled": ["已取消", "Cancelled"],
  "fail.no_route": ["没有可用供应商", "No usable provider"],
  "fail.missing_credential": ["缺密钥", "No API key"],
  "fail.network": ["连不上", "Connection failed"],
  "fail.auth": ["密钥被拒绝", "Key rejected"],
  "fail.rate_limited": ["限流", "Rate limited"],
  "fail.quota": ["余额不足", "Out of credit"],
  "fail.timeout": ["超时", "Timed out"],
  "fail.server": ["上游故障", "Provider error"],
  "fail.invalid_request": ["请求不被接受", "Request rejected"],
  "fail.other": ["其他原因", "Other"],

  "advice.budget": [
    "今天的预算用完了。可以在「用量」里调高预算，或等明天。",
    "Today's budget is used up. Raise it under Usage, or wait until tomorrow.",
  ],
  "advice.no_route": [
    "这条线路上没有能用的供应商。去线路页加一家，或看看是不是都在冷却。",
    "No provider on this line can take requests. Add one on the Lines page, or check whether they are all cooling down.",
  ],
  "advice.missing_credential": [
    "去供应商页填上密钥。",
    "Add the API key on the provider page.",
  ],
  "advice.network": [
    "检查本机网络，以及访问这家供应商要不要代理。接口地址填错也会这样。",
    "Check your network and whether this provider needs a proxy. A wrong address also causes this.",
  ],
  "advice.auth": [
    "密钥可能填错、过期或没有权限。去供应商页换一个再测试。",
    "The key may be wrong, expired or lack access. Replace it on the provider page and test again.",
  ],
  "advice.rate_limited": [
    "等一会儿再试。给线路多加一家供应商并打开自动切换，下次会自动换过去。",
    "Wait and try again. With a second provider and automatic switching, the line moves over by itself.",
  ],
  "advice.quota": [
    "去供应商的网站充值或提高额度。",
    "Top up or raise the limit on the provider's website.",
  ],
  "advice.timeout": [
    "再试一次。经常这样，就在供应商页调长「最多等多久」。",
    "Try again. If it keeps happening, raise the timeout on the provider page.",
  ],
  "advice.server": [
    "是供应商那边出错，先再试一次。一直这样，就换一家或打开自动切换。",
    "The provider had an error. Try again. If it continues, use another one or turn on automatic switching.",
  ],
  "advice.invalid_request": [
    "常见原因是模型名不对、对话太长，或这家不支持某个参数。看上面供应商的原话。",
    "Usually a wrong model name, a chat that is too long, or an unsupported setting. Check the provider's message.",
  ],

  "ago.now": ["刚刚", "just now"],
  "ago.minutes": ["{n} 分钟前", "{n} min ago"],
  "ago.hours": ["{n} 小时前", "{n} h ago"],
  "ago.days": ["{n} 天前", "{n} d ago"],
  "span.seconds": ["{n} 秒", "{n} s"],
  "span.minutes": ["{n} 分钟", "{n} min"],

  "lines.mode": ["失败时怎么办", "When a provider fails"],
  "lines.mode.manual": ["固定", "Fixed"],
  "lines.mode.manual_hint": [
    "只用首选，失败就直接报错。",
    "Use the preferred provider only and report its errors.",
  ],
  "lines.mode.failover": ["自动切换", "Switch automatically"],
  "lines.mode.failover_hint": [
    "首选限流、超时或故障时，换下一家。",
    "Move to the next provider on rate limits, timeouts or outages.",
  ],
  "lines.strategy": ["先试哪家", "Try first"],
  "lines.strategy.priority": ["按下面的顺序", "In the order below"],
  "lines.strategy.cheapest": ["最便宜的", "The cheapest"],
  "lines.strategy.fastest": ["最快的", "The fastest"],
  "lines.order": ["供应商顺序", "Provider order"],
  "lines.add_member": ["添加到线路", "Add to line"],
  "lines.all_added": [
    "所有供应商都在这条线路里了",
    "Every provider is already in this line",
  ],
  "lines.new_provider": ["添加新供应商…", "Add a new provider…"],
  "lines.move_up": ["上移 {name}", "Move {name} up"],
  "lines.move_down": ["下移 {name}", "Move {name} down"],
  "lines.member_actions": ["{name} 的操作", "Actions for {name}"],
  "lines.set_preferred": ["设为首选", "Make preferred"],
  "lines.conditions": ["只让部分请求走这里…", "Only send some requests here…"],
  "lines.retry_now": ["现在就恢复，不等冷却", "Restore now"],
  "lines.open_provider": ["打开供应商", "Open provider"],
  "lines.remove": ["从这条线路移除", "Remove from this line"],
  "lines.remove_title": [
    "从 {line} 移除 {name}？",
    "Remove {name} from {line}?",
  ],
  "lines.remove_last": [
    "这是最后一家。移除后，走这条线路的请求都会失败。",
    "This is the last provider. Requests on this line will fail after removal.",
  ],
  "lines.remove_preferred": [
    "它是当前首选，移除后 {next} 会接手，费用可能不同。",
    "It is the preferred provider. {next} will take over, which may change your costs.",
  ],
  "lines.affected": ["会影响：{names}", "Affects: {names}"],
  "lines.affected_none": [
    "目前没有工具接入这条线路",
    "No tool is connected to this line",
  ],
  "lines.saved": [
    "已保存，下一个请求起生效",
    "Saved. Applies from the next request",
  ],
  "lines.conflict": [
    "这条线路刚被别处改过，已重新读取，请再试一次。",
    "This line was changed elsewhere. It has been reloaded; try again.",
  ],

  "lines.primary_title": [
    "改首选为 {name}？",
    "Make {name} the preferred provider?",
  ],
  "lines.primary_body": [
    "{line} 的首选从 {from} 改为 {to}，下一个请求起生效。",
    "{line} switches from {from} to {to}, starting with the next request.",
  ],
  "lines.primary_clears": [
    "它原有的分流条件会清除，因为首选要能接所有请求。",
    "Its conditions are cleared, because the preferred provider must accept every request.",
  ],
  "lines.primary_unverified": [
    "{name} 还没有验证过能不能用。",
    "{name} has not been verified yet.",
  ],
  "lines.nobody": ["无", "none"],

  "lines.week": ["近 7 天", "Last 7 days"],
  "lines.week.requests": ["请求", "Requests"],
  "lines.week.success": ["成功", "Succeeded"],
  "lines.week.latency": ["平均耗时", "Average time"],
  "lines.week.cost": ["花费", "Cost"],
  "lines.view_requests": ["看请求", "View requests"],

  "lines.plans": ["方案", "Plans"],
  "lines.plans_hint": [
    "可以存几套设置，同一时间只有一套生效。",
    "Keep several setups; only one is active at a time.",
  ],
  "lines.plan_active": ["生效中", "Active"],
  "lines.plan_use": ["启用", "Activate"],
  "lines.plan_rename": ["重命名…", "Rename…"],
  "lines.plan_delete": ["删除", "Delete"],
  "lines.plan_new": ["新建方案…", "New plan…"],
  "lines.plan_name": ["名称", "Name"],
  "lines.plan_create": ["新建", "Create"],
  "lines.plan_created": [
    "已新建，加好供应商再启用",
    "Created. Add providers, then activate it",
  ],
  "lines.plan_rename_title": ["重命名方案", "Rename plan"],
  "lines.plan_save": ["保存", "Save"],
  "lines.plan_use_title": ["启用「{name}」？", "Activate “{name}”?"],
  "lines.plan_use_body": [
    "{line} 改用这套设置，首选是 {provider}，下一个请求起生效。",
    "{line} switches to this setup with {provider} as preferred, starting with the next request.",
  ],
  "lines.plan_delete_title": ["删除「{name}」？", "Delete “{name}”?"],
  "lines.plan_delete_body": [
    "当前生效的方案不受影响。删除后不能恢复。",
    "The active plan is not affected. This cannot be undone.",
  ],
  "lines.plan_actions": ["方案「{name}」的操作", "Actions for plan “{name}”"],
  "lines.editing_inactive": [
    "这套方案没有生效，改动不影响现在的请求。",
    "This plan is not active. Changes do not affect current requests.",
  ],
  "lines.template": ["套用分工模板…", "Apply a template…"],
  "lines.template_undo": ["撤销模板", "Undo template"],
  "lines.template_undo_title": [
    "恢复套用模板之前的设置？",
    "Restore the setup from before the template?",
  ],
  "lines.template_undo_body": [
    "供应商顺序、分流条件和切换方式都会恢复。",
    "Provider order, conditions and switching mode are restored.",
  ],
  "lines.template_undo_changed": [
    "套用之后你又改过这条线路，那些改动会丢失。",
    "You changed this line after applying the template. Those changes will be lost.",
  ],

  "client.unconnected": ["还没接入的工具", "Tools not connected yet"],
  "client.all_connected": [
    "这台电脑上的工具都接入了",
    "Every tool on this computer is connected",
  ],
  "client.not_installed": ["没找到，可能没装", "Not found on this computer"],
  "client.state.not_installed": ["没安装", "Not installed"],
  "client.state.not_connected": ["没接入", "Not connected"],
  "client.state.connected": ["已接入", "Connected"],
  "client.state.stale_address": ["地址过期", "Old address"],
  "client.state.stale_token": ["令牌过期", "Old token"],
  "client.state.unreadable": ["配置读不出来", "Config unreadable"],
  "client.stale_address_body": [
    "配置里写的是 {actual}，网关现在在 {expected}，所以连不上。",
    "Its config points to {actual}, but the gateway is at {expected}, so it cannot connect.",
  ],
  "client.stale_token_body": [
    "访问令牌换过，它的配置里还是旧的，请求会被拒绝。",
    "The access token has changed and its config still has the old one, so requests are rejected.",
  ],
  "client.unreadable_body": [
    "读不了 {path}：{why}。先修好这个文件，MuxLayer 不会覆盖它。",
    "Cannot read {path}: {why}. Fix the file first; MuxLayer will not overwrite it.",
  ],
  "client.read.permission_denied": ["没有权限", "permission denied"],
  "client.read.not_utf_8": ["编码不是 UTF-8", "not UTF-8"],
  "client.read.invalid_syntax": ["格式有错", "syntax error"],
  "client.read.path_unavailable": ["找不到用户目录", "home folder unavailable"],
  "client.read.io": ["读取出错", "read error"],
  "client.via": ["请求走 {line}", "Requests use {line}"],
  "client.will_use": [
    "接入后，请求走 {line}，预计由 {provider} 应答。",
    "Once connected, requests use {line} and should go to {provider}.",
  ],
  "client.will_use_none": [
    "接入后，请求走 {line}，但这条线路现在没有可用的供应商。",
    "Once connected, requests use {line}, which has no usable provider right now.",
  ],
  "client.gemini_note": [
    "Gemini CLI 借用 Responses 线路。",
    "Gemini CLI shares the Responses line.",
  ],
  "client.gemini_trust": [
    "第一次在某个文件夹里用时，要先在 Gemini CLI 的提示里选信任。没信任的文件夹里它会忽略配置，报缺 GEMINI_API_KEY。",
    "The first time you use it in a folder, choose to trust the folder when Gemini CLI asks. In untrusted folders it ignores its config and reports a missing GEMINI_API_KEY.",
  ],
  "client.written": ["配置", "Config"],
  "client.written_yes": [
    "已写入，和当前网关一致",
    "Written and matches the gateway",
  ],
  "client.written_stale": [
    "已写入，但和当前网关对不上",
    "Written, but does not match the gateway",
  ],
  "client.written_no": ["没有写入", "Not written"],
  "client.success": ["真实请求", "Real requests"],
  "client.success_after": [
    "{time}成功过，由 {provider} 应答",
    "Succeeded {time}, answered by {provider}",
  ],
  "client.success_before": [
    "改配置之后还没有成功过。上次成功是{time}",
    "None since the config changed. Last success {time}",
  ],
  "client.success_never": [
    "还没看到它的成功请求",
    "No successful request seen yet",
  ],
  "client.success_unknown": [
    "它的请求没有标明来源，无法单独统计",
    "Its requests carry no identity, so they cannot be told apart",
  ],
  "client.running": ["进程", "Process"],
  "client.running_n": ["{n} 个在运行", "{n} running"],
  "client.running_none": ["没在运行", "Not running"],
  "client.connect": ["接入…", "Connect…"],
  "client.rewrite": ["更新配置…", "Update config…"],
  "client.test": ["测试…", "Test…"],
  "client.official": ["切回官方…", "Use official service…"],
  "client.restart_codex": ["重启 Codex 桌面版", "Restart Codex desktop"],
  "client.codex_restarted": ["已重启 Codex 桌面版", "Codex desktop restarted"],
  "client.third_party": [
    "先在 Claude Desktop 里打开一次「第三方推理」，再回来接入。",
    "Turn on third-party inference in Claude Desktop once, then connect it here.",
  ],
  "client.unsupported": ["这个系统上不支持", "Not supported on this system"],
  "client.config_files": ["配置文件", "Config files"],
  "client.file_missing": ["还没有", "not created yet"],
  "client.legacy": [
    "兼容以前用 DeepSeek 建的会话",
    "Keep old DeepSeek sessions working",
  ],

  "client.change_title.connect": ["接入 {name}", "Connect {name}"],
  "client.change_title.switch_to_official": [
    "{name} 切回官方",
    "Switch {name} to its official service",
  ],
  "client.change_title.restore": [
    "恢复 {name} 的配置",
    "Restore {name} config",
  ],
  "client.change_body": [
    "会改这些内容。写入前自动备份，随时能恢复。",
    "These values will change. A backup is made first, so you can restore it at any time.",
  ],
  "client.change_none": [
    "配置已经是这样了，不需要改。",
    "The config is already like this. Nothing to change.",
  ],
  "client.change_whole": ["整个文件会被替换", "The whole file is replaced"],
  "client.change_secret": ["密钥，已打码", "secret, masked"],
  "client.change_empty": ["（无）", "(none)"],
  "client.change_run": ["写入", "Write"],
  "client.change_reading": [
    "正在对比现有配置…",
    "Comparing with the current config…",
  ],
  "client.change_done": [
    "已写入。重启 {name} 后生效。",
    "Written. Restart {name} to apply it.",
  ],
  "client.change_undo": ["撤销", "Undo"],
  "client.change_undone": [
    "已恢复到改动前",
    "Restored to the state before the change",
  ],
  "client.change_stale": [
    "配置刚被别的程序改过，下面是最新的对比，请再确认一次。",
    "The config was just changed by another program. Review the updated comparison.",
  ],
  "client.op.create": ["新建", "create"],
  "client.op.modify": ["修改", "modify"],
  "client.op.delete": ["删除", "delete"],
  "client.op.unchanged": ["不变", "unchanged"],

  "client.test_title": ["测试 {name}", "Test {name}"],
  "client.test_body": [
    "用它配置里的地址和令牌，真的走一遍网关。最后一步会向供应商发 1 个很小的请求，可能有极少量费用。",
    "Uses the address and token in its config to go through the gateway. The last step sends one tiny request to the provider, which may cost a little.",
  ],
  "client.test_free": ["只做免费的检查", "Free checks only"],
  "client.test_all": ["全部测试", "Run all"],
  "client.test_passed": ["全部通过", "All passed"],
  "client.test_failed": ["没通过", "Failed"],
  "client.test_incomplete": [
    "查过的都通过，还有步骤没做",
    "Passed so far; some steps were skipped",
  ],
  "client.step.read_config": ["读取配置", "Read config"],
  "client.step.config_matches_gateway": [
    "地址和令牌对得上",
    "Address and token match",
  ],
  "client.step.gateway_reachable": ["连到网关", "Reach the gateway"],
  "client.step.gateway_auth": ["网关接受令牌", "Gateway accepts the token"],
  "client.step.model_request": ["供应商真的应答", "Provider answers"],
  "client.step.skipped": ["没做", "Skipped"],
  "client.reason.config_unreadable": ["配置读不出来", "Config unreadable"],
  "client.reason.not_connected": ["还没接入", "Not connected"],
  "client.reason.config_outdated": [
    "配置过期，需要更新",
    "Config is out of date",
  ],
  "client.reason.foreign_address": [
    "配置指向别的地址，没有发送令牌",
    "Config points elsewhere; the token was not sent",
  ],
  "client.reason.unreachable": ["连不上", "Unreachable"],
  "client.reason.timeout": ["超时", "Timed out"],
  "client.reason.not_muxlayer": [
    "这个端口上是别的程序",
    "Another program is using this port",
  ],
  "client.reason.token_rejected": ["令牌被拒绝", "Token rejected"],
  "client.reason.http_error": ["返回错误 {status}", "Returned error {status}"],
  "client.reason.invalid_response": ["应答内容不对", "Unexpected response"],

  "client.kill": ["结束进程…", "Quit processes…"],
  "client.kill_title": [
    "结束 {name} 的 {n} 个进程？",
    "Quit {n} {name} processes?",
  ],
  "client.kill_body": [
    "没保存的对话会中断。重新打开后新配置生效。",
    "Unsaved conversations are interrupted. The new config applies when you reopen it.",
  ],
  "client.kill_run": ["结束进程", "Quit"],
  "client.killed": ["已结束，重新打开即可", "Done. You can reopen it now"],

  "client.backups": ["备份", "Backups"],
  "client.no_backups": [
    "接入时会自动保存一份",
    "One is saved automatically when you connect",
  ],
  "client.backup_initial": ["最初的配置", "Original config"],
  "client.backup_before": ["改动前的配置", "Config before a change"],
  "client.restore": ["恢复", "Restore"],
  "client.delete_backup": ["删除这份备份", "Delete this backup"],
  "client.delete_backup_title": [
    "删除 {time} 的备份？",
    "Delete the backup from {time}?",
  ],
  "client.delete_backup_body": [
    "删除后不能再恢复到这一份。",
    "You will not be able to restore it.",
  ],
  "client.delete": ["删除", "Delete"],
  "client.requests": ["它的请求", "Its requests"],
  "client.mcp": ["它的 MCP 服务器", "Its MCP servers"],

  "cond.title": ["哪些请求走 {name}", "Which requests go to {name}"],
  "cond.body": [
    "同时满足下面全部条件的请求走这里，其余的按顺序走别家。",
    "Requests that match every condition below go here. The rest follow the normal order.",
  ],
  "cond.quick": ["常用", "Common"],
  "cond.quick.background": ["后台小请求", "Small background requests"],
  "cond.quick.images": ["带图片", "With images"],
  "cond.quick.long": ["长文本", "Long input"],
  "cond.quick.tools": ["用到工具", "Using tools"],
  "cond.field.model": ["模型名包含", "Model name contains"],
  "cond.field.images": ["图片", "Images"],
  "cond.field.tools": ["工具调用", "Tool calls"],
  "cond.field.min": ["最少字符", "Minimum characters"],
  "cond.field.max": ["最多字符", "Maximum characters"],
  "cond.field.system": ["系统提示包含", "System prompt contains"],
  "cond.field.override": ["改用模型", "Use model"],
  "cond.comma": [
    "多个用逗号隔开，满足任意一个就算",
    "Separate with commas; any match counts",
  ],
  "cond.override_hint": [
    "留空就用供应商的默认模型",
    "Leave empty for the provider's default model",
  ],
  "cond.any": ["不限", "Any"],
  "cond.yes": ["必须有", "Required"],
  "cond.no": ["必须没有", "Excluded"],
  "cond.bad_range": [
    "最少不能大于最多",
    "The minimum cannot exceed the maximum",
  ],
  "cond.result": [
    "这样的请求会走这里：{what}",
    "These requests go here: {what}",
  ],
  "cond.result_none": [
    "没有条件，所有请求都能走这里。",
    "No conditions. Every request can go here.",
  ],
  "cond.clear": ["清除条件", "Clear conditions"],

  "tpl.title": ["套用分工模板", "Apply a template"],
  "tpl.kind": ["模板", "Template"],
  "tpl.task_split": ["按任务分工", "Split by task"],
  "tpl.local_cloud": ["本机 + 云端", "Local + cloud"],
  "tpl.task_split_body": [
    "主对话用好模型，后台小请求用便宜的。",
    "A strong model for the main chat, a cheaper one for background requests.",
  ],
  "tpl.local_cloud_body": [
    "后台小请求交给本机模型，不花钱；主对话走云端。",
    "Background requests use a free local model; the main chat uses the cloud.",
  ],
  "tpl.main": ["主对话", "Main chat"],
  "tpl.think": ["深度思考", "Deep thinking"],
  "tpl.background": ["后台小请求", "Background requests"],
  "tpl.think_none": ["和主对话一样", "Same as main chat"],
  "tpl.choose": ["请选择", "Choose one"],
  "tpl.all": ["同时用到其他线路", "Also apply to the other lines"],
  "tpl.replaces": [
    "会替换这些线路现有的供应商顺序和分流条件，可以撤销：{names}",
    "Replaces the provider order and conditions of these lines. You can undo it: {names}",
  ],
  "tpl.apply": ["套用", "Apply"],
  "tpl.applied": ["已套用", "Template applied"],
  "tpl.warn.need_two_providers": [
    "至少要有两家不同的供应商",
    "You need at least two different providers",
  ],
  "tpl.warn.need_local_provider": [
    "还没有本机模型，先添加一个",
    "Add a local model first",
  ],
  "tpl.warn.background_must_be_local": [
    "后台要选本机模型",
    "Choose a local model for background requests",
  ],
  "tpl.warn.main_must_not_be_local": [
    "主对话要选云端供应商",
    "Choose a cloud provider for the main chat",
  ],
  "tpl.warn.roles_not_distinct": [
    "主对话和后台要选不同的供应商",
    "Choose different providers for the main chat and background requests",
  ],
  "tpl.warn.provider_not_found": [
    "选的供应商不存在或已停用",
    "The chosen provider is missing or disabled",
  ],
  "tpl.warn.think_skipped_same_as_main": [
    "深度思考和主对话是同一家，不单独分",
    "Deep thinking uses the same provider as the main chat",
  ],
  "tpl.warn.think_skipped_same_as_background": [
    "深度思考和后台是同一家，不单独分",
    "Deep thinking uses the same provider as background requests",
  ],
  "tpl.warn.will_enable_failover": [
    "会改为「自动切换」",
    "Switches the line to automatic switching",
  ],

  "check.open": ["检查全部线路…", "Check all lines…"],
  "check.title": ["检查全部线路", "Check all lines"],
  "check.body": [
    "会给每种接口各发 1 个很小的真实请求，可能有极少量费用。",
    "Sends one tiny real request per protocol, which may cost a little.",
  ],
  "check.run": ["开始检查", "Start"],
  "check.again": ["再查一次", "Check again"],
  "check.passed": ["都能应答", "Everything answers"],
  "check.failed": ["有问题，见下面", "Problems found, see below"],
  "check.gateway": ["网关", "Gateway"],
  "check.ok": ["正常", "OK"],
  "check.bad": ["不通", "Failed"],
  "check.unknown": ["没检查", "Not checked"],
  "check.clients": ["工具的配置", "Tool configs"],
  "check.clients_ok": ["都和当前网关一致", "All match the gateway"],
  "check.clients_bad": [
    "{names} 的配置过期，需要更新",
    "{names} need a config update",
  ],
  "check.no_provider": ["没有可检查的供应商", "No provider to check"],

  "file.open": ["打开", "Open"],
  "file.copy": ["复制配置片段", "Copy config snippet"],
  "file.copied": [
    "已复制，里面含访问令牌，别发给别人",
    "Copied. It contains your access token, so do not share it",
  ],
} satisfies MessageTable;
