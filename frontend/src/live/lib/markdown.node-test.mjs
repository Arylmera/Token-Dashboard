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
  ]) {
    for (const t of tags(show(bad))) assert.match(t, /^<(p|b|div)>$/, `${bad} gave ${t}`);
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
