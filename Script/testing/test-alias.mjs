// Source: 0_devControl/test_support/test-alias.mjs. Keep selectors in the owning package.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { constants } from "node:os";
import { Run } from "./run-history.mjs";

const previews = new Set(["--help", "-h", "--version", "-V", "--plan", "--preview", "--dry-run", "--list", "--no-run"]);

async function execute(program, args) {
  const child = spawn(program, args, { stdio: "inherit" });
  const interrupt = () => child.kill("SIGINT");
  const terminate = () => child.kill("SIGTERM");
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", terminate);
  try {
    const [code, signal] = await once(child, "exit");
    return signal ? 128 + constants.signals[signal] : code;
  } catch (error) {
    console.error(error.message);
    return error.code === "ENOENT" ? 127 : 126;
  } finally {
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", terminate);
  }
}

function preview(commands, extra) {
  const [, program, ...args] = commands[0];
  const vitest = args[0]?.endsWith("/vitest.mjs");
  if (!extra.some(arg => previews.has(arg) || (vitest && arg === "-v"))) return;
  // A chain's earlier steps would still execute. Only delegate safe leaf requests.
  if (commands.length === 1 && !extra.some(arg => ["--plan", "--preview", "--dry-run"].includes(arg))) {
    const [flag, ...filters] = extra;
    if (vitest && flag === "--list") return execute(program, [args[0], "list", ...filters]);
    if (flag === "--version" || flag === "-V" || (vitest && flag === "-v")) {
      // Vitest handles --version only without the run subcommand.
      return execute(program, vitest ? [args[0], "--version"] : ["--version"]);
    }
    if (flag === "--help" || flag === "-h") {
      if (vitest) return execute(program, [...args, flag, ...filters.filter(arg => arg === "--expand-help")]);
      return execute(program, program === "cargo" ? [...args, flag] : [flag]);
    }
    const separator = extra.indexOf("--");
    if (program === "cargo" && separator >= 0 && extra.indexOf("--list") > separator) {
      return execute(program, [...args, ...extra]);
    }
  }
  for (const [name] of commands) console.log(name);
  return 0;
}

export async function runAlias(root, project, alias, commands) {
  const extra = process.argv.slice(2);
  const noRun = extra.indexOf("--no-run");
  const separator = extra.indexOf("--");
  const compile = commands.length === 1 && commands[0][1] === "cargo" && noRun >= 0
    && (separator < 0 || noRun < separator);
  const plan = preview(commands, compile ? extra.filter(arg => arg !== "--no-run") : extra);
  if (plan !== undefined) return plan;
  const steps = [];
  const run = new Run(root, project, { stage: alias, kind: compile ? "build" : "test" });
  try {
    for (const [name, program, ...args] of commands) {
      const step = { name, status: "running" };
      steps.push(step);
      run.update({ steps });
      const start = performance.now();
      if (steps.length === commands.length) args.push(...extra);
      const code = await execute(program, args);
      step.durationMs = Math.floor(performance.now() - start);
      step.status = code === 0 ? "passed" : [130, 143].includes(code) ? "cancelled" : "failed";
      if (code !== 0) {
        run.finish(step.status, { steps, exitCode: code });
        return code;
      }
    }
  } catch (error) {
    steps.at(-1).status = "failed";
    run.finish("failed", { steps });
    throw error;
  }
  run.finish("passed", { steps, exitCode: 0 });
  return 0;
}
