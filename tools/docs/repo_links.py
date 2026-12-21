"""MkDocs hook: links from docs/ to files elsewhere in the repository work on
GitHub but not in the built site, so point them at GitHub there."""
import posixpath
import re

LINK = re.compile(r"\]\((\.\./[^)\s#]*)(#[^)\s]*)?\)")


def on_page_markdown(markdown, page, config, files):
    folder = posixpath.join("docs", posixpath.dirname(page.file.src_uri))

    def fix(m):
        target = posixpath.normpath(posixpath.join(folder, m.group(1)))
        if target == "docs" or target.startswith("docs/"):
            return m.group(0)
        kind = "tree" if m.group(1).endswith("/") else "blob"
        return f"]({config['repo_url'].rstrip('/')}/{kind}/main/{target}{m.group(2) or ''})"

    return LINK.sub(fix, markdown)
