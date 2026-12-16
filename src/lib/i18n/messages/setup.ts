import type { MessageTable } from "../define";

export const setup = {
  "setup.title": ["接通第一条线路", "Connect your first line"],
  "setup.skip": ["跳过，我自己设置", "Skip, I'll set it up myself"],
  "setup.progress": ["设置进度", "Setup progress"],
  "setup.part.provider": ["选择连接", "Choose connection"],
  "setup.part.tools": ["应用配置", "Apply config"],
  "setup.part.done": ["验证请求", "Verify request"],
  "setup.ready": ["可以用了", "Ready to use"],
  "setup.back": ["上一步", "Back"],
  "setup.next": ["下一步", "Next"],

  "setup.key_title": ["粘贴一个供应商的 API 密钥", "Paste a provider API key"],
  "setup.key": ["API 密钥", "API key"],
  "setup.key_show": ["显示密钥", "Show key"],
  "setup.key_hide": ["隐藏密钥", "Hide key"],
  "setup.key_local": [
    "密钥只存在这台电脑上。",
    "The key stays on this computer.",
  ],
  "setup.clipboard": [
    "剪贴板里有一个 {name} 的密钥",
    "Your clipboard has a {name} key",
  ],
  "setup.clipboard_use": ["用它", "Use it"],
  "setup.recognised": [
    "看起来是 {name}，地址和默认模型已填好。不对就换一个。",
    "Looks like {name}. Address and default model are filled in. Change it if that is wrong.",
  ],
  "setup.unrecognised": [
    "认不出是哪家的密钥，选一下供应商。",
    "The key format is unknown. Choose the provider.",
  ],
  "setup.provider": ["供应商", "Provider"],
  "setup.choose": ["请选择", "Choose one"],
  "setup.address": ["接口地址", "Base URL"],
  "setup.model": ["默认模型", "Default model"],
  "setup.use_local": ["用本机模型", "Use a local model"],

  "setup.tools_title": ["哪些工具要用它？", "Which tools should use it?"],
  "setup.tools_none": [
    "这台电脑上没找到支持的编程工具。先装一个，再回来接入。",
    "No supported coding tool was found. Install one, then come back.",
  ],
  "setup.unreadable": [
    "{name} 的配置读不出来，这次先跳过：{why}",
    "Skipping {name}, its config cannot be read: {why}",
  ],
  "setup.tools_needed": ["至少选一个工具", "Choose at least one tool"],
  "setup.tool_changes": ["要改的内容", "What will change"],
  "setup.tool_no_change": [
    "已经接好，不用改",
    "Already connected, nothing to change",
  ],
  "setup.tools_note": [
    "点「接通」会按上面的内容修改配置文件（先备份），再给每条线路发 1 个很小的真实请求来验证，可能有极少量费用。",
    "“Connect” applies the changes above after making backups, then sends one tiny real request per line to verify it, which may cost a little.",
  ],
  "setup.run": ["接通", "Connect"],

  "setup.running": ["正在接通…", "Connecting…"],
  "setup.failed": ["还差一步", "One step left"],
  "setup.done": ["接通了", "Connected"],
  "setup.step.provider": ["保存供应商", "Save provider"],
  "setup.step.models": ["读取模型列表", "Read model list"],
  "setup.step.gateway": [
    "启动网关，以后打开 MuxLayer 时自动启动",
    "Start the gateway now and whenever MuxLayer opens",
  ],
  "setup.step.clients": ["写入工具配置", "Write tool configs"],
  "setup.step.verify": ["发一个真实请求验证", "Verify with a real request"],
  "setup.step_skipped": ["已跳过", "Skipped"],
  "setup.retry": ["从这一步重试", "Retry from this step"],
  "setup.change_key": ["换密钥", "Change key"],
  "setup.skip_models": ["不读列表，继续", "Continue without the list"],
  "setup.kept": [
    "前面几步已经做好，不用重来。",
    "Earlier steps are done and will not be repeated.",
  ],
  "setup.not_running": ["网关没有运行起来", "The gateway is not running"],
  "setup.no_models": [
    "供应商没有返回任何模型",
    "The provider returned no models",
  ],
  "setup.try_it": [
    "在终端里打开工具，发一句话试试：",
    "Open a tool in your terminal and say something:",
  ],
  "setup.restart_hint": [
    "工具如果已经开着，要重开一次才会生效。",
    "If a tool is already open, reopen it to apply the change.",
  ],
  "setup.see_lines": ["看线路", "View lines"],
} satisfies MessageTable;
