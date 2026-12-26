import { test } from "node:test";
import assert from "node:assert/strict";
import { renderNote } from "./markdown.js";

const none = new Map();
const show = (md, index = none) => renderNote(md, index).trim();

test("renderNote: markdown and plain tags still render", () => {
  assert.equal(show("**a** <kbd>Ctrl</kbd><br/>b & c"), "<p><strong>a</strong> <kbd>Ctrl</kbd><br>b &amp; c</p>");
  assert.match(show("[x](https://a.b/c?d=1&e=2)"), /<a href="https:\/\/a\.b\/c\?d=1/);
  assert.match(show("[x](docs/a%20b.md#c:d)"), /<a href="docs\/a/);
  assert.match(show("![x](data:image/png;base64,AA==)"), /<img src="data:image\/png/);
  assert.match(show("<details>\n<summary>s</summary>\n\ntext\n\n</details>"), /^<details>\n<summary>s<\/summary>/);
});

// Every tag that comes out, with its attributes.
const tags = (html) => html.match(/<[a-z][^>]*>/gi) || [];

test("renderNote: raw HTML brings no active tag and no attribute", () => {
  for (const bad of [
    "<script>alert(1)</script>",
    "text <img src=x onerror=alert(1)> text",
    "<div onclick=alert(1)>x</div>",
    "<b\nonmouseover=alert(1)>x</b>",
    "<svg/onload=alert(1)>",
    "<iframe srcdoc='<script>1</script>'></iframe>",
    "<!-- --><img src=x onerror=alert(1)><!-- -->",
    "<<b>script>alert(1)<</b>/script>",
    "<a href='javascript:alert(1)'>x</a>",
    // After these tags marked passes the text on as it is.
    "a <kbd><img/src=x onerror=alert(1)>",
    "a <code><meta/http-equiv=refresh content=0;url=//evil>",
    "a <pre><div/style=position:fixed;inset:0>",
    "a <script><img/src=x onerror=alert(1)>",
  ]) {
    for (const t of tags(show(bad))) assert.match(t, /^<(p|b|div|kbd|code|pre)>$/, `${bad} gave ${t}`);
  }
});

test("renderNote: a link or image that runs code loses its address", () => {
  for (const url of [
    "javascript:alert(1)", "JaVaScRiPt:alert(1)", "javascript&#58;alert(1)", "javascript&colon;alert(1)",
    "&#106;avascript:alert(1)", "vbscript:x", "data:text/html,<script>1</script>", "<java\tscript:alert(1)>", "file:///c:/x",
  ]) {
    assert.doesNotMatch(show(`[x](${url})`), /href/, url);
    assert.doesNotMatch(show(`![x](${url})`), /<img/, url);
  }
  assert.doesNotMatch(show("<javascript:alert(1)>"), /href/);
  assert.doesNotMatch(show("[x][r]\n\n[r]: javascript:alert(1)"), /href/);
});

test("renderNote: a file name cannot leave the link attribute", () => {
  const index = new Map([["n", 'a" onmouseover="alert(1)<b>.md']]);
  assert.equal(
    show("[[N]]", index),
    '<p><a href="#" class="wikilink" data-rel="a&quot; onmouseover=&quot;alert(1)&lt;b>.md">N</a></p>',
  );
});

test("renderNote: a wikilink in an image text or a title adds no attribute", () => {
  const index = new Map([["n", "n.md"]]);
  for (const md of ["![[[N|onerror=alert(1) x=]]](u)", '[x](u "[[N|onclick=alert(1) x=]]")', "![[[Z|onerror=alert(1)]]](u)"]) {
    for (const t of tags(show(md, index))) assert.doesNotMatch(t, /\son[a-z]+=/i, `${md} gave ${t}`);
  }
});

test("renderNote: no mix of fragments gives an unknown tag", () => {
  const parts = [
    "<", ">", "/", "!--", "-->", "<kbd>", "</kbd>", "<pre>", "<script>", "</script>", "<img/src=x onerror=x>", "<svg/onload=x>",
    "<a href=x>", "</a>", "[", "](", ")", "`", "\\", "\"", "'", "&lt;", "&", " ", "\n", "\n\n", "    ", "# ", "- ", "> ", "|", "|-|", "**", "x",
    "javascript:x", "[[N|", "]]", "<https://a.b>", "![", "<!", "<?", "```", "~~~",
  ];
  const index = new Map([["n", "n.md"]]);
  // What marked, the wikilinks and PLAIN_TAGS may write, attribute by attribute.
  const known =
    /^<(?:\/?[a-z][a-z0-9]*|a href="[^"<>]*"(?: title="[^"<>]*")?|a href="#" class="wikilink" data-rel="n\.md"|img src="[^"<>]*" alt="[^"<>]*"(?: title="[^"<>]*")?|code class="language-[^"<>]*"|ol start="\d+"|t[hd] align="[a-z]+"|span class="wikilink-unresolved" title="unresolved"|input [^<>]*type="checkbox"[^<>]*)>/;
  const active = /^<\/?(?:script|style|iframe|meta|svg|object|embed|form|base|link)\b/;
  let seed = 1;
  const pick = () => parts[(seed = (seed * 48271) % 2147483647) % parts.length];
  for (let i = 0; i < 20000; i++) {
    const md = Array.from({ length: 12 }, pick).join("");
    const html = renderNote(md, index);
    for (const m of html.matchAll(/</g)) {
      const rest = html.slice(m.index);
      assert.ok(known.test(rest) && !active.test(rest), `${JSON.stringify(md)} gave ${rest.slice(0, 80)}`);
    }
  }
});
