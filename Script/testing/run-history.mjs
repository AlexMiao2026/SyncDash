// Standalone Node 22+ recorder. Source: 0_devControl/test_support/run-history.mjs.
import { randomUUID } from "node:crypto";
import {
  closeSync, constants, fstatSync, linkSync, lstatSync, mkdirSync, openSync, readdirSync,
  realpathSync, renameSync, unlinkSync, writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, parse, sep } from "node:path";

const statuses = new Set("running passed failed cancelled interrupted stale pending skipped blocked reused deferred partial".split(" "));
const sources = new Set("builder cli codex claude desktop hook ci unknown".split(" "));
const devices = new Set("desktop simulator emulator physical phone tablet iphone ipad android other none".split(" "));
const kindOfRun = value => value === "test" || value === "build";
const id = value => typeof value === "string" && /^[A-Za-z0-9_-]{1,96}$/.test(value);
const label = value => typeof value === "string" && /^(?!.*(?:\.\.|[: ]\/| --))[A-Za-z0-9_][A-Za-z0-9_ ./:-]{0,127}$/.test(value);
const count = value => Number.isSafeInteger(value) && value >= 0;
const entries = (value, valid) => value !== null && typeof value === "object"
  && Object.getPrototypeOf(value) === Object.prototype && Object.entries(value).every(([k, v]) => valid(k, v));
const list = (value, valid) => Array.isArray(value) && Array.from(value).every(valid);

const choice = (...allowed) => value => allowed.includes(value);
const exactly = (value, rules) => entries(value, (k, v) => Object.hasOwn(rules, k) && rules[k](v))
  && Object.keys(value).length === Object.keys(rules).length;
const reasons = value => list(value, text => typeof text === "string" && text.isWellFormed()
  && !/\p{Cc}/u.test(text) && text.length > 0 && Buffer.byteLength(text) <= 1024)
  && value.length >= 1 && value.length <= 16;
// Builder's reader applies the same rule in src/workflow/mode.rs and refuses a run that breaks it.
const modeDecision = value => exactly(value, {
  requested: choice(null, "standard", "quick", "direct"),
  suggested: v => exactly(v, { mode: choice("standard", "quick"), reasons }),
  actual: choice("standard", "quick", "direct"),
  difference: choice(null, "requested", "queue worker", "CI", "no Builder queue"),
  category: choice(null, "debug", "toolchain", "offline", "other"),
  quick: v => exactly(v, { eligible: n => typeof n === "boolean", reasons }),
});

function valid(key, value) {
  switch (key) {
    case "reason": case "batchId": case "reusedFrom": return id(value);
    case "stage": case "tier": case "target": return label(value);
    case "modules": return list(value, label);
    case "modeDecision": return modeDecision(value);
    case "device": return devices.has(value);
    case "exitCode": return value === null || Number.isSafeInteger(value);
    case "results": return entries(value, (k, v) => id(k) && count(v));
    case "resources": return entries(value, (k, v) =>
      ["cpuSeconds", "peakMemoryMiB", "coreBudget"].includes(k) && (v === null || (Number.isFinite(v) && v >= 0)));
    case "revision": return entries(value, (k, v) =>
      ["commit", "inputFingerprint", "dirty"].includes(k) && (v === null || (k === "dirty"
        ? typeof v === "boolean" : typeof v === "string" && /^[a-fA-F0-9]{7,128}$/.test(v))));
    case "steps": return list(value, step => entries(step, (k, v) => {
      if (k === "name") return label(v);
      if (k === "status") return statuses.has(v);
      if (k === "kind") return kindOfRun(v);
      if (k === "durationMs") return v === null || count(v);
      return ["resources", "results", "reusedFrom"].includes(k) && valid(k, v);
    }) && Object.hasOwn(step, "name") && Object.hasOwn(step, "status"));
    default: return false;
  }
}

function metadata(fields, { runId, executionMode, terminal = false } = {}) {
  const copy = structuredClone(fields);
  const accepted = entries(copy, (key, value) => {
    switch (key) {
      case "preferredMode": return !runId && ["quick", "standard"].includes(value);
      case "executionMode": return !runId && ["quick", "standard", "direct"].includes(value);
      case "diagnosticRef": return !!runId && value === runId + ".log";
      case "signal": return terminal && count(value) && value > 0 && copy.exitCode === -value;
      case "reason":
        if (executionMode) return false;
        if (copy.executionMode) return ["debug", "toolchain", "offline", "other"].includes(value);
    }
    return valid(key, value);
  });
  if (!accepted || Object.hasOwn(copy, "executionMode") !== Object.hasOwn(copy, "preferredMode")) {
    throw new Error("Invalid run history metadata");
  }
  return copy;
}

function mirrorDirectory() {
  const { RUN_HISTORY_DIR, BUILDER_APP_HISTORY_DIR, LOCALAPPDATA, XDG_STATE_HOME } = process.env;
  let base = RUN_HISTORY_DIR ?? BUILDER_APP_HISTORY_DIR;
  if (base === undefined) {
    if (process.platform === "win32") base = LOCALAPPDATA;
    else if (process.platform === "darwin") base = join(homedir(), "Library/Application Support");
    else base = XDG_STATE_HOME || join(homedir(), ".local/state");
  }
  if (!base || !isAbsolute(base) || base.split(/[\\/]/).includes("..")
      || (process.platform === "win32" && !/^[a-z]:[\\/]/i.test(base))) {
    throw new Error("Expected an absolute run history directory without traversal");
  }
  if (RUN_HISTORY_DIR !== undefined) return base;
  return join(base, BUILDER_APP_HISTORY_DIR === undefined ? "Builder General" : "", "run-history");
}

function ensureDirectory(directory, create = true) {
  let current = parse(directory).root;
  let info;
  for (const part of directory.slice(current.length).split(sep)) {
    current = join(current, part);
    info = lstatSync(current, { bigint: true, throwIfNoEntry: !create });
    if (!info) {
      try {
        mkdirSync(current, { mode: 0o700 });
      } catch (error) {
        if (error.code !== "EEXIST") throw error;
      }
      info = lstatSync(current, { bigint: true });
    }
    if (!info.isDirectory()) throw new Error("Refusing redirected run history directory");
  }
  return info;
}

const sameFile = (a, b) => a.dev === b.dev && a.ino === b.ino;

function discard(path, created, size) {
  try {
    ensureDirectory(dirname(path), false);
    const current = lstatSync(path, { bigint: true });
    if (!current.isFile() || current.ino === 0n || current.ino !== created.ino) return;
    if (!sameFile(current, created)) {
      // Node on Windows can omit the volume ID in lstat. Compare both open handles instead.
      if (current.dev !== 0n) return;
      const fd = openSync(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
      try {
        if (!sameFile(fstatSync(fd, { bigint: true }), created)) return;
      } finally {
        closeSync(fd);
      }
      const checked = lstatSync(path, { bigint: true });
      if (!checked.isFile() || !sameFile(checked, current) || checked.size !== current.size) return;
    }
    if (size === undefined || current.size === size) unlinkSync(path);
  } catch (error) {
    if (error.code !== "ENOENT") console.error("Run history cleanup failed: " + error.message);
  }
}

function openTranscript(directory, ref) {
  const info = ensureDirectory(directory);
  if (process.platform !== "win32" && (info.uid !== BigInt(process.getuid()) || (info.mode & 0o077n))) {
    throw new Error("Expected a private run diagnostics directory");
  }
  const cutoff = Date.now() - 7 * 24 * 60 * 60 * 1000;
  for (const name of readdirSync(directory)) {
    if (!/^run-[a-f0-9]{32}\.log$/.test(name)) continue;
    const path = join(directory, name);
    const file = lstatSync(path, { bigint: true, throwIfNoEntry: false });
    if (file?.isFile() && file.mtimeMs < cutoff) discard(path, file, file.size);
  }
  return openSync(join(directory, ref), "wx", 0o600);
}

function write(directory, runId, payload, initial = false) {
  ensureDirectory(directory);
  const path = join(directory, runId + ".json");
  const temporary = join(directory, randomUUID() + ".tmp");
  const fd = openSync(temporary, "wx", 0o600);
  let created;
  try {
    try {
      created = fstatSync(fd, { bigint: true });
      writeFileSync(fd, payload);
    } finally {
      closeSync(fd);
    }
    if (!initial) {
      renameSync(temporary, path);
      created = undefined;
      return;
    }
    // Publish the complete first snapshot without replacing another owner's file.
    linkSync(temporary, path);
    return created;
  } finally {
    if (created) discard(temporary, created);
  }
}

// Synchronous scopes nest in stack order. Use separate processes for parallel runs.
// Pass only catalog identifiers and counts, never arbitrary arguments or logs.
export class Run {
  #data;
  #directories;
  #parent = process.env.RUN_HISTORY_PARENT_ID;
  #start = performance.now();
  #marker;
  #transcript;
  #savedQueue = {};

  constructor(root, project, { kind = "test", ...fields } = {}) {
    if (!id(project) || !kindOfRun(kind)) throw new Error("Invalid run project or kind");
    const source = process.env.RUN_HISTORY_SOURCE;
    if (!sources.has(source) || source === "unknown") {
      throw new Error("Set RUN_HISTORY_SOURCE to codex, claude, cli, desktop, hook, ci or builder");
    }
    const startedAt = new Date().toISOString();
    this.#data = {
      schemaVersion: 1, runId: "run-" + randomUUID().replaceAll("-", ""),
      parentRunId: id(this.#parent) ? this.#parent : null, project, kind, startedAt,
      host: ({ darwin: "macos", win32: "windows", linux: "linux" })[process.platform] ?? "other",
      source, ownerPid: process.pid,
      status: "running", durationMs: null, steps: [], ...metadata(fields),
    };
    const { BUILDER_QUEUE_RUN_ID: queue, BUILDER_QUEUE_TASK_ID: task } = process.env;
    const worker = process.env.BUILDER_QUEUE_WORKER === "1";
    if (worker && this.#data.executionMode) this.#data.executionMode = "standard";
    const independent = ["quick", "direct"].includes(this.#data.executionMode);
    if (independent) {
      this.#data.queueRunId = null;
    } else if (id(queue)) {
      this.#data.queueRunId = queue;
      if (id(task)) this.#data.queueTaskId = task;
    } else if (queue === undefined && !worker) {
      this.#data.queueRunId = null;
    }
    const month = startedAt.slice(0, 7);
    this.#directories = [
      join(realpathSync(root), "tools", kind === "test" ? "testing" : "builder", "running-history", month),
      join(mirrorDirectory(), month),
    ];
    const [local, mirror] = this.#directories.map(directory => ensureDirectory(directory));
    if (sameFile(local, mirror)) throw new Error("Host and project history must be separate");
    // A long-running Node test can go an hour without another step. A zero-byte
    // hint lets Activity find it without opening every completed JSON snapshot.
    const path = join(this.#directories[1], this.runId + ".live");
    const handle = openSync(path, "wx", 0o600);
    try {
      this.#marker = fstatSync(handle, { bigint: true });
    } finally {
      closeSync(handle);
    }
    try {
      this.#publish(true);
    } catch (error) {
      discard(path, this.#marker, 0n);
      throw error;
    }
    if (independent) {
      for (const key of ["BUILDER_QUEUE_RUN_ID", "BUILDER_QUEUE_TASK_ID", "BUILDER_TEST_RECEIPT"]) {
        if (Object.hasOwn(process.env, key)) this.#savedQueue[key] = process.env[key];
        delete process.env[key];
      }
    }
    process.env.RUN_HISTORY_PARENT_ID = this.runId;
  }

  get runId() { return this.#data.runId; }

  #publish(initial = false) {
    const payload = JSON.stringify(this.#data) + "\n";
    if (initial) {
      const [local, mirror] = this.#directories;
      const created = write(mirror, this.runId, payload, true);
      try {
        write(local, this.runId, payload, true);
      } catch (error) {
        discard(join(mirror, this.runId + ".json"), created, BigInt(Buffer.byteLength(payload)));
        throw error;
      }
      return;
    }
    for (const directory of this.#directories) {
      try {
        write(directory, this.runId, payload);
      } catch (error) {
        console.error("Run history write failed for " + directory + ": " + error.message);
      }
    }
  }

  #checkActive() {
    if (this.#data.status !== "running" || process.env.RUN_HISTORY_PARENT_ID !== this.runId) {
      throw new Error("Run is not the active scope");
    }
  }

  // Raw output stays on this host. The two snapshots share only its opaque basename.
  openDiagnostics() {
    this.#checkActive();
    if (this.#transcript !== undefined) throw new Error("Run diagnostics already open");
    const ref = this.runId + ".log";
    const directory = join(dirname(this.#directories[1]), this.#data.project + "-diagnostics");
    this.#transcript = openTranscript(directory, ref);
    this.update({ diagnosticRef: ref });
    return {
      ref,
      write: chunk => {
        this.#checkActive();
        writeFileSync(this.#transcript, chunk);
      },
    };
  }

  #apply(fields, terminal = false) {
    this.#checkActive();
    Object.assign(this.#data, metadata(fields, {
      runId: this.runId, executionMode: this.#data.executionMode, terminal,
    }));
  }

  update(fields) {
    this.#apply(fields);
    this.#publish();
  }

  finish(status, fields = {}) {
    if (!statuses.has(status) || status === "running") throw new Error("Invalid terminal run status");
    this.#apply(fields, true);
    this.#data.status = status;
    this.#data.durationMs = Math.floor(performance.now() - this.#start);
    delete this.#data.ownerPid;
    for (const step of this.#data.steps) {
      if (step.status === "running") step.status = status === "cancelled" ? "cancelled" : "interrupted";
    }
    try {
      this.#publish();
    } finally {
      discard(join(this.#directories[1], this.runId + ".live"), this.#marker, 0n);
      Object.assign(process.env, this.#savedQueue);
      if (this.#parent === undefined) delete process.env.RUN_HISTORY_PARENT_ID;
      else process.env.RUN_HISTORY_PARENT_ID = this.#parent;
      if (this.#transcript !== undefined) {
        try {
          closeSync(this.#transcript);
        } catch (error) {
          console.error("Run diagnostics close failed: " + error.message);
        }
      }
    }
  }
}
