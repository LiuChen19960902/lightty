import { ImagePreview, type ImageProps } from "./ImagePreview";

export function SvgSplitPreview(props: ImageProps) {
  // Render SVG via the image decoder so active documents or inline scripts never execute in the main window.
  return <ImagePreview {...props} svg />;
}
