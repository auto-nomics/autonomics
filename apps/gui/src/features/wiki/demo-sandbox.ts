// The outer frame owns frame-src. An inner srcdoc can run its inline scripts,
// but neither a link nor script navigation can turn it into a network frame.
const policy = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; frame-src 'none'; form-action 'none'; base-uri 'none'";
const head = `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy}"><meta name="viewport" content="width=device-width,initial-scale=1">`;
const sandboxChannel = "wiki-demo";
const controlChannel = "wiki-demo-control";
export { sandboxChannel, controlChannel };

const literal = (value: string) => JSON.stringify(value).replace(/</g, "\\u003c");

/**
 * Build the document a demo runs in. `title` is the attachment's title: it
 * names the exported file and is the only title a demo shows.
 */
export async function buildDemoDocument(source: string, title = "demo"): Promise<string> {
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
  const diagnosticProbe =
    `(()=>{const send=(text)=>{if(!text)return;parent.postMessage({channel:"${sandboxChannel}",type:"console-error",payload:String(text).slice(0,1000)},"*");};` +
    `const orig=console.error.bind(console);` +
    `console.error=(...args)=>{try{send(args.map(a=>a instanceof Error?(a.stack||a.message):typeof a==="string"?a:JSON.stringify(a)).join(" "));}catch{}orig(...args);};` +
    `addEventListener("error",e=>send(e.error?.stack||e.message||"Runtime error"));` +
    `addEventListener("unhandledrejection",e=>send(e.reason?.stack||e.reason?.message||String(e.reason||"Unhandled rejection")));})();`;
  const resizeProbe =
    `(()=>{let last=0;const report=()=>{const root=document.getElementById("demo-root");` +
    `const h=Math.ceil(root?root.getBoundingClientRect().height:document.body.getBoundingClientRect().height);` +
    `if(h>0&&Math.abs(h-last)>=2){last=h;parent.postMessage({channel:"${sandboxChannel}",type:"resize",payload:h},"*");}};` +
    `const ro=new ResizeObserver(report);` +
    `const root=document.getElementById("demo-root");if(root)ro.observe(root);else ro.observe(document.body);` +
    `addEventListener("load",report);requestAnimationFrame(report);})();`;
  const inner = head + "<style>html,body{margin:0;padding:0;overflow:hidden;scrollbar-width:none;background:transparent}html::-webkit-scrollbar,body::-webkit-scrollbar{display:none}body{color:#eef5fa;font-family:system-ui,sans-serif;color-scheme:dark}*{box-sizing:border-box}#demo-root>*{border-radius:0!important;border:0!important;box-shadow:none!important}" +
    // A demo's own heading repeats the attachment's title, which the wiki already
    // shows on the frame; the attachment's title is the only one.
    "#demo-root .ad-heading h1{display:none}" +
    runtime.style.replace(/<\/style/gi, "<\\/style") +
    '</style><body><div id="demo-root"></div><script>for(const code of [' + literal(diagnosticProbe) + "," + literal(runtime.script) + "," + literal(invocation) + "," + literal(resizeProbe) +
    "]){const script=document.createElement('script');script.textContent=code;document.body.append(script)}</script>";
  // The outer document is titled by the attachment, so the tab of an exported
  // file carries the same title as the attachment in the wiki.
  const document = head.replace("<meta charset=\"utf-8\">",
    "<meta charset=\"utf-8\"><title>" + title.replace(/[&<>"]/g, character => `&#${character.charCodeAt(0)};`).slice(0, 200) + "</title>");
  return document + '<style>html,body{margin:0;height:100%;overflow:hidden}iframe{display:block;width:100%;height:100%;border:0}</style>' +
    '<iframe title="Demo document" sandbox="allow-scripts"></iframe><script>' +
    'const frame=document.querySelector("iframe");' +
    'addEventListener("message",event=>{' +
    `if(event.source===parent&&event.data?.channel==="${controlChannel}")frame.contentWindow.postMessage(event.data,"*");` +
    `if(event.source===frame.contentWindow&&event.data?.channel==="${sandboxChannel}")parent.postMessage(event.data,"*");` +
    "});frame.srcdoc=" + literal(inner) + ";</script>";
}
