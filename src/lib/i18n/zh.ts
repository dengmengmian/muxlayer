// 中文 UI 文案。key 必须与 en.ts 完全一致（类型 + i18n.test.tsx 双重校验）。
import type { TranslationKey } from "./en";

export const zh: Record<TranslationKey, string> = {
  "common.copy": "复制",
  "common.copied": "已复制",
  "update.available": "发现新版本",
  "update.downloading": "下载中...",
  "update.installing": "安装中...",
  "update.now": "更新",
  "update.later": "稍后",
  "update.install_failed": "安装更新失败",
  "update.relaunching": "安装完成，正在重启...",
  "error_boundary.title": "页面渲染失败",
  "error_boundary.back": "返回概览",
  "error_boundary.retry": "重试",
  "common.dismiss": "关闭",
};
