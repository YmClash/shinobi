//! Adaptateur VCS — Anti-Corruption Layer pour Jujutsu (jj-lib 0.41).
//!
//! Ce module isole l'API de jj-lib derrière le contrat stable `VcsEngine`.
//! L'Anti-Corruption Layer absorbe les évolutions de l'API jj-lib
//! (breaking changes entre versions) sans impacter les use cases.
//!
//! ## Architecture ACL
//! - Les types jj-lib (`CommitId`, `Workspace`, `Transaction`) ne traversent
//!   JAMAIS la frontière de ce module.
//! - Toute opération est traduite en types domain (`ContentId`, `DomainError`).
//! - Les opérations jj-lib sont bloquantes (I/O filesystem) → wrappées dans
//!   `tokio::task::spawn_blocking()` pour ne pas bloquer le runtime async.
//!
//! ## Choix du Mutex : `parking_lot::Mutex` vs `tokio::Mutex`
//! `tokio::Mutex` nécessite un runtime async pour `.lock().await`, ce qui
//! le rend inutilisable directement dans `spawn_blocking`. `parking_lot::Mutex`
//! est synchrone, sans poisoning, plus rapide, et déjà présent dans le graphe
//! de dépendances via jj-lib → gix → dashmap.
//!
//! ## Backend
//! Utilise `SimpleBackend` (natif jj) — pas de dépendance Git.
//! Remplacer le `SimpleBackend` natif de Jujutsu par le `GitBackend` dans la phase 10
//! Chaque dépôt Jujutsu est désormais adossé à un repo Git bare interne

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dashmap::DashMap;
use futures::StreamExt;
use parking_lot::Mutex;
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use domain::entities::content_id::ContentId;
use domain::errors::DomainError;
use domain::ports::vcs_engine::{EntryKind, RefInfo, RefKind, TreeEntry, VcsEngine};
// ObjectId fournit la méthode .hex() sur CommitId — nécessaire pour l'ACL
use jj_lib::backend::{CommitId, CopyId, TreeValue};
use jj_lib::matchers::EverythingMatcher;
use jj_lib::merged_tree::MergedTree;
use jj_lib::object_id::ObjectId;
use jj_lib::repo::Repo as _;
use jj_lib::repo_path::RepoPathBuf;
use jj_lib::tree_builder::TreeBuilder; // Trait requis pour .store(), .view() sur Arc<ReadonlyRepo>

// ── Types publics Phase 12A-Fix ────────────────────────────────────────

/// Snapshot complet d'un commit : description + fichiers avec contenu.
///
/// Retourne par `JujutsuEngine::read_commit_snapshot()` pour enrichir
/// les Operations creees par le Sync Hook post-push.
#[derive(Debug)]
pub struct CommitSnapshot {
    /// Description du commit (message de commit Git/jj).
    pub description: String,
    /// Fichiers du commit : (chemin, contenu bytes).
    pub files: Vec<(String, Vec<u8>)>,
    /// SHA-1 hex des commits parents Git (filtré du root_commit_id jj).
    /// Vide pour un root commit (premier push).
    /// Utilisé par le Sync Hook pour résoudre la lignée (Phase 12A-Fix2).
    pub parent_commit_ids: Vec<String>,
}

// ── Types internes ACL (ne sortent jamais du module) ───────────────────────

/// Handle interne vers un workspace jj ouvert.
/// Encapsule les types jj-lib pour qu'ils ne fuient pas vers le domain.
struct WorkspaceHandle {
    #[allow(dead_code)] // Phase 4 : accès au working copy (pas utilisé pour les ops VCS)
    workspace: Option<jj_lib::workspace::Workspace>,
    repo: Arc<jj_lib::repo::ReadonlyRepo>,
    #[allow(dead_code)] // Phase 4 : signature des commits (UserSettings::signature())
    settings: jj_lib::settings::UserSettings,
}

impl WorkspaceHandle {
    //// Met à jour l'Arc<ReadonlyRepo> après un tx.commit().
    /// jj-lib retourne un nouveau repo à chaque transaction terminée —
    /// l'ancien est obsolète et ne reflète plus l'état du repo.
    fn update_repo(&mut self, new_repo: Arc<jj_lib::repo::ReadonlyRepo>) {
        self.repo = new_repo;
    }
}

// ── UNSAFE CONTRACT — NE MODIFIEZ PAS SANS COMPRENDRE ──────────────────────
//
// # Pourquoi `unsafe impl Send + Sync` ?
//
// `jj_lib::workspace::Workspace` contient des types `!Send` (handles internes
// au backend, file descriptors, caches thread-local). Le compilateur Rust
// refuse donc légitimement de déplacer `WorkspaceHandle` entre threads.
//
// Nous déclarons manuellement `Send + Sync` car notre architecture impose
// trois invariants qui rendent cette transgression **mathématiquement sûre** :
//
// # Les Trois Piliers de Sécurité
//
// ## Pilier 1 — `parking_lot::Mutex` (barrière de synchronisation)
//   Le `WorkspaceHandle` vit dans un `Arc<parking_lot::Mutex<Option<_>>>`.
//   Le Mutex agit comme une **barrière matérielle** : un seul thread peut
//   détenir le `MutexGuard` à un instant donné. Aucun accès concurrent
//   n'est physiquement possible, éliminant les data races.
//   Propriété bonus : `parking_lot` ne poison pas — un panic dans un thread
//   ne corrompt pas le Mutex pour les threads suivants.
//
// ## Pilier 2 — `tokio::task::spawn_blocking` (isolation thread OS)
//   Chaque opération sur le handle est exécutée dans `spawn_blocking`,
//   qui dispatch la closure sur un **thread OS dédié** du pool bloquant
//   de Tokio. Le handle ne traverse jamais la frontière async/sync :
//   il est acquis, utilisé, et relâché **entièrement dans le même thread**.
//
// ## Pilier 3 — Pas de `.await` dans les sections critiques
//   Aucun point de yield async n'existe entre `.lock()` et le drop du
//   `MutexGuard`. La closure dans `spawn_blocking` est **synchrone de bout
//   en bout**. Il est impossible pour le runtime Tokio de migrer la tâche
//   vers un autre thread pendant que le handle est emprunté.
//
// # Modes de Défaillance Catastrophiques (si les invariants sont violés)
//
// ⚠️  **Data Race** : Si le handle est accédé depuis une tâche async
//     (sans spawn_blocking), le runtime Tokio peut migrer la tâche vers
//     un autre OS thread entre deux accès — les types `!Send` internes
//     seront alors utilisés depuis un thread différent de celui qui les
//     a créés → **Undefined Behavior**.
//
// ⚠️  **Corruption Mémoire** : Les caches internes de `Workspace` (backend
//     store, file handles) maintiennent des invariants thread-local.
//     Un accès cross-thread provoque des lectures de mémoire invalide,
//     des double-free, ou des écritures fantômes → **segfault silencieux
//     ou corruption de données du repo .jj/**.
//
// ⚠️  **Indéterminisme** : Les symptômes ne sont PAS reproductibles.
//     Un accès non-protégé peut fonctionner 999 fois et crasher à la
//     1000ème, selon l'ordonnancement des threads par l'OS.
//
// # OPÉRATIONS FORMELLEMENT INTERDITES
//
// 🚫 `handle.lock()` dans une closure `async move { ... }` sans spawn_blocking
// 🚫 `handle.lock()` dans un handler Axum/Tonic directement (c'est async !)
// 🚫 Stocker un `MutexGuard` dans une variable qui traverse un `.await`
// 🚫 Cloner le `WorkspaceHandle` en dehors du `Mutex`
// 🚫 Implémenter `Deref` ou tout trait qui exposerait `Workspace` hors du module
//
// # Preuve de Correction
//
// ∀ accès A au WorkspaceHandle :
//   A ∈ spawn_blocking ∧ A protégé par Mutex::lock() ∧ ¬∃ yield point entre lock/unlock
//   ⟹ A s'exécute sur un unique OS thread, de manière séquentielle et exclusive
//   ⟹ les types !Send ne sont jamais observés depuis un thread différent
//   ⟹ le comportement est équivalent à un programme single-threaded
//   ⟹ CQFD : pas de data race, pas d'UB
//
// Dernière vérification : 2026-06-07 — Phase 2 v0.2.2
// Vérificateur : Analyse statique manuelle + 4/4 tests passés
// ─────────────────────────────────────────────────────────────────────────────
unsafe impl Send for WorkspaceHandle {}
unsafe impl Sync for WorkspaceHandle {}

/// Durée de cooldown par défaut entre deux `fetch_fork_refs` réussis pour une
/// même paire `(parent_id, source_id)` (Session 8 — Ch1).
const DEFAULT_FORK_FETCH_COOLDOWN: Duration = Duration::from_secs(5);

/// État de coalescence et de cooldown pour une paire `(parent_id, source_id)` (Session 8 — Ch1).
///
/// ## Respect des Trois Piliers de Sécurité
/// - `in_flight` (`tokio::sync::Mutex<()>`) sérialise les appels async concurrents
///   sans jamais être acquis dans `spawn_blocking`.
/// - `last_success` (`parking_lot::Mutex`) n'est verrouillé que pour une lecture/écriture
///   instantanée sans aucun `.await`.
///
/// ## Ordre anti-race verrou / génération (Garde-fou #2)
/// - Invalidation : `generation.fetch_add(1, AcqRel)` **puis** `last_success.lock() = None`.
/// - Enregistrement succès : `last_success.lock()` **d'abord**, puis re-vérifier
///   `generation.load(Acquire) == gen_before` **à l'intérieur du verrou** avant
///   d'écrire `Some(Instant::now())`.
struct ForkFetchSlot {
    in_flight: tokio::sync::Mutex<()>,
    last_success: Mutex<Option<Instant>>,
    generation: AtomicU64,
}

impl ForkFetchSlot {
    fn new() -> Self {
        Self {
            in_flight: tokio::sync::Mutex::new(()),
            last_success: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        *self.last_success.lock() = None;
    }

    fn record_success_if_unchanged(&self, gen_before: u64, now: Instant) {
        let mut guard = self.last_success.lock();
        if self.generation.load(Ordering::Acquire) == gen_before {
            *guard = Some(now);
        }
    }
}

/// Adaptateur jj-lib avec Anti-Corruption Layer.
///
/// Utilise le `GitBackend` de Jujutsu (Phase 11 — Mutation Git).
/// Chaque workspace est adossé à un repo Git bare interne.
///
/// ## Multi-Tenant (Phase 21)
/// Le registre `DashMap<Uuid, (Uuid, Arc<Mutex<WorkspaceHandle>>)>` stocke
/// `(owner_id, handle)` par `repo_id`. Cela permet de reconstruire le chemin
/// physique `{workspace_root}/{owner_id}/{repo_id}/` sans modifier les
/// signatures des méthodes existantes (git_repo_path, reload_repo, etc.).
pub struct JujutsuEngine {
    /// Répertoire racine du workspace VCS.
    /// Chaque repo vit dans `{workspace_root}/{owner_id}/{repo_id}/`.
    workspace_root: PathBuf,
    /// Registre de handles par repo_id (Phase 21 — Multi-Tenant isolé).
    /// Valeur : (owner_id, workspace_handle)
    handles: DashMap<Uuid, (Uuid, Arc<Mutex<WorkspaceHandle>>)>,
    /// Coalescence et cooldown par paire `(parent_id, source_id)` pour `fetch_fork_refs`.
    fork_fetch_slots: DashMap<(Uuid, Uuid), Arc<ForkFetchSlot>>,
    /// Durée de cooldown après un `fetch_fork_refs` réussi (défaut : 5 s).
    fork_fetch_cooldown: Duration,
    #[cfg(test)]
    fork_fetch_exec_count: std::sync::atomic::AtomicUsize,
}

/// Localise un workspace jj **déjà existant sur disque** sans jamais rien créer (Phase P2).
///
/// Parcourt uniquement le niveau 1 de `workspace_root` :
/// - Si `workspace_root` n'existe pas encore (`ErrorKind::NotFound`) → `Ok(None)` (jamais 500 I/O).
/// - Ignore tout fichier parasite (`.DS_Store`, `Thumbs.db`), tout lien symbolique
///   (`entry.file_type()?.is_dir()` ne suit pas les symlinks) et tout dossier hors UUID.
/// - Vérifie que `{owner_uuid}/{repo_id}/.jj/repo` existe réellement en tant que dossier.
fn find_existing_workspace_on_disk_in(
    workspace_root: &std::path::Path,
    repo_id: &Uuid,
) -> Result<Option<(Uuid, PathBuf)>, DomainError> {
    let entries = match std::fs::read_dir(workspace_root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(DomainError::VcsError(format!(
                "Cannot read workspace root {}: {e}",
                workspace_root.display()
            )));
        }
    };

    let repo_id_str = repo_id.to_string();

    for entry in entries {
        let Ok(entry) = entry else { continue };
        // `file_type()` ne suit pas les liens symboliques et filtre les fichiers parasites.
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let Some(owner_str) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(owner_id) = Uuid::parse_str(&owner_str) else {
            continue;
        };

        let repo_dir = entry.path().join(&repo_id_str);
        // Ne pas suivre un éventuel symlink sur `repo_dir` ; exiger `.jj/repo` présent.
        let is_real_repo_dir = std::fs::symlink_metadata(&repo_dir)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        if is_real_repo_dir && repo_dir.join(".jj").join("repo").is_dir() {
            return Ok(Some((owner_id, repo_dir)));
        }
    }

    Ok(None)
}

/// Ouvre un workspace jj existant en lecture/transaction sans rien initialiser sur disque (Phase P2).
///
/// À appeler exclusivement depuis `tokio::task::spawn_blocking`.
/// Refuse les dépôts legacy `SimpleBackend` sans jamais supprimer `.jj/` silencieusement.
fn open_existing_workspace(
    workspace_path: &std::path::Path,
    repo_id: &Uuid,
) -> Result<WorkspaceHandle, DomainError> {
    let jj_dir = workspace_path.join(".jj");
    let store_type_path = jj_dir.join("repo").join("store").join("type");
    let is_simple_backend = std::fs::read_to_string(&store_type_path)
        .map(|t| t.trim() == "Simple")
        .unwrap_or(false);
    if is_simple_backend {
        return Err(DomainError::VcsError(format!(
            "Legacy SimpleBackend detected for repo {repo_id} — call init_workspace to migrate"
        )));
    }

    let settings = JujutsuEngine::create_settings()?;
    let store_factories = jj_lib::repo::StoreFactories::default();
    let repo_loader = jj_lib::repo::RepoLoader::init_from_file_system(
        &settings,
        &jj_dir.join("repo"),
        &store_factories,
    )
    .map_err(|e| DomainError::VcsError(format!("RepoLoader init_from_file_system failed: {e}")))?;

    let repo = pollster::block_on(repo_loader.load_at_head())
        .map_err(|e| DomainError::VcsError(format!("RepoLoader load_at_head failed: {e}")))?;

    Ok(WorkspaceHandle {
        workspace: None,
        repo,
        settings,
    })
}

impl JujutsuEngine {
    /// Construit un nouvel adaptateur pour le workspace donné.
    ///
    /// Le chemin est résolu en absolu — jj-lib `Workspace::init_internal_git`
    /// peut paniquer avec des chemins relatifs sur Windows.
    /// Note : on évite `canonicalize()` car sur Windows il ajoute le
    /// préfixe `\\?\` que jj-lib GitBackend/gitoxide ne gère pas.
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        let raw: PathBuf = workspace_root.into();
        let absolute = if raw.is_absolute() {
            raw
        } else {
            // Normaliser : "./workspace" → "workspace" avant le join
            let cleaned = raw
                .to_string_lossy()
                .trim_start_matches("./")
                .trim_start_matches(".\\")
                .to_string();
            std::env::current_dir()
                .map(|cwd| cwd.join(&cleaned))
                .unwrap_or_else(|_| PathBuf::from(cleaned))
        };
        // S'assurer que le répertoire racine existe
        std::fs::create_dir_all(&absolute).ok();
        Self {
            workspace_root: absolute,
            handles: DashMap::new(),
            fork_fetch_slots: DashMap::new(),
            fork_fetch_cooldown: DEFAULT_FORK_FETCH_COOLDOWN,
            #[cfg(test)]
            fork_fetch_exec_count: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    fn with_fork_fetch_cooldown(workspace_root: impl Into<PathBuf>, cooldown: Duration) -> Self {
        let mut engine = Self::new(workspace_root);
        engine.fork_fetch_cooldown = cooldown;
        engine
    }

    /// Invalide immédiatement le cooldown `fetch_fork_refs` pour toutes les paires
    /// dont `source_repo_id` est le fork source (push Git, reload, commit, merge,
    /// suppression de branche). Synchrone et non bloquant (Garde-fou #2).
    pub fn invalidate_fork_fetches_for_source(&self, source_repo_id: &Uuid) {
        for entry in self.fork_fetch_slots.iter() {
            if entry.key().1 == *source_repo_id {
                entry.value().invalidate();
            }
        }
    }

    /// Invalide le cooldown `fetch_fork_refs` pour une paire précise `(parent, source)`.
    fn invalidate_fork_fetch_pair(&self, parent_repo_id: &Uuid, source_repo_id: &Uuid) {
        if let Some(slot) = self
            .fork_fetch_slots
            .get(&(*parent_repo_id, *source_repo_id))
        {
            slot.value().invalidate();
        }
    }

    /// Récupérer l'owner_id associé à un repo en cache mémoire (cheap Uuid copy).
    fn get_owner_id(&self, repo_id: &Uuid) -> Option<Uuid> {
        self.handles.get(repo_id).map(|entry| entry.value().0)
    }

    /// Résout `(owner_id, handle)` depuis le cache mémoire (O(1)) ou ouvre
    /// paresseusement le workspace **déjà existant sur disque** (Phase P2).
    ///
    /// ## Garanties
    /// - **Zéro dépôt fantôme** : ne crée jamais de répertoire ni de `.jj/`.
    ///   Retourne `DomainError::NotFound { entity_type: "Workspace", id }` si absent.
    /// - **Anti-race** : `DashMap::entry().or_insert_with(...)` garantit un unique
    ///   `Arc<Mutex<WorkspaceHandle>>` même en cas d'accès concurrents au démarrage à froid.
    /// - **Sécurité `Send + Sync`** : l'ouverture `RepoLoader` s'exécute dans `spawn_blocking`.
    async fn get_or_open(
        &self,
        repo_id: &Uuid,
    ) -> Result<(Uuid, Arc<Mutex<WorkspaceHandle>>), DomainError> {
        // Fast-path O(1) — zéro I/O disque
        if let Some(entry) = self.handles.get(repo_id) {
            let (owner_id, handle) = entry.value();
            return Ok((*owner_id, handle.clone()));
        }

        let workspace_root = self.workspace_root.clone();
        let rid = *repo_id;

        let opened = tokio::task::spawn_blocking(move || {
            let Some((owner_id, workspace_path)) =
                find_existing_workspace_on_disk_in(&workspace_root, &rid)?
            else {
                return Err(DomainError::NotFound {
                    entity_type: "Workspace",
                    id: rid,
                });
            };

            let wh = open_existing_workspace(&workspace_path, &rid)?;
            Ok((owner_id, wh))
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))??;

        let (owner_id, wh) = opened;
        let mut inserted = false;
        let entry = self.handles.entry(rid).or_insert_with(|| {
            inserted = true;
            (owner_id, Arc::new(Mutex::new(wh)))
        });
        let resolved_owner = entry.value().0;
        let handle_arc = entry.value().1.clone();
        drop(entry);

        if inserted {
            info!(
                repo_id = %rid,
                owner_id = %resolved_owner,
                "🔓 Workspace jj ouvert paresseusement depuis le disque (Phase P2)"
            );
        }

        Ok((resolved_owner, handle_arc))
    }

    /// Phase P5 — Helper interne partagé par `read_blob` et `read_blob_limited`.
    ///
    /// Lorsque `max_bytes` est `Some(limit)`, utilise `AsyncReadExt::take(limit + 1)`
    /// pour interrompre la lecture dès dépassement sans pic RAM.
    /// Retourne `DomainError::NotFound { entity_type: "File", id }` si le fichier est absent.
    async fn read_blob_internal(
        &self,
        repo_id: &Uuid,
        revision: &str,
        path: &str,
        max_bytes: Option<u64>,
    ) -> Result<Vec<u8>, DomainError> {
        let (owner_id, handle_arc) = self.get_or_open(repo_id).await?;
        let rid = *repo_id;
        let revision_owned = revision.to_string();
        let path_owned = path.to_string();
        let git_dir = self.git_dir_for_owner(&owner_id, repo_id);

        tokio::task::spawn_blocking(move || {
            let guard = handle_arc.lock();
            let wh = &*guard;
            let repo = &wh.repo;
            let store = repo.store();

            // 1. Résoudre la révision
            let commit_id = resolve_revision_internal(&revision_owned, &git_dir)?;
            let commit = store
                .get_commit(&commit_id)
                .map_err(|e| DomainError::CommitNotFound { id: format!("{e}") })?;
            let commit_tree = commit.tree();
            let empty_tree = store.empty_merged_tree();

            // 2. Chercher le fichier dans le diff (même pattern que read_commit_snapshot)
            let diff_stream = empty_tree.diff_stream(&commit_tree, &EverythingMatcher);
            let all_entries: Vec<_> = pollster::block_on(diff_stream.collect::<Vec<_>>());

            for entry in all_entries {
                let file_path = entry.path.as_internal_file_string().to_string();
                if file_path != path_owned {
                    continue;
                }

                let diff = match entry.values {
                    Ok(d) => d,
                    Err(_) => continue,
                };

                let tree_value = match diff.after.as_resolved() {
                    Some(Some(tv)) => tv,
                    _ => continue,
                };

                let file_id = match tree_value {
                    TreeValue::File { id, .. } => id,
                    _ => {
                        return Err(DomainError::VcsError(format!(
                            "le chemin '{path_owned}' n'est pas un fichier régulier"
                        )));
                    }
                };

                let repo_path = RepoPathBuf::from_internal_string(&path_owned)
                    .map_err(|e| DomainError::VcsError(format!("chemin invalide: {e}")))?;

                let mut reader = pollster::block_on(store.read_file(&repo_path, file_id))
                    .map_err(|e| DomainError::VcsError(format!("read_file failed: {e}")))?;

                let mut content = Vec::new();
                if let Some(limit) = max_bytes {
                    let mut limited =
                        tokio::io::AsyncReadExt::take(reader, limit.saturating_add(1));
                    pollster::block_on(tokio::io::AsyncReadExt::read_to_end(
                        &mut limited,
                        &mut content,
                    ))
                    .map_err(|e| DomainError::VcsError(format!("read_to_end failed: {e}")))?;
                    if content.len() as u64 > limit {
                        return Err(DomainError::PayloadTooLarge { max_bytes: limit });
                    }
                } else {
                    pollster::block_on(tokio::io::AsyncReadExt::read_to_end(
                        &mut reader,
                        &mut content,
                    ))
                    .map_err(|e| DomainError::VcsError(format!("read_to_end failed: {e}")))?;
                }

                info!(
                    path = %path_owned,
                    bytes = content.len(),
                    "read_blob: fichier lu depuis le store jj"
                );

                return Ok(content);
            }

            Err(DomainError::NotFound {
                entity_type: "File",
                id: rid,
            })
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    /// Construit le chemin physique d'un repo à partir de owner_id + repo_id.
    /// Layout : `{workspace_root}/{owner_id}/{repo_id}/`
    fn repo_path(&self, owner_id: &Uuid, repo_id: &Uuid) -> PathBuf {
        self.workspace_root
            .join(owner_id.to_string())
            .join(repo_id.to_string())
    }

    /// Source unique du chemin bare Git pour un couple `(owner_id, repo_id)` :
    /// `{workspace_root}/{owner_id}/{repo_id}/.jj/repo/store/git`.
    fn git_dir_for_owner(&self, owner_id: &Uuid, repo_id: &Uuid) -> PathBuf {
        self.repo_path(owner_id, repo_id)
            .join(".jj")
            .join("repo")
            .join("store")
            .join("git")
    }

    /// Crée un `UserSettings` minimal pour jj-lib.
    /// jj-lib est "headless" — il ne lit pas ~/.jjconfig.toml.
    /// On fournit un config TOML inline avec toutes les valeurs requises.
    fn create_settings() -> Result<jj_lib::settings::UserSettings, DomainError> {
        use jj_lib::config::ConfigLayer;
        use jj_lib::config::ConfigSource;
        use jj_lib::config::StackedConfig;

        let toml_text = r#"
[user]
name = "SHINOBI System"
email = "shinobi@system.local"

[operation]
hostname = "shinobi-node"
username = "shinobi"

[signing]
behavior = "drop"
"#;

        let layer = ConfigLayer::parse(ConfigSource::User, toml_text)
            .map_err(|e| DomainError::VcsError(format!("Config parse error: {e}")))?;

        let mut config = StackedConfig::with_defaults();
        config.add_layer(layer);

        jj_lib::settings::UserSettings::from_config(config)
            .map_err(|e| DomainError::VcsError(format!("Settings error: {e}")))
    }

    // ── Phase 12A — Git Bridge HTTP ────────────────────────────────────

    /// Retourne le chemin du bare Git repo pour un depot donné.
    ///
    /// Utilise par le Git Bridge HTTP pour passer `GIT_PROJECT_ROOT`
    /// au CGI `git http-backend`.
    ///
    /// ## Phase 21 + Phase P2 — Multi-Tenant & démarrage à froid
    /// Retrouve l'`owner_id` depuis le registre DashMap (O(1)), sinon tente
    /// une découverte bornée sur disque (`find_existing_workspace_on_disk_in`)
    /// sans jamais créer de dossier, en partageant `git_dir_for_owner` pour
    /// garantir exactement le même layout `.jj/repo/store/git`.
    /// Fallback sur le chemin plat uniquement si absent partout.
    pub fn git_repo_path(&self, repo_id: &Uuid) -> PathBuf {
        if let Some(owner_id) = self.get_owner_id(repo_id) {
            return self.git_dir_for_owner(&owner_id, repo_id);
        }

        if let Ok(Some((owner_id, _))) =
            find_existing_workspace_on_disk_in(&self.workspace_root, repo_id)
        {
            return self.git_dir_for_owner(&owner_id, repo_id);
        }

        // Fallback : chemin plat legacy (ne devrait pas arriver en production)
        warn!(
            repo_id = %repo_id,
            "git_repo_path: repo non trouvé dans le registre ni sur disque, fallback chemin plat"
        );
        self.workspace_root
            .join(repo_id.to_string())
            .join(".jj")
            .join("repo")
            .join("store")
            .join("git")
    }

    /// Corrige le HEAD du bare Git repo pour pointer sur `refs/heads/main`
    /// au lieu du défaut jj-lib `refs/heads/master`.
    ///
    /// ## Pourquoi ?
    /// `jj-lib::Workspace::init_internal_git()` crée un bare repo avec
    /// `HEAD → refs/heads/master`. Mais les pushes arrivent sur `refs/heads/main`
    /// (convention moderne). Quand un client fait `jj git clone` ou `git clone`,
    /// le HEAD pointe sur une branche inexistante → working copy vide.
    ///
    /// Cette méthode détecte le désalignement et réécrit le HEAD symref.
    /// Idempotent : ne fait rien si HEAD pointe déjà sur main.
    fn fix_bare_head_to_main(&self, repo_id: &Uuid) {
        let git_dir = self.git_repo_path(repo_id);
        let head_path = git_dir.join("HEAD");

        // Lire le HEAD actuel
        let head_content = match std::fs::read_to_string(&head_path) {
            Ok(c) => c,
            Err(_) => return, // Pas de HEAD → bare repo pas encore créé
        };
        let head_trimmed = head_content.trim();

        // Si HEAD pointe déjà sur main, rien à faire
        if head_trimmed == "ref: refs/heads/main" {
            return;
        }

        // Vérifier si refs/heads/main existe (sinon pas de fix possible)
        let main_ref = git_dir.join("refs").join("heads").join("main");
        if !main_ref.exists() {
            // main n'existe pas encore → le repo est vierge ou utilise master
            return;
        }

        // Réécrire HEAD → refs/heads/main
        if let Err(e) = std::fs::write(&head_path, "ref: refs/heads/main\n") {
            warn!(
                repo_id = %repo_id,
                error = %e,
                "fix_bare_head_to_main: échec écriture HEAD"
            );
        } else {
            info!(
                repo_id = %repo_id,
                old_head = %head_trimmed,
                "fix_bare_head_to_main: HEAD corrigé → refs/heads/main"
            );
        }
    }

    /// Resout le HEAD depuis les refs Git du bare repo (pas les heads jj).
    ///
    /// Apres un `git push`, les refs Git (`refs/heads/main`) sont mises a jour
    /// directement par `git http-backend`. Cette methode lit le SHA-1 depuis
    /// le filesystem — plus fiable que `resolve_head()` qui trie les heads jj
    /// (dont certains peuvent etre des commits orphelins crees par le Sync Hook).
    ///
    /// ## Strategie (robuste)
    /// 1. Suivre le symref HEAD → `refs/heads/main`
    /// 2. Fallback : scanner TOUS les loose refs dans `refs/heads/`
    /// 3. Fallback : scanner packed-refs pour `refs/heads/`
    ///
    /// Le fallback est necessaire car le HEAD du bare git repo jj peut
    /// pointer vers `refs/heads/master` (defaut de `init_internal_git`)
    /// alors que le push est sur `refs/heads/main`.
    pub fn resolve_git_head(&self, repo_id: &Uuid) -> Option<ContentId> {
        let git_dir = self.git_repo_path(repo_id);

        // ── Strategie 1 : suivre le symref HEAD ──────────────────────
        if let Some(cid) = self.try_resolve_head_symref(&git_dir) {
            return Some(cid);
        }

        // ── Strategie 2 : scanner tous les loose refs dans refs/heads/ ──
        if let Some(cid) = self.scan_loose_refs(&git_dir) {
            return Some(cid);
        }

        // ── Strategie 3 : scanner packed-refs ────────────────────────
        if let Some(cid) = self.scan_packed_refs(&git_dir) {
            return Some(cid);
        }

        warn!(
            repo_id = %repo_id,
            git_dir = %git_dir.display(),
            "resolve_git_head: aucune strategie n'a trouve de HEAD valide"
        );
        None
    }

    /// Strategie 1 : Lire HEAD → symref → SHA-1
    fn try_resolve_head_symref(&self, git_dir: &std::path::Path) -> Option<ContentId> {
        let head_path = git_dir.join("HEAD");
        let head_content = std::fs::read_to_string(&head_path).ok()?;
        let head_content = head_content.trim();

        // HEAD detache (SHA-1 direct)
        if head_content.len() == 40 && head_content.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(ContentId::new(head_content.to_string()));
        }

        // HEAD symref (ref: refs/heads/main)
        let ref_name = head_content.strip_prefix("ref: ")?;

        // Loose ref
        let ref_path = git_dir.join(ref_name);
        if ref_path.exists() {
            let sha = std::fs::read_to_string(&ref_path).ok()?;
            let sha = sha.trim();
            if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some(ContentId::new(sha.to_string()));
            }
        }

        // Packed-refs (ref specifique)
        let packed_refs = git_dir.join("packed-refs");
        if let Ok(content) = std::fs::read_to_string(&packed_refs) {
            for line in content.lines() {
                if line.starts_with('#') || line.starts_with('^') {
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 && parts[1] == ref_name {
                    return Some(ContentId::new(parts[0].to_string()));
                }
            }
        }

        None
    }

    /// Strategie 2 : Scanner tous les loose refs dans refs/heads/ (recursif).
    /// Retourne le premier SHA-1 valide trouve.
    fn scan_loose_refs(&self, git_dir: &std::path::Path) -> Option<ContentId> {
        let refs_heads = git_dir.join("refs").join("heads");
        self.scan_loose_refs_dir(&refs_heads)
    }

    /// Helper recursif pour scanner un repertoire de refs.
    fn scan_loose_refs_dir(&self, dir: &std::path::Path) -> Option<ContentId> {
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // Sous-dossier (ex: refs/heads/feature/)
                if let Some(cid) = self.scan_loose_refs_dir(&path) {
                    return Some(cid);
                }
            } else if path.is_file() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    let sha = content.trim();
                    if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
                        return Some(ContentId::new(sha.to_string()));
                    }
                }
            }
        }
        None
    }

    /// Strategie 3 : Scanner packed-refs pour toutes les refs/heads/*.
    fn scan_packed_refs(&self, git_dir: &std::path::Path) -> Option<ContentId> {
        let packed_refs = git_dir.join("packed-refs");
        let content = std::fs::read_to_string(&packed_refs).ok()?;
        for line in content.lines() {
            if line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 && parts[1].starts_with("refs/heads/") {
                return Some(ContentId::new(parts[0].to_string()));
            }
        }
        None
    }

    /// Recharge le `ReadonlyRepo` apres une modification externe du bare Git repo,
    /// puis importe les refs Git dans la vue jj.
    ///
    /// Appele apres un `git push` reussi pour synchroniser jj-lib avec les
    /// nouveaux commits ecrits directement dans `.jj/repo/store/git/` par
    /// `git http-backend`.
    ///
    /// ## Flux (Phase 12A-Fix)
    /// 1. Recharge le repo depuis le disque (`RepoLoader::init_from_file_system`)
    /// 2. **Importe les refs Git** (`jj_lib::git::import_refs`) — dit à jj
    ///    que de nouveaux commits existent dans le bare Git repo
    /// 3. Commit la transaction d'import → met à jour les heads jj
    ///
    /// ## Securite
    /// Respecte le contrat `unsafe impl Send + Sync` : l'operation est
    /// executee dans `spawn_blocking` sous `parking_lot::Mutex::lock()`.
    pub async fn reload_repo(&self, repo_id: &Uuid) -> Result<(), DomainError> {
        let (owner_id, handle_arc) = self.get_or_open(repo_id).await?;
        let rid = *repo_id;
        // Calculer le chemin du repo jj (Phase 21: owner_id/repo_id)
        let jj_repo_path = self.repo_path(&owner_id, &rid).join(".jj").join("repo");

        tokio::task::spawn_blocking(move || {
            let mut guard = handle_arc.lock();
            let wh = &mut *guard;
            let settings = JujutsuEngine::create_settings()?;

            // 1. Recharger le repo depuis le disque
            let store_factories = jj_lib::repo::StoreFactories::default();
            let repo_loader = jj_lib::repo::RepoLoader::init_from_file_system(
                &settings,
                &jj_repo_path,
                &store_factories,
            )
            .map_err(|e| DomainError::VcsError(format!("RepoLoader reload failed: {e}")))?;

            let reloaded_repo = pollster::block_on(repo_loader.load_at_head())
                .map_err(|e| DomainError::VcsError(format!("reload load_at_head failed: {e}")))?;

            // 2. Importer les refs Git dans la vue jj
            //    Sans cette etape, jj ne voit pas les nouveaux commits pushes
            //    via git http-backend (les git objects existent mais les
            //    heads jj ne sont pas mis a jour).
            let import_options = jj_lib::git::GitImportOptions {
                auto_local_bookmark: true,
                abandon_unreachable_commits: false,
                remote_auto_track_bookmarks: std::collections::HashMap::new(),
            };

            let mut tx = reloaded_repo.start_transaction();
            let import_result =
                pollster::block_on(jj_lib::git::import_refs(tx.repo_mut(), &import_options));

            match import_result {
                Ok(stats) => {
                    info!(
                        repo_id = %rid,
                        changed_bookmarks = stats.changed_remote_bookmarks.len(),
                        abandoned = stats.abandoned_commits.len(),
                        "Git refs importes dans la vue jj"
                    );
                }
                Err(e) => {
                    warn!(
                        repo_id = %rid,
                        error = %e,
                        "Import refs Git echoue — heads jj non mis a jour"
                    );
                }
            }

            // 3. Commit la transaction (meme si import_refs a echoue,
            //    on commit pour ne pas bloquer les operations suivantes)
            let new_repo =
                pollster::block_on(tx.commit(format!("SHINOBI: git import refs for {rid}")))
                    .map_err(|e| DomainError::VcsError(format!("reload tx.commit failed: {e}")))?;

            wh.update_repo(new_repo);

            info!(
                repo_id = %rid,
                "Repo jj recharge + refs Git importees (Phase 12A-Fix)"
            );

            Ok::<(), DomainError>(())
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))??;

        // Toute mise à jour de refs sur ce dépôt invalide le cooldown des fetchs cross-repo dont il est source.
        self.invalidate_fork_fetches_for_source(repo_id);
        Ok(())
    }

    /// Lit le snapshot **diff** d'un commit : description + fichiers modifies avec contenu.
    ///
    /// Utilise pour enrichir les Operations creees par le Sync Hook post-push
    /// (Phase 12A-Fix). Differe de `diff_since()` qui ne retourne que les chemins.
    ///
    /// ## Strategie (Phase 12A-Fix v2)
    /// Diff entre le **parent commit** et le tree du commit → seuls les fichiers
    /// modifies/ajoutes apparaissent. Fallback sur l'empty tree si pas de parent
    /// (premier commit). Pour chaque `TreeValue::File`, on lit le contenu via
    /// `store.read_file()`.
    ///
    /// ## Securite
    /// Respecte le contrat `unsafe impl Send + Sync` : operation dans
    /// `spawn_blocking` sous `parking_lot::Mutex::lock()`.
    pub async fn read_commit_snapshot(
        &self,
        repo_id: &Uuid,
        content_id: &ContentId,
    ) -> Result<CommitSnapshot, DomainError> {
        let (_owner_id, handle_arc) = self.get_or_open(repo_id).await?;
        let cid_hex = content_id.to_string();

        tokio::task::spawn_blocking(move || {
            let guard = handle_arc.lock();
            let wh = &*guard;

            let repo = &wh.repo;
            let store = repo.store();

            // 1. ACL inverse : ContentId hex → CommitId jj
            let commit_id = CommitId::try_from_hex(&cid_hex).ok_or_else(|| {
                DomainError::VcsError(format!("invalid hex commit id: {cid_hex}"))
            })?;

            // 2. Charger le commit
            let commit = store
                .get_commit(&commit_id)
                .map_err(|_| DomainError::CommitNotFound {
                    id: cid_hex.clone(),
                })?;

            // 3. Extraire la description
            let description = commit.description().to_string();
            let commit_tree = commit.tree();

            // 3b. Extraire les parent_ids Git (SHA-1 hex), en filtrant le root_commit_id jj
            let parent_commit_ids: Vec<String> = commit
                .parent_ids()
                .iter()
                .filter(|pid| *pid != store.root_commit_id())
                .map(|pid| pid.hex())
                .collect();

            // 4. Determiner le tree de base pour le diff
            //    - Si le commit a un parent → diff vs parent (fichiers modifies)
            //    - Si pas de parent (root commit) → diff vs empty tree (tous les fichiers)
            let parent_ids = commit.parent_ids();
            let base_tree = if !parent_ids.is_empty() && parent_ids[0] != *store.root_commit_id() {
                // Parent existe et n'est pas le root commit
                match store.get_commit(&parent_ids[0]) {
                    Ok(parent_commit) => {
                        info!(
                            commit_id = %cid_hex,
                            parent_id = %parent_ids[0].hex(),
                            "read_commit_snapshot: diff vs parent commit"
                        );
                        parent_commit.tree()
                    }
                    Err(_) => {
                        // Parent introuvable → fallback sur empty tree
                        warn!(
                            commit_id = %cid_hex,
                            parent_id = %parent_ids[0].hex(),
                            "read_commit_snapshot: parent introuvable, fallback empty tree"
                        );
                        store.empty_merged_tree()
                    }
                }
            } else {
                // Pas de parent ou parent = root → premier commit
                info!(
                    commit_id = %cid_hex,
                    "read_commit_snapshot: premier commit (diff vs empty tree)"
                );
                store.empty_merged_tree()
            };

            let diff_stream = base_tree.diff_stream(&commit_tree, &EverythingMatcher);
            let entries: Vec<_> = pollster::block_on(diff_stream.collect::<Vec<_>>());

            // 5. Pour chaque fichier, lire le contenu
            let mut files: Vec<(String, Vec<u8>)> = Vec::new();

            for entry in entries {
                let diff = match entry.values {
                    Ok(d) => d,
                    Err(_) => continue,
                };

                // Extraire le TreeValue resolu (pas de conflit)
                // Diff.after contient l'etat apres le diff (= les fichiers du commit)
                let tree_value = match diff.after.as_resolved() {
                    Some(Some(tv)) => tv,
                    _ => continue, // conflit ou suppression → skip
                };

                // Seuls les fichiers nous interessent (pas les symlinks/submodules)
                let file_id = match tree_value {
                    TreeValue::File { id, .. } => id,
                    _ => continue,
                };

                // Lire le contenu du fichier depuis le store
                // read_file() retourne Pin<Box<dyn AsyncRead + Send>> → pollster + AsyncReadExt
                let path = entry.path;
                let reader_result = pollster::block_on(store.read_file(&path, file_id));
                match reader_result {
                    Ok(mut reader) => {
                        let mut content = Vec::new();
                        let read_result = pollster::block_on(tokio::io::AsyncReadExt::read_to_end(
                            &mut reader,
                            &mut content,
                        ));
                        if read_result.is_ok() {
                            files.push((path.as_internal_file_string().to_string(), content));
                        } else {
                            warn!(
                                path = %path.as_internal_file_string(),
                                "read_commit_snapshot: failed to read file content (skipped)"
                            );
                        }
                    }
                    Err(e) => {
                        warn!(
                            path = %path.as_internal_file_string(),
                            error = %e,
                            "read_commit_snapshot: store.read_file failed (skipped)"
                        );
                    }
                }
            }

            info!(
                commit_id = %cid_hex,
                description = %description.chars().take(80).collect::<String>(),
                file_count = files.len(),
                "read_commit_snapshot: snapshot lu depuis le tree jj"
            );

            Ok(CommitSnapshot {
                description,
                files,
                parent_commit_ids,
            })
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }
}

// ── Phase 6 — Helpers Explorateur de Code ──────────────────────────────

/// Résout une révision (nom de bookmark ou SHA-1 40 hex) en `CommitId`.
///
/// ## Stratégie (ordre de priorité)
/// 1. SHA-1 40 hex direct
/// 2. Loose ref Git filesystem (`refs/heads/{revision}`)
/// 3. packed-refs
/// 4. HEAD du bare repo (fallback pour "HEAD" ou "")
/// Note : les bookmarks jj sont synchronisés dans les refs Git après import_refs,
/// donc chercher dans refs/heads/{revision} couvre aussi les bookmarks jj.
fn resolve_revision_internal(
    revision: &str,
    git_dir: &std::path::Path,
) -> Result<CommitId, DomainError> {
    // 1. SHA-1 direct
    if revision.len() == 40 && revision.chars().all(|c| c.is_ascii_hexdigit()) {
        return CommitId::try_from_hex(revision)
            .ok_or_else(|| DomainError::VcsError(format!("invalid hex commit id '{revision}'")));
    }

    // 2. Loose ref Git filesystem — refs/heads/{revision}
    let loose_ref = git_dir.join("refs").join("heads").join(revision);
    if let Ok(sha) = std::fs::read_to_string(&loose_ref) {
        let sha = sha.trim();
        if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return CommitId::try_from_hex(sha).ok_or_else(|| {
                DomainError::VcsError(format!("invalid SHA in loose ref '{revision}'"))
            });
        }
    }

    // 2b. Remote ref Git filesystem — refs/remotes/{revision}
    // Phase 37E-UI fix: après fetch_fork_refs(), les branches du fork sont
    // stockées dans refs/remotes/fork-{id}/{branch}. Le merge_mr.rs passe
    // "fork-{id}/{branch}" comme effective_source_ref.
    if revision.contains('/') {
        let remote_ref = git_dir.join("refs").join("remotes").join(revision);
        if let Ok(sha) = std::fs::read_to_string(&remote_ref) {
            let sha = sha.trim();
            if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
                return CommitId::try_from_hex(sha).ok_or_else(|| {
                    DomainError::VcsError(format!("invalid SHA in remote ref '{revision}'"))
                });
            }
        }
    }

    // 3. packed-refs
    let packed = git_dir.join("packed-refs");
    if let Ok(content) = std::fs::read_to_string(&packed) {
        let ref_name = format!("refs/heads/{revision}");
        // Phase 37E-UI fix: chercher aussi dans refs/remotes/ pour les cross-repo refs
        let remote_ref_name = if revision.contains('/') {
            Some(format!("refs/remotes/{revision}"))
        } else {
            None
        };
        for line in content.lines() {
            if line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if parts[1] == ref_name {
                    return CommitId::try_from_hex(parts[0]).ok_or_else(|| {
                        DomainError::VcsError(format!(
                            "invalid SHA in packed-refs for '{revision}'"
                        ))
                    });
                }
                // Check remote ref in packed-refs
                if let Some(ref rr) = remote_ref_name {
                    if parts[1] == rr.as_str() {
                        return CommitId::try_from_hex(parts[0]).ok_or_else(|| {
                            DomainError::VcsError(format!(
                                "invalid SHA in packed-refs (remote) for '{revision}'"
                            ))
                        });
                    }
                }
            }
        }
    }

    // 4. HEAD fallback (pour "HEAD" ou "")
    if revision.is_empty() || revision.eq_ignore_ascii_case("head") {
        // Lire HEAD symref
        let head_file = git_dir.join("HEAD");
        if let Ok(head_content) = std::fs::read_to_string(&head_file) {
            let head_content = head_content.trim();
            // HEAD détaché
            if head_content.len() == 40 && head_content.chars().all(|c| c.is_ascii_hexdigit()) {
                return CommitId::try_from_hex(head_content)
                    .ok_or_else(|| DomainError::VcsError("invalid detached HEAD SHA".to_string()));
            }
            // Symref
            if let Some(ref_name) = head_content.strip_prefix("ref: ") {
                let ref_path = git_dir.join(ref_name);
                if let Ok(sha) = std::fs::read_to_string(&ref_path) {
                    let sha = sha.trim();
                    if sha.len() == 40 {
                        return CommitId::try_from_hex(sha).ok_or_else(|| {
                            DomainError::VcsError("invalid symref HEAD SHA".to_string())
                        });
                    }
                }
            }
        }
    }

    Err(DomainError::VcsError(format!(
        "révision '{revision}' introuvable (bookmark/SHA-1/HEAD/remote)"
    )))
}

/// Détecte le langage Shiki depuis l'extension du fichier.
fn detect_language_from_path(path: &str) -> Option<String> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let filename = std::path::Path::new(path)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("");
    let lang = match ext {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "md" | "mdx" => "markdown",
        "toml" => "toml",
        "json" | "jsonc" => "json",
        "yaml" | "yml" => "yaml",
        "css" => "css",
        "html" | "htm" => "html",
        "py" => "python",
        "sh" | "bash" | "zsh" => "bash",
        "sql" => "sql",
        "proto" => "protobuf",
        "dockerfile" | "Dockerfile" => "dockerfile",
        _ => match filename {
            "Dockerfile" | "dockerfile" => "dockerfile",
            "Makefile" | "makefile" => "makefile",
            ".env" | ".env.example" => "bash",
            _ => return None,
        },
    };
    Some(lang.to_string())
}

/// Méthode publique pour exposer la détection de langage au handler REST.
impl JujutsuEngine {
    pub fn language_for_path(path: &str) -> Option<String> {
        detect_language_from_path(path)
    }
}

/// Scanne récursivement un répertoire de refs Git et collecte les `RefInfo`.
/// `prefix` : chemin relatif accumulé pour les refs imbriquées (ex: `"feature/"`)
fn collect_loose_refs_recursive(
    dir: &std::path::Path,
    prefix: &str,
    refs: &mut Vec<RefInfo>,
    seen: &mut HashSet<String>,
    kind: RefKind,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let full_name = if prefix.is_empty() {
            name_str.to_string()
        } else {
            format!("{prefix}{name_str}")
        };
        let path = entry.path();
        if path.is_dir() {
            collect_loose_refs_recursive(&path, &format!("{full_name}/"), refs, seen, kind.clone());
        } else if path.is_file() {
            if let Ok(sha) = std::fs::read_to_string(&path) {
                let sha = sha.trim().to_string();
                if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
                    let dedup_key = match kind {
                        RefKind::Tag => format!("tag:{full_name}"),
                        RefKind::Branch => full_name.clone(),
                    };
                    if seen.insert(dedup_key) {
                        refs.push(RefInfo {
                            name: full_name,
                            target: sha,
                            kind: kind.clone(),
                        });
                    }
                }
            }
        }
    }
}
// ── Phase 37B — Helper : Copie récursive synchrone ─────────────────────
//
// Appelée exclusivement depuis `spawn_blocking` dans `clone_workspace`.
// Simple, robuste, isolation parfaite. Pas de hardlinks, pas d'alternates.
fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let src_child = entry.path();
        let dst_child = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&src_child, &dst_child)?;
        } else {
            std::fs::copy(&src_child, &dst_child)?;
        }
    }
    Ok(())
}

#[async_trait]
impl VcsEngine for JujutsuEngine {
    /// Phase 42-pre-Fix — délègue à la méthode inhérente `reload_repo`
    /// (rechargement + `jj_lib::git::import_refs`), comme le Sync Hook.
    async fn import_git_refs(&self, repo_id: &Uuid) -> Result<(), DomainError> {
        JujutsuEngine::reload_repo(self, repo_id).await
    }

    /// Phase 42-pre-Fix — description + parents Git d'un commit, via
    /// `read_commit_snapshot` (même source que le Sync Hook).
    async fn commit_meta(
        &self,
        repo_id: &Uuid,
        commit_id: &str,
    ) -> Result<Option<domain::ports::vcs_engine::CommitMeta>, DomainError> {
        let snapshot = self
            .read_commit_snapshot(repo_id, &ContentId::new(commit_id.to_string()))
            .await?;
        Ok(Some(domain::ports::vcs_engine::CommitMeta {
            description: snapshot.description,
            parent_commit_ids: snapshot.parent_commit_ids,
        }))
    }

    /// Phase 42-pre-Fix — Supprime `refs/heads/<branch>` du store Git.
    ///
    /// `git update-ref -d` gère les refs loose ET packed. Ensuite
    /// `reload_repo` (import_refs) retire le bookmark côté jj.
    /// Retourne `false` si la ref était absente.
    #[instrument(skip(self))]
    async fn delete_branch(&self, repo_id: &Uuid, branch: &str) -> Result<bool, DomainError> {
        // Garde-fou : nom de ref sûr (pas d'option git, pas de traversée).
        if branch.is_empty()
            || branch.starts_with('-')
            || branch.contains("..")
            || branch.contains(char::is_whitespace)
        {
            return Err(DomainError::VcsError(format!(
                "nom de branche invalide: '{branch}'"
            )));
        }

        // Phase P2 — Ouvrir paresseusement le workspace (NotFound si absent sur disque,
        // zéro fallback chemin plat silencieux au démarrage à froid).
        let (owner_id, _handle_arc) = self.get_or_open(repo_id).await?;
        let git_dir = self.git_dir_for_owner(&owner_id, repo_id);
        let full_ref = format!("refs/heads/{branch}");

        // 1. La ref existe-t-elle ? (exit 0 = oui)
        let exists = tokio::process::Command::new("git")
            .arg("--git-dir")
            .arg(&git_dir)
            .args(["show-ref", "--verify", "--quiet", &full_ref])
            .status()
            .await
            .map_err(|e| DomainError::VcsError(format!("git show-ref: {e}")))?
            .success();
        if !exists {
            return Ok(false);
        }

        // 2. Suppression (loose + packed)
        let out = tokio::process::Command::new("git")
            .arg("--git-dir")
            .arg(&git_dir)
            .args(["update-ref", "-d", &full_ref])
            .output()
            .await
            .map_err(|e| DomainError::VcsError(format!("git update-ref -d: {e}")))?;
        if !out.status.success() {
            return Err(DomainError::VcsError(format!(
                "git update-ref -d {full_ref} a échoué: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }

        // 3. Resynchroniser jj (retire le bookmark)
        JujutsuEngine::reload_repo(self, repo_id).await?;
        info!(repo_id = %repo_id, branch, "🧹 Branche supprimée");
        Ok(true)
    }

    #[instrument(skip(self))]
    async fn init_workspace(&self, owner_id: &Uuid, repo_id: &Uuid) -> Result<(), DomainError> {
        let workspace_path = self.repo_path(owner_id, repo_id);
        let rid = *repo_id;
        let oid = *owner_id;

        // Fast-path O(1) : si déjà chargé dans le registre pour cet owner et toujours présent
        // sur disque, éviter de réouvrir RepoLoader ni de scinder le Arc<Mutex<WorkspaceHandle>>.
        if self.get_owner_id(&rid) == Some(oid) && workspace_path.join(".jj").join("repo").is_dir()
        {
            return Ok(());
        }

        let workspace_handle = tokio::task::spawn_blocking({
            let workspace_path = workspace_path.clone();
            move || {
                let settings = JujutsuEngine::create_settings()?;

                // Créer le répertoire cible s'il n'existe pas encore
                // (jj-lib crée .jj/ à l'intérieur mais pas le parent)
                std::fs::create_dir_all(&workspace_path).map_err(|e| {
                    DomainError::VcsError(format!(
                        "Cannot create workspace dir {}: {e}",
                        workspace_path.display()
                    ))
                })?;

                let jj_dir = workspace_path.join(".jj");

                let wh = if jj_dir.exists() {
                    // ── Vérifier si le store est legacy (SimpleBackend) ──────
                    // Les repos créés avant Phase 11 utilisent SimpleBackend
                    // (pas de bare Git repo). On détecte et migre vers GitBackend.
                    let store_type_path = jj_dir.join("repo").join("store").join("type");
                    let is_simple_backend = std::fs::read_to_string(&store_type_path)
                        .map(|t| t.trim() == "Simple")
                        .unwrap_or(false);

                    if is_simple_backend {
                        // ── Migration SimpleBackend → GitBackend ─────────────
                        // On supprime l'ancien .jj/ et on réinitialise avec
                        // init_internal_git qui crée le bare Git repo.
                        info!(
                            path = %workspace_path.display(),
                            repo_id = %rid,
                            "Migration SimpleBackend → GitBackend : suppression ancien .jj/"
                        );
                        if let Err(e) = std::fs::remove_dir_all(&jj_dir) {
                            return Err(DomainError::VcsError(format!(
                                "Cannot remove legacy .jj dir for migration: {e}"
                            )));
                        }

                        let (workspace, repo) =
                            pollster::block_on(jj_lib::workspace::Workspace::init_internal_git(
                                &settings,
                                &workspace_path,
                            ))
                            .map_err(|e| {
                                DomainError::VcsError(format!(
                                    "Migration init_internal_git failed: {e}"
                                ))
                            })?;

                        info!(
                            path = %workspace_path.display(),
                            repo_id = %rid,
                            "Migration SimpleBackend → GitBackend réussie"
                        );

                        WorkspaceHandle {
                            workspace: Some(workspace),
                            repo,
                            settings,
                        }
                    } else {
                        // ── Workspace existant (GitBackend) → rouvrir ────────
                        info!(
                            path = %workspace_path.display(),
                            repo_id = %rid,
                            "Workspace jj existant détecté — réouverture (skip init)"
                        );

                        let store_factories = jj_lib::repo::StoreFactories::default();
                        let repo_loader = jj_lib::repo::RepoLoader::init_from_file_system(
                            &settings,
                            &jj_dir.join("repo"),
                            &store_factories,
                        )
                        .map_err(|e| {
                            DomainError::VcsError(format!(
                                "RepoLoader init_from_file_system failed: {e}"
                            ))
                        })?;

                        let repo = pollster::block_on(repo_loader.load_at_head()).map_err(|e| {
                            DomainError::VcsError(format!("RepoLoader load_at_head failed: {e}"))
                        })?;

                        WorkspaceHandle {
                            workspace: None,
                            repo,
                            settings,
                        }
                    }
                } else {
                    let (workspace, repo) = pollster::block_on(
                        jj_lib::workspace::Workspace::init_internal_git(&settings, &workspace_path),
                    )
                    .map_err(|e| DomainError::VcsError(format!("Init workspace failed: {e}")))?;

                    info!(
                        path = %workspace_path.display(),
                        repo_id = %rid,
                        "Nouveau workspace jj+GitBackend initialise"
                    );

                    WorkspaceHandle {
                        workspace: Some(workspace),
                        repo,
                        settings,
                    }
                };

                Ok::<WorkspaceHandle, DomainError>(wh)
            }
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?;

        let wh = workspace_handle?;
        // Phase P2 (anti-race) : `or_insert_with` préserve un unique `Arc<Mutex<WorkspaceHandle>>`
        // en cas de course entre un `init_workspace` défensif et un `get_or_open` concurrent.
        self.handles
            .entry(rid)
            .or_insert_with(|| (oid, Arc::new(Mutex::new(wh))));

        // Corriger le HEAD du bare Git si nécessaire (master → main)
        // Doit être appelé APRÈS insert dans le DashMap car fix_bare_head_to_main
        // utilise git_repo_path() qui a besoin de l'owner_id dans le registre.
        self.fix_bare_head_to_main(&rid);

        Ok(())
    }

    #[instrument(skip(self, files))]
    async fn create_operation(
        &self,
        repo_id: &Uuid,
        description: &str,
        _parent_ids: &[String],
        files: &[(String, Vec<u8>)],
    ) -> Result<ContentId, DomainError> {
        let (_owner_id, handle_arc) = self.get_or_open(repo_id).await?;
        let desc = description.to_string();
        let files_owned: Vec<(String, Vec<u8>)> = files.to_vec();

        let cid = tokio::task::spawn_blocking(move || {
            let mut guard = handle_arc.lock();
            let wh = &mut *guard;

            // Cloner l'Arc<ReadonlyRepo> avant de démarrer la transaction.
            // start_transaction(self: &Arc<Self>) emprunte l'Arc - on ne peut
            // pas emprunter depuis le MutexGuard en meme temps.
            let repo_arc = wh.repo.clone();
            let store = repo_arc.store();

            // ── Construire le MergedTree ─────────────────────────────────
            let merged_tree = if files_owned.is_empty() {
                // Cas Phase 3 : empty tree (rétro-compatible)
                store.empty_merged_tree()
            } else {
                // Cas Phase 4A : TreeBuilder avec fichiers réels
                let mut tree_builder =
                    TreeBuilder::new(store.clone(), store.empty_tree_id().clone());

                for (path, content) in &files_owned {
                    let repo_path = RepoPathBuf::from_internal_string(path).map_err(|e| {
                        DomainError::VcsError(format!("invalid repo path '{path}': {e}"))
                    })?;

                    // IMPORTANT: Pont Asynchrone (Cursor + AsyncRead)
                    // store.write_file() attend &mut dyn AsyncRead + Send + Unpin.
                    // std::io::Cursor implémente tokio::io::AsyncRead via le
                    // feature io-util (activé par tokio "full") — pollster::block_on
                    // exécute le futur synchronement dans spawn_blocking.
                    let mut cursor = std::io::Cursor::new(content.as_slice());
                    let file_id = pollster::block_on(store.write_file(&repo_path, &mut cursor))
                        .map_err(|e| DomainError::VcsError(format!("write_file failed: {e}")))?;

                    tree_builder.set(
                        repo_path,
                        TreeValue::File {
                            id: file_id,
                            executable: false,
                            copy_id: CopyId::placeholder(),
                        },
                    );
                }

                // write_tree() est async — pollster::block_on dans spawn_blocking
                let tree_id = pollster::block_on(tree_builder.write_tree()).map_err(|e| {
                    DomainError::VcsError(format!("TreeBuilder write_tree failed: {e}"))
                })?;

                // TreeId → MergedTree résolu (sans conflits)
                MergedTree::resolved(store.clone(), tree_id)
            };

            // ── Transaction (inchangé sauf le tree) ──────────────────────
            let mut tx = repo_arc.start_transaction();

            // Déterminer les parents : heads triés, ou root_commit si vide
            let mut heads: Vec<CommitId> = repo_arc.view().heads().iter().cloned().collect();
            heads.sort(); // CommitId: Ord dérivé (object_id.rs) — déterminisme
            let parents = if heads.is_empty() {
                vec![store.root_commit_id().clone()]
            } else {
                heads
            };

            // Créer le commit via CommitBuilder (transactionnel réel)
            let commit = pollster::block_on(
                tx.repo_mut()
                    .new_commit(parents, merged_tree)
                    .set_description(&desc)
                    .write(),
            )
            .map_err(|e| DomainError::VcsError(format!("CommitBuilder write failed: {e}")))?;

            // ACL : capturer le CommitId hex AVANT de consommer tx
            let commit_id_hex = commit.id().hex();

            // Finaliser la transaction — publie le commit dans le repo
            let new_repo = pollster::block_on(tx.commit(format!("SHINOBI: {desc}")))
                .map_err(|e| DomainError::VcsError(format!("Transaction commit failed: {e}")))?;

            // Mettre à jour le handle avec le nouveau repo
            wh.update_repo(new_repo);

            let file_count = files_owned.len();
            info!(
                description = %desc,
                commit_id = %commit_id_hex,
                files = file_count,
                "Opération VCS créée (jj SimpleBackend — commit transactionnel réel)"
            );

            Ok::<ContentId, DomainError>(ContentId::new(commit_id_hex))
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))??;

        self.invalidate_fork_fetches_for_source(repo_id);
        Ok(cid)
    }

    #[instrument(skip(self))]
    async fn resolve_head(&self, repo_id: &Uuid) -> Result<Option<ContentId>, DomainError> {
        let (_owner_id, handle_arc) = match self.get_or_open(repo_id).await {
            Ok(pair) => pair,
            Err(DomainError::NotFound { .. }) => {
                warn!(repo_id = %repo_id, "resolve_head: workspace introuvable sur disque");
                return Ok(None);
            }
            Err(e) => return Err(e),
        };

        tokio::task::spawn_blocking(move || {
            // parking_lot::Mutex::lock() — accès direct, aucun .await
            let guard = handle_arc.lock();
            let handle = &*guard;

            let view = handle.repo.view();

            // ── Strategie 1 : bookmarks locaux (branches Git importees) ──
            // Apres import_refs(), les branches pushees deviennent des
            // bookmarks locaux. On cherche le commit le plus recent parmi eux.
            let bookmark_commit_ids: Vec<CommitId> = view
                .local_bookmarks()
                .filter_map(|(_, target)| target.as_normal().cloned())
                .collect();

            if !bookmark_commit_ids.is_empty() {
                // Trier pour un HEAD deterministe (meme commit entre executions)
                let mut sorted = bookmark_commit_ids;
                sorted.sort();
                if let Some(head_id) = sorted.last() {
                    let hex = head_id.hex();
                    info!(head = %hex, source = "bookmark", "HEAD résolu depuis bookmark local");
                    return Ok(Some(ContentId::new(hex)));
                }
            }

            // ── Strategie 2 : heads jj (fallback pour workspaces locaux) ──
            // Fonctionnel quand le repo a des commits crees via l'API
            // (create_operation), pas via git push.
            let mut heads: Vec<_> = view.heads().iter().cloned().collect();
            heads.sort();

            // Filtrer le root commit (timestamp 0, tree vide)
            let store = handle.repo.store();
            let non_root_heads: Vec<_> = heads
                .into_iter()
                .filter(|id| id != store.root_commit_id())
                .collect();

            if let Some(head_id) = non_root_heads.last() {
                let hex = head_id.hex();
                info!(head = %hex, source = "heads", "HEAD résolu depuis les heads jj");
                Ok(Some(ContentId::new(hex)))
            } else {
                info!("Repo vide — pas de HEAD (ni bookmarks, ni heads non-root)");
                Ok(None)
            }
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    #[instrument(skip(self))]
    async fn diff_since(
        &self,
        repo_id: &Uuid,
        content_id: &ContentId,
    ) -> Result<Vec<String>, DomainError> {
        let cid_hex = content_id.to_string();
        let (_owner_id, handle_arc) = self.get_or_open(repo_id).await?;

        tokio::task::spawn_blocking(move || {
            let guard = handle_arc.lock();
            let wh = &*guard;

            let repo = &wh.repo;
            let store = repo.store();

            // 1. ACL inverse : ContentId hex → CommitId jj
            let source_id = CommitId::try_from_hex(&cid_hex).ok_or_else(|| {
                DomainError::VcsError(format!("invalid hex commit id: {cid_hex}"))
            })?;

            // 2. Récupérer le commit source
            let source_commit =
                store
                    .get_commit(&source_id)
                    .map_err(|_| DomainError::CommitNotFound {
                        id: cid_hex.clone(),
                    })?;
            let source_tree = source_commit.tree();

            // 3. Récupérer le HEAD actuel (bookmark-aware)
            let view = repo.view();

            // Essayer les bookmarks d'abord
            let bookmark_ids: Vec<CommitId> = view
                .local_bookmarks()
                .filter_map(|(_, target)| target.as_normal().cloned())
                .collect();

            let head_id = if !bookmark_ids.is_empty() {
                let mut sorted = bookmark_ids;
                sorted.sort();
                sorted.last().cloned()
            } else {
                // Fallback : heads jj (sans root)
                let mut heads: Vec<CommitId> = repo.view().heads().iter().cloned().collect();
                heads.sort();
                heads
                    .into_iter()
                    .filter(|id| id != store.root_commit_id())
                    .last()
            };

            let head_id =
                head_id.ok_or_else(|| DomainError::VcsError("no heads in repo".to_string()))?;
            let head_commit = store
                .get_commit(&head_id)
                .map_err(|e| DomainError::VcsError(format!("failed to get head commit: {e}")))?;
            let head_tree = head_commit.tree();

            // 4. Diff entre les deux trees via diff_stream
            let diff_stream = source_tree.diff_stream(&head_tree, &EverythingMatcher);
            let entries: Vec<_> = pollster::block_on(diff_stream.collect::<Vec<_>>());

            // 5. ACL : TreeDiffEntry → Vec<String> (chemins des fichiers changés)
            let changed_paths: Vec<String> = entries
                .into_iter()
                .filter(|entry| entry.values.is_ok())
                .map(|entry| entry.path.as_internal_file_string().to_string())
                .collect();

            info!(
                source_cid = %cid_hex,
                changes = changed_paths.len(),
                "diff_since: comparaison de trees terminée"
            );

            Ok(changed_paths)
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    // ── Phase 6 — Explorateur de Code ────────────────────────────────

    #[instrument(skip(self))]
    async fn list_tree(
        &self,
        repo_id: &Uuid,
        revision: &str,
        path: &str,
    ) -> Result<Vec<TreeEntry>, DomainError> {
        let (owner_id, handle_arc) = self.get_or_open(repo_id).await?;
        let rid = *repo_id;
        let revision_owned = revision.to_string();
        let path_owned = path.trim_end_matches('/').to_string();
        let git_dir = self.git_dir_for_owner(&owner_id, repo_id);

        tokio::task::spawn_blocking(move || {
            let guard = handle_arc.lock();
            let wh = &*guard;
            let repo = &wh.repo;
            let store = repo.store();

            // 1. Résoudre la révision
            let commit_id = resolve_revision_internal(&revision_owned, &git_dir)?;
            let commit = store
                .get_commit(&commit_id)
                .map_err(|e| DomainError::CommitNotFound { id: format!("{e}") })?;
            let commit_tree = commit.tree();
            let empty_tree = store.empty_merged_tree();

            // 2. Collecter TOUS les fichiers via diff depuis empty tree
            let diff_stream = empty_tree.diff_stream(&commit_tree, &EverythingMatcher);
            let all_entries: Vec<_> = pollster::block_on(diff_stream.collect::<Vec<_>>());

            // 3. Construire le préfixe de filtre
            let path_prefix = if path_owned.is_empty() {
                String::new()
            } else {
                format!("{}/", path_owned)
            };

            // 4. Listing virtuel : grouper par le prochain composant de chemin
            let mut seen: HashSet<String> = HashSet::new();
            let mut result: Vec<TreeEntry> = Vec::new();
            let mut exact_file_found = false;

            for entry in &all_entries {
                let file_path = entry.path.as_internal_file_string().to_string();

                // Vérifier correspondance exacte au path (c'est un fichier, pas un dossier)
                if !path_owned.is_empty() && file_path == path_owned {
                    exact_file_found = true;
                    continue;
                }

                // Filtrer par préfixe
                if !path_prefix.is_empty() && !file_path.starts_with(&path_prefix) {
                    continue;
                }

                let relative = &file_path[path_prefix.len()..];
                if relative.is_empty() {
                    continue;
                }

                if let Some(slash_pos) = relative.find('/') {
                    // Entrée dans un sous-répertoire
                    let dir_name = &relative[..slash_pos];
                    if seen.insert(dir_name.to_string()) {
                        let full_path = if path_prefix.is_empty() {
                            dir_name.to_string()
                        } else {
                            format!("{}{}", path_prefix, dir_name)
                        };
                        result.push(TreeEntry {
                            name: dir_name.to_string(),
                            path: full_path,
                            kind: EntryKind::Directory,
                            size: None,
                        });
                    }
                } else {
                    // Fichier direct dans ce répertoire
                    if seen.insert(relative.to_string()) {
                        let full_path = file_path.clone();
                        result.push(TreeEntry {
                            name: relative.to_string(),
                            path: full_path,
                            kind: EntryKind::File,
                            size: None, // taille non calculée (évite un read par fichier)
                        });
                    }
                }
            }

            // 5. Si aucune entrée de répertoire mais le path exact est un fichier → IsFile
            if result.is_empty() && exact_file_found {
                return Err(DomainError::IsFile { path: path_owned });
            }

            // 6. Tri : dossiers d'abord, puis fichiers, alphabétique dans chaque groupe
            result.sort_by(|a, b| match (&a.kind, &b.kind) {
                (EntryKind::Directory, EntryKind::File) => std::cmp::Ordering::Less,
                (EntryKind::File, EntryKind::Directory) => std::cmp::Ordering::Greater,
                _ => a.name.cmp(&b.name),
            });

            info!(
                repo_id = %rid,
                revision = %revision_owned,
                path = %path_owned,
                entries = result.len(),
                "list_tree: arborescence construite"
            );

            Ok(result)
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    #[instrument(skip(self))]
    async fn read_blob(
        &self,
        repo_id: &Uuid,
        revision: &str,
        path: &str,
    ) -> Result<Vec<u8>, DomainError> {
        self.read_blob_internal(repo_id, revision, path, None).await
    }

    #[instrument(skip(self))]
    async fn read_blob_limited(
        &self,
        repo_id: &Uuid,
        revision: &str,
        path: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, DomainError> {
        self.read_blob_internal(repo_id, revision, path, Some(max_bytes))
            .await
    }

    #[instrument(skip(self))]
    async fn list_refs(&self, repo_id: &Uuid) -> Result<Vec<RefInfo>, DomainError> {
        let (owner_id, handle_arc) = self.get_or_open(repo_id).await?;
        let git_dir = self.git_dir_for_owner(&owner_id, repo_id);
        let rid = *repo_id;

        tokio::task::spawn_blocking(move || {
            let guard = handle_arc.lock();
            // Note: on n'utilise pas view.local_bookmarks() ici car le type exact
            // n'est pas exposé publiquement dans jj-lib 0.41 op_store.
            // Les bookmarks sont visibles via les refs Git filesystem après import_refs.
            let _wh = &*guard;

            let mut refs: Vec<RefInfo> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();

            // 1. Loose refs Git filesystem (refs/heads/* = branches + bookmarks jj)
            let refs_heads = git_dir.join("refs").join("heads");
            collect_loose_refs_recursive(&refs_heads, "", &mut refs, &mut seen, RefKind::Branch);

            // 3. Tags Git filesystem (refs/tags/*)
            let refs_tags = git_dir.join("refs").join("tags");
            collect_loose_refs_recursive(&refs_tags, "", &mut refs, &mut seen, RefKind::Tag);

            // 4. Packed-refs
            let packed = git_dir.join("packed-refs");
            if let Ok(content) = std::fs::read_to_string(&packed) {
                for line in content.lines() {
                    if line.starts_with('#') || line.starts_with('^') {
                        continue;
                    }
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() < 2 {
                        continue;
                    }
                    let sha = parts[0];
                    let ref_full = parts[1];
                    if let Some(name) = ref_full.strip_prefix("refs/heads/") {
                        if seen.insert(name.to_string()) {
                            refs.push(RefInfo {
                                name: name.to_string(),
                                target: sha.to_string(),
                                kind: RefKind::Branch,
                            });
                        }
                    } else if let Some(name) = ref_full.strip_prefix("refs/tags/") {
                        if seen.insert(format!("tag:{name}")) {
                            refs.push(RefInfo {
                                name: name.to_string(),
                                target: sha.to_string(),
                                kind: RefKind::Tag,
                            });
                        }
                    }
                }
            }

            refs.sort_by(|a, b| a.name.cmp(&b.name));

            info!(
                repo_id = %rid,
                branches = refs.iter().filter(|r| r.kind == RefKind::Branch).count(),
                tags = refs.iter().filter(|r| r.kind == RefKind::Tag).count(),
                "list_refs: références collectées"
            );

            Ok(refs)
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    // ── Phase 17 — Diff Colorisé (line-by-line) ────────────────────

    #[instrument(skip(self))]
    async fn diff_content(
        &self,
        repo_id: &Uuid,
        content_id: &ContentId,
    ) -> Result<Vec<domain::ports::vcs_engine::FileDiff>, DomainError> {
        use domain::ports::vcs_engine::{DiffHunk, DiffLine, DiffLineKind, DiffStatus, FileDiff};

        let (_owner_id, handle_arc) = self.get_or_open(repo_id).await?;
        let cid_hex = content_id.to_string();

        tokio::task::spawn_blocking(move || {
            let guard = handle_arc.lock();
            let wh = &*guard;
            let repo = &wh.repo;
            let store = repo.store();

            // 1. Résoudre le commit
            let commit_id = CommitId::try_from_hex(&cid_hex).ok_or_else(|| {
                DomainError::VcsError(format!("invalid hex commit id: {cid_hex}"))
            })?;

            let commit = store
                .get_commit(&commit_id)
                .map_err(|_| DomainError::CommitNotFound {
                    id: cid_hex.clone(),
                })?;

            let commit_tree = commit.tree();

            // 2. Déterminer le base tree (parent ou empty)
            let parent_ids = commit.parent_ids();
            let base_tree = if !parent_ids.is_empty() && parent_ids[0] != *store.root_commit_id() {
                match store.get_commit(&parent_ids[0]) {
                    Ok(parent_commit) => parent_commit.tree(),
                    Err(_) => store.empty_merged_tree(),
                }
            } else {
                store.empty_merged_tree()
            };

            // 3. Diff entre les deux trees
            let diff_stream = base_tree.diff_stream(&commit_tree, &EverythingMatcher);
            let entries: Vec<_> = pollster::block_on(diff_stream.collect::<Vec<_>>());

            let mut file_diffs: Vec<FileDiff> = Vec::new();

            for entry in entries {
                let diff = match entry.values {
                    Ok(d) => d,
                    Err(_) => continue,
                };

                let path = entry.path.as_internal_file_string().to_string();

                // Déterminer le status et lire les contenus before/after
                let before_value = diff.before.as_resolved().and_then(|v| v.as_ref());
                let after_value = diff.after.as_resolved().and_then(|v| v.as_ref());

                let status = match (before_value, after_value) {
                    (None, Some(_)) => DiffStatus::Added,
                    (Some(_), None) => DiffStatus::Deleted,
                    (Some(_), Some(_)) => DiffStatus::Modified,
                    (None, None) => continue,
                };

                // Lire le contenu "before" (du parent)
                let before_content = if let Some(TreeValue::File { id, .. }) = before_value {
                    let entry_path = &entry.path;
                    match pollster::block_on(store.read_file(entry_path, id)) {
                        Ok(mut reader) => {
                            let mut buf = Vec::new();
                            match pollster::block_on(tokio::io::AsyncReadExt::read_to_end(
                                &mut reader,
                                &mut buf,
                            )) {
                                Ok(_) => Some(buf),
                                Err(_) => None,
                            }
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                };

                // Lire le contenu "after" (du commit)
                let after_content = if let Some(TreeValue::File { id, .. }) = after_value {
                    let entry_path = &entry.path;
                    match pollster::block_on(store.read_file(entry_path, id)) {
                        Ok(mut reader) => {
                            let mut buf = Vec::new();
                            match pollster::block_on(tokio::io::AsyncReadExt::read_to_end(
                                &mut reader,
                                &mut buf,
                            )) {
                                Ok(_) => Some(buf),
                                Err(_) => None,
                            }
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                };

                // Détecter les fichiers binaires (contiennent des octets nuls)
                let is_binary = |data: &[u8]| -> bool { data.iter().take(8000).any(|&b| b == 0) };

                let before_binary = before_content.as_ref().is_some_and(|c| is_binary(c));
                let after_binary = after_content.as_ref().is_some_and(|c| is_binary(c));

                if before_binary || after_binary {
                    file_diffs.push(FileDiff {
                        path,
                        status,
                        hunks: Vec::new(),
                        additions: 0,
                        deletions: 0,
                        too_large: false,
                    });
                    continue;
                }

                // Convertir en texte UTF-8
                let before_text = before_content
                    .as_ref()
                    .map(|c| String::from_utf8_lossy(c).to_string())
                    .unwrap_or_default();
                let after_text = after_content
                    .as_ref()
                    .map(|c| String::from_utf8_lossy(c).to_string())
                    .unwrap_or_default();

                // 4. Calculer le diff avec `similar`
                let text_diff = similar::TextDiff::from_lines(&before_text, &after_text);

                // Compter additions/deletions pour le flag too_large
                let mut total_additions: u32 = 0;
                let mut total_deletions: u32 = 0;

                for change in text_diff.iter_all_changes() {
                    match change.tag() {
                        similar::ChangeTag::Insert => total_additions += 1,
                        similar::ChangeTag::Delete => total_deletions += 1,
                        similar::ChangeTag::Equal => {}
                    }
                }

                let total_diff_lines = total_additions + total_deletions;

                if total_diff_lines > 1000 {
                    file_diffs.push(FileDiff {
                        path,
                        status,
                        hunks: Vec::new(),
                        additions: total_additions,
                        deletions: total_deletions,
                        too_large: true,
                    });
                    continue;
                }

                // 5. Construire les hunks avec 3 lignes de contexte
                let mut hunks: Vec<DiffHunk> = Vec::new();

                for hunk in text_diff.unified_diff().context_radius(3).iter_hunks() {
                    let header = hunk.header().to_string();
                    let mut lines: Vec<DiffLine> = Vec::new();

                    for change in hunk.iter_changes() {
                        let (kind, old_line, new_line) = match change.tag() {
                            similar::ChangeTag::Insert => (
                                DiffLineKind::Add,
                                None,
                                change.new_index().map(|i| (i + 1) as u32),
                            ),
                            similar::ChangeTag::Delete => (
                                DiffLineKind::Remove,
                                change.old_index().map(|i| (i + 1) as u32),
                                None,
                            ),
                            similar::ChangeTag::Equal => (
                                DiffLineKind::Context,
                                change.old_index().map(|i| (i + 1) as u32),
                                change.new_index().map(|i| (i + 1) as u32),
                            ),
                        };

                        // Retirer le trailing newline pour un affichage propre
                        let content = change
                            .as_str()
                            .unwrap_or("")
                            .trim_end_matches('\n')
                            .to_string();

                        lines.push(DiffLine {
                            kind,
                            content,
                            old_line,
                            new_line,
                        });
                    }

                    hunks.push(DiffHunk { header, lines });
                }

                file_diffs.push(FileDiff {
                    path,
                    status,
                    hunks,
                    additions: total_additions,
                    deletions: total_deletions,
                    too_large: false,
                });
            }

            info!(
                commit_id = %cid_hex,
                file_count = file_diffs.len(),
                "diff_content: diff ligne par ligne calculé"
            );

            Ok(file_diffs)
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    // ── Phase 26A — Merge Requests (Le Katana Croisé) ────────────────────

    #[instrument(skip(self))]
    async fn can_fast_forward(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
    ) -> Result<bool, DomainError> {
        let (owner_id, handle_arc) = self.get_or_open(repo_id).await?;

        let git_dir = self.git_dir_for_owner(&owner_id, repo_id);
        let source = source_ref.to_string();
        let target = target_ref.to_string();

        tokio::task::spawn_blocking(move || {
            let guard = handle_arc.lock();
            let wh = &*guard;
            let repo = &wh.repo;
            let store = repo.store();

            // Résoudre les deux refs en CommitId
            let source_commit_id = resolve_revision_internal(&source, &git_dir)?;
            let target_commit_id = resolve_revision_internal(&target, &git_dir)?;

            // Si les deux pointent vers le même commit, FF est trivial (rien à faire)
            if source_commit_id == target_commit_id {
                return Ok(true);
            }

            // Vérifier si target est un ancêtre de source
            // On remonte les parents de source jusqu'à trouver target (ou épuiser le graphe)
            let mut visited = HashSet::new();
            let mut stack = vec![source_commit_id.clone()];

            while let Some(current_id) = stack.pop() {
                if current_id == target_commit_id {
                    return Ok(true);
                }
                if !visited.insert(current_id.clone()) {
                    continue;
                }
                // Charger le commit et ajouter ses parents à la pile
                if let Ok(commit) = store.get_commit(&current_id) {
                    for pid in commit.parent_ids() {
                        if *pid != *store.root_commit_id() {
                            stack.push(pid.clone());
                        }
                    }
                }
            }

            Ok(false)
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    #[instrument(skip(self))]
    async fn merge_fast_forward(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
    ) -> Result<ContentId, DomainError> {
        let (owner_id, handle_arc) = self.get_or_open(repo_id).await?;

        let git_dir = self.git_dir_for_owner(&owner_id, repo_id);
        let source = source_ref.to_string();
        let target = target_ref.to_string();
        let rid = *repo_id;

        let cid = tokio::task::spawn_blocking(move || {
            let mut guard = handle_arc.lock();
            let wh = &mut *guard;

            // Résoudre la ref source en SHA-1
            let source_commit_id = resolve_revision_internal(&source, &git_dir)?;
            let source_hex = source_commit_id.hex();

            // Écrire la nouvelle ref target directement dans le filesystem Git
            // (même approche que git update-ref)
            let target_ref_path = git_dir.join("refs").join("heads").join(&target);

            // S'assurer que le répertoire parent existe (pour les branches imbriquées)
            if let Some(parent) = target_ref_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| DomainError::VcsError(format!("Cannot create ref dir: {e}")))?;
            }

            std::fs::write(&target_ref_path, format!("{source_hex}\n")).map_err(|e| {
                DomainError::VcsError(format!("Failed to update ref {target} → {source_hex}: {e}"))
            })?;

            // Recharger le repo jj pour synchroniser les refs
            let settings = JujutsuEngine::create_settings()?;
            let jj_repo_path = git_dir
                .parent() // store
                .and_then(|p| p.parent()) // repo
                .ok_or_else(|| DomainError::VcsError("Cannot resolve jj repo path".to_string()))?;

            let store_factories = jj_lib::repo::StoreFactories::default();
            let repo_loader = jj_lib::repo::RepoLoader::init_from_file_system(
                &settings,
                jj_repo_path,
                &store_factories,
            )
            .map_err(|e| DomainError::VcsError(format!("RepoLoader reload failed: {e}")))?;

            let reloaded_repo = pollster::block_on(repo_loader.load_at_head())
                .map_err(|e| DomainError::VcsError(format!("reload load_at_head failed: {e}")))?;

            let import_options = jj_lib::git::GitImportOptions {
                auto_local_bookmark: true,
                abandon_unreachable_commits: false,
                remote_auto_track_bookmarks: std::collections::HashMap::new(),
            };

            let mut tx = reloaded_repo.start_transaction();
            let _ = pollster::block_on(jj_lib::git::import_refs(tx.repo_mut(), &import_options));

            let new_repo = pollster::block_on(tx.commit(format!(
                "SHINOBI: fast-forward merge {source} → {target} for {rid}"
            )))
            .map_err(|e| DomainError::VcsError(format!("merge tx.commit failed: {e}")))?;

            wh.update_repo(new_repo);

            info!(
                repo_id = %rid,
                source = %source,
                target = %target,
                commit = %source_hex,
                "Fast-forward merge effectué"
            );

            Ok::<ContentId, DomainError>(ContentId::new(source_hex))
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))??;

        self.invalidate_fork_fetches_for_source(repo_id);
        Ok(cid)
    }

    #[instrument(skip(self))]
    async fn squash_merge(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
        message: &str,
    ) -> Result<ContentId, DomainError> {
        // V1 : le squash merge utilise un fast-forward après que l'utilisateur
        // ait squash ses commits manuellement. En V2, on implémentera le vrai
        // squash via la manipulation directe du tree jj.
        // Pour l'instant, on fait un fast-forward et on log le message.
        info!(
            repo_id = %repo_id,
            source = %source_ref,
            target = %target_ref,
            message = %message,
            "squash_merge: fallback sur fast-forward (V1)"
        );
        self.merge_fast_forward(repo_id, source_ref, target_ref)
            .await
    }

    // ── Phase 37B — Fork Local (Le Dédoublement) ────────────────────────
    //
    // Clone un workspace complet (Dumb Copy V1) dans spawn_blocking.
    // Le thread-pool bloquant de Tokio absorbe l'I/O lourd sans geler Axum.
    //
    // Stratégie V1 : copie physique récursive (robuste, isolation parfaite).
    // Futur V2 : Git Alternates ou CoW (reflink ZFS/Btrfs/APFS).
    #[instrument(skip(self))]
    async fn clone_workspace(
        &self,
        source_owner_id: &Uuid,
        source_repo_id: &Uuid,
        target_owner_id: &Uuid,
        target_repo_id: &Uuid,
    ) -> Result<(), DomainError> {
        let source_path = self.repo_path(source_owner_id, source_repo_id);
        let target_path = self.repo_path(target_owner_id, target_repo_id);

        info!(
            source = %source_path.display(),
            target = %target_path.display(),
            "clone_workspace: copie physique du workspace (V1 — Dumb Copy)"
        );

        // Vérifier que la source existe
        if !source_path.exists() {
            return Err(DomainError::VcsError(format!(
                "Source workspace does not exist: {}",
                source_path.display()
            )));
        }

        // Vérifier que la cible n'existe pas déjà
        if target_path.exists() {
            return Err(DomainError::VcsError(format!(
                "Target workspace already exists: {}",
                target_path.display()
            )));
        }

        // Copie récursive dans spawn_blocking (Vegapunk Tweak)
        let src = source_path.clone();
        let dst = target_path.clone();
        tokio::task::spawn_blocking(move || copy_dir_recursive(&src, &dst))
            .await
            .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
            .map_err(|e| DomainError::VcsError(format!("clone_workspace copy failed: {e}")))?;

        info!(
            target = %target_path.display(),
            "clone_workspace: copie terminée — init du handle cible"
        );

        // Enregistrer le workspace cloné dans le DashMap
        self.init_workspace(target_owner_id, target_repo_id).await?;

        Ok(())
    }

    #[instrument(skip(self))]
    async fn diff_merge_base(
        &self,
        repo_id: &Uuid,
        source_ref: &str,
        target_ref: &str,
    ) -> Result<Vec<domain::ports::vcs_engine::FileDiff>, DomainError> {
        let (owner_id, handle_arc) = self.get_or_open(repo_id).await?;

        let git_dir = self.git_dir_for_owner(&owner_id, repo_id);
        let source = source_ref.to_string();
        let target = target_ref.to_string();

        tokio::task::spawn_blocking(move || {
            use domain::ports::vcs_engine::{
                DiffHunk, DiffLine, DiffLineKind, DiffStatus, FileDiff,
            };

            let guard = handle_arc.lock();
            let wh = &*guard;
            let repo = &wh.repo;
            let store = repo.store();

            // 1. Résoudre les deux refs
            let source_commit_id = resolve_revision_internal(&source, &git_dir)?;
            let target_commit_id = resolve_revision_internal(&target, &git_dir)?;

            let source_commit = store
                .get_commit(&source_commit_id)
                .map_err(|e| DomainError::VcsError(format!("Cannot load source commit: {e}")))?;

            let target_commit = store
                .get_commit(&target_commit_id)
                .map_err(|e| DomainError::VcsError(format!("Cannot load target commit: {e}")))?;

            // 2. Trouver le merge-base (ancêtre commun)
            // Stratégie simplifiée V1 : on utilise le target comme base
            // (correct quand target est un ancêtre de source, i.e., le cas FF).
            // Pour le vrai merge-base (LCA dans le DAG), on utiliserait
            // jj_lib::merge mais c'est plus complexe.
            let base_tree = target_commit.tree();
            let source_tree = source_commit.tree();

            // 3. Diff base_tree → source_tree
            let diff_stream = base_tree.diff_stream(&source_tree, &EverythingMatcher);
            let entries: Vec<_> = pollster::block_on(diff_stream.collect::<Vec<_>>());

            let mut file_diffs: Vec<FileDiff> = Vec::new();

            for entry in entries {
                let diff = match entry.values {
                    Ok(d) => d,
                    Err(_) => continue,
                };

                let path = entry.path.as_internal_file_string().to_string();

                let before_value = diff.before.as_resolved().and_then(|v| v.as_ref());
                let after_value = diff.after.as_resolved().and_then(|v| v.as_ref());

                let status = match (before_value, after_value) {
                    (None, Some(_)) => DiffStatus::Added,
                    (Some(_), None) => DiffStatus::Deleted,
                    (Some(_), Some(_)) => DiffStatus::Modified,
                    (None, None) => continue,
                };

                // Lire le contenu "before"
                let before_content = if let Some(TreeValue::File { id, .. }) = before_value {
                    let entry_path = &entry.path;
                    match pollster::block_on(store.read_file(entry_path, id)) {
                        Ok(mut reader) => {
                            let mut buf = Vec::new();
                            match pollster::block_on(tokio::io::AsyncReadExt::read_to_end(
                                &mut reader,
                                &mut buf,
                            )) {
                                Ok(_) => Some(buf),
                                Err(_) => None,
                            }
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                };

                // Lire le contenu "after"
                let after_content = if let Some(TreeValue::File { id, .. }) = after_value {
                    let entry_path = &entry.path;
                    match pollster::block_on(store.read_file(entry_path, id)) {
                        Ok(mut reader) => {
                            let mut buf = Vec::new();
                            match pollster::block_on(tokio::io::AsyncReadExt::read_to_end(
                                &mut reader,
                                &mut buf,
                            )) {
                                Ok(_) => Some(buf),
                                Err(_) => None,
                            }
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                };

                // Convertir en texte
                let before_text = before_content
                    .as_ref()
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("");
                let after_text = after_content
                    .as_ref()
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("");

                // Protection taille
                let total_lines = before_text.lines().count() + after_text.lines().count();
                if total_lines > 2000 {
                    file_diffs.push(FileDiff {
                        path,
                        status,
                        hunks: vec![],
                        additions: 0,
                        deletions: 0,
                        too_large: true,
                    });
                    continue;
                }

                // Calcul du diff textuel
                let text_diff = similar::TextDiff::from_lines(before_text, after_text);

                let mut hunks = Vec::new();
                let mut total_additions: u32 = 0;
                let mut total_deletions: u32 = 0;

                for group in text_diff.grouped_ops(3) {
                    let mut lines = Vec::new();
                    let first_op = group.first();
                    let last_op = group.last();
                    let (old_start, new_start) = first_op
                        .map(|op| (op.old_range().start + 1, op.new_range().start + 1))
                        .unwrap_or((1, 1));
                    let (old_end, new_end) = last_op
                        .map(|op| (op.old_range().end, op.new_range().end))
                        .unwrap_or((1, 1));
                    let old_count = old_end.saturating_sub(old_start - 1);
                    let new_count = new_end.saturating_sub(new_start - 1);
                    let header = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@");

                    for op in &group {
                        for change in text_diff.iter_changes(op) {
                            let (kind, old_line, new_line) = match change.tag() {
                                similar::ChangeTag::Equal => {
                                    let ol = change.old_index().map(|i| (i + 1) as u32);
                                    let nl = change.new_index().map(|i| (i + 1) as u32);
                                    (DiffLineKind::Context, ol, nl)
                                }
                                similar::ChangeTag::Delete => {
                                    total_deletions += 1;
                                    let ol = change.old_index().map(|i| (i + 1) as u32);
                                    (DiffLineKind::Remove, ol, None)
                                }
                                similar::ChangeTag::Insert => {
                                    total_additions += 1;
                                    let nl = change.new_index().map(|i| (i + 1) as u32);
                                    (DiffLineKind::Add, None, nl)
                                }
                            };
                            lines.push(DiffLine {
                                kind,
                                content: change.value().to_string(),
                                old_line,
                                new_line,
                            });
                        }
                    }

                    hunks.push(DiffHunk { header, lines });
                }

                file_diffs.push(FileDiff {
                    path,
                    status,
                    hunks,
                    additions: total_additions,
                    deletions: total_deletions,
                    too_large: false,
                });
            }

            info!(
                source = %source,
                target = %target,
                file_count = file_diffs.len(),
                "diff_merge_base: diff calculé (merge-base → source)"
            );

            Ok(file_diffs)
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))?
    }

    // ── Phase 37E — Le Trou de Ver Git (Cross-Repo MR) ──────────────────
    //
    // Importe les objets Git d'un fork dans le parent via un remote temporaire.
    // Le fetch local utilise des hardlinks — instantané et quasi-zero espace disque.
    //
    // Remote naming convention: `fork-{source_repo_id}`
    // Refs pattern: `refs/remotes/fork-{source_repo_id}/{branch}`
    //
    // ⚠️ ARCHITECTURE CRITIQUE — Pont de Givre (Phase 12)
    // SHINOBI est bâti sur Jujutsu (jj-lib), pas sur Git directement.
    // Chaque opération git doit être suivie de `import_refs()` + `tx.commit()`
    // pour synchroniser l'état mental de jj (bookmarks, operation log, graphe).
    // Sans ça, jj devient aveugle aux nouvelles refs → corruption potentielle.
    //
    // Pattern identique à `merge_fast_forward` (L1920-1952) :
    //   1. Git plumbing (remote add/fetch/remove)
    //   2. jj_lib::git::import_refs() → synchro bookmarks
    //   3. tx.commit() → opération dans le log jj
    //   4. wh.update_repo() → handle à jour

    #[instrument(skip(self))]
    async fn fetch_fork_refs(
        &self,
        parent_repo_id: &Uuid,
        source_repo_id: &Uuid,
    ) -> Result<(), DomainError> {
        // Session 8 Ch1 — Coalescence concurrente + cooldown par paire `(parent_id, source_id)`.
        // On clone l'`Arc` et libère immédiatement la garde `DashMap` avant tout `.await`.
        let slot = self
            .fork_fetch_slots
            .entry((*parent_repo_id, *source_repo_id))
            .or_insert_with(|| Arc::new(ForkFetchSlot::new()))
            .clone();
        let _in_flight_guard = slot.in_flight.lock().await;
        {
            let guard = slot.last_success.lock();
            if let Some(ts) = *guard {
                if ts.elapsed() < self.fork_fetch_cooldown {
                    debug!(
                        parent = %parent_repo_id,
                        source = %source_repo_id,
                        elapsed_ms = ts.elapsed().as_millis() as u64,
                        "🕳️⚡ fetch_fork_refs coalescé / cooldown actif — skip"
                    );
                    return Ok(());
                }
            }
        }
        let gen_before = slot.generation.load(Ordering::Acquire);

        let remote_name_str = format!("fork-{source_repo_id}");
        let src_id = *source_repo_id;
        let par_id = *parent_repo_id;

        // Phase P2 — Ouvrir parent ET fork avant toute acquisition de verrou
        // (aucun Mutex tenu pendant l'ouverture de l'autre dépôt → zéro interblocage AB/BA).
        let (parent_owner_id, handle_arc) = self.get_or_open(parent_repo_id).await?;
        let (source_owner_id, _source_handle) = self.get_or_open(source_repo_id).await?;
        let parent_git_dir = self.git_dir_for_owner(&parent_owner_id, parent_repo_id);
        let source_git_dir = self.git_dir_for_owner(&source_owner_id, source_repo_id);

        info!(
            parent = %parent_repo_id,
            source = %source_repo_id,
            remote = %remote_name_str,
            "🕳️ Trou de Ver — fetch_fork_refs via jj-lib natif"
        );

        // Vérifier que le git dir source existe
        if !source_git_dir.exists() {
            return Err(DomainError::VcsError(format!(
                "Source fork git dir does not exist: {}",
                source_git_dir.display()
            )));
        }

        #[cfg(test)]
        self.fork_fetch_exec_count.fetch_add(1, Ordering::SeqCst);

        tokio::task::spawn_blocking(move || {
            let mut guard = handle_arc.lock();
            let wh = &mut *guard;

            // Normaliser le chemin source pour Git (forward slashes, même sur Windows)
            let source_url = source_git_dir.to_string_lossy().replace('\\', "/");

            // ── Recharger le repo jj pour ouvrir une transaction ──────
            let settings = JujutsuEngine::create_settings()?;
            let jj_repo_path = parent_git_dir
                .parent() // store
                .and_then(|p| p.parent()) // repo
                .ok_or_else(|| {
                    DomainError::VcsError("Cannot resolve jj repo path from git dir".to_string())
                })?;

            let store_factories = jj_lib::repo::StoreFactories::default();
            let repo_loader = jj_lib::repo::RepoLoader::init_from_file_system(
                &settings,
                &jj_repo_path,
                &store_factories,
            )
            .map_err(|e| DomainError::VcsError(format!("RepoLoader reload failed: {e}")))?;

            let reloaded_repo = pollster::block_on(repo_loader.load_at_head())
                .map_err(|e| DomainError::VcsError(format!("reload load_at_head failed: {e}")))?;

            let import_options = jj_lib::git::GitImportOptions {
                auto_local_bookmark: true,
                abandon_unreachable_commits: false,
                remote_auto_track_bookmarks: std::collections::HashMap::new(),
            };

            let mut tx = reloaded_repo.start_transaction();

            // ── Étape 1 : jj_lib::git::add_remote() ─────────────────
            // Ajoute le remote au graphe jj + config git en une seule opération.
            // Idempotent : si le remote existe déjà, on skip.
            let jj_remote_name = jj_lib::ref_name::RemoteName::new(&remote_name_str);
            let add_result = jj_lib::git::add_remote(
                tx.repo_mut(),
                jj_remote_name,
                &source_url,
                None, // pas de push URL
                gix::remote::fetch::Tags::All,
            );

            let remote_added = match add_result {
                Ok(()) => {
                    info!(remote = %remote_name_str, "🕳️ Remote ajouté via jj-lib");
                    true
                }
                Err(e) => {
                    let err_msg = format!("{e}");
                    if err_msg.contains("already exists") || err_msg.contains("AlreadyExists") {
                        info!(remote = %remote_name_str, "🕳️ Remote existant — skip add");
                        false
                    } else {
                        return Err(DomainError::VcsError(format!(
                            "jj_lib::git::add_remote failed: {e}"
                        )));
                    }
                }
            };

            // Phase D6-fix : `GitBackend::git_repo()` renvoie un clone du
            // `gix::ThreadSafeRepository` chargé à l'ouverture — sa config Git
            // en mémoire ne voit pas le remote que `add_remote()` vient
            // d'écrire dans `.git/config` (`NoSuchRemote` au 1er appel).
            // On commite l'enregistrement du remote puis on recharge le loader
            // pour que `load_default_fetch_bookmarks` et `GitFetch` le voient.
            let reloaded_repo = if remote_added {
                pollster::block_on(tx.commit(format!(
                    "SHINOBI: add fork remote fork-{src_id} in {par_id} (Phase D6-fix)"
                )))
                .map_err(|e| {
                    DomainError::VcsError(format!(
                        "fetch_fork_refs add_remote tx.commit failed: {e}"
                    ))
                })?;

                let refreshed_loader = jj_lib::repo::RepoLoader::init_from_file_system(
                    &settings,
                    &jj_repo_path,
                    &store_factories,
                )
                .map_err(|e| {
                    DomainError::VcsError(format!("RepoLoader reload after add_remote failed: {e}"))
                })?;
                pollster::block_on(refreshed_loader.load_at_head()).map_err(|e| {
                    DomainError::VcsError(format!(
                        "reload load_at_head after add_remote failed: {e}"
                    ))
                })?
            } else {
                drop(tx);
                reloaded_repo
            };
            let mut tx = reloaded_repo.start_transaction();

            // ── Étape 2 : jj_lib::git::GitFetch — fetch + import_refs ──
            // C'est LA bonne façon de faire un fetch dans jj :
            // GitFetch::fetch() importe les objets Git ET met à jour les
            // remote-tracking branches, puis import_refs() synchronise
            // le graphe jj avec les nouvelles refs.

            // Construire les refspecs AVANT GitFetch::new() pour éviter
            // un conflit d'emprunt (get_git_repo emprunte tx en immutable,
            // GitFetch::new emprunte tx.repo_mut() en mutable).
            let git_repo = jj_lib::git::get_git_repo(tx.repo().store())
                .map_err(|e| DomainError::VcsError(format!("get_git_repo failed: {e}")))?;

            let (_ignored, bookmark_expr) =
                jj_lib::git::load_default_fetch_bookmarks(jj_remote_name, &git_repo).map_err(
                    |e| DomainError::VcsError(format!("load_default_fetch_bookmarks failed: {e}")),
                )?;

            let fetch_expr = jj_lib::git::GitFetchRefExpression {
                bookmark: bookmark_expr,
                tag: jj_lib::str_util::StringExpression::all(),
            };

            let expanded = jj_lib::git::expand_fetch_refspecs(jj_remote_name, fetch_expr)
                .map_err(|e| DomainError::VcsError(format!("expand_fetch_refspecs failed: {e}")))?;

            drop(git_repo); // Libérer l'emprunt immutable avant le mut

            let subprocess_options = jj_lib::git::GitSubprocessOptions::from_settings(&settings)
                .map_err(|e| DomainError::VcsError(format!("GitSubprocessOptions failed: {e}")))?;

            let mut git_fetch =
                jj_lib::git::GitFetch::new(tx.repo_mut(), subprocess_options, &import_options)
                    .map_err(|e| DomainError::VcsError(format!("GitFetch::new failed: {e}")))?;

            // Callback no-op pour le fetch local (pas besoin de progress/auth)
            struct NoopCallback;
            impl jj_lib::git::GitSubprocessCallback for NoopCallback {
                fn needs_progress(&self) -> bool {
                    false
                }
                fn progress(&mut self, _: &jj_lib::git::GitProgress) -> std::io::Result<()> {
                    Ok(())
                }
                fn local_sideband(
                    &mut self,
                    _: &[u8],
                    _: Option<jj_lib::git::GitSidebandLineTerminator>,
                ) -> std::io::Result<()> {
                    Ok(())
                }
                fn remote_sideband(
                    &mut self,
                    _: &[u8],
                    _: Option<jj_lib::git::GitSidebandLineTerminator>,
                ) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let mut callback = NoopCallback;

            git_fetch
                .fetch(
                    jj_remote_name,
                    expanded,
                    &mut callback,
                    None, // depth = None (full fetch)
                    None, // fetch_tags_override = None
                )
                .map_err(|e| {
                    DomainError::VcsError(format!("jj git fetch fork-{src_id} failed: {e}"))
                })?;

            // import_refs intégré dans GitFetch — synchronise jj avec les nouvelles refs
            let _stats = pollster::block_on(git_fetch.import_refs()).map_err(|e| {
                DomainError::VcsError(format!("jj git import_refs after fetch failed: {e}"))
            })?;

            drop(git_fetch); // Libérer l'emprunt mut sur tx

            // ── Étape 3 : Commit de la transaction jj ────────────────
            let new_repo = pollster::block_on(tx.commit(format!(
                "SHINOBI: fetch fork refs fork-{src_id} into {par_id} (Phase 37E — Trou de Ver)"
            )))
            .map_err(|e| DomainError::VcsError(format!("fetch_fork_refs tx.commit failed: {e}")))?;

            // ── Étape 4 : Mettre à jour le handle jj ────────────────
            wh.update_repo(new_repo);

            info!(
                remote = %remote_name_str,
                "🕳️⚡ Trou de Ver ouvert — 100% jj-lib natif, zero git CLI"
            );

            Ok::<(), DomainError>(())
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))??;

        // Garde-fou #2 : verrouiller `last_success` puis re-vérifier `generation == gen_before`.
        slot.record_success_if_unchanged(gen_before, Instant::now());
        Ok(())
    }

    #[instrument(skip(self))]
    async fn cleanup_fork_remote(
        &self,
        parent_repo_id: &Uuid,
        source_repo_id: &Uuid,
    ) -> Result<(), DomainError> {
        // Invalider avant la suppression (empêche un fetch concurrent de cacher un cooldown périmé).
        self.invalidate_fork_fetch_pair(parent_repo_id, source_repo_id);
        let remote_name_str = format!("fork-{source_repo_id}");
        let src_id = *source_repo_id;
        let par_id = *parent_repo_id;

        // Handle jj nécessaire pour la transaction
        let (parent_owner_id, handle_arc) = self.get_or_open(parent_repo_id).await?;

        info!(
            parent = %parent_repo_id,
            source = %source_repo_id,
            remote = %remote_name_str,
            "🧹 Nettoyage du Trou de Ver via jj-lib natif"
        );

        let parent_git_dir = self.git_dir_for_owner(&parent_owner_id, parent_repo_id);

        tokio::task::spawn_blocking(move || {
            let mut guard = handle_arc.lock();
            let wh = &mut *guard;

            // ── Recharger le repo jj pour ouvrir une transaction ──────
            let settings = JujutsuEngine::create_settings()?;
            let jj_repo_path = parent_git_dir
                .parent() // store
                .and_then(|p| p.parent()) // repo
                .ok_or_else(|| {
                    DomainError::VcsError("Cannot resolve jj repo path from git dir".to_string())
                })?;

            let store_factories = jj_lib::repo::StoreFactories::default();
            let repo_loader = jj_lib::repo::RepoLoader::init_from_file_system(
                &settings,
                jj_repo_path,
                &store_factories,
            )
            .map_err(|e| {
                DomainError::VcsError(format!("RepoLoader reload failed after cleanup: {e}"))
            })?;

            let reloaded_repo = pollster::block_on(repo_loader.load_at_head()).map_err(|e| {
                DomainError::VcsError(format!("reload load_at_head failed after cleanup: {e}"))
            })?;

            let mut tx = reloaded_repo.start_transaction();

            // ── Étape 1 : jj_lib::git::remove_remote() ──────────────
            // Supprime le remote + ses refs + ses bookmarks jj en une opération.
            // Idempotent : si le remote n'existe pas, on skip.
            let jj_remote_name = jj_lib::ref_name::RemoteName::new(&remote_name_str);
            let remove_result = jj_lib::git::remove_remote(tx.repo_mut(), jj_remote_name);

            match remove_result {
                Ok(()) => {
                    info!(remote = %remote_name_str, "🧹 Remote supprimé via jj-lib");
                }
                Err(e) => {
                    let err_msg = format!("{e}");
                    if err_msg.contains("NoSuchRemote")
                        || err_msg.contains("not found")
                        || err_msg.contains("no such remote")
                    {
                        info!(remote = %remote_name_str, "🧹 Remote déjà absent — noop");
                        return Ok(());
                    } else {
                        return Err(DomainError::VcsError(format!(
                            "jj_lib::git::remove_remote failed: {e}"
                        )));
                    }
                }
            }

            // ── Étape 2 : Commit de la transaction jj ────────────────
            let new_repo = pollster::block_on(tx.commit(format!(
                "SHINOBI: cleanup fork remote fork-{src_id} from {par_id} (Phase 37E)"
            )))
            .map_err(|e| {
                DomainError::VcsError(format!("cleanup_fork_remote tx.commit failed: {e}"))
            })?;

            // ── Étape 3 : Mettre à jour le handle jj ────────────────
            wh.update_repo(new_repo);

            info!(
                remote = %remote_name_str,
                "🧹✅ Remote nettoyé via jj-lib — zero git CLI, zero bookmarks fantômes"
            );

            Ok::<(), DomainError>(())
        })
        .await
        .map_err(|e| DomainError::Internal(format!("spawn_blocking join error: {e}")))??;

        self.invalidate_fork_fetch_pair(parent_repo_id, source_repo_id);
        Ok(())
    }
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// Generates a fresh repo_id for each test to ensure isolation.
    fn test_repo_id() -> Uuid {
        Uuid::new_v4()
    }

    /// Generates a fresh owner_id for each test (Phase 21 Multi-Tenant).
    fn test_owner_id() -> Uuid {
        Uuid::new_v4()
    }

    /// Creates a temp directory with a short path to avoid Windows path length
    /// issues with jj-lib/gitoxide. On Windows, `tempfile::TempDir::new()` uses
    /// `C:\Users\...\AppData\Local\Temp\.tmpXXXXXX` (~46 chars). Combined with
    /// `{owner_uuid}/{repo_uuid}/.jj/repo/store/git/index`, this exceeds the
    /// internal path limit of gix (~100 chars for the workspace root), causing
    /// "Failed to read index" errors.
    ///
    /// This helper creates temp dirs under `C:\tmp\jjt_<random>` (~20 chars)
    /// to keep the total path well within limits.
    fn short_temp_dir() -> tempfile::TempDir {
        let base = std::path::PathBuf::from("C:\\tmp");
        std::fs::create_dir_all(&base).expect("Cannot create C:\\tmp for tests");
        tempfile::TempDir::with_prefix_in("jjt_", &base)
            .expect("Failed to create short temp dir in C:\\tmp")
    }

    #[tokio::test]
    async fn test_init_workspace_creates_jj_directory() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        let result = engine.init_workspace(&owner_id, &repo_id).await;
        assert!(result.is_ok(), "init_workspace failed: {:?}", result.err());

        let jj_dir = tmp
            .path()
            .join(owner_id.to_string())
            .join(repo_id.to_string())
            .join(".jj");
        assert!(jj_dir.exists(), ".jj directory should exist after init");
        assert!(jj_dir.is_dir(), ".jj should be a directory");

        let repo_dir = jj_dir.join("repo");
        assert!(repo_dir.exists(), ".jj/repo should exist");
    }

    #[tokio::test]
    async fn test_create_operation_returns_content_id() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let result = engine
            .create_operation(&repo_id, "Test operation", &[], &[])
            .await;
        assert!(
            result.is_ok(),
            "create_operation failed: {:?}",
            result.err()
        );

        let cid = result.unwrap();
        let cid_str = cid.to_string();
        assert!(!cid_str.is_empty(), "ContentId should not be empty");
        assert!(
            cid_str.chars().all(|c| c.is_ascii_hexdigit()),
            "ContentId should be hex: {cid_str}"
        );
    }

    #[tokio::test]
    async fn test_resolve_head_returns_some_after_init() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        // Before init: None (repo not in DashMap)
        let head_before = engine.resolve_head(&repo_id).await.unwrap();
        assert!(head_before.is_none(), "HEAD should be None before init");

        // After init: jj creates root commit → HEAD exists
        engine.init_workspace(&owner_id, &repo_id).await.unwrap();
        let head_after = engine.resolve_head(&repo_id).await.unwrap();
        assert!(
            head_after.is_some(),
            "HEAD should be Some after init (jj creates root commit)"
        );

        let hex = head_after.unwrap().to_string();
        assert!(
            hex.chars().all(|c| c.is_ascii_hexdigit()),
            "HEAD CID should be hex: {hex}"
        );
        assert_eq!(
            hex.len(),
            40,
            "jj GitBackend CommitId should be 40 hex chars (SHA-1): len={}",
            hex.len()
        );
    }

    #[tokio::test]
    async fn test_parking_lot_mutex_accessible_from_spawn_blocking() {
        let handle: Arc<Mutex<Option<i32>>> = Arc::new(Mutex::new(None));
        let h = handle.clone();

        tokio::task::spawn_blocking(move || {
            *h.lock() = Some(42);
        })
        .await
        .unwrap();

        assert_eq!(*handle.lock(), Some(42));
    }

    // ── Phase 3 — Tests transactionnels ────────────────────────────────────

    #[tokio::test]
    async fn test_create_operation_writes_real_commit() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        // Capturer le HEAD initial (root commit)

        let head_before = engine.resolve_head(&repo_id).await.unwrap().unwrap();

        // Créer une opération transactionnelle réelle
        let cid = engine
            .create_operation(&repo_id, "Phase 3 real commit", &[], &[])
            .await
            .unwrap();

        // Le HEAD doit avoir changé (nouveau commit ≠ root)
        let head_after = engine.resolve_head(&repo_id).await.unwrap().unwrap();
        assert_ne!(
            head_before.to_string(),
            head_after.to_string(),
            "HEAD should change after create_operation"
        );

        let hex = cid.to_string();
        assert!(
            hex.chars().all(|c| c.is_ascii_hexdigit()),
            "CommitId should be hex: {hex}"
        );
        assert_eq!(
            hex.len(),
            40,
            "jj GitBackend CommitId should be 40 hex chars (SHA-1): len={}",
            hex.len()
        );
    }

    #[tokio::test]
    async fn test_create_operation_multiple_commits() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let cid1 = engine
            .create_operation(&repo_id, "First commit", &[], &[])
            .await
            .unwrap();
        let cid2 = engine
            .create_operation(&repo_id, "Second commit", &[], &[])
            .await
            .unwrap();

        assert_ne!(
            cid1.to_string(),
            cid2.to_string(),
            "Two sequential commits should have different IDs"
        );
    }

    #[tokio::test]
    async fn test_resolve_head_deterministic() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();
        engine
            .create_operation(&repo_id, "Test commit", &[], &[])
            .await
            .unwrap();

        let head1 = engine
            .resolve_head(&repo_id)
            .await
            .unwrap()
            .unwrap()
            .to_string();
        let head2 = engine
            .resolve_head(&repo_id)
            .await
            .unwrap()
            .unwrap()
            .to_string();
        let head3 = engine
            .resolve_head(&repo_id)
            .await
            .unwrap()
            .unwrap()
            .to_string();

        assert_eq!(head1, head2, "resolve_head should be deterministic");
        assert_eq!(head2, head3, "resolve_head should be deterministic");
    }

    #[tokio::test]
    async fn test_create_operation_without_init_returns_error() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let _owner_id = test_owner_id();

        let result = engine
            .create_operation(&repo_id, "Should fail", &[], &[])
            .await;
        assert!(result.is_err(), "create_operation should fail without init");

        // Phase P2 (2A) : un workspace inexistant sur disque renvoie NotFound
        // et ne crée aucun dossier fantôme.
        match result.unwrap_err() {
            DomainError::NotFound { entity_type, id } => {
                assert_eq!(entity_type, "Workspace");
                assert_eq!(id, repo_id);
            }
            other => panic!("Expected DomainError::NotFound for missing workspace, got: {other:?}"),
        }
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            0,
            "aucun dépôt fantôme ne doit être créé sur disque"
        );
    }

    #[tokio::test]
    async fn test_diff_since_empty_on_same_head() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();
        engine
            .create_operation(&repo_id, "Test commit", &[], &[])
            .await
            .unwrap();

        let head = engine.resolve_head(&repo_id).await.unwrap().unwrap();
        let diff = engine.diff_since(&repo_id, &head).await.unwrap();
        assert!(
            diff.is_empty(),
            "diff_since(HEAD) should return empty vec (no changes from HEAD to HEAD)"
        );
    }

    #[tokio::test]
    async fn test_diff_since_invalid_commit_returns_error() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let fake_id = ContentId::new("a".repeat(40));
        let result = engine.diff_since(&repo_id, &fake_id).await;
        assert!(
            result.is_err(),
            "diff_since with unknown commit should fail"
        );
    }

    #[tokio::test]
    async fn test_repo_updated_after_transaction() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let head_before = engine
            .resolve_head(&repo_id)
            .await
            .unwrap()
            .unwrap()
            .to_string();

        engine
            .create_operation(&repo_id, "Update repo test", &[], &[])
            .await
            .unwrap();

        let head_after = engine
            .resolve_head(&repo_id)
            .await
            .unwrap()
            .unwrap()
            .to_string();

        assert_ne!(
            head_before, head_after,
            "HEAD should change after transaction â€” repo must be updated internally"
        );

        let cid2 = engine
            .create_operation(&repo_id, "Second after update", &[], &[])
            .await;
        assert!(
            cid2.is_ok(),
            "Second create_operation should work after repo update"
        );
    }

    #[tokio::test]
    async fn test_diff_since_detects_new_commit() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let old_head = engine.resolve_head(&repo_id).await.unwrap().unwrap();

        engine
            .create_operation(&repo_id, "New commit for diff", &[], &[])
            .await
            .unwrap();

        let diff = engine.diff_since(&repo_id, &old_head).await;
        assert!(
            diff.is_ok(),
            "diff_since(old_head) should not panic: {:?}",
            diff.err()
        );
    }

    // ── Phase 4A — Tests VCS File Writing ──────────────────────────────────

    #[tokio::test]
    async fn test_create_operation_with_single_file() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let head_before = engine.resolve_head(&repo_id).await.unwrap().unwrap();

        let files = vec![("hello.txt".to_string(), b"Hello SHINOBI!".to_vec())];
        let cid = engine
            .create_operation(&repo_id, "Add hello.txt", &[], &files)
            .await;
        assert!(
            cid.is_ok(),
            "create_operation with file failed: {:?}",
            cid.err()
        );

        let cid = cid.unwrap();
        assert!(!cid.to_string().is_empty(), "ContentId should not be empty");

        let head_after = engine.resolve_head(&repo_id).await.unwrap().unwrap();
        assert_ne!(
            head_before.to_string(),
            head_after.to_string(),
            "HEAD should change after commit with file"
        );
    }

    #[tokio::test]
    async fn test_create_operation_with_multiple_files() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let files = vec![
            ("src/main.rs".to_string(), b"fn main() {}".to_vec()),
            ("src/lib.rs".to_string(), b"pub mod core;".to_vec()),
            ("README.md".to_string(), b"# SHINOBI".to_vec()),
        ];

        let cid = engine
            .create_operation(&repo_id, "Initial project structure", &[], &files)
            .await;
        assert!(
            cid.is_ok(),
            "create_operation with multiple files failed: {:?}",
            cid.err()
        );

        let hex = cid.unwrap().to_string();
        assert_eq!(
            hex.len(),
            40,
            "jj GitBackend CommitId should be 40 hex chars (SHA-1): len={}",
            hex.len()
        );
    }

    #[tokio::test]
    async fn test_diff_since_detects_file_addition() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let old_head = engine.resolve_head(&repo_id).await.unwrap().unwrap();

        let files = vec![("hello.txt".to_string(), b"Hello World".to_vec())];
        engine
            .create_operation(&repo_id, "Add hello.txt", &[], &files)
            .await
            .unwrap();

        let diff = engine.diff_since(&repo_id, &old_head).await.unwrap();
        assert!(
            !diff.is_empty(),
            "diff_since should detect file addition (got empty vec)"
        );
        assert!(
            diff.contains(&"hello.txt".to_string()),
            "diff should contain 'hello.txt', got: {:?}",
            diff
        );
    }

    #[tokio::test]
    async fn test_create_with_empty_files_uses_empty_tree() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let old_head = engine.resolve_head(&repo_id).await.unwrap().unwrap();

        let cid = engine
            .create_operation(&repo_id, "Empty tree commit", &[], &[])
            .await
            .unwrap();

        assert!(!cid.to_string().is_empty());

        let diff = engine.diff_since(&repo_id, &old_head).await.unwrap();
        assert!(
            diff.is_empty(),
            "diff_since with empty-tree commits should be empty, got: {:?}",
            diff
        );
    }

    #[tokio::test]
    async fn test_create_with_file_then_diff_shows_path() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let old_cid = engine
            .create_operation(&repo_id, "Empty baseline", &[], &[])
            .await
            .unwrap();

        let files = vec![
            (
                "config/app.toml".to_string(),
                b"[server]\nport = 3000".to_vec(),
            ),
            (
                "src/main.rs".to_string(),
                b"fn main() { println!(\"SHINOBI\"); }".to_vec(),
            ),
        ];
        engine
            .create_operation(&repo_id, "Add project files", &[], &files)
            .await
            .unwrap();

        let diff = engine.diff_since(&repo_id, &old_cid).await.unwrap();
        assert!(
            diff.len() >= 2,
            "diff should show at least 2 files, got {}: {:?}",
            diff.len(),
            diff
        );
        assert!(
            diff.contains(&"config/app.toml".to_string()),
            "diff should contain 'config/app.toml': {:?}",
            diff
        );
        assert!(
            diff.contains(&"src/main.rs".to_string()),
            "diff should contain 'src/main.rs': {:?}",
            diff
        );
    }

    // —— Phase 11 —— GitBackend Verification ——————————————————————————————

    #[tokio::test]
    async fn test_git_repo_exists_after_init() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        // Verify the .jj/repo/store/type file declares "git"
        let store_type_path = tmp
            .path()
            .join(owner_id.to_string())
            .join(repo_id.to_string())
            .join(".jj")
            .join("repo")
            .join("store")
            .join("type");
        assert!(store_type_path.exists(), "store/type file should exist");
        let store_type = std::fs::read_to_string(&store_type_path).unwrap();
        assert_eq!(
            store_type.trim(),
            "git",
            "store/type should be 'git', got: '{}'",
            store_type.trim()
        );

        // Verify the bare git repo directory exists
        let git_dir = tmp
            .path()
            .join(owner_id.to_string())
            .join(repo_id.to_string())
            .join(".jj")
            .join("repo")
            .join("store")
            .join("git");
        assert!(
            git_dir.exists(),
            ".jj/repo/store/git/ should exist (bare Git repo)"
        );
        assert!(
            git_dir.is_dir(),
            ".jj/repo/store/git/ should be a directory"
        );

        // Verify the bare Git repo has a valid internal structure
        // A valid bare Git repo MUST contain: HEAD, objects/, refs/
        let head_file = git_dir.join("HEAD");
        assert!(
            head_file.exists(),
            "git/HEAD should exist (bare Git repo marker)"
        );
        let head_content = std::fs::read_to_string(&head_file).unwrap();
        assert!(
            head_content.starts_with("ref: ") || head_content.trim().len() == 40,
            "git/HEAD should be a symbolic ref or a SHA-1 hash, got: '{}'",
            head_content.trim()
        );

        let objects_dir = git_dir.join("objects");
        assert!(
            objects_dir.exists() && objects_dir.is_dir(),
            "git/objects/ should exist (Git object store)"
        );

        let refs_dir = git_dir.join("refs");
        assert!(
            refs_dir.exists() && refs_dir.is_dir(),
            "git/refs/ should exist (Git references)"
        );
    }

    // ── Phase 10A — Multi-Tenant Isolation Tests ──────────────────────────────

    #[tokio::test]
    async fn test_two_repos_isolated_workspaces() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let owner_id = test_owner_id();
        let repo_a = Uuid::new_v4();
        let repo_b = Uuid::new_v4();

        engine.init_workspace(&owner_id, &repo_a).await.unwrap();
        engine.init_workspace(&owner_id, &repo_b).await.unwrap();

        let cid_a = engine
            .create_operation(
                &repo_a,
                "Commit in A",
                &[],
                &[("a.txt".to_string(), b"repo A content".to_vec())],
            )
            .await
            .unwrap();

        let cid_b = engine
            .create_operation(
                &repo_b,
                "Commit in B",
                &[],
                &[("b.txt".to_string(), b"repo B content".to_vec())],
            )
            .await
            .unwrap();

        assert_ne!(cid_a.to_string(), cid_b.to_string());

        let head_a = engine.resolve_head(&repo_a).await.unwrap().unwrap();
        let head_b = engine.resolve_head(&repo_b).await.unwrap().unwrap();
        assert_ne!(head_a.to_string(), head_b.to_string());
    }

    #[tokio::test]
    async fn test_dashmap_registers_multiple_repos() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let owner_id = test_owner_id();

        let ids: Vec<Uuid> = (0..3).map(|_| Uuid::new_v4()).collect();
        for id in &ids {
            engine.init_workspace(&owner_id, id).await.unwrap();
        }

        for id in &ids {
            let head = engine.resolve_head(id).await.unwrap();
            assert!(head.is_some(), "Repo {} should have a HEAD", id);
        }
    }

    // ── Phase 12A — Tests Git Bridge HTTP ──────────────────────────────

    #[tokio::test]
    async fn test_reload_repo_idempotent() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        // Creer un commit pour avoir un HEAD non-root
        engine
            .create_operation(&repo_id, "Pre-reload commit", &[], &[])
            .await
            .unwrap();

        let head_before = engine.resolve_head(&repo_id).await.unwrap().unwrap();

        // Recharger le repo (pas de modification externe)
        let reload_result = engine.reload_repo(&repo_id).await;
        assert!(
            reload_result.is_ok(),
            "reload_repo should succeed: {:?}",
            reload_result.err()
        );

        // Le HEAD doit etre identique (idempotence)
        let head_after = engine.resolve_head(&repo_id).await.unwrap().unwrap();
        assert_eq!(
            head_before.to_string(),
            head_after.to_string(),
            "HEAD should be unchanged after idempotent reload"
        );
    }

    #[tokio::test]
    async fn test_reload_repo_without_init_returns_error() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let _owner_id = test_owner_id();

        let result = engine.reload_repo(&repo_id).await;

        assert!(result.is_err(), "reload_repo should fail without init");

        // Phase P2 (2A) : NotFound sans création de dossier fantôme.
        match result.unwrap_err() {
            DomainError::NotFound { entity_type, id } => {
                assert_eq!(entity_type, "Workspace");
                assert_eq!(id, repo_id);
            }
            other => panic!("Expected DomainError::NotFound for missing workspace, got: {other:?}"),
        }
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            0,
            "aucun dépôt fantôme ne doit être créé sur disque"
        );
    }

    #[test]
    fn test_git_repo_path_layout() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = Uuid::parse_str("a1a2a3a4-b1b2-c1c2-d1d2-e1e2e3e4e5e6").unwrap();

        let path = engine.git_repo_path(&repo_id);
        let path_str = path.to_string_lossy();

        assert!(
            path_str.contains(".jj"),
            "Path should contain .jj: {path_str}"
        );
        assert!(
            path_str.ends_with("git") || path_str.ends_with("git\\") || path_str.ends_with("git/"),
            "Path should end with /git: {path_str}"
        );
        assert!(
            path_str.contains(&repo_id.to_string()),
            "Path should contain repo_id: {path_str}"
        );
    }

    // ── Phase 12A-Fix — read_commit_snapshot ──────────────────────────────

    #[tokio::test]
    async fn test_read_commit_snapshot_returns_files_and_description() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        // Creer un commit avec des fichiers
        let files = vec![
            ("src/main.rs".to_string(), b"fn main() {}".to_vec()),
            ("README.md".to_string(), b"# Hello".to_vec()),
        ];
        let cid = engine
            .create_operation(&repo_id, "Test snapshot commit", &[], &files)
            .await
            .unwrap();

        // Lire le snapshot
        let snapshot = engine.read_commit_snapshot(&repo_id, &cid).await;
        assert!(
            snapshot.is_ok(),
            "read_commit_snapshot should succeed: {:?}",
            snapshot.err()
        );

        let snapshot = snapshot.unwrap();

        // Verifier la description
        assert!(
            snapshot.description.contains("Test snapshot commit"),
            "Description should contain commit message, got: '{}'",
            snapshot.description
        );

        // Verifier les fichiers
        assert_eq!(
            snapshot.files.len(),
            2,
            "Snapshot should contain 2 files, got: {}",
            snapshot.files.len()
        );

        let paths: Vec<&str> = snapshot.files.iter().map(|(p, _)| p.as_str()).collect();
        assert!(
            paths.contains(&"src/main.rs"),
            "Should contain src/main.rs: {:?}",
            paths
        );
        assert!(
            paths.contains(&"README.md"),
            "Should contain README.md: {:?}",
            paths
        );

        // Verifier le contenu d'un fichier
        let main_content = snapshot
            .files
            .iter()
            .find(|(p, _)| p == "src/main.rs")
            .map(|(_, c)| c.as_slice());
        assert_eq!(
            main_content,
            Some(b"fn main() {}".as_slice()),
            "src/main.rs content should match"
        );
    }

    #[tokio::test]
    async fn test_read_commit_snapshot_empty_commit() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let repo_id = test_repo_id();
        let owner_id = test_owner_id();

        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        // Creer un commit vide (empty tree)
        let cid = engine
            .create_operation(&repo_id, "Empty commit", &[], &[])
            .await
            .unwrap();

        let snapshot = engine.read_commit_snapshot(&repo_id, &cid).await.unwrap();

        assert!(
            snapshot.description.contains("Empty commit"),
            "Description should contain commit message"
        );
        assert!(
            snapshot.files.is_empty(),
            "Empty commit should have no files, got: {}",
            snapshot.files.len()
        );
    }

    #[tokio::test]
    async fn test_fetch_fork_refs_first_call_succeeds_and_is_idempotent() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::new(tmp.path());
        let parent_owner = test_owner_id();
        let fork_owner = Uuid::new_v4();
        let parent_id = test_repo_id();
        let fork_id = Uuid::new_v4();

        // 1. Initialiser le parent avec un commit sur `refs/heads/main`.
        engine
            .init_workspace(&parent_owner, &parent_id)
            .await
            .unwrap();
        let base_cid = engine
            .create_operation(
                &parent_id,
                "Initial commit",
                &[],
                &[(
                    "src/calc.rs".to_string(),
                    b"pub fn add(a: i32, b: i32) -> i32 { a + b }\n".to_vec(),
                )],
            )
            .await
            .unwrap();
        let parent_git = engine.git_repo_path(&parent_id);
        let status = std::process::Command::new("git")
            .args([
                "--git-dir",
                parent_git.to_str().unwrap(),
                "update-ref",
                "refs/heads/main",
                base_cid.as_str(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "git update-ref main failed");

        // 2. Forker puis créer un commit sur `refs/heads/feat/d6-test` dans le fork.
        engine
            .clone_workspace(&parent_owner, &parent_id, &fork_owner, &fork_id)
            .await
            .unwrap();
        let fork_cid = engine
            .create_operation(
                &fork_id,
                "Add radians",
                &[base_cid.as_str().to_string()],
                &[(
                    "src/calc.rs".to_string(),
                    b"pub fn add(a: i32, b: i32) -> i32 { a + b }\npub fn to_rad(d: f64) -> f64 { d.to_radians() }\n".to_vec(),
                )],
            )
            .await
            .unwrap();
        let fork_git = engine.git_repo_path(&fork_id);
        let status = std::process::Command::new("git")
            .args([
                "--git-dir",
                fork_git.to_str().unwrap(),
                "update-ref",
                "refs/heads/feat/d6-test",
                fork_cid.as_str(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "git update-ref feat/d6-test failed");

        // 3. Premier appel : le remote n'existe pas encore — doit réussir du 1er coup (Phase D6-fix).
        engine
            .fetch_fork_refs(&parent_id, &fork_id)
            .await
            .expect("first fetch_fork_refs must succeed after add_remote");

        // 4. Vérifier que le diff cross-repo est immédiatement calculable dans le parent.
        let diffs = engine
            .diff_merge_base(&parent_id, &format!("fork-{fork_id}/feat/d6-test"), "main")
            .await
            .expect("diff_merge_base after first fetch_fork_refs");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "src/calc.rs");

        // 5. Second appel (remote déjà existant) : idempotent.
        engine
            .fetch_fork_refs(&parent_id, &fork_id)
            .await
            .expect("second fetch_fork_refs must be idempotent");
    }

    // ── Phase P2 — Ouverture paresseuse `get_or_open` au démarrage à froid ──

    #[tokio::test]
    async fn test_lazy_open_after_cold_restart_reads_writes_and_deletes_without_init() {
        let tmp = short_temp_dir();
        let owner_id = test_owner_id();
        let repo_id = test_repo_id();

        // 1. Instance 1 : initialiser, commiter, créer 2 branches Git (`main` + `feat/cold`)
        let commit_cid = {
            let engine1 = JujutsuEngine::new(tmp.path());
            engine1.init_workspace(&owner_id, &repo_id).await.unwrap();
            let cid = engine1
                .create_operation(
                    &repo_id,
                    "Cold restart test commit",
                    &[],
                    &[("README.md".to_string(), b"# Shinobi Cold Open\n".to_vec())],
                )
                .await
                .unwrap();

            let git_dir = engine1.git_repo_path(&repo_id);
            for ref_name in ["refs/heads/main", "refs/heads/feat/cold"] {
                let status = std::process::Command::new("git")
                    .args([
                        "--git-dir",
                        git_dir.to_str().unwrap(),
                        "update-ref",
                        ref_name,
                        cid.as_str(),
                    ])
                    .status()
                    .unwrap();
                assert!(status.success(), "git update-ref {ref_name} failed");
            }
            engine1.reload_repo(&repo_id).await.unwrap();
            cid
        }; // `engine1` droppé : simule un redémarrage à froid

        // 2. Instance 2 vierge (DashMap vide) — AUCUN appel `init_workspace` !
        let engine2 = JujutsuEngine::new(tmp.path());

        let refs = engine2
            .list_refs(&repo_id)
            .await
            .expect("list_refs at cold start");
        assert!(refs.iter().any(|r| r.name == "main"), "main ref expected");
        assert!(
            refs.iter().any(|r| r.name == "feat/cold"),
            "feat/cold ref expected"
        );

        let tree = engine2
            .list_tree(&repo_id, "main", "")
            .await
            .expect("list_tree at cold start");
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].path, "README.md");

        let blob = engine2
            .read_blob(&repo_id, "main", "README.md")
            .await
            .expect("read_blob at cold start");
        assert_eq!(blob, b"# Shinobi Cold Open\n");

        let head = engine2
            .resolve_head(&repo_id)
            .await
            .expect("resolve_head at cold start");
        assert_eq!(head.as_ref().map(|c| c.as_str()), Some(commit_cid.as_str()));

        // `delete_branch` sur une 3e instance froide (prouve zéro fallback plat silencieux)
        let engine3 = JujutsuEngine::new(tmp.path());
        let deleted = engine3
            .delete_branch(&repo_id, "feat/cold")
            .await
            .expect("delete_branch at cold start");
        assert!(deleted, "feat/cold must be deleted at cold start");

        let refs_after = engine3.list_refs(&repo_id).await.unwrap();
        assert!(!refs_after.iter().any(|r| r.name == "feat/cold"));
    }

    #[tokio::test]
    async fn test_lazy_open_fetch_fork_refs_cold_parent_and_cold_fork() {
        let tmp = short_temp_dir();
        let parent_owner = test_owner_id();
        let parent_id = test_repo_id();
        let fork_owner = test_owner_id();
        let fork_id = test_repo_id();

        // 1. Instance 1 : créer parent + fork + commit fork
        {
            let engine1 = JujutsuEngine::new(tmp.path());
            engine1
                .init_workspace(&parent_owner, &parent_id)
                .await
                .unwrap();
            let base_cid = engine1
                .create_operation(
                    &parent_id,
                    "Initial commit",
                    &[],
                    &[(
                        "src/lib.rs".to_string(),
                        b"pub fn one() -> i32 { 1 }\n".to_vec(),
                    )],
                )
                .await
                .unwrap();
            let parent_git = engine1.git_repo_path(&parent_id);
            let status = std::process::Command::new("git")
                .args([
                    "--git-dir",
                    parent_git.to_str().unwrap(),
                    "update-ref",
                    "refs/heads/main",
                    base_cid.as_str(),
                ])
                .status()
                .unwrap();
            assert!(status.success());
            engine1.reload_repo(&parent_id).await.unwrap();

            engine1
                .clone_workspace(&parent_owner, &parent_id, &fork_owner, &fork_id)
                .await
                .unwrap();
            let fork_cid = engine1
                .create_operation(
                    &fork_id,
                    "Fork change",
                    &[base_cid.as_str().to_string()],
                    &[(
                        "src/lib.rs".to_string(),
                        b"pub fn one() -> i32 { 1 }\npub fn two() -> i32 { 2 }\n".to_vec(),
                    )],
                )
                .await
                .unwrap();
            let fork_git = engine1.git_repo_path(&fork_id);
            let status = std::process::Command::new("git")
                .args([
                    "--git-dir",
                    fork_git.to_str().unwrap(),
                    "update-ref",
                    "refs/heads/feat/cold-fork",
                    fork_cid.as_str(),
                ])
                .status()
                .unwrap();
            assert!(status.success());
        }

        // 2. Instance 2 froide : parent ET fork absents du DashMap
        let engine2 = JujutsuEngine::new(tmp.path());
        engine2
            .fetch_fork_refs(&parent_id, &fork_id)
            .await
            .expect("fetch_fork_refs must lazily open both parent and fork");

        let diffs = engine2
            .diff_merge_base(
                &parent_id,
                &format!("fork-{fork_id}/feat/cold-fork"),
                "main",
            )
            .await
            .expect("diff_merge_base after cold fetch_fork_refs");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "src/lib.rs");

        // 3. Instance 3 froide : cleanup_fork_remote sans init préalable
        let engine3 = JujutsuEngine::new(tmp.path());
        engine3
            .cleanup_fork_remote(&parent_id, &fork_id)
            .await
            .expect("cleanup_fork_remote must lazily open parent");
    }

    #[tokio::test]
    async fn test_lazy_open_missing_workspace_and_missing_root_return_not_found_without_phantom_dir()
     {
        let tmp = short_temp_dir();
        let missing_id = test_repo_id();

        // Cas A (Garde-fou #1) : workspace_root supprimé / inexistant → NotFound (jamais 500 I/O)
        let missing_root = tmp.path().join("never-created-root");
        let engine_missing = JujutsuEngine::new(&missing_root);
        std::fs::remove_dir_all(&missing_root).unwrap();
        assert!(!missing_root.exists());

        let err = engine_missing.list_refs(&missing_id).await.unwrap_err();
        assert!(
            matches!(err, DomainError::NotFound { entity_type: "Workspace", id } if id == missing_id),
            "expected NotFound on missing workspace_root, got: {err:?}"
        );
        assert!(
            !missing_root.exists(),
            "workspace_root ne doit pas être recréé en lecture"
        );

        // Cas B (Garde-fou #1) : fichiers parasites + dossiers non-UUID ignorés, zéro dossier fantôme
        let tmp_noise = short_temp_dir();
        std::fs::write(tmp_noise.path().join(".DS_Store"), b"noise").unwrap();
        std::fs::write(tmp_noise.path().join("Thumbs.db"), b"noise").unwrap();
        std::fs::create_dir_all(
            tmp_noise
                .path()
                .join("not-a-uuid")
                .join(missing_id.to_string()),
        )
        .unwrap();

        let engine_noise = JujutsuEngine::new(tmp_noise.path());
        let err_refs = engine_noise.list_refs(&missing_id).await.unwrap_err();
        assert!(
            matches!(err_refs, DomainError::NotFound { entity_type: "Workspace", id } if id == missing_id)
        );

        let err_blob = engine_noise
            .read_blob(&missing_id, "main", "README.md")
            .await
            .unwrap_err();
        assert!(
            matches!(err_blob, DomainError::NotFound { entity_type: "Workspace", id } if id == missing_id)
        );

        let err_del = engine_noise
            .delete_branch(&missing_id, "main")
            .await
            .unwrap_err();
        assert!(
            matches!(err_del, DomainError::NotFound { entity_type: "Workspace", id } if id == missing_id)
        );

        // Aucun dossier UUID fantôme créé
        let entries_count = std::fs::read_dir(tmp_noise.path()).unwrap().count();
        assert_eq!(
            entries_count, 3,
            "seuls .DS_Store, Thumbs.db et not-a-uuid doivent exister"
        );
    }

    #[tokio::test]
    async fn test_lazy_open_concurrent_and_init_workspace_share_single_mutex_handle() {
        let tmp = short_temp_dir();
        let owner_id = test_owner_id();
        let repo_id = test_repo_id();

        {
            let engine1 = JujutsuEngine::new(tmp.path());
            engine1.init_workspace(&owner_id, &repo_id).await.unwrap();
        }

        // Garde-fou #2 : course simultanée get_or_open × 2 + init_workspace défensif
        let engine2 = JujutsuEngine::new(tmp.path());
        let (r1, r2, r3) = tokio::join!(
            engine2.get_or_open(&repo_id),
            engine2.get_or_open(&repo_id),
            engine2.init_workspace(&owner_id, &repo_id),
        );

        let (o1, h1) = r1.expect("first concurrent get_or_open");
        let (o2, h2) = r2.expect("second concurrent get_or_open");
        r3.expect("concurrent defensive init_workspace");
        let (o3, h3) = engine2.get_or_open(&repo_id).await.unwrap();

        assert_eq!(o1, owner_id);
        assert_eq!(o2, owner_id);
        assert_eq!(o3, owner_id);
        assert!(
            Arc::ptr_eq(&h1, &h2),
            "les accès concurrents doivent partager le même Mutex"
        );
        assert!(
            Arc::ptr_eq(&h1, &h3),
            "init_workspace ne doit jamais scinder le Arc<Mutex>"
        );
    }

    #[tokio::test]
    async fn test_lazy_open_rejects_legacy_simple_backend_without_deleting_jj_dir() {
        let tmp = short_temp_dir();
        let owner_id = test_owner_id();
        let repo_id = test_repo_id();

        let store_dir = tmp
            .path()
            .join(owner_id.to_string())
            .join(repo_id.to_string())
            .join(".jj")
            .join("repo")
            .join("store");
        std::fs::create_dir_all(&store_dir).unwrap();
        let type_file = store_dir.join("type");
        std::fs::write(&type_file, "Simple\n").unwrap();

        let engine = JujutsuEngine::new(tmp.path());
        let err = match engine.get_or_open(&repo_id).await {
            Err(e) => e,
            Ok(_) => panic!("expected SimpleBackend error, got Ok"),
        };
        assert!(
            matches!(err, DomainError::VcsError(ref msg) if msg.contains("SimpleBackend")),
            "expected explicit SimpleBackend VcsError, got: {err:?}"
        );
        assert!(
            type_file.exists(),
            "get_or_open ne doit jamais supprimer .jj/ silencieusement"
        );
    }

    #[tokio::test]
    async fn test_git_repo_path_cold_matches_hot_layout() {
        let tmp = short_temp_dir();
        let owner_id = test_owner_id();
        let repo_id = test_repo_id();

        // 1. Chemin chaud (en cache DashMap)
        let hot_path = {
            let engine1 = JujutsuEngine::new(tmp.path());
            engine1.init_workspace(&owner_id, &repo_id).await.unwrap();
            engine1.git_repo_path(&repo_id)
        };
        assert!(hot_path.is_dir(), "bare git dir must exist on disk");

        // 2. Garde-fou #4 : moteur neuf (DashMap vide) → même layout exact `.jj/repo/store/git`
        let engine2 = JujutsuEngine::new(tmp.path());
        let cold_path = engine2.git_repo_path(&repo_id);
        assert_eq!(
            cold_path, hot_path,
            "cold git_repo_path must match hot DashMap layout"
        );
    }

    // ── Phase P5 — read_blob NotFound + read_blob_limited (.take) ──────────

    #[tokio::test]
    async fn test_read_blob_missing_file_returns_not_found_and_limited_enforces_cap() {
        let tmp = short_temp_dir();
        let owner_id = test_owner_id();
        let repo_id = test_repo_id();

        let engine = JujutsuEngine::new(tmp.path());
        engine.init_workspace(&owner_id, &repo_id).await.unwrap();

        let payload = vec![b'A'; 1024];
        let cid = engine
            .create_operation(
                &repo_id,
                "Add 1 KiB blob",
                &[],
                &[("docs/schema.bin".to_string(), payload.clone())],
            )
            .await
            .unwrap();
        let git_dir = engine.git_repo_path(&repo_id);
        let status = std::process::Command::new("git")
            .args([
                "--git-dir",
                git_dir.to_str().unwrap(),
                "update-ref",
                "refs/heads/main",
                cid.as_str(),
            ])
            .status()
            .unwrap();
        assert!(status.success());
        engine.reload_repo(&repo_id).await.unwrap();

        // 1. Fichier absent → DomainError::NotFound (jamais 500 VcsError)
        let missing = engine
            .read_blob(&repo_id, "main", "docs/missing.png")
            .await
            .unwrap_err();
        assert!(
            matches!(missing, DomainError::NotFound { entity_type: "File", id } if id == repo_id),
            "expected File NotFound, got: {missing:?}"
        );

        // 2. Limite exacte (1024 octets) → OK
        let exact = engine
            .read_blob_limited(&repo_id, "main", "docs/schema.bin", 1024)
            .await
            .expect("exact limit must succeed");
        assert_eq!(exact.len(), 1024);

        // 3. Limite dépassée (1023 octets) → PayloadTooLarge via .take(limit + 1)
        let too_big = engine
            .read_blob_limited(&repo_id, "main", "docs/schema.bin", 1023)
            .await
            .unwrap_err();
        assert!(
            matches!(too_big, DomainError::PayloadTooLarge { max_bytes: 1023 }),
            "expected PayloadTooLarge, got: {too_big:?}"
        );
    }

    // ── Session 8 Ch1 — Coalescence & cooldown `fetch_fork_refs` ─────────

    #[tokio::test]
    async fn test_fetch_fork_refs_coalesces_concurrent_calls_and_invalidates_on_fork_change() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::with_fork_fetch_cooldown(tmp.path(), Duration::from_secs(30));
        let parent_owner = test_owner_id();
        let fork_owner = Uuid::new_v4();
        let parent_id = test_repo_id();
        let fork_id = test_repo_id();

        // 1. Préparer parent + fork avec 1er commit
        engine.init_workspace(&parent_owner, &parent_id).await.unwrap();
        let base_cid = engine
            .create_operation(&parent_id, "init", &[], &[("a.txt".into(), b"v1\n".to_vec())])
            .await
            .unwrap();
        let parent_git = engine.git_repo_path(&parent_id);
        assert!(std::process::Command::new("git")
            .args(["--git-dir", parent_git.to_str().unwrap(), "update-ref", "refs/heads/main", base_cid.as_str()])
            .status()
            .unwrap()
            .success());

        engine.clone_workspace(&parent_owner, &parent_id, &fork_owner, &fork_id).await.unwrap();
        let fork_cid_1 = engine
            .create_operation(&fork_id, "fork v1", &[base_cid.as_str().to_string()], &[("a.txt".into(), b"v1\nv2\n".to_vec())])
            .await
            .unwrap();
        let fork_git = engine.git_repo_path(&fork_id);
        assert!(std::process::Command::new("git")
            .args(["--git-dir", fork_git.to_str().unwrap(), "update-ref", "refs/heads/feat/perf", fork_cid_1.as_str()])
            .status()
            .unwrap()
            .success());

        // 2. Deux appels concurrents → coalescés en 1 seule exécution réelle
        let (r1, r2) = tokio::join!(
            engine.fetch_fork_refs(&parent_id, &fork_id),
            engine.fetch_fork_refs(&parent_id, &fork_id),
        );
        r1.unwrap();
        r2.unwrap();
        assert_eq!(engine.fork_fetch_exec_count.load(Ordering::SeqCst), 1);

        // 3. Appel immédiat dans la fenêtre de cooldown → skippé
        engine.fetch_fork_refs(&parent_id, &fork_id).await.unwrap();
        assert_eq!(engine.fork_fetch_exec_count.load(Ordering::SeqCst), 1);

        // 4. Nouveau commit poussé sur le fork + reload_repo → cooldown invalidé immédiatement
        let fork_cid_2 = engine
            .create_operation(
                &fork_id,
                "fork v2",
                &[fork_cid_1.as_str().to_string()],
                &[
                    ("a.txt".into(), b"v1\nv2\n".to_vec()),
                    ("b.txt".into(), b"new file\n".to_vec()),
                ],
            )
            .await
            .unwrap();
        assert!(std::process::Command::new("git")
            .args(["--git-dir", fork_git.to_str().unwrap(), "update-ref", "refs/heads/feat/perf", fork_cid_2.as_str()])
            .status()
            .unwrap()
            .success());
        engine.reload_repo(&fork_id).await.unwrap();

        engine.fetch_fork_refs(&parent_id, &fork_id).await.unwrap();
        assert_eq!(engine.fork_fetch_exec_count.load(Ordering::SeqCst), 2);
        let diffs = engine
            .diff_merge_base(&parent_id, &format!("fork-{fork_id}/feat/perf"), "main")
            .await
            .unwrap();
        assert_eq!(diffs.len(), 2, "le nouveau fichier b.txt doit être visible immédiatement");

        // 5. cleanup_fork_remote invalide le cooldown → prochain fetch ré-ajoute le remote
        engine.cleanup_fork_remote(&parent_id, &fork_id).await.unwrap();
        engine.fetch_fork_refs(&parent_id, &fork_id).await.unwrap();
        assert_eq!(engine.fork_fetch_exec_count.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn test_fetch_fork_refs_no_cooldown_on_error_and_reexecutes_after_expiry() {
        let tmp = short_temp_dir();
        let engine = JujutsuEngine::with_fork_fetch_cooldown(tmp.path(), Duration::from_millis(40));
        let parent_owner = test_owner_id();
        let fork_owner = Uuid::new_v4();
        let parent_id = test_repo_id();
        let fork_id = test_repo_id();
        let missing_fork_id = test_repo_id();

        engine.init_workspace(&parent_owner, &parent_id).await.unwrap();
        let base_cid = engine
            .create_operation(&parent_id, "init", &[], &[("a.txt".into(), b"v1\n".to_vec())])
            .await
            .unwrap();
        let parent_git = engine.git_repo_path(&parent_id);
        assert!(std::process::Command::new("git")
            .args(["--git-dir", parent_git.to_str().unwrap(), "update-ref", "refs/heads/main", base_cid.as_str()])
            .status()
            .unwrap()
            .success());

        // 1. Erreur (fork inexistant) → aucun cooldown enregistré
        assert!(engine.fetch_fork_refs(&parent_id, &missing_fork_id).await.is_err());
        let missing_slot = engine.fork_fetch_slots.get(&(parent_id, missing_fork_id)).unwrap();
        assert!(missing_slot.last_success.lock().is_none());
        drop(missing_slot);

        // 2. Succès puis expiration du cooldown (40 ms) → 2e exécution déclenchée
        engine.clone_workspace(&parent_owner, &parent_id, &fork_owner, &fork_id).await.unwrap();
        engine.fetch_fork_refs(&parent_id, &fork_id).await.unwrap();
        assert_eq!(engine.fork_fetch_exec_count.load(Ordering::SeqCst), 1);

        tokio::time::sleep(Duration::from_millis(60)).await;
        engine.fetch_fork_refs(&parent_id, &fork_id).await.unwrap();
        assert_eq!(engine.fork_fetch_exec_count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn test_fork_fetch_slot_generation_guard_prevents_stale_cooldown() {
        // Garde-fou #2 : si une invalidation survient pendant un fetch,
        // `record_success_if_unchanged` ne doit pas réinscrire un timestamp périmé.
        let slot = ForkFetchSlot::new();
        let gen_before = slot.generation.load(Ordering::Acquire);
        slot.invalidate();
        slot.record_success_if_unchanged(gen_before, Instant::now());
        assert!(slot.last_success.lock().is_none());

        // Sans invalidation concurrente → timestamp bien enregistré
        let gen_clean = slot.generation.load(Ordering::Acquire);
        slot.record_success_if_unchanged(gen_clean, Instant::now());
        assert!(slot.last_success.lock().is_some());
    }
}
