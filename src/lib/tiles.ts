export function tileInitial(name: string): string {
  return [...name.trim()][0]?.toUpperCase() ?? "?";
}
