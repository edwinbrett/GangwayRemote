/** Colors as #rrggbb, and which of them can be read on which. */
type Rgb = [number, number, number];

export const isColor = (text: unknown): text is string => typeof text === "string" && /^#[0-9a-f]{6}$/i.test(text);

const parse = (color: string): Rgb => [1, 3, 5].map((at) => parseInt(color.slice(at, at + 2), 16)) as Rgb;
const format = (rgb: Rgb) => "#" + rgb.map((c) => Math.round(c).toString(16).padStart(2, "0")).join("");

function luminance(color: string): number {
  const [r, g, b] = parse(color).map((c) => (c / 255 <= 0.04045 ? c / 255 / 12.92 : ((c / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** From 1, the same, to 21, black on white. */
export function contrast(a: string, b: string): number {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (light + 0.05) / (dark + 0.05);
}

/** White or black, whichever is easier to read on it. White wins if it's good enough. */
export const textOn = (color: string) => (contrast(color, "#ffffff") >= 4.5 || contrast(color, "#ffffff") >= contrast(color, "#000000") ? "#ffffff" : "#000000");

/** The color, moved towards black or white until it stands out from the background. */
export function standOut(color: string, background: string, ratio: number): string {
  const end = luminance(background) > 0.18 ? 0 : 255;
  const from = parse(color);
  for (let step = 0; step <= 20; step++) {
    const mixed = format(from.map((c) => c + ((end - c) * step) / 20) as Rgb);
    if (contrast(mixed, background) >= ratio) return mixed;
  }
  return end ? "#ffffff" : "#000000";
}
