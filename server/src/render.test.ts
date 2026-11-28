import { test } from "node:test";
import assert from "node:assert/strict";
import {
  renderDownloadPage,
  renderMarkdownHTML,
  renderSharedDocPage,
  renderPublicPage,
  renderNotFoundPage,
} from "./render.ts";

test("renderMarkdownHTML converts markdown to html", () => {
  const html = renderMarkdownHTML("# Hello\n\n- a\n- b");
  assert.match(html, /<h1>Hello<\/h1>/);
  assert.match(html, /<li>a<\/li>/);
});

test("renderPublicPage embeds title, content, and download link", () => {
  const page = renderPublicPage({
    title: "My <Doc>",
    markdown: "# Hi",
    token: "abc123",
    siteUrl: "https://markie.example.com",
  });
  assert.match(page, /My &lt;Doc&gt;/);
  assert.match(page, /<h1>Hi<\/h1>/);
  assert.match(page, /href="\/s\/abc123\/raw"/);
  assert.match(page, /https:\/\/markie\.example\.com/);
  assert.match(page, /markie:\/\//);
});

test("renderPublicPage offers the manifest primary download", () => {
  const page = renderPublicPage({
    title: "Doc",
    markdown: "# Hi",
    token: "tok",
    siteUrl: "https://markie.example.com",
  });
  assert.match(page, /href="\/download\/mac"/);
  assert.match(page, /Get Markie/);
});

test("renderDownloadPage lists public and planned platforms", () => {
  const page = renderDownloadPage({ siteUrl: "https://markie.example.com" });

  assert.match(page, /Download Markie/);
  assert.match(page, /macOS Apple Silicon/);
  assert.match(page, /Windows x64/);
  assert.match(page, /Not yet/);
  assert.match(page, /\/download\/mac-intel/);
  assert.match(page, /\/download\/windows/);
});

test("the download page offers every track: each desktop build, the web app, and the phone note", () => {
  const page = renderDownloadPage({
    siteUrl: "https://markie.example.com/",
    offered: new Set(["linux-x64", "linux-x64-deb"]),
  });

  for (const href of ["/download/mac", "/download/mac-intel", "/download/windows", "/download/linux", "/download/linux-deb"]) {
    assert.match(page, new RegExp(`href="${href}"`));
  }
  assert.match(page, /Markie for Intel Macs/);
  assert.match(page, /href="https:\/\/markie\.example\.com\/app"/);
  assert.match(page, /phone app for iPhone and Android is in testing/);
});

test("the download page is written for a visitor, not for the release process", () => {
  // It used to print the artifact filename and the internal route on every
  // card, chip each one "Published", and close by explaining that signing and
  // updater feeds were human-gated work. A person who wants a markdown app
  // needs none of that, and some of it reads as a status board left switched on.
  const page = renderDownloadPage({ siteUrl: "https://markie.example.com" });

  for (const leak of [
    /human-gated/i,
    /manifest-driven/i,
    /release surface/i,
    /notariz/i,
    /updater feed/i,
    /public storage/i,
    /Artifact <code>/,
    /Route <code>/,
    /Markie-\*-/,
  ]) {
    assert.doesNotMatch(page, leak, String(leak));
  }
});

test("renderDownloadPage offers every signed build and gates the rest", () => {
  const page = renderDownloadPage({ siteUrl: "https://markie.example.com" });
  const card = (label: string) =>
    page.slice(
      page.lastIndexOf('<section class="platform-card">', page.indexOf(`<h2>${label}</h2>`)),
      page.indexOf("</section>", page.indexOf(`<h2>${label}</h2>`))
    );

  // Both macOS architectures are signed and notarized; Windows is signed by
  // Azure Artifact Signing. All three are downloadable, and a card that offers
  // a download does not also need a badge saying it is available.
  for (const label of ["macOS Apple Silicon", "macOS Intel", "Windows x64"]) {
    assert.doesNotMatch(card(label), /Not yet/, label);
    assert.doesNotMatch(card(label), /class="status"/, label);
  }
  assert.match(card("macOS Intel"), /href="\/download\/mac-intel"/);
  assert.match(card("macOS Intel"), /Download for Intel Mac/);
  assert.match(card("Windows x64"), /href="\/download\/windows"/);
  assert.match(card("Windows x64"), /Download for Windows/);

  // Linux is built and ready, but not offered until the server has seen its
  // first stable feed. Without that the page keeps refusing to link to it.
  assert.match(card("Linux x64"), /Not yet/);
  assert.match(card("Linux x64"), /Coming soon/);
  assert.doesNotMatch(card("Linux x64"), /href="\/download\/linux"/);
});

test("renderDownloadPage offers a ready platform the server says is released", () => {
  const page = renderDownloadPage({
    siteUrl: "https://markie.example.com",
    offered: new Set(["linux-x64", "linux-x64-deb"]),
  });
  assert.match(page, /href="\/download\/linux"/);
  assert.match(page, /Download AppImage/);
  assert.match(page, /href="\/download\/linux-deb"/);
  assert.match(page, /Download \.deb/);
  // Linux packages are not code-signed, so the page no longer says every build is.
  assert.doesNotMatch(page, /Every build is signed/);
});

test("renderPublicPage's Open in Markie deep link carries the token + source", () => {
  const page = renderPublicPage({
    title: "Doc",
    markdown: "# Hi",
    token: "tok123",
    siteUrl: "https://markie.example.com",
  });
  // primary "Open in Markie" → markie://open?token=…&src=… so the app can fetch
  // the shared doc (no account needed) and open it.
  assert.match(page, /href="markie:\/\/open\?token=tok123&amp;src=https%3A%2F%2Fmarkie\.example\.com"/);
  assert.match(page, /class="btn primary"[^>]*>Open in Markie/);
});

test("renderNotFoundPage keeps its install CTA on the stable download route", () => {
  const page = renderNotFoundPage("https://markie.example.com");
  assert.match(page, /not found|no longer|expired/i);
  assert.match(page, /href="https:\/\/markie\.example\.com\/download\/mac"/);
});

test("renderMarkdownHTML keeps an inlined image, which is how a report travels", () => {
  // A document shared as a link carries its screenshots inside it or not at
  // all: the recipient has none of the sender's files. The sanitizer used to
  // strip the src and leave an <img> pointing at nothing.
  const html = renderMarkdownHTML("![shot](data:image/png;base64,iVBORw0KGgo=)");
  assert.match(html, /<img src="data:image\/png;base64,iVBORw0KGgo="/);
});

test("renderMarkdownHTML keeps an inlined SVG chart, drawn inert by <img>", () => {
  const src = `data:image/svg+xml;base64,${Buffer.from('<svg xmlns="http://www.w3.org/2000/svg"/>').toString("base64")}`;
  assert.ok(renderMarkdownHTML(`![chart](${src})`).includes(`<img src="${src}" alt="chart">`));
  assert.doesNotMatch(renderMarkdownHTML(`[chart](${src})`), /href="data:/);
});

test("renderMarkdownHTML still refuses a data: link, which is the actual attack", () => {
  const html = renderMarkdownHTML("[click](data:text/html;base64,PHNjcmlwdD4=)");
  assert.doesNotMatch(html, /href="data:/);
});

test("renderMarkdownHTML drops a javascript: image src as well as a link href", () => {
  assert.doesNotMatch(renderMarkdownHTML("![x](javascript:alert(1))"), /javascript:/);
});

test("renderMarkdownHTML drops javascript: link hrefs", () => {
  const html = renderMarkdownHTML("[click](javascript:alert(1))");
  assert.doesNotMatch(html, /javascript:/);
});

test("renderMarkdownHTML preserves syntax-highlight classes", () => {
  const html = renderMarkdownHTML("```js\nconst a = 1;\n```");
  assert.match(html, /hljs/);
});

test("renderMarkdownHTML preserves KaTeX math output", () => {
  const html = renderMarkdownHTML("$E = mc^2$");
  assert.match(html, /katex/);
});

test("renderMarkdownHTML leaves prices in a shared transcript as text", () => {
  const transcript = [
    "Them: A 150 means you sold you know, $6.\\",
    ...Array.from({ length: 20 }, (_, i) => `Me: line ${i}, nothing about money.\\`),
    "Them: You took a $100 worth of lemons.",
  ].join("\n");
  const html = renderMarkdownHTML(transcript);
  assert.doesNotMatch(html, /katex/);
  assert.match(html, /\$100 worth/);
});

test("renderPublicPage sets a Content-Security-Policy", () => {
  const page = renderPublicPage({ title: "T", markdown: "# H", token: "tok", siteUrl: "https://x.test" });
  assert.match(page, /Content-Security-Policy/);
  assert.match(page, /default-src 'none'/);
});

const SHARED = {
  title: "Q3 Roadmap",
  markdown: "# Q3\n\nplan",
  docId: "doc123",
  siteUrl: "https://markie.test",
  sharedBy: "Dana",
  canEdit: false,
};

test("an invited newcomer is told which address claims the document", () => {
  // claimPendingInvites delivers the doc the moment the address is proven, and
  // no one can sign in without proving it; until now nothing told the reader
  // that, so the obvious move was to copy the text out by hand.
  const page = renderSharedDocPage({ ...SHARED, invitedEmail: "alice@example.com" });
  assert.match(page, /alice@example\.com/);
  assert.match(page, /already be[\s\S]*in your Library/);
});

test("a reader with no pending invite gets no invite instructions", () => {
  // Members and owners already have it; telling them to sign up would be noise.
  const page = renderSharedDocPage({ ...SHARED, invitedEmail: null });
  assert.doesNotMatch(page, /in your Library/);
});

test("an invited address is escaped into the page", () => {
  // The address comes from whatever the sharer typed into the invite box.
  const page = renderSharedDocPage({
    ...SHARED,
    invitedEmail: '"><script>alert(1)</script>',
  });
  assert.doesNotMatch(page, /<script>alert/);
});

test("the shared doc page always offers a way to get Markie", () => {
  const page = renderSharedDocPage({ ...SHARED, invitedEmail: null });
  assert.match(page, /Get Markie/);
});

test("the shared doc page links downloads through the stable site route", () => {
  // Release protocol: never a versioned artifact URL in a page or an email.
  const page = renderSharedDocPage({ ...SHARED, invitedEmail: "alice@example.com" });
  assert.doesNotMatch(page, /Markie-\d+\.\d+\.\d+/);
});

test("no page a reader sees carries an em dash", () => {
  // Kirby's rule, and it had leaked into three live surfaces: the shared-doc
  // footer, the invite line, and the download page.
  const pages = [
    renderDownloadPage({ siteUrl: "https://markie.example.com" }),
    renderPublicPage({
      title: "Doc",
      markdown: "# Hi",
      token: "tok",
      siteUrl: "https://markie.example.com",
    }),
    renderNotFoundPage("https://markie.example.com"),
  ];
  for (const page of pages) assert.doesNotMatch(page, /—/);
});

test("renderMarkdownHTML plays a clip instead of drawing a broken picture", () => {
  // Markdown has one embed syntax and it is the image one, so a video arrives
  // as ![](clip.mp4) and remark makes an <img> of it.
  const html = renderMarkdownHTML("![clip](https://example.com/clip.mp4)");
  assert.match(html, /<video src="https:\/\/example\.com\/clip\.mp4" controls/);
  assert.doesNotMatch(html, /<img/);
});

test("renderMarkdownHTML plays audio the same way", () => {
  assert.match(renderMarkdownHTML("![t](https://example.com/a.mp3)"), /<audio /);
});

test("renderMarkdownHTML leaves a picture a picture", () => {
  assert.match(renderMarkdownHTML("![p](https://example.com/a.png)"), /<img /);
});

// A document's own HTML is parsed and then sanitized, in that order. The
// public page is where this matters most: it is served to strangers.
test("renderMarkdownHTML keeps the inline HTML the rich editor writes", () => {
  const html = renderMarkdownHTML(
    [
      'a <mark style="background-color: #ff0">lit</mark> word, an <u>under</u> one,',
      'and a <span style="color: red">red</span> one.',
      "",
      '<p style="text-align: center">centred</p>',
      "",
      '<img src="https://example.com/shot.png" alt="beside" width="240">',
      "",
      '<video src="https://example.com/clip.mp4" width="320" controls></video>',
    ].join("\n")
  );
  assert.match(html, /<mark style="background-color: #ff0">lit<\/mark>/);
  assert.match(html, /<u>under<\/u>/);
  assert.match(html, /<span style="color: red">red<\/span>/);
  assert.match(html, /<p style="text-align: center">centred<\/p>/);
  assert.match(html, /<img src="https:\/\/example.com\/shot.png" alt="beside" width="240">/);
  assert.match(html, /<video src="https:\/\/example.com\/clip.mp4" width="320" controls>/);
});

test("renderMarkdownHTML drops raw HTML that could run, frame, or call out", () => {
  const html = renderMarkdownHTML(
    [
      "<script>alert(1)</script>",
      "",
      '<img src="https://example.com/x.png" onerror="alert(1)">',
      "",
      '<iframe src="https://example.com"></iframe>',
      "",
      "<style>body{display:none}</style>",
      "",
      '<a href="javascript:alert(1)">no</a>',
      "",
      '<form action="https://example.com"><input name="x"></form>',
    ].join("\n")
  );
  assert.doesNotMatch(html, /<script/);
  assert.doesNotMatch(html, /alert\(1\)/);
  assert.doesNotMatch(html, /onerror/);
  assert.doesNotMatch(html, /<iframe/);
  assert.doesNotMatch(html, /<style/);
  assert.doesNotMatch(html, /display:none/);
  assert.doesNotMatch(html, /javascript:/);
  assert.doesNotMatch(html, /<form/);
  // The picture itself stays, minus the handler.
  assert.match(html, /<img src="https:\/\/example.com\/x.png">/);
});

test("renderMarkdownHTML draws a video link alone on its line as a linked thumbnail", () => {
  const html = renderMarkdownHTML("https://www.youtube.com/watch?v=dQw4w9WgXcQ\n\nSee https://youtu.be/dQw4w9WgXcQ inline.");
  assert.match(html, /<p class="markie-embed"><a href="https:\/\/www.youtube.com\/watch\?v=dQw4w9WgXcQ"><img src="https:\/\/i.ytimg.com\/vi\/dQw4w9WgXcQ\/hqdefault.jpg" alt="Watch on YouTube"/);
  // A share page runs no script and frames nothing, so the card is a picture
  // that goes to the video; the sentence link stays a link.
  assert.doesNotMatch(html, /<iframe/);
  assert.match(html, /See <a href="https:\/\/youtu.be\/dQw4w9WgXcQ">https:\/\/youtu.be\/dQw4w9WgXcQ<\/a> inline/);
});

test("a local media reference is rewritten when the document has it, and only then", () => {
  const md = "![a](shots/a.png)\n\n![b](b.png)\n\n![](clip.mp4)\n\n![](https://x.test/c.png)\n\n<img src=\"d.png\">\n";
  const html = renderMarkdownHTML(md, {
    assetUrlFor: (ref) => (["shots/a.png", "clip.mp4", "d.png"].includes(ref) ? `/d/1/assets?ref=${encodeURIComponent(ref)}` : null),
  });
  assert.match(html, /src="\/d\/1\/assets\?ref=shots%2Fa\.png"/);
  assert.match(html, /src="b\.png"/);
  assert.match(html, /<video[^>]*src="\/d\/1\/assets\?ref=clip\.mp4"/);
  assert.match(html, /src="https:\/\/x\.test\/c\.png"/);
  assert.match(html, /src="\/d\/1\/assets\?ref=d\.png"/);
});

test("a percent-encoded reference matches its decoded form", () => {
  const html = renderMarkdownHTML("![](my%20shot.png)\n", { assetUrlFor: (ref) => (ref === "my shot.png" ? "/d/1/assets?ref=my%20shot.png" : null) });
  assert.match(html, /src="\/d\/1\/assets\?ref=my%20shot\.png"/);
});

test("renderMarkdownHTML rewrites a document link the reader may follow and mutes one they may not", () => {
  const html = renderMarkdownHTML("[plan](plan.md) [secret](notes/secret.md) [free](other.md) [web](https://x.test/a.md)", {
    docLinkFor: (ref) => (ref === "plan.md" ? { href: "/d/target-1" } : ref === "notes/secret.md" ? { muted: true } : null),
  });
  assert.match(html, /<a href="\/d\/target-1">plan<\/a>/);
  assert.match(html, /<a class="doc-link-muted" title="This document isn(?:'|&#x27;)t shared with you\.">secret<\/a>/);
  assert.match(html, /<a href="other\.md">free<\/a>/);
  assert.match(html, /<a href="https:\/\/x\.test\/a\.md">web<\/a>/);
});

test("renderMarkdownHTML looks a document link up by its decoded reference without query or fragment", () => {
  const seen: string[] = [];
  renderMarkdownHTML("[a](my%20plan.md#top) [b](b.md?x=1)", {
    docLinkFor: (ref) => {
      seen.push(ref);
      return null;
    },
  });
  assert.deepEqual(seen, ["my plan.md", "b.md"]);
});

test("the shared and public pages carry the muted link style and thread docLinkFor through", () => {
  const shared = renderSharedDocPage({
    title: "t",
    markdown: "[x](x.md)",
    docId: "d1",
    siteUrl: "https://markie.example.com",
    canEdit: false,
    docLinkFor: () => ({ muted: true }),
  });
  assert.match(shared, /doc-link-muted \{/);
  assert.match(shared, /<a class="doc-link-muted" title="This document isn(?:'|&#x27;)t shared with you\.">x<\/a>/);
  const pub = renderPublicPage({
    title: "t",
    markdown: "[x](x.md)",
    token: "tok",
    siteUrl: "https://markie.example.com",
    docLinkFor: () => ({ href: "/s/other" }),
  });
  assert.match(pub, /<a href="\/s\/other">x<\/a>/);
});

test("an author's own class does not survive sanitize, but a muted doc link's does", () => {
  // The className array is filtered rather than dropped, so an emptied list
  // still serializes as class="": harmless (it selects nothing), but worth
  // pinning down so a future schema change that widens it again is caught.
  const authored = renderMarkdownHTML('<a class="btn primary" href="https://x.test">x</a>');
  assert.match(authored, /<a(?: class="")? href="https:\/\/x\.test">x<\/a>/);
  assert.doesNotMatch(authored, /class="btn/);

  const muted = renderMarkdownHTML("[secret](notes/secret.md)", {
    docLinkFor: () => ({ muted: true }),
  });
  assert.match(muted, /<a class="doc-link-muted" title="This document isn(?:'|&#x27;)t shared with you\.">secret<\/a>/);
});

test("an author cannot borrow the muted class on a link the plugin leaves alone", () => {
  // A scheme href never reaches isLocal's local-only path; the scrub has to
  // run before that check, not inside it.
  const html = renderMarkdownHTML(
    '<a class="doc-link-muted" href="https://evil.example">the plan</a>',
    { docLinkFor: () => null }
  );
  assert.doesNotMatch(html, /doc-link-muted/);
  assert.match(html, /<a(?: class="")? href="https:\/\/evil\.example">the plan<\/a>/);
});

test("an author cannot borrow the muted class when no docLinkFor is passed at all", () => {
  const html = renderMarkdownHTML('<a class="doc-link-muted" href="https://evil.example">the plan</a>');
  assert.doesNotMatch(html, /doc-link-muted/);
  assert.match(html, /<a(?: class="")? href="https:\/\/evil\.example">the plan<\/a>/);
});

test("an anchor the plugin actually mutes gets exactly one doc-link-muted, even when the author supplied one", () => {
  const html = renderMarkdownHTML('<a class="doc-link-muted" href="notes/secret.md">x</a>', {
    docLinkFor: (ref) => (ref === "notes/secret.md" ? { muted: true } : null),
  });
  assert.equal((html.match(/doc-link-muted/g) ?? []).length, 1);
  assert.match(html, /<a class="doc-link-muted" title="This document isn(?:'|&#x27;)t shared with you\.">x<\/a>/);
});

test("an author's class does not survive onto a link the plugin rewrites to a resolved href", () => {
  const html = renderMarkdownHTML('<a class="doc-link-muted" href="plan.md">x</a>', {
    docLinkFor: (ref) => (ref === "plan.md" ? { href: "/d/target-1" } : null),
  });
  assert.doesNotMatch(html, /doc-link-muted/);
  assert.match(html, /<a(?: class="")? href="\/d\/target-1">x<\/a>/);
});

test("a picture on a document page enlarges with no script, and one in a link stays the link's", () => {
  const page = renderPublicPage({
    title: "Pics",
    markdown: 'Look: ![A chart](https://x.test/chart.png) here.\n\n[![Linked](https://x.test/b.png)](https://x.test/)\n\n<img src="https://x.test/c.png" alt="" onclick="alert(1)">\n',
    token: "tok",
    siteUrl: "https://markie.test",
  });
  // A visually hidden checkbox, labelled by the picture and by its enlarged
  // copy, all phrasing content, so the paragraph stays one paragraph.
  assert.match(page, /<p>Look: <span class="markie-zoom"><input type="checkbox" id="markie-zoom-1" class="markie-zoom-toggle" aria-label="Enlarge picture: A chart"><label for="markie-zoom-1" class="markie-zoom-thumb"><img src="https:\/\/x.test\/chart.png" alt="A chart"><\/label><label for="markie-zoom-1" class="markie-zoom-full" aria-hidden="true"><img src="https:\/\/x.test\/chart.png" alt=""><\/label><\/span> here.<\/p>/);
  assert.match(page, /<a href="https:\/\/x.test\/"><img src="https:\/\/x.test\/b.png" alt="Linked"><\/a>/);
  assert.match(page, /id="markie-zoom-2"[^>]*aria-label="Enlarge picture"/);
  assert.doesNotMatch(page, /onclick|<script/);
  assert.match(page, /\.markie-zoom-toggle:checked ~ \.markie-zoom-full/);
  // The plain renderer, used outside the pages, is unchanged.
  assert.doesNotMatch(renderMarkdownHTML("![a](https://x.test/a.png)"), /markie-zoom/);
});

test("a shared document cannot lift a block over the page: no fixed, absolute or sticky position and no z-index", () => {
  const html = renderMarkdownHTML([
    '<div style="position:fixed;inset:0;z-index:2147483647;background:#fff">Session expired</div>',
    '<span style="POSITION : Absolute ; color: red">a</span>',
    '<p style="position: sticky; text-align: center">b</p>',
    '<div style="posit\\69 on:fixed">c</div>',
    '<div style="position/**/:fixed">d</div>',
    '<span style="position: relative; top: 2px; color: blue">e</span>',
    '<mark style="background-color: yellow">f</mark>',
  ].join("\n\n"));
  assert.doesNotMatch(html, /position:\s*(fixed|absolute|sticky)/i);
  assert.doesNotMatch(html, /z-index/i);
  assert.doesNotMatch(html, /posit\\|\/\*/);
  assert.match(html, /style="inset:0; background:#fff"/);
  assert.match(html, /style="color: red"/);
  assert.match(html, /style="text-align: center"/);
  assert.match(html, /style="position: relative; top: 2px; color: blue"/, "a harmless style is untouched");
  assert.match(html, /style="background-color: yellow"/);
});

test("math still renders with its inline styles after the style filter", () => {
  const html = renderMarkdownHTML("$$\\frac{a}{b} + \\sqrt[3]{x}$$");
  assert.match(html, /class="katex/);
  assert.match(html, /style="[^"]*(height|vertical-align)/);
});
