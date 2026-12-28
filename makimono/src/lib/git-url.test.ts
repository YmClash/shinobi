import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  DEFAULT_GIT_BASE_URL,
  getGitCloneUrl,
  getGitCloneUrlWithAuth,
  normalizeGitBaseUrl,
} from "./git-url";

describe("git-url helpers (new URL parsing)", () => {
  it("handles bare host without scheme (api.jjshinobi.dev)", () => {
    assert.equal(
      getGitCloneUrl("naruto", "kunai-calc", "api.jjshinobi.dev"),
      "https://api.jjshinobi.dev/naruto/kunai-calc.git",
    );
    assert.equal(
      getGitCloneUrlWithAuth("naruto", "kunai-calc", "VOTRE_PAT", "api.jjshinobi.dev"),
      "https://naruto:VOTRE_PAT@api.jjshinobi.dev/naruto/kunai-calc.git",
    );
  });

  it("handles https base URL without trailing slash (https://jjshinobi.dev)", () => {
    assert.equal(
      getGitCloneUrl("naruto", "kunai-calc", "https://jjshinobi.dev"),
      "https://jjshinobi.dev/naruto/kunai-calc.git",
    );
    assert.equal(
      getGitCloneUrlWithAuth("naruto", "kunai-calc", "VOTRE_PAT", "https://jjshinobi.dev"),
      "https://naruto:VOTRE_PAT@jjshinobi.dev/naruto/kunai-calc.git",
    );
  });

  it("handles https base URL with trailing slash(es) (https://jjshinobi.dev/)", () => {
    assert.equal(
      getGitCloneUrl("naruto", "kunai-calc", "https://jjshinobi.dev/"),
      "https://jjshinobi.dev/naruto/kunai-calc.git",
    );
    assert.equal(
      getGitCloneUrlWithAuth("naruto", "kunai-calc", "VOTRE_PAT", "https://jjshinobi.dev///"),
      "https://naruto:VOTRE_PAT@jjshinobi.dev/naruto/kunai-calc.git",
    );
  });

  it("handles local http base URL with port (http://localhost:3001)", () => {
    assert.equal(
      getGitCloneUrl("naruto", "kunai-calc", "http://localhost:3001"),
      "http://localhost:3001/naruto/kunai-calc.git",
    );
    assert.equal(
      getGitCloneUrlWithAuth("naruto", "kunai-calc", "VOTRE_PAT", "http://localhost:3001"),
      "http://naruto:VOTRE_PAT@localhost:3001/naruto/kunai-calc.git",
    );
  });

  it("avoids duplicate .git suffix and falls back safely on empty or invalid base", () => {
    assert.equal(
      getGitCloneUrl("naruto", "kunai-calc.git", "https://jjshinobi.dev"),
      "https://jjshinobi.dev/naruto/kunai-calc.git",
    );
    assert.equal(normalizeGitBaseUrl("").origin, DEFAULT_GIT_BASE_URL);
    assert.equal(normalizeGitBaseUrl("javascript:alert(1)").origin, DEFAULT_GIT_BASE_URL);
  });
});