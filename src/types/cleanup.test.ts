import { describe, expect, it } from "vitest";
import { candidateIdsForProject, cleanableRows, type Project } from "./cleanup";

function project(rust: Project["rust"]): Project {
  return {
    id: "p1",
    name: "demo",
    path: "/tmp/demo",
    root: "/tmp",
    kind: "rust",
    kinds: ["rust"],
    isWorkspace: false,
    isGit: false,
    isWorktree: false,
    mainWorktree: false,
    repo: null,
    branch: null,
    head: null,
    totalBytes: 0,
    buildBytes: 0,
    sourceBytes: 0,
    depsBytes: 0,
    otherBytes: 0,
    cleanableBytes: 0,
    cleanableCount: 0,
    protectedBytes: 0,
    activityMs: null,
    status: "cleanable",
    statusReasons: [],
    protectedReasons: [],
    rust,
  };
}

describe("cleanup selection helpers", () => {
  it("only exposes verified cleanable rows with candidate ids", () => {
    const p = project({
      manifestPath: "/tmp/demo/Cargo.toml",
      workspaceRoot: "/tmp/demo",
      targetDir: "/tmp/demo/target",
      buildDir: "/tmp/demo/target",
      sameDir: true,
      shared: false,
      outsideAuthorized: false,
      buildState: "idle",
      buildStateReasons: [],
      cargoVersion: "1.95.0",
      cargoVersionVerified: true,
      error: null,
      cleanableBytes: 1024,
      cleanableCount: 1,
      customDir: false,
      profiles: [
        {
          dir: "/tmp/demo/target/debug",
          label: "debug",
          triple: null,
          lockPath: "/tmp/demo/target/debug/.cargo-lock",
          targetLockPath: null,
          buildState: "idle",
          buildStateReasons: [],
          incrementalBytes: 2048,
          fingerprintBytes: 0,
          depsBytes: 0,
          buildBytes: 0,
          docBytes: 0,
          examplesBytes: 0,
          binaryBytes: 0,
          unknownBytes: 0,
          cleanableBytes: 1024,
          cleanableCount: 1,
          rows: [
            {
              id: "r1",
              candidateId: "u1",
              kind: "incremental_unit",
              name: "a/s-1",
              path: "/tmp/demo/target/debug/incremental/a/s-1",
              profile: "debug",
              triple: null,
              status: "cleanable",
              allocatedBytes: 1024,
              reclaimableBytes: 1024,
              sharedHardlinkBytes: 0,
              logicalBytes: 512,
              files: 2,
              newestMtimeMs: 1,
              reasons: [],
              defaultSelected: true,
            },
            {
              id: "r2",
              candidateId: "u2",
              kind: "incremental_unit",
              name: "b/s-2",
              path: "/tmp/demo/target/debug/incremental/b/s-2",
              profile: "debug",
              triple: null,
              status: "protected",
              allocatedBytes: 2048,
              reclaimableBytes: 2048,
              sharedHardlinkBytes: 0,
              logicalBytes: 2048,
              files: 1,
              newestMtimeMs: 1,
              reasons: ["保护"],
              defaultSelected: false,
            },
          ],
        },
      ],
    });
    expect(cleanableRows(p).map((r) => r.candidateId)).toEqual(["u1"]);
    expect(candidateIdsForProject(p)).toEqual(["u1"]);
    expect(candidateIdsForProject(null)).toEqual([]);
    expect(cleanableRows(project(null))).toEqual([]);
  });
});
