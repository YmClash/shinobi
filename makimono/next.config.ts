import type { NextConfig } from "next";

// Backend URL: configurable via env var pour Docker (http://taijutsu:3000)
// En dev local: http://localhost:3000 (défaut)
const taijutsuUrl = process.env.TAIJUTSU_URL || "http://localhost:3000";

const nextConfig: NextConfig = {
  // Cloudflare Tunnel: autoriser le HMR depuis le domaine public
  allowedDevOrigins: ["jjshinobi.dev"],

  // Mode standalone : produit un serveur autonome sans node_modules
  // Requis pour le Dockerfile multi-stage (Stage 3 runtime slim)
  output: "standalone",

  // Timeout HTTP étendu pour le streaming SSE (Sensei chat), le chargement
  // initial d'Ollama (~30s cold start), le Sync Hook Git et le drain D2 (120s).
  httpAgentOptions: {
    keepAlive: true,
  },

  experimental: {
    // Next.js 16 : défaut 30s trop court pour git-receive-pack (Sync Hook / drain D2)
    // et les requêtes SSE longues.
    proxyTimeout: 180_000,
  },

  // Proxy API & Git Smart HTTP requests to the Taijutsu backend
  // En dev: localhost:3000 | En Docker: http://taijutsu:3000 (réseau shinobi)
  //
  // IMPORTANT:
  // - /api/ipfs/* est géré par le route handler Next.js local
  //   (app/api/ipfs/[cid]/route.ts — proxy IPFS anti-CORS).
  // - Si un `middleware.ts` / `proxy.ts` est ajouté à l'avenir, il DOIT exclure
  //   `info/refs`, `git-upload-pack` et `git-receive-pack` de son matcher
  //   (sinon Next.js bufferise le body à 10 Mo et casse le streaming Git).
  async rewrites() {
    // Lookahead négatif sur :owner pour ne jamais intercepter les routes réservées
    // sans bloquer un handle commençant par un préfixe (ex. `api-tools`).
    const gitOwner = ":owner((?!api/|_next/|actors/|health/|metrics/|nodeinfo/)[^/]+)";

    return {
      // Exécuté AVANT les routes dynamiques `app/[owner]/[repo]/*` :
      // permet `git clone/push https://jjshinobi.dev/{owner}/{repo}[.git]`
      // sans jamais entrer en collision avec les pages UI Makimono.
      beforeFiles: [
        {
          source: `/${gitOwner}/:repo/info/refs`,
          destination: `${taijutsuUrl}/:owner/:repo/info/refs`,
        },
        {
          source: `/${gitOwner}/:repo/git-upload-pack`,
          destination: `${taijutsuUrl}/:owner/:repo/git-upload-pack`,
        },
        {
          source: `/${gitOwner}/:repo/git-receive-pack`,
          destination: `${taijutsuUrl}/:owner/:repo/git-receive-pack`,
        },
      ],
      afterFiles: [
        {
          // Match /api/* SAUF /api/ipfs/*
          source: "/api/:path((?!ipfs).*)",
          destination: `${taijutsuUrl}/api/:path*`,
        },
        {
          source: "/health",
          destination: `${taijutsuUrl}/health`,
        },
        {
          source: "/metrics",
          destination: `${taijutsuUrl}/metrics`,
        },
        // Phase 31 — Federation Dashboard: proxy ActivityPub & NodeInfo
        // These endpoints live outside /api/ (Fediverse convention)
        {
          source: "/actors/:path*",
          destination: `${taijutsuUrl}/actors/:path*`,
        },
        {
          source: "/nodeinfo/:path*",
          destination: `${taijutsuUrl}/nodeinfo/:path*`,
        },
      ],
      fallback: [],
    };
  },
};

export default nextConfig;
