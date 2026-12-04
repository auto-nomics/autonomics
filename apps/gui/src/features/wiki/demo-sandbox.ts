// The outer frame owns frame-src. An inner srcdoc can run its inline scripts,
// but neither a link nor script navigation can turn it into a network frame.
const policy = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; frame-src 'none'; form-action 'none'; base-uri 'none'";
const head = `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy}"><meta name="viewport" content="width=device-width,initial-scale=1">`;
const sandboxChannel = "wiki-demo";
const controlChannel = "wiki-demo-control";
export { sandboxChannel, controlChannel };

const literal = (value: string) => JSON.stringify(value).replace(/</g, "\\u003c");

export async function buildDemoDocument(source: string): Promise<string> {
  if (!source.trim()) throw new Error("The demo source is empty.");
  if (new TextEncoder().encode(source).length > 256 * 1024) throw new Error("The demo source exceeds 256 KiB.");
  const [{ transform }, runtime] = await Promise.all([
    import("sucrase"),
    import("virtual:wiki-demo-runtime"),
  ]);
  const { code } = transform(source, {
    transforms: ["typescript", "jsx", "imports"],
    jsxRuntime: "automatic",
    production: true,
  });
  const invocation = "window.runWikiDemo(function(require,module,exports){\n" + code.replace(/^#![^\n]*\n/, "") + "\n});";
  const inner = head + "<style>body{margin:0;padding:16px;background:#0b1620;color:#eef5fa;font-family:system-ui,sans-serif;color-scheme:dark}*{box-sizing:border-box}" +
    runtime.style.replace(/<\/style/gi, "<\\/style") +
    '</style><body><div id="demo-root"></div><script>for(const code of [' + literal(runtime.script) + "," + literal(invocation) +
    "]){const script=document.createElement('script');script.textContent=code;document.body.append(script)}</script>";
  return head + '<style>html,body{margin:0;height:100%;overflow:hidden}iframe{display:block;width:100%;height:100%;border:0}</style>' +
    '<iframe title="Demo document" sandbox="allow-scripts"></iframe><script>' +
    'const frame=document.querySelector("iframe");' +
    'addEventListener("message",event=>{' +
    `if(event.source===parent&&event.data?.channel==="${controlChannel}")frame.contentWindow.postMessage(event.data,"*");` +
    `if(event.source===frame.contentWindow&&event.data?.channel==="${sandboxChannel}")parent.postMessage(event.data,"*");` +
    "});frame.srcdoc=" + literal(inner) + ";</script>";
}
