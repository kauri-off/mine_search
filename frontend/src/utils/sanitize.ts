import DOMPurify from "dompurify";

const purifier = DOMPurify(window);
const SAFE_COLOR = /^(#[0-9a-f]{3,8}|[a-z]+|rgba?\([\d\s.,%]+\))$/i;
const SAFE_DECORATION = /^(none|underline|line-through|blink)( (underline|line-through|blink))*$/;
const SAFE_WEIGHT = /^(normal|bold|[1-9]00)$/;
const SAFE_STYLE = /^(normal|italic)$/;

purifier.addHook("afterSanitizeAttributes", (node) => {
  if (!(node instanceof HTMLElement) || !node.hasAttribute("style")) return;
  const { color, fontWeight, fontStyle, textDecorationLine } = node.style;
  const css: string[] = [];
  if (SAFE_COLOR.test(color)) css.push(`color:${color}`);
  if (SAFE_WEIGHT.test(fontWeight)) css.push(`font-weight:${fontWeight}`);
  if (SAFE_STYLE.test(fontStyle)) css.push(`font-style:${fontStyle}`);
  if (SAFE_DECORATION.test(textDecorationLine)) {
    css.push(`text-decoration-line:${textDecorationLine}`);
  }
  if (css.length > 0) node.setAttribute("style", css.join(";"));
  else node.removeAttribute("style");
});

export function sanitizeChatHtml(html: string): string {
  return purifier.sanitize(html, {
    ALLOWED_TAGS: ["span", "br"],
    ALLOWED_ATTR: ["style"],
    ALLOW_DATA_ATTR: false,
    ALLOW_ARIA_ATTR: false,
  });
}

const SAFE_FAVICON = /^data:image\/(png|jpeg|gif|webp);base64,[a-z0-9+/=\s]+$/i;

export function safeFavicon(src: string | null): string | null {
  return src && SAFE_FAVICON.test(src) ? src : null;
}
