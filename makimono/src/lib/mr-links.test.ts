import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { resolveMrPresentation } from "./mr-links";

const PARENT_ID = "11111111-1111-1111-1111-111111111111";
const FORK_ID = "22222222-2222-2222-2222-222222222222";

describe("mr-links helpers (Phase P3 — cross-repo MR links & badges)", () => {
  it("resolves intra-repo MR locally", () => {
    const view = resolveMrPresentation(
      {
        number: 4,
        repository_id: PARENT_ID,
        source_repository_id: null,
        cross_repo: false,
        source_branch: "feat/ui",
        target_branch: "main",
        target_owner: "naruto",
        target_repo: "kunai-calc",
        source_owner: null,
        source_repo: null,
      },
      "naruto",
      "kunai-calc",
      PARENT_ID,
    );

    assert.equal(view.href, "/naruto/kunai-calc/mrs/4");
    assert.equal(view.isOutgoing, false);
    assert.equal(view.isIncomingCrossRepo, false);
    assert.equal(view.isCrossRepo, false);
    assert.equal(view.numberLabel, "#4");
    assert.equal(view.sourceBranchLabel, "feat/ui");
    assert.equal(view.targetBranchLabel, "main");
    assert.equal(view.targetUnavailable, false);
    assert.equal(view.sourceUnavailable, false);
  });

  it("points outgoing cross-repo MR on a fork to the target repository with disambiguated number", () => {
    const view = resolveMrPresentation(
      {
        number: 16,
        repository_id: PARENT_ID,
        source_repository_id: FORK_ID,
        cross_repo: true,
        source_branch: "feat/d6-test",
        target_branch: "main",
        target_owner: "naruto",
        target_repo: "kunai-calc",
        source_owner: "ymclash",
        source_repo: "kunai-calc",
      },
      "ymclash",
      "kunai-calc",
      FORK_ID,
    );

    assert.equal(view.href, "/naruto/kunai-calc/mrs/16");
    assert.equal(view.isOutgoing, true);
    assert.equal(view.isIncomingCrossRepo, false);
    assert.equal(view.isCrossRepo, true);
    assert.equal(view.numberLabel, "naruto/kunai-calc#16");
    assert.equal(view.targetRepoSlug, "naruto/kunai-calc");
    assert.equal(view.sourceBranchLabel, "feat/d6-test");
    assert.equal(view.targetBranchLabel, "naruto/kunai-calc:main");
    assert.equal(view.targetUnavailable, false);
    assert.equal(view.sourceUnavailable, false);
  });

  it("disambiguates local #1 and outgoing parent #1 on a fork", () => {
    const localMr = resolveMrPresentation(
      {
        number: 1,
        repository_id: FORK_ID,
        source_repository_id: null,
        cross_repo: false,
        source_branch: "fix/local",
        target_branch: "main",
        target_owner: "ymclash",
        target_repo: "kunai-calc",
      },
      "ymclash",
      "kunai-calc",
      FORK_ID,
    );
    const outgoingMr = resolveMrPresentation(
      {
        number: 1,
        repository_id: PARENT_ID,
        source_repository_id: FORK_ID,
        cross_repo: true,
        source_branch: "feat/upstream",
        target_branch: "main",
        target_owner: "naruto",
        target_repo: "kunai-calc",
        source_owner: "ymclash",
        source_repo: "kunai-calc",
      },
      "ymclash",
      "kunai-calc",
      FORK_ID,
    );

    assert.equal(localMr.href, "/ymclash/kunai-calc/mrs/1");
    assert.equal(localMr.numberLabel, "#1");
    assert.equal(outgoingMr.href, "/naruto/kunai-calc/mrs/1");
    assert.equal(outgoingMr.numberLabel, "naruto/kunai-calc#1");
  });

  it("keeps incoming cross-repo MR clickable on the parent and prefixes source fork branch", () => {
    const view = resolveMrPresentation(
      {
        number: 16,
        repository_id: PARENT_ID,
        source_repository_id: FORK_ID,
        cross_repo: true,
        source_branch: "feat/d6-test",
        target_branch: "main",
        target_owner: "naruto",
        target_repo: "kunai-calc",
        source_owner: "ymclash",
        source_repo: "kunai-calc",
      },
      "naruto",
      "kunai-calc",
      PARENT_ID,
    );

    assert.equal(view.href, "/naruto/kunai-calc/mrs/16");
    assert.equal(view.isOutgoing, false);
    assert.equal(view.isIncomingCrossRepo, true);
    assert.equal(view.numberLabel, "#16");
    assert.equal(view.sourceRepoSlug, "ymclash/kunai-calc");
    assert.equal(view.sourceBranchLabel, "ymclash/kunai-calc:feat/d6-test");
    assert.equal(view.targetBranchLabel, "main");
    assert.equal(view.sourceUnavailable, false);
    assert.equal(view.targetUnavailable, false);
  });

  it("keeps incoming cross-repo MR clickable even when source fork is deleted or private (source_* null)", () => {
    const view = resolveMrPresentation(
      {
        number: 17,
        repository_id: PARENT_ID,
        source_repository_id: FORK_ID,
        cross_repo: true,
        source_branch: "feat/secret",
        target_branch: "main",
        target_owner: "naruto",
        target_repo: "kunai-calc",
        source_owner: null,
        source_repo: null,
      },
      "naruto",
      "kunai-calc",
      PARENT_ID,
    );

    assert.equal(view.href, "/naruto/kunai-calc/mrs/17");
    assert.equal(view.isOutgoing, false);
    assert.equal(view.isIncomingCrossRepo, true);
    assert.equal(view.sourceRepoSlug, null);
    assert.equal(view.sourceBranchLabel, "feat/secret");
    assert.equal(view.sourceUnavailable, true);
    assert.equal(view.targetUnavailable, false);
  });

  it("disables link cleanly when outgoing cross-repo target is deleted or private (target_* null)", () => {
    // Avec currentRepoId
    const withId = resolveMrPresentation(
      {
        number: 18,
        repository_id: PARENT_ID,
        source_repository_id: FORK_ID,
        cross_repo: true,
        source_branch: "feat/orphan",
        target_branch: "main",
        target_owner: null,
        target_repo: null,
        source_owner: "ymclash",
        source_repo: "kunai-calc",
      },
      "ymclash",
      "kunai-calc",
      FORK_ID,
    );

    assert.equal(withId.href, null);
    assert.equal(withId.isOutgoing, true);
    assert.equal(withId.targetUnavailable, true);
    assert.equal(withId.targetRepoSlug, null);
    assert.equal(withId.numberLabel, "#18");

    // Sans currentRepoId (détection par null explicite sur target_*)
    const withoutId = resolveMrPresentation(
      {
        number: 18,
        cross_repo: true,
        source_branch: "feat/orphan",
        target_branch: "main",
        target_owner: null,
        target_repo: null,
        source_owner: "ymclash",
        source_repo: "kunai-calc",
      },
      "ymclash",
      "kunai-calc",
    );

    assert.equal(withoutId.href, null);
    assert.equal(withoutId.isOutgoing, true);
    assert.equal(withoutId.targetUnavailable, true);
  });

  it("falls back safely when currentRepoId or slug fields are omitted (legacy payload / detail view)", () => {
    // Page détail (sans currentRepoId) sur le parent
    const detailIncoming = resolveMrPresentation(
      {
        number: 16,
        cross_repo: true,
        source_branch: "feat/d6",
        target_branch: "main",
        target_owner: "naruto",
        target_repo: "kunai-calc",
        source_owner: "ymclash",
        source_repo: "kunai-calc",
      },
      "naruto",
      "kunai-calc",
    );
    assert.equal(detailIncoming.isOutgoing, false);
    assert.equal(detailIncoming.isIncomingCrossRepo, true);
    assert.equal(detailIncoming.href, "/naruto/kunai-calc/mrs/16");

    // Payload legacy sans repository_id ni target_* (undefined)
    const legacy = resolveMrPresentation(
      {
        number: 5,
        cross_repo: true,
        source_branch: "feat/legacy",
        target_branch: "main",
      },
      "naruto",
      "kunai-calc",
    );
    assert.equal(legacy.isOutgoing, false);
    assert.equal(legacy.href, "/naruto/kunai-calc/mrs/5");
    assert.equal(legacy.targetUnavailable, false);
    assert.equal(legacy.sourceUnavailable, false);
  });
});

