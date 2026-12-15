import type { MessageTable } from "../define";

export const mcp = {
  "mcp.summary": ["{n} 个服务器", "{n} servers"],
  "mcp.summary_differ": ["{n} 个在各工具里不一样", "{n} differ between tools"],
  "mcp.add": ["添加服务器", "Add server"],
  "mcp.import": ["导入…", "Import…"],
  "mcp.export": ["导出…", "Export…"],
  "mcp.column_server": ["服务器", "Server"],
  "mcp.note": [
    "改动会写进对应工具的配置，重启那个工具后生效。写入前自动备份。",
    "Changes are written to each tool's config and apply after you restart it. A backup is made first.",
  ],
  "mcp.empty": ["还没有 MCP 服务器", "No MCP servers yet"],
  "mcp.empty_body": [
    "MCP 服务器让编程工具多一些本事，比如查文档、读数据库。在这里加一次，就能分给几个工具用。",
    "MCP servers give coding tools extra abilities, such as reading docs or a database. Add one here and share it across tools.",
  ],
  "mcp.load_failed": ["读不到 MCP 配置", "Could not read MCP configs"],
  "mcp.stale": [
    "刷新失败，下面是上一次读到的内容：{error}",
    "Refresh failed. Showing the previous state: {error}",
  ],
  "mcp.client_unreadable": [
    "读不了 {name} 的配置，它有没有这些服务器还不知道：{error}",
    "Cannot read the {name} config, so its servers are unknown: {error}",
  ],
  "mcp.value_hidden": [
    "实际值不同，隐藏密钥后看起来一样。",
    "The real values differ. They look alike because secrets are hidden.",
  ],
  "mcp.differs": ["内容不一样", "Differs"],
  "mcp.cell.on": ["已配置", "Set up"],
  "mcp.cell.off": ["已停用", "Turned off"],
  "mcp.cell.none": ["没有", "None"],
  "mcp.cell.unknown": ["读不出来", "Unreadable"],
  "mcp.cell.project": ["仅 {n} 个项目", "{n} projects only"],
  "mcp.cell.variant": ["版本 {v}", "Version {v}"],

  "mcp.transport": ["连接方式", "Connection"],
  "mcp.transport.stdio": ["本机程序", "Local program"],
  "mcp.transport.http": ["网址", "Web address"],
  "mcp.transport.sse": ["网址（SSE）", "Web address (SSE)"],
  "mcp.transport.unknown": ["不完整", "Incomplete"],
  "mcp.field.name": ["名称", "Name"],
  "mcp.field.command": ["命令", "Command"],
  "mcp.field.args": ["参数", "Arguments"],
  "mcp.field.args_hint": ["一行一个", "One per line"],
  "mcp.field.cwd": ["工作目录", "Working folder"],
  "mcp.field.url": ["网址", "URL"],
  "mcp.field.headers": ["请求头", "Headers"],
  "mcp.field.env": ["环境变量", "Environment variables"],
  "mcp.field.enabled": ["启用", "Enabled"],
  "mcp.field.transport": ["连接方式", "Connection"],
  "mcp.field.extra": ["其他设置", "Other settings"],
  "mcp.field.secret_hint": [
    "打码的是已存的密钥，不动它就保持原样。",
    "Masked values are stored secrets. Leave them untouched to keep them.",
  ],
  "mcp.pair_key": ["{what}的名字", "{what} name"],
  "mcp.pair_value": ["{what}的值", "{what} value"],
  "mcp.pair_add": ["加一项", "Add item"],
  "mcp.pair_remove": ["移除 {key}", "Remove {key}"],

  "mcp.detail_diff": ["哪里不一样", "What differs"],
  "mcp.detail_diff_body": [
    "名字相同，但内容有 {n} 种。选一份同步过去，就会变成一样。",
    "Same name, but {n} different contents. Sync one of them to make them match.",
  ],
  "mcp.value_none": ["（没有）", "(none)"],
  "mcp.user_scope": ["所有项目", "All projects"],
  "mcp.project_scope": ["仅项目 {path}", "Only in {path}"],
  "mcp.missing": ["没有它的工具", "Tools without it"],
  "mcp.sync": ["同步到其他工具…", "Sync to other tools…"],
  "mcp.rename": ["重命名…", "Rename…"],
  "mcp.delete": ["删除…", "Delete…"],
  "mcp.edit_label": ["编辑 {where} 的配置", "Edit the config in {where}"],

  "mcp.form.add_title": ["添加 MCP 服务器", "Add an MCP server"],
  "mcp.form.edit_title": ["编辑 {name}", "Edit {name}"],
  "mcp.form.edit_scope": [
    "只改 {where} 这一份。要让其他工具也变，保存后再同步。",
    "Only changes the copy in {where}. Sync afterwards to update other tools.",
  ],
  "mcp.form.targets": ["写进哪些工具", "Write to"],
  "mcp.form.next": ["看看会改什么", "Review changes"],
  "mcp.error.name": ["先填名称", "Enter a name"],
  "mcp.error.name_codex": [
    "写进 Codex 时，名称只能用字母、数字、下划线和短横线，最多 64 个字符",
    "For Codex, use only letters, digits, underscores and hyphens, up to 64 characters",
  ],
  "mcp.error.name_taken": [
    "{where}里已经有叫这个名字的服务器",
    "{where} already has a server with this name",
  ],
  "mcp.error.command": ["先填命令", "Enter a command"],
  "mcp.error.url": [
    "网址要以 http:// 或 https:// 开头",
    "The URL must start with http:// or https://",
  ],
  "mcp.error.sse_codex": [
    "Codex 不支持 SSE，换成「网址」或不选 Codex",
    "Codex does not support SSE. Use a web address or leave Codex out",
  ],
  "mcp.error.targets": ["至少选一个", "Choose at least one"],
  "mcp.error.pair_key": [
    "每一项都要有名字，名字里不能有等号",
    "Every item needs a name without an equals sign",
  ],

  "mcp.pick.sync_title": ["同步 {name}", "Sync {name}"],
  "mcp.pick.sync_source": ["以哪一份为准", "Copy from"],
  "mcp.pick.sync_body": [
    "目标里同名的服务器会变得和这一份一样。",
    "A server with the same name in the target becomes identical to this copy.",
  ],
  "mcp.pick.rename_title": ["重命名 {name}", "Rename {name}"],
  "mcp.pick.rename_new": ["新名称", "New name"],
  "mcp.pick.rename_where": ["改哪些地方", "Rename in"],
  "mcp.pick.delete_title": ["删除 {name}", "Delete {name}"],
  "mcp.pick.delete_where": ["从哪里删除", "Delete from"],
  "mcp.pick.sync_where": ["同步到", "Sync to"],

  "mcp.change.reading": [
    "正在对比现有配置…",
    "Comparing with the current config…",
  ],
  "mcp.change.body": [
    "会改这些内容。写入前自动备份。",
    "These values will change. A backup is made first.",
  ],
  "mcp.change.none": [
    "已经是这样了，不需要改。",
    "Already like this. Nothing to change.",
  ],
  "mcp.change.same": ["不用改", "No change needed"],
  "mcp.change.stale": [
    "有配置刚被别的程序改过，下面是最新的对比，请再确认一次。",
    "A config was just changed by another program. Review the updated comparison.",
  ],
  "mcp.change.not_copied": [
    "{client} 没有「{field}」这一项，不会带过去。",
    "{client} has no “{field}” setting, so it is not copied.",
  ],
  "mcp.change.secret_missing": [
    "文件里没有 {server} 的密钥 {key}，写入后要自己补上。",
    "The file has no value for {key} in {server}. Fill it in afterwards.",
  ],
  "mcp.change.run": ["写入", "Write"],
  "mcp.change.retry": ["再试没成功的", "Retry the failed ones"],
  "mcp.change.undo": ["撤销写入", "Undo"],
  "mcp.change.undone": ["已恢复到改动前", "Restored to the previous state"],
  "mcp.change.undo_partial": [
    "{n} 个没能恢复，可以在首页点开那个工具，从备份恢复：{error}",
    "{n} could not be restored. Open the tool on the home page and restore its backup: {error}",
  ],
  "mcp.change.ok": ["已写入", "Written"],
  "mcp.change.failed": ["没写入", "Not written"],
  "mcp.change.result_ok": [
    "都写好了。重启对应的工具后生效。",
    "All written. Restart the tools to apply.",
  ],
  "mcp.change.result_partial": [
    "{ok} 个成功，{failed} 个没写入。没写入的保持原样。",
    "{ok} succeeded and {failed} were not written. Those are unchanged.",
  ],

  "mcp.import_title": ["导入 MCP 服务器", "Import MCP servers"],
  "mcp.import_paste": [
    "粘贴导出的内容，或选一个文件",
    "Paste exported content or choose a file",
  ],
  "mcp.import_file": ["选文件…", "Choose file…"],
  "mcp.import_where": ["放到哪里", "Put them in"],
  "mcp.import_as_file": ["按文件里记的工具", "The tools named in the file"],
  "mcp.import_chosen": ["我来选", "Tools I choose"],
  "mcp.import_keep": [
    "已有的同名服务器会更新，它现有的密钥会保留。",
    "Servers with the same name are updated and keep their current secrets.",
  ],
  "mcp.import_bad": ["这不是有效的导出内容", "This is not a valid export"],

  "mcp.export_title": ["导出 MCP 服务器", "Export MCP servers"],
  "mcp.export_secrets": ["包含密钥", "Include secrets"],
  "mcp.export_without": [
    "不含密钥。别人导入后要填自己的密钥。",
    "Secrets are left out. Whoever imports it fills in their own.",
  ],
  "mcp.export_with": [
    "文件里会有明文密钥。只用来搬到你自己的另一台电脑，不要发给别人。",
    "The file will contain plain-text secrets. Use it only to move to your own computer and do not share it.",
  ],
  "mcp.export_run": ["存到「下载」", "Save to Downloads"],
} satisfies MessageTable;
