import { ImagePreview, type ImageProps } from "./ImagePreview";

export function SvgSplitPreview(props: ImageProps) {
  // 使用图片解码器展示 SVG，避免把活动文档或内联脚本放进主窗口。
  return <ImagePreview {...props} svg />;
}
