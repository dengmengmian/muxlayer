/// <reference lib="es2022.intl" />

// 先试两行小气泡。长文按 WebView 实际换行分页，避免中英文、表情和网址按字数估算不准。
export function layoutBubble(text: string): string | string[] {
  const probe = document.createElement("span");
  probe.className = "bubble-text bubble-measure";
  probe.setAttribute("aria-hidden", "true");
  document.body.appendChild(probe);
  try {
    probe.textContent = text;
    if (probe.scrollHeight <= 36) return text;
    probe.dataset.wide = "true";
    return splitPages(text, (part) => {
      probe.textContent = part;
      return probe.scrollHeight <= 80;
    });
  } finally {
    probe.remove();
  }
}

export function splitPages(
  text: string,
  fits: (part: string) => boolean
): string[] {
  if (fits(text)) return [text];
  const chars =
    typeof Intl.Segmenter === "function"
      ? Array.from(new Intl.Segmenter().segment(text), (part) => part.segment)
      : Array.from(text);
  const pages: string[] = [];
  for (let start = 0; start < chars.length; ) {
    // 找到能放下的最长一段。优先在后半页的段落、句末或单词间换页。
    let end = start + 1;
    // 按页扩展搜索范围，避免每一页都重新排版余下的长文。
    let limit = Math.min(start + 16, chars.length);
    while (limit < chars.length && fits(chars.slice(start, limit).join(""))) {
      end = limit;
      limit = Math.min(start + (limit - start) * 2, chars.length);
    }
    while (end < limit) {
      const mid = Math.ceil((end + limit) / 2);
      if (fits(chars.slice(start, mid).join(""))) end = mid;
      else limit = mid - 1;
    }
    if (end < chars.length) {
      const min = start + Math.ceil((end - start) / 2);
      for (const boundary of [/[\r\n]/, /[。！？.!?；;]/, /[\s，,]/]) {
        let i = end;
        while (i >= min && !boundary.test(chars[i - 1])) i--;
        if (i >= min) {
          end = i;
          break;
        }
      }
    }
    pages.push(chars.slice(start, end).join(""));
    start = end;
  }
  return pages;
}
