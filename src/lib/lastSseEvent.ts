/** Extract last non-empty SSE event name / data type from stored stream text. */
export function extractLastSseEvent(sseEvents: string | null | undefined): {
  eventType: string | null;
  dataHint: string | null;
} {
  if (!sseEvents || !sseEvents.trim()) {
    return { eventType: null, dataHint: null };
  }
  let lastEvent: string | null = null;
  let lastDataType: string | null = null;
  let lastDataSnippet: string | null = null;

  for (const raw of sseEvents.split(/\n/)) {
    const line = raw.replace(/\r$/, "");
    if (!line || line.startsWith(":")) continue;
    if (line.startsWith("event:")) {
      lastEvent = line.slice("event:".length).trim() || null;
      continue;
    }
    if (line.startsWith("data:")) {
      const data = line.slice("data:".length).trim();
      if (!data || data === "[DONE]") {
        lastDataType = data === "[DONE]" ? "[DONE]" : lastDataType;
        continue;
      }
      lastDataSnippet = data.length > 120 ? `${data.slice(0, 117)}…` : data;
      try {
        const v = JSON.parse(data) as { type?: unknown; error?: unknown };
        if (typeof v.type === "string") lastDataType = v.type;
        else if (v.error) lastDataType = "error";
      } catch {
        // keep snippet only
      }
    }
  }

  const eventType = lastEvent || lastDataType;
  return { eventType, dataHint: lastDataSnippet };
}
