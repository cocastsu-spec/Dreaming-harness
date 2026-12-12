export function codexUsageWindowApplies(
  windowId: string,
  windows: readonly { readonly id: string }[],
): boolean {
  // Seat-based plans use individual credits only after their plan windows.
  return (
    windowId !== "individual" || !windows.some(({ id }) => id === "primary" || id === "secondary")
  );
}
