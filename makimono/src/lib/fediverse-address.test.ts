import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  formatFediverseAddress,
  parseFediverseAddress,
} from "./fediverse-address";

describe("Session 8 Ch3 — parseFediverseAddress (anti-Cloudflare Email Obfuscation)", () => {
  it("sépare @handle@domain en deux champs sans séquence email contiguë", () => {
    const parsed = parseFediverseAddress("@naruto@jjshinobi.dev", "naruto");
    assert.deepEqual(parsed, { handle: "naruto", domain: "jjshinobi.dev" });
    assert.equal(parsed.handle.includes("@"), false);
    assert.equal(parsed.domain?.includes("@"), false);
    assert.equal(formatFediverseAddress(parsed.handle, parsed.domain), "@naruto@jjshinobi.dev");
  });

  it("accepte un format sans @ initial et les sous-domaines", () => {
    assert.deepEqual(
      parseFediverseAddress("  ymclash@forge.sub.jjshinobi.dev  ", "ymclash"),
      { handle: "ymclash", domain: "forge.sub.jjshinobi.dev" },
    );
  });

  it("gère les handles locaux sans domaine et les valeurs absentes", () => {
    assert.deepEqual(parseFediverseAddress("@naruto", "naruto"), {
      handle: "naruto",
      domain: null,
    });
    assert.deepEqual(parseFediverseAddress(null, "@naruto"), {
      handle: "naruto",
      domain: null,
    });
    assert.deepEqual(parseFediverseAddress("  ", "naruto"), {
      handle: "naruto",
      domain: null,
    });
    assert.equal(formatFediverseAddress("naruto", null), "@naruto");
  });
});

