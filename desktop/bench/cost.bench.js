// Benchmarks: the app, left alone, must cost next to nothing, and little more with its chat open. It runs the release build on its own
// port and files (a second dot shows meanwhile) and measures what it uses while it sits idle. The
// desktop is in use meanwhile, so it judges the quietest of a few windows. Needs a desktop session and
// `cargo build --release`.
// Run: node --test bench/*.js
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { test } from "node:test";

const APP = new URL("../target/release/saambha", import.meta.url).pathname;
const SETTLE_MS = 10000; // to start up (longer after a fresh build)
const WINDOW_MS = 5000;
const WINDOWS = 3; // to judge the quietest
// Budgets, a little lenient: left alone, and with the chat open on a conversation of EXCHANGES.
const IDLE = { cpu: 0.01, wakeups: 20, memory: 30 }; // of one core, a second, MB
const OPEN = { cpu: 0.02, wakeups: 40, memory: 60 }; // a caret blinks, and the conversation is drawn
const EXCHANGES = 30;

const TICKS_PER_S = 100; // USER_HZ, the unit of /proc/<pid>/stat's CPU times

/** [pid] and its descendants (started from any of its threads). */
function processes(pid) {
  const children = readdirSync(`/proc/${pid}/task`)
    .flatMap((task) => readFileSync(`/proc/${pid}/task/${task}/children`, "utf8").split(" ").filter(Boolean));
  return [pid, ...children.flatMap((child) => processes(Number(child)))];
}

/**
 * The CPU seconds and context switches (wakeups) [pid] and its descendants have had so far, each
 * process's and thread's by its id: what one that's gone had is gone with it.
 */
function counters(pid) {
  const cpu = new Map();
  const switches = new Map();
  for (const p of processes(pid)) {
    const fields = readFileSync(`/proc/${p}/stat`, "utf8").split(") ")[1].split(" ");
    cpu.set(p, (Number(fields[11]) + Number(fields[12])) / TICKS_PER_S); // utime, stime
    for (const task of readdirSync(`/proc/${p}/task`)) {
      const status = readFileSync(`/proc/${p}/task/${task}/status`, "utf8");
      switches.set(task, [...status.matchAll(/ctxt_switches:\s+(\d+)/g)].reduce((sum, [, n]) => sum + Number(n), 0));
    }
  }
  return { cpu, switches };
}

/** How much the counters in [after] grew since [before] (ones new since then, from nothing). */
function growth(before, after) {
  return [...after].reduce((sum, [id, n]) => sum + n - (before.get(id) ?? 0), 0);
}

/** Their memory in MB of PSS: shared pages split between the processes sharing them. */
function memoryMb(pid) {
  const kb = (p) => Number(readFileSync(`/proc/${p}/smaps_rollup`, "utf8").match(/^Pss:\s+(\d+)/m)[1]);
  return processes(pid).reduce((sum, p) => sum + kb(p), 0) / 1024;
}

/** A port nothing's listening on. */
function freePort() {
  return new Promise((resolve) => {
    const server = createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

const skip = !(process.env.WAYLAND_DISPLAY || process.env.DISPLAY) ? "no desktop session"
  : !existsSync(APP) ? "no release build" : false;

/**
 * Runs the app on its own port and files, with [extra] settings and [history] (lines of its chat history),
 * lets it settle, and returns what it uses at its quietest: CPU (of one core), wakeups a second and MB.
 */
async function measure(extra = {}, history = []) {
  const work = mkdtempSync(join(tmpdir(), "saambha-bench-"));
  writeFileSync(join(work, "history.jsonl"), history.map((entry) => JSON.stringify(entry) + "\n").join(""));
  const env = {
    ...process.env,
    XDG_STATE_HOME: work, // where the dot was left
    SAAMBHA_PORT: String(await freePort()),
    SAAMBHA_DEVICES_FILE: join(work, "devices.json"),
    SAAMBHA_HISTORY_FILE: join(work, "history.jsonl"),
    SAAMBHA_SESSION_FILE: join(work, "session_id"),
    SAAMBHA_LOG_FILE: join(work, "saambha.log"),
    // Not the running Saambha's, inherited after a restart: those would replay its prompt.
    SAAMBHA_OPEN_CONVERSATION: "",
    SAAMBHA_PROMPT: "",
    ...extra,
  };
  const app = spawn(APP, [], { stdio: "ignore", env });
  try {
    await sleep(SETTLE_MS);
    const idle = [];
    for (let n = 0; n < WINDOWS; n++) {
      const before = counters(app.pid);
      await sleep(WINDOW_MS);
      const after = counters(app.pid);
      const seconds = WINDOW_MS / 1000;
      idle.push({
        cpu: growth(before.cpu, after.cpu) / seconds,
        wakeups: growth(before.switches, after.switches) / seconds,
      });
    }
    return {
      cpu: Math.min(...idle.map((w) => w.cpu)),
      wakeups: Math.min(...idle.map((w) => w.wakeups)),
      memory: memoryMb(app.pid),
    };
  } finally {
    app.kill();
    rmSync(work, { recursive: true, force: true });
  }
}

function within({ cpu, wakeups, memory }, budget) {
  console.log(`${(cpu * 100).toFixed(1)}% of a core, ${wakeups} wakeups a second, ${memory.toFixed(0)} MB`);
  assert.ok(cpu < budget.cpu, `${(cpu * 100).toFixed(1)}% of a core`);
  assert.ok(wakeups < budget.wakeups, `${wakeups} wakeups a second`);
  assert.ok(memory < budget.memory, `${memory.toFixed(0)} MB`);
}

/** A long conversation, its replies drawn from every kind of component, as the open chat shows it. */
function conversation(session, exchanges) {
  const card = (n) => ({ type: "card", title: `Role ${n}`, subtitle: "Firm · London", link: "https://example.com", tags: ["quant"],
    body: "Why it *fits*, in a line.", check: { done: n % 2 === 0 } });
  const details = (n) => JSON.stringify({ type: "stack", children: [
    { type: "text", text: `**Reply ${n}**, with \`code\` and a [link](https://example.com).` },
    { type: "grid", columns: 2, children: [card(1), card(2), card(3), card(4)] },
    { type: "table", columns: ["A", "B", "C"], rows: Array.from({ length: 10 }, (_, r) => [`${r}`, "x", "y"]) },
    { type: "fields", fields: { Status: "ok", Size: "83 MB" } },
    { type: "list", items: ["one", { type: "badge", text: "two", tone: "good" }] },
  ] });
  return Array.from({ length: exchanges }, (_, n) => ({ time: 1_700_000_000 + n * 60, said: `Command ${n}`, reply: `Reply ${n}.`,
    details: details(n), session, next: "Carry on" }));
}

test("the app left alone costs next to nothing", { skip }, async () => {
  within(await measure(), IDLE);
});

test("the open chat, left alone, costs little", { skip }, async () => {
  const session = "bench-conversation";
  within(await measure({ SAAMBHA_OPEN_CONVERSATION: session }, conversation(session, EXCHANGES)), OPEN);
});
