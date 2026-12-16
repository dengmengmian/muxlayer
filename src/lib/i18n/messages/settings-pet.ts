import type { MessageTable } from "../define";

export const settingsPet = {
  "pet.load_failed": ["读不到桌宠设置", "Could not read the pet settings"],
  "pet.show": ["显示", "Display"],
  "pet.visible": ["在桌面上显示", "Show on the desktop"],
  "pet.click_through": ["鼠标穿过桌宠", "Click through the pet"],
  "pet.click_through_hint": [
    "打开后点不到它，不挡住下面的窗口。重启 MuxLayer 后自动关闭。",
    "The pet ignores the mouse so windows below stay usable. Turns off when MuxLayer restarts.",
  ],
  "pet.click_through_failed": [
    "读不到现在的状态：{error}",
    "Could not read the current state: {error}",
  ],
  "pet.proactive": ["主动说话", "Speaking up"],
  "pet.proactive_on": ["让它主动说话", "Let it speak on its own"],
  "pet.proactive_hint": [
    "问候、报用量、点评错误都会调用模型，有少量费用。你和它聊天不受影响。",
    "Greetings, usage reports and comments on errors call a model at a small cost. Chatting is not affected.",
  ],
  "pet.state": ["现在", "Now"],
  "pet.state_failed": [
    "读不到状态：{error}",
    "Could not read the status: {error}",
  ],
  "pet.state.ready": ["可以说话", "Ready to speak"],
  "pet.state.disabled": ["已关闭", "Off"],
  "pet.state.hidden": [
    "桌宠藏起来了，不会说话",
    "The pet is hidden and stays quiet",
  ],
  "pet.state.busy": ["正在想说什么", "Thinking"],
  "pet.state.rate_limited": [
    "刚说过话，过会儿再说",
    "Spoke recently, waiting a while",
  ],
  "pet.state.backing_off": [
    "上次没成功，过会儿再试",
    "The last try failed, waiting to retry",
  ],
  "pet.state.circuit_open": [
    "连续失败 {n} 次，暂时不说话了",
    "Paused after {n} failures in a row",
  ],
  "pet.retry_in": ["{time}后再试", "Trying again in {time}"],
  "pet.check_provider": ["去看请求", "View requests"],

  "pet.chat": ["聊天和记忆", "Chat and memory"],
  "pet.chat_row": [
    "聊天记录和它记住的事",
    "Conversation and what it remembers",
  ],
  "pet.chat_hint": [
    "和桌面上双击它聊天是同一份记录。",
    "The same conversation as double-clicking the pet.",
  ],
  "pet.chat_open": ["打开聊天", "Open chat"],
  "pet.kind": ["样子", "Character"],
  "pet.kind.robot": ["网关机器人", "Gateway robot"],
  "pet.kind.pixel-cat": ["像素猫", "Pixel cat"],
  "pet.kind.slime": ["史莱姆", "Slime"],
  "pet.kind.fox": ["CEO", "CEO"],
  "pet.kind.octopus": ["章鱼", "Octopus"],
  "pet.kind.ghost": ["麻凡", "Ghost"],
  "pet.kind.soldier": ["分总", "Super soldier"],
  "pet.kind.coder": ["振振", "Coder"],
  "pet.kind.ox": ["奎奎", "Ox"],
  "pet.windows": [
    "Windows 上桌宠背后有深色方块",
    "A dark box behind the pet on Windows",
  ],
  "pet.windows_body": [
    "打开「设置 → 个性化 → 颜色 → 透明效果」，并把 WebView2 更新到最新版。仍有方块是显卡合成不支持，不影响使用。",
    "Turn on Settings → Personalization → Colors → Transparency effects and update WebView2. If it stays, your graphics setup does not support transparency. The pet still works.",
  ],

  "chat.title": ["桌宠聊天", "Pet chat"],
  "chat.back": ["返回桌宠设置", "Back to pet settings"],
  "chat.failed": ["读不到聊天记录", "Could not read the conversation"],
  "chat.empty": ["还没聊过", "No messages yet"],
  "chat.empty_body": [
    "说句话试试。聊天会经过网关调用模型，有少量费用。",
    "Say something. Chatting calls a model through the gateway at a small cost.",
  ],
  "chat.messages": ["聊天记录", "Conversation"],
  "chat.you": ["你", "You"],
  "chat.thinking": ["{name}正在想…", "{name} is thinking…"],
  "chat.input": ["说点什么", "Say something"],
  "chat.send": ["发送", "Send"],
  "chat.clear": ["清空聊天", "Clear chat"],
  "chat.clear_title": ["清空聊天记录？", "Clear the conversation?"],
  "chat.clear_body": [
    "桌面上的聊天也会一起清空，不能恢复。它记住的事还在。",
    "The pet's own chat is cleared too and cannot be restored. What it remembers stays.",
  ],
  "chat.clear_run": ["清空", "Clear"],

  "memory.title": ["它记住的事", "What it remembers"],
  "memory.edit": ["编辑记忆", "Edit memory"],
  "memory.hint": [
    "聊天时会带上这些。可以改，也可以删。",
    "These go along with each chat. Edit or delete them as you like.",
  ],
  "memory.empty": ["还没记住什么", "Nothing yet"],
  "memory.key": ["名称", "Name"],
  "memory.value": ["内容", "Content"],
  "memory.add": ["添加一条", "Add one"],
  "memory.remove": ["删除第 {n} 条", "Delete item {n}"],
  "memory.save": ["保存", "Save"],
  "memory.saved": ["已保存", "Saved"],
  "pet.chat_title": ["桌宠聊天", "Pet chat"],
} satisfies MessageTable;
