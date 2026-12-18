import * as monaco from "monaco-editor";

if (
  !monaco.languages.getLanguages().some((language) => language.id === "latex")
) {
  monaco.languages.register({ id: "latex", extensions: [".tex", ".bib"] });
  monaco.languages.setMonarchTokensProvider("latex", {
    tokenizer: {
      root: [
        [/%.*/, "comment"],
        // `\cite`, `\citep[...]{a, b}` …: the command, then its keys.
        [/\\[a-zA-Z@]*cite[a-zA-Z@]*\*?/i, "keyword.cite", "@cite"],
        [/\\[a-zA-Z@]+\*?/, "keyword"],
        [/[{}]/, "delimiter.bracket"],
        [/\$[^$]*\$/, "string"],
        [/@[a-zA-Z]+/, "keyword"],
      ],
      cite: [
        [/\s+/, "white"],
        [/\[/, "@brackets", "@citeArg"],
        [/\{/, { token: "delimiter.cite", next: "@citeKeys" }],
        // Anything else: an ordinary command after all.
        [/./, { token: "", next: "@pop" }],
      ],
      citeArg: [
        [/\[/, ""],
        [/\]/, "@brackets", "@pop"],
      ],
      citeKeys: [
        [/[^{},\s]+/, "string.cite.key"],
        [/,/, "delimiter.cite"],
        [/\{/, { token: "delimiter.cite", next: "@push" }],
        [/\}/, { token: "delimiter.cite", next: "@pop" }],
      ],
    },
  });
  monaco.languages.setLanguageConfiguration("latex", {
    comments: { lineComment: "%" },
    brackets: [
      ["{", "}"],
      ["[", "]"],
      ["(", ")"],
    ],
    autoClosingPairs: [
      { open: "{", close: "}" },
      { open: "[", close: "]" },
      { open: "(", close: ")" },
    ],
  });
}
