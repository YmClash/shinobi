import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  SHIKI_BUNDLED_THEMES,
  SHIKI_DUAL_THEME_OPTIONS,
  SHIKI_THEMES,
  highlightCode,
  normalizeShikiLanguage,
} from "./shiki";

describe("shiki dual-theme config (Phase P4 — Parchemin & dark themes)", () => {
  it("uses vitesse-dark + github-light with defaultColor: false and drops vitesse-light", () => {
    assert.equal(SHIKI_THEMES.dark, "vitesse-dark");
    assert.equal(SHIKI_THEMES.light, "github-light");
    assert.deepEqual([...SHIKI_BUNDLED_THEMES], ["vitesse-dark", "github-light"]);
    assert.equal(SHIKI_DUAL_THEME_OPTIONS.defaultColor, false);
  });

  it("emits both --shiki-dark and --shiki-light CSS variables without bare inline color:#", async () => {
    const html = await highlightCode('fn main() { let msg = "shinobi"; println!("{msg}"); }', "rs");

    assert.match(html, /class="shiki\b/);
    assert.match(html, /--shiki-dark:/);
    assert.match(html, /--shiki-light:/);
    assert.match(html, /--shiki-dark-bg:/);
    assert.match(html, /--shiki-light-bg:/);

    // Garde-fou #1 : `defaultColor: false` ne doit jamais laisser de `color:#…`
    // ni `background-color:#…` brut hors variables CSS `--shiki-*`.
    const styleAttrMatches = [...html.matchAll(/style="([^"]*)"/g)];
    assert.ok(styleAttrMatches.length > 0, "expected inline style attributes on pre/span");
    for (const match of styleAttrMatches) {
      const styleValue = match[1];
      assert.doesNotMatch(
        styleValue,
        /(?:^|;)\s*(?:background-)?color\s*:/i,
        `unexpected bare inline color property in style="${styleValue}"`,
      );
    }
  });

  it("normalizes common language aliases and falls back to text", () => {
    assert.equal(normalizeShikiLanguage("RS"), "rust");
    assert.equal(normalizeShikiLanguage("yml"), "yaml");
    assert.equal(normalizeShikiLanguage("py"), "python");
    assert.equal(normalizeShikiLanguage("unknown-ext"), "text");
  });
});
