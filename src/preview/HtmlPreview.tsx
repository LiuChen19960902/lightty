export function HtmlPreview({ src }: { src: string }) {
  return (
    <iframe
      title="HTML 实时预览"
      sandbox="allow-scripts allow-same-origin allow-forms allow-modals"
      src={src}
    />
  );
}
