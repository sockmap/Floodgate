export function niceCeiling(value: number): number {
  if (value <= 4) return 4;
  const magnitude = 10 ** Math.floor(Math.log10(value));
  const step = [1, 2, 4, 5, 10].find((candidate) => candidate * magnitude >= value) ?? 10;
  return step * magnitude;
}

export function ticks(ceiling: number): number[] {
  const parts = [4, 5].find((candidate) => Number.isInteger(ceiling / candidate)) ?? 2;
  return Array.from({ length: parts + 1 }, (_, index) => (ceiling * index) / parts);
}

export function linePath(
  values: number[],
  x: (index: number) => number,
  y: (value: number) => number,
): string {
  return values
    .map((value, index) => `${index === 0 ? "M" : "L"}${x(index).toFixed(1)} ${y(value).toFixed(1)}`)
    .join("");
}
