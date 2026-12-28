import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  buildRepoRawUrl,
  isRasterImagePath,
  isSvgPath,
  resolveRepoRawImageUrl,
  type RepoFileContext,
} from "./repo-raw-url";

const ROOT_CTX: RepoFileContext = {
  owner: "naruto",
  repo: "kunai-calc",
  revision: "main",
  currentFilePath: "README.md",
};

const SUBDIR_CTX: RepoFileContext = {
  owner: "naruto",
  repo: "kunai-calc",
  revision: "feat/d6-test",
  currentFilePath: "docs/guide/intro.md",
};

describe("Phase P5 — buildRepoRawUrl", () => {
  it("préserve les slashes dans revision (pas de %2F) et encode path", () => {
    const url = buildRepoRawUrl("naruto", "kunai-calc", "feat/d6-test", "docs/my schema.png");
    assert.equal(
      url,
      "/api/v1/repos/naruto/kunai-calc/raw/feat/d6-test?path=docs%2Fmy%20schema.png",
    );
    assert.ok(!url.includes("feat%2Fd6-test"), "revision ne doit pas contenir %2F");
  });

  it("gère les branches imbriquées kage-bunshin/...", () => {
    const url = buildRepoRawUrl("naruto", "kunai-calc", "kage-bunshin/fix/123", "logo.svg");
    assert.equal(
      url,
      "/api/v1/repos/naruto/kunai-calc/raw/kage-bunshin/fix/123?path=logo.svg",
    );
  });
});

describe("Phase P5 — resolveRepoRawImageUrl (cas valides)", () => {
  it("résout un chemin relatif simple depuis README.md racine", () => {
    assert.equal(
      resolveRepoRawImageUrl("docs/schema.png", ROOT_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/main?path=docs%2Fschema.png",
    );
    assert.equal(
      resolveRepoRawImageUrl("./logo.png", ROOT_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/main?path=logo.png",
    );
  });

  it("résout ../ depuis un sous-dossier sans sortir du dépôt", () => {
    assert.equal(
      resolveRepoRawImageUrl("../img/arch.svg", SUBDIR_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/feat/d6-test?path=docs%2Fimg%2Farch.svg",
    );
    assert.equal(
      resolveRepoRawImageUrl("../../assets/banner.webp", SUBDIR_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/feat/d6-test?path=assets%2Fbanner.webp",
    );
  });

  it("résout un chemin absolu dépôt (/assets/...) depuis la racine", () => {
    assert.equal(
      resolveRepoRawImageUrl("/assets/banner.png", SUBDIR_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/feat/d6-test?path=assets%2Fbanner.png",
    );
  });

  it("retire ?query et #fragment (ex. ?raw=true#gh-dark-mode-only)", () => {
    assert.equal(
      resolveRepoRawImageUrl("docs/diagram.svg?raw=true#gh-dark-mode-only", ROOT_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/main?path=docs%2Fdiagram.svg",
    );
  });

  it("décode proprement les espaces %20 et les % littéraux (%25)", () => {
    assert.equal(
      resolveRepoRawImageUrl("docs/mon%20sch%C3%A9ma.png", ROOT_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/main?path=docs%2Fmon%20sch%C3%A9ma.png",
    );
    assert.equal(
      resolveRepoRawImageUrl("docs/100%25.png", ROOT_CTX),
      "/api/v1/repos/naruto/kunai-calc/raw/main?path=docs%2F100%25.png",
    );
  });

  it("laisse passer les URLs http:// et https:// sans réécriture", () => {
    assert.equal(
      resolveRepoRawImageUrl("https://example.com/logo.png", ROOT_CTX),
      "https://example.com/logo.png",
    );
    assert.equal(
      resolveRepoRawImageUrl("http://cdn.example.org/a.webp?v=2", ROOT_CTX),
      "http://cdn.example.org/a.webp?v=2",
    );
  });
});

describe("Phase P5 — resolveRepoRawImageUrl (sécurité / rejets)", () => {
  it("bloque le path traversal au-dessus de la racine", () => {
    assert.equal(resolveRepoRawImageUrl("../secret.png", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("../../../etc/passwd", SUBDIR_CTX), "");
    assert.equal(resolveRepoRawImageUrl("/../secret.png", SUBDIR_CTX), "");
  });

  it("bloque %2e%2e et double encodage %252e%252e (même en sous-dossier)", () => {
    assert.equal(resolveRepoRawImageUrl("%2e%2e/secret.png", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("%2e%2e/secret.png", SUBDIR_CTX), "");
    assert.equal(resolveRepoRawImageUrl("%252e%252e/secret.png", SUBDIR_CTX), "");
    assert.equal(resolveRepoRawImageUrl("docs/%2e%2e/secret.png", ROOT_CTX), "");
  });

  it("bloque backslashes, NUL, encodage malformé et répertoires internes .jj / .git", () => {
    assert.equal(resolveRepoRawImageUrl("docs\\evil.png", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("docs%5cevil.png", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("docs/a%00.png", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("docs/%ZZ.png", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl(".jj/repo/store/x", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl(".git/HEAD", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("sub/.GIT/config", ROOT_CTX), "");
  });

  it("bloque //hôte, ancres et schémas dangereux", () => {
    assert.equal(resolveRepoRawImageUrl("//evil.tld/x.png", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("javascript:alert(1)", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("data:image/svg+xml,<svg/>", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("mailto:test@example.com", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("#section", ROOT_CTX), "");
    assert.equal(resolveRepoRawImageUrl("", ROOT_CTX), "");
  });
});

describe("Phase P5 — classifieurs d'extension image", () => {
  it("détecte les images raster et distingue les SVG", () => {
    for (const p of ["a.png", "b.JPG", "c.jpeg", "d.gif", "e.webp", "f.avif", "g.ico"]) {
      assert.equal(isRasterImagePath(p), true, `${p} doit être raster`);
      assert.equal(isSvgPath(p), false, `${p} ne doit pas être SVG`);
    }
    assert.equal(isRasterImagePath("diagram.svg"), false);
    assert.equal(isSvgPath("diagram.SVG"), true);
    assert.equal(isRasterImagePath("main.rs"), false);
  });
});

