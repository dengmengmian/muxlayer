import type { MessageTable } from "../define";

export const instructions = {
  "instr.scope": ["给哪个工具", "For which tool"],
  "instr.scope.claude_global": ["Claude Code", "Claude Code"],
  "instr.scope.codex_global": ["Codex", "Codex"],
  "instr.about": [
    "{name} 在每个项目里都会先读这份要求。保存前自动备份，重新打开工具后生效。",
    "{name} reads this first in every project. A backup is made before saving. Reopen the tool to apply.",
  ],
  "instr.load_failed": ["读不到这份指令", "Could not read this file"],
  "instr.load_failed_body": [
    "{error}。为了不盖掉原来的内容，读出来之前不能编辑。",
    "{error}. Editing is off until it can be read, so nothing gets overwritten.",
  ],
  "instr.view": ["显示方式", "View"],
  "instr.edit": ["编辑", "Edit"],
  "instr.preview": ["预览", "Preview"],
  "instr.editor": ["指令内容", "Instructions"],
  "instr.placeholder": [
    "比如：用中文回答；改完代码要跑测试；不要自己提交。",
    "For example: answer in English; run tests after changes; never commit on your own.",
  ],
  "instr.empty_preview": ["还没有内容", "Nothing here yet"],
  "instr.missing": [
    "还没有这个文件，保存时会创建",
    "Not created yet. Saving creates it",
  ],
  "instr.size": ["{n} 个字", "{n} characters"],
  "instr.unsaved": ["有没保存的修改", "Unsaved changes"],
  "instr.saved_state": ["和文件一致", "Matches the file"],
  "instr.save": ["保存", "Save"],
  "instr.revert": ["放弃修改", "Discard changes"],
  "instr.saved": [
    "已保存。重新打开 {name} 后生效",
    "Saved. Reopen {name} to apply",
  ],
  "instr.templates": ["套用模板…", "Use a template…"],
  "instr.more": ["备份和恢复", "Backup and restore"],
  "instr.history": ["以前的版本…", "Earlier versions…"],
  "instr.export": ["备份两份指令", "Back up both files"],
  "instr.restore": ["从备份文件恢复…", "Restore from a backup file…"],
  "instr.reveal": ["打开文件位置", "Show in folder"],

  "instr.changed": [
    "这个文件刚被别的程序改过。",
    "Another program just changed this file.",
  ],
  "instr.see_diff": ["看差异", "Compare"],
  "instr.conflict_title": [
    "文件和你开始编辑时不一样了",
    "The file changed while you were editing",
  ],
  "instr.conflict_body": [
    "减号是文件里现在的内容，加号是你写的。选一份留下，或先回去合并。",
    "Minus is what the file has now, plus is yours. Choose which to keep, or go back and merge.",
  ],
  "instr.keep_mine": ["用我的覆盖", "Overwrite with mine"],
  "instr.keep_theirs": ["用文件里的", "Use the file"],
  "instr.keep_editing": ["先不保存", "Not now"],

  "instr.diff_same": ["两边一样", "No differences"],
  "instr.diff_skipped": ["… {n} 行相同 …", "… {n} unchanged lines …"],
  "instr.diff_added": ["新增", "Added"],
  "instr.diff_removed": ["去掉", "Removed"],

  "instr.template_title": ["套用模板", "Use a template"],
  "instr.template_list": ["模板", "Templates"],
  "instr.template_none": ["没有适合的模板", "No templates for this tool"],
  "instr.template_note": [
    "先放进编辑框，点保存才写进文件。",
    "It goes into the editor first. Nothing is written until you save.",
  ],
  "instr.template_append": ["加到末尾", "Add to the end"],
  "instr.template_replace": ["替换全部", "Replace all"],
  "instr.category.general": ["通用", "General"],
  "instr.category.coding": ["写代码", "Coding"],
  "instr.category.review": ["审查", "Review"],
  "instr.category.debug": ["排错", "Debugging"],
  "instr.category.security": ["安全", "Security"],
  "instr.category.docs": ["文档", "Docs"],

  "instr.history_title": ["{name} 以前的版本", "Earlier versions for {name}"],
  "instr.history_none": [
    "还没有。每次保存前会自动留一份。",
    "None yet. One is kept before each save.",
  ],
  "instr.history_failed": [
    "读不到以前的版本",
    "Could not read earlier versions",
  ],
  "instr.history_restore": ["恢复…", "Restore…"],
  "instr.history_initial": ["最初的内容", "Original"],

  "instr.restore_title": ["从备份文件恢复", "Restore from a backup file"],
  "instr.restore_bad": [
    "这不是指令备份文件",
    "This is not an instructions backup",
  ],
  "instr.restore_same": [
    "备份和现在的内容一样，不需要恢复。",
    "The backup matches the current files. Nothing to restore.",
  ],
  "instr.restore_body": [
    "会改成备份里的内容。现在的内容会先留一份。",
    "Replaces the files with the backup. The current content is kept as an earlier version.",
  ],
  "instr.restore_run": ["恢复", "Restore"],
  "instr.restore_done": ["已恢复", "Restored"],
  "instr.restore_failed": ["没恢复：{error}", "Not restored: {error}"],
} satisfies MessageTable;
