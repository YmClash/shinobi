<p align="center">
  <br/>
  <strong>
    ███████╗██╗  ██╗██╗███╗   ██╗ ██████╗ ██████╗ ██╗<br/>
    ██╔════╝██║  ██║██║████╗  ██║██╔═══██╗██╔══██╗██║<br/>
    ███████╗███████║██║██╔██╗ ██║██║   ██║██████╔╝██║<br/>
    ╚════██║██╔══██║██║██║╚██╗██║██║   ██║██████╔╝██║<br/>
    ███████║██║  ██║██║██║ ╚████║╚██████╔╝██████╔╝██║<br/>
    ╚══════╝╚═╝  ╚═╝╚═╝╚═╝  ╚═══╝ ╚═════╝ ╚═════╝ ╚═╝<br/>
  </strong>
  <br/>
  <em>Next-Generation Federated Forge for Human/AI Collaboration</em>
  <br/><br/>
  <a href="#-quickstart"><img src="https://img.shields.io/badge/Rust-1.96+-orange?logo=rust" alt="Rust"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue" alt="License"></a>
  <a href="#-architecture"><img src="https://img.shields.io/badge/Architecture-Hexagonal-purple" alt="Architecture"></a>
  <a href="#-ai-triad--agent-hub"><img src="https://img.shields.io/badge/AI-Swarm%20%2B%20Triad-green" alt="AI"></a>
  <a href="#-federation"><img src="https://img.shields.io/badge/Federation-ActivityPub%20%2F%20ForgeFed-pink" alt="Federation"></a>
  <a href="#%EF%B8%8F-native-cicd--jutsu-runner--kage-bunshin--swarm"><img src="https://img.shields.io/badge/CI%2FCD-Jutsu%20%2B%20Kage%20Bunshin%20%2B%20Swarm-red" alt="CI/CD"></a>
  <a href="https://jjshinobi.dev"><img src="https://img.shields.io/badge/Live-jjshinobi.dev-black" alt="Live"></a>
</p>

---

## 🥷 What is Shinobi?

**Shinobi** is an experimental, next-generation **federated code forge** designed from the ground up for **human and AI collaboration**. It combines a Jujutsu-powered VCS, a complete project management suite (Merge Requests, Issues, Labels, Forks), a **native CI/CD runner with AI auto-healing and a multi-agent review tribunal**, strict **governance & AI privacy controls** (Merge Guards, atomic Branch Protection, owner Audit Log, Global Privacy Shield), a federated identity layer (ActivityPub/ForgeFed), and an AI context CLI (**ANBU**) — all in a single, self-hostable platform.

### Key Capabilities

| Feature | Description |
|---------|-------------|
| 🧬 **Semantic Code Memory** | Every commit is chunked via Tree-sitter (5 languages) and vectorized (Nomic ONNX 256d) for RAG search |
| 🤖 **AI Triad & Agent Hub** | Tensai (RAG archivist), Oracle (commit reviewer), Sensei (SSE mentor + CI healer) — provider-agnostic (`Ollama`, `Gemini`, `OpenAI`, `DeepSeek`, `vLLM`) with per-repo routing & Global Privacy Shield (`allow_external_llm`) |
| ⚡ **Jutsu Runner** | Native CI/CD — `jutsu.yml` at repo root, Docker stages (`bollard`), DAG `requires`, triggered on `git push` & MR |
| ⚔️ **Kage Bunshin** | AI auto-healing CI/CD — diagnoses failing stage, patches in shadow workspace, re-runs Docker, opens MR targeting `parent.ref_name`, auto-closes superseded shadow MRs & purges shadow branches |
| 🐝 **Swarm Tribunal** | 3-judge AI MR review (**Sannin · Oracle · Ronin**), `strict`/`majority`/`advisory` consensus, `jutsu/swarm` status, clickable `file:line` findings, shared `related_context` (up to 6 related files) |
| 🛡️ **Governance & Security** | **Merge Guards** (`ci_guard_mode` + `swarm_veto_blocks`), atomic push **Branch Protection** (`protected_branches`), strict human-owner **Audit Log** (`Settings → 📒 Audit Log`), `HttpOnly` JWT cookies + CSRF guard, `404` anti-oracle private repos |
| 🪝 **Chakra Webhooks** | Kafka→HTTP delivery, HMAC-SHA256, CloudEvents 1.0, SSRF guard, Redis exponential retry, Makimono CRUD |
| ⚔️ **Merge Requests** | Full lifecycle (create, review, approve, merge FF/Squash, safe Markdown) + **cross-repo MR** from forks |
| 🍴 **Forks** | Local forks + **federated forks** (`Offer(Fork)` → `Accept(Offer)`) |
| 🎯 **Issues & Labels** | Unified `#ID` counter (shared MR/Issue), repo-scoped colored labels M:N, timeline, AST-aware `@mentions` |
| 🔔 **Notifications** | In-app bell, MR/Review/Merge/Mention/Auto-Heal events, grouped by date |
| 🌍 **ActivityPub Federation** | WebFinger + NodeInfo 2.1 + Inbox/Outbox + RSA-2048 HTTP Signatures + Signed Fetch + federated `@user@domain` mentions |
| 🔀 **Git Smart HTTP** | `git`/`jj` push/pull/clone with PAT auth, gzip support, multi-tenant isolation & Makimono `*.git` proxy |
| 🥷 **ANBU CLI** | AI checkpoint capture (Antigravity/Copilot → IPFS Merkle DAG) + remote/local `anbu jutsu` pipeline control |
| 🎨 **4 Themes** | Ninja (dark), Cyberpunk (neon), Glass (blur), Scroll (parchment with WCAG AA+ contrast & dual-theme Shiki) |

---

## 🏗️ Architecture

Shinobi follows **Hexagonal Architecture** (Ports & Adapters) with strict dependency inversion across 5 Rust crates, a Next.js 16 frontend, and a standalone CLI.

> 📐 **Detailed Mermaid diagrams** are available in [`Docs/schema_V3/`](./Docs/schema_V3/) — global architecture, hexagonal layers, Docker infrastructure, database ERD, E2E pipeline, federation flows, and cross-repo MR lifecycle.

```
┌─────────────────────────────────────────────────────────────────────────┐
│             📜 MAKIMONO — Frontend [Next.js 16.4 + React 19 + Bun]      │
│  4 themes · Shiki dual-theme · inFlight cache · Jutsus ⚡ · HealPanel   │
│  🐝 Council · Settings (General / Webhooks / Audit Log) · *.git proxy   │
├─────────────────────────────────────────────────────────────────────────┤
│             🧠 TAIJUTSU — Core Engine [Rust 1.96 + Axum 0.8 + Tokio]    │
│                                                                         │
│  🌐 REST API · ⚡ gRPC (7 RPCs) · 🔀 Git Smart HTTP (Branch Protection) │
│  🔐 Auth: HttpOnly Cookie + CSRF + PAT + GitHub OAuth (GETDEL) + RBAC   │
│  ⚙️  Use Cases · Service Accounts (first-class AI bots) · Privacy Shield│
│  🔄 Workers: Purge · Inbox · Chakra ×2 · Jutsu · Kage Bunshin (+WD) ·   │
│              Swarm Tribunal (+Watchdog)                                 │
├────────────┬──────────┬──────────────┬──────────┬───────────────────────┤
│ 💾 Fūinjutsu│ 🐝 Genjutsu│ 📨 Nen       │ 📁 VCS    │ 🤖 AI & Agent Hub     │
│ PostgreSQL │ IPFS Kubo│ Kafka KRaft  │ jj-lib   │ Tensai · Oracle ·     │
│ + pgvector │ Merkle   │ VCS · Chakra │ 100%     │ Sensei · Swarm (3)    │
│ + Redis 8  │ DAG IPLD │ Jutsu · KB · │ natif    │ Ollama / Gemini /     │
│ (40 mig.)  │          │ Swarm        │ (lazy)   │ OpenAI/DeepSeek/vLLM  │
├────────────┴──────────┴──────────────┴──────────┴───────────────────────┤
│   ⚡ JUTSU RUNNER + ⚔️ KAGE BUNSHIN + 🐝 SWARM — Native CI/CD & Review  │
│  jutsu.yml · Docker stages · shadow re-run · 3-judge tribunal · Guards  │
├─────────────────────────────────────────────────────────────────────────┤
│             🌍 FÉDÉRATION — ActivityPub / ForgeFed                      │
│  WebFinger · NodeInfo 2.1 · RSA-2048 Signatures · Signed Fetch          │
│  FanoutService (Semaphore 10) · InboxWorker (FIFO, Poison Pill safe)    │
├─────────────────────────────────────────────────────────────────────────┤
│             👁️ DŌJUTSU — Observabilité                                  │
│  Prometheus (scrape 15s) · Grafana (17 panels, 4 sections)              │
└─────────────────────────────────────────────────────────────────────────┘
```

| Subsystem | Name | Technology | Purpose |
|-----------|------|------------|---------|
| Core Engine | **Taijutsu** | Rust 1.96, Axum 0.8, Tonic 0.14, Tokio | Backend — REST + gRPC + Git Smart HTTP, auth, DI |
| VCS Engine | — | `jj-lib` 0.41 (GitBackend) | Multi-tenant lazy-open VCS, atomic commits, diff, fork remotes (5 s cooldown) — zero `git` CLI |
| AI & Semantics | **Tensai** | Tree-sitter 0.25, Nomic ONNX, pgvector | Chunking (5 langs), embedding (256d), RAG search |
| AI Review | **Oracle** | Ollama (Granite3 2B) / Agent Hub | Automated commit review with `related_context` & scoring |
| AI Chat & Healing | **Sensei** | Ollama (SmolLM2 1.7B) / Agent Hub | SSE chat mentor + Kage Bunshin CI auto-healing |
| AI MR Tribunal | **Swarm** | Sannin · Oracle · Ronin (`LlmRegistry`) | Parallel 3-judge MR review, consensus, `jutsu/swarm` status |
| CI/CD | **Jutsu Runner** | `bollard` (Docker API), Kafka | `jutsu.yml` pipelines, commit statuses, Fūinjutsu log sanitization |
| Auto-Healing | **Kage Bunshin** | Sensei + shadow workspace + Watchdog | Patch hunks → shadow re-run → auto MR (`parent.ref_name`) + auto-close & shadow cleanup |
| Webhooks | **Chakra** | Kafka, Redis ZSET, HMAC-SHA256 | Outgoing CloudEvents 1.0 delivery with SSRF guard & retry |
| Database | **Fūinjutsu** | PostgreSQL 17, pgvector, Redis 8 | **40 migrations**, HNSW vector index, `repo_audit_events`, OAuth `GETDEL` |
| Storage | **Genjutsu** | IPFS Kubo | Content-addressable Merkle DAG + AI artifacts |
| Events | **Nen** | Apache Kafka (KRaft) | Async event bus (VCS, webhooks, pipelines, healing, swarm) with adaptive `max.poll.interval.ms` |
| Federation | — | ActivityPub, ForgeFed | WebFinger, Inbox/Outbox, HTTP Signatures, federated forks & mentions |
| CLI | **ANBU** | Rust standalone binary (`anbu.exe`) | AI checkpoint capture & sync + `anbu jutsu` (9 commands, 37 tests) |
| Frontend | **Makimono** | Next.js 16.4.6, React 19.2.4, Bun 1.3.8 | App Router, 4 themes, Shiki 4.6, safe Markdown (`react/no-danger`), Settings & Audit Log |
| Monitoring | **Dōjutsu** | Prometheus + Grafana | 17 panels, 4 dashboard sections |

### Workspace Structure

```
shinobi/
├── README.md
├── LICENSE                                  # MIT
├── CODEX_BOARD.md                           # Architecture journal Vol. I   (Phases 1 → 12A-Fix)   [local]
├── CODEX_BOARD_1.md                         # Architecture journal Vol. II  (Phases 6B → 38B+37D)  [local]
├── CODEX_BOARD_2.md                         # Architecture journal Vol. III (Phases 37E → Session 8)[local]
├── CODEX_BOARD_3.md                         # Architecture journal Vol. IV  (Phase 44+)            [local]
├── docker-compose.prod.yml                  # Prod (11 services, Cloudflare Tunnel)
├── Docs/                                    # Technical docs, guides & E2E scripts [local]
│   ├── jutsu-runner.md                      # Native CI/CD reference
│   ├── kage-bunshin.md                      # Auto-healing V2 & lifecycle reference
│   ├── kage-bunshin-walkthrough.md          # Implementation walkthrough
│   ├── swarm.md                             # Swarm Tribunal, Merge Guards, Branch Protection & Audit Log
│   ├── ci-cd-integration.md                 # External CI (Drone / Woodpecker / Jenkins + Service Accounts)
│   ├── test-e2e-scenario.md                 # End-to-end user test scenario
│   ├── test-e2e-d2-branch-protection.md     # Branch Protection E2E matrix
│   ├── FORGE_COMPARISON.md                  # Shinobi vs other forges
│   └── schema_V1/ · schema_V2/ · schema_V3/ # Mermaid diagrams
│
├── anbu/                                    # ANBU CLI (standalone Rust crate)
├── dojutsu/                                 # Prometheus + Grafana provisioning
│
├── makimono/                                # Frontend (Next.js 16.4 + React 19 + Bun)
│   └── src/
│       ├── app/                             # App Router (code, MRs, issues, jutsus, settings/{general,webhooks,audit}…)
│       ├── components/                      # explorer, issue, mr, pipeline, swarm, settings (audit-log-card), profile (FediverseBadge)…
│       ├── hooks/                           # SWR + inFlight-deduped hooks (use-cached-resource, use-auth, use-swarm…)
│       ├── lib/                             # API clients, HttpOnly auth, cache, shiki, safe markdown, fediverse-address
│       └── styles/                          # CSS modules (issues, federation, mr, pipeline, settings…)
│
└── taijutsu/                                # Cargo Workspace (5 crates + binary)
    ├── Cargo.toml                           # Workspace root (Edition 2024)
    ├── docker-compose.yml                   # Dev (PG + Redis + Kafka + IPFS + Ollama ×2)
    ├── .env / .env.example                  # Complete server configuration template
    ├── proto/shinobi.proto                  # gRPC schema (7 RPCs)
    ├── migrations/                          # 40 SQL migrations (001 → 040)
    ├── src/
    │   ├── main.rs                          # Bootstrap + DI + Workers
    │   ├── config.rs                        # Env vars loader + validation
    │   ├── jutsu_consumer.rs                # Pipeline Kafka consumer
    │   ├── kage_bunshin_consumer.rs         # Auto-healing Kafka consumer
    │   ├── kage_bunshin_watchdog.rs         # Stale heal expiration watchdog
    │   ├── swarm_consumer.rs                # Swarm Tribunal Kafka consumer
    │   └── swarm_watchdog.rs                # Stale swarm run watchdog
    └── crates/
        ├── domain/                          # Pure domain (0 tech deps) — entities, ports, policies, errors
        ├── application/                     # Use cases (orchestration, RBAC, governance, shadow cleanup)
        ├── infrastructure/                  # Adapters (PG, Redis, Kafka, IPFS, jj, LLM Hub, Docker, Federation)
        ├── presentation/                    # REST (3-layer Bouclier + CSRF) + gRPC + Git Smart HTTP + SharedState
        └── tensai/                          # Semantic chunker (Tree-sitter AST, 5 langs)
```

---

## 🌐 Live Instance

| Service | Public URL | Local dev |
|---------|-----------|-----------|
| **Makimono** (UI + API/Git proxy) | [`https://jjshinobi.dev`](https://jjshinobi.dev) | `http://localhost:3001` |
| **Taijutsu** (API + Git) | `https://api.jjshinobi.dev` | `http://localhost:3000` |
| **Git clone** | `https://api.jjshinobi.dev/{owner}/{repo}.git` | `http://localhost:3000/{owner}/{repo}.git` *(or `:3001` via proxy)* |

> Exposed through a **Cloudflare Tunnel**. The clone URL shown in the UI is configurable via `NEXT_PUBLIC_GIT_URL`. Actor profiles use `<FediverseBadge>` to prevent Cloudflare *Email Address Obfuscation* hydration mismatches.

---

## 🚀 Quickstart

### Prerequisites

| Tool | Version | Install |
|------|---------|---------|
| **Rust** | 1.96+ | [rustup.rs](https://rustup.rs/) |
| **Docker** | 24+ | [docker.com](https://www.docker.com/) |
| **Bun** | 1.3.8+ | [bun.sh](https://bun.sh/) |
| **Protoc** | 35+ | `winget install Google.Protobuf` |
| **CMake** | 3.28+ | `winget install Kitware.CMake` |
| **Jujutsu** *(optional)* | latest | [jj-vcs.github.io](https://jj-vcs.github.io/jj/) |

### 1. Clone & Setup

```bash
git clone https://github.com/YmClash/shinobi.git
cd shinobi/taijutsu
cp .env.example .env
```

### 2. Start Infrastructure

```bash
docker compose up -d
docker compose ps   # Verify all services are healthy
```

This starts **PostgreSQL** (`pgvector`, host `:5433` → container `:5432`), **Redis 8** (host `:6380` → `:6379`), **Kafka** (KRaft, `:9092`), **IPFS Kubo** (`:5001`), and the two **Ollama** instances (`:11435` Oracle/Swarm, `:11436` Sensei).

> The Jutsu Runner talks to the **local Docker daemon** to execute pipeline stages — Docker must stay running.

### 3. Run Migrations (001 → 040)

SQLx runs migrations automatically at startup, or you can apply them manually:

```powershell
# PowerShell (Windows)
Get-ChildItem migrations\*.sql | Sort-Object Name | ForEach-Object {
    Get-Content $_.FullName -Raw | docker exec -i shinobi-postgres psql -U shinobi -d shinobi_dev
}
```

### 4. Run Backend

```bash
cargo run
```

First launch downloads the Nomic-Embed-Text-v1.5 model (~522 MB, cached in `.fastembed_cache/`).

### 5. Run Frontend

```bash
cd ../makimono
bun install
bun run dev    # http://localhost:3001
```

### 6. Verify

```bash
curl http://localhost:3000/health
curl http://localhost:3000/api/v1/status
```

### 7. Install ANBU (optional)

```bash
cd ../anbu
cargo install --path .
anbu setup     # interactive server + PAT configuration
```

> 🧪 Want to try everything as a real user? Follow [`Docs/test-e2e-scenario.md`](./Docs/test-e2e-scenario.md).

---

## ⚡️ Native CI/CD — Jutsu Runner + Kage Bunshin + Swarm

Drop a `jutsu.yml` at the root of any repository — every `git push` triggers a Docker pipeline, failing stages can be auto-healed by **Kage Bunshin**, and Merge Requests can be reviewed by the **Swarm Tribunal**.

```yaml
name: "Rust Quality Gate"
on: [push, mr_created]     # push | mr_created | tag

swarm:
  enabled: true            # 🐝 opt-in multi-agent MR review (read from target branch)
  agents: [sannin, oracle, ronin]
  consensus: strict        # strict | majority | advisory
  auto_trigger: on_mr      # on_mr | after_stages

stages:
  Build:
    image: "rust:1.96-slim"
    kage_bunshin: true     # ⚔️ let Sensei try to fix this stage if it fails
    jutsus:
      - "cargo build --release"

  Test:
    image: "rust:1.96-slim"
    requires: [Build]      # DAG dependencies (cycle-checked)
    kage_bunshin: true
    jutsus:
      - "cargo test --workspace"
```

### ⚔️ Kage Bunshin (影分身) — Auto-Healing V2

```
Stage ❌ failure (kage_bunshin: true, Fail-Fast: 1 heal/pipeline)
  → stage = Healing, remaining stages = Skipped, pipeline stays "running"
  → Kafka: shinobi.jutsu.kage-bunshin (offset: earliest) → KageBunshinConsumer
  → CAS claim_heal() → Sensei reads logs + targeted files → {diagnosis, hunks[], confidence}
  → confidence ≥ 0.5 → apply hunks in ephemeral shadow workspace → shadow Docker re-run
      ✅ exit 0  → Healed → push shadow branch kage-bunshin/* → auto MR (shinobi-sensei-bot)
                   targeting real parent.ref_name + auto-close obsolete shadow MRs & purge old branches
      ❌ exit ≠0 → Failed (original code untouched; orphan shadow branch purged if MR fails)
  → FinalizePipelineUseCase (CAS) → commit status + pipeline_completed webhook
  → Watchdog (60s tick) expires stale heals > KAGE_BUNSHIN_TIMEOUT_SECS
```

### 🐝 Swarm Tribunal & 🛡️ Governance

- **Swarm (`jutsu/swarm`)**: three judges (**Sannin** architecture, **Oracle** security, **Ronin** tests/edge-cases) review the MR diff, full modified files, and up to **6 related files** (`related_context`). **The Swarm judges — it never repairs.**
- **Merge Guards (`Settings → General`)**: owner-only `ci_guard_mode` (`off | green_if_present | green_required`) and `swarm_veto_blocks`. Blocks merge with `409 Conflict` (owner bypass explicitly logged in timeline + webhook).
- **Branch Protection (`Settings → General`)**: owner-only exact/prefix patterns (`main`, `release/*`). Atomic pre-write rejection in native Git `report-status` format; non-owners and AI agents must open an MR; owner bypasses (if enabled) are recorded in `repo_audit_events` and visible in **`Settings → 📒 Audit Log`** (strict human-owner only).

### Run pipelines from the terminal (ANBU)

```bash
anbu jutsu trigger --ref main        # remote trigger on the Shinobi server
anbu jutsu logs --last -f            # follow logs live (zero-flicker ANSI TUI)
anbu jutsu run --local               # run jutsu.yml locally via your Docker
anbu jutsu run --local --dry-run     # validate the YAML only
```

> 📚 Full references: [`Docs/jutsu-runner.md`](./Docs/jutsu-runner.md) · [`Docs/kage-bunshin.md`](./Docs/kage-bunshin.md) · [`Docs/swarm.md`](./Docs/swarm.md) · [`Docs/ci-cd-integration.md`](./Docs/ci-cd-integration.md)

---

## 📡 API Overview

### REST API — 3-Layer Bouclier Global (Port 3000)

| Category | Routes | Auth & Visibility |
|----------|--------|-------------------|
| **System** | `GET /health`, `/api/v1/status`, `/metrics` | Public |
| **Auth** | register, login, `POST /logout`, `GET /me`, GitHub OAuth (Redis `GETDEL`), PAT CRUD | Public / `HttpOnly` Cookie + CSRF / Bearer |
| **Repos & Files** | CRUD, visibility, soft delete, fork, tree, blob, **`GET …/raw/{*rev}?path=…`** (10 MiB, anti-XSS) | Semi-Public (`404` on private) / Private |
| **Settings & Audit** | `PATCH …/settings` (privacy, guards, branch protection, `llm_routes`), **`GET …/audit-events`** | Strict human owner-only (`403` collaborators & AI bots, `404` private) |
| **Git Smart HTTP** | `info/refs`, `git-receive-pack` (Branch Protection + Sync Hook), `git-upload-pack` (gzip) | PAT (Basic Auth) |
| **Operations** | create (`AuthUser`-derived author), list, get, diff, diff-content | Semi-Public (`404` private) / Write RBAC |
| **Chunks** | search by name, semantic RAG search | Semi-Public (repo-visibility filtered) |
| **Merge Requests** | CRUD (incl. cross-repo), review, merge (Merge Guards), close, diff, **`/merge-guard`**, **`/swarm`**, **`/swarm/runs`** | Semi-Public (`404` private) / Write RBAC |
| **Issues & Labels** | CRUD, update, close, reopen, comment, repo-scoped labels | Semi-Public (`404` private) / Write RBAC |
| **Pipelines** | list, detail, stages, trigger (write RBAC), heals | Semi-Public (`404` private) / Write RBAC |
| **Commit Statuses** | report / list external CI statuses (`jutsu/*` reserved; Service Accounts supported) | PAT / Bearer |
| **LLM Catalog** | `GET /api/v1/llm/providers` (logical provider IDs + defaults, zero secrets) | Private |
| **Webhooks** | CRUD, deliveries, ping, regenerate secret | Private (owner) |
| **Notifications** | list, unread count, mark read | Private |
| **Sensei** | chat (SSE), models, warmup | Private (Privacy Shield enforced) |
| **ANBU** | checkpoint upload (fail-fast write RBAC + anti-IDOR), list, get, IPFS proxy | Private (`404` private/cross-repo) |
| **Federation** | WebFinger, NodeInfo, Actor, Inbox, Outbox, Followers | Mixed |

### gRPC — Ninpo Protocol (Port 50051)

| RPC | Description |
|-----|-------------|
| `Ping` | Availability check |
| `CreateOperation` | Create VCS operation |
| `GetOperation` / `ListOperations` | Query operations |
| `GetChunksByOperation` | Semantic chunks |
| `SearchChunksByName` | Symbol search |
| `SemanticSearch` | RAG vector search |

---

## 🤖 AI Triad & Agent Hub

Shinobi employs specialized AI agents working in concert:

```
┌──────────────┐   ┌──────────────┐   ┌──────────────┐   ┌────────────────────┐
│   TENSAI     │   │   ORACLE     │   │   SENSEI     │   │   SWARM TRIBUNAL   │
│  Archiviste  │   │  Reviewer    │   │ Mentor+Healer│   │ Sannin·Oracle·Ronin│
│ Nomic + RAG  │   │ Granite3 2B  │   │ SmolLM2 1.7B │   │ 3-Judge MR Review  │
│  (pgvector)  │   │ +related_ctx │   │ SSE + Kage B.│   │ Consensus + Guards │
└──────────────┘   └──────────────┘   └──────────────┘   └────────────────────┘
```

AI work is traceable: **ANBU** checkpoints are stored in IPFS and linked to commits via an `ai-checkpoint:{CID}` trailer, and AI bots (`shinobi-sensei-bot`, `shinobi-sannin-bot`, `shinobi-oracle-bot`, `shinobi-ronin-bot`) act as first-class **service accounts**.

### 🧠🔌 Agent Hub & 🔒 Global Privacy Shield

Every LLM-powered task is **provider-agnostic** (hexagonal `LlmService` port). Ollama remains the local default (`format: "json"` preserved for small `2B–3B` models); remote providers are opt-in per task and overridable per repository:

| Provider | Adapter | Classification |
|----------|---------|----------------|
| **Ollama** | `OllamaService` | Local default (`OLLAMA_NUM_CTX=8192`, serialized by `Semaphore(1)`) |
| **Google Gemini** | `GeminiService` | External (`systemInstruction`, SSE via `?alt=sse`) |
| **OpenAI / DeepSeek** | `OpenAiCompatibleService` | External (`/chat/completions`) |
| **vLLM / LM Studio** | `OpenAiCompatibleService` | External (**fail-closed** — remote URL possible) |

- **Global Privacy Shield (`allow_external_llm`, default `false`)**: enforced uniformly across Oracle, Sensei, Kage Bunshin, and Swarm (`llm_privacy::select_llm`). When disabled, no code or logs leave the host — remote routes automatically fall back to local Ollama (or skip cleanly if Ollama is unavailable).
- **Per-Repo LLM Routing (`repositories.llm_routes`, migration `040`)**: repository owners can override routes per task (`default`, `oracle`, `sensei`, `kage_bunshin`, `sannin`, `ronin`) in **Settings → General → 🧠 LLM Routing**. For cross-repo MRs, both `llm_routes` and `allow_external_llm` are always read from the **target repository**.

### Semantic Search (RAG)

```bash
curl -X POST http://localhost:3000/api/v1/chunks/semantic-search \
  -H "Content-Type: application/json" \
  -d '{"query": "user authentication handler", "limit": 5, "threshold": 0.3}'
```

---

## 🌍 Federation

Shinobi implements **ActivityPub** and **ForgeFed** for decentralized code forge interoperability:

- **WebFinger** — `/.well-known/webfinger?resource=acct:handle@domain`
- **NodeInfo 2.1** — Software identification (`shinobi`)
- **Actor Profiles** — RSA-2048 public keys for HTTP Signature verification
- **Signed Fetch** — compatible with Mastodon `AUTHORIZED_FETCH`
- **Inbox** — Receives Follow, Create, Push, Update, Delete, Announce, Undo, Offer activities
- **Outbox** — Auto-publishes Create/Push activities on git push
- **Federated Forks** — `Offer(Fork)` → `Accept(Offer)` with aggregated fork count
- **Federated Mentions** — `@handle@domain` → WebFinger → signed `Create { Note { tag: Mention } }`
- **FanoutService** — Signed delivery to followers (Semaphore 10, non-blocking)
- **InboxWorker** — Background tokio loop (poll 30s, batch 20, Poison Pill safe, FIFO)

> 📐 See [`Docs/schema_V3/federation-activitypub.mmd`](./Docs/schema_V3/federation-activitypub.mmd) for the complete sequence diagram.

---

## 🧪 Testing

```bash
# Taijutsu (use -j 2 on Windows MSVC to avoid LNK1102)
cd taijutsu
cargo test --workspace --lib --bins -j 2    # Unit tests (648 passing, 0 warnings)
cargo test --workspace -- --ignored         # Integration tests (Docker required)

# ANBU
cd ../anbu
cargo test                                  # 37 passing

# Makimono
cd ../makimono
bun test                                    # 40 passing
bunx tsc --noEmit                           # 0 errors
bun run lint                                # 0 errors, 0 warnings (react/no-danger enforced)
```

**Current status (HEAD `ba5994f`):** **725 tests passing · 0 failed · 0 warnings** (`648` Taijutsu · `40` Makimono · `37` ANBU) · `tsc` 0 · `eslint` 0.

---

## ⚙️ Configuration

All server configuration is loaded from `taijutsu/.env` (see [`taijutsu/.env.example`](./taijutsu/.env.example) for the complete, commented list of all 70+ variables synchronized with `config.rs`). Key groups:

| Group | Key Variables |
|-------|---------------|
| **Core & Storage** | `DATABASE_URL`, `REDIS_URL`, `REST_PORT` (`3000`), `GRPC_PORT` (`50051`), `VCS_WORKSPACE_ROOT`, `IPFS_API_URL` |
| **Auth & Security** | `JWT_SECRET`, `JWT_DURATION_SECS` (`604800`), `COOKIE_SECURE` (`auto\|true\|false`), `FRONTEND_URL`, `GITHUB_CLIENT_ID` / `GITHUB_CLIENT_SECRET` |
| **Kafka & Tuning** | `KAFKA_BROKERS`, `KAFKA_TOPIC`, `KAFKA_ANALYSIS_TOPIC`, `KAFKA_MAX_POLL_INTERVAL_MS` *(auto by default)* |
| **RAG & ONNX** | `EMBEDDING_ENABLED`, `EMBEDDING_DIMENSIONS` (`256`), `ONNX_THREADS` (`2`), `ONNX_BATCH_SIZE` (`32`) |
| **Local LLMs** | `OLLAMA_URL` (`:11435`), `OLLAMA_MODEL`, `OLLAMA_NUM_CTX` (`8192`), `SENSEI_OLLAMA_URL` (`:11436`), `SENSEI_OLLAMA_MODEL` |
| **Agent Hub** | `GEMINI_*`, `OPENAI_*`, `DEEPSEEK_*`, `VLLM_*`, `LLM_ROUTE_{ORACLE,SENSEI,KAGE_BUNSHIN,SANNIN,RONIN}`, `LLM_FALLBACK_ENABLED`, `LLM_EXTERNAL_TIMEOUT_SECS` |
| **Chakra Webhooks** | `CHAKRA_ENABLED`, `CHAKRA_TOPIC`, `CHAKRA_CONSUMER_GROUP`, `CHAKRA_WORKER_COUNT` (`4`), `CHAKRA_MAX_WEBHOOKS_PER_REPO` (`20`), `CHAKRA_ALLOW_LOCAL` |
| **Jutsu Runner** | `JUTSU_ENABLED`, `JUTSU_TOPIC`, `JUTSU_CONSUMER_GROUP`, `JUTSU_WORKER_COUNT` (`2`), `JUTSU_STAGE_TIMEOUT_SECS` (`600`), `JUTSU_PIPELINE_TIMEOUT_SECS` (`1800`) |
| **Kage Bunshin** | `KAGE_BUNSHIN_ENABLED`, `KAGE_BUNSHIN_TOPIC`, `KAGE_BUNSHIN_CONSUMER_GROUP`, `KAGE_BUNSHIN_WORKER_COUNT` (`1`), `KAGE_BUNSHIN_SHADOW_TIMEOUT_SECS` (`120`), `KAGE_BUNSHIN_CONFIDENCE_THRESHOLD` (`0.5`), `KAGE_BUNSHIN_TIMEOUT_SECS` (`600`) |
| **Swarm Tribunal** | `SWARM_ENABLED`, `SWARM_TOPIC`, `SWARM_CONSUMER_GROUP`, `SWARM_WORKER_COUNT` (`1`), `SWARM_AGENT_TIMEOUT_SECS` (`240`), `SWARM_RUN_TIMEOUT_SECS` (`600`) |
| **Federation** | `FEDERATION_DOMAIN`, `FEDERATION_ENABLED` |
| **Makimono** | `TAIJUTSU_URL`, `NEXT_PUBLIC_APP_URL`, `NEXT_PUBLIC_GIT_URL` *(default: `https://api.jjshinobi.dev`)* |

---

## 📦 Tech Stack

| Category | Technology |
|----------|------------|
| Language | Rust 1.96 (Edition 2024) |
| Async Runtime | Tokio 1.52 |
| REST | Axum 0.8 |
| gRPC | Tonic 0.14 + Protobuf |
| Database | PostgreSQL 17 + pgvector + Redis 8 (40 SQLx migrations) |
| VCS Engine | `jj-lib` 0.41.0 (GitBackend, multi-tenant, lazy `get_or_open`, native `jj_lib::git`) |
| Event Bus | Apache Kafka (KRaft, `rdkafka`) |
| Distributed Storage | IPFS Kubo (Merkle DAG IPLD) |
| CI/CD Execution | `bollard` (Docker Engine API) |
| AI Embeddings | `fastembed` (Nomic-Embed-Text-v1.5, ONNX 256d) |
| AI LLMs | Ollama (Granite3 2B + SmolLM2 1.7B) + optional Gemini / OpenAI / DeepSeek / vLLM |
| Semantic Parsing | Tree-sitter 0.25 (Rust, TS, TSX, CSS, Python) |
| Frontend | Next.js 16.4.6 (Turbopack) + React 19.2.4 + TypeScript 5.9 + Bun 1.3.8 |
| Code Highlighting & Markdown | Shiki 4.6 (dual theme) + `react-markdown` (no raw HTML, ESLint `react/no-danger` lock) |
| Auth & Security | `HttpOnly` JWT cookie + CSRF guard + PAT + GitHub OAuth (`GETDEL`) + RBAC + Service Accounts |
| Federation | ActivityPub + ForgeFed + HTTP Signatures (Draft-Cavage-12) |
| Webhooks | HMAC-SHA256 + CloudEvents 1.0 |
| Observability | `tracing` + Prometheus + Grafana (17 panels) |
| Exposure | Cloudflare Tunnel (`jjshinobi.dev` / `api.jjshinobi.dev`) |
| Error Handling | `thiserror` (domain) + `anyhow` (binary) |

---

## 🔑 Key Design Decisions

| Decision | Rationale |
|----------|-----------|
| **Hexagonal Architecture** | Domain stays pure — zero framework deps; adapters are swappable. |
| **`jj-lib` native (lazy open)** | First-class conflicts, anonymous branching, operation log — zero `git` CLI subprocess, lazy `get_or_open` + 5 s fork-fetch cooldown. |
| **Unified ticket counter** | Issues and MRs share `next_ticket_number` — `#ID` is unambiguous per repo. |
| **Native CI/CD + dedicated topics** | `jutsu.yml` + Docker via `bollard`; Kage Bunshin & Swarm run on isolated Kafka topics with adaptive `max.poll.interval.ms`. |
| **Swarm judges, never repairs** | Clear separation of responsibilities: Kage Bunshin proposes verified shadow-run MRs; the Swarm Tribunal only reviews & votes. |
| **Global Privacy Shield (fail-closed)** | External LLMs (including `vllm`) are strictly opt-in per repo (`allow_external_llm = false` by default) and resolved on the target repo for cross-repo MRs. |
| **`HttpOnly` cookie + targeted CSRF** | Zero client-readable JWT in Makimono (`localStorage` eliminated); `Sec-Fetch-Site` / `Origin` CSRF checks protect cookie mutations while keeping PAT/CLI & Git HTTP frictionless. |
| **Anti-oracle private repos (`404`)** | Unauthorized reads/writes on private repositories return `404 Not Found` across all REST routes and cross-repo lookups. |
| **Atomic Branch Protection & Owner Audit Log** | Push decisions happen before any Git write; owner bypasses are logged post-write in `repo_audit_events` and readable exclusively by the human owner. |
| **Safe Markdown (`react/no-danger`)** | Zero raw HTML from LLMs or Markdown — enforced at lint time by ESLint. |
| **Dual Ollama instances + ONNX local** | Oracle/Swarm and Sensei run separately with `Semaphore(1)` gating; embeddings run offline with bounded ONNX threads/batches. |
| **Manual mocks (no framework)** | Zero compile-time overhead, full control, 648 fast Rust unit tests with 0 warnings. |

---

## 🛣️ Roadmap

### ✅ Completed (Phases 1 → 43-D + Hardening + Pre-Beta + Session 8)

- [x] **Phases 1–18** — Foundations, hexagonal architecture, `jj-lib` GitBackend, IPFS Merkle DAG, Kafka, Tensai RAG, Oracle, Sensei, Git Smart HTTP, Makimono explorer/commits/diff/SWR
- [x] **Phases 19–26** — Auth (JWT + PAT + GitHub OAuth), GitHub import, private repos, soft delete, Service Accounts, Merge Requests (full lifecycle + Optimistic UI)
- [x] **Phases 27–38** — ActivityPub/ForgeFed federation (Signed Fetch, federated forks & mentions), ANBU CLI + IPFS Artifact Viewer, Issues/Labels, Chakra Webhooks (V1–V4), Notifications
- [x] **Phases 39–41** — Commit Status API, Jutsu Runner native CI/CD (+ UI + `anbu jutsu`), Kage Bunshin auto-healing (+ UI + `jjshinobi.dev`)
- [x] **Phases 42-pre → 42-pre V2** — Multi-provider Agent Hub, Kage Bunshin V2 (fail-fast/CAS/Watchdog), Global Privacy Shield (`allow_external_llm`), per-repo `llm_routes` (`040`)
- [x] **Phases 43 & 43-D** — Swarm 3-judge Tribunal (`Sannin · Oracle · Ronin`), `related_context` (6 files), Merge Guards & Markdown MRs
- [x] **Hardening (`D1`–`D9`, `S0`, Proxy Git)** — 0 Rust/ESLint warnings, security audits, Kage Bunshin MR CI & `ci_guard_mode`, atomic Branch Protection (`038`), safe Markdown (`react/no-danger`), Service Account statuses, adaptive Kafka poll budget + heartbeat CAS, `*.git` proxy
- [x] **Pre-Beta (`P1`–`P6`)** — Cross-repo MR links & private sealing, Scroll theme & dual-theme Shiki, lazy `JujutsuEngine::get_or_open`, secure `raw` route (10 MiB anti-XSS), `HttpOnly` cookie + logout + CSRF guard, full D2 E2E validation
- [x] **Session 8 (Micro & Product Residuals)** — Complete private-repo `404`/RBAC/anti-IDOR sweep (Issues/Labels/Checkpoints/Operations/Pipelines), atomic Redis `GETDEL` OAuth state, Makimono `inFlight` dedup + 5 s fork-fetch cooldown, Kage Bunshin `parent.ref_name` + auto-close & shadow cleanup, strict human-owner `GET …/audit-events` + `Settings → 📒 Audit Log`, Cloudflare-safe `<FediverseBadge>`

### 🚀 Next Feature

- [ ] **Phase 44 — Session « Fellow »** 🤝 — Repository Collaborators CRUD (`RepoRole`: `owner | maintainer | contributor | viewer`), `Settings → Collaborators` UI, Follow/Fellow activation on `/[owner]`, non-owner E2E matrix

### 🧹 Production Backlog (Hetzner Hardening)

- [ ] **Unified Git Domain (Option 1A)** — `NEXT_PUBLIC_GIT_URL=https://jjshinobi.dev` behind Caddy/Nginx reverse proxy
- [ ] **TLS & Rate Limiting** — Reverse proxy TLS termination, API rate limiting, configurable D2 rejected-push drain limits
- [ ] **Notification Dropdown Opacity** — Fix `.notif-panel` background opacity across themes
- [ ] **Phase 37F-Fix3** — Mastodon silent drop on federated mention notifications
- [ ] **Phase 28G** — Service Worker IPFS (decentralized browser resolution)

> 📜 Full architectural journals (local): `CODEX_BOARD.md` (Vol. I) · `CODEX_BOARD_1.md` (Vol. II) · `CODEX_BOARD_2.md` (Vol. III) · `CODEX_BOARD_3.md` (Vol. IV)

---

## 📄 License

[MIT](LICENSE) — Copyright © 2026 YmClash
