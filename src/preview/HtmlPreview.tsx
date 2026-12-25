export function HtmlPreview({ src, title = "HTML Live Preview" }: { src: string; title?: string }) {
  return (
    <iframe
      title={title}
      sandbox="allow-scripts allow-same-origin allow-forms allow-modals"
      src={src}
    />
  );
}
