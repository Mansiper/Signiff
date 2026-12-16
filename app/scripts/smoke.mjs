// Smoke test of a built app: publishes one review through the real `signiff-mcp`, starts the real
// app on the same data directory and waits for it to draw that review (`signiff --smoke-test`).
//
//   node scripts/smoke.mjs <signiff> <signiff-mcp>
// On Linux without a display, run it under `xvfb-run`.
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const [app, mcp] = process.argv.slice(2);
if (!app || !mcp) {
  console.error("usage: node scripts/smoke.mjs <signiff> <signiff-mcp>");
  process.exit(2);
}

const work = mkdtempSync(join(tmpdir(), "signiff-smoke-"));
const repo = join(work, "repo");
const data = join(work, "data");
mkdirSync(repo);
mkdirSync(data);

function git(...args) {
  const result = spawnSync(
    "git",
    ["-c", "user.name=Smoke", "-c", "user.email=smoke@example.com", "-c", "commit.gpgsign=false", ...args],
    { cwd: repo, encoding: "utf8" },
  );
  if (result.status !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr}`);
}
git("init", "--initial-branch=main");
writeFileSync(join(repo, "a.txt"), "one\n");
git("add", ".");
git("commit", "-m", "first");
git("switch", "-c", "feature/smoke");
writeFileSync(join(repo, "a.txt"), "two\n");
git("commit", "-am", "second");

// Onboarded, and the app must not be started by `signiff-mcp` itself.
writeFileSync(join(data, "settings.json"), JSON.stringify({ onboarded: true, when_app_closed: "wait" }));
const env = { ...process.env, SIGNIFF_DATA_DIR: data };

async function publish() {
  const server = spawn(mcp, [], { env, stdio: ["pipe", "pipe", "inherit"] });
  const lines = [];
  let waiting = null;
  let buffer = "";
  server.stdout.on("data", (chunk) => {
    buffer += chunk;
    for (let i = buffer.indexOf("\n"); i >= 0; i = buffer.indexOf("\n")) {
      lines.push(JSON.parse(buffer.slice(0, i)));
      buffer = buffer.slice(i + 1);
    }
    waiting?.();
  });
  let id = 0;
  const send = (message) => server.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  const request = async (method, params) => {
    send({ id: ++id, method, params });
    for (;;) {
      const found = lines.find((line) => line.id === id);
      if (found) return found.result;
      await new Promise((resolve) => (waiting = resolve));
    }
  };
  await request("initialize", {
    protocolVersion: "2025-06-18",
    capabilities: {},
    clientInfo: { name: "smoke", version: "0" },
  });
  send({ method: "notifications/initialized" });
  const result = await request("tools/call", {
    name: "publish_review",
    arguments: {
      repo,
      source: { kind: "branch", branch: "feature/smoke" },
      task: { title: "Smoke test", summary: "One changed line." },
      agent: { name: "smoke" },
    },
  });
  server.kill();
  if (result.isError) throw new Error(`publish_review failed: ${JSON.stringify(result)}`);
}

let code = 1;
try {
  await publish();
  const child = spawn(app, ["--smoke-test"], { env, stdio: "inherit" });
  code = await new Promise((resolve) => child.on("exit", (status) => resolve(status ?? 1)));
} catch (error) {
  console.error(error);
} finally {
  rmSync(work, { recursive: true, force: true });
}
process.exit(code);
