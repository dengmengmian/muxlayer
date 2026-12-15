import type { MessageTable } from "../define";

export const common = {
  "file.saved": ["已存到 {path}", "Saved to {path}"],
  "file.reveal": ["打开位置", "Show in folder"],
  "file.reveal_failed": ["打不开这个位置", "Could not open this location"],
  "copy.done": ["已复制", "Copied"],
  "copy.failed": ["复制失败", "Copy failed"],

  "quit.title": ["还有没保存的修改，要退出吗？", "Quit with unsaved changes?"],
  "quit.body": [
    "现在退出，这些修改会丢失。",
    "If you quit now, these changes will be lost.",
  ],
  "quit.run": ["放弃修改并退出", "Discard and quit"],
  "quit.stay": ["留下继续编辑", "Keep editing"],
} satisfies MessageTable;
