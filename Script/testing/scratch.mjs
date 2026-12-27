// Standalone test directory policy. Source: 0_devControl/test_support/scratch.mjs.
import { lstatSync, mkdirSync, mkdtempSync, realpathSync, rmSync, statSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { isAbsolute, join, parse, sep } from "node:path";

function allocate(parent, prefix) {
  if (!isAbsolute(parent)) throw new Error("Expected an absolute scratch path");
  let current = parse(parent).root;
  for (const part of parent.slice(current.length).split(sep)) {
    current = join(current, part);
    if (!lstatSync(current, { throwIfNoEntry: false }) && current !== "/Volumes/APFS" && current !== "/Volumes") {
      try {
        mkdirSync(current, { mode: 0o700 });
      } catch (error) {
        if (error.code !== "EEXIST") throw error;
      }
    }
    if (!lstatSync(current).isDirectory()) throw new Error("Redirected scratch path: " + current);
  }
  return mkdtempSync(join(parent, prefix));
}

function create(project, prefix, category) {
  if (!["testing", "worktrees"].includes(category)
      || typeof project !== "string" || !/^[\w-]+$/.test(project)
      || typeof prefix !== "string" || !/^[\w-]+$/.test(prefix)) {
    throw new Error("Invalid scratch name");
  }
  const relative = join("0_tmp", category, project);
  const mac = process.platform === "darwin";
  if (!mac && process.platform !== "win32") return mkdtempSync(join(realpathSync(tmpdir()), prefix));

  try {
    if (mac) {
      const volume = lstatSync("/Volumes/APFS");
      if (!volume.isDirectory() || volume.dev === statSync("/Volumes").dev) throw new Error("APFS is not mounted");
      return allocate(join("/Volumes/APFS", relative), prefix);
    }
    return allocate(join("D:/Code", relative), prefix);
  } catch (error) {
    const local = process.env.LOCALAPPDATA;
    if (!mac && (!local || !/^[A-Za-z]:[\\/]/.test(local))) {
      throw new Error("Expected an absolute LOCALAPPDATA", { cause: error });
    }
    const fallback = mac ? join(homedir(), "Code") : local;
    const parent = join(fallback, relative);
    console.error("Cannot allocate scratch (" + error.message + "). Trying " + parent);
    return allocate(parent, prefix);
  }
}

const owned = new Map();

export function scratch(project, prefix, category = "testing") {
  const path = create(project, prefix, category);
  owned.set(path, lstatSync(path, { bigint: true }));
  return path;
}

export function removeScratch(path) {
  const info = owned.get(path);
  const current = lstatSync(path, { bigint: true });
  if (!info || info.dev !== current.dev || info.ino !== current.ino || realpathSync(path) !== path) {
    throw new Error("Refusing to remove a foreign or relocated directory: " + path);
  }
  rmSync(path, { recursive: true, maxRetries: 3 });
  owned.delete(path);
}
