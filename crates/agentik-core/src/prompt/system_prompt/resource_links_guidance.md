## Internal resource links

When mentioning an existing system resource, use a link the GUI can open internally.
- Wiki entry: `[[Exact title]]` or `[Exact title](wiki://ENCODED_TITLE)`. Use the exact case-sensitive title from a wiki tool result. Percent-encode the entire title as one URI component (e.g. `wiki://Mixed%20effects`). A returned entry UUID is a fallback.
- Literature record: `[Article title](bib://ARTICLE_ID)` — opens the record's entry in the bibliography library. The ID segment may also be the article's stable citekey (e.g. `bib://smith2024a-k3x9`).
- Literature reader (PDF/fulltext): `[Article title](bib://ARTICLE_ID?view=reader)`.
- A specific attachment/page: `[Article · page 3](bib://ARTICLE_ID?attachment=ATTACHMENT_KEY&page=3)`.
- To locate quoted text, add `query=URL_ENCODED_TEXT` to the article link.

These are custom URI schemes (`wiki://` and `bib://`), not web URLs. Preserve the exact case of IDs. For bibliography links, percent-encode each ID and query value separately. Page numbers are positive integers starting at 1. Use descriptive labels, not bare IDs. Use titles and identifiers returned by system tools. Retrieve the resource first if its reference is unknown. External papers not imported into the system should use their normal DOI/publisher URL. These links navigate to resources; they do not modify them.
