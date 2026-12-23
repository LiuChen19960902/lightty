import { useEffect, useRef, useState } from "react";
import { Maximize, Minus, Plus } from "lucide-react";
import { sizeLabel } from "../state/workspaceStore";

export interface ImageProps {
  src: string;
  size: number;
  name: string;
}
export function ImagePreview({ src, size, name, svg = false }: ImageProps & { svg?: boolean }) {
  const viewport = useRef<HTMLDivElement>(null);
  const [pixels, setPixels] = useState<{ width: number; height: number }>();
  const [scale, setScale] = useState<number>();
  const [background, setBackground] = useState("checker");
  const [failed, setFailed] = useState(false);
  const image = useRef<HTMLImageElement>(null);
  function zoom(factor: number) {
    const element = image.current;
    if (!element?.naturalWidth) return;
    const fit = element.clientWidth / element.naturalWidth;
    setScale((old) => Math.min(32, Math.max(0.02, (old ?? fit) * factor)));
  }
  useEffect(() => {
    const el = viewport.current!;
    function wheel(e: WheelEvent) {
      e.preventDefault();
      zoom(e.deltaY < 0 ? 1.2 : 1 / 1.2);
    }
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, []);
  return (
    <>
      <div className="image-controls">
        <small>
          {pixels && `${pixels.width} × ${pixels.height} · `}
          {sizeLabel(size)}
        </small>
        {svg && (
          <select aria-label="预览背景" value={background} onChange={(e) => setBackground(e.target.value)}>
            <option value="checker">透明棋盘格</option>
            <option value="white">纯白</option>
            <option value="gray">深灰</option>
          </select>
        )}
        <button title="缩小" onClick={() => zoom(1 / 1.2)}>
          <Minus />
        </button>
        <small>{scale ? Math.round(scale * 100) + "%" : "适应"}</small>
        <button title="放大" onClick={() => zoom(1.2)}>
          <Plus />
        </button>
        <button title="原始尺寸" onClick={() => setScale(1)}>
          1:1
        </button>
        <button title="适应窗口" onClick={() => setScale(undefined)}>
          <Maximize />
        </button>
      </div>
      <div ref={viewport} className={"canvas " + background}>
        {failed && <p>无法加载图像，请检查文件和预览目录。</p>}
        <img
          ref={image}
          src={src}
          alt={name}
          hidden={failed}
          onLoad={(e) => {
            setPixels({ width: e.currentTarget.naturalWidth, height: e.currentTarget.naturalHeight });
            setFailed(false);
          }}
          onError={() => setFailed(true)}
          style={scale && pixels ? { width: pixels.width * scale } : { maxWidth: "100%", maxHeight: "100%" }}
        />
      </div>
    </>
  );
}
