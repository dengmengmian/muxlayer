// User-facing cleanup preferences that only affect frontend selection flows.
// Keep this tiny: anything that changes cleanup safety belongs in backend
// settings; this is only a UI convenience.

const PREFER_RECOMMENDED_KEY = "muxlayer.cleanup.preferRecommended";

export function preferRecommendedSelection(): boolean {
  try {
    const raw = localStorage.getItem(PREFER_RECOMMENDED_KEY);
    return raw === null ? true : raw !== "0";
  } catch {
    return true;
  }
}

export function setPreferRecommendedSelection(value: boolean): void {
  try {
    localStorage.setItem(PREFER_RECOMMENDED_KEY, value ? "1" : "0");
  } catch {
    // Preference is best-effort; default remains enabled.
  }
}
