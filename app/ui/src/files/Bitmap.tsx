// A raster image drawn from bytes the core sent. The window's content policy allows no data: or blob: images, and it
// stays that way: the bytes are decoded with createImageBitmap and painted on a canvas, which loads no URL at all.
// SVG never comes here (it is shown as its source text): a drawn SVG could reference other resources.
import { useEffect, useRef, useState } from "react";
import { fromBase64 } from "./manifest";

export function Bitmap({ base64, mime, alt, className, onFail }: { base64: string; mime: string; alt: string; className?: string; onFail: () => void }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const [size, setSize] = useState<{ w: number; h: number } | null>(null);
  const fail = useRef(onFail);
  fail.current = onFail;
  useEffect(() => {
    let live = true;
    let bmp: ImageBitmap | null = null;
    if (mime === "image/svg+xml" || typeof createImageBitmap !== "function") {
      fail.current();
      return;
    }
    createImageBitmap(new Blob([fromBase64(base64)], { type: mime })).then(
      (b) => {
        if (!live) return b.close();
        bmp = b;
        const c = ref.current;
        const ctx = c?.getContext("2d");
        if (!c || !ctx) return fail.current();
        c.width = b.width;
        c.height = b.height;
        ctx.drawImage(b, 0, 0);
        setSize({ w: b.width, h: b.height });
      },
      () => live && fail.current(),
    );
    return () => {
      live = false;
      bmp?.close();
    };
  }, [base64, mime]);
  return <canvas ref={ref} role="img" aria-label={alt} className={className} data-size={size ? `${size.w}x${size.h}` : undefined} />;
}
