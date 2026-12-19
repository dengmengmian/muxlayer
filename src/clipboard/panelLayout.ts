// Keep the virtual scroll stride and size preview aligned with clipboard/layout.rs.
export const GRID_GAP = 24;

export function columnStride(panelWidth: number, columns: number) {
  // Subtract the panel borders and the two 20px insets.
  return (panelWidth - 42 + GRID_GAP) / columns;
}
