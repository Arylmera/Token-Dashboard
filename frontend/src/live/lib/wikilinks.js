const attr = (s) => s.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

/** Replace [[Name]] / [[Name|alias]] in rendered HTML with anchors carrying
 *  data-rel when the name resolves against the index, else a dim span.
 *  `index` maps lowercased note name -> vault-relative path. Pure. */
export function resolveWikilinks(html, index) {
  // Whole tags match first and stay: a link must not start or end in one.
  return html.replace(/<[^>]*>|\[\[((?:<[^>]*>|[^\]|<])+)(?:\|((?:<[^>]*>|[^\]<])+))?\]\]/g, (m, name, alias) => {
    if (!name) return m;
    const key = name.trim().toLowerCase();
    const label = (alias ?? name).trim();
    const rel = index.get(key);
    if (rel) {
      return `<a href="#" class="wikilink" data-rel="${attr(rel)}">${label}</a>`;
    }
    return `<span class="wikilink-unresolved" title="unresolved">${label}</span>`;
  });
}
