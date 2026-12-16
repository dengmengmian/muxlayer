import type { MessageTable } from "../define";

export const skills = {
  "skills.all": ["全部", "All"],
  "skills.search": ["按名称查找", "Find by name"],
  "skills.filter": ["按存放位置筛选", "Filter by location"],
  "skills.import_zip": ["导入 ZIP", "Import ZIP"],
  "skills.import_backup": ["从备份恢复…", "Restore from backup…"],
  "skills.backup": ["备份", "Back up"],
  "skills.export": ["备份全部", "Back up all"],
  "skills.state.on": ["启用中", "On"],
  "skills.state.off": ["已停用", "Off"],
  "skills.enable": ["启用", "Enable"],
  "skills.disable": ["停用", "Disable"],
  "skills.enable_label": ["启用 {name}", "Enable {name}"],
  "skills.disable_label": ["停用 {name}", "Disable {name}"],
  "skills.delete_label": ["删除 {name}", "Delete {name}"],
  "skills.empty": ["还没有技能", "No skills yet"],
  "skills.empty_body": [
    "技能是一份写好的做事方法，工具遇到对应的活会自己照着做。可以从 ZIP 安装，或直接放进下面的文件夹：",
    "A skill is a written how-to that a tool follows when the task fits. Install one from a ZIP or place it in one of these folders:",
  ],
  "skills.none_found": ["没有符合的技能", "No matching skills"],
  "skills.clear_filter": ["看全部", "Show all"],
  "skills.load_failed": ["读不到技能", "Could not read skills"],
  "skills.stale": [
    "刷新失败，下面是上一次读到的内容：{error}",
    "Refresh failed. Showing the previous state: {error}",
  ],
  "skills.source_unreadable": [
    "读不了 {path}，里面的技能没有列出来：{error}",
    "Cannot read {path}, so its skills are not listed: {error}",
  ],
  "skills.source.claude": ["Claude Code", "Claude Code"],
  "skills.source.codex": ["Codex", "Codex"],
  "skills.source.opencode": ["OpenCode", "OpenCode"],
  "skills.source.gemini": ["Gemini CLI", "Gemini CLI"],
  "skills.toggle": ["启用 {name}", "Turn on {name}"],
  "skills.broken": ["说明读不出来", "Unreadable"],
  "skills.note": [
    "改动后重新打开工具生效。",
    "Reopen the tool to apply changes.",
  ],
  "skills.turned_on": ["已启用 {name}", "{name} is on"],
  "skills.turned_off": ["已停用 {name}", "{name} is off"],

  "skills.detail.state": ["启用", "On"],
  "skills.detail.path": ["位置", "Location"],
  "skills.detail.link": ["实际存放在", "Stored in"],
  "skills.detail.link_hint": [
    "这是一个快捷方式，几个工具可能共用同一份。启用、停用会一起生效。",
    "This is a link, so several tools may share it. Turning it on or off affects all of them.",
  ],
  "skills.detail.clients": ["哪些工具会用", "Used by"],
  "skills.detail.unknown_client": ["不确定", "Unknown"],
  "skills.detail.no_description": ["没有写说明", "No description"],
  "skills.reveal": ["打开所在文件夹", "Show in folder"],
  "skills.delete": ["删除…", "Delete…"],
  "skills.delete_title": ["删除 {name}？", "Delete {name}?"],
  "skills.delete_body": [
    "会删除 {path} 整个文件夹，不能撤销。需要留一份的话，先备份。",
    "Deletes the whole folder {path}. This cannot be undone. Back it up first if you need a copy.",
  ],
  "skills.delete_link_body": [
    "只删除快捷方式 {path}，{target} 里的内容还在。",
    "Deletes only the link {path}. The content in {target} stays.",
  ],
  "skills.delete_run": ["删除", "Delete"],
  "skills.deleted": ["已删除 {name}", "Deleted {name}"],
  "skills.gone": [
    "{name} 已经不在了，列表已刷新",
    "{name} is already gone. The list was refreshed",
  ],

  "skills.zip_title": ["从 ZIP 安装技能", "Install a skill from a ZIP"],
  "skills.zip_where": ["装到", "Install to"],
  "skills.zip_choose": ["选文件…", "Choose file…"],
  "skills.zip_none": ["还没选", "Not chosen"],
  "skills.zip_trust": [
    "技能里可能有会运行的脚本，只装你信得过的。",
    "A skill may contain scripts that run. Install only ones you trust.",
  ],
  "skills.zip_run": ["安装", "Install"],
  "skills.zip_done": ["已安装 {name}", "Installed {name}"],
  "skills.zip_exists": [
    "已经有同名的技能，没有覆盖。先删除旧的再装。",
    "A skill with this name already exists and was not replaced. Delete it first.",
  ],

  "skills.result_title": ["恢复结果", "Restore result"],
  "skills.result_imported": ["恢复了 {n} 个", "Restored {n}"],
  "skills.result_skipped": ["跳过了 {n} 个", "Skipped {n}"],
  "skills.result_none": [
    "一个都没有恢复，原因见下面。",
    "Nothing was restored. See the reasons below.",
  ],
  "skills.result_empty": ["备份里没有技能。", "The backup has no skills."],
  "skills.skip.already_exists": [
    "已经有同名的，没有覆盖",
    "Already exists, not replaced",
  ],
  "skills.skip.unknown_source": [
    "这个版本不认识它的存放位置",
    "Unknown location in this version",
  ],
  "skills.skip.invalid_name": [
    "名字不能用作文件夹名",
    "Name cannot be used as a folder",
  ],
  "skills.skip.no_manifest": ["缺少 SKILL.md", "Missing SKILL.md"],
  "skills.skip.write_failed": ["写入失败：{error}", "Write failed: {error}"],

  "skills.export_skipped_title": [
    "备份已保存，但不完整",
    "Backup saved, but incomplete",
  ],
  "skills.export_skipped": [
    "这 {n} 个文件不是文本或读不出来，没有放进备份。恢复后要自己补上：",
    "These {n} files are not text or cannot be read, and were left out. Add them back yourself after restoring:",
  ],
} satisfies MessageTable;
