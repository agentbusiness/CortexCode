/**
 * A seed colour from a picture (a logo dropped on the Style strip), found in the pane: the picture
 * is drawn small on a canvas, its pixels are counted in coarse colour boxes (4 bits a channel),
 * near-transparent, near-white, near-black and grey pixels are left out, and the box with the most
 * coloured pixels (weighted by how colourful they are) gives its average colour. A picture with no
 * colour gives its darkest common grey. Nothing leaves the computer.
 */

const SIDE = 64;

function hex(r: number, g: number, b: number): string {
  return `#${[r, g, b].map((v) => Math.round(v).toString(16).padStart(2, '0')).join('')}`;
}

/** The seed colour of a picture file, as `#rrggbb`; null when it cannot be read. */
export async function seedColor(file: File): Promise<string | null> {
  if (!file.type.startsWith('image/')) return null;
  const url = URL.createObjectURL(file);
  try {
    const image = await new Promise<HTMLImageElement>((resolve, reject) => {
      const img = new Image();
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error('unreadable'));
      img.src = url;
    });
    const canvas = document.createElement('canvas');
    canvas.width = SIDE;
    canvas.height = SIDE;
    const context = canvas.getContext('2d', { willReadFrequently: true });
    if (!context) return null;
    context.drawImage(image, 0, 0, SIDE, SIDE);
    const { data } = context.getImageData(0, 0, SIDE, SIDE);
    const boxes = new Map<number, { weight: number; r: number; g: number; b: number }>();
    const greys = new Map<number, { count: number; r: number; g: number; b: number }>();
    for (let at = 0; at < data.length; at += 4) {
      const [r, g, b, a] = [data[at] ?? 0, data[at + 1] ?? 0, data[at + 2] ?? 0, data[at + 3] ?? 0];
      if (a < 128) continue;
      const max = Math.max(r, g, b);
      const min = Math.min(r, g, b);
      const saturation = max === 0 ? 0 : (max - min) / max;
      const key = ((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4);
      if (saturation < 0.2 || max < 30 || min > 235) {
        const grey = greys.get(key) ?? { count: 0, r: 0, g: 0, b: 0 };
        grey.count += 1; grey.r += r; grey.g += g; grey.b += b;
        greys.set(key, grey);
        continue;
      }
      const box = boxes.get(key) ?? { weight: 0, r: 0, g: 0, b: 0 };
      const weight = 0.4 + saturation;
      box.weight += weight; box.r += r * weight; box.g += g * weight; box.b += b * weight;
      boxes.set(key, box);
    }
    let best: { weight: number; r: number; g: number; b: number } | null = null;
    for (const box of boxes.values()) if (!best || box.weight > best.weight) best = box;
    if (best) return hex(best.r / best.weight, best.g / best.weight, best.b / best.weight);
    let darkest: { count: number; r: number; g: number; b: number } | null = null;
    for (const grey of greys.values()) {
      if (grey.count < 8) continue;
      if (!darkest || grey.r / grey.count < darkest.r / darkest.count) darkest = grey;
    }
    return darkest ? hex(darkest.r / darkest.count, darkest.g / darkest.count, darkest.b / darkest.count) : null;
  } catch {
    return null;
  } finally {
    URL.revokeObjectURL(url);
  }
}
