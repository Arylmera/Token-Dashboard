import { Marked } from "marked";

import { resolveWikilinks } from "./wikilinks.js";

// Tags that a note may carry as raw HTML, without attributes. All other raw
// HTML shows as text: a note can come from anyone, and this page can call the
// desktop commands.
const PLAIN_TAGS =
  /&lt;(\/?(?:b|big|blockquote|br|center|code|dd|del|details|div|dl|dt|em|h[1-6]|hr|i|ins|kbd|li|mark|ol|p|pre|q|s|small|span|strong|sub|summary|sup|table|tbody|td|th|thead|tr|u|ul))\s*\/?&gt;/gi;

const rawHtml = (html) =>
  html
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(PLAIN_TAGS, "<$1>");

// A web or mail address, or a path. An `&` before the first slash could be an
// encoded colon.
const safeUrl = (url) => /^(?:https?:|mailto:)/i.test(url) || !/[:&]/.test(url.split(/[/?#]/)[0]);

const marked = new Marked({
  renderer: {
    html: ({ text }) => rawHtml(text),
    // Text that marked marks as escaped is raw: it follows a <kbd> or a <pre>.
    text(token) {
      return token.escaped && !token.tokens ? rawHtml(token.text) : false;
    },
    link(token) {
      return safeUrl(token.href) ? false : this.parser.parseInline(token.tokens);
    },
    image: (token) => (safeUrl(token.href) || /^data:image\//i.test(token.href) ? false : rawHtml(token.text)),
  },
});

/** HTML of a note, safe to put in the page. `index`: see resolveWikilinks. */
export const renderNote = (md, index) => resolveWikilinks(marked.parse(md), index);
