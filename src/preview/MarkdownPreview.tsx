import { useDeferredValue, useMemo } from "react";
import type { Text } from "@codemirror/state";
import MarkdownIt from "markdown-it";
import DOMPurify from "dompurify";
import { imageURL } from "../state/workspaceStore";

const markdown = new MarkdownIt({ html: false, linkify: true });
const image = markdown.renderer.rules.image!;
markdown.renderer.rules.image = (tokens, index, options, env, self) => {
  const token = tokens[index];
  const src = typeof env?.url === "string" ? imageURL(String(token.attrGet("src") ?? ""), env.url) : "";
  if (!src) return markdown.utils.escapeHtml(token.content);
  token.attrSet("src", src);
  return image(tokens, index, options, env, self);
};

export default function MarkdownPreview({
  text,
  url,
  external,
}: {
  text: Text;
  url: string;
  external: (url: string) => void;
}) {
  const document = useDeferredValue(text);
  const html = useMemo(
    () =>
      DOMPurify.sanitize(markdown.render(document.toString(), { url }), {
        USE_PROFILES: { html: true },
        FORBID_TAGS: ["style", "form", "input", "iframe"],
        FORBID_ATTR: ["style"],
      }),
    [document, url],
  );
  return (
    <article
      className="markdown"
      onClick={(event) => {
        const link = (event.target as Element).closest("a");
        if (!link) return;
        event.preventDefault();
        const href = link.getAttribute("href") ?? "";
        if (/^https?:\/\//i.test(href)) external(href);
      }}
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}
