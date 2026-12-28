import type { MessageTable } from "../define";

export const settings = {
  "shot.enabled": ["启用截图", "Enable screenshots"],
  "shot.hint": [
    "使用快捷键或托盘菜单截图。关闭后释放快捷键，并关闭固定在屏幕上的截图。",
    "Use the shortcut or tray menu. Turning this off releases the shortcut and closes pins.",
  ],
  "shot.portal": [
    "使用系统截图工具选择区域，结果复制到剪贴板。",
    "Select an area with the system screenshot tool and copy it to the clipboard.",
  ],
  "clipboard.shortcut": ["剪贴板快捷键", "Clipboard shortcut"],
  "shot.shortcut": ["截图快捷键", "Screenshot shortcut"],
  "shot.change": ["更改快捷键", "Change shortcut"],
  "shot.listen": ["录入快捷键", "Record shortcut"],
  "shot.pick": [
    "按下新的组合键，也可以逐个按键。Esc 取消。",
    "Press the shortcut together or one key at a time. Esc cancels.",
  ],
  "shot.paused": ["点按录入框继续录入。", "Click the recorder to resume."],
  "shot.preparing": ["正在准备录入…", "Preparing to record…"],
  "shot.separate": [
    "点选修饰键，再单按主键。请勿同时按下组合键，以免触发其他应用。",
    "Select modifiers, then press the main key alone. Pressing a combination could trigger another app.",
  ],
  "shot.access_hint": [
    "同时按键录入需要辅助功能权限。",
    "Allow Accessibility to record keys together.",
  ],
  "shot.access_record": ["开启组合键录入", "Enable direct recording"],
  "shot.retry": ["重新录入", "Record again"],
  "shot.next": ["继续按下一个键，Esc 取消", "Press the next key. Esc cancels."],
  "shot.space": ["空格", "Space"],
  "shot.incomplete": [
    "请先选择一个修饰键，再按主键。",
    "Choose a modifier before pressing the main key.",
  ],
  "shot.current": ["当前快捷键 {key}", "Current shortcut {key}"],
  "shot.checking": ["正在检查冲突…", "Checking for conflicts…"],
  "shot.clear": ["未检测到冲突", "No conflict detected"],
  "shot.conflict_system": [
    "{owner} 已将这个组合键用于系统功能。",
    "Reserved by {owner}.",
  ],
  "shot.conflict_registered": [
    "这个组合键已被 {owner} 占用。",
    "This shortcut is registered by {owner}.",
  ],
  "shot.conflict_configured": [
    "该组合键已被占用。{owner} 的配置中有相同快捷键。",
    "This shortcut is in use. A matching binding was found in the settings for {owner}.",
  ],
  "shot.conflict_unknown": [
    "该组合键已被占用，无法确定占用它的应用。",
    "This shortcut is in use. The app could not be identified.",
  ],
  "shot.takeover": [
    "保存后，MuxLayer 只接管这组按键。关闭{feature}或退出后恢复。",
    "Save to use this shortcut in MuxLayer. Turning off {feature} or quitting releases it.",
  ],
  "shot.takeover_later": [
    "保存后，MuxLayer 会在启用{feature}时接管这组按键。",
    "Once saved, MuxLayer will take over this shortcut when {feature} is enabled.",
  ],
  "shot.no_alternative": [
    "没有找到可用组合，请换一个主键。",
    "No available combination found. Try another main key.",
  ],
  "shot.suggest": ["换个组合", "Find an alternative"],
  "shot.reset": ["恢复默认", "Reset"],
  "shot.access": ["屏幕录制权限", "Screen recording permission"],
  "shot.granted": [
    "已允许。仅在截图时读取当前屏幕。",
    "Allowed. Reads the current screen only on demand.",
  ],
  "shot.needed": [
    "截图需要允许读取屏幕，不录制音频。",
    "Allow screen capture to take screenshots. Audio is never recorded.",
  ],
  "shot.allow": ["前往系统设置", "System Settings"],
  "shot.try": ["试用截图", "Try it"],
  "shot.keys": [
    "拖动框选，双击或回车复制，Esc 取消。",
    "Drag to select, double-click or press Enter to copy, Esc to cancel.",
  ],
  "shot.start": ["立即截图", "Capture now"],
  "shot.selection": ["选区与标注", "Selection and markup"],
  "shot.smart_window": ["自动识别窗口", "Detect windows"],
  "shot.magnifier": ["显示放大镜", "Show magnifier"],
  "shot.dimensions": ["显示选区尺寸", "Show selection size"],
  "shot.cursor": ["截入鼠标指针", "Include pointer"],
  "shot.remember_style": ["记住标注样式", "Remember markup style"],
  "shot.save": ["保存", "Saving"],
  "shot.location": ["默认保存位置", "Default save location"],
  "shot.pictures": ["系统图片目录", "Pictures"],
  "shot.folder": ["选择文件夹", "Choose folder"],
  "shot.format": ["图片格式", "Image format"],
  "shot.copy_on_save": ["保存时同时复制", "Copy when saving"],
  "settings.saved": ["已保存", "Saved"],
  "settings.save": ["保存", "Save"],
  "settings.load_failed": ["读不到设置", "Could not read settings"],
  "settings.number_range": [
    "填 {min} 到 {max} 之间的整数",
    "Enter a whole number from {min} to {max}",
  ],
  "settings.number_positive": ["填大于 0 的数", "Enter a number above 0"],

  "general.look": ["外观和语言", "Appearance and language"],
  "general.theme": ["外观", "Appearance"],
  "general.language": ["语言", "Language"],
  "general.start": ["启动", "Startup"],
  "general.login": ["开机时打开 MuxLayer", "Open MuxLayer at login"],
  "general.login_failed": [
    "读不到开机启动状态：{error}",
    "Could not read the login setting: {error}",
  ],
  "general.setup": ["首次设置引导", "First-time setup"],
  "general.setup_hint": [
    "重新走一遍添加供应商、接入工具的步骤。",
    "Walk through adding a provider and connecting a tool again.",
  ],
  "general.setup_open": ["打开引导", "Open setup"],

  "clipboard.enabled": ["启用剪贴板", "Enable clipboard"],
  "clipboard.enabled_hint": [
    "关闭后停止记录，释放运行资源，保留已有记录。",
    "Turning this off stops recording and frees up resources. Existing history is kept.",
  ],
  "clipboard.open_settings": ["剪贴板设置", "Clipboard settings"],
  "clipboard.settings_hint": [
    "自定义快捷键、卡片外观、记录规则和存储策略。",
    "Customize shortcuts, card appearance, capture rules, and storage settings.",
  ],

  "wake.title": ["不让电脑休眠", "Keep the computer awake"],
  "wake.enabled": ["阻止自动休眠", "Prevent sleep"],
  "wake.enabled_hint": [
    "AI 干活时电脑休眠，任务会中断。",
    "Tasks stop when the computer sleeps.",
  ],
  "wake.request_control": ["只在有请求时阻止", "Only while requests run"],
  "wake.request_control_hint": [
    "关掉后，MuxLayer 开着就一直不休眠。",
    "When off, the computer stays awake as long as MuxLayer is open.",
  ],
  "wake.cooldown": ["请求结束后再等", "Wait after the last request"],
  "wake.cooldown.0": ["不等", "No wait"],
  "wake.cooldown.60": ["1 分钟", "1 minute"],
  "wake.cooldown.300": ["5 分钟", "5 minutes"],
  "wake.cooldown.900": ["15 分钟", "15 minutes"],
  "wake.cooldown.1800": ["30 分钟", "30 minutes"],
  "wake.cooldown.3600": ["1 小时", "1 hour"],
  "wake.cooldown_custom": ["{n} 秒", "{n} seconds"],
  "wake.display": ["屏幕也不关", "Keep the screen on too"],
  "wake.unsupported": [
    "这个功能只支持 macOS 和 Windows。",
    "Only available on macOS and Windows.",
  ],
  "wake.status_failed": [
    "读不到休眠状态：{error}",
    "Could not read the sleep status: {error}",
  ],
  "wake.status.disabled": ["没有阻止休眠", "Sleep is not prevented"],
  "wake.status.continuous": ["正在阻止休眠", "Preventing sleep"],
  "wake.status.request": [
    "正在阻止休眠，有 {n} 个请求在处理",
    "Preventing sleep, {n} requests running",
  ],
  "wake.status.cooldown": [
    "请求已结束，再等 {time} 恢复休眠",
    "Requests finished. Sleep allowed again in {time}",
  ],
  "wake.status.idle": [
    "现在没有请求，电脑可以休眠",
    "No requests. The computer can sleep",
  ],
  "wake.status.error": [
    "没能阻止休眠：{error}",
    "Could not prevent sleep: {error}",
  ],

  "gwset.restart_needed": [
    "新地址还没生效，现在用的是 {address}。",
    "The new address is not active yet. Still using {address}.",
  ],
  "gwset.restart_to_apply": ["重启生效", "Restart to apply"],
  "gwset.addresses": ["连接地址", "Connection addresses"],
  "gwset.address.models": ["模型列表", "Model list"],
  "gwset.address.health": ["健康检查", "Health check"],
  "gwset.auto_start": [
    "打开 MuxLayer 时启动网关",
    "Start the gateway with MuxLayer",
  ],

  "gwset.listen": ["监听与请求", "Listening & requests"],
  "gwset.host": ["谁能连接", "Who can connect"],
  "gwset.host.local": ["只有这台电脑", "This computer"],
  "gwset.host.lan": ["同一网络的设备", "Devices on this network"],
  "gwset.host.custom": ["指定地址", "A specific address"],
  "gwset.host_address": ["监听地址", "Listen address"],
  "gwset.host_empty": [
    "填一个本机的 IP 地址",
    "Enter an IP address of this computer",
  ],
  "gwset.lan_hint": [
    "其他设备要用这台电脑的局域网 IP 连接，并带上访问令牌。",
    "Other devices connect to this computer's network IP with the access token.",
  ],
  "gwset.port": ["端口", "Port"],
  "gwset.review": ["保存…", "Save…"],
  "gwset.change_title": [
    "改成新的地址和端口？",
    "Change the address and port?",
  ],
  "gwset.change_run": ["保存并重启网关", "Save and restart"],
  "gwset.change_run_stopped": ["保存", "Save"],
  "gwset.change_port": [
    "端口从 {from} 改成 {to}。",
    "Port changes from {from} to {to}.",
  ],
  "gwset.change_host": [
    "监听地址从 {from} 改成 {to}。",
    "Listen address changes from {from} to {to}.",
  ],
  "gwset.change_lan": [
    "同一网络里知道访问令牌的设备，都能用你的供应商额度。",
    "Any device on this network that has the access token can use your provider credit.",
  ],
  "gwset.saved_restarted": [
    "已保存，网关用上了新地址",
    "Saved. The gateway now uses the new address",
  ],
  "gwset.saved_stopped": [
    "已保存，下次启动时生效",
    "Saved. Applies the next time it starts",
  ],
  "gwset.saved_not_started": [
    "已保存，但网关没启动起来：{error}",
    "Saved, but the gateway did not start: {error}",
  ],

  "impact.clients": [
    "这些工具会连不上，要更新配置才恢复：{names}。",
    "These tools lose their connection until you update them: {names}.",
  ],
  "impact.none": [
    "没有已接入的工具会受影响。",
    "No connected tools are affected.",
  ],
  "impact.unknown": [
    "没读到哪些工具已接入，改完请到首页检查。",
    "Could not read which tools are connected. Check them on the home page afterwards.",
  ],
  "impact.manual": [
    "手动接入的其他工具，也要一起改。",
    "Tools you set up by hand need the same change.",
  ],
  "impact.stale_address": [
    "{names} 还在用旧的地址，现在连不上。",
    "Still using the old address and cannot connect: {names}.",
  ],
  "impact.stale_token": [
    "{names} 还在用旧的令牌，现在连不上。",
    "Still using the old token and cannot connect: {names}.",
  ],
  "impact.fix": ["去更新", "Update them"],

  "gwset.failures": ["故障和请求大小", "Failures and request size"],
  "gwset.retry": ["失败时换哪家、重试几次", "Retries and fallback order"],
  "gwset.retry_hint": ["每条线路单独设置。", "Set for each line."],
  "gwset.retry_open": ["去线路", "Open lines"],
  "gwset.probe": ["定时检查供应商", "Check providers regularly"],
  "gwset.probe_hint": [
    "每 10 分钟发一个很小的请求，有少量费用。结果显示在供应商页的用量里，不影响线路。",
    "Sends a tiny request every 10 minutes at a small cost. Results appear under Usage on the provider page and do not affect lines.",
  ],
  "gwset.body_limit": ["单个请求最大", "Largest request"],
  "gwset.body_limit_hint": ["重启网关后生效。", "Applies after a restart."],

  "gwset.compact": ["自动压缩长对话", "Shorten long conversations"],
  "gwset.compact_on": ["对话太长时自动压缩", "Shorten when too long"],
  "gwset.compact_hint": [
    "把早先的内容缩短，免得超过模型上限。会丢掉一些细节。",
    "Shortens earlier content to stay within the model limit. Some detail is lost.",
  ],
  "gwset.compact_at": [
    "用到模型上限的多少时压缩",
    "Shorten at this share of the limit",
  ],
  "gwset.codex_compact": ["处理 Codex 的压缩请求", "Handle Codex compaction"],
  "gwset.codex_compact_hint": [
    "Codex 要求压缩时由网关来做，会多调用一次模型。",
    "The gateway does it when Codex asks, using one extra model call.",
  ],
  "gwset.codex_tokens": ["Codex 摘要最长", "Codex summary limit"],

  "gwset.rewrite": ["改写请求", "Request rewriting"],
  "gwset.rewrite_hint": [
    "打开后对所有供应商生效。每家需要改的地方不同，用不上的会自动跳过。",
    "Applies to every provider. Changes a provider does not need are skipped.",
  ],
  "gwset.body_filter": ["去掉供应商不认识的内容", "Drop unsupported fields"],
  "gwset.thinking": ["统一思考强度的写法", "Translate thinking settings"],
  "gwset.error_mapper": ["统一报错的格式", "Translate error messages"],

  "gwset.budget": ["预算", "Budget"],
  "gwset.budget_scope": [
    "只统计经过网关的花费，按价格表估算。直接连供应商的用量不算在内。",
    "Counts only spending through the gateway, estimated from the price table. Direct connections are not included.",
  ],
  "gwset.alert": ["今日花费提醒", "Daily spending alert"],
  "gwset.alert_at": ["到这个金额提醒", "Alert at"],
  "gwset.limit": ["每日预算", "Daily budget"],
  "gwset.limit_at": ["每天最多", "Per day"],
  "gwset.limit_missing": [
    "还没填金额，预算现在不起作用。",
    "No amount set, so the budget has no effect yet.",
  ],
  "gwset.alert_missing": [
    "还没填金额，现在不会提醒。",
    "No amount set, so there is no alert yet.",
  ],
  "gwset.over": ["超过后", "When exceeded"],
  "gwset.over.notify_only": ["只提醒", "Notify only"],
  "gwset.over.block": ["停止新请求", "Stop new requests"],
  "gwset.over.force_cheapest": ["改用最便宜的模型", "Use the cheapest model"],

  "security.token": ["访问令牌", "Access token"],
  "security.token_hint": [
    "相当于网关的密码。接入工具时自动填好，不要发给别人。",
    "The gateway's password. Filled in when you connect a tool. Keep it private.",
  ],
  "security.token_current": ["当前令牌", "Current token"],
  "security.copy": ["复制", "Copy"],
  "security.open_folder": ["打开所在文件夹", "Show in folder"],
  "security.reset": ["重置…", "Reset…"],
  "security.reset_title": ["重置访问令牌？", "Reset the access token?"],
  "security.reset_body": [
    "旧令牌立刻失效，不能恢复。",
    "The old token stops working at once and cannot be restored.",
  ],
  "security.reset_run": ["重置", "Reset"],
  "security.reset_done": ["令牌已重置", "Token reset"],
  "security.token_failed": [
    "读不到访问令牌",
    "Could not read the access token",
  ],
  "security.proxy": ["代理", "Proxy"],
  "security.proxy_on": [
    "通过代理访问供应商",
    "Reach providers through a proxy",
  ],
  "security.proxy_hint": [
    "连不上国外供应商时用，比如 Clash。改动会重启网关。",
    "For networks that cannot reach a provider directly. Changes restart the gateway.",
  ],
  "security.proxy_url": ["代理地址", "Proxy address"],
  "security.proxy_bad": [
    "要以 http:// 或 https:// 开头",
    "Must start with http:// or https://",
  ],
  "security.proxy_restart_title": [
    "重启网关让代理生效？",
    "Restart to apply the proxy?",
  ],
  "settings.outbound_proxy_on": ["已改走代理", "Now using the proxy"],
  "settings.outbound_proxy_off": ["已不走代理", "No longer using the proxy"],
  "settings.outbound_proxy_url_saved": [
    "代理地址已更新",
    "Proxy address updated",
  ],
  "settings.outbound_proxy_need_url": [
    "已打开，填好代理地址才会生效",
    "Turned on. Add the proxy address for it to take effect",
  ],
  "settings.outbound_proxy_need_start": [
    "已保存，启动网关后生效",
    "Saved. Applies when the gateway starts",
  ],

  "about.version": ["版本", "Version"],
  "about.version_failed": ["读不到版本号", "Version unavailable"],
  "about.update": ["更新", "Updates"],
  "about.check": ["检查更新", "Check for updates"],
  "about.latest": ["已是最新版本", "Up to date"],
  "about.available": ["有新版本 {version}", "Version {version} is available"],
  "about.install": ["更新并重启", "Update and restart"],
  "about.install_title": ["更新到 {version}？", "Update to {version}?"],
  "about.install_body": [
    "装好后会自动重启 MuxLayer，网关会断开一会儿。",
    "MuxLayer restarts afterwards and the gateway is briefly unavailable.",
  ],
  "about.check_failed": ["检查不了更新：{error}", "Could not check: {error}"],
  "about.license": ["许可", "License"],
  "about.source": ["源代码", "Source code"],
  "about.open_github": ["打开 GitHub", "Open GitHub"],
  "about.open_failed": ["打不开链接", "Could not open the link"],
  "gw.view_paths": ["查看路径", "View paths"],
} satisfies MessageTable;
