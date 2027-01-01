# Changelog

All notable changes to Markie are recorded here. Entries are written for the
people using the app, not for the diff.

This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.10.6] - 2027-01-01

Apple Silicon Macs only. Intel Macs, Windows and Linux stay on 0.10.3.

### Fixed

- **Typing in new and open documents.** If your Mac beeped instead of typing
  even though Paste still worked, Markie now returns the keyboard to the
  editor when you open a document, switch back to Markie or click in the window.

If you're updating from 0.10.3, this release also includes the paste, Recent,
search and Word improvements from 0.10.4 and 0.10.5 below.

## [0.10.5] - Early access

Apple Silicon Macs only. Markie for Intel Macs, Windows and Linux stay on
0.10.3.

### Fixed

- **Paste into a new Markdown document.** Markie recognizes more plain text
  and Markdown clipboard formats. Pasting a quote, list or heading into an
  empty document no longer adds blank lines above it, and the cursor lands
  at the end. If Markie can't read the text, it tells you.
- ⌘N opens the new document chooser even when Recent is empty.
- Shared documents stay read-only for viewers in Source and Split.

## [0.10.4] - Early access

Apple Silicon Macs only. Markie for Intel Macs, Windows and Linux stay on
0.10.3.

### Changed

- **Recent goes past 200 documents.** Keep scrolling to see older files,
  or filter by name, folder or type to find them directly. Markie loads
  previews near the visible rows to keep scrolling smooth.
- **Word documents open and edit faster.** Page view shows section headers,
  footers and page numbers. Typing in a long document updates the affected
  text without laying out every page again.
- **Edit more Word files.** A footnote or text box that Markie can't edit
  can stay protected while you make changes to the rest of the document.

### Fixed

- Search finds older exact filename matches and can look inside Word 97
  files.
- A damaged Word, RTF or OpenDocument file is less likely to interrupt
  work on your other documents.
- The Markie MCP connector reconnects after an app restart and works with
  older supported Node versions.

## [0.10.3] - 2026-12-08

Every platform: Apple Silicon Macs, Intel Macs, Windows and Linux.

### Added

- **Settings files and READMEs open as plain text.** `.ini`, `.cfg` and
  `.toml` files, and a `README` or `LICENSE` file with no extension, open in
  Markie from File > Open, a drop, Browse or a link in a document. Saving
  keeps their encoding and line endings exactly as they were. `README.md`
  still opens as Markdown, and Markie never becomes their default app.
- **Find a Cloud document by who shared it.** On the Cloud page, type the
  name of the person who shared a document with you to find it.
- **Agents can share a Cloud document with a person.** The Markie MCP has a
  new tool, `markie_cloud_invite`, that shares a file already in Markie Cloud
  with someone by email, as a viewer or an editor. Markie asks you to confirm
  every invite, and the file must be synced first.

### Crash and error reports

- **Markie now tells us when it crashes.** The desktop apps send a short
  report when they crash or hit an error: the error, where in Markie's own
  code it happened, the app version and your system. Never your documents,
  their names or paths, or your account. To stop it, switch off "Send crash
  and error reports" in Settings. Markie on the web sends nothing.

### Fixed

- **The Claude Code plugin finds Markie on Apple Silicon Macs.** Agents set
  up with the Markie plugin said "Markie isn't running" when asked to put a
  document in Markie Cloud, even with Markie open. They now reach the app.
  Agents set up from Markie's Agents dialog were not affected.
- **Tab-separated files open as a table on Intel Macs, Windows and Linux.**
  A `.tsv` file opened from File > Open or Browse now shows as a table, as a
  `.csv` does.
- **A link to a README or settings file opens it in Markie.** Before, Markie
  showed the file in Finder or Explorer instead.

## [0.10.2] - 2026-12-07

Apple Silicon Macs only. Markie for Intel Macs, Windows and Linux stay on
0.10.0.

### Fixed

- **Share menus open on top.** In the Share dialog, the list of people that
  appears as you type a name, the Viewer and Editor menu, General access and
  each person's access menu were drawn under the rows below them, so their
  choices were hidden and clicks could land on the wrong thing. They now
  open over the rest of the dialog.

## [0.10.1] - 2026-12-02

Apple Silicon Macs only. Markie for Intel Macs, Windows and Linux stay on
0.10.0.

### Fixed

- **Markdown keeps the view you chose.** After you opened a plain text file,
  which shows as source, the next Markdown file opened in source too.
  Markdown files now open in the view you last picked for Markdown, and a
  text, CSV or very large file no longer changes it.

## [0.10.0] - 2026-11-28

### A new Markie for Apple Silicon Macs

- **Markie on Apple Silicon is now a native app.** It was rebuilt from the
  ground up in Rust, with no web browser inside. It looks and works like the
  Markie you know, and it updates itself into place: your documents,
  settings, sign-in and Library carry over, and it stays at
  `/Applications/Markie.app`.
- **Much faster with big files.** A 100 MB Markdown file opens in about a
  third of a second and saves in about a tenth, roughly four to five times
  faster than before. The app itself is a fraction of the old size.
- **Intel Macs keep the Markie they have**, now called Markie for Intel Macs.
  It updates itself as before, and the download page has its own button for
  it.
- **Windows and Linux** carry the changes below.

### Added

- **Markdown styles.** Settings, Appearance now has a Markdown style beside
  the colour templates: how headings, lists, tables, quotes, code, dividers,
  pictures and links are drawn. Spacious is the look Markie has always had,
  and Compact, Classic, Technical, Editorial and Minimal are new. Each new
  one comes with its own fonts for text, headings and code, from the fonts
  that ship with Markie, and works with any template's colours, light or
  dark. A font you choose yourself is still the one used.
- **Build your own style.** Customize opens an editor with a live preview of
  a sample document. Change one element at a time (table borders, list
  markers, numbering, heading rules, numbered sections, fonts, spacing and
  more), then save it under a name. Saved styles follow your account to your other computers.
- **Readers see my look.** In Share, the owner of a document can pin their
  theme and Markdown style to it. Everyone it is shared with, and anyone
  with its public link, then reads it that way on the web, the desktop and
  the phone, in the same fonts, the code font included. HTML and PDF exports
  are drawn in the style too.
- **Twenty fonts come with Markie.** Settings, Appearance now offers Inter,
  Atkinson Hyperlegible, Literata, Fraunces, JetBrains Mono and fifteen more,
  each shown in its own face. A document set in one looks the same on another
  computer, on a shared link and on the phone. They are all open-licensed.
- **A font for code.** Choose the monospace font code blocks use, beside the
  body and heading fonts.
- **Use a font from your computer.** Settings can list the fonts installed on
  your computer. One of those shows only there: a shared link or another
  person sees a similar font that comes with Markie.
- **Word files keep their look when a font is missing.** A document set in
  Calibri, Cambria, Arial, Times New Roman, Courier New or Georgia opens in a
  font with the same letter widths when yours is not installed, so lines and
  pages break where they did. Saving keeps the font name the file had.
- **Fonts inside a Word file are shown.** When a Word file carries its own
  fonts, Markie shows its text in them, and keeps them when you save.

### Changed

- **PDF and HTML exports use your fonts.** An export is set in the body,
  heading and code fonts you chose, and carries the fonts it needs inside it.
- The font menu in Word, RTF and OpenDocument files lists the document's own
  fonts first, then the fonts that come with Markie, then the ones installed.
- A CSV file now opens as a spreadsheet: column letters across the top and row
  numbers down the side, a frozen bold header row, a gridline on every cell, and
  an empty sheet carrying on to the edges of the window. The first cell is
  selected when the file opens. A name box shows the selected cell (B4) and a
  formula bar beside it shows the whole value; type there to edit the cell, or
  type a cell's name in the name box to go to it. Drag or Shift click to select a
  block and the status bar shows its Sum, Average and Count. Click a letter to
  select a column, a number to select a row. The file's name is the sheet tab at
  the bottom.
- A CSV's values are drawn the way a spreadsheet draws them: numbers, money,
  percents and dates line up on the right, negative numbers are red (accounting
  brackets count), TRUE and FALSE sit in the middle, and a web address is a link
  (hold Command or Ctrl to open one while editing). This is display only. The
  file keeps exactly what was typed.
- Click a header to sort a CSV and type in the filter box to narrow its rows;
  neither changes the file. A Table / Text switch shows the file's own text. The
  same sheet draws a shared CSV on a web link and on the phone, read-only there.
  TSV files open the same way.
- Editing a CSV writes CSV. Change a cell, add or delete rows and columns, and the
  file keeps its delimiter (comma, semicolon, tab), its quoting, its line endings,
  its BOM and its trailing newline; only the cells you changed are rewritten.
  Markie no longer turns a CSV into a Markdown table on the way in and back on
  save, which used to rewrite the whole file.

## [0.9.7] - 2026-11-20

### Added

- **You choose who can share with you.** The first time someone shares a
  document with you, it waits in Requests at the top of your Cloud list until
  you accept them. Accept once and their later shares arrive straight away.
  You can also decline a request or block the sender. Settings, Account lists
  the people you accepted and the people you blocked, and you can remove or
  unblock them there. People who already shared with you are accepted for you.
- **Sign in with Apple.** On the desktop app and on markiedocs.com you can
  now choose Continue with Apple, under Continue with Google. If your Apple
  ID's email already has a Markie account, Markie asks you to sign in with an
  email code and link Apple in Settings. Accounts never merge on their own.
- **Link Apple IDs to your account.** In Settings, Account, Manage linked
  sign-ins, choose Link Apple sign-in. One Markie account can hold several
  Apple IDs and several Google accounts, and each can be unlinked.

### Changed

- **Linked sign-ins say which account each one is.** A Google or Apple
  sign-in linked from now on shows its email address, such as
  "Google: you@example.com", so two of the same kind are easy to tell apart.
  If you use Hide My Email, you see the address Apple made for Markie. Sign-ins
  linked before keep their old name.
- **New accounts from Google or Apple need a verified email.** If the
  provider hasn't verified the account's email, Markie says so and makes no
  account. Verify the email with Google or Apple, or sign in with an email
  code.
- **Sharing shows who hasn't accepted yet.** In the share dialog, a person
  who hasn't accepted you yet shows as "Waiting for them to accept".

## [0.9.6] - 2026-11-13

### Changed

- **Copied links point to markiedocs.com.** Copy link in the share dialog, Copy
  private link in the Library, and the links Markie gives AI agents now name
  markiedocs.com, where shared documents are read. Links copied before still
  open.

### Fixed

- **Links between your synced pages work right away.** A page that links to
  another of your pages now uploads those links on its first sync. Pages that
  point to a file you just uploaded pick it up at once, instead of up to ten
  minutes later.
- **Links between shared pages open on the web.** On markiedocs.com, a link from
  one shared page to another opens that page for anyone allowed to read it,
  instead of the Library. A link the reader can't open shows as muted, with a
  note saying why.
- **A public page only publishes links its owner added.** Someone removed from
  a document can no longer use a page they still edit to read that document's
  new public link.

## [0.9.5] - 2026-11-04

### Added

- **Long documents show their outline at the left edge.** A document with a few
  headings that runs past a screen and a half gets a column of short dashes, one
  per heading, with the part you are reading picked out. Slide the pointer along
  them and each dash grows like the Dock while a card beside it shows the
  section's title and first lines. Click to jump there. It works in the rich
  view, the source view and on markiedocs.com.
- **Math and tables while you edit together.** In a live session, formulas show
  rendered as you type. Click one to edit its source; multi-line math keeps its
  line breaks. Table columns keep their alignment through live edits.
- **Older OpenDocument files open.** ODT files from TextEdit, OpenOffice and
  LibreOffice that use lists, tables or rich styles now open to read, with their
  headings, lists, tables and formatting, instead of being refused.
- **Export to Word, RTF, OpenDocument and plain text.** The Export menu now
  lists every format under Export as: PDF, HTML, Word (.docx), RTF, OpenDocument
  (.odt) and plain text. A plain-text file can be exported as Markdown instead.
  Word keeps headings, bold, italic, lists, links and tables. RTF and ODT keep
  the text and its formatting; a table there becomes tab-separated rows and a
  link shows its address after the text. Your document is not changed.

### Changed

- **Copy all moved to the top bar.** It sits beside Export as an icon, instead
  of floating in the corner of the page where Find also opens.
- **Shared documents open to read on the web.** A shared link opens the
  document for reading first, with Edit one click away.
- **Markie runs on Electron 42**, with its latest security fixes.

### Fixed

- **Live editing no longer rewrites a file's front matter.** Opening a synced
  file live in the rich view could turn its front matter into a heading and drop
  raw HTML and comments when it saved. The file on disk now keeps its own front
  matter, HTML and comments, and front matter no longer shows as a heading in a
  live session.
- **A live session never writes over a newer copy.** Markie refuses to save a
  live session's text over a stored copy that session never held, and never
  drops a formula or the starting text of a session silently.
- **Embedded pictures stay pictures.** An SVG or other embedded (`data:`) image
  in the rich editor no longer turns into escaped text when you save.
- **Older Markie versions stay out of sessions they would damage.** A version
  that cannot carry math or front matter edits its own copy instead of joining
  that live session.

## [0.9.4] - 2026-11-02

### Added

- **Interactive documents can do much more.** A Darkmown `.wd` can now show and
  hide blocks with `:if`, repeat a block for each row of a list with `@loop`, add
  numbers and join text with `+`, format values such as `{ price | money }`, and
  change a list from a button. Task lists show as read-only boxes. All of it still
  runs inside the offline sandbox, after you choose Trust this document.
- **Agents can check a `.wd` before handing it to you.** The new `markie_check_wd`
  tool compiles a document the way the preview does and reports what will not work.

### Changed

- **Updated the bundled Darkmown to 2.13.0**, which includes its latest security
  fixes. The preview now also tells you when a `{ name }` matches nothing.
- **Markie opens an empty page.** A launch with no file used to open a sample
  document. It now opens a blank page ready to type in.

### Fixed

- **Documents shared with you as a viewer no longer open blank.** A document
  shared from the Cloud page, the phone or an agent opened to an empty page
  marked LIVE until its owner had opened it in Markie. It now shows the synced
  copy, read-only, and goes live once the owner has opened it.
- **Prices no longer turn into equations.** A transcript that mentioned "$6" and
  later "$100" showed everything between them as one long line that ran off the
  page in exports, PDFs, version history and shared pages. Math in `$...$` now
  has to look like math: `$x^2$` still works, prices stay text.
- **Long links wrap on shared pages** instead of running off the side.

### Security

- **Links in share emails only open for the person they were sent to.** You now
  sign in as that account to read the document. Before, anyone holding the link
  could open it.
- **Invite links need an account at the invited address.** Before, an invite to
  someone without a Markie account opened the document for whoever had the link.
- **Only the owner sees a document's public link.** Removing someone from a
  document now replaces its public link, so a copy they kept stops working. The
  Share dialog shows the new link when this happens.
- **People removed from a document stop getting its comment emails.**
- **Live editing no longer puts your sign-in in the connection address.** It
  uses a pass that works for one document for five minutes.

## [0.9.3] - 2026-10-27

### Changed

- **Sharing works like Google Docs.** The Share dialog has one email field that
  suggests people you have shared with before, a list of who has access, and a
  General access choice. "Anyone with the link" publishes at once. Copy link is
  always at the bottom.
- **The file menu is a real menu.** The "..." on a Library row (or a right-click)
  opens Copy link, Copy path, Manage sharing, Stop syncing to cloud, and Delete
  file. Delete moves the file to the Trash and can delete your cloud copy too.
- **Copy all** sits in the top-right corner of the open document.
- **The vault asks for Touch ID per item.** Opening an item, revealing a value or
  copying one asks for Touch ID when it is turned on. Values hide again after a
  minute.
- **The top bar shows the Markie wordmark** instead of a drag grip.

### Removed

- **The Skills panel no longer has a Discover tab.** Markie no longer
  searches skills.sh, downloads skills from GitHub, or installs or updates
  them. The panel still lists every skill and agent file on this Mac, and you
  can open, star and reveal them as before. Remove now moves a skill in your
  agents' skills folders to the Trash, after asking.

## [0.9.2] - 2026-10-27

### Added

- **Markie runs on Linux.** Download it as an AppImage or a .deb for x64
  from markiedocs.com/download. Both open Markdown files and `markie://`
  links, and both update themselves. The .deb asks for your password before
  it installs an update.

### Changed

- **A new look.** Markie has a new logo: the word markie with a red,
  hand-drawn underline. You see it on the app icon on every platform, in the
  title bar and on the sign-in screen. Shared documents, sign-in and download
  pages, and Markie emails use it too.
- **The public link in the Share dialog reads as a link.** It sits in its own
  box with a Copy button that turns into Copied, plus a note that readers get
  a read-only copy.

## [0.9.1] - 2026-10-25

### Added

- **Remote agents can hand you documents too.** The Agents dialog has a
  Remote agents panel that makes a token for an agent running somewhere
  else, such as a cloud agent or a chat app. That agent can save private
  documents to your Markie Cloud and reply with a link. Each token only sees
  the documents it wrote, has a size budget, and you can revoke it at any
  time. Markie emails you when a token is made.
- **Agents write richer documents.** The Markie agent guide now teaches
  agents to use tables, task lists, pictures and media, and to build
  interactive Darkmown documents with live state and buttons.
- **Darkmown documents sync to Markie Cloud** and open on the web, ready
  for the Markie phone app that is in testing now.

### Changed

- **Documents an agent wrote are marked** with where they came from.

### Security

- **Changing your password signs out every other session** and revokes the
  agent tokens you had made.
- A document you share publicly can no longer be read or changed by an
  agent token.

## [0.9.0] - 2026-10-22

### Added

- **Word, RTF and OpenDocument files open for editing.** Markie edits
  `.docx`, `.rtf` and `.odt` documents in place and saves them back in their
  own format, keeping their fonts, colors, page setup and metadata. Word
  documents print from Markie, and every text format zooms like markdown.
- **Every document is findable.** Search, Recent and the Library cover every
  document type Markie opens, templates style new documents, and Markie
  offers itself as the default app for documents you double-click. It never
  claims data files.
- **Your agents can put a file in Markie Cloud and hand you the link.** Ask
  an agent to make you a hosted copy of a document and it syncs the file and
  returns a private link you can open in a browser on any device. Markie asks
  the first time, and you can let agents do this without asking. A public
  link is made only when you ask for one, and Markie confirms it every time.
- **Agents work with every document type.** The Markie MCP server finds,
  searches, reads and safely writes Word, RTF and OpenDocument files as well
  as markdown.
- **Open a private link in a browser.** A private Markie Cloud link now has a
  Sign in button, with Google or an emailed code, so you can read your
  documents away from your computer.
- **Sign in with Google or email to the same account.** Settings shows your
  linked sign-ins. Link another email address or your Google account, and a
  Google sign-in that matches an existing account tells you how to link it.
- **Run your own Markie server.** Sign in to your own Markie servers beside
  Markie Cloud, each with its own session. A self-hosted server is a private
  document cloud by default, and one command sets up an encrypted,
  backed-up server.
- **Unlock the vault with your fingerprint.** The vault has its own place in
  Markie, keys get their own editor, and Touch ID unlocks it.

### Changed

- **Light mode uses the flat graphite look**, and page setup sits where
  people look for it.

### Security

- Closed server holes that someone with an account could have used against a
  server's owner, and hardened the vault, document links and the app shell
  against hostile documents and servers.
- A server you add can no longer pass itself off as Markie Cloud or collect
  another server's sign-in token, and a synced file only goes to the server
  you chose.

## [0.8.1] - 2026-10-22

### Fixed

- **Markie Cloud works again.** Markie Cloud moved to a new home at
  `api.markiedocs.com` after its previous hosting provider had a security
  incident, and Markie 0.8.0 was still looking for it at the old address, so
  signing in, syncing and sharing stopped. This update points Markie at the new
  address. Your account, your documents and your sign-in carry over; if Markie
  asks you to sign in again, your documents are all still there.
- **Markie no longer freezes when it was opened from a terminal that has since
  closed.** A closed terminal could leave Markie spinning until its window
  stopped responding.

## [0.8.0] - 2026-09-14

### Added

- **A link to another document follows the reader.** `[the plan](plan.md)`
  in a synced document opens the plan for anyone who may read it: in Markie,
  on the shared web page, and on a public page when the plan has a public
  link of its own. A reader who may not read it sees the link muted and, on
  a click, "This document isn't shared with you." Linking never shares or
  syncs the target; it points at whatever its owner already chose. In Markie
  a linked document you already have opens in place; one you do not lands
  once as a view-only copy.
- **Make the page wider when a table needs it.** Next to zoom, the toolbar
  has Narrower and Wider, and the View menu has Wider Page (Option Command ])
  and Narrower Page (Option Command [). Five widths from the default to the
  full window, remembered per document like font and zoom.

### Fixed

- **PDF export no longer cuts content off or shrinks the page.** A wide
  table, a long link, or a long line of code used to run off the paper, or
  make Chromium scale the whole document down to tiny text. Long text now
  wraps, code wraps, a table too wide for the page is scaled to fit on its
  own, a long table breaks between rows with its header repeated, and a tall
  code block no longer leaves the page before it empty.

## [0.7.0] - 2026-09-13

### Added

- **Pictures, video and audio travel with a synced document.** A file the
  document embeds is uploaded alongside it and shown to exactly the people
  who can read the document: in Markie on another machine, on the shared web
  page, and through a public link while that link stands. Revoke the share
  or the link and the media goes with it. Files over 100 MB stay local and
  the Cloud page says which.
- **Markie repairs sync on its own.** At launch and every ten minutes it
  checks every document you told it to sync against the cloud and pushes
  anything that never landed or fell behind, media included. It never
  pulls over an edit.

## [0.6.0] - 2026-09-08

### Added

- **A Cloud page, with everything that is yours and everything shared with
  you in one place.** The left rail has a new Cloud entry. It lists what you
  have synced from this device, what is in your cloud from other devices,
  what you have shared, and what others have shared with you, each in its own
  section, each section present even when it is empty so the absence means
  something. Ownership is never guessed: a document you were given shows as
  theirs even when the server cannot be reached. The Library keeps only the
  files on this device.
- **Browse is one tree, starting where the folders start.** The old All Files
  tab is gone. The tree opens at the first level with more than one thing in
  it, nested folders hang off a thin guide line rather than a stair of
  indents, and every file shows when it was last changed, so you can see what
  moved and sort by it. What you opened stays open next time.
- **Browse and install skills from the registries agents actually use.** The
  Skills panel now has two tabs. Installed shows every skill and agent file on
  this machine, grouped by the tool that owns it: Claude, Codex, Cursor,
  Gemini and the shared agents folder. Discover lists the skills in
  anthropics/skills and any GitHub repository you add by name, searches
  skills.sh for more as you type, renders a skill's SKILL.md before you take
  it, and installs it into whichever tool's folder you choose. A lock file in
  the same format as the Vercel skills CLI records what came from where, so
  either tool can update what the other installed. Discover talks to GitHub
  and to skills.sh; Installed never leaves this machine.
  A Claude or Codex home moved with CLAUDE_CONFIG_DIR or CODEX_HOME is scanned
  and installed to like the default one.
- **Very large files open without taking the app with them.** A markdown file
  over 1 MB opens in Source view, which handles any size, with a quiet strip
  saying why rich editing is off for it; the mode you were in comes back with
  the next ordinary document. A file over 100 MB is refused with a message
  instead of an open that never finishes. Before, a 4 MB file stalled the
  whole window for close to a minute. Below the line, the check that decides
  whether rich editing can be trusted now runs in idle slices between your
  keystrokes rather than in one piece, so a large-ish document no longer
  freezes while "preparing".
- **A document you sync on one machine lands on your others by itself.**
  Sign in on the laptop, and everything you synced from the desktop arrives
  under `Documents/Markie/Cloud` as real files, registered as synced and listed
  in the Library beside everything else on that machine. Before, it was a row
  under "In your cloud" with a button to click and a place to choose, every
  time. Documents shared with you are not landed: they open into Downloads
  when you ask, as before. A file you delete or pause stays gone.

### Changed

- **Markie launches faster and takes less space.** The renderer is built with
  Vite instead of Next.js, which removed a whole framework from the app and
  from every launch (launch 647 ms to 514 ms, idle memory 526 MB to 488 MB, measured on a
  loaded machine).
  The source editor and the live-collaboration stack are loaded the first
  time they are needed rather than at launch, and so is the export pipeline.
  The installed app is 230 MB instead of 287 MB on Apple silicon, and the
  download about an eighth smaller:
  the C sources the native modules are compiled from no longer ship, and
  only the English locale pack does. Markie is English-only; the effect of
  that last change is that the handful of menu strings the browser engine
  owns rather than Markie (Look Up, Search with…, the spell-check labels)
  read in English on a non-English system.

### Fixed

- **Restoring a snapshot or a recovered draft of a large document keeps it in
  Source view**, and a file that grows past the line on disk is re-read as a
  large one instead of being fed to the rich editor.
- **A cloud copy larger than Markie opens is refused, not written.** Pulling
  an update or taking the cloud side of a conflict used to write the cloud
  copy to disk whatever its size, leaving a file Markie could not open under a
  buffer that would have saved over it. The pull now stops with a message
  and nothing changes.
- **Pasting a document past the line moves it to Source view.** A paste that
  carries an open document past 1 MB no longer leaves rich editing on offer;
  trimming it back below the line gives rich editing back.
- **A document too large for the crash journal still gets one recovery
  write** when the save on closing it did not land.
- **Find and replace waits for the match list to catch up** with what you
  typed, so a quick Replace All cannot act on the previous search.
- **Opening a document with thousands of held-aside blocks no longer stalls**
  (restoring them took close to half a second per open in a 1 MB file; it is
  now a few milliseconds), **Find indexes a large document once** rather than
  on every keystroke, and the crash journal writes a big buffer every two
  seconds rather than four times a second.
- **A live session whose runtime cannot load no longer traps the document.**
  The document opens on its own copy under a one-line note, saves go to the
  cloud the ordinary way, and the next shared document tries again.
- **A recovered draft that Markie cannot open stays on offer** instead of
  disappearing the moment it is refused, and a restored snapshot of a large
  document is journalled before another document replaces it.
- **A CSV whose table outgrows the line opens in Source view** whichever way
  it arrived (opened, reloaded, pulled, or taken from a conflict): the tier
  is measured on the table the pane holds, not on the bytes of the file.
- **Deleting a document from the cloud now erases it on the server at once.**
  Before, the server kept the text of a deleted document, and every version
  you had ever pushed, indefinitely: hidden from the app, still stored. Delete
  now wipes the content, the history, and every share, invite, link and
  comment thread that pointed at it, and the database overwrites freed space
  as it goes instead of leaving it for a later sweep.

## [0.5.4] - 2026-09-06

### Added

- **Double-click a picture to see it full size.** It opens over the document,
  as large as the window allows, and the left and right arrow keys walk every
  picture in the document. Escape closes it and puts the keyboard back where it
  was; a click on the picture itself toggles actual size, for the screenshot
  you opened to read rather than admire. In a read-only document a single click
  does the same. Clips are left to their own controls and full-screen button.
- **Drag a corner to resize a picture or a clip.** Click one in the document and
  handles appear on its corners; drag and it follows, shape kept. The width is
  written to the file as `<img src="shot.png" width="240">`, the one form
  every markdown renderer, GitHub included, draws at that size. A picture nobody
  resized stays `![alt](shot.png)` exactly as it was. Exports, PDFs and shared
  pages honour the width.
- **A YouTube or Vimeo link alone on its line becomes a card.** The thumbnail,
  the title and a play button; the video itself loads only when you click, from
  YouTube's cookie-free player, so a document with six videos in it does not
  open six of them to be read. The file keeps the bare address and nothing
  else, so it still opens anywhere as a link. Exports and shared pages show the
  thumbnail, linked to the video. A link inside a sentence stays a link. Press
  Enter after typing an address and the card appears there and then.
- **Agents writing for Markie are told what Markie draws.** Connecting an agent
  now hands it what Markie actually renders: how a picture, a clip or a
  recording is written, how to size one, how to centre a line, what a video
  address alone on a line turns into, where those files have to sit to display
  at all, and which formatting comes back after a save. The failure it removes
  had no symptom. An agent that saved a screenshot to a temp folder and linked
  to it produced a report with a hole in it, and nothing anywhere said why.
  There is a new check too, `markie_check_md`, which reads a finished document
  back and names every picture, link and tag in it that will not show up where
  you expect it.

### Fixed

- **A document synced from another machine now shows up in the Library on
  its own.** The Library only ever asked the server for the account's list
  when it opened, so a file synced on the laptop never appeared on the desktop
  until the panel was closed and reopened. The app already looked at the
  server once a minute and whenever the window came back; that look now
  refreshes the Library too, and runs with no document open. A cloud list that
  fails to load (an expired sign-in, being offline) now says so beside the
  local rows instead of looking like an empty cloud.
- **Opening a synced document no longer pushes it to the cloud on its own.**
  The rich pane took an update event the editor raises while applying the
  document's role for an edit, so every document was autosaved and pushed the
  moment it opened. The push carried the version this machine last saw, and
  when another machine had moved the document on the row came back "conflict"
  and the strip asked to review changes nobody had made. Only an update that
  changed the document counts as an edit now. And when a real push is refused
  for a stale version, the strip asks the server again straight away, so it
  offers a review rather than a one-click Update over your own changes.
- **Renaming a file updates the Library, Browse and Projects straight away.**
  The row kept the old name until you went somewhere else and came back, and
  the file's star, project pin and extracted metadata stayed behind at the old
  path. A rename now moves all of them, and patches the markdown index instead
  of waiting for the next five-minute walk of the disk.
- **Centring a paragraph or heading now reaches the file.** It showed on screen
  and was gone on the next open, with nothing to say so. An aligned block is
  written as `<p style="text-align: center;">…</p>`, which every renderer
  understands, and read back the same way.
- **Exports, PDFs and shared pages keep your formatting.** A highlight, an
  underline, a colour, a font, a centred heading, a resized picture: all of
  these are written as the small inline HTML every markdown renderer accepts,
  and until now the export renderer dropped every one of them, contents
  included. It now renders them, and still refuses anything that could run or
  frame another page: scripts, iframes, style blocks, event handlers and
  `javascript:` links never reach an export or a shared page, however they are
  written.
- **Words typed right after a picture no longer land on the picture's line**
  when that part of the document is rewritten.

### Changed

- **Markie's home is markiedocs.com.** Download links, shared links and the
  manifest name it. Every old markie.zvndev.com link redirects there, so
  nothing you have sent stops working.

## [0.5.3] - 2026-09-03

### Added

- **Video, audio and GIFs play in the document.** Write `![](demo/clip.mp4)`,
  the same way you write a picture, and you get a player with controls where
  the image would have been. Same for a voice memo or a recording. Markdown has
  only one syntax for embedding a file, so this keeps your document a plain
  markdown document that opens anywhere: nothing Markie-only is written into
  it. Clips load only their first moments until you press play, so a document
  with five recordings in it opens as fast as one without, and you can drag the
  scrubber straight into the middle.
- **Drop a file onto a document to attach it.** A screenshot, a clip, a PDF, a
  zip: drop it in and it is linked where it already lives on your disk, with no
  copy made and nothing moved. Pictures and clips appear in place, everything
  else becomes a link that opens the file. Drop something from beside the
  document and you get a short relative link, so the two travel together if you
  send them on; drop something from your Desktop and you get the full path, so
  the link still works. Dropping a markdown or text file still opens it, as
  before.
- **Hovering a link shows you what is on the other end.** Rest the pointer on a
  link and Markie fetches the page's title, summary and picture, the way Slack
  does. Nothing is fetched when you open a document, only when you deliberately
  point at one link, so opening something somebody sent you does not quietly
  call out to every address in it. Click the card to open the page. It is on by
  default, and there is a switch in Settings, Advanced, because the site you
  point at can tell that somebody looked.

### Fixed

- **Dropping a picture on Markie no longer fills the editor with gibberish.**
  A PNG dropped onto the app was read as if it were text, and its bytes went
  straight into the document.
- **PDF exports keep pictures that live one folder up.** A report whose logo sat
  in a shared `assets/` folder printed with a hole where the logo should have
  been. Exporting to HTML already handled this; the PDF exporter now uses the
  same rule.
- **Sharing a document says what will not travel with it.** Sharing sends the
  text, so a picture sitting beside the document on your disk is not something
  the other person can see. The share window now counts those files and tells
  you before you send the link, and points at Export, which folds pictures into
  the file itself.

## [0.5.2] - 2026-09-02

### Added

- **Pictures that live next to your document just show up.** `![](demo/shot.png)`
  now means what it means in every other markdown tool: the file sitting beside
  the document. Markie could not display those at all before, so a report full
  of screenshots was a report full of empty space. A document can reach the
  folder it was opened from and anywhere inside your workspace, and nothing
  else: open a file somebody sent you and it cannot show you a picture from
  elsewhere on your disk, or carry one into a copy you send on.
- **Documents that carry their own pictures inside them open properly.** A
  markdown file with its images inlined is how a report travels as a single
  file. Markie was throwing every one of those images away on the way into the
  editor, and stripping them again on the way out to HTML, PDF and a shared
  link. All three now keep them.
- **Links to files beside the document open them.** `[the spec](spec.pdf)` used
  to do nothing at all, silently, which is indistinguishable from a broken app.
  It opens the file in whatever your Mac opens it with, and says why when it
  cannot.

### Fixed

- **Dark PDFs fill the page.** Every page came out as a dark rectangle floating
  in a white frame, with the frame reappearing between pages. The whole sheet is
  the document's colour now, on every page, and the margin holds on page two and
  after. Light exports are unchanged, and both keep a line from being stranded
  on its own at a page break.
- **Projects is a tab in the Library, not a page of its own.** It used to be a
  full-width view behind an unlabelled icon in the left rail, which meant
  leaving your document to go and look at a list. It sits in the Library panel
  beside Recent now, with one search field over project names and file names
  together. Expand a project to see its files; the project holding whatever you
  are reading is already open. The tab that listed real folders on your disk is
  gone: the structure is Markie's own, over files that never move.
- **Exported HTML is readable on a screen.** It ran the full width of the window
  before, which is wider than anyone finishes a line of.


## [0.5.1] - 2026-08-28

### Fixed

- **The left rail says what each button is, straight away.** The rail is a
  column of icons, and the one that opens Projects is a grid that looks like
  nothing in particular. It always carried its name, but through the tooltip
  the operating system draws after about a second of hovering, which is longer
  than it takes to click. The name appears immediately now, on hover and on
  keyboard focus. Projects is `Shift-Command-L`, and the Library is
  `Command-L`.

## [0.5.0] - 2026-08-26

### Added

- **Projects: your markdown organized the way you actually work.** Markie now
  groups every markdown file it can see into projects, and each project into
  blocks of work, without moving a single file on disk. The grouping is
  Markie's own, laid over your files wherever they already live, so you get an
  organized workspace without reorganizing your computer.
- **Projects is its own place in the left rail, two levels deep.** The index
  fills the window with every project, most recently updated first. Open one
  to see its blocks and files, and a back chevron, a breadcrumb, Command-Up,
  and Escape all walk you back out. The search field scopes itself to wherever
  you are and shows which, so a search inside a project stays inside it.
- **Folders that keep themselves current.** Updated today, in the last three
  days, and in the last week are there from the start, and you can add your
  own to `Projects.md` by naming a time window, a path pattern, or both. They
  are views rather than containers: a folder shows its files grouped by the
  project each one still belongs to, and every heading walks into that
  project. Nothing is moved, copied, or duplicated.
- **Make and rename projects.** Call a project what you actually call it, or
  start an empty one before its first file exists. A rename changes only what
  you read: pins, blocks, and assignments keep pointing exactly where they
  did, and nothing on disk is touched.
- **`Projects.md`, an organization file you can edit.** Your rules live in a
  real markdown document in your Markie folder, so you can open it, read it,
  and change how your work is grouped. Match paths to projects, pin a file
  somewhere it would not land on its own, or rename and merge blocks in the
  app and have those choices stick. A broken rule falls back to the last
  version that worked and tells you, rather than emptying your view.
- **Blocks are named after work, not dates.** A block called
  `checkout-redesign` says what it is; one called `2026-08-26` only says when
  it was filed. Files written close together become a block named for the work
  itself, and you can rename any of them.
- **File history with diffs.** Every save keeps a version, stored inside
  Markie rather than beside your file, so your folders stay clean. Open the
  history for any document to see what changed line by line, who changed it,
  and restore any version. Recent history is kept in full and older versions
  thin out over time.
- **Agents file their own writing.** The bundled MCP server now tells any
  connected agent what Markie is, which tool to use when, and how to declare
  where a document belongs. Claude Code, Codex, and any other MCP client get
  the same guidance, so documents an agent writes land in the right project
  and block as they are created.
- **Windows updates itself.** The signed Windows build has been downloadable
  since 0.4.2 but could never update. It now checks for and installs updates
  the way the Mac build does.

### Changed

- **Markie saves as you type.** Edits land on disk about a second after you
  stop typing, the way a document editor should. Command-S still works and
  simply saves now rather than later. Switching files, opening a new one,
  closing the window, and quitting all finish the save first.
- **Nothing is lost if Markie stops unexpectedly.** Unsaved work is journaled
  as you type, so a crash or a force quit offers your text back on the next
  launch.
- **Rich mode no longer rewrites the rest of your file.** Editing one
  paragraph now leaves every other line exactly as it was, byte for byte:
  your front matter, footnotes, raw HTML, comments, table alignment, and your
  own line wrapping all survive. In the rare document Markie cannot promise to
  reproduce, rich editing waits and tells you why, and Source is always
  available and always exact.
- **The Library is Recent and Folders, with nothing nested inside either.**
  Picking Files and then picking Projects inside it is gone; Projects has the
  left rail to itself now, and the panel spends its rows on your files instead
  of on where you are.
- **File names come first in every list.** Rows used to open with the whole
  absolute path, so forty of them began with the same forty characters before
  reaching the word that told them apart. The name leads now, the folder
  follows it quietly, and the full path is still on the row and copyable from
  its menu.
- **Cards and panels have visible edges in both themes.** Borders were close
  to invisible in dark mode and faint in light; both now meet a real contrast
  floor. Documents were given their own, much quieter rule at the same time,
  so heading underlines and table borders read as typography rather than as
  panel edges.
- **`markie_list_skills` stopped reporting noise.** It was listing thousands of
  cached plugin copies the app itself hides. It now shows the agent files you
  actually wrote.
- **`markie_find_md` will not walk forever.** The agent-facing search now
  respects the same limits the app's own index has always had, and says so
  when a result set was cut short instead of quietly looking empty.

### Fixed

- **Security: a shared document could be claimed by the wrong person.**
  Sharing a document with an email address that had no account yet left the
  invitation waiting. Anyone who registered that address first inherited the
  document, because signing up did not require proving you own the address.
  Verification is now required before any pending share is claimed, on every
  path that could claim one. Existing accounts are unaffected. If you have
  shared anything to an address that had not yet signed up, this closes it.
- Signing up with a password and then confirming your address no longer
  discards that password.
- Signing in with an unverified address, or signing up with one, now leads
  somewhere instead of a dead end.

### Security

- Updated `better-auth` (account takeover via pre-account hijacking on
  emailed-code sign-in) and `@hono/node-server` (an unauthenticated memory
  leak reachable through the collaboration socket).

## [0.4.1] - 2026-08-24

### Added

- **Resize the library panel.** Drag its right edge to make the Files, Browse,
  Shared, and Skills panel wider or narrower (200–520px); Markie remembers
  your width between launches. Double-click the edge to reset it, or focus it
  and use the arrow keys (Shift for bigger steps, Home/End for the limits).
- **Intel Mac download.** The notarized Intel build has shipped in every
  release alongside Apple Silicon but was never linked; `/download/mac-intel`
  now redirects to it and `/download/latest.json` lists both. Windows and
  Linux remain packaging-only.
- **Crash log.** Every crash, hung window, or failed background action is
  written to a log you can open from Help → Reveal Crash Log and attach to a
  bug report.
- **Snapshots and Revert.** Every save over an existing file first keeps a
  copy of what was there (20 per file, 200 MB total, oldest pruned). File →
  Revert to Snapshot… opens that file's snapshot folder; picking one loads it
  into the window as unsaved changes, so nothing touches the disk until you
  decide to save.
- **A real welcome document on first launch.** First run opens a short
  markdown file that explains Markie in its own format and never asks for an
  account, instead of a fictional sample document. Double-clicking a `.md`
  file still goes straight to that file.
- **Sign in where it matters.** The sign-in surfaces (Google, an emailed
  code, or a password) now live in one place with a reason for the prompt,
  and appear inline where you hit them: the Share dialog and the Library's
  sync prompt sign you in without bouncing you through Settings. Forgot your
  password? A code resets it.
- **Opt-in crash reports.** Off by default. When you turn it on in Settings →
  Advanced, a crash sends a scrubbed report (paths, your home folder, and
  document names are stripped before anything leaves the machine); turning it
  back off stops it immediately.
- **Beta update channel.** Settings → Advanced can opt this install into beta
  releases and back out again; leaving beta walks you back down to the current
  stable build. The channel is in-app only and unlisted.

### Changed

- **Viewers can comment.** Anyone who can read a shared document can now
  start a comment thread and reply. Resolving and reopening threads stays
  with editors, and deleting someone else's comment stays with the owner. A
  viewer whose access is revoked mid-session loses the comment box instead
  of keeping one that silently fails.

### Fixed

- **A locked-out user and an invited stranger can get back in.** A forgotten
  password is recovered with an emailed code, and the reset and code requests
  are rate limited. An invite link now names the address it was sent to, so
  the reader knows which account claims the document.
- **A crash in one part of the app no longer blanks the whole window.** Markie
  shows what went wrong, with Reload and Copy details buttons; a renderer that
  dies is caught by the main process and offered a reload. Your file on disk is
  never touched.
- **Markie stopped re-scanning your whole home folder every twenty seconds.**
  Once Browse had been opened, every return to the window triggered two full
  walks of `~` — including iCloud-synced Desktop & Documents, Dropbox, Google
  Drive, OneDrive, photo and music libraries, and app bundles. That load is the
  most likely cause of the Finder and system slowdowns seen while Markie was
  open. Markie now skips cloud-synced and bundle folders (folders you add as
  workspace roots are always indexed), scans only while the Browse or Skills
  panel has asked for it and at most once every five minutes, caps each scan,
  and never triggers a second scan for an answer it already had.
- **Opening a shared document whose access changed no longer does nothing.**
  A revoked share, a deleted document, an expired session, or a proxy error
  page used to be swallowed: the click did nothing, or the menu stuck open, or
  the window went blank. Markie now says what happened, always closes the
  menu, and the server answers JSON on every API route so the app can show a
  reason.
- **Opening a second document while a live session was running no longer
  leaves the first document's session attached.** The previous file's text
  could be saved into the new file's path.
- **A shared document whose access is removed mid-session now says so** and
  stops reconnecting, instead of retrying several times a second forever. A
  viewer no longer seeds an empty room with their local copy.
- **PDF export was rebuilt.** Large documents no longer produce a blank file
  or take the app down; the export waits for fonts and layout to finish
  instead of guessing; it gives up with a clear message instead of hanging; a
  second export can't start on top of the first; and failures are reported
  instead of silently doing nothing. Math in exported PDFs and HTML now renders
  correctly — the KaTeX stylesheet and fonts are embedded.
- **Exporting or saving immediately after typing writes what's on screen**,
  not the version from a moment earlier.
- **Save As writes the format the name you chose promises**, even when you
  change the extension in the dialog, and warns before a CSV save would leave
  content outside the first table out of the file.
- **A malformed document can no longer take down the preview or an export.**
  If markdown fails to render, Markie shows the source text instead.
- **Printing (⌘P) no longer prints the sidebars, toolbars, terminal, and find
  bar** around a clipped page; the document prints full-width. ⌘P now goes
  through the same pipeline as PDF export, so long documents print every page
  with their images, and dismissing the system print dialog cancels cleanly.
- **A crash mid-save can no longer destroy a file.** Every write to one of
  your files lands in a temporary file beside it first and replaces the
  original only after the data is fully on disk. Finder tags and other
  metadata survive on macOS. Known tradeoff: a file that is a hard link
  becomes an independent copy on save.
- **Exports carry the document's images.** Images referenced by relative
  paths are embedded into PDF and HTML exports (10 MB per image, 30 MB
  total; only files inside the document's own folder are read).
- **Two people opening the same shared document can no longer double its
  content.** The server lets only one connection seed an empty room, and the
  app waits for the first sync before seeding at all. Documents record a
  schema version so a future format change is detected instead of silently
  mixing.
- **Closing the terminal panel now closes its shells** instead of leaving them
  running in the background; open shells are capped.
- **Markie no longer launches to a blank window** when the file it was asked
  to open can't be read, and a `markie://` link that can't be opened shows a
  message instead of nothing.
- **The conflict dialog no longer re-compares the document on every keystroke
  behind it**, and "Keep both" rescues exactly the copy it counted.
- **"Shared by me" shows an error with a retry** instead of claiming you
  haven't shared anything when the request fails. Browse and Skills do the
  same instead of spinning forever.
- **Renaming or moving a folder whose name contains `_` or `%`** no longer
  repoints unrelated files in the library.
- **Markie degrades with a clear message instead of crashing** when its local
  database can't load; checking whether Markie is your default Markdown app is
  cached and can no longer hang.
- **Exported HTML no longer carries `javascript:` links.** The export pipeline
  now runs the same sanitizer the web share pages use, while keeping code
  highlighting and math markup intact.
- **Hiding the terminal no longer kills its shells** — the panel is hidden,
  not torn down; shells are closed only when the window closes.
- **Windows:** Markie uses your real Documents folder (including OneDrive),
  accepts folder and file names Windows can store, treats differently-cased
  paths as the same file, no longer draws a second title bar over its own,
  hides macOS-only menu items, unpacks the terminal's support files correctly,
  registers and removes the `markie://` handler on install/uninstall, and the
  "open in Markie" MCP action actually opens Markie.
- **An update that fails to install now says so.** "Restart & update" could sit
  on "Restarting…" forever with nothing to click and no explanation, because an
  error while quitting stopped Markie from quitting at all: the installer then
  waited on an app that was never going to close, and the update silently never
  landed. Markie now reports the failure, offers "Try again", and notices when
  the restart has not happened.
- **A logging failure can no longer take down the main process.** The update
  system wrote its progress through a channel that can fail, and a failed write
  raised an error big enough to put a JavaScript error dialog on screen mid
  install. Log writes are now allowed to fail quietly, and an unexpected error
  is recorded instead of interrupting you with a stack trace.

## [0.3.2] - 2026-08-14

### Added

- **Find and replace** (`⌘F`, and `⌥⌘F` to replace), in the Edit menu and the
  command palette. `⌘F` used to do nothing at all in Rich, which is the mode
  Markie opens in: find existed, but only inside the Markdown Source editor,
  behind its own separate search box. There is now one bar, and it works in
  whichever pane you are reading. `⏎` and `⇧⏎` step through the matches, `⌘G`
  steps from anywhere, and the count tells you where you are. Match case and
  whole word are both there, and the search text is taken literally, so looking
  for `a.b` or `$5 (approx)` finds exactly that.
- Replace changes one match, and Replace All changes the rest, each in a single
  undo. Read-only shares can be searched but not rewritten.
- Searching the Rich pane finds phrases that run through formatting. "quick
  brown" is found even when only "quick" is bold, which is one document to you
  and two pieces of text to the editor. Each pane searches what it is actually
  showing: the heading marker `#` is real text in Source and is not in Rich.

### Fixed

- **Open now starts in the folder you are already working in.** Pressing Open
  while reading a document dropped you wherever a file dialog was last used,
  which was usually somewhere unrelated, so finding the file next to the one on
  screen meant navigating back every time. The picker now opens beside the
  current document.

## [0.3.1] - 2026-08-11

### Security

- **Sharing a document no longer makes it publicly readable.** Inviting someone
  who did not have a Markie account created a public link for the document as a
  side effect, and that link kept working for anyone who had the URL even after
  you removed the person. Invites now carry a link addressed to one recipient.
  It opens one document, it is checked against that person's access every time
  it is used, and it stops working the moment you remove them. Public links are
  still available, but only when you deliberately create one.

### Fixed

- **Share emails now contain something to click.** Sharing with someone who
  already had an account sent them a note saying they were "in", with no link
  to the document and nothing to do but go and look for it. The email now has
  two buttons: read it on the web, or open it straight in Markie, where it
  arrives in the Library synced and live rather than as a detached copy.
- **Every share link that was emailed pointed at a page that did not exist.**
  The website served nothing at the address the links used, so "Read it right
  now" answered with a 404. The link and the page agree now.

### Added

- **Reveal in Finder** (`⌥⌘R`), in the File menu and the command palette, opens
  the folder containing the document you are reading with the file selected, so
  you can drag it into another app. Called "Show in Explorer" on Windows and
  "Show in File Manager" on Linux.

## [0.3.0] - 2026-08-11

### Security

- An AI agent writing through the MCP server can no longer be redirected out of
  your home folder by a symbolic link. A link pointing at a file that did not
  exist yet was treated as an ordinary new document, which allowed a write to
  any path, under any file extension, while reporting the harmless path back.
  Cloning an untrusted repository into your home folder was enough to set one up.
- Signing in with Google now verifies that the sign-in came from your copy of
  Markie. The app mints a single-use code before opening your browser and only
  accepts the account that comes back carrying it, so a web page cannot hand
  Markie an account you did not ask for. Sign-in codes are good for ten minutes
  and cannot be reused.
- **Read-only shares are now read-only everywhere.** Someone given view-only
  access could still type into a shared document, in either editing pane, with
  nothing on screen explaining that their edits would never reach you. The panes
  also disagreed with each other: the Source pane locked for everyone during a
  live session, including the people who were allowed to edit. Access is now
  resolved once, from the server, and every pane obeys it. Viewers see a strip
  saying who shared the document, with "Make a copy" to work on their own.
- **Removing someone from a shared document takes effect immediately.** Their
  live connection is closed as soon as you revoke access. It used to be checked
  only when they first connected, so an open session kept working.

### Added

- **Markie tells you when a document has changed somewhere else.** If another
  device or another person has moved a document on, a line appears above it
  offering to bring the change down. When nothing of yours is at stake that is
  one click. When both copies changed, you get a choice that says what it costs
  first, in lines: "Pulling replaces 8 lines of yours and brings in 12 from the
  server." You can keep both, which saves your version beside the original under
  its own name and then takes theirs, or pull and overwrite. Keep both is the
  default, because it is the only one that cannot lose work.
- Documents are checked for updates when you open one, when you come back to the
  window, and once a minute while you are looking at it. Nothing is checked while
  Markie is in the background.
- A **Retry backup** button on any document whose last upload failed. That state
  was visible in your Library but there was no way to act on it.

### Changed

- The editing modes are now **Rich**, **Source**, and **Split**. The mode called
  "View" was a full editor, so the name was telling you the opposite of what it
  did. `⌘1`, `⌘2`, and `⌘3` are unchanged.
- **Markie takes up less than half the space it used to.** The installed app is
  down from 590.7 MB to 285.7 MB, and the download from 209.2 MB to 123.0 MB.
  The app was shipping its entire build toolchain, which nothing at runtime ever
  loaded.
- The MCP server now reports the shipped version during the handshake instead of
  a hardcoded one, and the Claude Code plugin manifest moves with each release.

### Fixed

- **Share works from everywhere, and explains itself.** It used to answer three
  different situations with three unrelated surfaces: signed out opened
  Settings, an unsynced file silently opened the Library, and a synced file
  opened the real dialog only if a background check happened to finish. When
  that check failed, Share stopped responding entirely until you restarted.
  There is now one "Share this document" dialog that says what is missing and
  offers the button that fixes it, including "Sync and share" in one step.
  `Share…` also stays in the command palette instead of disappearing exactly
  when you go looking for it.
- **The Recent list stops rearranging itself.** Opening a file used to send it
  to the top, so every other row shifted the moment you clicked. The order now
  holds still while the panel is open, and files that appear while you are
  looking are added at the top. Recent also has a filter box.
- **Saving no longer overwrites changes made by something else.** If a file
  changed on disk since you opened it, which happens constantly when an agent is
  working in the same folder, Markie now asks whether to reload it or overwrite
  it. It used to write straight over the newer file with no warning.
- **Opening a file no longer rewrites it.** Markie used to re-serialize every
  document the moment it loaded, which quietly mangled YAML front matter, raw
  HTML, footnotes, and math, and marked the file as edited before you touched
  it. `SKILL.md`, `CLAUDE.md`, and `AGENTS.md` files were hit hardest. Files now
  open byte for byte as they are on disk.
- **Markie no longer claims a document is backed up when it is not.** A failed
  upload left the Library still reporting "Synced", which also put "Take cloud"
  one click away from replacing your work with an older copy the server never
  accepted. Failed uploads are now marked, and taking the cloud copy is refused
  while local changes have not reached it.
- Pressing `⌘/` with the cursor in the source editor no longer comments out the
  current line. It used to open the shortcuts dialog *and* silently wrap your
  text in `<!-- -->`, so edits happened without you noticing.
- Pressing Escape while renaming a file no longer performs the rename it was
  meant to cancel.

## [0.2.11] - 2026-07-21

### Fixed

- Files open again from every list. Clicking a file in Recent, Browse, or Skills
  opens it even when it lives outside your workspace folder.
- The side panel stays open when you open a file, so you can move from file to
  file without reopening it each time.
- Share works right after you sync. The button now checks the document's live
  sync state and lights up as soon as "Sync to cloud" finishes.
- Entries for files deleted from disk are removed from your library
  automatically. Documents synced to your cloud are kept and marked missing, so
  the cloud copy is never lost.

## [0.2.10] - 2026-07-13

### Fixed

- Distributed disk images carry verifiable Apple tickets, so Gatekeeper accepts
  them reliably offline.

## [0.2.9] - 2026-07-13

### Changed

- Desktop navigation made dependable across platforms, and Windows installers
  carry the correct native modules.

[Unreleased]: https://github.com/zvndev/markie/compare/v0.10.6...HEAD
[0.10.6]: https://github.com/zvndev/markie/compare/v0.10.3...v0.10.6
[0.10.5]: https://github.com/zvndev/markie/compare/383acce50fdb127a0755ba73faec9b307e169849...e33323a73b328286881b3b5e537f5590dc653f16
[0.10.4]: https://github.com/zvndev/markie/compare/74194dcaaf74773f50ee55cecbb7bbf59fa9fd97...e179a6c52523c75cb17e446252dce90450130a91
[0.10.3]: https://github.com/zvndev/markie/compare/v0.10.0...v0.10.3
[0.10.2]: https://github.com/zvndev/markie/releases/tag/v0.10.2
[0.10.1]: https://github.com/zvndev/markie/releases/tag/v0.10.1
[0.10.0]: https://github.com/zvndev/markie/compare/v0.9.7...v0.10.0
[0.3.2]: https://github.com/zvndev/markie/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/zvndev/markie/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/zvndev/markie/compare/v0.2.11...v0.3.0
[0.2.11]: https://github.com/zvndev/markie/compare/v0.2.9...v0.2.11
[0.2.10]: https://github.com/zvndev/markie/compare/v0.2.9...v0.2.10
[0.2.9]: https://github.com/zvndev/markie/releases/tag/v0.2.9
