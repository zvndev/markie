// A disposable app process for smoke.mjs. Each restart gets a fresh PID and
// discovery record, but the same socket path as the real Mac app.
import { randomBytes } from "node:crypto";
import { unlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";

const [dir, app] = process.argv.slice(2);
if (!process.send || !dir || !app) throw new Error("run this helper through smoke.mjs");
const token = randomBytes(16).toString("hex");
const socket = join(dir, "markie-rs.sock");
const record = join(dir, "agent-bridge-a65.json");
const seen = [];
const bridge = createServer((conn) => {
  let buf = "";
  conn.setEncoding("utf8");
  conn.on("data", (chunk) => {
    buf += chunk;
    const nl = buf.indexOf("\n");
    if (nl < 0) return;
    const request = JSON.parse(buf.slice(0, nl));
    if (request.token !== token) return conn.end(JSON.stringify({ ok: false, error: "bad token" }) + "\n");
    seen.push(request.method);
    const result = { answeredBy: app, pid: process.pid, method: request.method };
    conn.end(JSON.stringify({ ok: true, result }) + "\n");
  });
});
bridge.listen(socket, () => {
  writeFileSync(record, JSON.stringify({ socket, token, pid: process.pid, app, startedAt: new Date().toISOString() }));
  process.send("ready");
});
process.on("disconnect", () => {
  unlinkSync(record);
  bridge.close();
  if (seen.join(",") !== "cloud_status,open_in_markie") {
    console.error(`unexpected bridge requests: ${JSON.stringify(seen)}`);
    process.exitCode = 1;
  }
});
