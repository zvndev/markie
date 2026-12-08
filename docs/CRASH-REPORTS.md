# Crash and error reports

Markie's desktop app and its phone app send crash and error reports to Little Friend
(littlefriend.io), ZVN's own analytics. They exist so crashes in the apps get found and fixed.
Nothing else is sent: no page views, no usage, no identity.

## Privacy policy text

Use this paragraph wherever Markie's privacy policy is published:

> **Crash and error reports.** When the Markie desktop or phone app crashes or hits an error, it
> sends a report to Little Friend, ZVN's own analytics service, so the problem can be fixed. A
> report holds the error's type and message, where in Markie's own code it happened, the app
> version and release channel, and the operating system. Before a report leaves the device,
> Markie removes file paths, quoted text, email addresses and other identifiers from it, and
> Little Friend removes them again when it arrives. Reports never include your documents, their
> text, their names or file paths, or your account. They are not linked to you and are not used
> to track you. Reports are on by default. To turn them off, open Settings and switch off
> "Send crash and error reports" (on the desktop under Advanced; on the phone under Privacy, or
> under Advanced on the sign-in screen). Markie on the web sends no reports.

## What is sent

One `$error` event per failure, in Little Friend's wire format, posted to
`https://in.littlefriend.io/v1/e` with the public site key of the "Markie Apps" project. The whole
format is decided in one file, `electron/crash-report-wire.mjs`, shared by both apps.

| Field | What it holds |
| --- | --- |
| `name` | The error's type, such as `TypeError` |
| `msg` | The message, scrubbed: paths, quoted text, emails, ids, addresses and long numbers removed |
| `stk`, `src` | Frames as function names and files inside the app bundle (`/electron/main.js`, `/assets/index-abc.js`). Any other file is `[other source]` |
| `rel` | The app version |
| `env` | The channel: `stable`, `early` or `nightly`; `development` for dev builds |
| `tags.failure` | `main_crash`, `renderer_gone`, `child_process_gone`, `uncaught_exception` or `unhandled_rejection` |
| `tags` | Also the process, the exit reason when there is one, the app, the OS and the CPU |

Never sent: document text, file paths, document titles, account ids, emails, minidumps.

Dev builds, desktop previews and CI runs mark their batches as test traffic (`d: 1`), which Little
Friend shows in its install check and keeps out of every report.

## How each app sends

| App | App block | How |
| --- | --- | --- |
| Desktop on macOS | `com.zvn.markie`, `macos` | Main process, Node's fetch, no Origin header |
| Desktop on Windows and Linux | None (Little Friend has no such app platform) | Main process, no Origin header, user agent `Markie/<version> (Windows)` |
| Phone | `com.zvn.markie.mobile`, `ios` or `android` | CapacitorHttp, the platform's own HTTP stack, so no Origin header |

The desktop renderer never sends anything. It hands errors to main over the bridge
(`logRendererError`), and main decides. The web build has no bridge, so nothing leaves it.
`src/lib/crash-reports-web.test.ts` fails if any renderer module starts sending reports itself.

## When a report is made

- Desktop: uncaught exceptions and unhandled rejections in main and in the renderer, a renderer
  that is gone (not a clean exit), and a child process that is gone (not a clean exit or a kill).
  Everything else main logs stays in the local crash log only.
- A native crash of the main process leaves a minidump and an uncleared session marker
  (`crash-session.json`). The next launch sees both and sends one `main_crash` report. The
  minidump stays on the machine.
- Phone: uncaught errors and unhandled rejections in the web view.
- Each fingerprint is sent once per launch, and at most ten reports per launch.
- A report is kept on the device before it is sent (`crash-reports-pending.json` on the desktop,
  `localStorage` on the phone), so one that cannot be sent goes at the next launch.

## The switch

"Send crash and error reports" is on unless the person turned it off. The choice is an explicit
opt-out: `crash-reporting.json` holds `{"send": false}` on the desktop, and the phone keeps `off`
under `markie.mobile.crash-reports.v1`. A choice that cannot be read counts as off. Turning it off
deletes the reports waiting to be sent, and nothing more goes.

## Testing against a stand-in

`MARKIE_CRASH_ENDPOINT=http://127.0.0.1:<port>/v1/e` points the desktop app at a local server;
`npm run crash:check` uses it. Only https, or http to this machine, is accepted.

On the phone, `MARKIE_CRASH_PROBE=1 npm run build:dev` makes a development build that throws one
uncaught error three seconds after launch. Install it on a booted simulator with `xcrun simctl`
and the report arrives with nobody touching the screen. Little Friend refuses an app report sent
with an Origin header (`app_from_browser`), so an accepted one also proves the request had none.
A test-traffic report shows in `littlefriend projects check`; it never becomes an error group.

## Known gaps

- On the phone, only what the JavaScript layer sees is reported. A native crash (Swift, Kotlin,
  or the web view's own process) is not.
- On the desktop, a native crash in a renderer or GPU process is reported through
  `render-process-gone` or `child-process-gone`, but without a stack.
